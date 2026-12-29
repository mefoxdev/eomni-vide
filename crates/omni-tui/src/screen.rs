//! The picture in the terminal. Only what has changed is sent, and a terminal
//! that can gets it whole.

use crate::features::Features;
use crate::{Buffer, Color, Modifier, Position, Rect};
use omni_term::terminal::CursorShape;
use ratatui_core::buffer::Cell;
use std::fmt::Write;
use unicode_width::UnicodeWidthStr;

/// The kinds of a line that `ratatui-core` has no names for, in bits it does
/// not use. They go together with `UNDERLINED`, so that a terminal without
/// them draws a plain line.
pub const DOUBLE: Modifier = Modifier::from_bits_retain(1 << 9);
pub const CURLY: Modifier = Modifier::from_bits_retain(1 << 10);
pub const DOTTED: Modifier = Modifier::from_bits_retain(1 << 11);
pub const DASHED: Modifier = Modifier::from_bits_retain(1 << 12);

pub struct Screen {
    shown: Buffer,
    next: Buffer,
    /// What is on the screen is not known: all of it is sent.
    unknown: bool,
    features: Features,
}

/// The cursor, and how it looks.
pub type Cursor = (Position, CursorShape);

impl Screen {
    pub fn new(columns: u16, rows: u16, features: Features) -> Screen {
        let area = Rect::new(0, 0, columns, rows);
        Screen {
            shown: Buffer::empty(area),
            next: Buffer::empty(area),
            unknown: true,
            features,
        }
    }

    pub fn resize(&mut self, columns: u16, rows: u16) {
        *self = Screen::new(columns, rows, std::mem::take(&mut self.features));
    }

    /// Draws a picture: the bytes that make it out of the last one.
    pub fn draw(&mut self, picture: impl FnOnce(&mut Buffer) -> Option<Cursor>) -> Vec<u8> {
        self.next.reset();
        let cursor = picture(&mut self.next);
        let mut out = String::new();
        if self.features.synchronized {
            out += "\x1b[?2026h";
        }
        out += "\x1b[?25l";
        if std::mem::take(&mut self.unknown) {
            out += "\x1b[m\x1b[2J";
            self.shown.reset();
        }
        let mut pen = Pen::default();
        // where the terminal will write next, as far as that is certain
        let mut at = None;
        for (x, y, cell) in self.shown.diff_iter(&self.next) {
            if at != Some((x, y)) {
                _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
            }
            pen.take(cell, self.features.rich, &mut out);
            let symbol = cell.symbol();
            out += symbol;
            // terminals do not agree on how wide a character is
            let is_sure = symbol.is_ascii() || symbol.chars().nth(1).is_none();
            let end = x + symbol.width().max(1) as u16;
            at = (is_sure && end < self.next.area.width).then_some((end, y));
        }
        out += "\x1b[m";
        if let Some((place, shape)) = cursor {
            let shape = match shape {
                CursorShape::Block => 2,
                CursorShape::Underline => 4,
                CursorShape::Beam => 6,
            };
            let (row, column) = (place.y + 1, place.x + 1);
            _ = write!(out, "\x1b[{shape} q\x1b[{row};{column}H\x1b[?25h");
        }
        if self.features.synchronized {
            out += "\x1b[?2026l";
        }
        std::mem::swap(&mut self.shown, &mut self.next);
        out.into_bytes()
    }
}

/// How the terminal writes now.
#[derive(Default, PartialEq)]
struct Pen {
    foreground: Color,
    background: Color,
    line: Color,
    modifier: Modifier,
}

impl Pen {
    fn take(&mut self, cell: &Cell, rich: bool, out: &mut String) {
        let wanted = Pen {
            foreground: cell.fg,
            background: cell.bg,
            line: cell.underline_color,
            modifier: cell.modifier,
        };
        if *self == wanted {
            return;
        }
        out.push_str("\x1b[0");
        let has = |m: Modifier| wanted.modifier.contains(m);
        for (modifier, code) in [
            (Modifier::BOLD, ";1"),
            (Modifier::DIM, ";2"),
            (Modifier::ITALIC, ";3"),
            (Modifier::SLOW_BLINK, ";5"),
            (Modifier::RAPID_BLINK, ";5"),
            (Modifier::REVERSED, ";7"),
            (Modifier::HIDDEN, ";8"),
            (Modifier::CROSSED_OUT, ";9"),
        ] {
            if has(modifier) {
                out.push_str(code);
            }
        }
        if has(Modifier::UNDERLINED) {
            let kinds = [(DOUBLE, 2), (CURLY, 3), (DOTTED, 4), (DASHED, 5)];
            match kinds.into_iter().find(|(kind, _)| rich && has(*kind)) {
                Some((_, number)) => _ = write!(out, ";4:{number}"),
                None => out.push_str(";4"),
            }
            if rich && let Some((r, g, b)) = rgb(wanted.line) {
                _ = write!(out, ";58:2::{r}:{g}:{b}");
            } else if rich && let Some(n) = number(wanted.line) {
                _ = write!(out, ";58:5:{n}");
            }
        }
        color(wanted.foreground, 30, rich, out);
        color(wanted.background, 40, rich, out);
        out.push('m');
        *self = wanted;
    }
}

fn rgb(color: Color) -> Option<(u8, u8, u8)> {
    match color {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        _ => None,
    }
}

/// The place of a colour in the palette.
fn number(color: Color) -> Option<u8> {
    Some(match color {
        Color::Reset | Color::Rgb(..) => return None,
        Color::Indexed(n) => n,
        Color::Black => 0,
        Color::Red => 1,
        Color::Green => 2,
        Color::Yellow => 3,
        Color::Blue => 4,
        Color::Magenta => 5,
        Color::Cyan => 6,
        Color::Gray => 7,
        Color::DarkGray => 8,
        Color::LightRed => 9,
        Color::LightGreen => 10,
        Color::LightYellow => 11,
        Color::LightBlue => 12,
        Color::LightMagenta => 13,
        Color::LightCyan => 14,
        Color::White => 15,
    })
}

/// `base`: 30 for the text, 40 for what is behind it.
fn color(color: Color, base: u8, rich: bool, out: &mut String) {
    let place = match rgb(color) {
        Some((r, g, b)) if rich => {
            _ = write!(out, ";{};2;{r};{g};{b}", base + 8);
            return;
        }
        Some((r, g, b)) => Some(nearest(r, g, b)),
        None => number(color),
    };
    _ = match place {
        None => Ok(()),
        Some(n @ 0..8) => write!(out, ";{}", base + n),
        Some(n @ 8..16) => write!(out, ";{}", base + 60 + n - 8),
        Some(n) => write!(out, ";{};5;{n}", base + 8),
    };
}

/// The nearest of the 240 colours that are the same in every terminal: a cube
/// and a row of greys.
fn nearest(r: u8, g: u8, b: u8) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let near = |v: u8| (0..6u8).min_by_key(|&i| v.abs_diff(STEPS[usize::from(i)]));
    let [x, y, z] = [r, g, b].map(|v| near(v).unwrap_or(0));
    let grey = (0..24u8)
        .min_by_key(|&i| {
            (u16::from(r) + u16::from(g) + u16::from(b)).abs_diff(3 * (8 + 10 * u16::from(i)))
        })
        .unwrap_or(0);
    let far = |a: [u8; 3]| -> u32 {
        let one = |a: u8, b: u8| u32::from(a.abs_diff(b)).pow(2);
        one(a[0], r) + one(a[1], g) + one(a[2], b)
    };
    let step = |i: u8| STEPS[usize::from(i)];
    let v = 8 + 10 * grey;
    if far([v, v, v]) < far([step(x), step(y), step(z)]) {
        232 + grey
    } else {
        16 + 36 * x + 6 * y + z
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Style;
    use crate::widgets;
    use omni_term::style::Rgb;
    use omni_term::terminal::{Colors, Size, Terminal};
    use omni_term::viewer::Viewer;

    const SIZE: Size = Size {
        columns: 30,
        rows: 5,
        cell_width: 8,
        cell_height: 16,
    };

    fn terminal() -> Terminal {
        let base = std::array::from_fn(|i| Rgb(i as u8, 9, 9));
        let colors = Colors::new(base, Rgb(1, 1, 1), Rgb(2, 2, 2), Rgb(3, 3, 3));
        Terminal::new(SIZE, 0, colors)
    }

    fn rich() -> Features {
        Features {
            rich: true,
            synchronized: true,
            ..Features::default()
        }
    }

    /// All a person can see: characters, colours and lines.
    fn look(terminal: &Terminal) -> Vec<String> {
        let cells = |y| {
            let row = terminal.grid().row(y);
            let cell = move |x| {
                let cell = row.get(x);
                let text = terminal.text((y as u64, x), (y as u64, x));
                let text = if text.is_empty() { " " } else { &text };
                format!("{text}{:?}", terminal.style(cell.style))
            };
            (0..SIZE.columns).map(cell).collect::<String>()
        };
        (0..SIZE.rows).map(cells).collect()
    }

    /// A terminal shown in a terminal is the same terminal, whatever was there
    /// before.
    #[test]
    fn what_a_program_draws_goes_through_unchanged() {
        let pictures = [
            "\x1b[1;31mred \x1b[4:3;58:2::1:2:3mcurly\x1b[m 漢字 e\u{301} \x1b[7mturned\x1b[m\r\n\
             \x1b[48;2;10;20;30m wide  \x1b[38;5;200mtext\x1b[K\x1b[m\r\nслужба",
            "\x1b[2J\x1b[H漢字漢字\x1b[2;3H\x1b[4:2;9mtwo lines\x1b[m",
            "\x1b[2;4H\x1b[3;2mfaint\x1b[m\x1b[4:4m.\x1b[4:5m-\x1b[m👩\u{200d}💻x\x1b[2;1Hz",
            "\x1b[?25l\x1b[H\x1b[2K\x1b[97;44mbright\x1b[4;58:5:9mline",
        ];
        let (mut inner, mut outer) = (terminal(), terminal());
        let mut screen = Screen::new(30, 5, rich());
        for picture in pictures {
            inner.feed(picture.as_bytes());
            let bytes = screen.draw(|buffer| {
                let area = buffer.area;
                widgets::terminal(&inner, &Viewer::default(), false, buffer, area)
            });
            outer.feed(&bytes);
            assert_eq!(look(&outer), look(&inner), "{picture:?}");
            let shown = (outer.modes().show_cursor, inner.modes().show_cursor);
            assert_eq!(shown.0, shown.1);
            if shown.0 {
                assert_eq!(outer.cursor(), inner.cursor());
            }
            assert!(!outer.modes().synchronized);
        }
        // nothing has changed: nothing is sent but the cursor
        let bytes = screen.draw(|buffer| {
            let area = buffer.area;
            widgets::terminal(&inner, &Viewer::default(), false, buffer, area)
        });
        assert!(bytes.len() < 40, "{:?}", String::from_utf8_lossy(&bytes));
    }

    #[test]
    fn an_old_terminal_gets_only_what_it_knows() {
        let mut screen = Screen::new(10, 1, Features::default());
        let style = Style::new()
            .fg(Color::Rgb(255, 0, 0))
            .bg(Color::Rgb(30, 30, 46))
            .underline_color(Color::Rgb(1, 2, 3))
            .add_modifier(Modifier::UNDERLINED | CURLY);
        let bytes = screen.draw(|buffer| {
            buffer.set_string(0, 0, "x", style);
            None
        });
        let sent = String::from_utf8(bytes).unwrap();
        assert!(sent.contains("\x1b[0;4;38;5;196;48;5;235mx"), "{sent:?}");
        assert!(!sent.contains("2026"));
    }

    #[test]
    fn colours_near_and_far() {
        assert_eq!(nearest(0, 0, 0), 16);
        assert_eq!(nearest(255, 255, 255), 231);
        assert_eq!(nearest(128, 128, 128), 244);
        assert_eq!(nearest(95, 135, 0), 64);
    }
}
