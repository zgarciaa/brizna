//! Tabs and their panes. A tab holds exactly one pane until splits
//! (milestone 10) add a tree over `panes`.

use crate::session::Session;
use brizna_render::Frame;

/// Identifies a pane in `UserEvent`s for the life of the process; never
/// reused, so an event from a closed pane finds nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaneId(pub u32);

pub struct Pane {
    pub id: PaneId,
    pub session: Session,
    /// Released (`cells` empty, 0×0) while the pane is not drawn.
    pub frame: Frame,
    /// The grid size the PTY has, also while the frame is released.
    pub cols: usize,
    pub rows: usize,
    /// The last OSC 0/2 title, reused across updates.
    pub title: String,
    /// File stem of the shell (`pwsh`), the title until the shell sets one.
    pub program: String,
}

impl Pane {
    /// Releases what a pane that is not drawn does not need: its frame and
    /// the terminal's decode cache. The next snapshot refills every row
    /// (showing the pane marks it dirty).
    pub fn release(&mut self) {
        // `Frame::resize(0, 0)` would keep the capacity.
        self.frame.cells = Vec::new();
        (self.frame.cols, self.frame.rows) = (0, 0);
        self.session.term.lock().release_caches();
    }
}

pub struct Tab {
    pub panes: Vec<Pane>,
    pub focus: PaneId,
}

impl Tab {
    pub fn new(pane: Pane) -> Self {
        Self { focus: pane.id, panes: vec![pane] }
    }

    pub fn focused(&self) -> &Pane {
        self.panes.iter().find(|p| p.id == self.focus).unwrap_or(&self.panes[0])
    }

    pub fn focused_mut(&mut self) -> &mut Pane {
        let i = self.panes.iter().position(|p| p.id == self.focus).unwrap_or(0);
        &mut self.panes[i]
    }

    /// The focused pane's title, or its program while it has none.
    pub fn title(&self) -> &str {
        let p = self.focused();
        if p.title.is_empty() { &p.program } else { &p.title }
    }
}

/// The active tab's index once tab `closed` of `len` (`len` > 1) is removed:
/// the same tab if another one closed, else the one to the right of the
/// closed one, or to its left when it was the last.
pub fn next_active(active: usize, closed: usize, len: usize) -> usize {
    debug_assert!(len > 1 && closed < len && active < len);
    if closed != active {
        if closed < active { active - 1 } else { active }
    } else if closed + 1 < len {
        closed
    } else {
        closed - 1
    }
}

/// Moves the element at `from` to index `to`, shifting the ones between
/// (a tab drag's commit). Reuses the `Vec`.
pub fn move_tab<T>(v: &mut Vec<T>, from: usize, to: usize) {
    if from != to && from < v.len() && to < v.len() {
        let t = v.remove(from);
        v.insert(to, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_a_tab() {
        let moved = |from, to| {
            let mut ids = vec![10, 11, 12, 13];
            move_tab(&mut ids, from, to);
            ids
        };
        // To the right, to the left, to both ends, back to its own slot.
        assert_eq!(moved(0, 2), [11, 12, 10, 13]);
        assert_eq!(moved(3, 1), [10, 13, 11, 12]);
        assert_eq!(moved(0, 3), [11, 12, 13, 10]);
        assert_eq!(moved(3, 0), [13, 10, 11, 12]);
        assert_eq!(moved(2, 2), [10, 11, 12, 13]);
        // Out of range: nothing moves.
        assert_eq!(moved(4, 0), [10, 11, 12, 13]);
        let mut v = Vec::with_capacity(4);
        v.extend([1, 2, 3]);
        move_tab(&mut v, 0, 2);
        assert_eq!((v.as_slice(), v.capacity()), ([2, 3, 1].as_slice(), 4));
    }

    #[test]
    fn closing_the_active_tab() {
        // The first: the one to its right takes its index.
        assert_eq!(next_active(0, 0, 3), 0);
        // A middle one: the one to its right.
        assert_eq!(next_active(1, 1, 3), 1);
        // The last: the one to its left.
        assert_eq!(next_active(2, 2, 3), 1);
        assert_eq!(next_active(1, 1, 2), 0);
    }

    #[test]
    fn closing_another_tab() {
        // Left of the active one: it moves down an index.
        assert_eq!(next_active(2, 0, 3), 1);
        assert_eq!(next_active(2, 1, 4), 1);
        // Right of it: nothing moves.
        assert_eq!(next_active(0, 2, 3), 0);
        assert_eq!(next_active(1, 3, 4), 1);
    }
}
