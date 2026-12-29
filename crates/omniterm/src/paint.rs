//! Puts a terminal on the screen with GPUI.
//!
//! Each glyph is drawn by itself in the place of its cell: a line shaped as a
//! whole would drift off the grid. What a character looks like is asked once.
//! Lines, blocks and the signs of Powerline do not come from a font: see
//! [`crate::boxes`].

use crate::boxes;
use gpui::{
    App, Bounds, Corners, FontId, GlyphId, Hsla, Pixels, Point, RenderImage, SharedString, Size,
    TextRun, TransformationMatrix, UnderlineStyle, Window, fill, font, outline, point, px, size,
};
use omni_term::cell::{Cell, Glyph};
use omni_term::layer::Layer;
use omni_term::style::{Color, Rgb, Style, Underline};
use omni_term::terminal::{CursorShape, Terminal};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub cell: Size<Pixels>,
    baseline: Pixels,
    /// One pixel of the screen.
    dot: Pixels,
}

impl Metrics {
    /// The terminal that fits there; None: there is no room for one.
    pub fn fit(&self, area: Size<Pixels>, scale: f32) -> Option<omni_proto::Size> {
        let whole = |v: f32| v.clamp(0., f32::from(u16::MAX)) as u16;
        let pixels = |p: Pixels| whole((f32::from(p) * scale).round());
        let size = omni_proto::Size {
            columns: whole(area.width / self.cell.width),
            rows: whole(area.height / self.cell.height),
            cell_width: pixels(self.cell.width),
            cell_height: pixels(self.cell.height),
        };
        // the core has a least size of its own
        (size.columns >= 2 && size.rows >= 1).then_some(size)
    }
}

/// A picture over or under the text.
#[derive(Clone)]
pub struct Picture {
    pub image: Arc<RenderImage>,
    pub z: i32,
    /// In cells from the top left corner of the window.
    pub place: Bounds<f32>,
}

/// All that a frame needs of the terminal, so that it need not stay locked.
#[derive(Default)]
pub struct Frame {
    fills: Vec<(Bounds<Pixels>, Hsla)>,
    glyphs: Vec<(Point<Pixels>, Piece, Hsla)>,
    /// Characters that are drawn by ourselves, under the glyphs.
    shapes: Vec<Shape>,
    /// Those that are made of too many pieces for that.
    signs: Vec<(Shape, Sign)>,
    lines: Vec<(Point<Pixels>, Pixels, Underline, Hsla)>,
    outline: Option<(Bounds<Pixels>, Hsla)>,
    pub cursor: Option<Bounds<Pixels>>,
    /// Some characters are still to be found in the fonts.
    pub unfinished: bool,
}

/// A rectangle in whole pixels of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shape {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    color: Hsla,
}

/// A character as a mask. GPUI keeps the mask by this name and by its size.
#[derive(Clone)]
struct Sign {
    name: SharedString,
    svg: Rc<str>,
}

/// How a character that is drawn by ourselves is painted.
#[derive(Clone)]
enum Drawn {
    Parts(Rc<[boxes::Part]>),
    Sign(Sign),
}

/// More pieces than this cost more than a mask.
const MOST_PARTS: usize = 4;

#[derive(Clone, Copy)]
struct Piece {
    font: FontId,
    glyph: GlyphId,
    /// From the left edge of the cell.
    x: Pixels,
    is_emoji: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Text {
    Char(char),
    Cluster(Arc<str>),
}

pub struct Painter {
    family: SharedString,
    font_size: Pixels,
    scale: f32,
    metrics: Option<Metrics>,
    /// For each of the four variants of the font.
    known: [HashMap<Text, Rc<[Piece]>>; 4],
    ascii: [Vec<Option<Rc<[Piece]>>>; 4],
    /// What the characters that are drawn by ourselves are made of, for cells
    /// of the present size.
    boxes: HashMap<char, Drawn>,
    /// Time this frame has spent on characters not seen before.
    searched: Duration,
}

/// Looking through all fonts for a character none of them has takes tens of
/// milliseconds: what is over this is left for the next frame, so that a mess
/// of rare characters cannot stop the window.
const SEARCH_AT_MOST: Duration = Duration::from_millis(5);

/// What to show and how.
pub struct View<'a> {
    /// The line at the top of the window, with a part of it scrolled away.
    pub top: f64,
    pub selection: Option<((u64, usize), (u64, usize))>,
    /// Text of the input method that is not entered yet.
    pub marked: Option<&'a str>,
    pub focused: bool,
    /// The text has the colour of the window and the window that of the text.
    pub reversed: bool,
}

/// The colours of plain text and of the window behind it.
pub fn grounds(terminal: &Terminal, reversed: bool) -> (Rgb, Rgb) {
    let colors = terminal.colors();
    if reversed {
        (colors.background, colors.foreground)
    } else {
        (colors.foreground, colors.background)
    }
}

impl Painter {
    pub fn new(family: SharedString, font_size: Pixels) -> Painter {
        Painter {
            family,
            font_size,
            scale: 0.,
            metrics: None,
            known: Default::default(),
            ascii: std::array::from_fn(|_| vec![None; 128]),
            boxes: HashMap::new(),
            searched: Duration::ZERO,
        }
    }

    pub fn metrics(&mut self, window: &Window) -> Metrics {
        let scale = window.scale_factor();
        if let Some(metrics) = self.metrics
            && self.scale == scale
        {
            return metrics;
        }
        let text = window.text_system();
        let id = text.resolve_font(&font(self.family.clone()));
        // cells of whole pixels: no seams, and every glyph is drawn alike
        let whole = |v: Pixels| px((f32::from(v) * scale).round().max(1.) / scale);
        let (ascent, descent) = (
            text.ascent(id, self.font_size),
            // some platforms give it below zero, some above
            text.descent(id, self.font_size).abs(),
        );
        let metrics = Metrics {
            cell: size(
                whole(text.layout_width(id, self.font_size, 'm')),
                whole(ascent + descent),
            ),
            baseline: whole(ascent),
            dot: px(1. / scale),
        };
        (self.scale, self.metrics) = (scale, Some(metrics));
        self.boxes.clear();
        metrics
    }

    /// So many pixels of the screen.
    fn dots(&self, length: Pixels) -> i32 {
        (f32::from(length) * self.scale).round() as i32
    }

    /// Draws a character by ourselves in the cell at this place. False: it is
    /// one for a font.
    fn draw_box(
        &mut self,
        c: char,
        at: Point<Pixels>,
        cell: Size<Pixels>,
        color: Hsla,
        frame: &mut Frame,
    ) -> bool {
        if !boxes::is_drawn(c) {
            return false;
        }
        let (width, height) = (self.dots(cell.width), self.dots(cell.height));
        let (left, top) = (self.dots(at.x), self.dots(at.y));
        let draw = || {
            let parts = boxes::draw(c, width, height);
            if parts.len() <= MOST_PARTS {
                return Drawn::Parts(parts.into());
            }
            Drawn::Sign(Sign {
                name: format!("omniterm box {:x}", c as u32).into(),
                svg: boxes::mask(&parts, width, height).into(),
            })
        };
        let place = |part: &boxes::Part, color| Shape {
            left: left + part.left,
            top: top + part.top,
            right: left + part.right,
            bottom: top + part.bottom,
            color,
        };
        match self.boxes.entry(c).or_insert_with(draw) {
            Drawn::Parts(parts) => {
                for part in parts.iter() {
                    let color = match part.cover {
                        255 => color,
                        cover => color.opacity(f32::from(cover) / 255.),
                    };
                    frame.shape(place(part, color));
                }
            }
            Drawn::Sign(sign) => {
                let whole = boxes::Part {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                    cover: 255,
                };
                frame.signs.push((place(&whole, color), sign.clone()));
            }
        }
        true
    }

    /// How to draw a character. None: ask again in the next frame.
    fn pieces(
        &mut self,
        text: Text,
        bold: bool,
        italic: bool,
        window: &Window,
    ) -> Option<Rc<[Piece]>> {
        let variant = usize::from(bold) + 2 * usize::from(italic);
        if let Text::Char(c) = text
            && c.is_ascii()
            && let Some(known) = &self.ascii[variant][c as usize]
        {
            return Some(known.clone());
        }
        if let Some(known) = self.known[variant].get(&text) {
            return Some(known.clone());
        }
        if self.searched >= SEARCH_AT_MOST {
            return None;
        }
        let begun = Instant::now();
        let string: SharedString = match &text {
            Text::Char(c) => c.to_string().into(),
            Text::Cluster(s) => s.to_string().into(),
        };
        let mut face = font(self.family.clone());
        if bold {
            face = face.bold();
        }
        if italic {
            face = face.italic();
        }
        let run = TextRun {
            len: string.len(),
            font: face,
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(string, self.font_size, &[run], None);
        let pieces: Rc<[Piece]> = line
            .runs
            .iter()
            .flat_map(|run| run.glyphs.iter().map(move |g| (run.font_id, g)))
            .map(|(font, g)| Piece {
                font,
                glyph: g.id,
                x: g.position.x,
                is_emoji: g.is_emoji,
            })
            .collect();
        self.searched += begun.elapsed();
        match text {
            Text::Char(c) if c.is_ascii() => {
                self.ascii[variant][c as usize] = Some(pieces.clone());
            }
            _ => {
                // a stranger can send any number of characters
                if self.known[variant].len() >= 1 << 14 {
                    self.known[variant].clear();
                }
                self.known[variant].insert(text, pieces.clone());
            }
        }
        Some(pieces)
    }

    /// Takes from the terminal what is seen in `bounds`.
    pub fn frame(
        &mut self,
        terminal: &Terminal,
        view: &View,
        bounds: Bounds<Pixels>,
        window: &Window,
    ) -> Frame {
        let metrics = self.metrics(window);
        let Metrics { cell, baseline, .. } = metrics;
        let grid = terminal.grid();
        let mut frame = Frame::default();
        self.searched = Duration::ZERO;
        let first = view.top.floor();
        // the part of the first line that is above the window, in whole pixels
        let hidden = f32::from(cell.height) * (view.top - first) as f32;
        let hidden = px((hidden * self.scale).round() / self.scale);
        let rows = terminal.size().rows + usize::from(hidden > px(0.));
        let screen = grid.screen_line();
        let cursor = terminal.cursor();
        let cursor_line = screen + cursor.y as u64;
        let shows_cursor = terminal.modes().show_cursor;
        let grounds = grounds(terminal, view.reversed);
        let (shape, _) = terminal.cursor_shape();

        for y in 0..rows {
            let number = first as u64 + y as u64;
            let Some(row) = grid.line(number) else {
                break;
            };
            let top = bounds.top() + cell.height * y as f32 - hidden;
            let selected = view
                .selection
                .and_then(|(from, to)| columns_within(number, from, to));
            let on_cursor = shows_cursor && number == cursor_line;
            let used = row.cells().len();
            let end = [
                used,
                selected.map_or(0, |(_, to)| to.min(terminal.size().columns)),
                if on_cursor { cursor.x + 1 } else { 0 },
            ];
            let mut look = Look::default();
            let mut look_of = None;
            let mut fill: Option<(usize, usize, Hsla)> = None;
            for x in 0..end.into_iter().max().unwrap_or(0) {
                let c = row.get(x);
                if look_of != Some(c.style) {
                    look = Look::new(terminal.style(c.style), terminal, grounds);
                    look_of = Some(c.style);
                }
                let mut ink = look.ink;
                let mut paper = look.paper;
                if selected.is_some_and(|(from, to)| (from..to).contains(&x)) {
                    paper = Some(hsla(blend(grounds.0, look.paper_rgb, 0.3)));
                }
                let left = cell.width * x as f32 + bounds.left();
                let width = cell.width * f32::from(c.part.width());
                if on_cursor && x == cursor.x {
                    let place = Bounds::new(point(left, top), size(width, cell.height));
                    frame.cursor = Some(place);
                    let color = hsla(terminal.colors().cursor);
                    match shape {
                        _ if !view.focused => frame.outline = Some((place, color)),
                        CursorShape::Block => {
                            ink = hsla(grounds.1);
                            paper = Some(color);
                        }
                        CursorShape::Beam => {
                            let beam = size(metrics.dot * 2., cell.height);
                            frame.fills.push((Bounds::new(place.origin, beam), color));
                        }
                        CursorShape::Underline => {
                            let line = size(width, metrics.dot * 2.);
                            let origin = point(left, top + cell.height - line.height);
                            frame.fills.push((Bounds::new(origin, line), color));
                        }
                    }
                }
                // neighbours of one colour make one rectangle
                fill = match (fill, paper) {
                    (Some((from, _, color)), Some(p)) if color == p => Some((from, x + 1, color)),
                    (done, paper) => {
                        frame.fill(done, bounds.left(), top, cell);
                        paper.map(|p| (x, x + 1, p))
                    }
                };
                if look.hidden || !c.part.is_first() {
                    continue;
                }
                if look.underline != Underline::None {
                    let color = look.underline_color.unwrap_or(ink);
                    let origin = point(left, top + baseline + metrics.dot * 2.);
                    frame.lines.push((origin, width, look.underline, color));
                }
                if look.strike {
                    let origin = point(left, top + baseline * 0.68);
                    frame.lines.push((origin, width, Underline::Single, ink));
                }
                let Some(text) = text_of(c, terminal) else {
                    continue;
                };
                if let Text::Char(char) = text
                    && c.part.width() == 1
                    && self.draw_box(char, point(left, top), cell, ink, &mut frame)
                {
                    continue;
                }
                let Some(pieces) = self.pieces(text, look.bold, look.italic, window) else {
                    frame.unfinished = true;
                    continue;
                };
                for piece in pieces.iter() {
                    let origin = point(left + piece.x, top + baseline);
                    frame.glyphs.push((origin, *piece, ink));
                }
            }
            frame.fill(fill, bounds.left(), top, cell);
        }
        if let Some(marked) = view.marked
            && let Some(cursor) = frame.cursor
        {
            self.marked(marked, cursor, metrics, grounds, &mut frame, window);
        }
        frame
    }

    /// The unfinished text of the input method, over what is under it.
    fn marked(
        &mut self,
        text: &str,
        cursor: Bounds<Pixels>,
        metrics: Metrics,
        (ink, paper): (Rgb, Rgb),
        frame: &mut Frame,
        window: &Window,
    ) {
        let ink = hsla(ink);
        let mut left = cursor.left();
        let mut glyphs = vec![];
        for c in text.chars() {
            let origin = point(left, cursor.top() + metrics.baseline);
            match self.pieces(Text::Char(c), false, false, window) {
                Some(pieces) => glyphs.extend(pieces.iter().map(|p| (origin, *p, ink))),
                None => frame.unfinished = true,
            }
            left += metrics.cell.width * c.width().unwrap_or(0) as f32;
        }
        let width = left - cursor.left();
        let covered = |at: &Point<Pixels>| {
            at.y > cursor.top() && at.y < cursor.bottom() && at.x >= cursor.left() && at.x < left
        };
        frame.glyphs.retain(|(at, ..)| !covered(at));
        frame.glyphs.append(&mut glyphs);
        let place = Bounds::new(cursor.origin, size(width, cursor.size.height));
        frame.fills.push((place, hsla(paper)));
        // and over the lines, which are over the fills
        let over = Shape {
            left: self.dots(place.left()),
            top: self.dots(place.top()),
            right: self.dots(place.right()),
            bottom: self.dots(place.bottom()),
            color: hsla(paper),
        };
        frame.signs.retain(|(sign, _)| {
            let is_beside = sign.right <= over.left || over.right <= sign.left;
            is_beside || sign.bottom <= over.top || over.bottom <= sign.top
        });
        frame.shapes.push(over);
        let origin = point(
            cursor.left(),
            cursor.top() + metrics.baseline + metrics.dot * 2.,
        );
        frame.lines.push((origin, width, Underline::Single, ink));
    }

    /// Draws the frame, layer by layer from the back to the front.
    pub fn paint(
        &self,
        frame: &Frame,
        pictures: &[Picture],
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &App,
    ) {
        let Some(metrics) = self.metrics else {
            return;
        };
        let layers = [
            Layer::ImageUnderBackground,
            Layer::Background,
            Layer::ImageUnderText,
            Layer::Text,
            Layer::ImageOverText,
        ];
        let mut failed: Option<String> = None;
        for layer in layers {
            // GPUI draws one of its layers by kind of thing, not in order: so
            // each of ours is one of its own
            window.paint_layer(|window| match layer {
                Layer::Background => {
                    for (place, color) in &frame.fills {
                        window.paint_quad(fill(*place, *color));
                    }
                    if let Some((place, color)) = frame.outline {
                        window.paint_quad(outline(place, color, gpui::BorderStyle::Solid));
                    }
                }
                Layer::Text => {
                    for shape in &frame.shapes {
                        window.paint_quad(fill(shape.place(metrics), shape.color));
                    }
                    for (shape, Sign { name, svg }) in &frame.signs {
                        let (place, svg) = (shape.place(metrics), Some(svg.as_bytes()));
                        let as_it_is = TransformationMatrix::unit();
                        let color = shape.color;
                        let painted =
                            window.paint_svg(place, name.clone(), svg, as_it_is, color, cx);
                        keep(&mut failed, painted);
                    }
                    for (origin, piece, color) in &frame.glyphs {
                        let Piece { font, glyph, .. } = *piece;
                        let painted = if piece.is_emoji {
                            window.paint_emoji(*origin, font, glyph, self.font_size)
                        } else {
                            window.paint_glyph(*origin, font, glyph, self.font_size, *color)
                        };
                        keep(&mut failed, painted);
                    }
                    for line in &frame.lines {
                        paint_line(line, metrics, window);
                    }
                }
                _ => {
                    let mut here: Vec<_> = pictures
                        .iter()
                        .filter(|p| Layer::of_image(p.z) == layer)
                        .collect();
                    here.sort_by_key(|p| p.z);
                    for picture in here {
                        let painted = paint_picture(picture, metrics, bounds, window);
                        keep(&mut failed, painted);
                    }
                }
            });
        }
        if let Some(e) = failed {
            eprintln!("omniterm: something was not drawn: {e}");
        }
    }
}

impl Shape {
    fn place(&self, metrics: Metrics) -> Bounds<Pixels> {
        let dots = |count: i32| metrics.dot * count as f32;
        let origin = point(dots(self.left), dots(self.top));
        Bounds::from_corners(origin, point(dots(self.right), dots(self.bottom)))
    }
}

impl Frame {
    /// A line through many cells is one long rectangle.
    fn shape(&mut self, new: Shape) {
        // the last few: a double line has two of them in each cell
        let last = self.shapes.iter_mut().rev().take(4);
        let same = |old: &&mut Shape| {
            let old = (old.right, old.top, old.bottom, old.color);
            old == (new.left, new.top, new.bottom, new.color)
        };
        match last.into_iter().find(same) {
            Some(old) => old.right = new.right,
            None => self.shapes.push(new),
        }
    }

    fn fill(
        &mut self,
        fill: Option<(usize, usize, Hsla)>,
        left: Pixels,
        top: Pixels,
        cell: Size<Pixels>,
    ) {
        if let Some((from, to, color)) = fill {
            let origin = point(left + cell.width * from as f32, top);
            let size = size(cell.width * (to - from) as f32, cell.height);
            self.fills.push((Bounds::new(origin, size), color));
        }
    }
}

/// The colours of a style, ready to be drawn.
#[derive(Default)]
struct Look {
    ink: Hsla,
    /// None: the background of the window, which is not drawn again.
    paper: Option<Hsla>,
    paper_rgb: Rgb,
    underline: Underline,
    underline_color: Option<Hsla>,
    bold: bool,
    italic: bool,
    hidden: bool,
    strike: bool,
}

impl Look {
    fn new(style: &Style, terminal: &Terminal, grounds: (Rgb, Rgb)) -> Look {
        let colors = terminal.colors();
        let pick = |color, default| match color {
            Color::Default => default,
            Color::Indexed(n) => colors.palette[usize::from(n)],
            Color::Rgb(rgb) => rgb,
        };
        let mut ink = pick(style.foreground, grounds.0);
        let mut paper = pick(style.background, grounds.1);
        if style.inverse {
            std::mem::swap(&mut ink, &mut paper);
        }
        if style.faint {
            ink = blend(ink, paper, 0.6);
        }
        let has_paper = style.inverse || style.background != Color::Default;
        Look {
            ink: hsla(ink),
            paper: has_paper.then(|| hsla(paper)),
            paper_rgb: paper,
            underline: style.underline,
            underline_color: match style.underline_color {
                Color::Default => None,
                color => Some(hsla(pick(color, ink))),
            },
            bold: style.bold,
            italic: style.italic,
            hidden: style.hidden,
            strike: style.strike,
        }
    }
}

fn text_of(cell: Cell, terminal: &Terminal) -> Option<Text> {
    match cell.glyph {
        Glyph::Empty | Glyph::Char(' ') => None,
        Glyph::Char(c) => Some(Text::Char(c)),
        Glyph::Cluster(id) => Some(Text::Cluster(terminal.cluster(id).clone())),
    }
}

/// The columns of a line between two places of the text.
fn columns_within(line: u64, from: (u64, usize), to: (u64, usize)) -> Option<(usize, usize)> {
    if line < from.0 || line > to.0 {
        return None;
    }
    let start = if line == from.0 { from.1 } else { 0 };
    let end = if line == to.0 { to.1 + 1 } else { usize::MAX };
    Some((start, end))
}

pub fn hsla(Rgb(r, g, b): Rgb) -> Hsla {
    gpui::rgb(u32::from_be_bytes([0, r, g, b])).into()
}

/// So much of `a`, the rest of `b`.
fn blend(a: Rgb, b: Rgb, part: f32) -> Rgb {
    let mix = |a: u8, b: u8| (f32::from(a) * part + f32::from(b) * (1. - part)) as u8;
    Rgb(mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
}

fn paint_line(
    &(origin, width, kind, color): &(Point<Pixels>, Pixels, Underline, Hsla),
    metrics: Metrics,
    window: &mut Window,
) {
    let dot = metrics.dot;
    let mut bar = |x: Pixels, y: Pixels, width: Pixels| {
        let place = Bounds::new(point(origin.x + x, origin.y + y), size(width, dot));
        window.paint_quad(fill(place, color));
    };
    let steps = (f32::from(width) / f32::from(dot)).round() as usize;
    match kind {
        Underline::None => {}
        Underline::Single => bar(px(0.), px(0.), width),
        Underline::Double => {
            bar(px(0.), px(0.), width);
            bar(px(0.), dot * 2., width);
        }
        Underline::Dotted => (0..steps)
            .step_by(2)
            .for_each(|i| bar(dot * i as f32, px(0.), dot)),
        Underline::Dashed => {
            let part = width * 0.3;
            bar(px(0.), px(0.), part);
            bar(width - part, px(0.), part);
        }
        Underline::Curly => window.paint_underline(
            origin,
            width,
            &UnderlineStyle {
                thickness: dot,
                color: Some(color),
                wavy: true,
            },
        ),
    }
}

/// Remembers the first thing that went wrong.
fn keep(failed: &mut Option<String>, done: gpui::Result<()>) {
    if let Err(e) = done {
        failed.get_or_insert_with(|| format!("{e:#}"));
    }
}

fn paint_picture(
    picture: &Picture,
    metrics: Metrics,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) -> gpui::Result<()> {
    let Bounds { origin, size: area } = picture.place;
    let (width, height) = (metrics.cell.width, metrics.cell.height);
    let place = Bounds::new(
        bounds.origin + point(width * origin.x, height * origin.y),
        size(width * area.width, height * area.height),
    );
    window.paint_image(
        bounds,
        place,
        Corners::default(),
        picture.image.clone(),
        0,
        false,
    )
}
