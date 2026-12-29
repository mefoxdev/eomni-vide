//! The terminal: what a program's bytes do to the screen.

use crate::cell::{Cell, Glyph, StyleId};
use crate::grid::{Grid, Position, Row};
use crate::keys::Flags;
use crate::parser::{Csi, Handler, Parser, StringKind};
use crate::reply::{ModeState, Reply};
use crate::style::{Color, Rgb, Style, Table};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub columns: usize,
    pub rows: usize,
    /// In pixels, for programs that draw pictures.
    pub cell_width: u32,
    pub cell_height: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Colors {
    #[serde(with = "crate::snapshot::palette")]
    pub palette: [Rgb; 256],
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
}

impl Colors {
    /// The first 16 colours belong to the theme, the rest are the same
    /// everywhere: a cube and a row of greys.
    pub fn new(base: [Rgb; 16], foreground: Rgb, background: Rgb, cursor: Rgb) -> Colors {
        let mut palette = [Rgb::default(); 256];
        palette[..16].copy_from_slice(&base);
        let step = |n: usize| if n == 0 { 0 } else { (55 + 40 * n) as u8 };
        for (i, color) in palette[16..232].iter_mut().enumerate() {
            *color = Rgb(step(i / 36), step(i / 6 % 6), step(i % 6));
        }
        for (i, color) in palette[232..].iter_mut().enumerate() {
            let v = (8 + 10 * i) as u8;
            *color = Rgb(v, v, v);
        }
        Colors {
            palette,
            foreground,
            background,
            cursor,
        }
    }
}

/// Something for whoever drives the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Bell,
    /// There is a new `Terminal::title`.
    Title,
    /// The program puts text on the clipboard, or where a selection goes by
    /// itself (OSC 52). Reading is never answered here: that needs a person's
    /// yes.
    Copy {
        text: String,
        primary: bool,
    },
}

/// A program can ring faster than anyone listens.
const MAX_EVENTS: usize = 64;
const MAX_TITLE: usize = 1024;
/// Titles a program can put aside.
const MAX_TITLES: usize = 16;
/// Code points in one character.
const MAX_CLUSTER: usize = 32;
pub(crate) const MAX_STYLES: usize = 1 << 18;
pub(crate) const MAX_CLUSTERS: usize = 1 << 16;
/// Lines of history anyone may ask for.
pub const MAX_HISTORY: usize = 1_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Beam,
}

/// What the mouse tells the program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mouse {
    #[default]
    Off,
    Buttons,
    Drag,
    Motion,
}

/// The modes others need to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modes {
    pub cursor_keys: bool,
    pub show_cursor: bool,
    pub bracketed_paste: bool,
    pub focus_events: bool,
    pub mouse: Mouse,
    pub sgr_mouse: bool,
    /// The wheel moves the cursor in programs that know nothing of a mouse.
    pub alternate_scroll: bool,
    pub reverse_screen: bool,
    /// The program is in the middle of a picture: show the last whole one.
    pub synchronized: bool,
    /// How the program wants its keys, on the screen in use.
    pub keyboard: Flags,
    wrap: bool,
    insert: bool,
    newline: bool,
    origin: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Modes {
            cursor_keys: false,
            show_cursor: true,
            bracketed_paste: false,
            focus_events: false,
            mouse: Mouse::Off,
            sgr_mouse: false,
            alternate_scroll: true,
            reverse_screen: false,
            synchronized: false,
            keyboard: Flags::default(),
            wrap: true,
            insert: false,
            newline: false,
            origin: false,
        }
    }
}

/// What a program has asked of the keyboard, and what to go back to.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Keyboard {
    flags: Flags,
    before: Vec<Flags>,
}

impl Keyboard {
    /// A program can push for ever: the oldest go.
    const MAX: usize = 32;

    fn push(&mut self, flags: Flags) {
        if self.before.len() == Self::MAX {
            self.before.remove(0);
        }
        self.before.push(std::mem::replace(&mut self.flags, flags));
    }

    fn pop(&mut self, count: usize) {
        for _ in 0..count.min(Self::MAX + 1) {
            self.flags = self.before.pop().unwrap_or_default();
        }
    }

    fn set(&mut self, flags: u16, how: u16) {
        let old = u16::from(self.flags.bits());
        self.flags = Flags::from_bits(match how {
            1 => flags,
            2 => old | flags,
            3 => old & !flags,
            _ => return,
        });
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct Cursor {
    at: Position,
    /// The last column is written: the next character begins a new line.
    wrap: bool,
    style: Style,
    style_id: StyleId,
    /// G0 and G1 are line drawing; which of them is in use.
    drawing: [bool; 2],
    shifted: bool,
    origin: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Terminal {
    parser: Parser,
    state: State,
}

#[derive(Serialize, Deserialize)]
struct State {
    size: Size,
    main: Grid,
    alternate: Grid,
    on_alternate: bool,
    cursor: Cursor,
    /// What DECSC keeps, for each screen.
    saved: [Cursor; 2],
    /// The first and the last line that scroll.
    margins: (usize, usize),
    tabs: Vec<bool>,
    modes: Modes,
    /// For each screen, so that an editor cannot spoil the shell.
    keyboards: [Keyboard; 2],
    cursor_shape: CursorShape,
    cursor_blinks: bool,
    styles: Table<Style>,
    clusters: Table<Arc<str>>,
    colors: Colors,
    theme: Colors,
    last_char: Option<char>,
    reversals: u64,
    title: String,
    /// Titles to come back to, the last one at the end.
    titles: Vec<String>,
    // what is left for others to take is not a part of the picture
    #[serde(skip)]
    replies: Vec<u8>,
    #[serde(skip)]
    events: Vec<Event>,
}

impl Terminal {
    pub fn new(size: Size, history: usize, colors: Colors) -> Terminal {
        let size = sane(size);
        let state = State {
            size,
            main: Grid::new(size.columns, size.rows, history.min(MAX_HISTORY)),
            alternate: Grid::new(size.columns, size.rows, 0),
            on_alternate: false,
            cursor: Cursor::default(),
            saved: Default::default(),
            margins: (0, size.rows - 1),
            tabs: tabs(size.columns),
            modes: Modes::default(),
            keyboards: Default::default(),
            cursor_shape: CursorShape::default(),
            cursor_blinks: true,
            styles: Table::new(MAX_STYLES),
            clusters: Table::new(MAX_CLUSTERS),
            theme: colors.clone(),
            colors,
            last_char: None,
            reversals: 0,
            title: String::new(),
            titles: vec![],
            replies: vec![],
            events: vec![],
        };
        Terminal {
            parser: Parser::default(),
            state,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.feed(bytes, &mut self.state);
    }

    /// What the program must get back, in order.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.state.replies)
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.state.events)
    }

    pub fn size(&self) -> Size {
        self.state.size
    }

    pub fn resize(&mut self, size: Size) {
        self.state.resize(sane(size));
    }

    pub fn grid(&self) -> &Grid {
        self.state.grid()
    }

    pub fn modes(&self) -> Modes {
        Modes {
            keyboard: self.state.keyboards[usize::from(self.is_alternate())].flags,
            ..self.state.modes
        }
    }

    /// How many times the screen has been reversed (mode 5). A new number is a
    /// new reversal, even when nobody has looked in between.
    pub fn reversals(&self) -> u64 {
        self.state.reversals
    }

    pub fn is_alternate(&self) -> bool {
        self.state.on_alternate
    }

    pub fn cursor(&self) -> Position {
        self.state.cursor.at
    }

    pub fn cursor_shape(&self) -> (CursorShape, bool) {
        (self.state.cursor_shape, self.state.cursor_blinks)
    }

    pub fn colors(&self) -> &Colors {
        &self.state.colors
    }

    /// What the program calls itself (OSC 0 and 2); as a rule nothing.
    pub fn title(&self) -> &str {
        &self.state.title
    }

    /// The colours before a program has changed them.
    pub fn theme(&self) -> &Colors {
        &self.state.theme
    }

    /// Other colours of the window. Those a program has set stay.
    pub fn set_theme(&mut self, theme: Colors) {
        let State {
            colors, theme: old, ..
        } = &mut self.state;
        let pairs = [
            (&mut colors.foreground, old.foreground, theme.foreground),
            (&mut colors.background, old.background, theme.background),
            (&mut colors.cursor, old.cursor, theme.cursor),
        ];
        let palette = colors
            .palette
            .iter_mut()
            .zip(old.palette)
            .zip(theme.palette);
        let all = palette.map(|((color, old), new)| (color, old, new));
        for (color, old, new) in all.chain(pairs) {
            if *color == old {
                *color = new;
            }
        }
        self.state.theme = theme;
    }

    /// Whether a terminal that came from elsewhere can be used: whoever sent
    /// it must not be able to make it panic.
    pub(crate) fn is_sound(&self) -> bool {
        let State {
            size,
            main,
            alternate,
            cursor,
            saved,
            margins,
            tabs,
            keyboards,
            styles,
            clusters,
            title,
            titles,
            ..
        } = &self.state;
        let (columns, rows) = (size.columns, size.rows);
        let (style_count, cluster_count) = (styles.parts().0.len(), clusters.parts().0.len());
        let known = |id: StyleId| (id.0 as usize) < style_count;
        self.parser.is_sound()
            && *size == sane(*size)
            && [main, alternate].iter().all(|g| g.is_sound(columns, rows))
            && main.rows().chain(alternate.rows()).all(|row| {
                row.cells().iter().all(|cell| {
                    let glyph = match cell.glyph {
                        Glyph::Cluster(id) => (id as usize) < cluster_count,
                        _ => true,
                    };
                    glyph && known(cell.style)
                })
            })
            && [cursor, &saved[0], &saved[1]]
                .iter()
                .all(|c| c.at.x < columns && c.at.y < rows && known(c.style_id))
            && margins.0 <= margins.1
            && margins.1 < rows
            && tabs.len() == columns
            && keyboards.iter().all(|k| k.before.len() <= Keyboard::MAX)
            && titles.len() <= MAX_TITLES
            && titles
                .iter()
                .chain([title])
                .all(|t| t.chars().count() <= MAX_TITLE)
            && clusters
                .parts()
                .0
                .iter()
                .all(|text| text.chars().count() <= MAX_CLUSTER)
    }

    pub fn style(&self, id: StyleId) -> &Style {
        self.state.styles.get(id.0)
    }

    /// The text of a cluster.
    pub fn cluster(&self, id: u32) -> &Arc<str> {
        self.state.clusters.get(id)
    }

    /// The text from one place to another, both within; lines as numbered by
    /// `Grid::line`. Lines that were broken only for the width are one line.
    pub fn text(&self, from: (u64, usize), to: (u64, usize)) -> String {
        let mut out = String::new();
        for number in from.0..=to.0 {
            let Some(row) = self.grid().line(number) else {
                continue;
            };
            let start = if number == from.0 { from.1 } else { 0 };
            let end = if number == to.0 { to.1 + 1 } else { usize::MAX };
            self.row_text(row, start, end.min(row.used()), &mut out);
            if number != to.0 && !row.wrapped {
                out.push('\n');
            }
        }
        out
    }

    fn row_text(&self, row: &Row, from: usize, to: usize, out: &mut String) {
        for x in from..to {
            let cell = row.get(x);
            match cell.glyph {
                _ if !cell.part.is_first() => {}
                Glyph::Empty => out.push(' '),
                Glyph::Char(c) => out.push(c),
                Glyph::Cluster(id) => out.push_str(self.cluster(id)),
            }
        }
    }
}

fn sane(size: Size) -> Size {
    Size {
        columns: size.columns.clamp(2, 4096),
        rows: size.rows.clamp(1, 4096),
        ..size
    }
}

fn tabs(columns: usize) -> Vec<bool> {
    (0..columns).map(|x| x % 8 == 0 && x > 0).collect()
}

/// Marks that turn the direction of text: a title could look like another.
fn turns_text(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Can `c` belong to the character before it? A quick no for nearly all text.
fn may_join(c: char, width: usize, before: Glyph) -> bool {
    width == 0
        || matches!(before, Glyph::Cluster(_))
        || matches!(c, '\u{1f1e6}'..='\u{1f1ff}' | '\u{1f3fb}'..='\u{1f3ff}')
}

fn line_drawing(c: char) -> char {
    const DRAWN: [char; 31] = [
        '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─',
        '⎼', '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
    ];
    match c {
        '_' => ' ',
        '`'..='~' => DRAWN[c as usize - '`' as usize],
        _ => c,
    }
}

impl State {
    fn grid(&self) -> &Grid {
        if self.on_alternate {
            &self.alternate
        } else {
            &self.main
        }
    }

    fn grid_mut(&mut self) -> &mut Grid {
        if self.on_alternate {
            &mut self.alternate
        } else {
            &mut self.main
        }
    }

    fn row(&mut self) -> &mut Row {
        let y = self.cursor.at.y;
        self.grid_mut().row_mut(y)
    }

    /// What erasing leaves: the background of the current style.
    fn blank(&mut self) -> Cell {
        let background = self.cursor.style.background;
        if background == Color::Default {
            return Cell::default();
        }
        let style = self.style_id(Style {
            background,
            ..Style::default()
        });
        Cell {
            style,
            ..Cell::default()
        }
    }

    fn style_id(&mut self, style: Style) -> StyleId {
        if style == Style::default() {
            return StyleId::default();
        }
        if let Some(id) = self.styles.find(&style) {
            return StyleId(id);
        }
        if self.styles.is_full() {
            self.collect();
        }
        StyleId(self.styles.add(style).unwrap_or(0))
    }

    fn cluster_glyph(&mut self, text: &str) -> Option<Glyph> {
        if let Some(id) = self.clusters.find(text) {
            return Some(Glyph::Cluster(id));
        }
        if self.clusters.is_full() {
            self.collect();
        }
        self.clusters.add(text.into()).map(Glyph::Cluster)
    }

    /// Forgets styles and clusters no cell has any more.
    fn collect(&mut self) {
        let mut styles = self.styles.marks();
        let mut clusters = self.clusters.marks();
        for cell in self
            .main
            .rows()
            .chain(self.alternate.rows())
            .flat_map(Row::cells)
        {
            styles[cell.style.0 as usize] = true;
            if let Glyph::Cluster(id) = cell.glyph {
                clusters[id as usize] = true;
            }
        }
        for cursor in [&self.cursor, &self.saved[0], &self.saved[1]] {
            styles[cursor.style_id.0 as usize] = true;
        }
        self.styles.collect(&styles);
        self.clusters.collect(&clusters);
    }

    fn resize(&mut self, size: Size) {
        let (columns, rows) = (size.columns, size.rows);
        if (columns, rows) != (self.size.columns, self.size.rows) {
            // the cursor of the screen that is not shown waits in `saved`
            let (main, alternate) = if self.on_alternate {
                (&mut self.saved[0].at, &mut self.cursor.at)
            } else {
                (&mut self.cursor.at, &mut self.saved[1].at)
            };
            *main = self.main.resize(columns, rows, *main, true);
            *alternate = self.alternate.resize(columns, rows, *alternate, false);
            self.cursor.wrap = false;
            for saved in &mut self.saved {
                saved.wrap = false;
                saved.at.x = saved.at.x.min(columns - 1);
                saved.at.y = saved.at.y.min(rows - 1);
            }
            self.margins = (0, rows - 1);
            self.tabs = tabs(columns);
        }
        self.size = size;
    }

    fn reply(&mut self, reply: Reply) {
        // nobody reads: a program must not fill the memory with answers
        if self.replies.len() < 1 << 16 {
            reply.write(&mut self.replies);
        }
    }

    fn event(&mut self, event: Event) {
        if self.events.len() < MAX_EVENTS && self.events.last() != Some(&event) {
            self.events.push(event);
        }
    }

    // ---- text ----

    fn put_ascii(&mut self, mut text: &[u8]) {
        let columns = self.size.columns;
        if let Some(&last) = text.last() {
            self.last_char = Some(char::from(last));
        }
        while !text.is_empty() {
            self.wrap_if_due();
            let (x, style) = (self.cursor.at.x, self.cursor.style_id);
            let fits = text.len().min(columns - x);
            let (now, rest) = text.split_at(fits);
            if self.modes.insert {
                let blank = self.blank();
                self.row().insert(x, fits, columns, blank);
            }
            self.row().put_ascii(x, now, style);
            self.advance(fits);
            text = rest;
            if !self.modes.wrap && !rest.is_empty() {
                // all the rest lands on the last column
                text = &rest[rest.len() - 1..];
                self.row().put_ascii(columns - 1, text, style);
                return;
            }
        }
    }

    fn wrap_if_due(&mut self) {
        if std::mem::take(&mut self.cursor.wrap) && self.modes.wrap {
            self.row().wrapped = true;
            self.cursor.at.x = 0;
            self.line_feed();
        }
    }

    fn advance(&mut self, width: usize) {
        let x = self.cursor.at.x + width;
        self.cursor.wrap = x >= self.size.columns;
        self.cursor.at.x = x.min(self.size.columns - 1);
    }

    fn put_char(&mut self, c: char) {
        let Some(width) = c.width() else {
            return; // C1 controls: nobody sends them in UTF-8 on purpose
        };
        let columns = self.size.columns;
        let before = match self.cursor.wrap {
            true => Some(self.cursor.at.x),
            false => self.cursor.at.x.checked_sub(1),
        };
        if let Some(x) = before {
            let cell = self.row().get(x);
            if cell.glyph != Glyph::Empty && may_join(c, width, cell.glyph) && self.join(c, x) {
                return;
            }
        }
        if width == 0 {
            return; // a mark with nothing to stand on
        }
        // half of a flag is as wide as the flag
        let is_flag = matches!(c, '\u{1f1e6}'..='\u{1f1ff}');
        let width = if is_flag { 2 } else { width.min(2) };
        if self.modes.wrap && self.cursor.at.x + width > columns {
            self.cursor.wrap = true;
        }
        self.wrap_if_due();
        self.cursor.at.x = self.cursor.at.x.min(columns - width);
        let (x, style) = (self.cursor.at.x, self.cursor.style_id);
        if self.modes.insert {
            let blank = self.blank();
            self.row().insert(x, width, columns, blank);
        }
        self.row().put(x, Glyph::Char(c), width as u8, style);
        self.advance(width);
        self.last_char = Some(c);
    }

    /// Adds `c` to the character at `x`, if together they are one.
    fn join(&mut self, c: char, x: usize) -> bool {
        let cell = self.row().get(x);
        let mut text = match cell.glyph {
            Glyph::Empty => return false,
            Glyph::Char(before) => String::from(before),
            Glyph::Cluster(id) => self.clusters.get(id).to_string(),
        };
        text.push(c);
        if text.graphemes(true).nth(1).is_some() {
            return false;
        }
        if text.chars().count() > MAX_CLUSTER {
            return true; // swallowed: no one can read it anyway
        }
        let Some(glyph) = self.cluster_glyph(&text) else {
            return true;
        };
        let start = x - usize::from(cell.part.offset().0);
        let old = usize::from(cell.part.width());
        // a variation selector can make the character wide or narrow
        let mut width = text.width().clamp(1, 2);
        if start + width > self.size.columns {
            width = old;
        }
        if width < old {
            self.row().erase(start, start + old, Cell::default());
        }
        self.row().put(start, glyph, width as u8, cell.style);
        self.cursor.at.x = start;
        self.advance(width);
        true
    }

    // ---- moving ----

    fn line_feed(&mut self) {
        let (top, bottom) = self.margins;
        if self.cursor.at.y == bottom {
            let blank = self.blank();
            self.grid_mut().scroll_up(top, bottom, 1, blank);
        } else if self.cursor.at.y + 1 < self.size.rows {
            self.cursor.at.y += 1;
        }
    }

    fn reverse_line_feed(&mut self) {
        let (top, bottom) = self.margins;
        if self.cursor.at.y == top {
            let blank = self.blank();
            self.grid_mut().scroll_down(top, bottom, 1, blank);
        } else {
            self.cursor.at.y = self.cursor.at.y.saturating_sub(1);
        }
    }

    /// Puts the cursor to a place counted from 0, within the margins in the
    /// origin mode.
    fn go_to(&mut self, x: usize, y: usize) {
        let (top, bottom) = match self.modes.origin {
            true => self.margins,
            false => (0, self.size.rows - 1),
        };
        self.cursor.at = Position {
            x: x.min(self.size.columns - 1),
            y: (top + y).min(bottom),
        };
        self.cursor.wrap = false;
    }

    fn go_to_column(&mut self, x: usize) {
        self.cursor.at.x = x.min(self.size.columns - 1);
        self.cursor.wrap = false;
    }

    /// Up and down stop at the margins, if the cursor is between them.
    fn move_vertically(&mut self, count: isize) {
        let (top, bottom) = self.margins;
        let y = self.cursor.at.y;
        let low = if y >= top { top } else { 0 };
        let high = if y <= bottom {
            bottom
        } else {
            self.size.rows - 1
        };
        self.cursor.at.y = y.saturating_add_signed(count).clamp(low, high);
        self.cursor.wrap = false;
    }

    fn tab(&mut self, count: u16, forward: bool) {
        for _ in 0..count.min(1000) {
            let x = self.cursor.at.x;
            let next = if forward {
                (x + 1..self.size.columns).find(|&x| self.tabs[x])
            } else {
                (0..x).rev().find(|&x| self.tabs[x])
            };
            let edge = if forward { self.size.columns - 1 } else { 0 };
            self.cursor.at.x = next.unwrap_or(edge);
        }
        self.cursor.wrap = false;
    }

    // ---- erasing ----

    fn erase_screen(&mut self, what: u16) {
        let Position { x, y } = self.cursor.at;
        let (columns, rows) = (self.size.columns, self.size.rows);
        let blank = self.blank();
        let grid = self.grid_mut();
        let lines = match what {
            0 => {
                grid.row_mut(y).erase(x, columns, blank);
                y + 1..rows
            }
            1 => {
                grid.row_mut(y).erase(0, x + 1, blank);
                0..y
            }
            2 => 0..rows,
            3 => return grid.clear_history(),
            22 => return grid.push_screen(blank),
            _ => return,
        };
        for y in lines {
            let row = grid.row_mut(y);
            row.erase(0, columns, blank);
            row.wrapped = false;
        }
    }

    fn erase_line(&mut self, what: u16) {
        let (x, columns) = (self.cursor.at.x, self.size.columns);
        let (from, to) = match what {
            0 => (x, columns),
            1 => (0, x + 1),
            2 => (0, columns),
            _ => return,
        };
        let blank = self.blank();
        let row = self.row();
        row.erase(from, to, blank);
        if to == columns {
            row.wrapped = false;
        }
        self.cursor.wrap = false;
    }

    /// IL and DL work from the cursor's line to the bottom margin.
    fn shift_lines(&mut self, count: usize, down: bool) {
        let (top, bottom) = self.margins;
        let y = self.cursor.at.y;
        if y < top || y > bottom {
            return;
        }
        let blank = self.blank();
        let grid = self.grid_mut();
        if down {
            grid.scroll_down(y, bottom, count, blank);
        } else if y > 0 {
            grid.scroll_up(y, bottom, count, blank);
        } else {
            // deleted lines are not history
            for _ in 0..count.min(bottom + 1) {
                grid.rotate_up(bottom, blank);
            }
        }
        self.cursor.at.x = 0;
        self.cursor.wrap = false;
    }

    // ---- modes ----

    fn save_cursor(&mut self) {
        self.cursor.origin = self.modes.origin;
        self.saved[usize::from(self.on_alternate)] = self.cursor;
    }

    fn restore_cursor(&mut self) {
        self.cursor = self.saved[usize::from(self.on_alternate)];
        // the number may have been collected and given to another style
        self.cursor.style_id = self.style_id(self.cursor.style);
        self.modes.origin = self.cursor.origin;
    }

    fn switch_screen(&mut self, alternate: bool) {
        if self.on_alternate != alternate {
            self.on_alternate = alternate;
            self.margins = (0, self.size.rows - 1);
        }
    }

    fn keyboard(&mut self) -> &mut Keyboard {
        &mut self.keyboards[usize::from(self.on_alternate)]
    }

    fn set_mode(&mut self, private: bool, mode: u16, on: bool) {
        if let Some(flag) = self.flag(private, mode) {
            *flag = on;
            match mode {
                5 if private && on => self.reversals += 1,
                6 if private => self.go_to(0, 0),
                _ => {}
            }
            return;
        }
        if !private {
            return;
        }
        let mouse = |kind| if on { kind } else { Mouse::Off };
        match mode {
            1000 => self.modes.mouse = mouse(Mouse::Buttons),
            1002 => self.modes.mouse = mouse(Mouse::Drag),
            1003 => self.modes.mouse = mouse(Mouse::Motion),
            47 | 1047 => self.switch_screen(on),
            1048 if on => self.save_cursor(),
            1048 => self.restore_cursor(),
            1049 if on && !self.on_alternate => {
                self.save_cursor();
                self.switch_screen(true);
                self.erase_screen(2);
            }
            1049 if !on && self.on_alternate => {
                self.switch_screen(false);
                self.restore_cursor();
            }
            _ => {}
        }
    }

    /// The modes that are nothing but a flag.
    fn flag(&mut self, private: bool, mode: u16) -> Option<&mut bool> {
        let modes = &mut self.modes;
        Some(match (private, mode) {
            (false, 4) => &mut modes.insert,
            (false, 20) => &mut modes.newline,
            (true, 1) => &mut modes.cursor_keys,
            (true, 5) => &mut modes.reverse_screen,
            (true, 6) => &mut modes.origin,
            (true, 7) => &mut modes.wrap,
            (true, 12) => &mut self.cursor_blinks,
            (true, 25) => &mut modes.show_cursor,
            (true, 1004) => &mut modes.focus_events,
            (true, 1006) => &mut modes.sgr_mouse,
            (true, 1007) => &mut modes.alternate_scroll,
            (true, 2004) => &mut modes.bracketed_paste,
            (true, 2026) => &mut modes.synchronized,
            _ => return None,
        })
    }

    fn report_mode(&mut self, private: bool, mode: u16) {
        let on = match (private, mode) {
            (true, 1000) => Some(self.modes.mouse == Mouse::Buttons),
            (true, 1002) => Some(self.modes.mouse == Mouse::Drag),
            (true, 1003) => Some(self.modes.mouse == Mouse::Motion),
            (true, 47 | 1047 | 1049) => Some(self.on_alternate),
            _ => self.flag(private, mode).copied(),
        };
        let state = match on {
            None => ModeState::Unknown,
            Some(true) => ModeState::Set,
            Some(false) => ModeState::Reset,
        };
        self.reply(Reply::Mode {
            private,
            mode,
            state,
        });
    }

    fn report_size(&mut self, kind: u16) {
        let size = self.size;
        let (columns, rows) = (size.columns as u32, size.rows as u32);
        let (height, width) = match kind {
            14 => (rows * size.cell_height, columns * size.cell_width),
            16 => (size.cell_height, size.cell_width),
            18 => (rows, columns),
            _ => return,
        };
        self.reply(Reply::Size {
            kind,
            height,
            width,
        });
    }

    fn reset(&mut self) {
        self.switch_screen(false);
        self.modes = Modes::default();
        self.keyboards = Default::default();
        self.cursor = Cursor::default();
        self.saved = Default::default();
        self.margins = (0, self.size.rows - 1);
        self.tabs = tabs(self.size.columns);
        self.cursor_shape = CursorShape::default();
        self.cursor_blinks = true;
        self.colors = self.theme.clone();
        self.erase_screen(2);
    }

    // ---- OSC ----

    fn osc(&mut self, data: &[u8]) {
        let Ok(text) = std::str::from_utf8(data) else {
            return;
        };
        let (code, rest) = text.split_once(';').unwrap_or((text, ""));
        let Ok(code) = code.parse::<u16>() else {
            return;
        };
        match code {
            0 | 2 => {
                let title = rest.chars().filter(|&c| !c.is_control() && !turns_text(c));
                self.title = title.take(MAX_TITLE).collect();
                self.event(Event::Title);
            }
            4 => {
                let mut parts = rest.split(';');
                while let (Some(index), Some(value)) = (parts.next(), parts.next()) {
                    let Ok(index) = index.parse::<u8>() else {
                        continue;
                    };
                    let color = self.colors.palette[usize::from(index)];
                    if value == "?" {
                        self.reply(Reply::PaletteColor { index, color });
                    } else if let Some(color) = parse_color(value) {
                        self.colors.palette[usize::from(index)] = color;
                    }
                }
            }
            10..=12 => {
                // one more value is the next colour
                for (code, value) in (code..=12).zip(rest.split(';')) {
                    let place = self.color(code);
                    let color = *place;
                    if value == "?" {
                        self.reply(Reply::Color { code, color });
                    } else if let Some(color) = parse_color(value) {
                        *place = color;
                    }
                }
            }
            52 => {
                let Some((where_to, data)) = rest.split_once(';') else {
                    return;
                };
                // "?" asks for the clipboard and is no base64: no answer
                if let Some(bytes) = decode_base64(data)
                    && let Ok(text) = String::from_utf8(bytes)
                {
                    let primary = where_to == "p";
                    self.event(Event::Copy { text, primary });
                }
            }
            104 if rest.is_empty() => self.colors.palette = self.theme.palette,
            104 => {
                for index in rest.split(';').filter_map(|i| i.parse::<u8>().ok()) {
                    let index = usize::from(index);
                    self.colors.palette[index] = self.theme.palette[index];
                }
            }
            110 => self.colors.foreground = self.theme.foreground,
            111 => self.colors.background = self.theme.background,
            112 => self.colors.cursor = self.theme.cursor,
            _ => {}
        }
    }

    fn color(&mut self, code: u16) -> &mut Rgb {
        match code {
            10 => &mut self.colors.foreground,
            11 => &mut self.colors.background,
            _ => &mut self.colors.cursor,
        }
    }
}

/// `rgb:ff/80/00`, `rgb:ffff/8080/0000` or `#ff8000`.
pub fn parse_color(text: &str) -> Option<Rgb> {
    let part = |s: &str| {
        let value = u32::from_str_radix(s, 16).ok()?;
        let most = (1u32 << (4 * s.len().min(4))) - 1;
        (s.len() <= 4).then_some((value * 255 / most) as u8)
    };
    if let Some(hex) = text.strip_prefix('#') {
        if hex.len() != 6 || !hex.is_ascii() {
            return None;
        }
        return Some(Rgb(part(&hex[..2])?, part(&hex[2..4])?, part(&hex[4..])?));
    }
    let mut parts = text.strip_prefix("rgb:")?.split('/');
    let color = Rgb(
        part(parts.next()?)?,
        part(parts.next()?)?,
        part(parts.next()?)?,
    );
    parts.next().is_none().then_some(color)
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut bits, mut count) = (0u32, 0);
    for b in text.trim_end_matches('=').bytes() {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

impl Handler for State {
    fn print(&mut self, text: &str) {
        let drawing = self.cursor.drawing[usize::from(self.cursor.shifted)];
        if drawing {
            return text.chars().for_each(|c| self.put_char(line_drawing(c)));
        }
        let mut rest = text;
        while !rest.is_empty() {
            let bytes = rest.as_bytes();
            let ascii = match rest.is_ascii() {
                true => bytes.len(),
                false => bytes.iter().position(|b| !b.is_ascii()).unwrap_or(0),
            };
            let (now, after) = rest.split_at(ascii);
            self.put_ascii(now.as_bytes());
            let mut chars = after.char_indices();
            rest = "";
            for (i, c) in &mut chars {
                if c.is_ascii() {
                    rest = &after[i..];
                    break;
                }
                self.put_char(c);
            }
        }
    }

    fn control(&mut self, byte: u8) {
        match byte {
            0x07 => self.event(Event::Bell),
            0x08 => self.go_to_column(self.cursor.at.x.saturating_sub(1)),
            b'\t' => self.tab(1, true),
            b'\n' | 0x0b | 0x0c => {
                self.line_feed();
                if self.modes.newline {
                    self.cursor.at.x = 0;
                }
                self.cursor.wrap = false;
            }
            b'\r' => self.go_to_column(0),
            0x0e => self.cursor.shifted = true,
            0x0f => self.cursor.shifted = false,
            _ => {}
        }
    }

    fn escape(&mut self, intermediate: u8, last: u8) {
        match (intermediate, last) {
            (0, b'7') => self.save_cursor(),
            (0, b'8') => self.restore_cursor(),
            (0, b'D') => self.line_feed(),
            (0, b'E') => {
                self.line_feed();
                self.go_to_column(0);
            }
            (0, b'H') => self.tabs[self.cursor.at.x] = true,
            (0, b'M') => self.reverse_line_feed(),
            (0, b'c') => self.reset(),
            (b'(', set) => self.cursor.drawing[0] = set == b'0',
            (b')', set) => self.cursor.drawing[1] = set == b'0',
            (b'#', b'8') => {
                let text = vec![b'E'; self.size.columns];
                for y in 0..self.size.rows {
                    self.grid_mut()
                        .row_mut(y)
                        .put_ascii(0, &text, StyleId::default());
                }
                self.go_to(0, 0);
            }
            _ => {}
        }
    }

    fn csi(&mut self, csi: &Csi) {
        let one = csi.get(0, 1);
        let count = usize::from(one);
        let (x, columns) = (self.cursor.at.x, self.size.columns);
        match (csi.prefix, csi.intermediate, csi.last) {
            (0, 0, b'm') => {
                self.cursor.style.apply(csi);
                self.cursor.style_id = self.style_id(self.cursor.style);
            }
            (0, 0, b'H' | b'f') => {
                self.go_to(usize::from(csi.get(1, 1)) - 1, count - 1);
            }
            (0, 0, b'A') => self.move_vertically(-(count as isize)),
            (0, 0, b'B' | b'e') => self.move_vertically(count as isize),
            (0, 0, b'C' | b'a') => self.go_to_column(x + count),
            (0, 0, b'D') => self.go_to_column(x.saturating_sub(count)),
            (0, 0, b'E') => {
                self.move_vertically(count as isize);
                self.go_to_column(0);
            }
            (0, 0, b'F') => {
                self.move_vertically(-(count as isize));
                self.go_to_column(0);
            }
            (0, 0, b'G' | b'`') => self.go_to_column(count - 1),
            (0, 0, b'd') => self.go_to(x, count - 1),
            (0 | b'?', 0, b'J') => self.erase_screen(csi.get(0, 0)),
            (0 | b'?', 0, b'K') => self.erase_line(csi.get(0, 0)),
            (0, 0, b'X') => {
                let blank = self.blank();
                self.row().erase(x, (x + count).min(columns), blank);
                self.cursor.wrap = false;
            }
            (0, 0, b'@') => {
                let blank = self.blank();
                self.row().insert(x, count, columns, blank);
                self.cursor.wrap = false;
            }
            (0, 0, b'P') => {
                let blank = self.blank();
                self.row().delete(x, count, columns, blank);
                self.cursor.wrap = false;
            }
            (0, 0, b'L') => self.shift_lines(count, true),
            (0, 0, b'M') => self.shift_lines(count, false),
            (0, 0, b'S') => {
                let ((top, bottom), blank) = (self.margins, self.blank());
                self.grid_mut().scroll_up(top, bottom, count, blank);
            }
            (0, 0, b'T' | b'^') => {
                let ((top, bottom), blank) = (self.margins, self.blank());
                self.grid_mut().scroll_down(top, bottom, count, blank);
            }
            (0, 0, b'I') => self.tab(one, true),
            (0, 0, b'Z') => self.tab(one, false),
            (0, 0, b'g') => match csi.get(0, 0) {
                0 => self.tabs[x] = false,
                3 => self.tabs.fill(false),
                _ => {}
            },
            (0, 0, b'b') => {
                if let Some(c) = self.last_char {
                    // no more than fills the screen
                    let most = columns * self.size.rows;
                    for _ in 0..count.min(most) {
                        self.put_char(c);
                    }
                }
            }
            (0, 0, b'r') => {
                let rows = self.size.rows;
                let top = count - 1;
                let bottom = usize::from(csi.get(1, u16::MAX)).min(rows) - 1;
                if top < bottom {
                    self.margins = (top, bottom);
                    self.go_to(0, 0);
                }
            }
            (0, 0, b's') => self.save_cursor(),
            (0, 0, b'u') => self.restore_cursor(),
            (b'?', 0, b'u') => {
                let flags = self.keyboard().flags;
                self.reply(Reply::KeyboardFlags(flags));
            }
            (b'>', 0, b'u') => self.keyboard().push(Flags::from_bits(csi.get(0, 0))),
            (b'<', 0, b'u') => self.keyboard().pop(count),
            (b'=', 0, b'u') => {
                let (flags, how) = (csi.get(0, 0), csi.get(1, 1));
                self.keyboard().set(flags, how);
            }
            (0 | b'?', 0, b'h' | b'l') => {
                for group in csi.groups() {
                    self.set_mode(csi.prefix != 0, group[0], csi.last == b'h');
                }
            }
            (0 | b'?', b'$', b'p') => self.report_mode(csi.prefix != 0, csi.get(0, 0)),
            (0, 0, b'c') => self.reply(Reply::DeviceAttributes),
            (b'>', 0, b'c') => self.reply(Reply::SecondaryAttributes),
            (b'>', 0, b'q') => self.reply(Reply::Version),
            (0, 0, b'n') => match one {
                5 => self.reply(Reply::Status),
                6 => {
                    let top = if self.modes.origin { self.margins.0 } else { 0 };
                    self.reply(Reply::CursorPosition {
                        row: self.cursor.at.y.saturating_sub(top) + 1,
                        column: x + 1,
                    });
                }
                _ => {}
            },
            // 0 is the title and the name of the icon, 2 the title alone
            (0, 0, b't') if matches!(csi.get(0, 0), 22 | 23) => {
                match (csi.get(0, 0), csi.get(1, 0)) {
                    (22, 0 | 2) => {
                        if self.titles.len() == MAX_TITLES {
                            self.titles.remove(0);
                        }
                        self.titles.push(self.title.clone());
                    }
                    (23, 0 | 2) => {
                        if let Some(title) = self.titles.pop() {
                            self.title = title;
                            self.event(Event::Title);
                        }
                    }
                    _ => {}
                }
            }
            (0, 0, b't') => self.report_size(csi.get(0, 0)),
            (0, b' ', b'q') => {
                let shape = csi.get(0, 0);
                self.cursor_shape = match shape {
                    0..=2 => CursorShape::Block,
                    3 | 4 => CursorShape::Underline,
                    5 | 6 => CursorShape::Beam,
                    _ => return,
                };
                self.cursor_blinks = shape == 0 || shape % 2 == 1;
            }
            (0, b'!', b'p') => {
                // a soft reset leaves the text alone
                self.modes = Modes::default();
                self.margins = (0, self.size.rows - 1);
                let at = self.cursor.at;
                self.cursor = Cursor {
                    at,
                    ..Cursor::default()
                };
            }
            _ => {}
        }
    }

    fn string(&mut self, kind: StringKind, data: &[u8]) {
        match kind {
            StringKind::Osc => self.osc(data),
            StringKind::Dcs if data.starts_with(b"+q") => self.reply(Reply::UnknownCapability),
            StringKind::Dcs if data.starts_with(b"$q") => self.reply(Reply::UnknownSetting),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
