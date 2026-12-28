//! Tabs and their panes: a tab holds its panes and the tree that lays them
//! out (`panes::PaneTree`).

use crate::blocks::{BlockSel, Card, View};
use crate::chrome::TabLabel;
use crate::dock::Dock;
use crate::editor::Editor;
use crate::history::Walk;
use crate::notices::Mark;
use crate::panes::{self, Divider, Metrics, PaneTree};
use crate::scrollbar::ScrollInfo;
use crate::search::SearchBar;
use crate::session::Session;
use crate::shells::Shell;
use crate::suggest::Suggest;
use brizna_render::{Frame, Rect};
use brizna_term::MouseMode;
use std::rc::Rc;
use std::time::Instant;

/// Identifies a pane in `UserEvent`s for the life of the process; never
/// reused, so an event from a closed pane finds nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaneId(pub u32);

pub struct Pane {
    pub id: PaneId,
    pub session: Session,
    /// The shell it was opened with, which its splits get; `None` is the
    /// config's `[shell]`.
    pub shell: Option<Rc<Shell>>,
    /// Released (`cells` empty, 0×0) while the pane is not drawn.
    pub frame: Frame,
    /// The grid size the PTY has, also while the frame is released.
    pub cols: usize,
    pub rows: usize,
    /// The cell the grid was laid out with, physical px: a covered pane may
    /// be behind its window's text size.
    pub cell: (f32, f32),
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
    /// What happened in it since it was last in view, for its tab to show.
    pub mark: Option<Mark>,
}

impl Pane {
    /// A pane for a new session of `shell`, drawn into `frame` at a grid of
    /// `cols`×`rows` with the cell of `m`.
    pub fn new(
        id: PaneId,
        session: Session,
        shell: Option<Rc<Shell>>,
        frame: Frame,
        (cols, rows): (usize, usize),
        m: &Metrics,
        program: String,
    ) -> Self {
        Self {
            id,
            session,
            shell,
            frame,
            cols,
            rows,
            cell: (m.cell_w, m.cell_h),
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
            mark: None,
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
    /// The focused pane takes the whole tab; the tree keeps every place.
    pub maximized: bool,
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
            maximized: false,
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

    pub fn covered_mut(&mut self) -> impl Iterator<Item = &mut Pane> {
        let rects = &self.rects;
        self.panes.iter_mut().filter(|p| panes::rect_of(rects, p.id).is_none())
    }

    /// Some pane is covered.
    pub fn covers(&self) -> bool {
        self.rects.len() < self.panes.len()
    }

    /// Lays the tree out in `area` and gives each pane its rect; a pane
    /// whose grid changed resizes its terminal and PTY. With a pane
    /// maximized only that one has a rect: the covered ones keep the grid
    /// they had, and their programs see nothing. A new cell size is a change
    /// of the text size, `configured` when it is the config's: the panes keep
    /// their whole scrollback through it. Returns whether any rect or grid
    /// changed.
    pub fn lay_out(&mut self, area: Rect, m: &Metrics, configured: bool) -> bool {
        let full = self.maximized.then_some(self.focus);
        place(&self.tree, full, area, m, &mut self.rects, &mut self.dividers);
        let mut changed = false;
        for &(id, rect) in &self.rects {
            let Some(p) = self.panes.iter_mut().find(|p| p.id == id) else { continue };
            if p.frame.rect != rect {
                p.frame.rect = rect;
                changed = true;
            }
            let (cols, rows) = panes::grid(rect, m);
            let refit = (cols, rows) != (p.cols, p.rows);
            (p.cols, p.rows) = (cols, rows);
            if p.cell != (m.cell_w, m.cell_h) {
                p.cell = (m.cell_w, m.cell_h);
                p.session.resize_text(cols, rows, configured, refit);
            } else if refit {
                p.session.resize(cols, rows);
            }
            changed |= refit;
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

    /// What the title bar shows for it.
    pub fn label(&self) -> TabLabel<'_> {
        TabLabel {
            title: self.title(),
            maximized: self.maximized,
            mark: self.panes.iter().filter_map(|p| p.mark).max(),
        }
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

/// The panes' places in `area`: the tree's, or the whole of it for `full`
/// (a maximized pane) and none for the rest, with no dividers.
fn place<L: Copy + PartialEq>(
    tree: &PaneTree<L>,
    full: Option<L>,
    area: Rect,
    m: &Metrics,
    rects: &mut Vec<(L, Rect)>,
    dividers: &mut Vec<Divider>,
) {
    let Some(full) = full else { return tree.layout(area, m, rects, dividers) };
    rects.clear();
    dividers.clear();
    rects.push((full, area));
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

    /// Panes 0, 1 right of it, 2 below 1; what `lay_out` does with grids.
    struct Fake {
        tree: PaneTree<u32>,
        rects: Vec<(u32, Rect)>,
        dividers: Vec<Divider>,
        grids: [(usize, usize); 3],
    }

    const M: Metrics = Metrics { cell_w: 10.0, cell_h: 20.0, pad: 12.0, divider: 1.0, hit: 6.0 };

    impl Fake {
        fn new() -> Self {
            let mut tree = PaneTree::new(0);
            assert!(tree.split(0, panes::Dir::Right, 1) && tree.split(1, panes::Dir::Down, 2));
            Self { tree, rects: Vec::new(), dividers: Vec::new(), grids: [(0, 0); 3] }
        }

        fn lay(&mut self, full: Option<u32>, area: Rect) {
            place(&self.tree, full, area, &M, &mut self.rects, &mut self.dividers);
            for &(id, r) in &self.rects {
                self.grids[id as usize] = panes::grid(r, &M);
            }
        }
    }

    #[test]
    fn a_maximized_pane_takes_the_area_and_gives_it_back() {
        let area = Rect::new(0.0, 36.0, 1000.0, 600.0);
        let mut t = Fake::new();
        t.lay(None, area);
        let (rects, dividers, grids) = (t.rects.clone(), t.dividers.clone(), t.grids);
        assert_eq!((rects.len(), dividers.len()), (3, 2));
        // One rect, the whole area, and no dividers; the covered panes keep
        // their grids.
        t.lay(Some(1), area);
        assert_eq!((t.rects.as_slice(), t.dividers.len()), ([(1, area)].as_slice(), 0));
        assert_eq!((t.grids[0], t.grids[2]), (grids[0], grids[2]));
        assert_eq!(t.grids[1], panes::grid(area, &M));
        t.lay(None, area);
        assert_eq!((t.rects, t.dividers, t.grids), (rects, dividers, grids));
    }

    #[test]
    fn a_new_area_reaches_the_covered_panes_on_restore() {
        let (area, wide) = (Rect::new(0.0, 36.0, 1000.0, 600.0), Rect::new(0.0, 36.0, 1600.0, 900.0));
        let mut t = Fake::new();
        t.lay(None, area);
        let before = t.grids;
        t.lay(Some(0), area);
        t.lay(Some(0), wide);
        assert_eq!(t.grids[0], panes::grid(wide, &M));
        assert_eq!(t.grids[1..], before[1..]);
        t.lay(None, wide);
        let mut fresh = Fake::new();
        fresh.lay(None, wide);
        assert_eq!((t.rects, t.grids), (fresh.rects, fresh.grids));
    }

    #[test]
    fn closing_the_maximized_pane_gives_its_place_to_the_sibling() {
        let area = Rect::new(0.0, 36.0, 1000.0, 600.0);
        let mut t = Fake::new();
        t.lay(Some(1), area);
        assert!(t.tree.remove(1).is_some());
        t.lay(None, area);
        assert_eq!((t.rects.len(), t.dividers.len()), (2, 1));
        assert!(panes::rect_of(&t.rects, 1).is_none());
        // With one pane left, maximized or not is the same.
        assert!(t.tree.remove(2).is_some());
        t.lay(None, area);
        assert_eq!(t.rects, [(0, area)]);
        t.lay(Some(0), area);
        assert_eq!(t.rects, [(0, area)]);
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
