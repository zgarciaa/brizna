//! Visible screen: rows of full-width cells with damage tracking. Rows that
//! scroll off the top of the primary screen go to `scrollback.rs`.

use crate::cell::Cell;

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
    /// Bumped by every change that marks rows, and by layout changes: tells
    /// the scrollback search that rows it scanned may differ now.
    changes: u64,
}

impl Screen {
    pub fn new(cols: usize, lines: usize) -> Self {
        Self { rows: (0..lines).map(|_| Row::new(cols)).collect(), dirty: vec![true; lines], cols, changes: 0 }
    }

    #[inline]
    pub fn cols(&self) -> usize {
        self.cols
    }

    #[inline]
    pub fn lines(&self) -> usize {
        self.rows.len()
    }

    /// Changes so far (see `changes`); only compared for equality.
    #[inline]
    pub fn changes(&self) -> u64 {
        self.changes
    }

    #[inline]
    fn changed(&mut self) {
        self.changes = self.changes.wrapping_add(1);
    }

    #[inline]
    pub fn mark(&mut self, row: usize) {
        self.changed();
        if let Some(d) = self.dirty.get_mut(row) {
            *d = true;
        }
    }

    pub fn mark_range(&mut self, start: usize, end_inclusive: usize) {
        self.changed();
        let end = (end_inclusive + 1).min(self.dirty.len());
        if start < end {
            self.dirty[start..end].fill(true);
        }
    }

    pub fn mark_all(&mut self) {
        self.changed();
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

    /// After the rows were replaced (rewrap): adopts their width and marks
    /// them all dirty.
    pub fn reset_layout(&mut self, cols: usize) {
        self.changed();
        self.cols = cols;
        self.dirty.clear();
        self.dirty.resize(self.rows.len(), true);
    }

    pub fn push_bottom(&mut self, row: Row) {
        self.changed();
        self.rows.push(row);
        self.dirty.push(true);
    }

    pub fn insert_top(&mut self, row: Row) {
        self.changed();
        self.rows.insert(0, row);
        self.dirty.insert(0, true);
    }

    pub fn remove_top(&mut self) -> Row {
        self.changed();
        self.dirty.remove(0);
        self.rows.remove(0)
    }

    pub fn truncate(&mut self, lines: usize) {
        self.changed();
        self.rows.truncate(lines);
        self.dirty.truncate(lines);
    }
}
