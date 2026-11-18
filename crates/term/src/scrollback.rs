//! Paged scrollback of logical lines.
//!
//! Rows that leave the top of the primary screen are copied into fixed
//! 64 KiB pages kept in a ring. A page holds *segments*: the content of one
//! logical line (see `reflow.rs`), without pads or trailing empty cells. A
//! soft-wrapped row extends the newest segment, so a logical line is a
//! chain of segments linked by their `wrapped` flag; it only spans several
//! segments when it is too long to move to the next page whole.
//!
//! Rows are not stored: every segment is laid out at the scrollback's
//! width, and its header caches how many rows that takes. A resize
//! recounts them (`set_width`) instead of copying cells. Each segment is
//! laid out on its own, so a line split across pages gets a short row at
//! the split.
//!
//! Cells grow from the front of a page's buffer and segment headers from the
//! back; the page is full when they meet, so an empty line costs one 8-byte
//! header.
//!
//! Every page owns the styles and grapheme clusters of its cells (ids are
//! remapped when a row is copied in): the terminal's tables never scan the
//! scrollback, and recycling a page frees them all at once.
//!
//! Emptied pages go back to a pool of at most `POOL_MAX` pages, so a full
//! scrollback reuses its oldest page instead of allocating; the rest are
//! returned to the allocator.

use crate::cell::{Cell, GRAPHEME};
use crate::grapheme::GraphemeTable;
use crate::reflow::{content_len, count_rows, row_end};
use crate::style::{Style, StyleId, StyleTable};
use crate::tables::Tables;
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

/// Size of a page's cell buffer.
pub const PAGE_BYTES: usize = 64 * 1024;
const PAGE_WORDS: usize = PAGE_BYTES / size_of::<Cell>();
/// Free pages kept for reuse.
const POOL_MAX: usize = 4;
/// Widest row stored: a row plus its header must fit in an empty page.
/// Wider rows are cut.
const MAX_COLS: usize = PAGE_WORDS - 1;
/// A line that continues past a full page moves to the next one whole if it
/// is at most this long, so only longer lines are split.
const MOVE_MAX: usize = PAGE_WORDS / 4;

/// Segment header, packed into one buffer word:
/// `start:16 | len:16 | rows:16 | wide:1 | wrapped:1` (from the low bits;
/// `wide` and `wrapped` are bits 62 and 63).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seg {
    /// First cell in the page buffer.
    start: u16,
    /// Stored cells.
    len: u16,
    /// Rows at the scrollback's width (at least 1 once written).
    rows: u16,
    /// The content may hold wide chars (layout has to scan it).
    wide: bool,
    /// The logical line continues in the next segment.
    wrapped: bool,
}

impl Seg {
    fn pack(self) -> Cell {
        Cell::from_raw(
            self.start as u64
                | (self.len as u64) << 16
                | (self.rows as u64) << 32
                | (self.wide as u64) << 62
                | (self.wrapped as u64) << 63,
        )
    }

    fn unpack(c: Cell) -> Self {
        let w = c.raw();
        Self {
            start: w as u16,
            len: (w >> 16) as u16,
            rows: (w >> 32) as u16,
            wide: w >> 62 & 1 != 0,
            wrapped: w >> 63 != 0,
        }
    }

    /// End of the row starting at `pos` of `cells` (this segment's content).
    #[inline]
    fn row_end(self, cells: &[Cell], pos: usize, cols: usize) -> usize {
        if self.wide { row_end(cells, pos, cols) } else { (pos + cols).min(cells.len()) }
    }

    /// Range of row `j` within `cells` (this segment's content).
    fn row(self, cells: &[Cell], j: usize, cols: usize) -> Range<usize> {
        if !self.wide {
            let lo = (j * cols).min(cells.len());
            return lo..(lo + cols).min(cells.len());
        }
        let mut pos = 0;
        for _ in 0..j {
            pos = row_end(cells, pos, cols);
        }
        pos..row_end(cells, pos, cols)
    }
}

struct Page {
    buf: Box<[Cell]>,
    /// Creation order, to find a page again after others were evicted.
    seq: u64,
    /// Cells written from the front.
    used: usize,
    /// Segment headers written from the back (`buf[PAGE_WORDS - 1 - i]`).
    segs: usize,
    /// First live segment; older ones were evicted.
    first: usize,
    /// Live rows at the scrollback's width.
    rows: usize,
    /// Page-local style ids; `[0]` is the default style.
    styles: Vec<Style>,
    /// Page-local clusters: cluster `id` is `clusters[ends[id - 1]..ends[id]]`
    /// (`ends[0] == 0`, id 0 is never used).
    clusters: String,
    cluster_ends: Vec<u32>,
}

impl Page {
    fn new() -> Self {
        Self {
            buf: vec![Cell::EMPTY; PAGE_WORDS].into_boxed_slice(),
            seq: 0,
            used: 0,
            segs: 0,
            first: 0,
            rows: 0,
            styles: vec![Style::default()],
            clusters: String::new(),
            cluster_ends: vec![0],
        }
    }

    fn reset(&mut self) {
        self.used = 0;
        self.segs = 0;
        self.first = 0;
        self.rows = 0;
        self.styles.truncate(1);
        self.clusters.clear();
        self.cluster_ends.truncate(1);
    }

    #[inline]
    fn free(&self) -> usize {
        PAGE_WORDS - self.used - self.segs
    }

    #[inline]
    fn seg(&self, i: usize) -> Seg {
        Seg::unpack(self.buf[PAGE_WORDS - 1 - i])
    }

    #[inline]
    fn set_seg(&mut self, i: usize, s: Seg) {
        self.buf[PAGE_WORDS - 1 - i] = s.pack();
    }

    /// Newest segment, if any is live.
    #[inline]
    fn last_seg(&self) -> Option<Seg> {
        (self.segs > self.first).then(|| self.seg(self.segs - 1))
    }

    #[inline]
    fn cells(&self, s: Seg) -> &[Cell] {
        &self.buf[s.start as usize..s.start as usize + s.len as usize]
    }

    #[inline]
    fn tables(&self) -> Tables<'_> {
        Tables::arena(&self.styles, &self.clusters, &self.cluster_ends)
    }

    fn live_cells(&self) -> usize {
        (self.first..self.segs).map(|i| self.seg(i).len as usize).sum()
    }

    fn heap_bytes(&self) -> usize {
        PAGE_BYTES
            + self.styles.capacity() * size_of::<Style>()
            + self.clusters.capacity()
            + self.cluster_ends.capacity() * size_of::<u32>()
    }
}

fn hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Lookup maps of the newest page.
#[derive(Default)]
struct Dedup {
    styles: HashMap<Style, StyleId>,
    /// Cluster hash -> page id. On a (rare) collision the second cluster is
    /// stored again.
    clusters: HashMap<u64, u32>,
}

impl Dedup {
    fn style(&mut self, page: &mut Page, st: Style) -> StyleId {
        if st == Style::default() {
            return 0;
        }
        *self.styles.entry(st).or_insert_with(|| {
            page.styles.push(st);
            // A page holds at most PAGE_WORDS cells, so ids fit in 16 bits.
            (page.styles.len() - 1) as StyleId
        })
    }

    fn cluster(&mut self, page: &mut Page, text: &str) -> u32 {
        let h = hash(text);
        if let Some(&id) = self.clusters.get(&h) {
            let (a, b) = (page.cluster_ends[id as usize - 1], page.cluster_ends[id as usize]);
            if page.clusters[a as usize..b as usize] == *text {
                return id;
            }
        }
        page.clusters.push_str(text);
        page.cluster_ends.push(page.clusters.len() as u32);
        let id = (page.cluster_ends.len() - 1) as u32;
        self.clusters.entry(h).or_insert(id);
        id
    }

    fn clear(&mut self) {
        self.styles.clear();
        self.clusters.clear();
    }

    /// Points the maps at `page` (when the page being written changes back).
    fn rebuild(&mut self, page: &Page) {
        self.clear();
        for (id, &st) in page.styles.iter().enumerate().skip(1) {
            self.styles.insert(st, id as StyleId);
        }
        for id in 1..page.cluster_ends.len() {
            let (a, b) = (page.cluster_ends[id - 1] as usize, page.cluster_ends[id] as usize);
            self.clusters.entry(hash(&page.clusters[a..b])).or_insert(id as u32);
        }
    }

    /// Appends `cells` (ids resolved through `src`) at the end of `page`'s
    /// cells, remapping ids into the page.
    fn copy_in(&mut self, page: &mut Page, cells: &[Cell], src: Tables<'_>) {
        // Neighbor cells usually share a style: cache the last remap.
        let mut last: Option<(StyleId, StyleId)> = None;
        for (k, &c) in cells.iter().enumerate() {
            let mut out = c;
            let id = c.style();
            if id != 0 {
                let pid = match last {
                    Some((a, b)) if a == id => b,
                    _ => {
                        let pid = self.style(page, *src.style(c));
                        last = Some((id, pid));
                        pid
                    }
                };
                out = out.with_style(pid);
            }
            if c.is_grapheme() {
                let gid = self.cluster(page, src.cluster(c));
                out = Cell::cluster(gid, out.style()).with_flags(c.flags()).with_link(c.link());
            }
            page.buf[page.used + k] = out;
        }
        page.used += cells.len();
    }

    fn heap_bytes(&self) -> usize {
        // hashbrown: one control byte per bucket plus the entry.
        self.styles.capacity() * (size_of::<(Style, StyleId)>() + 1)
            + self.clusters.capacity() * (size_of::<(u64, u32)>() + 1)
    }
}

/// A scrollback position that survives a width change (see `anchor`).
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    seq: u64,
    seg: usize,
    /// Buffer index of the row's first cell.
    pos: usize,
}

pub struct Scrollback {
    pages: VecDeque<Page>,
    pool: Vec<Page>,
    /// Live rows over all pages.
    rows: usize,
    /// Row cap (`scrollback.lines` in the config).
    max: usize,
    /// Width rows are laid out at.
    cols: usize,
    next_seq: u64,
    dedup: Dedup,
}

impl Scrollback {
    pub fn new(max: usize, cols: usize) -> Self {
        Self {
            pages: VecDeque::new(),
            pool: Vec::new(),
            rows: 0,
            max,
            cols: cols.max(1),
            next_seq: 0,
            dedup: Dedup::default(),
        }
    }

    /// Rows stored, at the current width.
    #[inline]
    pub fn len(&self) -> usize {
        self.rows
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.rows == 0
    }

    /// The newest line continues on the screen.
    fn continues(&self) -> bool {
        self.pages.back().and_then(Page::last_seg).is_some_and(|s| s.wrapped)
    }

    /// Ends the newest line here: the screen row it continued in was erased
    /// or moved away.
    pub fn end_line(&mut self) {
        if let Some(p) = self.pages.back_mut()
            && let Some(mut s) = p.last_seg()
        {
            s.wrapped = false;
            p.set_seg(p.segs - 1, s);
        }
    }

    fn new_page(&mut self) {
        let mut page = self.pool.pop().unwrap_or_else(Page::new);
        page.reset();
        page.seq = self.next_seq;
        self.next_seq += 1;
        self.pages.push_back(page);
        self.dedup.clear();
    }

    /// Opens an empty segment in the newest page (which has room for it).
    fn open_segment(&mut self) {
        let p = self.pages.back_mut().expect("a page to write to");
        let seg = Seg { start: p.used as u16, len: 0, rows: 0, wide: false, wrapped: false };
        p.set_seg(p.segs, seg);
        p.segs += 1;
    }

    /// Moves the newest segment into a new page.
    fn move_last_segment(&mut self) {
        let mut old = self.pages.pop_back().expect("a segment to move");
        let s = old.last_seg().expect("a segment to move");
        self.new_page();
        self.open_segment();
        let p = self.pages.back_mut().expect("the new page");
        self.dedup.copy_in(p, old.cells(s), old.tables());
        p.set_seg(0, Seg { start: 0, ..s });
        p.rows = s.rows as usize;
        old.used = s.start as usize;
        old.segs -= 1;
        old.rows -= s.rows as usize;
        if old.first == old.segs {
            self.recycle(old);
        } else {
            self.pages.insert(self.pages.len() - 1, old);
        }
    }

    /// Appends a row leaving the screen. `wrapped` means it continues on the
    /// next row (soft wrap). Style ids and clusters are resolved through
    /// `src` and remapped into the page. Returns `true` if the oldest row was
    /// evicted to make room.
    pub fn push(&mut self, cells: &[Cell], wrapped: bool, src: Tables<'_>) -> bool {
        if self.max == 0 {
            return true;
        }
        let cells = &cells[..cells.len().min(MAX_COLS)];
        let cells = &cells[..content_len(cells, wrapped)];
        let n = cells.len();

        let mut extend = self.continues();
        if extend && !wrapped && n == 0 {
            // An empty last row stays a row of its own (see `reflow.rs`).
            self.end_line();
            extend = false;
        }
        if extend {
            let p = self.pages.back().expect("the line being extended");
            if p.free() < n {
                if p.last_seg().is_some_and(|s| s.len as usize + n <= MOVE_MAX) {
                    self.move_last_segment();
                } else {
                    self.new_page();
                    self.open_segment();
                }
            }
        } else {
            if self.pages.back().is_none_or(|p| p.free() < n + 1) {
                self.new_page();
            }
            self.open_segment();
        }

        let p = self.pages.back_mut().expect("the newest page holds the segment");
        self.dedup.copy_in(p, cells, src);
        let i = p.segs - 1;
        let mut s = p.seg(i);
        debug_assert_eq!(s.start as usize + s.len as usize + n, p.used);
        s.len += n as u16;
        s.wide |= cells.iter().any(|c| c.is_wide());
        s.wrapped = wrapped;
        let rows = count_rows(p.cells(s), self.cols, s.wide);
        let added = rows - s.rows as usize;
        s.rows = rows as u16;
        p.set_seg(i, s);
        p.rows += added;
        self.rows += added;

        let evicted = self.rows > self.max;
        self.evict_to_max();
        evicted
    }

    fn evict_to_max(&mut self) {
        while self.rows > self.max {
            self.evict_oldest_row();
        }
    }

    fn evict_oldest_row(&mut self) {
        let cols = self.cols;
        let Some(p) = self.pages.front_mut() else { return };
        let mut s = p.seg(p.first);
        if s.rows > 1 {
            // Drop the first row of a multi-row segment.
            let adv = s.row_end(p.cells(s), 0, cols) as u16;
            s.start += adv;
            s.len -= adv;
            s.rows -= 1;
            p.set_seg(p.first, s);
        } else {
            p.first += 1;
        }
        p.rows -= 1;
        self.rows -= 1;
        if p.first == p.segs {
            // The newest row is always live (max >= 1), so this is never the
            // page being written.
            debug_assert!(self.pages.len() > 1);
            if let Some(page) = self.pages.pop_front() {
                self.recycle(page);
            }
        }
    }

    fn recycle(&mut self, mut page: Page) {
        if self.pool.len() < POOL_MAX {
            page.reset();
            self.pool.push(page);
        }
    }

    /// Lays every line out again at `cols`: recounts rows, copies nothing.
    /// Rows past the cap after narrowing are evicted.
    pub fn set_width(&mut self, cols: usize) {
        let cols = cols.max(1);
        if cols == self.cols {
            return;
        }
        self.cols = cols;
        let mut total = 0;
        for p in &mut self.pages {
            let mut rows = 0;
            for i in p.first..p.segs {
                let mut s = p.seg(i);
                s.rows = count_rows(p.cells(s), cols, s.wide) as u16;
                p.set_seg(i, s);
                rows += s.rows as usize;
            }
            p.rows = rows;
            total += rows;
        }
        self.rows = total;
        self.evict_to_max();
    }

    /// If the newest line continues on the screen, removes its last segment
    /// and appends its cells to `out` with ids from the terminal's tables,
    /// so the screen can rewrap it with its tail. Returns the rows removed.
    pub fn pop_wrapped_tail(&mut self, out: &mut Vec<Cell>, styles: &mut StyleTable, graphemes: &mut GraphemeTable) -> usize {
        let Some(p) = self.pages.back_mut() else { return 0 };
        let Some(s) = p.last_seg().filter(|s| s.wrapped) else { return 0 };
        let t = p.tables();
        out.reserve(s.len as usize);
        for &c in p.cells(s) {
            // No collection while the cells live outside the screens.
            let sid = if c.style() == 0 { 0 } else { styles.intern(*t.style(c)) };
            out.push(if !c.is_grapheme() {
                c.with_style(sid)
            } else if let Some(g) = graphemes.intern(t.cluster(c)) {
                Cell::cluster(g, sid).with_flags(c.flags()).with_link(c.link())
            } else {
                let base = char::from_u32(t.base(c)).unwrap_or(' ');
                Cell::new(base, sid).with_flags(c.flags() & !GRAPHEME).with_link(c.link())
            });
        }
        let rows = s.rows as usize;
        p.used = s.start as usize;
        p.segs -= 1;
        p.rows -= rows;
        self.rows -= rows;
        if p.first == p.segs {
            if let Some(page) = self.pages.pop_back() {
                self.recycle(page);
            }
            match self.pages.back() {
                Some(p) => self.dedup.rebuild(p),
                None => self.dedup.clear(),
            }
        }
        rows
    }

    /// Page, segment and row within the segment of row `idx` (`0` = the
    /// oldest).
    fn locate(&self, idx: usize) -> Option<(usize, usize, usize)> {
        if idx >= self.rows {
            return None;
        }
        // Walk pages from the closer end; the view usually sits near the bottom.
        let (pi, base) = if idx < self.rows / 2 {
            let mut base = 0;
            let mut pi = 0;
            while base + self.pages[pi].rows <= idx {
                base += self.pages[pi].rows;
                pi += 1;
            }
            (pi, base)
        } else {
            let mut base = self.rows;
            let mut pi = self.pages.len();
            loop {
                pi -= 1;
                base -= self.pages[pi].rows;
                if idx >= base {
                    break (pi, base);
                }
            }
        };
        let p = &self.pages[pi];
        let mut r = base;
        for si in p.first..p.segs {
            let rows = p.seg(si).rows as usize;
            if idx < r + rows {
                return Some((pi, si, idx - r));
            }
            r += rows;
        }
        None
    }

    /// Row `idx` (`0` = the oldest) with the tables that resolve its cells.
    /// The slice may be shorter than the width (trailing cells are empty).
    pub fn row(&self, idx: usize) -> Option<(&[Cell], Tables<'_>)> {
        let (pi, si, j) = self.locate(idx)?;
        let p = &self.pages[pi];
        let s = p.seg(si);
        let cells = p.cells(s);
        Some((&cells[s.row(cells, j, self.cols)], p.tables()))
    }

    /// Visits up to `count` rows starting at `start` (`0` = the oldest), in
    /// order, each with the tables of its page.
    pub fn for_each_row(&self, start: usize, count: usize, mut f: impl FnMut(&[Cell], Tables<'_>)) {
        let Some((mut pi, mut si, mut j)) = self.locate(start) else { return };
        let cols = self.cols;
        let mut left = count.min(self.rows - start);
        while left > 0 {
            let p = &self.pages[pi];
            let tables = p.tables();
            while si < p.segs && left > 0 {
                let s = p.seg(si);
                let cells = p.cells(s);
                let mut pos = s.row(cells, j, cols).start;
                while j < s.rows as usize && left > 0 {
                    let end = s.row_end(cells, pos, cols);
                    f(&cells[pos..end], tables);
                    pos = end;
                    j += 1;
                    left -= 1;
                }
                si += 1;
                j = 0;
            }
            pi += 1;
            if let Some(next) = self.pages.get(pi) {
                si = next.first;
            }
        }
    }

    /// Remembers where row `idx` starts, to find it again after a width
    /// change (rows evicted meanwhile are lost).
    pub fn anchor(&self, idx: usize) -> Option<Anchor> {
        let (pi, si, j) = self.locate(idx)?;
        let p = &self.pages[pi];
        let s = p.seg(si);
        let pos = s.start as usize + s.row(p.cells(s), j, self.cols).start;
        Some(Anchor { seq: p.seq, seg: si, pos })
    }

    /// Current index of the row holding the anchored cell. If that part of
    /// its line was evicted, the line's first live row; `None` if the whole
    /// page is gone.
    pub fn find(&self, a: Anchor) -> Option<usize> {
        let mut base = 0;
        for p in &self.pages {
            if p.seq != a.seq {
                base += p.rows;
                continue;
            }
            if a.seg < p.first {
                return Some(base);
            }
            if a.seg >= p.segs {
                return None;
            }
            base += (p.first..a.seg).map(|i| p.seg(i).rows as usize).sum::<usize>();
            let s = p.seg(a.seg);
            let cells = p.cells(s);
            let off = a.pos.saturating_sub(s.start as usize);
            let (mut pos, mut j) = (0, 0);
            while j + 1 < s.rows as usize {
                let end = s.row_end(cells, pos, self.cols);
                if end > off {
                    break;
                }
                pos = end;
                j += 1;
            }
            return Some(base + j);
        }
        None
    }

    /// Drops every row. Up to `POOL_MAX` pages are kept for reuse, the rest
    /// go back to the allocator.
    pub fn clear(&mut self) {
        while let Some(page) = self.pages.pop_back() {
            self.recycle(page);
        }
        self.pages.shrink_to_fit();
        self.rows = 0;
        self.dedup = Dedup::default();
    }

    /// Bytes of live cells (for tests and `mem-bench`).
    pub fn cell_bytes(&self) -> usize {
        self.pages.iter().map(Page::live_cells).sum::<usize>() * size_of::<Cell>()
    }

    /// Heap bytes owned by the scrollback: pages in use and pooled, their
    /// tables and the dedup maps. Excludes allocator overhead (`mem-bench`
    /// measures the real process cost).
    pub fn heap_bytes(&self) -> usize {
        (self.pages.capacity() + self.pool.capacity()) * size_of::<Page>()
            + self.pages.iter().chain(&self.pool).map(Page::heap_bytes).sum::<usize>()
            + self.dedup.heap_bytes()
    }

    #[cfg(test)]
    fn segments(&self) -> usize {
        self.pages.iter().map(|p| p.segs - p.first).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::{SPACER, WIDE};
    use crate::style::Color;

    struct Src {
        styles: StyleTable,
        graphemes: GraphemeTable,
    }

    impl Src {
        fn new() -> Self {
            Self { styles: StyleTable::new(), graphemes: GraphemeTable::new() }
        }

        fn t(&self) -> Tables<'_> {
            Tables::new(&self.styles, &self.graphemes)
        }
    }

    fn row(text: &str, cols: usize) -> Vec<Cell> {
        let mut v: Vec<Cell> = text.chars().map(|c| Cell::new(c, 0)).collect();
        v.resize(cols, Cell::EMPTY);
        v
    }

    fn text(sb: &Scrollback, idx: usize) -> String {
        let (cells, t) = sb.row(idx).unwrap();
        let mut s = String::new();
        cells.iter().for_each(|&c| t.push_text(c, &mut s));
        s
    }

    fn all_text(sb: &Scrollback) -> Vec<String> {
        (0..sb.len()).map(|i| text(sb, i)).collect()
    }

    /// Rows as `for_each_row` hands them out.
    fn visited(sb: &Scrollback) -> Vec<String> {
        let mut out = Vec::new();
        sb.for_each_row(0, sb.len(), |cells, t| {
            let mut s = String::new();
            cells.iter().for_each(|&c| t.push_text(c, &mut s));
            out.push(s);
        });
        out
    }

    #[test]
    fn header_roundtrip() {
        let s = Seg { start: 8191, len: 8192, rows: 65535, wide: true, wrapped: true };
        assert_eq!(Seg::unpack(s.pack()), s);
        let s = Seg { start: 0, len: 0, rows: 1, wide: false, wrapped: false };
        assert_eq!(Seg::unpack(s.pack()), s);
        let s = Seg { start: 3, len: 4, rows: 5, wide: false, wrapped: true };
        assert_eq!(Seg::unpack(s.pack()), s);
    }

    #[test]
    fn rows_are_trimmed_and_ordered() {
        let src = Src::new();
        let mut sb = Scrollback::new(100, 80);
        for w in ["one", "", "three"] {
            sb.push(&row(w, 80), false, src.t());
        }
        assert_eq!(sb.len(), 3);
        assert_eq!(all_text(&sb), ["one", "", "three"]);
        assert_eq!(sb.cell_bytes(), 8 * 8);
        assert!(sb.row(3).is_none());
    }

    #[test]
    fn soft_wrapped_rows_form_one_segment() {
        let src = Src::new();
        let mut sb = Scrollback::new(100, 4);
        sb.push(&row("abcd", 4), true, src.t());
        // Empty continuation rows (e.g. erased after the wrap) still count.
        sb.push(&row("", 4), true, src.t());
        sb.push(&row("ef", 4), false, src.t());
        sb.push(&row("next", 4), false, src.t());
        assert_eq!(sb.segments(), 2);
        assert_eq!(all_text(&sb), ["abcd", "    ", "ef", "next"]);
        assert_eq!(visited(&sb), all_text(&sb));
    }

    #[test]
    fn empty_last_row_of_a_wrapped_line_is_its_own_line() {
        let src = Src::new();
        let mut sb = Scrollback::new(100, 4);
        sb.push(&row("abcd", 4), true, src.t());
        sb.push(&row("", 4), false, src.t());
        assert_eq!(sb.segments(), 2);
        assert_eq!(all_text(&sb), ["abcd", ""]);
    }

    #[test]
    fn set_width_relays_lines_out() {
        let src = Src::new();
        let mut sb = Scrollback::new(100, 4);
        sb.push(&row("abcd", 4), true, src.t());
        sb.push(&row("efgh", 4), true, src.t());
        sb.push(&row("ij", 4), false, src.t());
        sb.push(&row("kl", 4), false, src.t());
        assert_eq!(all_text(&sb), ["abcd", "efgh", "ij", "kl"]);
        sb.set_width(6);
        assert_eq!(all_text(&sb), ["abcdef", "ghij", "kl"]);
        assert_eq!(visited(&sb), all_text(&sb));
        sb.set_width(3);
        assert_eq!(all_text(&sb), ["abc", "def", "ghi", "j", "kl"]);
        // New rows are laid out at the new width.
        sb.push(&row("mno", 3), true, src.t());
        sb.push(&row("p", 3), false, src.t());
        assert_eq!(&all_text(&sb)[5..], ["mno", "p"]);
        sb.set_width(4);
        assert_eq!(all_text(&sb), ["abcd", "efgh", "ij", "kl", "mnop"]);
    }

    #[test]
    fn wide_chars_are_not_split() {
        let src = Src::new();
        let mut sb = Scrollback::new(100, 5);
        let mut cells = row("ab", 5);
        cells[2] = Cell::new('日', 0).with_flags(WIDE);
        cells[3] = Cell::EMPTY.with_flags(SPACER);
        cells[4] = Cell::new('c', 0);
        sb.push(&cells, false, src.t());
        assert_eq!(all_text(&sb), ["ab日c"]);
        sb.set_width(3);
        // "ab" + pad, then the wide char.
        assert_eq!(all_text(&sb), ["ab", "日c"]);
        assert_eq!(visited(&sb), all_text(&sb));
        // A pad stored on a wrapped row is dropped.
        let mut sb = Scrollback::new(100, 3);
        let mut first = row("ab", 3);
        first[2] = Cell::EMPTY.with_flags(SPACER);
        let mut second = row("", 3);
        second[0] = Cell::new('日', 0).with_flags(WIDE);
        second[1] = Cell::EMPTY.with_flags(SPACER);
        sb.push(&first, true, src.t());
        sb.push(&second, false, src.t());
        assert_eq!(all_text(&sb), ["ab", "日"]);
        sb.set_width(4);
        assert_eq!(all_text(&sb), ["ab日"]);
    }

    #[test]
    fn narrowing_past_the_cap_evicts() {
        let src = Src::new();
        let mut sb = Scrollback::new(4, 8);
        sb.push(&row("abcdefgh", 8), false, src.t());
        sb.push(&row("ijklmnop", 8), false, src.t());
        sb.set_width(2);
        assert_eq!(all_text(&sb), ["ij", "kl", "mn", "op"]);
    }

    #[test]
    fn anchor_follows_its_line_across_widths() {
        let src = Src::new();
        let mut sb = Scrollback::new(100, 4);
        for w in ["aaaa", "bbbb"] {
            sb.push(&row(w, 4), true, src.t());
        }
        sb.push(&row("cc", 4), false, src.t());
        sb.push(&row("dd", 4), false, src.t());
        // Row 2 is "cc" (the last row of the first line).
        let a = sb.anchor(2).unwrap();
        sb.set_width(8);
        assert_eq!(sb.find(a), Some(1));
        sb.set_width(2);
        assert_eq!(text(&sb, sb.find(a).unwrap()), "cc");
        let a = sb.anchor(4).unwrap();
        assert_eq!(text(&sb, 4), "cc");
        sb.set_width(3);
        // "aaa", "abb", "bbc", "c": the anchored 'c' is on row 2.
        assert_eq!(text(&sb, sb.find(a).unwrap()), "bbc");
    }

    #[test]
    fn pop_wrapped_tail_returns_the_line_to_the_screen() {
        let mut src = Src::new();
        let red = src.styles.intern(Style { fg: Color::Indexed(1), ..Default::default() });
        let mut sb = Scrollback::new(100, 4);
        sb.push(&row("x", 4), false, src.t());
        let mut r = row("abcd", 4);
        r[0] = Cell::new('a', red);
        sb.push(&r, true, src.t());
        sb.push(&row("efgh", 4), true, src.t());
        let mut out = Vec::new();
        let mut styles = StyleTable::new();
        let mut graphemes = GraphemeTable::new();
        assert_eq!(sb.pop_wrapped_tail(&mut out, &mut styles, &mut graphemes), 2);
        assert_eq!(sb.len(), 1);
        assert_eq!(out.len(), 8);
        assert_eq!(styles.get(out[0].style()).fg, Color::Indexed(1));
        assert_eq!(sb.pop_wrapped_tail(&mut out, &mut styles, &mut graphemes), 0);
        // Pushing continues from where it was.
        sb.push(&row("yz", 4), false, src.t());
        assert_eq!(all_text(&sb), ["x", "yz"]);
    }

    #[test]
    fn popping_a_whole_page_points_dedup_back_at_the_previous_one() {
        let mut src = Src::new();
        let red = src.styles.intern(Style { fg: Color::Indexed(1), ..Default::default() });
        let blue = src.styles.intern(Style { fg: Color::Indexed(4), ..Default::default() });
        let cols = 100;
        let (mut r, mut b) = (row("r", cols), row("b", cols));
        r[0] = Cell::new('r', red);
        b[0] = Cell::new('b', blue);
        let mut sb = Scrollback::new(10_000, cols);
        for _ in 0..10 {
            sb.push(&r, false, src.t());
        }
        // A line too long to move: it continues in a second page, whose
        // dedup maps `blue` to page id 1.
        while sb.pages.len() < 2 {
            sb.push(&b, true, src.t());
        }
        sb.push(&b, true, src.t());
        let mut out = Vec::new();
        let (mut st, mut gr) = (StyleTable::new(), GraphemeTable::new());
        while sb.pop_wrapped_tail(&mut out, &mut st, &mut gr) > 0 {}
        assert_eq!((sb.pages.len(), sb.len()), (1, 10));
        // In the first page id 1 is `red`: `blue` must not reuse it.
        sb.push(&b, false, src.t());
        let (cells, t) = sb.row(10).unwrap();
        assert_eq!(t.style(cells[0]).fg, Color::Indexed(4));
    }

    #[test]
    fn long_wrapped_line_moves_to_the_next_page_whole() {
        let src = Src::new();
        let cols = 100;
        let mut sb = Scrollback::new(10_000, cols);
        // Leave room for two more rows of a line in the first page.
        let fill = (PAGE_WORDS - 2 * (cols + 1) - 10) / (cols + 1);
        for i in 0..fill {
            sb.push(&row(&format!("{i:0>100}"), cols), false, src.t());
        }
        let free = sb.pages[0].free();
        assert!(free > 2 * cols && free <= 3 * cols, "{free}");
        // A 4-row line: two rows fit, the third moves the line.
        for k in 0..4 {
            let w: String = std::iter::repeat_n(char::from(b'a' + k), cols).collect();
            sb.push(&row(&w, cols), k < 3, src.t());
        }
        assert_eq!(sb.pages.len(), 2);
        assert_eq!(sb.pages[1].segs, 1);
        sb.set_width(150);
        let n = sb.len();
        let tail: Vec<_> = all_text(&sb)[n - 3..].to_vec();
        assert_eq!(tail[0].len(), 150);
        assert_eq!(tail[2].len(), 100);
        assert_eq!(visited(&sb), all_text(&sb));
    }

    #[test]
    fn cap_evicts_single_rows_of_long_lines() {
        let src = Src::new();
        let mut sb = Scrollback::new(3, 4);
        assert!(!sb.push(&row("aaaa", 4), true, src.t()));
        sb.push(&row("bbbb", 4), true, src.t());
        sb.push(&row("cc", 4), false, src.t());
        assert!(sb.push(&row("d", 4), false, src.t()));
        assert_eq!(all_text(&sb), ["bbbb", "cc", "d"]);
        sb.push(&row("e", 4), false, src.t());
        sb.push(&row("f", 4), false, src.t());
        assert_eq!(all_text(&sb), ["d", "e", "f"]);
        assert_eq!(sb.segments(), 3);
    }

    #[test]
    fn zero_cap_stores_nothing() {
        let src = Src::new();
        let mut sb = Scrollback::new(0, 4);
        assert!(sb.push(&row("x", 4), false, src.t()));
        assert_eq!(sb.len(), 0);
        assert_eq!(sb.heap_bytes(), 0);
    }

    #[test]
    fn pages_roll_over_and_are_recycled() {
        let src = Src::new();
        let cols = 100;
        // ~81 rows of 100 cells per page.
        let mut sb = Scrollback::new(1000, cols);
        for i in 0..5000 {
            let w = format!("{i:0>100}");
            sb.push(&row(&w, cols), false, src.t());
        }
        assert_eq!(sb.len(), 1000);
        for k in 0..1000 {
            assert_eq!(text(&sb, k), format!("{:0>100}", 4000 + k), "row {k}");
        }
        // At the cap the oldest page is reused: no more pages than the cap
        // needs plus one being drained, and nothing piles up in the pool.
        let pages = sb.pages.len();
        assert!(pages <= 1000 / 81 + 2, "{pages} pages");
        assert!(sb.pool.len() <= 1);
        let bytes = sb.heap_bytes();
        for i in 0..3000 {
            sb.push(&row(&format!("{i:0>100}"), cols), false, src.t());
        }
        assert_eq!(sb.heap_bytes(), bytes);
    }

    #[test]
    fn line_longer_than_a_page() {
        let src = Src::new();
        let cols = 120;
        let rows = 200; // 24k cells, about three pages.
        let mut sb = Scrollback::new(10_000, cols);
        for r in 0..rows {
            let c = char::from(b'a' + (r % 26) as u8);
            let w: String = std::iter::repeat_n(c, cols).collect();
            sb.push(&row(&w, cols), r + 1 < rows, src.t());
        }
        assert_eq!(sb.len(), rows);
        assert!(sb.pages.len() >= 3);
        for r in 0..rows {
            let c = char::from(b'a' + (r % 26) as u8);
            assert_eq!(text(&sb, r), std::iter::repeat_n(c, cols).collect::<String>(), "row {r}");
        }
    }

    #[test]
    fn empty_lines_cost_a_header() {
        let src = Src::new();
        let mut sb = Scrollback::new(100_000, 120);
        for _ in 0..8000 {
            sb.push(&row("", 120), false, src.t());
        }
        assert_eq!(sb.pages.len(), 1);
        assert_eq!(sb.len(), 8000);
    }

    #[test]
    fn styles_and_clusters_are_remapped_into_the_page() {
        let mut src = Src::new();
        let red = Style { fg: Color::Indexed(1), ..Default::default() };
        let blue = Style { bg: Color::Rgb(0, 0, 200), ..Default::default() };
        // Burn some ids so term ids differ from page ids.
        for i in 0..10 {
            src.styles.intern(Style { fg: Color::Indexed(100 + i), ..Default::default() });
        }
        let (r, b) = (src.styles.intern(red), src.styles.intern(blue));
        let g = src.graphemes.intern("e\u{301}").unwrap();
        let cells = [
            Cell::new('a', r),
            Cell::cluster(g, b),
            Cell::new('日', r).with_flags(WIDE),
            Cell::EMPTY.with_flags(SPACER),
            Cell::blank(b),
            Cell::EMPTY,
        ];
        let mut sb = Scrollback::new(10, 6);
        sb.push(&cells, false, src.t());
        sb.push(&cells, false, src.t());
        let (got, t) = sb.row(1).unwrap();
        assert_eq!(got.len(), 5);
        assert_eq!(*t.style(got[0]), red);
        assert_eq!(*t.style(got[1]), blue);
        assert_eq!(t.cluster(got[1]), "e\u{301}");
        assert_eq!(t.base(got[1]), 'e' as u32);
        assert!(got[2].is_wide() && got[3].is_spacer());
        assert_eq!(*t.style(got[4]), blue);
        // Deduplicated within the page: default + red + blue, one cluster.
        let p = &sb.pages[0];
        assert_eq!(p.styles.len(), 3);
        assert_eq!(p.cluster_ends.len(), 2);
        assert_eq!(text(&sb, 0), "ae\u{301}日 ");
    }

    #[test]
    fn for_each_row_crosses_pages() {
        let src = Src::new();
        let mut sb = Scrollback::new(1000, 100);
        for i in 0..400 {
            sb.push(&row(&format!("{i:0>100}"), 100), false, src.t());
        }
        let mut seen = Vec::new();
        sb.for_each_row(70, 30, |cells, t| {
            let mut s = String::new();
            cells.iter().for_each(|&c| t.push_text(c, &mut s));
            seen.push(s);
        });
        let want: Vec<_> = (70..100).map(|i| format!("{i:0>100}")).collect();
        assert_eq!(seen, want);
        let mut n = 0;
        sb.for_each_row(390, 50, |_, _| n += 1);
        assert_eq!(n, 10);
    }

    #[test]
    fn clear_keeps_a_few_pages() {
        let src = Src::new();
        let mut sb = Scrollback::new(100_000, 100);
        for i in 0..2000 {
            sb.push(&row(&format!("{i:0>100}"), 100), false, src.t());
        }
        assert!(sb.pages.len() > POOL_MAX);
        sb.clear();
        assert_eq!(sb.len(), 0);
        assert_eq!(sb.pool.len(), POOL_MAX);
        assert!(sb.heap_bytes() < (POOL_MAX + 1) * PAGE_BYTES);
        sb.push(&row("again", 100), false, src.t());
        assert_eq!(all_text(&sb), ["again"]);
        assert_eq!(sb.pool.len(), POOL_MAX - 1);
    }
}
