//! Lines of cells: the screen and the history above it, in one queue, so that
//! a line that scrolls away does not move.

use crate::cell::{Cell, Glyph, Part, StyleId};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// A line. Cells it does not have are blank: short lines stay short in the
/// history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    cells: Vec<Cell>,
    /// The text goes on in the next line: it did not fit.
    pub wrapped: bool,
}

impl Row {
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    pub fn get(&self, x: usize) -> Cell {
        self.cells.get(x).copied().unwrap_or_default()
    }

    pub(crate) fn from_cells(cells: Vec<Cell>, wrapped: bool) -> Row {
        Row { cells, wrapped }
    }

    fn reset(&mut self, blank: Cell, columns: usize) {
        self.cells.clear();
        self.wrapped = false;
        if blank != Cell::default() {
            self.cells.resize(columns, blank);
        }
    }

    /// No character may cover cells on both sides of `x`: one that does goes.
    fn cut(&mut self, x: usize) {
        let Some(cell) = self.cells.get(x) else {
            return;
        };
        let left = usize::from(cell.part.offset().0);
        if left == 0 {
            return;
        }
        let start = x - left;
        let end = (start + usize::from(cell.part.width())).min(self.cells.len());
        for cell in &mut self.cells[start..end] {
            cell.glyph = Glyph::Empty;
            cell.part = Part::SINGLE;
        }
    }

    /// Makes `x..x + width` ready to be written.
    fn open(&mut self, x: usize, width: usize) -> &mut [Cell] {
        self.cut(x);
        self.cut(x + width);
        if self.cells.len() < x + width {
            self.cells.resize(x + width, Cell::default());
        }
        &mut self.cells[x..x + width]
    }

    /// Printable ASCII, one cell each.
    pub(crate) fn put_ascii(&mut self, x: usize, text: &[u8], style: StyleId) {
        let cell = |&b: &u8| Cell {
            glyph: Glyph::Char(char::from(b)),
            part: Part::SINGLE,
            style,
        };
        if x == self.cells.len() {
            // the usual case: a line grows to the right
            self.cells.extend(text.iter().map(cell));
            return;
        }
        for (place, b) in self.open(x, text.len()).iter_mut().zip(text) {
            *place = cell(b);
        }
    }

    pub(crate) fn put(&mut self, x: usize, glyph: Glyph, width: u8, style: StyleId) {
        for (i, place) in self.open(x, usize::from(width)).iter_mut().enumerate() {
            let part = Part::new(width, 1, i as u8, 0).unwrap_or_default();
            // every cell of the block carries the character: a renderer that
            // starts in the middle knows what is there
            *place = Cell { glyph, part, style };
        }
    }

    pub(crate) fn erase(&mut self, from: usize, to: usize, blank: Cell) {
        self.cut(from);
        self.cut(to);
        if to >= self.cells.len() && blank == Cell::default() {
            self.cells.truncate(from);
        } else if from < to {
            self.open(from, to - from).fill(blank);
        }
    }

    pub(crate) fn insert(&mut self, x: usize, count: usize, columns: usize, blank: Cell) {
        let count = count.min(columns - x);
        self.cut(x);
        if x < self.cells.len() {
            self.cells.splice(x..x, std::iter::repeat_n(blank, count));
            self.cut(columns);
            self.cells.truncate(columns);
        } else if blank != Cell::default() {
            self.open(x, count).fill(blank);
        }
    }

    pub(crate) fn delete(&mut self, x: usize, count: usize, columns: usize, blank: Cell) {
        let end = (x + count).min(columns);
        self.cut(x);
        self.cut(end);
        if x < self.cells.len() {
            let filled = blank != Cell::default();
            if filled {
                self.cells.resize(columns, Cell::default());
            }
            self.cells.drain(x..end.min(self.cells.len()));
            if filled {
                self.cells.resize(columns, blank);
            }
        }
    }

    /// The length without the blanks at the end.
    pub fn used(&self) -> usize {
        let last = self.cells.iter().rposition(|c| *c != Cell::default());
        last.map_or(0, |i| i + 1)
    }
}

/// Where the cursor is on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub x: usize,
    pub y: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Grid {
    /// The history, then the screen: the last `rows` lines.
    lines: VecDeque<Row>,
    columns: usize,
    rows: usize,
    history: usize,
    /// How many lines have left the history for good.
    dropped: u64,
}

impl Grid {
    pub fn new(columns: usize, rows: usize, history: usize) -> Grid {
        Grid {
            lines: (0..rows).map(|_| Row::default()).collect(),
            columns,
            rows,
            history,
            dropped: 0,
        }
    }

    /// Whether a grid that came from elsewhere can be used.
    pub(crate) fn is_sound(&self, columns: usize, rows: usize) -> bool {
        (self.columns, self.rows) == (columns, rows)
            && (rows..=rows.saturating_add(self.history)).contains(&self.lines.len())
            && self.lines.iter().all(|row| row.cells.len() <= columns)
            // these numbers only grow
            && self.dropped < 1 << 62
    }

    fn base(&self) -> usize {
        self.lines.len() - self.rows
    }

    /// A line of the screen.
    pub fn row(&self, y: usize) -> &Row {
        &self.lines[self.base() + y]
    }

    pub(crate) fn row_mut(&mut self, y: usize) -> &mut Row {
        let base = self.base();
        &mut self.lines[base + y]
    }

    /// Lines have numbers that do not change while the text scrolls. The
    /// first one that is still there:
    pub fn first_line(&self) -> u64 {
        self.dropped
    }

    /// The number of the top line of the screen.
    pub fn screen_line(&self) -> u64 {
        self.dropped + self.base() as u64
    }

    pub fn line(&self, number: u64) -> Option<&Row> {
        let index = usize::try_from(number.checked_sub(self.dropped)?).ok()?;
        self.lines.get(index)
    }

    pub(crate) fn rows(&self) -> impl Iterator<Item = &Row> {
        self.lines.iter()
    }

    pub(crate) fn clear_history(&mut self) {
        let base = self.base();
        self.lines.drain(..base);
        self.dropped += base as u64;
    }

    /// Lines `top..=bottom` go up. From the top of the screen they go into the
    /// history.
    pub(crate) fn scroll_up(&mut self, top: usize, bottom: usize, count: usize, blank: Cell) {
        for _ in 0..count.min(bottom - top + 1) {
            let base = self.base();
            let row = if top > 0 {
                self.lines.remove(base + top)
            } else if base >= self.history {
                self.dropped += 1;
                self.lines.pop_front()
            } else {
                let gone = &mut self.lines[base].cells;
                if gone.capacity() > 2 * gone.len() + 32 {
                    gone.shrink_to_fit();
                }
                None
            };
            // the line that is gone lends its memory to the new one
            let mut row = row.unwrap_or_default();
            row.reset(blank, self.columns);
            if bottom + 1 == self.rows {
                self.lines.push_back(row);
            } else {
                let after = self.lines.len() - (self.rows - 1 - bottom);
                self.lines.insert(after, row);
            }
        }
    }

    pub(crate) fn scroll_down(&mut self, top: usize, bottom: usize, count: usize, blank: Cell) {
        let base = self.base();
        for _ in 0..count.min(bottom - top + 1) {
            let mut row = self.lines.remove(base + bottom).unwrap_or_default();
            row.reset(blank, self.columns);
            self.lines.insert(base + top, row);
        }
    }

    /// Lines `0..=bottom` go up, and the first one goes nowhere.
    pub(crate) fn rotate_up(&mut self, bottom: usize, blank: Cell) {
        let base = self.base();
        let mut row = self.lines.remove(base).unwrap_or_default();
        row.reset(blank, self.columns);
        self.lines.insert(base + bottom, row);
    }

    /// The whole screen goes into the history.
    pub(crate) fn push_screen(&mut self, blank: Cell) {
        let used = (0..self.rows).rposition(|y| self.row(y).used() > 0);
        self.scroll_up(0, self.rows - 1, used.map_or(0, |y| y + 1), blank);
    }

    /// Takes a new size. With `reflow` long lines are broken anew. Gives the
    /// cursor back where its text went.
    pub(crate) fn resize(
        &mut self,
        columns: usize,
        rows: usize,
        cursor: Position,
        reflow: bool,
    ) -> Position {
        let top = self.base();
        let mut mark = Mark {
            line: top + cursor.y,
            x: cursor.x,
        };
        let mut top = Mark { line: top, x: 0 };
        if columns != self.columns {
            if reflow {
                self.reflow(columns, &mut mark, &mut top);
            } else {
                for row in &mut self.lines {
                    row.cut(columns);
                    row.cells.truncate(columns);
                }
            }
        }
        // the top line stays the top line; blank lines at the bottom make room
        let wanted = top.line + rows;
        while self.lines.len() > wanted.max(mark.line + 1)
            && self.lines.back().is_some_and(|r| r.used() == 0)
        {
            self.lines.pop_back();
        }
        while self.lines.len() < rows {
            self.lines.push_back(Row::default());
        }
        self.columns = columns;
        self.rows = rows;
        let extra = self.base().saturating_sub(self.history);
        self.lines.drain(..extra);
        self.dropped += extra as u64;
        let line = mark.line.saturating_sub(extra);
        Position {
            x: mark.x.min(columns - 1),
            y: line.saturating_sub(self.base()).min(rows - 1),
        }
    }

    fn reflow(&mut self, columns: usize, cursor: &mut Mark, top: &mut Mark) {
        let old = std::mem::take(&mut self.lines);
        let (old_cursor, old_top) = (*cursor, *top);
        let mut whole: Vec<Cell> = vec![];
        let mut marks: Vec<(&mut Mark, usize)> = vec![];
        let (mut cursor, mut top) = (Some(cursor), Some(top));
        for (i, row) in old.into_iter().enumerate() {
            if i == old_cursor.line
                && let Some(m) = cursor.take()
            {
                marks.push((m, whole.len() + old_cursor.x));
            }
            if i == old_top.line
                && let Some(m) = top.take()
            {
                marks.push((m, whole.len()));
            }
            if whole.is_empty() && !row.wrapped && row.cells.len() <= columns {
                for (m, at) in marks.drain(..) {
                    (m.line, m.x) = (self.lines.len(), at);
                }
                self.lines.push_back(row);
                continue;
            }
            whole.extend_from_slice(&row.cells);
            if !row.wrapped {
                self.break_line(&whole, columns, &mut marks);
                whole.clear();
            }
        }
        if !whole.is_empty() || !marks.is_empty() {
            self.break_line(&whole, columns, &mut marks);
        }
    }

    /// Adds one line of text as rows of `columns` cells. The marks are places
    /// in the text; they are told where they went.
    fn break_line(&mut self, text: &[Cell], columns: usize, marks: &mut Vec<(&mut Mark, usize)>) {
        let used = text.iter().rposition(|c| *c != Cell::default());
        let text = &text[..used.map_or(0, |i| i + 1)];
        let mut start = 0;
        loop {
            let mut end = (start + columns).min(text.len());
            if let Some(cell) = text.get(end) {
                let left = usize::from(cell.part.offset().0);
                // a block wider than the screen is broken after all
                if end - start > left {
                    end -= left;
                }
            }
            let last = end == text.len();
            marks.retain_mut(|(m, at)| {
                let here = last || *at < end;
                if here {
                    (m.line, m.x) = (self.lines.len(), (*at - start).min(columns - 1));
                }
                !here
            });
            self.lines.push_back(Row {
                cells: text[start..end].to_vec(),
                wrapped: !last,
            });
            start = end;
            if last {
                return;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Mark {
    line: usize,
    x: usize,
}
