//! Tabs and their panes: a tab holds its panes and the tree that lays them
//! out (`panes::PaneTree`).

use crate::blocks::{BlockSel, Card, View};
use crate::dock::Dock;
use crate::editor::Editor;
use crate::history::Walk;
use crate::panes::{self, Divider, Metrics, PaneTree};
use crate::scrollbar::ScrollInfo;
use crate::search::SearchBar;
use crate::session::Session;
use crate::suggest::Suggest;
use brizna_render::{Frame, Rect};
use brizna_term::MouseMode;
use std::time::Instant;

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
    /// File stem of the shell (`pwsh`), the title until the shell sets one
    /// or reports a cwd.
    pub program: String,
    /// The last part of the cwd the shell reported, the title while it
    /// sets none.
    pub cwd_name: String,
    /// The mouse mode its terminal had at the last frame that drew it, so
    /// pointer motion nothing reports skips the lock.
    pub mouse_mode: MouseMode,
    /// Its terminal's scroll state at the last frame that drew it.
    pub scroll: ScrollInfo,
    /// The thumb shows until then: the offset changed less than
    /// `scrollbar::SHOW_FOR` before.
    pub scroll_until: Option<Instant>,
    /// The thumb the last frame drew, if any.
    pub thumb: Option<Rect>,
    /// The input editor's buffer and its dock (`[editor] enabled`).
    pub editor: Editor,
    pub dock: Dock,
    /// The editor's Up / Down walk through the history, if one began.
    pub walk: Option<Walk>,
    /// The editor's inline suggestion: its last history lookup.
    pub suggest: Suggest,
    /// The block cards the last frame drew, and the view they were
    /// collected for (reused every frame).
    pub cards: Vec<Card>,
    pub view: View,
    /// The prompt line of the card whose header the last frame pinned at
    /// the top row.
    pub sticky: Option<u64>,
    /// The block a click on its header selected.
    pub block_sel: Option<BlockSel>,
    /// The scrollback search bar, while it is open.
    pub search: Option<Box<SearchBar>>,
    /// The palette's "Toggle the input editor in this pane": the editor is
    /// on here when `[editor] enabled` differs from this.
    pub editor_flip: bool,
}

impl Pane {
    /// A pane for a new session, drawn into `frame` at a grid of
    /// `cols`×`rows`.
    pub fn new(id: PaneId, session: Session, frame: Frame, (cols, rows): (usize, usize), program: String) -> Self {
        Self {
            id,
            session,
            frame,
            cols,
            rows,
            title: String::new(),
            program,
            cwd_name: String::new(),
            mouse_mode: MouseMode::Off,
            scroll: ScrollInfo::default(),
            scroll_until: None,
            thumb: None,
            editor: Editor::default(),
            dock: Dock::default(),
            walk: None,
            suggest: Suggest::default(),
            cards: Vec::new(),
            view: View::default(),
            sticky: None,
            block_sel: None,
            search: None,
            editor_flip: false,
        }
    }

    /// Releases what a pane that is not drawn does not need: its frame and
    /// the terminal's decode cache. The next snapshot refills every row
    /// (showing the pane marks it dirty).
    pub fn release(&mut self) {
        // `Frame::resize(0, 0)` would keep the capacity.
        self.frame.cells = Vec::new();
        (self.frame.cols, self.frame.rows) = (0, 0);
        // Not drawn: no thumb to take away later.
        (self.scroll_until, self.thumb) = (None, None);
        (self.cards, self.sticky) = (Vec::new(), None);
        self.session.term.lock().release_caches();
    }
}

pub struct Tab {
    /// In opening order; the tree says where each one is.
    pub panes: Vec<Pane>,
    pub focus: PaneId,
    pub tree: PaneTree<PaneId>,
    /// The last layout, reused: each pane's rect and the dividers.
    pub rects: Vec<(PaneId, Rect)>,
    pub dividers: Vec<Divider>,
    /// The name the user gave it (a rename), shown instead of the
    /// focused pane's title.
    pub name: Option<String>,
}

impl Tab {
    pub fn new(pane: Pane) -> Self {
        let rects = vec![(pane.id, pane.frame.rect)];
        Self {
            focus: pane.id,
            tree: PaneTree::new(pane.id),
            rects,
            dividers: Vec::new(),
            name: None,
            panes: vec![pane],
        }
    }

    pub fn get(&self, id: PaneId) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }

    /// Pane `id` has a place in the last layout. A pane without one is
    /// covered: not drawn, though its frame keeps the rect it had.
    pub fn is_shown(&self, id: PaneId) -> bool {
        panes::rect_of(&self.rects, id).is_some()
    }

    /// The panes with a place in the last layout: what a frame of the tab
    /// goes over.
    pub fn shown(&self) -> impl Iterator<Item = &Pane> + Clone {
        self.panes.iter().filter(|p| self.is_shown(p.id))
    }

    pub fn shown_mut(&mut self) -> impl Iterator<Item = &mut Pane> {
        let rects = &self.rects;
        self.panes.iter_mut().filter(|p| panes::rect_of(rects, p.id).is_some())
    }

    /// Some pane is covered.
    pub fn covers(&self) -> bool {
        self.rects.len() < self.panes.len()
    }

    /// Lays the tree out in `area` and gives each pane its rect; a pane
    /// whose grid changed resizes its terminal and PTY. Returns whether any
    /// rect or grid changed.
    pub fn lay_out(&mut self, area: Rect, m: &Metrics) -> bool {
        self.tree.layout(area, m, &mut self.rects, &mut self.dividers);
        let mut changed = false;
        for &(id, rect) in &self.rects {
            let Some(p) = self.panes.iter_mut().find(|p| p.id == id) else { continue };
            if p.frame.rect != rect {
                p.frame.rect = rect;
                changed = true;
            }
            let (cols, rows) = panes::grid(rect, m);
            if (cols, rows) != (p.cols, p.rows) {
                (p.cols, p.rows) = (cols, rows);
                p.session.resize(cols, rows);
                changed = true;
            }
        }
        changed
    }

    pub fn focused(&self) -> &Pane {
        self.panes.iter().find(|p| p.id == self.focus).unwrap_or(&self.panes[0])
    }

    pub fn focused_mut(&mut self) -> &mut Pane {
        let i = self.panes.iter().position(|p| p.id == self.focus).unwrap_or(0);
        &mut self.panes[i]
    }

    /// Its name if it has one, else the focused pane's title; while that
    /// has none, its cwd's last part, else its program.
    pub fn title(&self) -> &str {
        if let Some(name) = &self.name {
            return name;
        }
        let p = self.focused();
        [&p.title, &p.cwd_name, &p.program].into_iter().find(|s| !s.is_empty()).map_or("", |s| s.as_str())
    }
}

/// A rename's text as the tab's name: trimmed, one line; empty gives the
/// tab its automatic title back.
pub fn tab_name(text: &str) -> Option<String> {
    let name = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    (!name.is_empty()).then_some(name)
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
    fn rename_text_to_a_name() {
        assert_eq!(tab_name("  api  "), Some("api".into()));
        assert_eq!(tab_name("a\r\nb"), Some("a b".into()));
        assert_eq!(tab_name("   "), None);
        assert_eq!(tab_name(""), None);
    }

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
