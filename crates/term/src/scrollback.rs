//! Paged scrollback of logical lines.
//!
//! Rows that leave the top of the primary screen are copied into fixed
//! 64 KiB pages kept in a ring. A page holds *segments*: consecutive physical
//! rows of one logical line laid out at the same width. A soft-wrapped row
//! extends the newest segment, so a logical line is a chain of segments
//! linked by their `wrapped` flag; it only spans several segments when it
//! crosses a page or the width changed halfway through it.
//!
//! Cells grow from the front of a page's buffer and segment headers from the
//! back; the page is full when they meet, so an empty line costs one 8-byte
//! header. A row that continues on the next one is stored with all its
//! cells, the last row of a segment without its trailing empty cells, so
//! cutting a segment every `cols` cells gives back the original rows.
//!
//! Every page owns the styles and grapheme clusters of its cells (ids are
//! remapped when a row is copied in): the terminal's tables never scan the
//! scrollback, and recycling a page frees them all at once.
//!
//! Emptied pages go back to a pool of at most `POOL_MAX` pages, so a full
//! scrollback reuses its oldest page instead of allocating; the rest are
//! returned to the allocator.

use crate::cell::{Cell, trimmed_len};
use crate::style::{Style, StyleId};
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

/// Segment header, packed into one buffer word:
/// `start:16 | len:16 | cols:16 | rows:15 | wrapped:1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seg {
    /// First cell in the page buffer.
    start: u16,
    /// Stored cells.
    len: u16,
    /// Width the rows were laid out at.
    cols: u16,
    /// Physical rows (at most `len / cols + 1`).
    rows: u16,
    /// The logical line continues in the next segment.
    wrapped: bool,
}

impl Seg {
    fn pack(self) -> Cell {
        Cell::from_raw(
            self.start as u64
                | (self.len as u64) << 16
                | (self.cols as u64) << 32
                | (self.rows as u64 & 0x7fff) << 48
                | (self.wrapped as u64) << 63,
        )
    }

    fn unpack(c: Cell) -> Self {
        let w = c.raw();
        Self {
            start: w as u16,
            len: (w >> 16) as u16,
            cols: (w >> 32) as u16,
            rows: ((w >> 48) & 0x7fff) as u16,
            wrapped: w >> 63 != 0,
        }
    }

    /// Buffer range of physical row `j` (empty past the stored cells).
    fn row(self, j: usize) -> Range<usize> {
        let (start, len, cols) = (self.start as usize, self.len as usize, self.cols as usize);
        let lo = (j * cols).min(len);
        let hi = ((j + 1) * cols).min(len);
        start + lo..start + hi
    }
}

struct Page {
    buf: Box<[Cell]>,
    /// Cells written from the front.
    used: usize,
    /// Segment headers written from the back (`buf[PAGE_WORDS - 1 - i]`).
    segs: usize,
    /// First live segment; older ones were evicted.
    first: usize,
    /// Live physical rows.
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

/// Lookup maps of the newest page, rebuilt whenever a new page starts.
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

    fn heap_bytes(&self) -> usize {
        // hashbrown: one control byte per bucket plus the entry.
        self.styles.capacity() * (size_of::<(Style, StyleId)>() + 1)
            + self.clusters.capacity() * (size_of::<(u64, u32)>() + 1)
    }
}

pub struct Scrollback {
    pages: VecDeque<Page>,
    pool: Vec<Page>,
    /// Live physical rows over all pages.
    rows: usize,
    /// Row cap (`scrollback.lines` in the config).
    max: usize,
    dedup: Dedup,
}

impl Scrollback {
    pub fn new(max: usize) -> Self {
        Self { pages: VecDeque::new(), pool: Vec::new(), rows: 0, max, dedup: Dedup::default() }
    }

    /// Physical rows stored.
    #[inline]
    pub fn len(&self) -> usize {
        self.rows
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.rows == 0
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
        let cols = cells.len().max(1);
        let n = if wrapped { cells.len() } else { trimmed_len(cells) };

        // Extend the newest segment if the logical line continues in it.
        let extend = self.pages.back().is_some_and(|p| {
            let s = p.seg(p.segs - 1);
            s.wrapped && s.cols as usize == cols && p.free() >= n
        });
        if !extend {
            if self.pages.back().is_none_or(|p| p.free() < n + 1) {
                let mut page = self.pool.pop().unwrap_or_else(Page::new);
                page.reset();
                self.pages.push_back(page);
                self.dedup.clear();
            }
            let p = self.pages.back_mut().expect("a page was just ensured");
            let seg = Seg { start: p.used as u16, len: 0, cols: cols as u16, rows: 0, wrapped };
            p.set_seg(p.segs, seg);
            p.segs += 1;
        }

        let p = self.pages.back_mut().expect("the newest page holds the segment");
        // Style ids are stable within one push: cache the last remap.
        let mut last: Option<(StyleId, StyleId)> = None;
        for (k, &c) in cells[..n].iter().enumerate() {
            let mut out = c;
            let id = c.style();
            if id != 0 {
                let pid = match last {
                    Some((a, b)) if a == id => b,
                    _ => {
                        let pid = self.dedup.style(p, *src.style(c));
                        last = Some((id, pid));
                        pid
                    }
                };
                out = out.with_style(pid);
            }
            if c.is_grapheme() {
                let gid = self.dedup.cluster(p, src.cluster(c));
                out = Cell::cluster(gid, out.style()).with_flags(c.flags()).with_link(c.link());
            }
            p.buf[p.used + k] = out;
        }
        p.used += n;
        let i = p.segs - 1;
        let mut s = p.seg(i);
        debug_assert_eq!(s.start as usize + s.len as usize + n, p.used);
        s.len += n as u16;
        s.rows += 1;
        s.wrapped = wrapped;
        p.set_seg(i, s);
        p.rows += 1;
        self.rows += 1;

        let evicted = self.rows > self.max;
        while self.rows > self.max {
            self.evict_oldest_row();
        }
        evicted
    }

    fn evict_oldest_row(&mut self) {
        let Some(p) = self.pages.front_mut() else { return };
        let mut s = p.seg(p.first);
        if s.rows > 1 {
            // Drop the first row of a multi-row segment.
            let adv = s.cols.min(s.len);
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

    /// Page, segment and row within the segment of row `idx` (`0` = the
    /// oldest), plus the number of rows before that page.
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
        Some((&p.buf[p.seg(si).row(j)], p.tables()))
    }

    /// Visits up to `count` rows starting at `start` (`0` = the oldest), in
    /// order, each with the tables of its page.
    pub fn for_each_row(&self, start: usize, count: usize, mut f: impl FnMut(&[Cell], Tables<'_>)) {
        let Some((mut pi, mut si, mut j)) = self.locate(start) else { return };
        let mut left = count.min(self.rows - start);
        while left > 0 {
            let p = &self.pages[pi];
            let tables = p.tables();
            while si < p.segs && left > 0 {
                let s = p.seg(si);
                while j < s.rows as usize && left > 0 {
                    f(&p.buf[s.row(j)], tables);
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
    use crate::grapheme::GraphemeTable;
    use crate::style::{Color, StyleTable};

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

    #[test]
    fn header_roundtrip() {
        let s = Seg { start: 8191, len: 8192, cols: 65535, rows: 0x7fff, wrapped: true };
        assert_eq!(Seg::unpack(s.pack()), s);
        let s = Seg { start: 0, len: 0, cols: 1, rows: 1, wrapped: false };
        assert_eq!(Seg::unpack(s.pack()), s);
    }

    #[test]
    fn rows_are_trimmed_and_ordered() {
        let src = Src::new();
        let mut sb = Scrollback::new(100);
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
        let mut sb = Scrollback::new(100);
        sb.push(&row("abcd", 4), true, src.t());
        // Empty continuation rows (e.g. erased after the wrap) still count,
        // in the middle and at the end of the line.
        sb.push(&row("", 4), true, src.t());
        sb.push(&row("ef", 4), true, src.t());
        sb.push(&row("", 4), false, src.t());
        sb.push(&row("next", 4), false, src.t());
        assert_eq!(sb.segments(), 2);
        assert_eq!(all_text(&sb), ["abcd", "    ", "ef  ", "", "next"]);
    }

    #[test]
    fn width_change_starts_a_new_segment() {
        let src = Src::new();
        let mut sb = Scrollback::new(100);
        sb.push(&row("abcd", 4), true, src.t());
        sb.push(&row("efghij", 6), false, src.t());
        assert_eq!(sb.segments(), 2);
        assert_eq!(all_text(&sb), ["abcd", "efghij"]);
    }

    #[test]
    fn cap_evicts_single_rows_of_long_lines() {
        let src = Src::new();
        let mut sb = Scrollback::new(3);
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
        let mut sb = Scrollback::new(0);
        assert!(sb.push(&row("x", 4), false, src.t()));
        assert_eq!(sb.len(), 0);
        assert_eq!(sb.heap_bytes(), 0);
    }

    #[test]
    fn pages_roll_over_and_are_recycled() {
        let src = Src::new();
        let cols = 100;
        // ~81 rows of 100 cells per page.
        let mut sb = Scrollback::new(1000);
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
        let mut sb = Scrollback::new(10_000);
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
        let mut sb = Scrollback::new(100_000);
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
        let mut sb = Scrollback::new(10);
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
        let mut sb = Scrollback::new(1000);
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
        let mut sb = Scrollback::new(100_000);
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
