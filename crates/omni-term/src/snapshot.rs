//! The whole terminal as bytes: the screen, the history, the modes and even
//! half of a sequence. A second copy made of them and fed the same output
//! stays the same as the first.
//!
//! The layout is that of the fields: any change of them needs a new version of
//! the protocol. A snapshot may come from a server nobody trusts, so what is
//! read is checked as a whole before it is used.

use crate::cell::{Cell, Glyph, Part, StyleId};
use crate::grid::Row;
use crate::style::Table;
use crate::terminal::{MAX_CLUSTERS, MAX_STYLES, Terminal};
use serde::de::{DeserializeOwned, Error};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::borrow::Cow;
use std::hash::Hash;

impl Terminal {
    pub fn snapshot(&self) -> Vec<u8> {
        // it can only fail for want of memory or of a length, and all have one
        postcard::to_allocvec(self).unwrap_or_default()
    }

    /// None: these are not the bytes of a snapshot.
    pub fn restore(bytes: &[u8]) -> Option<Terminal> {
        let terminal: Terminal = postcard::from_bytes(bytes).ok()?;
        terminal.is_sound().then_some(terminal)
    }
}

/// Neighbours of one style: a line is mostly a few words of one colour.
#[derive(Serialize, Deserialize)]
struct Run<'a> {
    style: StyleId,
    #[serde(borrow)]
    what: What<'a>,
}

#[derive(Serialize, Deserialize)]
enum What<'a> {
    Blank(u16),
    /// Characters of one cell each.
    Text(#[serde(borrow)] Cow<'a, str>),
    /// Characters of so many cells each.
    Wide(u8, #[serde(borrow)] Cow<'a, str>),
    Cluster(u8, u32),
}

impl Serialize for Row {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let mut runs: Vec<Run> = vec![];
        for cell in self.cells().iter().filter(|c| c.part.is_first()) {
            let width = cell.part.width();
            let last = runs.last_mut().filter(|run| run.style == cell.style);
            match (cell.glyph, last.map(|run| &mut run.what)) {
                (Glyph::Empty, Some(What::Blank(count))) if *count < u16::MAX => *count += 1,
                (Glyph::Char(c), Some(What::Text(text))) if width == 1 => text.to_mut().push(c),
                (Glyph::Char(c), Some(What::Wide(w, text))) if width == *w => text.to_mut().push(c),
                (glyph, _) => runs.push(Run {
                    style: cell.style,
                    what: match glyph {
                        Glyph::Empty => What::Blank(1),
                        Glyph::Char(c) if width == 1 => What::Text(String::from(c).into()),
                        Glyph::Char(c) => What::Wide(width, String::from(c).into()),
                        Glyph::Cluster(id) => What::Cluster(width, id),
                    },
                }),
            }
        }
        (self.wrapped, runs).serialize(to)
    }
}

impl<'de> Deserialize<'de> for Row {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Row, D::Error> {
        let (wrapped, runs) = <(bool, Vec<Run>)>::deserialize(from)?;
        let long = |run: &Run| match &run.what {
            What::Blank(count) => usize::from(*count),
            What::Text(text) | What::Wide(_, text) => text.len(),
            What::Cluster(..) => 2,
        };
        // more than a line can have is refused later: no need to make room
        let room = runs.iter().map(long).sum::<usize>().min(4096);
        let mut cells: Vec<Cell> = Vec::with_capacity(room);
        for Run { style, what } in runs {
            let mut put = |glyph, width| {
                for x in 0..width {
                    let part = Part::new(width, 1, x, 0)?;
                    cells.push(Cell { glyph, part, style });
                }
                (width > 0).then_some(())
            };
            let done = match what {
                What::Blank(count) => (0..count).try_for_each(|_| put(Glyph::Empty, 1)),
                What::Text(text) => {
                    let part = Part::SINGLE;
                    cells.extend(text.chars().map(|c| Cell {
                        glyph: Glyph::Char(c),
                        part,
                        style,
                    }));
                    continue;
                }
                What::Wide(width, text) => {
                    text.chars().try_for_each(|c| put(Glyph::Char(c), width))
                }
                What::Cluster(width, id) => put(Glyph::Cluster(id), width),
            };
            done.ok_or_else(|| D::Error::custom("no such block of cells"))?;
        }
        Ok(Row::from_cells(cells, wrapped))
    }
}

/// How many different items a table may have, by what it holds.
pub(crate) trait Stored: Clone + Default + Eq + Hash {
    const LIMIT: usize;
}

impl Stored for crate::style::Style {
    const LIMIT: usize = MAX_STYLES;
}

impl Stored for std::sync::Arc<str> {
    const LIMIT: usize = MAX_CLUSTERS;
}

impl<T: Stored + Serialize> Serialize for Table<T> {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        self.parts().serialize(to)
    }
}

impl<'de, T: Stored + DeserializeOwned> Deserialize<'de> for Table<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Table<T>, D::Error> {
        let (items, free) = <(Vec<T>, Vec<u32>)>::deserialize(from)?;
        Table::from_parts(items, free, T::LIMIT).ok_or_else(|| D::Error::custom("a broken table"))
    }
}

/// Serde knows no arrays as long as this.
pub(crate) mod palette {
    use crate::style::Rgb;
    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(colors: &[Rgb; 256], to: S) -> Result<S::Ok, S::Error> {
        colors.as_slice().serialize(to)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<[Rgb; 256], D::Error> {
        let colors = Vec::<Rgb>::deserialize(from)?;
        colors
            .try_into()
            .map_err(|_| D::Error::custom("a palette has 256 colours"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Rgb;
    use crate::terminal::{Colors, Size};

    const SIZE: Size = Size {
        columns: 20,
        rows: 6,
        cell_width: 8,
        cell_height: 16,
    };

    fn terminal() -> Terminal {
        let theme = Colors::new(
            [Rgb(1, 2, 3); 16],
            Rgb(255, 255, 255),
            Rgb::default(),
            Rgb::default(),
        );
        Terminal::new(SIZE, 30, theme)
    }

    /// A stream of numbers, the same every time.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) as usize % sides
        }
    }

    /// Something a program could write, and often something none would.
    fn noise(dice: &mut Dice) -> Vec<u8> {
        const PIECES: [&str; 36] = [
            "word ",
            "слово",
            "漢字",
            "👩\u{200d}💻",
            "🇩🇪",
            "e\u{301}",
            "\r\n",
            "\n",
            "\r",
            "\t",
            "\x08",
            "\x1b[31m",
            "\x1b[48;2;1;2;3m",
            "\x1b[m",
            "\x1b[4:3;1m",
            "\x1b[K",
            "\x1b[2J",
            "\x1b[?1049h",
            "\x1b[?1049l",
            "\x1b[2;5r",
            "\x1b[r",
            "\x1b[?6h",
            "\x1b[?6l",
            "\x1b7",
            "\x1b8",
            "\x1bM",
            "\x1b[3L",
            "\x1b[2M",
            "\x1b[2P",
            "\x1b[3@",
            "\x1b[>5u",
            "\x1b]0;a title\x07\x1b[22;2t",
            "\x1b]4;1;#102030\x07",
            "\x1b(0qqx\x1b(B",
            "\x1b[4h",
            "\x1b[4l",
        ];
        match dice.roll(8) {
            0 => format!("\x1b[{};{}H", dice.roll(8), dice.roll(22)).into_bytes(),
            1 => "long line ".repeat(dice.roll(9)).into_bytes(),
            2 => vec![dice.roll(256) as u8],
            _ => PIECES[dice.roll(PIECES.len())].into(),
        }
    }

    #[test]
    fn a_copy_stays_the_same_as_the_first() {
        for seed in 0..300 {
            let mut dice = Dice(seed);
            let mut first = terminal();
            for _ in 0..dice.roll(200) {
                first.feed(&noise(&mut dice));
            }
            // cut in the middle of a sequence or of a letter
            let mut torn = noise(&mut dice);
            let rest = torn.split_off(dice.roll(torn.len() + 1));
            first.feed(&torn);
            let mut copy = Terminal::restore(&first.snapshot()).expect("it was just made");
            assert_eq!(copy.snapshot(), first.snapshot(), "seed {seed}");
            for terminal in [&mut first, &mut copy] {
                terminal.feed(&rest);
            }
            for _ in 0..60 {
                let bytes = noise(&mut dice);
                let columns = 2 + dice.roll(30);
                let resize = dice.roll(20) == 0;
                for terminal in [&mut first, &mut copy] {
                    terminal.feed(&bytes);
                    if resize {
                        terminal.resize(Size { columns, ..SIZE });
                    }
                }
            }
            assert!(
                copy.snapshot() == first.snapshot(),
                "seed {seed}: they went apart"
            );
        }
    }

    #[test]
    fn a_broken_snapshot_is_refused_or_harmless() {
        let mut dice = Dice(7);
        let mut first = terminal();
        for _ in 0..300 {
            first.feed(&noise(&mut dice));
        }
        let good = first.snapshot();
        for cut in 0..good.len() {
            assert!(Terminal::restore(&good[..cut]).is_none(), "cut at {cut}");
        }
        let mut taken = 0;
        for _ in 0..6_000 {
            let mut bad = good.clone();
            for _ in 0..=dice.roll(3) {
                let at = dice.roll(bad.len());
                bad[at] = dice.roll(256) as u8;
            }
            if let Some(mut terminal) = Terminal::restore(&bad) {
                taken += 1;
                for _ in 0..10 {
                    terminal.feed(&noise(&mut dice));
                }
                terminal.resize(Size { columns: 9, ..SIZE });
                _ = terminal.text((0, 0), (60, 8));
            }
        }
        assert!(taken > 300, "the test tests nothing: {taken}");
    }

    #[test]
    fn another_theme_leaves_the_colours_of_a_program() {
        let mut terminal = terminal();
        terminal.feed(b"\x1b]4;1;#102030\x07\x1b]11;#405060\x07");
        let mut theme = Colors::new([Rgb(9, 9, 9); 16], Rgb(8, 8, 8), Rgb(7, 7, 7), Rgb(6, 6, 6));
        terminal.set_theme(theme.clone());
        assert_eq!(terminal.colors().palette[1], Rgb(0x10, 0x20, 0x30));
        assert_eq!(terminal.colors().background, Rgb(0x40, 0x50, 0x60));
        terminal.feed(b"\x1b]104\x07\x1b]111\x07");
        theme.palette[1] = Rgb(9, 9, 9);
        assert_eq!(*terminal.colors(), theme);
    }
}
