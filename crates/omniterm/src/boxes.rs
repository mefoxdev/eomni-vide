//! Lines, blocks and the signs of Powerline, drawn by ourselves.
//!
//! A font draws them like letters: smoothed, with coloured edges, and not quite
//! as large as a cell. Next to each other they show seams. Here they are made
//! of whole pixels of the screen, so that a line goes on from cell to cell.
//! Only what is slanted or round is smoothed, by how much of a pixel it covers.
//!
//! A line is a rectangle or two, and goes to the screen as such. A shape of many
//! pieces goes there as a mask, made of them once and kept like a letter: see
//! [`mask`].

use std::fmt::Write;
use std::ops::Range;

/// A rectangle in a cell, in pixels of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    /// How much of it is covered: 255 is all.
    pub cover: u8,
}

/// The lines from the middle of a cell to its sides: up, right, down and left,
/// one digit for each. 1 is a light line, 2 a heavy one, 3 a double one. From
/// the names of the characters U+2500 to U+257F; those with 0 are of other
/// kinds.
const ARMS: [u16; 128] = [
    0x0101, 0x0202, 0x1010, 0x2020, 0, 0, 0, 0, // ─━│┃┄┅┆┇
    0, 0, 0, 0, 0x0110, 0x0210, 0x0120, 0x0220, // ┈┉┊┋┌┍┎┏
    0x0011, 0x0012, 0x0021, 0x0022, 0x1100, 0x1200, 0x2100,
    0x2200, // ┐┑┒┓└┕┖┗
    0x1001, 0x1002, 0x2001, 0x2002, 0x1110, 0x1210, 0x2110,
    0x1120, // ┘┙┚┛├┝┞┟
    0x2120, 0x2210, 0x1220, 0x2220, 0x1011, 0x1012, 0x2011,
    0x1021, // ┠┡┢┣┤┥┦┧
    0x2021, 0x2012, 0x1022, 0x2022, 0x0111, 0x0112, 0x0211,
    0x0212, // ┨┩┪┫┬┭┮┯
    0x0121, 0x0122, 0x0221, 0x0222, 0x1101, 0x1102, 0x1201,
    0x1202, // ┰┱┲┳┴┵┶┷
    0x2101, 0x2102, 0x2201, 0x2202, 0x1111, 0x1112, 0x1211,
    0x1212, // ┸┹┺┻┼┽┾┿
    0x2111, 0x1121, 0x2121, 0x2112, 0x2211, 0x1122, 0x1221,
    0x2212, // ╀╁╂╃╄╅╆╇
    0x1222, 0x2122, 0x2221, 0x2222, 0, 0, 0, 0, // ╈╉╊╋╌╍╎╏
    0x0303, 0x3030, 0x0310, 0x0130, 0x0330, 0x0013, 0x0031,
    0x0033, // ═║╒╓╔╕╖╗
    0x1300, 0x3100, 0x3300, 0x1003, 0x3001, 0x3003, 0x1310,
    0x3130, // ╘╙╚╛╜╝╞╟
    0x3330, 0x1013, 0x3031, 0x3033, 0x0313, 0x0131, 0x0333,
    0x1303, // ╠╡╢╣╤╥╦╧
    0x3101, 0x3303, 0x1313, 0x3131, 0x3333, 0, 0, 0, // ╨╩╪╫╬╭╮╯
    0, 0, 0, 0, 0x0001, 0x1000, 0x0100, 0x0010, // ╰╱╲╳╴╵╶╷
    0x0002, 0x2000, 0x0200, 0x0020, 0x0201, 0x1020, 0x0102,
    0x2010, // ╸╹╺╻╼╽╾╿
];

pub fn is_drawn(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}' | '\u{e0b0}'..='\u{e0bf}')
}

/// What a character is made of in a cell of this size. Nothing, if it is not
/// one of these.
pub fn draw(c: char, width: i32, height: i32) -> Vec<Part> {
    let cell = Cell::new(width, height);
    match c {
        '\u{2500}'..='\u{257f}' => match (ARMS[c as usize - 0x2500], c) {
            (0, _) => cell.other_line(c),
            (arms, _) => cell.lines(arms),
        },
        '\u{2580}'..='\u{259f}' => cell.block(c),
        '\u{e0b0}'..='\u{e0bf}' => cell.powerline(c),
        _ => vec![],
    }
}

/// The same pieces as a picture in SVG, which GPUI makes a mask of.
pub fn mask(parts: &[Part], width: i32, height: i32) -> String {
    let mut out = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" shape-rendering="crispEdges">"#
    );
    for part in parts {
        let (across, down) = (part.right - part.left, part.bottom - part.top);
        let cover = f32::from(part.cover) / 255.;
        _ = write!(
            out,
            r#"<rect x="{}" y="{}" width="{across}" height="{down}" fill-opacity="{cover:.4}"/>"#,
            part.left, part.top
        );
    }
    out + "</svg>"
}

/// Pieces that go on in one line are one.
fn joined(parts: Vec<Part>) -> Vec<Part> {
    let mut done: Vec<Part> = vec![];
    for new in parts {
        let old = done.iter_mut().find(|old| {
            let across = (old.top, old.bottom) == (new.top, new.bottom)
                && old.left <= new.right
                && new.left <= old.right;
            let down = (old.left, old.right) == (new.left, new.right)
                && old.top <= new.bottom
                && new.top <= old.bottom;
            across || down
        });
        match old {
            Some(old) => {
                *old = Part {
                    left: old.left.min(new.left),
                    top: old.top.min(new.top),
                    right: old.right.max(new.right),
                    bottom: old.bottom.max(new.bottom),
                    ..new
                }
            }
            None => done.push(new),
        }
    }
    done
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Arm {
    None,
    Light,
    Heavy,
    Double,
}

impl Arm {
    /// `place` counts the digits from the right.
    fn of(arms: u16, place: u16) -> Arm {
        match arms >> (4 * place) & 0xf {
            1 => Arm::Light,
            2 => Arm::Heavy,
            3 => Arm::Double,
            _ => Arm::None,
        }
    }
}

struct Cell {
    width: i32,
    height: i32,
    /// A light line is so thick, and a heavy one has so much more on each side.
    light: i32,
    more: i32,
    /// Where the light lines are: the first pixel across and down.
    x: i32,
    y: i32,
}

impl Cell {
    fn new(width: i32, height: i32) -> Cell {
        // by the width, which is the smaller one: all lines are equally thick
        let light = ((width + 5) / 10).max(1);
        Cell {
            width,
            height,
            light,
            more: (light / 2).max(1),
            x: (width - light) / 2,
            y: (height - light) / 2,
        }
    }

    fn part(&self, across: Range<i32>, down: Range<i32>) -> Option<Part> {
        let part = Part {
            left: across.start.max(0),
            top: down.start.max(0),
            right: across.end.min(self.width),
            bottom: down.end.min(self.height),
            cover: 255,
        };
        (part.left < part.right && part.top < part.bottom).then_some(part)
    }

    // ---- lines ----

    fn lines(&self, arms: u16) -> Vec<Part> {
        let [left, down, right, up] = [0, 1, 2, 3].map(|place| Arm::of(arms, place));
        let mut parts = vec![];
        // `along`: from the end of the arm at the side of the cell to where it
        // meets the others
        let mut arm = |own, sides: [Arm; 2], opposite, is_across: bool, is_first: bool| {
            let (size, middle, own_middle) = match is_across {
                true => (self.width, self.x, self.y),
                false => (self.height, self.y, self.x),
            };
            for (band, reach) in self.bands(own, sides, opposite) {
                let along = match is_first {
                    true => 0..middle + self.light + reach,
                    false => middle - reach..size,
                };
                let band = own_middle + band.start..own_middle + band.end;
                parts.extend(match is_across {
                    true => self.part(along, band),
                    false => self.part(band, along),
                });
            }
        };
        arm(left, [up, down], right, true, true);
        arm(right, [up, down], left, true, false);
        arm(up, [left, right], down, false, true);
        arm(down, [left, right], up, false, false);
        joined(parts)
    }

    /// The bands an arm is made of, across it and from the middle, each with
    /// how far it reaches over the light line that would cross it. Below zero:
    /// it stops before that.
    ///
    /// `sides`: the arms that leave to the one side and to the other.
    fn bands(&self, own: Arm, sides: [Arm; 2], opposite: Arm) -> Vec<(Range<i32>, i32)> {
        let (light, more) = (self.light, self.more);
        let doubles = sides.iter().filter(|side| **side == Arm::Double).count();
        let reach = match doubles {
            // it goes through a double line, or ends at the nearer half of it
            2 if opposite == Arm::None => -light,
            2 => 0,
            // it is the foot of the two halves
            1 => light,
            // it fills the corner with the thicker one
            _ if sides.contains(&Arm::Heavy) => more,
            _ => 0,
        };
        match own {
            Arm::None => vec![],
            Arm::Light => vec![(0..light, reach)],
            Arm::Heavy => vec![(-more..light + more, reach)],
            Arm::Double => {
                let half = |near, far| match (near, far) {
                    (Arm::Double, _) => -light,
                    (Arm::None, Arm::Double) => light,
                    _ => 0,
                };
                let [first, second] = sides;
                vec![
                    (-light..0, half(first, second)),
                    (light..2 * light, half(second, first)),
                ]
            }
        }
    }

    /// Lines that are broken, round or slanted.
    fn other_line(&self, c: char) -> Vec<Part> {
        let thick = f64::from(self.light);
        let slash = [(0., 1.), (1., 0.)];
        let backslash = [(0., 0.), (1., 1.)];
        match c {
            '\u{2571}' => self.smooth(|x, y| self.is_on(slash, x, y, thick)),
            '\u{2572}' => self.smooth(|x, y| self.is_on(backslash, x, y, thick)),
            '\u{2573}' => self.smooth(|x, y| {
                self.is_on(slash, x, y, thick) || self.is_on(backslash, x, y, thick)
            }),
            '\u{256d}' => self.arc(1., 1.),
            '\u{256e}' => self.arc(-1., 1.),
            '\u{256f}' => self.arc(-1., -1.),
            '\u{2570}' => self.arc(1., -1.),
            _ => {
                let count = match c {
                    '\u{2504}'..='\u{2507}' => 3,
                    '\u{2508}'..='\u{250b}' => 4,
                    _ => 2,
                };
                self.dashes(count, c as u32 & 2 == 0, c as u32 & 1 == 1)
            }
        }
    }

    /// Each dash has half of a gap on both sides, so that they go on evenly in
    /// the next cell.
    fn dashes(&self, count: i32, is_across: bool, is_heavy: bool) -> Vec<Part> {
        let more = if is_heavy { self.more } else { 0 };
        let (size, middle) = match is_across {
            true => (self.width, self.y),
            false => (self.height, self.x),
        };
        let gap = (size / count / 3).max(1);
        let band = middle - more..middle + self.light + more;
        let dash = |index: i32| {
            let (start, end) = (index * size / count, (index + 1) * size / count);
            let along = start + gap / 2..end - (gap - gap / 2);
            match is_across {
                true => self.part(along, band.clone()),
                false => self.part(band.clone(), along),
            }
        };
        (0..count).filter_map(dash).collect()
    }

    /// A round corner between the right (1) or the left side (-1) and the
    /// lower (1) or the upper one (-1).
    fn arc(&self, across: f64, down: f64) -> Vec<Part> {
        let half = f64::from(self.light) / 2.;
        let (x0, y0) = (f64::from(self.x) + half, f64::from(self.y) + half);
        let room = |from: f64, size: i32, way: f64| match way > 0. {
            true => f64::from(size) - from,
            false => from,
        };
        let room = room(x0, self.width, across).min(room(y0, self.height, down));
        // the last pixel is straight: there the line goes on in the next cell
        let radius = (room - 1.).max(0.5);
        let (cx, cy) = (x0 + across * radius, y0 + down * radius);
        self.smooth(|x, y| {
            // from the middle of the circle to the sides the arms go to
            let (u, v) = ((x - cx) * across, (y - cy) * down);
            let away = match (u >= 0., v >= 0.) {
                (true, true) => return false,
                (true, false) => (y - y0).abs(),
                (false, true) => (x - x0).abs(),
                (false, false) => (u.hypot(v) - radius).abs(),
            };
            away <= half
        })
    }

    // ---- blocks ----

    fn block(&self, c: char) -> Vec<Part> {
        let (width, height) = (self.width, self.height);
        // so many eighths from the left and from the bottom; what is on the
        // two sides of such a place never overlaps
        let x = |eighths: i32| (width * eighths + 4) / 8;
        let y = |eighths: i32| height - (height * eighths + 4) / 8;
        let (x, y) = (
            |n: i32| if n == 1 { x(1).max(1) } else { x(n) },
            |n: i32| if n == 1 { y(1).min(height - 1) } else { y(n) },
        );
        let code = c as i32;
        let quarters = |which: u8| {
            let [left, right, upper, lower] = [0..x(4), x(4)..width, 0..y(4), y(4)..height];
            let all = [
                (1, &left, &upper),
                (2, &right, &upper),
                (4, &left, &lower),
                (8, &right, &lower),
            ];
            let kept = all.into_iter().filter(|(bit, ..)| which & bit != 0);
            kept.filter_map(|(_, across, down)| self.part(across.clone(), down.clone()))
                .collect()
        };
        let one = |across, down| self.part(across, down).into_iter().collect();
        match c {
            '\u{2580}' => one(0..width, 0..y(4)),
            '\u{2581}'..='\u{2588}' => one(0..width, y(code - 0x2580)..height),
            '\u{2589}'..='\u{258f}' => one(0..x(0x2590 - code), 0..height),
            '\u{2590}' => one(x(4)..width, 0..height),
            '\u{2591}'..='\u{2593}' => {
                let cover = 64 * (code - 0x2590) as u8;
                let all = self.part(0..width, 0..height);
                all.map(|part| Part { cover, ..part }).into_iter().collect()
            }
            '\u{2594}' => one(0..width, 0..height - y(1)),
            '\u{2595}' => one(width - x(1)..width, 0..height),
            '\u{2596}' => quarters(4),
            '\u{2597}' => quarters(8),
            '\u{2598}' => quarters(1),
            '\u{2599}' => quarters(1 | 4 | 8),
            '\u{259a}' => quarters(1 | 8),
            '\u{259b}' => quarters(1 | 2 | 4),
            '\u{259c}' => quarters(1 | 2 | 8),
            '\u{259d}' => quarters(2),
            '\u{259e}' => quarters(2 | 4),
            _ => quarters(2 | 4 | 8),
        }
    }

    // ---- Powerline ----

    fn powerline(&self, c: char) -> Vec<Part> {
        let (width, height) = (f64::from(self.width), f64::from(self.height));
        let thick = f64::from(self.light);
        let slash = [(0., 1.), (1., 0.)];
        let backslash = [(0., 0.), (1., 1.)];
        // those that point to the left are the others in a mirror
        let turned = |x: f64, is_turned: bool| if is_turned { width - x } else { x };
        let code = c as u32 - 0xe0b0;
        let is_turned = code & 2 != 0;
        match code {
            0 | 2 => self.smooth(|x, y| {
                let x = turned(x, is_turned);
                x / width <= 1. - (2. * y / height - 1.).abs()
            }),
            1 | 3 => self.smooth(|x, y| {
                let x = turned(x, is_turned);
                let (upper, lower) = ([(0., 0.), (1., 0.5)], [(1., 0.5), (0., 1.)]);
                self.is_on(upper, x, y, thick) || self.is_on(lower, x, y, thick)
            }),
            4..=7 => self.smooth(|x, y| {
                let x = turned(x, is_turned);
                let is_within = |less: f64| {
                    let (a, b) = (width - less, height / 2. - less);
                    (x / a).powi(2) + ((y - height / 2.) / b).powi(2) <= 1.
                };
                is_within(0.) && (code < 5 || code == 6 || !is_within(thick))
            }),
            8 => self.smooth(|x, y| y / height >= x / width),
            10 => self.smooth(|x, y| y / height >= 1. - x / width),
            12 => self.smooth(|x, y| y / height <= 1. - x / width),
            14 => self.smooth(|x, y| y / height <= x / width),
            9 | 15 => self.smooth(|x, y| self.is_on(backslash, x, y, thick)),
            _ => self.smooth(|x, y| self.is_on(slash, x, y, thick)),
        }
    }

    // ---- what is not straight ----

    /// Whether a place is on a line of this thickness. Its ends are given in
    /// parts of the cell, and it goes on behind them.
    fn is_on(&self, ends: [(f64, f64); 2], x: f64, y: f64, thick: f64) -> bool {
        let [(ax, ay), (bx, by)] =
            ends.map(|(x, y)| (x * f64::from(self.width), y * f64::from(self.height)));
        let (dx, dy) = (bx - ax, by - ay);
        ((x - ax) * dy - (y - ay) * dx).abs() <= thick / 2. * dx.hypot(dy)
    }

    /// The shape of all places that are inside, as rows of equal pixels.
    fn smooth(&self, is_inside: impl Fn(f64, f64) -> bool) -> Vec<Part> {
        const FINE: i32 = 8;
        let cover = |x: i32, y: i32| {
            let at = |i: i32| (f64::from(i) + 0.5) / f64::from(FINE);
            let points = (0..FINE * FINE).map(|i| (at(i % FINE), at(i / FINE)));
            let inside = points.filter(|(u, v)| is_inside(f64::from(x) + u, f64::from(y) + v));
            (inside.count() * 255 / (FINE * FINE) as usize) as u8
        };
        let mut parts: Vec<Part> = vec![];
        for y in 0..self.height {
            let mut row: Vec<Part> = vec![];
            for x in 0..self.width {
                let cover = cover(x, y);
                match row.last_mut() {
                    Some(last) if last.cover == cover => last.right = x + 1,
                    _ => row.push(Part {
                        left: x,
                        top: y,
                        right: x + 1,
                        bottom: y + 1,
                        cover,
                    }),
                }
            }
            for new in row.into_iter().filter(|part| part.cover > 0) {
                // the same piece again right below
                let above = parts.iter_mut().rev().find(|old| {
                    let old = (old.bottom, old.left, old.right, old.cover);
                    old == (new.top, new.left, new.right, new.cover)
                });
                match above {
                    Some(above) => above.bottom = new.bottom,
                    None => parts.push(new),
                }
            }
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sizes of cells from a tiny font to one for a wall, even and odd.
    fn sizes() -> impl Iterator<Item = (i32, i32)> {
        let widths = [5, 6, 7, 8, 9, 11, 12, 14, 15, 18, 23, 25, 34];
        widths
            .into_iter()
            .flat_map(|w| [(w, 2 * w - 1), (w, 2 * w), (w, w * 9 / 4)])
    }

    fn all() -> impl Iterator<Item = char> {
        ('\u{2500}'..='\u{259f}').chain('\u{e0b0}'..='\u{e0bf}')
    }

    /// How much of each pixel is covered, row by row.
    fn picture(c: char, (width, height): (i32, i32)) -> Vec<Vec<u8>> {
        let mut rows = vec![vec![0; width as usize]; height as usize];
        for part in draw(c, width, height) {
            assert!(part.left >= 0 && part.right <= width, "{c}: {part:?}");
            assert!(part.top >= 0 && part.bottom <= height, "{c}: {part:?}");
            assert!(part.left < part.right && part.top < part.bottom);
            for row in &mut rows[part.top as usize..part.bottom as usize] {
                for pixel in &mut row[part.left as usize..part.right as usize] {
                    // only full ones may lie over each other
                    assert!(*pixel == 0 || (*pixel, part.cover) == (255, 255), "{c}");
                    *pixel = part.cover;
                }
            }
        }
        rows
    }

    /// The pixels at a side: 0 up, 1 right, 2 down, 3 left.
    fn side(rows: &[Vec<u8>], side: usize) -> Vec<u8> {
        match side {
            0 => rows[0].clone(),
            1 => rows.iter().map(|row| *row.last().unwrap()).collect(),
            2 => rows.last().unwrap().clone(),
            _ => rows.iter().map(|row| row[0]).collect(),
        }
    }

    fn arms(c: char) -> [u16; 4] {
        let arms = match c {
            '╭' => 0x0110,
            '╮' => 0x0011,
            '╯' => 0x1001,
            '╰' => 0x1100,
            c => ARMS[c as usize - 0x2500],
        };
        [3, 2, 1, 0].map(|place| arms >> (4 * place) & 0xf)
    }

    #[test]
    fn everything_is_drawn_within_its_cell() {
        assert!(!is_drawn('a') && !is_drawn('\u{24ff}') && !is_drawn('\u{25a0}'));
        assert!(draw('a', 9, 18).is_empty());
        for (c, size) in all().flat_map(|c| sizes().map(move |size| (c, size))) {
            assert!(is_drawn(c));
            let rows = picture(c, size);
            assert!(rows.iter().flatten().any(|p| *p > 0), "{c} {size:?}");
        }
        // smaller ones cannot look right, but nothing may go wrong
        for (c, (w, h)) in all().flat_map(|c| [(1, 1), (2, 1), (3, 5), (4, 7)].map(|s| (c, s))) {
            picture(c, (w, h));
        }
    }

    /// Whatever stands next to each other, a line goes on without a gap and
    /// without a step.
    #[test]
    fn lines_meet_at_the_sides_of_cells() {
        let lines = ['│', '─', '┃', '━', '║', '═'];
        for size in sizes() {
            let pictures: Vec<_> = lines.map(|c| picture(c, size)).into();
            for c in ('\u{2500}'..='\u{257f}').filter(|c| arms(*c) != [0; 4]) {
                let rows = picture(c, size);
                for (place, kind) in arms(c).into_iter().enumerate() {
                    let at_side = side(&rows, place);
                    if kind == 0 {
                        assert!(at_side.iter().all(|p| *p == 0), "{c} {size:?} {place}");
                        continue;
                    }
                    let line = &pictures[2 * (usize::from(kind) - 1) + place % 2];
                    // the opposite side of the next cell
                    let next = side(line, (place + 2) % 4);
                    assert_eq!(at_side, next, "{c} {size:?} {place}");
                    assert!(next.contains(&255));
                }
            }
        }
    }

    #[test]
    fn straight_lines_have_the_colour_of_the_text_and_no_other() {
        let straight = ('\u{2500}'..='\u{256c}').chain('\u{2574}'..='\u{2590}');
        for c in straight.chain('\u{2594}'..='\u{259f}') {
            for size in sizes() {
                let rows = picture(c, size);
                assert!(rows.iter().flatten().all(|p| [0, 255].contains(p)), "{c}");
            }
        }
    }

    /// From any end of a line one gets to any other: nothing is torn at a
    /// corner. The two halves of a double line may be apart.
    #[test]
    fn the_arms_of_a_character_hang_together() {
        for c in ('\u{2500}'..='\u{257f}').filter(|c| arms(*c) != [0; 4]) {
            for size in sizes() {
                let mut rows = picture(c, size);
                let (width, height) = (size.0 as usize, size.1 as usize);
                let mut pieces = 0;
                for start in 0..width * height {
                    let mut next = vec![(start % width, start / width)];
                    if rows[start / width][start % width] == 0 {
                        continue;
                    }
                    pieces += 1;
                    while let Some((x, y)) = next.pop() {
                        if x >= width || y >= height || rows[y][x] == 0 {
                            continue;
                        }
                        rows[y][x] = 0;
                        next.extend([(x + 1, y), (x, y + 1)]);
                        next.extend(x.checked_sub(1).map(|x| (x, y)));
                        next.extend(y.checked_sub(1).map(|y| (x, y)));
                        // a round line may go on over a corner of a pixel
                        next.push((x + 1, y + 1));
                        next.extend(x.checked_sub(1).map(|x| (x, y + 1)));
                    }
                }
                let most = match c {
                    '═' | '║' | '╔' | '╗' | '╚' | '╝' | '╟' | '╢' | '╤' | '╧' => {
                        2
                    }
                    '╠' | '╣' | '╦' | '╩' => 3,
                    '╬' => 4,
                    _ => 1,
                };
                assert_eq!(pieces, most, "{c} {size:?}");
            }
        }
    }

    #[test]
    fn all_lines_of_a_kind_are_equally_thick() {
        for size in sizes() {
            let cell = Cell::new(size.0, size.1);
            let count = |c, place| {
                let side = side(&picture(c, size), place);
                side.iter().filter(|p| **p == 255).count() as i32
            };
            assert_eq!((count('─', 1), count('│', 0)), (cell.light, cell.light));
            let heavy = cell.light + 2 * cell.more;
            if size.0 > heavy {
                assert_eq!((count('━', 1), count('┃', 0)), (heavy, heavy));
            }
            assert!(cell.light < heavy);
        }
        // as thin as in other terminals
        let light = |width| Cell::new(width, 2 * width).light;
        assert_eq!([7, 9, 12, 14].map(light), [1; 4]);
        assert_eq!([15, 18, 24].map(light), [2; 3]);
    }

    #[test]
    fn dashes_go_on_evenly_in_the_next_cell() {
        for size in sizes().filter(|size| size.0 >= 8) {
            for (c, count) in [('┄', 3), ('┈', 4), ('╌', 2), ('┆', 3), ('┊', 4), ('╎', 2)]
            {
                let rows = picture(c, size);
                let is_across = matches!(c, '┄' | '┈' | '╌');
                let line: Vec<bool> = match is_across {
                    true => (0..size.0 as usize)
                        .map(|x| rows.iter().any(|row| row[x] > 0))
                        .collect(),
                    false => rows.iter().map(|row| row.contains(&255)).collect(),
                };
                // two cells one after another
                let two = [line.clone(), line].concat();
                let runs: Vec<_> = two.chunk_by(|a, b| a == b).collect();
                let of = |is_ink: bool, runs: &[&[bool]]| {
                    let runs = runs.iter().filter(|run| run[0] == is_ink);
                    runs.map(|run| run.len()).collect::<Vec<_>>()
                };
                assert_eq!(of(true, &runs).len(), 2 * count, "{c} {size:?}");
                // the ends of the two cells are but a part of a gap
                let gaps = of(false, &runs[1..runs.len() - 1]);
                let (least, most) = (gaps.iter().min(), gaps.iter().max());
                assert!(most.unwrap() - least.unwrap() <= 1, "{c} {size:?} {gaps:?}");
            }
        }
    }

    #[test]
    fn blocks_fill_the_cell_without_a_seam() {
        for size in sizes() {
            let sum = |a, b| {
                let (a, b) = (picture(a, size), picture(b, size));
                let pixels = a.into_iter().flatten().zip(b.into_iter().flatten());
                pixels
                    .map(|(a, b)| u32::from(a) + u32::from(b))
                    .collect::<Vec<_>>()
            };
            let pairs = [('▀', '▄'), ('▌', '▐'), ('▚', '▞'), ('▙', '▝'), ('▛', '▗')];
            for (a, b) in pairs.into_iter().chain([('▜', '▖'), ('▟', '▘')]) {
                assert!(sum(a, b).iter().all(|p| *p == 255), "{a}{b} {size:?}");
            }
            for (c, cover) in [('█', 255), ('░', 64), ('▒', 128), ('▓', 192)] {
                assert!(picture(c, size).iter().flatten().all(|p| *p == cover));
            }
            // each is a little larger than the one before
            let area = |c| {
                picture(c, size)
                    .iter()
                    .flatten()
                    .filter(|p| **p > 0)
                    .count()
            };
            assert!(('▁'..='█').is_sorted_by_key(area), "{size:?}");
            assert!(('█'..='▏').rev().is_sorted_by_key(area), "{size:?}");
            assert_eq!((area('▁'), area('▏')), (area('▔'), area('▕')));
        }
    }

    /// The signs begin with a full side: the colour goes on from the cell
    /// before without a seam.
    #[test]
    fn powerline_signs_are_as_high_as_the_cell() {
        for size in sizes().filter(|size| size.0 >= 6) {
            for (c, place) in [
                ('\u{e0b0}', 3),
                ('\u{e0b2}', 1),
                ('\u{e0b4}', 3),
                ('\u{e0b6}', 1),
                ('\u{e0b8}', 3),
                ('\u{e0b8}', 2),
                ('\u{e0ba}', 1),
                ('\u{e0ba}', 2),
                ('\u{e0bc}', 3),
                ('\u{e0bc}', 0),
                ('\u{e0be}', 1),
                ('\u{e0be}', 0),
            ] {
                let at_side = side(&picture(c, size), place);
                let full = at_side.iter().filter(|p| **p == 255).count();
                // at the points a part of a pixel is missing
                assert!(full + 4 >= at_side.len(), "{c:?} {size:?} {at_side:?}");
                assert!(at_side.iter().all(|p| *p > 0), "{c:?} {size:?} {at_side:?}");
            }
            // one is the other in a mirror
            for (a, b) in [
                (0xe0b0, 0xe0b2),
                (0xe0b1, 0xe0b3),
                (0xe0b4, 0xe0b6),
                (0xe0b5, 0xe0b7),
            ] {
                let [a, b] = [a, b].map(|code| picture(char::from_u32(code).unwrap(), size));
                let turned: Vec<Vec<u8>> = b
                    .into_iter()
                    .map(|row| row.into_iter().rev().collect())
                    .collect();
                assert_eq!(a, turned);
            }
        }
    }

    #[test]
    fn a_line_is_one_piece_and_a_mask_has_all_of_them() {
        for (c, count) in [
            ('─', 1),
            ('┃', 1),
            ('┼', 2),
            ('╋', 2),
            ('═', 2),
            ('┌', 2),
            ('╬', 8),
        ] {
            assert_eq!(draw(c, 12, 23).len(), count, "{c}");
        }
        let parts = draw('\u{e0b0}', 12, 23);
        let mask = mask(&parts, 12, 23);
        assert_eq!(mask.matches("<rect ").count(), parts.len());
        assert!(mask.contains(r#"width="12" height="23""#) && mask.ends_with("</svg>"));
    }

    /// For the eye: `cargo test -p omniterm boxes -- --nocapture --ignored`.
    #[test]
    #[ignore = "it only shows the characters"]
    fn show() {
        for row in ["┏┳┓╔╦╗╒╤╕╓╥╖╭┬╮", "┣╋┫╠╬╣╞╪╡╟╫╢├┼┤", "┗┻┛╚╩╝╘╧╛╙╨╜╰┴╯"]
        {
            let pictures: Vec<_> = row.chars().map(|c| picture(c, (12, 22))).collect();
            for y in 0..22 {
                let pixel = |p: &u8| [' ', '░', '▒', '▓', '█'][usize::from(*p).div_ceil(64)];
                let line = pictures.iter().flat_map(|rows| rows[y].iter().map(pixel));
                println!("{}", line.collect::<String>());
            }
        }
    }
}
