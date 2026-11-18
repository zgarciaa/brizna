//! Visible screen and scrollback.
//!
//! Phase 0: the scrollback is a `VecDeque` of trimmed rows (no trailing
//! empty cells). Phase 1 replaces it with 64 KiB pages in a ring backed by a
//! `PagePool`; the public interface (`push`, `get`, `len`) stays the same.

use crate::cell::{Cell, trimmed_len};
use std::collections::VecDeque;

#[derive(Clone)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// The line continues on the next row (soft wrap). Used by reflow.
    pub wrapped: bool,
}

impl Row {
    pub fn new(cols: usize) -> Self {
        Self { cells: vec![Cell::EMPTY; cols], wrapped: false }
    }

    pub fn clear(&mut self, blank: Cell) {
        self.cells.fill(blank);
        self.wrapped = false;
    }

    pub fn resize(&mut self, cols: usize) {
        self.cells.resize(cols, Cell::EMPTY);
        // A wide char split by the right edge is no longer valid.
        if let Some(last) = self.cells.last_mut()
            && last.is_wide() {
                *last = Cell::EMPTY;
            }
    }
}

pub struct Screen {
    pub rows: Vec<Row>,
    pub dirty: Vec<bool>,
    cols: usize,
}

impl Screen {
    pub fn new(cols: usize, lines: usize) -> Self {
        Self { rows: (0..lines).map(|_| Row::new(cols)).collect(), dirty: vec![true; lines], cols }
    }

    #[inline]
    pub fn cols(&self) -> usize {
        self.cols
    }

    #[inline]
    pub fn lines(&self) -> usize {
        self.rows.len()
    }

    #[inline]
    pub fn mark(&mut self, row: usize) {
        if let Some(d) = self.dirty.get_mut(row) {
            *d = true;
        }
    }

    pub fn mark_range(&mut self, start: usize, end_inclusive: usize) {
        let end = (end_inclusive + 1).min(self.dirty.len());
        if start < end {
            self.dirty[start..end].fill(true);
        }
    }

    pub fn mark_all(&mut self) {
        self.dirty.fill(true);
    }

    pub fn clear_damage(&mut self) {
        self.dirty.fill(false);
    }

    pub fn clear_all(&mut self, blank: Cell) {
        for r in &mut self.rows {
            r.clear(blank);
        }
        self.mark_all();
    }

    pub fn set_cols(&mut self, cols: usize) {
        self.cols = cols;
        for r in &mut self.rows {
            r.resize(cols);
        }
        self.mark_all();
    }

    pub fn push_bottom(&mut self, row: Row) {
        self.rows.push(row);
        self.dirty.push(true);
    }

    pub fn insert_top(&mut self, row: Row) {
        self.rows.insert(0, row);
        self.dirty.insert(0, true);
    }

    pub fn remove_top(&mut self) -> Row {
        self.dirty.remove(0);
        self.rows.remove(0)
    }

    pub fn truncate(&mut self, lines: usize) {
        self.rows.truncate(lines);
        self.dirty.truncate(lines);
    }
}

pub struct ScrollbackLine {
    pub cells: Box<[Cell]>,
    pub wrapped: bool,
}

pub struct Scrollback {
    lines: VecDeque<ScrollbackLine>,
    max: usize,
}

impl Scrollback {
    pub fn new(max: usize) -> Self {
        Self { lines: VecDeque::new(), max }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Stores a row without its trailing empty cells. Returns `true` if the
    /// oldest line was evicted to make room.
    pub fn push(&mut self, cells: &[Cell], wrapped: bool) -> bool {
        if self.max == 0 {
            return true;
        }
        let len = trimmed_len(cells);
        let evicted = self.lines.len() >= self.max;
        if evicted {
            self.lines.pop_front();
        }
        self.lines.push_back(ScrollbackLine { cells: cells[..len].into(), wrapped });
        evicted
    }

    /// Pops the newest line (when the window grows).
    pub fn pop(&mut self) -> Option<ScrollbackLine> {
        self.lines.pop_back()
    }

    /// `0` = the oldest.
    #[inline]
    pub fn get(&self, idx: usize) -> Option<&ScrollbackLine> {
        self.lines.get(idx)
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.lines.shrink_to_fit();
    }

    /// Bytes used by cells (for `mem-bench` and tests).
    pub fn cell_bytes(&self) -> usize {
        self.lines.iter().map(|l| l.cells.len() * std::mem::size_of::<Cell>()).sum()
    }

    /// Heap bytes owned by the scrollback: line slots plus cells. Excludes
    /// allocator overhead (`mem-bench` measures the real process cost).
    pub fn heap_bytes(&self) -> usize {
        self.lines.capacity() * std::mem::size_of::<ScrollbackLine>() + self.cell_bytes()
    }
}
