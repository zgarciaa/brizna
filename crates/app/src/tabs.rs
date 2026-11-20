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

#[cfg(test)]
mod tests {
    use super::*;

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
