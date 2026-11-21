//! Splits: a tab's binary tree of panes and its layout.
//!
//! Pure and generic over the leaf id, so the tests need no session. The
//! tree is an arena (`Vec<Node>` with a free list); a split turns a leaf
//! into a `Split` in place, a close moves the sibling into its parent's
//! slot, so a node's index stays valid until that node is removed.
//!
//! The layout is in physical px: every pane keeps the configured padding
//! inside its rect, a split's first side (`a`) holds whole cells and the
//! remainder (less than a cell) goes to the right or bottom padding of the
//! panes on the second side.

use brizna_render::Rect;

/// Where a split puts its second side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// `b` to the right of `a`: a vertical divider.
    Right,
    /// `b` below `a`: a horizontal divider.
    Down,
}

/// A direction to move the focus in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toward {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeIdx(u32);

#[derive(Clone, Copy, Debug)]
enum Node<L> {
    Leaf(L),
    /// `ratio` is `a`'s share of the extent along `dir`.
    Split { dir: Dir, ratio: f32, a: NodeIdx, b: NodeIdx },
    Free,
}

pub struct PaneTree<L> {
    nodes: Vec<Node<L>>,
    free: Vec<NodeIdx>,
    root: NodeIdx,
}

/// Smallest grid a pane keeps when the window has room for it.
pub const MIN_COLS: usize = 10;
pub const MIN_ROWS: usize = 3;

/// Sizes the layout works with, physical px (whole pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub cell_w: f32,
    pub cell_h: f32,
    /// Inside every pane's rect, on each side.
    pub pad: f32,
    /// A divider's thickness.
    pub divider: f32,
    /// A divider's hit zone across, centered on it.
    pub hit: f32,
}

impl Metrics {
    /// At `scale`: 1 px dividers per 100 %, a 6 logical px hit zone.
    pub fn new(cell_w: f32, cell_h: f32, pad: f32, scale: f64) -> Self {
        Self {
            cell_w,
            cell_h,
            pad,
            divider: scale.round().max(1.0) as f32,
            hit: (6.0 * scale).round() as f32,
        }
    }

    fn cell(&self, dir: Dir) -> f32 {
        match dir {
            Dir::Right => self.cell_w,
            Dir::Down => self.cell_h,
        }
    }

    /// A leaf's minimum: `MIN_COLS` × `MIN_ROWS` cells and its padding.
    fn leaf_min(&self) -> (f32, f32) {
        (2.0 * self.pad + MIN_COLS as f32 * self.cell_w, 2.0 * self.pad + MIN_ROWS as f32 * self.cell_h)
    }
}

/// The grid that fits in a pane's `rect` (at least 1×1).
pub fn grid(rect: Rect, m: &Metrics) -> (usize, usize) {
    let cols = ((rect.w - 2.0 * m.pad) / m.cell_w).floor().max(1.0) as usize;
    let rows = ((rect.h - 2.0 * m.pad) / m.cell_h).floor().max(1.0) as usize;
    (cols, rows)
}

/// A split's divider, from the last layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Divider {
    pub rect: Rect,
    /// Where a press drags it: `Metrics::hit` across, within the split.
    pub hit: Rect,
    pub node: NodeIdx,
    pub dir: Dir,
    /// The split's start along `dir` and the extent its sides share: a
    /// pointer at `p` asks for the ratio `(p − start) / avail`.
    pub start: f32,
    pub avail: f32,
    /// The ratio the laid-out `a` side has (snapped and clamped).
    pub ratio: f32,
}

impl Divider {
    /// The ratio a pointer at (`x`, `y`) asks for.
    pub fn ratio_at(&self, x: f32, y: f32) -> f32 {
        let p = if self.dir == Dir::Right { x } else { y };
        if self.avail <= 0.0 { 0.5 } else { ((p - self.start) / self.avail).clamp(0.0, 1.0) }
    }
}

impl<L: Copy + PartialEq> PaneTree<L> {
    pub fn new(leaf: L) -> Self {
        Self { nodes: vec![Node::Leaf(leaf)], free: Vec::new(), root: NodeIdx(0) }
    }

    fn node(&self, i: NodeIdx) -> Node<L> {
        self.nodes[i.0 as usize]
    }

    fn alloc(&mut self, n: Node<L>) -> NodeIdx {
        match self.free.pop() {
            Some(i) => {
                self.nodes[i.0 as usize] = n;
                i
            }
            None => {
                self.nodes.push(n);
                NodeIdx(self.nodes.len() as u32 - 1)
            }
        }
    }

    fn release(&mut self, i: NodeIdx) {
        self.nodes[i.0 as usize] = Node::Free;
        self.free.push(i);
    }

    fn find(&self, leaf: L) -> Option<NodeIdx> {
        (0..self.nodes.len()).map(|i| NodeIdx(i as u32)).find(|&i| matches!(self.node(i), Node::Leaf(l) if l == leaf))
    }

    fn parent(&self, child: NodeIdx) -> Option<NodeIdx> {
        (0..self.nodes.len())
            .map(|i| NodeIdx(i as u32))
            .find(|&i| matches!(self.node(i), Node::Split { a, b, .. } if a == child || b == child))
    }

    /// Leaves in the tree.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.nodes.iter().filter(|n| matches!(n, Node::Leaf(_))).count()
    }

    /// Nodes in use (leaves and splits); the rest are free for reuse.
    #[cfg(test)]
    fn used(&self) -> usize {
        self.nodes.len() - self.free.len()
    }

    /// Turns `leaf` into a split of ratio 0.5 with `new` as its second
    /// side. Returns false if `leaf` is not in the tree.
    pub fn split(&mut self, leaf: L, dir: Dir, new: L) -> bool {
        let Some(i) = self.find(leaf) else { return false };
        let a = self.alloc(Node::Leaf(leaf));
        let b = self.alloc(Node::Leaf(new));
        self.nodes[i.0 as usize] = Node::Split { dir, ratio: 0.5, a, b };
        true
    }

    /// Removes `leaf`: its sibling subtree takes the parent's place.
    /// Returns the node that now holds that subtree, or `None` if `leaf` is
    /// the root (a tab's last pane) or not in the tree.
    pub fn remove(&mut self, leaf: L) -> Option<NodeIdx> {
        let i = self.find(leaf)?;
        let p = self.parent(i)?;
        let Node::Split { a, b, .. } = self.node(p) else { return None };
        let sibling = if a == i { b } else { a };
        self.nodes[p.0 as usize] = self.node(sibling);
        self.release(i);
        self.release(sibling);
        Some(p)
    }

    /// Appends the leaves under `node` to `out`, `a` sides first.
    pub fn leaves_of(&self, node: NodeIdx, out: &mut Vec<L>) {
        match self.node(node) {
            Node::Leaf(l) => out.push(l),
            Node::Split { a, b, .. } => {
                self.leaves_of(a, out);
                self.leaves_of(b, out);
            }
            Node::Free => {}
        }
    }

    pub fn set_ratio(&mut self, node: NodeIdx, r: f32) {
        if let Node::Split { ratio, .. } = &mut self.nodes[node.0 as usize] {
            *ratio = r.clamp(0.0, 1.0);
        }
    }

    /// The smallest (width, height) that gives every leaf under `node` its
    /// minimum.
    fn min_size(&self, node: NodeIdx, m: &Metrics) -> (f32, f32) {
        match self.node(node) {
            Node::Leaf(_) | Node::Free => m.leaf_min(),
            Node::Split { dir, a, b, .. } => {
                let (aw, ah) = self.min_size(a, m);
                let (bw, bh) = self.min_size(b, m);
                match dir {
                    Dir::Right => (aw + m.divider + bw, ah.max(bh)),
                    Dir::Down => (aw.max(bw), ah + m.divider + bh),
                }
            }
        }
    }

    /// Lays the tree out in `area`: the panes' rects into `rects` and the
    /// dividers into `dividers` (an outer split's before the ones inside
    /// it), both cleared first.
    pub fn layout(&self, area: Rect, m: &Metrics, rects: &mut Vec<(L, Rect)>, dividers: &mut Vec<Divider>) {
        rects.clear();
        dividers.clear();
        self.lay(self.root, area, m, rects, dividers);
    }

    fn lay(&self, node: NodeIdx, r: Rect, m: &Metrics, rects: &mut Vec<(L, Rect)>, dividers: &mut Vec<Divider>) {
        match self.node(node) {
            Node::Leaf(l) => rects.push((l, r)),
            Node::Free => {}
            Node::Split { dir, ratio, a, b } => {
                let (start, extent) = match dir {
                    Dir::Right => (r.x, r.w),
                    Dir::Down => (r.y, r.h),
                };
                let div = m.divider.min(extent);
                let avail = extent - div;
                let cell = m.cell(dir);
                let along = |s: (f32, f32)| if dir == Dir::Right { s.0 } else { s.1 };
                let (min_a, min_b) = (along(self.min_size(a, m)), along(self.min_size(b, m)));
                // `a`'s cells: what the ratio asks for, clamped so that both
                // sides get their minimum; `a`'s minimum wins when both
                // cannot.
                let want = ((ratio * avail - 2.0 * m.pad) / cell).round();
                let most = ((avail - min_b - 2.0 * m.pad) / cell).floor();
                let least = ((min_a - 2.0 * m.pad) / cell).ceil();
                let n = want.min(most).max(least).max(0.0);
                let a_ext = (2.0 * m.pad + n * cell).min(avail).max(0.0);
                let b_ext = avail - a_ext;
                let (ra, rd, rb) = match dir {
                    Dir::Right => (
                        Rect::new(r.x, r.y, a_ext, r.h),
                        Rect::new(r.x + a_ext, r.y, div, r.h),
                        Rect::new(r.x + a_ext + div, r.y, b_ext, r.h),
                    ),
                    Dir::Down => (
                        Rect::new(r.x, r.y, r.w, a_ext),
                        Rect::new(r.x, r.y + a_ext, r.w, div),
                        Rect::new(r.x, r.y + a_ext + div, r.w, b_ext),
                    ),
                };
                // The hit zone, centered on the divider, within the split.
                let mid = start + a_ext + div / 2.0;
                let lo = (mid - m.hit / 2.0).floor();
                let (lo, hi) = (lo.max(start), (lo + m.hit).min(start + extent));
                let hit = match dir {
                    Dir::Right => Rect::new(lo, r.y, hi - lo, r.h),
                    Dir::Down => Rect::new(r.x, lo, r.w, hi - lo),
                };
                let snapped = if avail > 0.0 { a_ext / avail } else { ratio };
                dividers.push(Divider { rect: rd, hit, node, dir, start, avail, ratio: snapped });
                self.lay(a, ra, m, rects, dividers);
                self.lay(b, rb, m, rects, dividers);
            }
        }
    }
}

fn contains(r: Rect, x: f32, y: f32) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// Whether a pane laid out in `rect` can be split along `dir` with both
/// sides at their minimum.
pub fn fits_split(rect: Rect, dir: Dir, m: &Metrics) -> bool {
    let (w, h) = m.leaf_min();
    match dir {
        Dir::Right => rect.w >= 2.0 * w + m.divider && rect.h >= h,
        Dir::Down => rect.h >= 2.0 * h + m.divider && rect.w >= w,
    }
}

/// The pane under (`x`, `y`), its padding included; none over a divider.
pub fn pane_at<L: Copy>(rects: &[(L, Rect)], x: f32, y: f32) -> Option<L> {
    rects.iter().find(|(_, r)| contains(*r, x, y)).map(|&(l, _)| l)
}

/// The divider whose hit zone is under (`x`, `y`); at a junction the outer
/// split's (laid out first).
pub fn divider_at(dividers: &[Divider], x: f32, y: f32) -> Option<&Divider> {
    dividers.iter().find(|d| contains(d.hit, x, y))
}

pub fn rect_of<L: Copy + PartialEq>(rects: &[(L, Rect)], leaf: L) -> Option<Rect> {
    rects.iter().find(|(l, _)| *l == leaf).map(|&(_, r)| r)
}

/// The pane to focus from `from` toward a side: among the panes beyond
/// that edge which overlap it on the other axis, the nearest; ties go to
/// the largest overlap, then to the top or left one.
pub fn neighbor<L: Copy + PartialEq>(rects: &[(L, Rect)], from: L, toward: Toward) -> Option<L> {
    let f = rect_of(rects, from)?;
    let mut best: Option<(f32, f32, f32, L)> = None;
    for &(l, r) in rects {
        if l == from {
            continue;
        }
        let (gap, overlap, pos) = match toward {
            Toward::Right => (r.x - (f.x + f.w), f.y.max(r.y) - (f.y + f.h).min(r.y + r.h), r.y),
            Toward::Left => (f.x - (r.x + r.w), f.y.max(r.y) - (f.y + f.h).min(r.y + r.h), r.y),
            Toward::Down => (r.y - (f.y + f.h), f.x.max(r.x) - (f.x + f.w).min(r.x + r.w), r.x),
            Toward::Up => (f.y - (r.y + r.h), f.x.max(r.x) - (f.x + f.w).min(r.x + r.w), r.x),
        };
        // `overlap` is negated: smaller is better, like the other keys.
        if gap < 0.0 || overlap >= 0.0 {
            continue;
        }
        let key = (gap, overlap, pos);
        if best.is_none_or(|(g, o, p, _)| key < (g, o, p)) {
            best = Some((gap, overlap, pos, l));
        }
    }
    best.map(|(.., l)| l)
}

/// Among `candidates`, the pane whose rect is nearest the point (`x`, `y`)
/// (the first one on a tie).
pub fn nearest<L: Copy + PartialEq>(rects: &[(L, Rect)], candidates: &[L], x: f32, y: f32) -> Option<L> {
    let dist = |r: Rect| {
        let dx = (r.x - x).max(x - (r.x + r.w)).max(0.0);
        let dy = (r.y - y).max(y - (r.y + r.h)).max(0.0);
        dx * dx + dy * dy
    };
    let mut best: Option<(f32, L)> = None;
    for &c in candidates {
        let Some(r) = rect_of(rects, c) else { continue };
        let d = dist(r);
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, c));
        }
    }
    best.map(|(_, l)| l)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 13×26 px cells, 15 px padding, 1 px dividers: 17 px Hack at 125 %.
    fn m125() -> Metrics {
        Metrics::new(13.0, 26.0, 15.0, 1.25)
    }

    fn metrics(scale: f64) -> Metrics {
        // Cell sizes close to 17 px Hack at line height 1.2.
        let (w, h) = match (scale * 100.0) as u32 {
            100 => (10.0, 21.0),
            125 => (13.0, 26.0),
            _ => (15.0, 31.0),
        };
        Metrics::new(w, h, (12.0 * scale).round() as f32, scale)
    }

    /// The tab area of a `w`×`h` logical window at `scale`, below a 36
    /// logical px bar.
    fn area(w: f64, h: f64, scale: f64) -> Rect {
        let bar = (36.0 * scale).round() as f32;
        Rect::new(0.0, bar, (w * scale).round() as f32, (h * scale).round() as f32 - bar)
    }

    fn lay(t: &PaneTree<u32>, a: Rect, m: &Metrics) -> (Vec<(u32, Rect)>, Vec<Divider>) {
        let (mut r, mut d) = (Vec::new(), Vec::new());
        t.layout(a, m, &mut r, &mut d);
        (r, d)
    }

    fn grid_of(rects: &[(u32, Rect)], l: u32, m: &Metrics) -> (usize, usize) {
        grid(rect_of(rects, l).unwrap(), m)
    }

    /// The rects and dividers tile `a` exactly: their areas add up and no
    /// two overlap.
    fn assert_tiles(a: Rect, rects: &[(u32, Rect)], dividers: &[Divider]) {
        let all: Vec<Rect> = rects.iter().map(|&(_, r)| r).chain(dividers.iter().map(|d| d.rect)).collect();
        let sum: f32 = all.iter().map(|r| r.w * r.h).sum();
        assert_eq!(sum, a.w * a.h, "areas add up");
        for (i, p) in all.iter().enumerate() {
            assert!(p.w >= 0.0 && p.h >= 0.0, "{p:?}");
            assert!(p.x >= a.x && p.y >= a.y && p.x + p.w <= a.x + a.w && p.y + p.h <= a.y + a.h, "{p:?} in {a:?}");
            for q in &all[i + 1..] {
                let ov = (p.x + p.w).min(q.x + q.w) > p.x.max(q.x) && (p.y + p.h).min(q.y + q.h) > p.y.max(q.y);
                assert!(!ov, "{p:?} overlaps {q:?}");
            }
            for v in [p.x, p.y, p.w, p.h] {
                assert_eq!(v, v.round(), "whole pixels: {p:?}");
            }
        }
    }

    /// Splits the newest pane right, down, right, down, …
    fn alternating(n: u32) -> PaneTree<u32> {
        let mut t = PaneTree::new(0);
        for i in 1..n {
            let dir = if i % 2 == 1 { Dir::Right } else { Dir::Down };
            assert!(t.split(i - 1, dir, i));
        }
        t
    }

    #[test]
    fn sizes_at_125() {
        // 1400×800 logical at 125 %: 1750×955 px below the 45 px bar.
        let m = m125();
        let a = Rect::new(0.0, 45.0, 1750.0, 955.0);
        assert_eq!(grid(a, &m), (132, 35));
        let (r, _) = lay(&alternating(2), a, &m);
        assert_eq!((grid_of(&r, 0, &m), grid_of(&r, 1, &m)), ((65, 35), (64, 35)));
        let (r, _) = lay(&alternating(3), a, &m);
        assert_eq!((grid_of(&r, 1, &m), grid_of(&r, 2, &m)), ((64, 17), (64, 17)));
        let (r, _) = lay(&alternating(4), a, &m);
        assert_eq!((grid_of(&r, 2, &m), grid_of(&r, 3, &m)), ((31, 17), (31, 17)));
        let (r, d) = lay(&alternating(5), a, &m);
        assert_eq!((grid_of(&r, 3, &m), grid_of(&r, 4, &m)), ((31, 8), (31, 8)));
        assert_eq!(grid_of(&r, 0, &m), (65, 35));
        assert_eq!(d.len(), 4);
        // The first divider: 1 px right of pane 0's 875 px.
        assert_eq!(d[0].rect, Rect::new(875.0, 45.0, 1.0, 955.0));
        assert_tiles(a, &r, &d);
    }

    #[test]
    fn snapping_at_every_scale() {
        for scale in [1.0, 1.25, 1.5] {
            let m = metrics(scale);
            for (w, h) in [(1000.0, 640.0), (1400.0, 800.0), (1913.0, 1047.0)] {
                let a = area(w, h, scale);
                for n in 1..=5 {
                    let t = alternating(n);
                    let (r, d) = lay(&t, a, &m);
                    assert_eq!(r.len(), n as usize);
                    assert_tiles(a, &r, &d);
                    for &(l, rect) in &r {
                        let (cols, rows) = grid(rect, &m);
                        let spare_w = rect.w - 2.0 * m.pad - cols as f32 * m.cell_w;
                        let spare_h = rect.h - 2.0 * m.pad - rows as f32 * m.cell_h;
                        assert!(spare_w >= 0.0 && spare_w < m.cell_w, "{scale} {w}x{h} n={n} pane {l}: {spare_w}");
                        assert!(spare_h >= 0.0 && spare_h < m.cell_h, "{scale} {w}x{h} n={n} pane {l}: {spare_h}");
                    }
                    // Each split's `a` side, a leaf here, has no spare px
                    // along the split.
                    for dv in &d {
                        let Node::Split { a: ai, dir, .. } = t.node(dv.node) else { panic!() };
                        if let Node::Leaf(l) = t.node(ai) {
                            let rect = rect_of(&r, l).unwrap();
                            let (ext, cell) = if dir == Dir::Right { (rect.w, m.cell_w) } else { (rect.h, m.cell_h) };
                            let cells = (ext - 2.0 * m.pad) / cell;
                            assert_eq!(cells, cells.round(), "{scale} {w}x{h} n={n} pane {l}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn closing_collapses_and_reuses_nodes() {
        let m = m125();
        let a = Rect::new(0.0, 45.0, 1750.0, 955.0);
        // 0 | (1 / (2 | (3 / 4)))
        let mut t = alternating(5);
        assert_eq!(t.used(), 9);
        let (r, _) = lay(&t, a, &m);
        let r3 = rect_of(&r, 3).unwrap();
        let r4 = rect_of(&r, 4).unwrap();
        // Closing `b` at the deepest level: 3 takes the parent's rect.
        let holder = t.remove(4).unwrap();
        let mut leaves = Vec::new();
        t.leaves_of(holder, &mut leaves);
        assert_eq!(leaves, [3]);
        let (r, d) = lay(&t, a, &m);
        assert_eq!(rect_of(&r, 3).unwrap(), Rect::new(r3.x, r3.y, r3.w, r4.y + r4.h - r3.y));
        assert_tiles(a, &r, &d);
        assert_eq!((t.len(), t.used()), (4, 7));
        // Closing an `a` side in the middle: 1's sibling subtree (2 | 3)
        // takes its parent's place and rect.
        let r1 = rect_of(&r, 1).unwrap();
        let holder = t.remove(1).unwrap();
        leaves.clear();
        t.leaves_of(holder, &mut leaves);
        assert_eq!(leaves, [2, 3]);
        let (r, d) = lay(&t, a, &m);
        let r2 = rect_of(&r, 2).unwrap();
        assert_eq!((r2.y, r2.h), (r1.y, 955.0));
        assert_tiles(a, &r, &d);
        // Freed nodes are reused by the next split.
        let before = t.nodes.len();
        assert!(t.split(0, Dir::Down, 9));
        assert_eq!(t.nodes.len(), before);
        // The root cannot be removed.
        let mut one = PaneTree::new(7u32);
        assert_eq!(one.remove(7), None);
        assert_eq!(one.remove(8), None);
        // A split put back (a failed spawn) leaves the leaf as it was.
        assert!(one.split(7, Dir::Right, 8));
        assert!(one.remove(8).is_some());
        let (r, d) = lay(&one, a, &m);
        assert_eq!((r, d.len()), (vec![(7, a)], 0));
    }

    #[test]
    fn focus_after_a_close_goes_to_the_nearest() {
        let m = m125();
        let a = Rect::new(0.0, 45.0, 1750.0, 955.0);
        // 0 | (1 / 2): closing 0 leaves 1 and 2; its center is level with
        // the top of 2 (the second side is the taller), so 2.
        let mut t = alternating(3);
        let (r, _) = lay(&t, a, &m);
        let c = rect_of(&r, 0).unwrap();
        let (cx, cy) = (c.x + c.w / 2.0, c.y + c.h / 2.0);
        let holder = t.remove(0).unwrap();
        let mut leaves = Vec::new();
        t.leaves_of(holder, &mut leaves);
        let (r, _) = lay(&t, a, &m);
        assert_eq!(nearest(&r, &leaves, cx, cy), Some(2));
        // (0 / 1) | 2 with 2 closed: its center is right of both; the
        // nearest by rect is the one level with it vertically.
        let mut t = PaneTree::new(0u32);
        t.split(0, Dir::Right, 2);
        t.split(0, Dir::Down, 1);
        let (r, _) = lay(&t, a, &m);
        let c = rect_of(&r, 1).unwrap();
        assert_eq!(nearest(&r, &[0, 1], 1700.0, c.y + 10.0), Some(1));
    }

    #[test]
    fn minimums_and_clamps() {
        let m = m125();
        let a = Rect::new(0.0, 45.0, 1750.0, 955.0);
        let mut t = alternating(2);
        let root = t.root;
        // The ratio clamps at 10 columns on either side.
        for (ratio, want) in [(0.0, (10, 119)), (1.0, (119, 10)), (0.3, (38, 91))] {
            t.set_ratio(root, ratio);
            let (r, _) = lay(&t, a, &m);
            assert_eq!((grid_of(&r, 0, &m).0, grid_of(&r, 1, &m).0), want, "ratio {ratio}");
        }
        // A nested subtree's minimum: 0 | (1 | 2) keeps 1 and 2 at 10
        // columns each when the root divider is dragged right.
        let mut t = PaneTree::new(0u32);
        t.split(0, Dir::Right, 1);
        t.split(1, Dir::Right, 2);
        t.set_ratio(t.root, 1.0);
        let (r, d) = lay(&t, a, &m);
        assert_eq!((grid_of(&r, 1, &m).0, grid_of(&r, 2, &m).0), (10, 10));
        assert_tiles(a, &r, &d);
        // Heights: a vertical split's side needs the taller of its sides.
        let mut t = PaneTree::new(0u32);
        t.split(0, Dir::Down, 1);
        t.split(1, Dir::Right, 2);
        t.split(2, Dir::Down, 3);
        t.set_ratio(t.root, 1.0);
        let (r, _) = lay(&t, a, &m);
        assert_eq!((grid_of(&r, 2, &m).1, grid_of(&r, 3, &m).1), (3, 3));
        // Splits that fit and ones that do not.
        let one = Rect::new(0.0, 0.0, 2.0 * (30.0 + 130.0) + 1.0, 30.0 + 78.0);
        assert!(fits_split(one, Dir::Right, &m));
        assert!(!fits_split(Rect { w: one.w - 1.0, ..one }, Dir::Right, &m));
        assert!(!fits_split(one, Dir::Down, &m));
        assert!(fits_split(Rect { h: 2.0 * 108.0 + 1.0, ..one }, Dir::Down, &m));
    }

    #[test]
    fn a_window_below_the_minimum() {
        let m = m125();
        // 360×160 logical at 125 % (MIN_SIZE), below the bar.
        let a = Rect::new(0.0, 45.0, 450.0, 155.0);
        for n in 1..=5 {
            let (r, d) = lay(&alternating(n), a, &m);
            assert_tiles(a, &r, &d);
            // The first pane: what the ratio asks for while the rest fits,
            // then its minimum.
            assert_eq!(grid_of(&r, 0, &m).0, [32, 15, 15, 10, 10][n as usize - 1], "n={n}");
        }
        // Nothing at all: no negative sizes.
        let a = Rect::new(0.0, 45.0, 0.0, 0.0);
        let (r, d) = lay(&alternating(3), a, &m);
        assert_tiles(a, &r, &d);
    }

    #[test]
    fn a_dragged_ratio_survives_a_resize() {
        let m = m125();
        let a = Rect::new(0.0, 45.0, 1750.0, 955.0);
        let mut t = alternating(2);
        let (_, d) = lay(&t, a, &m);
        // The pointer 5 columns left of the divider.
        let dv = d[0];
        t.set_ratio(dv.node, dv.ratio_at(dv.rect.x - 65.0, 500.0));
        let (r, d) = lay(&t, a, &m);
        assert_eq!(grid_of(&r, 0, &m).0, 60);
        // The snapped ratio stored, as the app does after a drag frame.
        t.set_ratio(d[0].node, d[0].ratio);
        let (r, _) = lay(&t, a, &m);
        assert_eq!(grid_of(&r, 0, &m).0, 60);
        // Wider, narrower and back: the same share, the same 60 columns
        // at the end.
        for w in [2200.0, 900.0, 1750.0] {
            let (r, _) = lay(&t, Rect { w, ..a }, &m);
            assert!(grid_of(&r, 0, &m).0 >= 10);
        }
        let (r, _) = lay(&t, a, &m);
        assert_eq!(grid_of(&r, 0, &m).0, 60);
        // Past the minimum: clamped, and the stored ratio is the clamp's.
        t.set_ratio(d[0].node, d[0].ratio_at(5.0, 500.0));
        let (r, d) = lay(&t, a, &m);
        assert_eq!(grid_of(&r, 0, &m).0, 10);
        assert!((d[0].ratio - 160.0 / 1749.0).abs() < 1e-6);
    }

    #[test]
    fn directional_focus() {
        let m = m125();
        let a = Rect::new(0.0, 45.0, 1750.0, 955.0);
        // A 2×2 grid: (0 / 2) | (1 / 3).
        let mut t = PaneTree::new(0u32);
        t.split(0, Dir::Right, 1);
        t.split(0, Dir::Down, 2);
        t.split(1, Dir::Down, 3);
        let (r, _) = lay(&t, a, &m);
        assert_eq!(neighbor(&r, 0, Toward::Right), Some(1));
        assert_eq!(neighbor(&r, 0, Toward::Down), Some(2));
        assert_eq!(neighbor(&r, 3, Toward::Left), Some(2));
        assert_eq!(neighbor(&r, 3, Toward::Up), Some(1));
        assert_eq!(neighbor(&r, 0, Toward::Left), None);
        assert_eq!(neighbor(&r, 0, Toward::Up), None);
        // An L: 0 | (1 / 2). From 0 to the right both overlap it; the
        // larger overlap wins: 2, which takes the extra 10 px.
        let (r, _) = lay(&alternating(3), a, &m);
        assert_eq!(neighbor(&r, 0, Toward::Right), Some(2));
        assert_eq!(neighbor(&r, 2, Toward::Left), Some(0));
        assert_eq!(neighbor(&r, 1, Toward::Left), Some(0));
        // With 1 taller than 2, 1.
        let mut t = alternating(3);
        let split = t.find(1).and_then(|i| t.parent(i)).unwrap();
        t.set_ratio(split, 0.7);
        let (r, _) = lay(&t, a, &m);
        assert_eq!(neighbor(&r, 0, Toward::Right), Some(1));
        // Equal overlaps (945 px high: two 472 px rows): the top one.
        let (r, _) = lay(&alternating(3), Rect { h: 945.0, ..a }, &m);
        assert_eq!(rect_of(&r, 1).unwrap().h, rect_of(&r, 2).unwrap().h);
        assert_eq!(neighbor(&r, 0, Toward::Right), Some(1));
        // Three side by side: the nearest, not the farther one.
        let mut t = PaneTree::new(0u32);
        t.split(0, Dir::Right, 1);
        t.split(1, Dir::Right, 2);
        let (r, _) = lay(&t, a, &m);
        assert_eq!(neighbor(&r, 0, Toward::Right), Some(1));
        assert_eq!(neighbor(&r, 1, Toward::Right), Some(2));
        assert_eq!(neighbor(&r, 2, Toward::Left), Some(1));
        assert_eq!(neighbor(&r, 1, Toward::Down), None);
    }

    #[test]
    fn hit_zones() {
        let m = m125();
        let a = Rect::new(0.0, 45.0, 1750.0, 955.0);
        // 0 | (1 / 2).
        let (r, d) = lay(&alternating(3), a, &m);
        let v = d[0];
        // 8 px (6 logical) across, centered on the 1 px divider at 875.
        assert_eq!(v.hit, Rect::new(871.0, 45.0, 8.0, 955.0));
        assert_eq!(divider_at(&d, 871.0, 500.0).map(|d| d.dir), Some(Dir::Right));
        assert_eq!(divider_at(&d, 878.0, 500.0).map(|d| d.dir), Some(Dir::Right));
        assert!(divider_at(&d, 879.0, 500.0).is_none());
        // The zone wins over the panes' padding on both sides.
        assert_eq!(pane_at(&r, 872.0, 500.0), Some(0));
        assert_eq!(pane_at(&r, 877.0, 500.0), Some(1));
        // On the divider itself there is no pane.
        assert_eq!(pane_at(&r, 875.0, 500.0), None);
        // The horizontal divider of the right side.
        let h = d[1];
        assert_eq!(h.dir, Dir::Down);
        let y = h.rect.y;
        assert_eq!(divider_at(&d, 1200.0, y).map(|d| d.node), Some(h.node));
        // At the junction the outer (vertical) divider wins.
        assert_eq!(divider_at(&d, 876.0, y).map(|d| d.node), Some(v.node));
        // Past the window's edge nothing is hit.
        assert_eq!(pane_at(&r, 1750.0, 500.0), None);
        assert!(divider_at(&d, 1200.0, 44.0).is_none());
    }
}
