//! One cell of the grid.
//!
//! A character may cover a block of cells: a CJK character takes two, and with
//! OSC 66 a program names the width and the scale itself. So a cell does not
//! guess from its neighbours, it knows which part of which block it is.

use serde::{Deserialize, Serialize};

/// What a cell shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Glyph {
    #[default]
    Empty,
    Char(char),
    /// Several code points: an index into the grid's table of clusters.
    Cluster(u32),
}

/// Index into the grid's table of styles; 0 is the default style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StyleId(pub u32);

/// The place of a cell inside the block its character covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    width: u8,
    height: u8,
    x: u8,
    y: u8,
}

impl Part {
    /// OSC 66 allows a scale and a width of at most 7 each.
    pub const MAX_WIDTH: u8 = 7 * 7;
    pub const MAX_HEIGHT: u8 = 7;

    pub const SINGLE: Part = Part {
        width: 1,
        height: 1,
        x: 0,
        y: 0,
    };

    /// The cell at `x`, `y` of a block; None: no such block or no such cell.
    pub fn new(width: u8, height: u8, x: u8, y: u8) -> Option<Part> {
        let fits = width <= Self::MAX_WIDTH && height <= Self::MAX_HEIGHT;
        (fits && x < width && y < height).then_some(Part {
            width,
            height,
            x,
            y,
        })
    }

    pub fn width(self) -> u8 {
        self.width
    }

    pub fn height(self) -> u8 {
        self.height
    }

    /// How far the first cell of the block is: columns to the left, rows up.
    pub fn offset(self) -> (u8, u8) {
        (self.x, self.y)
    }

    /// The first cell carries the character, the renderer draws from it.
    pub fn is_first(self) -> bool {
        self.x == 0 && self.y == 0
    }
}

impl Default for Part {
    fn default() -> Self {
        Part::SINGLE
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub glyph: Glyph,
    pub part: Part,
    pub style: StyleId,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_stays_small() {
        // A history of 100 000 lines by 200 columns is 320 MB at this size.
        assert_eq!(size_of::<Cell>(), 16);
    }

    #[test]
    fn a_blank_cell_is_a_block_of_one() {
        let cell = Cell::default();
        assert_eq!(cell.glyph, Glyph::Empty);
        assert_eq!(cell.part, Part::SINGLE);
        assert!(cell.part.is_first());
    }

    #[test]
    fn a_wide_character_knows_its_second_half() {
        let half = Part::new(2, 1, 1, 0).unwrap();
        assert!(!half.is_first());
        assert_eq!(half.offset(), (1, 0));
    }

    #[test]
    fn impossible_blocks_are_refused() {
        assert_eq!(Part::new(0, 1, 0, 0), None);
        assert_eq!(Part::new(1, 0, 0, 0), None);
        assert_eq!(Part::new(2, 1, 2, 0), None);
        assert_eq!(Part::new(Part::MAX_WIDTH + 1, 1, 0, 0), None);
        assert_eq!(Part::new(1, Part::MAX_HEIGHT + 1, 0, 0), None);
    }
}
