//! How a cell looks, and the tables that keep a cell small: a style or a
//! cluster is stored once, cells hold its number.

use serde::{Deserialize, Serialize};
use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Color {
    #[default]
    Default,
    Indexed(u8),
    Rgb(Rgb),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Style {
    pub foreground: Color,
    pub background: Color,
    pub underline: Underline,
    /// Default: that of the text.
    pub underline_color: Color,
    pub bold: bool,
    pub faint: bool,
    pub italic: bool,
    pub blink: bool,
    pub inverse: bool,
    pub hidden: bool,
    pub strike: bool,
}

impl Style {
    /// Applies the parameters of `CSI … m`.
    pub fn apply(&mut self, csi: &crate::parser::Csi) {
        if csi.is_empty() {
            *self = Style::default();
        }
        let mut groups = csi.groups();
        while let Some(group) = groups.next() {
            match group {
                [38, rest @ ..] => set(&mut self.foreground, color(rest, &mut groups)),
                [48, rest @ ..] => set(&mut self.background, color(rest, &mut groups)),
                [58, rest @ ..] => set(&mut self.underline_color, color(rest, &mut groups)),
                [4, kind] => {
                    self.underline = match kind {
                        0 => Underline::None,
                        2 => Underline::Double,
                        3 => Underline::Curly,
                        4 => Underline::Dotted,
                        5 => Underline::Dashed,
                        _ => Underline::Single,
                    }
                }
                &[one] => self.apply_one(one),
                _ => {}
            }
        }
    }

    fn apply_one(&mut self, code: u16) {
        let indexed = |from: u16| Color::Indexed((code - from) as u8);
        match code {
            0 => *self = Style::default(),
            1 => self.bold = true,
            2 => self.faint = true,
            3 => self.italic = true,
            4 => self.underline = Underline::Single,
            5 | 6 => self.blink = true,
            7 => self.inverse = true,
            8 => self.hidden = true,
            9 => self.strike = true,
            21 => self.underline = Underline::Double,
            22 => (self.bold, self.faint) = (false, false),
            23 => self.italic = false,
            24 => self.underline = Underline::None,
            25 => self.blink = false,
            27 => self.inverse = false,
            28 => self.hidden = false,
            29 => self.strike = false,
            30..=37 => self.foreground = indexed(30),
            39 => self.foreground = Color::Default,
            40..=47 => self.background = indexed(40),
            49 => self.background = Color::Default,
            59 => self.underline_color = Color::Default,
            90..=97 => self.foreground = indexed(90 - 8),
            100..=107 => self.background = indexed(100 - 8),
            221 => self.bold = false,
            222 => self.faint = false,
            _ => {}
        }
    }
}

/// One number instead of a dozen fields: programs change colours all the time.
impl Hash for Style {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let color = |c: Color| match c {
            Color::Default => 0,
            Color::Indexed(n) => 1 << 24 | u128::from(n),
            Color::Rgb(Rgb(r, g, b)) => 2 << 24 | u128::from(u32::from_be_bytes([0, r, g, b])),
        };
        let flags = [
            self.bold,
            self.faint,
            self.italic,
            self.blink,
            self.inverse,
            self.hidden,
            self.strike,
        ];
        let flags = flags.iter().fold(0, |all, &f| all << 1 | u128::from(f));
        let key = color(self.foreground)
            | color(self.background) << 26
            | color(self.underline_color) << 52
            | (self.underline as u128) << 78
            | flags << 81;
        state.write_u128(key);
    }
}

fn set(place: &mut Color, color: Option<Color>) {
    if let Some(color) = color {
        *place = color;
    }
}

/// The colour after 38, 48 or 58: `:5:n`, `:2::r:g:b`, `:2:r:g:b`, or the old
/// form where each number is a parameter of its own.
fn color<'a>(rest: &[u16], groups: &mut impl Iterator<Item = &'a [u16]>) -> Option<Color> {
    let byte = |v: u16| u8::try_from(v).ok();
    let rgb = |r, g, b| Some(Color::Rgb(Rgb(byte(r)?, byte(g)?, byte(b)?)));
    match *rest {
        [] => {
            let mut next = || groups.next().and_then(|g| g.first().copied());
            match next()? {
                5 => Some(Color::Indexed(byte(next()?)?)),
                2 => rgb(next()?, next()?, next()?),
                _ => None,
            }
        }
        [5, n] => Some(Color::Indexed(byte(n)?)),
        [2, r, g, b] | [2, _, r, g, b, ..] => rgb(r, g, b),
        _ => None,
    }
}

/// Things stored once and called by number. Number 0 is always the default.
///
/// A program may make up as many colours as it likes, so what no cell uses any
/// more is collected, and past the limit there is nothing but the default.
#[derive(Debug)]
pub struct Table<T> {
    items: Vec<T>,
    index: HashMap<T, u32>,
    free: Vec<u32>,
    limit: usize,
    collect_at: usize,
}

/// Collecting looks at every cell: not worth it for less.
const COLLECT_FROM: usize = 1 << 14;

impl<T: Clone + Default + Eq + Hash> Table<T> {
    pub fn new(limit: usize) -> Self {
        Table {
            items: vec![T::default()],
            index: HashMap::from([(T::default(), 0)]),
            free: vec![],
            limit,
            collect_at: COLLECT_FROM.min(limit),
        }
    }

    pub fn get(&self, id: u32) -> &T {
        self.items.get(id as usize).unwrap_or(&self.items[0])
    }

    pub fn find<Q: ?Sized + Eq + Hash>(&self, item: &Q) -> Option<u32>
    where
        T: Borrow<Q>,
    {
        self.index.get(item).copied()
    }

    /// The next new item needs `collect` first.
    pub fn is_full(&self) -> bool {
        self.index.len() >= self.collect_at
    }

    /// The number of a new item; None: there is no room.
    pub fn add(&mut self, item: T) -> Option<u32> {
        if self.index.len() >= self.limit {
            return None;
        }
        let id = match self.free.pop() {
            Some(id) => {
                self.items[id as usize] = item.clone();
                id
            }
            None => {
                self.items.push(item.clone());
                (self.items.len() - 1) as u32
            }
        };
        self.index.insert(item, id);
        Some(id)
    }

    /// Forgets the items whose number is not marked in `used`.
    pub fn collect(&mut self, used: &[bool]) {
        let is_used = |id: u32| id == 0 || used.get(id as usize) == Some(&true);
        self.index.retain(|_, id| is_used(*id));
        self.free = (1..self.items.len() as u32)
            .filter(|id| !is_used(*id))
            .collect();
        for &id in &self.free {
            self.items[id as usize] = T::default();
        }
        self.collect_at = (self.index.len() * 2).max(COLLECT_FROM).min(self.limit);
    }

    /// The items by number and the numbers that are free.
    pub(crate) fn parts(&self) -> (&[T], &[u32]) {
        (&self.items, &self.free)
    }

    /// A table out of its parts; None: they make no sense.
    pub(crate) fn from_parts(items: Vec<T>, free: Vec<u32>, limit: usize) -> Option<Table<T>> {
        let numbers = 1..items.len() as u32;
        if items.first() != Some(&T::default())
            || items.len() > limit
            || !free.iter().all(|id| numbers.contains(id))
        {
            return None;
        }
        let mut used = vec![true; items.len()];
        free.iter().for_each(|&id| used[id as usize] = false);
        let in_use = items.iter().zip(0..).filter(|(_, id)| used[*id as usize]);
        let index = in_use.map(|(item, id)| (item.clone(), id)).collect();
        let collect_at = COLLECT_FROM.max(items.len()).min(limit);
        Some(Table {
            items,
            index,
            free,
            limit,
            collect_at,
        })
    }

    /// For marking what is in use.
    pub fn marks(&self) -> Vec<bool> {
        vec![false; self.items.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{Csi, Handler, Parser, StringKind};

    fn style(sequences: &str) -> Style {
        struct Only(Style);
        impl Handler for Only {
            fn print(&mut self, _: &str) {}
            fn control(&mut self, _: u8) {}
            fn escape(&mut self, _: u8, _: u8) {}
            fn csi(&mut self, csi: &Csi) {
                self.0.apply(csi);
            }
            fn string(&mut self, _: StringKind, _: &[u8]) {}
        }
        let mut only = Only(Style::default());
        Parser::default().feed(sequences.as_bytes(), &mut only);
        only.0
    }

    #[test]
    fn colours_in_every_spelling() {
        let red = Color::Rgb(Rgb(255, 0, 10));
        for s in ["38;2;255;0;10", "38:2:255:0:10", "38:2::255:0:10"] {
            let got = style(&format!("\x1b[{s};1m"));
            assert_eq!(got.foreground, red, "{s}");
            assert!(got.bold, "{s}: what follows a colour is lost");
        }
        assert_eq!(style("\x1b[48;5;200m").background, Color::Indexed(200));
        assert_eq!(style("\x1b[95;44m").foreground, Color::Indexed(13));
        assert_eq!(style("\x1b[38;2;999;0;0m"), Style::default());
        assert_eq!(style("\x1b[38;2m\x1b[38m\x1b[38:7:1m"), Style::default());
    }

    #[test]
    fn underlines_and_resets() {
        let s = style("\x1b[4:3;58:2::1:2:3m");
        assert_eq!(s.underline, Underline::Curly);
        assert_eq!(s.underline_color, Color::Rgb(Rgb(1, 2, 3)));
        // 4;3 is an underline and italics, not a curly line
        let s = style("\x1b[4;3m");
        assert_eq!((s.underline, s.italic), (Underline::Single, true));
        assert!(!style("\x1b[1;2;221m").bold);
        assert!(style("\x1b[1;2;221m").faint);
        assert_eq!(style("\x1b[1;4;31m\x1b[m"), Style::default());
    }

    #[test]
    fn a_table_forgets_what_nobody_uses() {
        let mut table: Table<Style> = Table::new(3);
        let coloured = |n| Style {
            foreground: Color::Indexed(n),
            ..Style::default()
        };
        let one = table.add(coloured(1)).unwrap();
        let two = table.add(coloured(2)).unwrap();
        assert_eq!(table.add(coloured(3)), None);
        let mut used = table.marks();
        used[two as usize] = true;
        table.collect(&used);
        assert_eq!(table.find(&coloured(1)), None);
        assert_eq!(table.find(&coloured(2)), Some(two));
        assert_eq!(table.add(coloured(3)), Some(one));
        assert_eq!(*table.get(0), Style::default());
    }
}
