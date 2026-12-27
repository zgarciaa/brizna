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
//! Every page owns the styles, grapheme clusters and hyperlinks of its cells
//! (ids are remapped when a row is copied in): the terminal's tables never
//! scan the scrollback, and recycling a page frees them all at once.
//!
//! **Hot and cold pages.** The pages holding the newest `HOT_ROWS` rows are
//! *hot* (cells as above). Older pages are *cold*: compressed in place into
//! the page's text as UTF-8 plus `(len, attr)` varint runs and the segment
//! headers (see `compress`), about 1–2 bytes per char instead of 8. The page
//! keeps its style list, its links and metadata, so rows are still counted and located
//! without touching the text. Reading a cold row decodes the whole page into
//! a small LRU cache of hot pages (`CACHE_PAGES`), which is reused, so a
//! warm cache scrolls without allocating. Evicting from a cold page, or
//! writing to it after the hot pages were popped, *thaws* it back into a hot
//! page first.
//!
//! Emptied buffers go back to a pool of at most `POOL_MAX`, so a full
//! scrollback reuses its oldest page instead of allocating; the rest are
//! returned to the allocator.

use crate::cell::{Cell, GRAPHEME, SPACER, WIDE};
use crate::grapheme::GraphemeTable;
use crate::hash::FastMap;
use crate::link::{LinkStore, LinkTable};
use crate::reflow::{Content, Spot, content_len, count_rows, offset_at, pos_at, row_end};
use crate::search::{Layout, Sink};
use crate::style::{Style, StyleId, StyleTable};
use crate::tables::Tables;
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

/// Size of a page's cell buffer.
pub const PAGE_BYTES: usize = 64 * 1024;
const PAGE_WORDS: usize = PAGE_BYTES / size_of::<Cell>();
/// Free page buffers kept for reuse.
const POOL_MAX: usize = 4;
/// Widest row stored: a row plus its header must fit in an empty page.
/// Wider rows are cut.
const MAX_COLS: usize = PAGE_WORDS - 1;
/// A line that continues past a full page moves to the next one whole if it
/// is at most this long, so only longer lines are split.
const MOVE_MAX: usize = PAGE_WORDS / 4;
/// Rows kept hot at the bottom: the newest pages holding at least this
/// many rows stay uncompressed.
const HOT_ROWS: usize = 2048;
/// Decoded cold pages kept for reading (two cover a view across a page
/// boundary).
const CACHE_PAGES: usize = 2;
/// `seq` of an unused cache slot.
const NO_SEQ: u64 = u64::MAX;

fn new_buf() -> Box<[Cell]> {
    vec![Cell::EMPTY; PAGE_WORDS].into_boxed_slice()
}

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

/// Compressed content of a cold page.
struct Cold {
    /// The segment headers live when it was compressed (8 bytes each,
    /// little endian, from `first`), then the runs: per segment,
    /// `(len, attr)` varint pairs covering its cells (see `compress`).
    meta: Box<[u8]>,
    /// The page's `first` when it was compressed: rows are evicted from a
    /// cold page by moving the page's `first` past whole segments, without
    /// touching the encoding.
    first: usize,
    /// Chars of every cell in order (a space for empty cells, the whole
    /// cluster for grapheme cells; nothing for spacers).
    text: Box<str>,
    /// Some segment holds wide chars (recounting rows needs the cells).
    wide: bool,
}

impl Cold {
    #[inline]
    fn seg(&self, k: usize) -> Seg {
        let b: [u8; 8] = self.meta[k * 8..k * 8 + 8].try_into().expect("8-byte header");
        Seg::unpack(Cell::from_raw(u64::from_le_bytes(b)))
    }

    fn set_seg(&mut self, k: usize, s: Seg) {
        self.meta[k * 8..k * 8 + 8].copy_from_slice(&s.pack().raw().to_le_bytes());
    }
}

struct Page {
    /// Cells and segment headers; empty while the page is cold.
    buf: Box<[Cell]>,
    cold: Option<Cold>,
    /// Holds a cell `compress` cannot represent: stays hot.
    keep_hot: bool,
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
    /// (`ends[0] == 0`, id 0 is never used). Empty while cold (the clusters
    /// are in the text).
    clusters: String,
    cluster_ends: Vec<u32>,
    /// Page-local links (see `link.rs`): link `id` is slot `links[id - 1]`
    /// of the scrollback's `LinkStore`, which counts this page once for
    /// it. Kept while cold.
    links: Vec<u32>,
}

impl Page {
    fn new(buf: Box<[Cell]>) -> Self {
        Self {
            buf,
            cold: None,
            keep_hot: false,
            seq: 0,
            used: 0,
            segs: 0,
            first: 0,
            rows: 0,
            styles: vec![Style::default()],
            clusters: String::new(),
            cluster_ends: vec![0],
            links: Vec::new(),
        }
    }

    #[inline]
    fn is_cold(&self) -> bool {
        self.cold.is_some()
    }

    #[inline]
    fn free(&self) -> usize {
        PAGE_WORDS - self.used - self.segs
    }

    #[inline]
    fn seg(&self, i: usize) -> Seg {
        match &self.cold {
            None => Seg::unpack(self.buf[PAGE_WORDS - 1 - i]),
            Some(c) => c.seg(i - c.first),
        }
    }

    #[inline]
    fn set_seg(&mut self, i: usize, s: Seg) {
        match &mut self.cold {
            None => self.buf[PAGE_WORDS - 1 - i] = s.pack(),
            Some(c) => c.set_seg(i - c.first, s),
        }
    }

    /// Newest segment, if any is live.
    #[inline]
    fn last_seg(&self) -> Option<Seg> {
        (self.segs > self.first).then(|| self.seg(self.segs - 1))
    }

    /// Content of segment `s` (hot pages only).
    #[inline]
    fn cells(&self, s: Seg) -> &[Cell] {
        debug_assert!(!self.is_cold());
        &self.buf[s.start as usize..s.start as usize + s.len as usize]
    }

    /// Tables of the page's cells (hot pages only), with its links in
    /// `store`.
    #[inline]
    fn tables<'a>(&'a self, store: &'a LinkStore) -> Tables<'a> {
        Tables::arena(&self.styles, (&self.clusters, &self.cluster_ends), Some((store, &self.links)))
    }

    /// `tables` without the links (they resolve to none).
    #[inline]
    fn local_tables(&self) -> Tables<'_> {
        Tables::arena(&self.styles, (&self.clusters, &self.cluster_ends), None)
    }

    /// Rows were evicted from it: it is the oldest page, being drained.
    fn draining(&self) -> bool {
        self.first > 0 || self.last_seg().is_some_and(|_| self.seg(self.first).start > 0)
    }

    fn live_cells(&self) -> usize {
        (self.first..self.segs).map(|i| self.seg(i).len as usize).sum()
    }

    fn heap_bytes(&self) -> usize {
        self.buf.len() * size_of::<Cell>()
            + self.cold.as_ref().map_or(0, |c| c.meta.len() + c.text.len())
            + self.styles.capacity() * size_of::<Style>()
            + self.clusters.capacity()
            + self.cluster_ends.capacity() * size_of::<u32>()
            + self.links.capacity() * size_of::<u32>()
    }
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

struct Varints<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Varints<'_> {
    #[inline]
    fn next(&mut self) -> u64 {
        let (mut v, mut shift) = (0u64, 0);
        loop {
            let b = self.bytes.get(self.pos).copied().unwrap_or(0);
            self.pos += 1;
            v |= u64::from(b & 0x7f) << shift;
            if b < 0x80 {
                return v;
            }
            shift += 7;
        }
    }
}

/// Run attribute of a cell: `wide:1 | grapheme:1 | style:16 | link:16`.
#[inline]
fn attr(c: Cell) -> u64 {
    c.is_wide() as u64 | (c.is_grapheme() as u64) << 1 | (c.style() as u64) << 2 | (c.link() as u64) << 18
}

/// Encodes one segment's `cells` as runs into `meta` and chars into
/// `text`. A run is `(len, attr)`: `len` cells sharing `attr`, one char
/// each (a wide char also stands for its spacer); a grapheme cell is a run
/// of its own whose `len` counts the chars of its cluster. Returns `false`
/// if a cell would not decode back to itself (a spacer without its wide
/// char, an unpaired wide char, a raw space codepoint).
fn encode(cells: &[Cell], t: Tables<'_>, meta: &mut Vec<u8>, text: &mut String) -> bool {
    let mut run: Option<(u64, u64)> = None;
    let mut i = 0;
    while i < cells.len() {
        let c = cells[i];
        if c.flags() == 0 {
            // The common case: a stretch of plain cells sharing the style
            // and the link, taken in one pass.
            let (bits, start) = (c.attr_bits(), i);
            while let Some(&c) = cells.get(i).filter(|c| c.attr_bits() == bits) {
                match c.codepoint() {
                    0 => text.push(' '),
                    // Would come back as an empty cell.
                    0x20 => return false,
                    cp @ 0x21..0x80 => text.push(cp as u8 as char),
                    cp => match char::from_u32(cp) {
                        Some(ch) => text.push(ch),
                        None => return false,
                    },
                }
                i += 1;
            }
            let (a, n) = (attr(c), (i - start) as u64);
            match &mut run {
                Some((ra, rn)) if *ra == a => *rn += n,
                _ => {
                    if let Some((ra, rn)) = run.replace((a, n)) {
                        put_varint(meta, rn);
                        put_varint(meta, ra);
                    }
                }
            }
            continue;
        }
        if c.is_spacer() {
            return false;
        }
        let wide = c.is_wide();
        if wide && cells.get(i + 1) != Some(&Cell::blank(c.style()).with_flags(SPACER).with_link(c.link())) {
            return false;
        }
        let a = attr(c);
        if c.is_grapheme() {
            let g = t.cluster(c);
            if g.is_empty() {
                return false;
            }
            if let Some((ra, n)) = run.take() {
                put_varint(meta, n);
                put_varint(meta, ra);
            }
            text.push_str(g);
            put_varint(meta, g.chars().count() as u64);
            put_varint(meta, a);
        } else {
            let ch = match c.codepoint() {
                0 => ' ',
                // Would come back as an empty cell.
                0x20 => return false,
                cp => match char::from_u32(cp) {
                    Some(ch) => ch,
                    None => return false,
                },
            };
            text.push(ch);
            match &mut run {
                Some((ra, n)) if *ra == a => *n += 1,
                _ => {
                    if let Some((ra, n)) = run.replace((a, 1)) {
                        put_varint(meta, n);
                        put_varint(meta, ra);
                    }
                }
            }
        }
        i += 1 + wide as usize;
    }
    if let Some((ra, n)) = run {
        put_varint(meta, n);
        put_varint(meta, ra);
    }
    true
}

/// Compresses hot page `p` in place (see `Cold`), using `meta` and `text`
/// as scratch. Returns its freed cell buffer, or `None` (page unchanged)
/// if it holds a cell the format cannot represent.
fn compress(p: &mut Page, meta: &mut Vec<u8>, text: &mut String) -> Option<Box<[Cell]>> {
    meta.clear();
    text.clear();
    for i in p.first..p.segs {
        meta.extend_from_slice(&p.seg(i).pack().raw().to_le_bytes());
    }
    let t = p.local_tables();
    let mut wide = false;
    for i in p.first..p.segs {
        let s = p.seg(i);
        wide |= s.wide;
        if !encode(p.cells(s), t, meta, text) {
            return None;
        }
    }
    p.cold = Some(Cold { meta: meta.as_slice().into(), first: p.first, text: text.as_str().into(), wide });
    p.styles.shrink_to_fit();
    p.links.shrink_to_fit();
    p.clusters = String::new();
    p.cluster_ends = Vec::new();
    Some(std::mem::take(&mut p.buf))
}

/// Decodes cold page `src` into `out`, a hot page with a buffer, which
/// becomes an identical hot copy (same segments at the same positions).
/// The segments evicted since it was compressed are decoded too, and stay
/// dead before `first`, as in a hot page. Reuses `out`'s tables, so it
/// does not allocate once they have grown.
fn decode(src: &Page, out: &mut Page) {
    let c = src.cold.as_ref().expect("a cold page");
    debug_assert_eq!(out.buf.len(), PAGE_WORDS);
    out.cold = None;
    out.keep_hot = false;
    out.seq = src.seq;
    out.used = src.used;
    out.segs = src.segs;
    out.first = src.first;
    out.rows = src.rows;
    out.styles.clear();
    out.styles.extend_from_slice(&src.styles);
    out.links.clear();
    out.links.extend_from_slice(&src.links);
    out.clusters.clear();
    out.cluster_ends.clear();
    out.cluster_ends.push(0);
    let stored = src.segs - c.first;
    let mut runs = Varints { bytes: &c.meta[stored * 8..], pos: 0 };
    let mut chars = c.text.chars();
    for k in 0..stored {
        let s = c.seg(k);
        out.set_seg(c.first + k, s);
        let (mut pos, end) = (s.start as usize, s.start as usize + s.len as usize);
        while pos < end {
            let n = runs.next() as usize;
            let a = runs.next();
            let style = (a >> 2) as StyleId;
            let link = (a >> 18) as u16;
            let wide = a & 1 != 0;
            let flags = if wide { WIDE } else { 0 };
            let spacer = Cell::blank(style).with_flags(SPACER).with_link(link);
            if a & 2 != 0 {
                out.clusters.extend(chars.by_ref().take(n));
                out.cluster_ends.push(out.clusters.len() as u32);
                let id = (out.cluster_ends.len() - 1) as u32;
                out.buf[pos] = Cell::cluster(id, style).with_flags(GRAPHEME | flags).with_link(link);
                pos += 1;
                if wide {
                    out.buf[pos] = spacer;
                    pos += 1;
                }
            } else {
                for _ in 0..n {
                    let ch = chars.next().unwrap_or(' ');
                    out.buf[pos] = Cell::new(ch, style).with_flags(flags).with_link(link);
                    pos += 1;
                    if wide {
                        out.buf[pos] = spacer;
                        pos += 1;
                    }
                }
            }
        }
        debug_assert_eq!(pos, end, "runs must cover the segment exactly");
    }
}

/// The runs and the text of cold page content `c` (of a page with `segs`
/// segments) from segment `si` on: the earlier segments' runs and chars
/// are skipped.
fn cold_cursor(c: &Cold, si: usize, segs: usize) -> (Varints<'_>, &str) {
    let mut runs = Varints { bytes: &c.meta[(segs - c.first) * 8..], pos: 0 };
    let mut chars = c.text.chars();
    for k in 0..si - c.first {
        let len = c.seg(k).len as usize;
        let mut cells = 0;
        while cells < len {
            let n = runs.next() as usize;
            let a = runs.next();
            let w = 1 + (a & 1) as usize;
            cells += if a & 2 != 0 { w } else { n * w };
            for _ in 0..n {
                chars.next();
            }
        }
    }
    (runs, chars.as_str())
}

fn hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Lookup maps of the newest page.
#[derive(Default)]
struct Dedup {
    styles: FastMap<Style, StyleId>,
    /// Cluster hash -> page id. On a (rare) collision the second cluster is
    /// stored again.
    clusters: FastMap<u64, u32>,
    /// Store slot -> page id.
    links: FastMap<u32, u16>,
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

    /// The page id of store slot `slot`, taking a count on it for the page
    /// the first time.
    fn link(&mut self, page: &mut Page, slot: u32, store: &mut LinkStore) -> u16 {
        if let Some(&id) = self.links.get(&slot) {
            return id;
        }
        store.acquire(slot);
        page.links.push(slot);
        // A page holds at most PAGE_WORDS cells, so ids fit in 16 bits.
        let id = page.links.len() as u16;
        self.links.insert(slot, id);
        id
    }

    fn clear(&mut self) {
        self.styles.clear();
        self.clusters.clear();
        self.links.clear();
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
        for (i, &slot) in page.links.iter().enumerate() {
            self.links.insert(slot, i as u16 + 1);
        }
    }

    /// Appends `cells` (ids resolved through `src`) at the end of `page`'s
    /// cells, remapping ids into the page. Their links are keys of `src`,
    /// or with `slots` (cells from another page) slots of `store`: link `id`
    /// is `slots[id - 1]`.
    fn copy_in(
        &mut self,
        page: &mut Page,
        cells: &[Cell],
        src: Tables<'_>,
        slots: Option<&[u32]>,
        store: &mut LinkStore,
    ) {
        // Neighbor cells usually share a style and a link: cache the last
        // remap of each.
        let mut last: Option<(StyleId, StyleId)> = None;
        let mut last_link: Option<(u16, u16)> = None;
        for (k, &c) in cells.iter().enumerate() {
            let mut out = c;
            let lid = match c.link() {
                0 => 0,
                id => match last_link {
                    Some((a, b)) if a == id => b,
                    _ => {
                        let slot = match slots {
                            Some(s) => s.get(id as usize - 1).copied(),
                            None => Some(src.link_key(c)).filter(|k| !k.is_empty()).map(|k| store.intern(k)),
                        };
                        let pid = slot.map_or(0, |s| self.link(page, s, store));
                        last_link = Some((id, pid));
                        pid
                    }
                },
            };
            out = out.with_link(lid);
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
                out = Cell::cluster(gid, out.style()).with_flags(c.flags()).with_link(lid);
            }
            page.buf[page.used + k] = out;
        }
        page.used += cells.len();
    }

    fn heap_bytes(&self) -> usize {
        // hashbrown: one control byte per bucket plus the entry.
        self.styles.capacity() * (size_of::<(Style, StyleId)>() + 1)
            + self.clusters.capacity() * (size_of::<(u64, u32)>() + 1)
            + self.links.capacity() * (size_of::<(u32, u16)>() + 1)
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
    /// Free cell buffers.
    pool: Vec<Box<[Cell]>>,
    /// Decoded copies of cold pages (`seq == NO_SEQ` when unused).
    cache: Vec<Page>,
    /// Most recently used cache slot.
    cache_mru: usize,
    /// Live rows over all pages.
    rows: usize,
    /// Row cap (`scrollback.lines` in the config).
    max: usize,
    /// Rows kept past `max`: those a larger text size added to the same
    /// text (see `settle_cap`).
    extra: usize,
    /// Width rows are laid out at.
    cols: usize,
    /// Rows kept hot (`HOT_ROWS`, lowered by tests).
    hot_rows: usize,
    /// A page was opened since the last `compress_old`.
    compress_pending: bool,
    next_seq: u64,
    dedup: Dedup,
    /// The pages' links (see `link.rs`).
    links: LinkStore,
    /// Scratch for `compress` and `set_width`.
    enc_meta: Vec<u8>,
    enc_text: String,
    seg_rows: Vec<u16>,
}

impl Scrollback {
    pub fn new(max: usize, cols: usize) -> Self {
        Self {
            pages: VecDeque::new(),
            pool: Vec::new(),
            cache: Vec::new(),
            cache_mru: 0,
            rows: 0,
            max,
            extra: 0,
            cols: cols.max(1),
            hot_rows: HOT_ROWS,
            compress_pending: false,
            next_seq: 0,
            dedup: Dedup::default(),
            links: LinkStore::default(),
            enc_meta: Vec::new(),
            enc_text: String::new(),
            seg_rows: Vec::new(),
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
    pub(crate) fn continues(&self) -> bool {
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

    fn take_buf(&mut self) -> Box<[Cell]> {
        self.pool.pop().unwrap_or_else(new_buf)
    }

    fn new_page(&mut self) {
        let mut page = Page::new(self.take_buf());
        page.seq = self.next_seq;
        self.next_seq += 1;
        self.pages.push_back(page);
        self.dedup.clear();
        self.compress_pending = true;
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
        self.dedup.copy_in(p, old.cells(s), old.local_tables(), Some(&old.links), &mut self.links);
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
        self.dedup.copy_in(p, cells, src, None, &mut self.links);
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

        let evicted = self.rows > self.cap();
        self.evict_to_cap();
        if self.compress_pending {
            self.compress_old();
            brizna_trace::plot!("scrollback hot pages", self.page_counts().0 - self.page_counts().1);
            brizna_trace::plot!("scrollback cold pages", self.page_counts().1);
        }
        evicted
    }

    /// Compresses the hot pages that left the hot window: the smallest run
    /// of newest pages holding `hot_rows` rows (the newest page is always
    /// in it). Older pages are cold already, except a draining oldest page
    /// (thawed to evict from it) and pages that cannot be compressed.
    fn compress_old(&mut self) {
        brizna_trace::span!("scrollback compress");
        self.compress_pending = false;
        let Some(mut k) = self.pages.len().checked_sub(1) else { return };
        let mut acc = self.pages[k].rows;
        while k > 0 && acc < self.hot_rows {
            k -= 1;
            acc += self.pages[k].rows;
        }
        for pi in (0..k).rev() {
            let p = &mut self.pages[pi];
            if p.is_cold() {
                break;
            }
            if p.keep_hot || (pi == 0 && p.draining()) {
                continue;
            }
            match compress(p, &mut self.enc_meta, &mut self.enc_text) {
                Some(buf) => {
                    let seq = p.seq;
                    self.forget_cached(seq);
                    if self.pool.len() < POOL_MAX {
                        self.pool.push(buf);
                    }
                }
                None => p.keep_hot = true,
            }
        }
    }

    /// The rows kept now.
    fn cap(&self) -> usize {
        self.max.saturating_add(self.extra)
    }

    /// Lifts the cap for a refit that must not lose rows; `settle_cap` puts
    /// one back.
    pub(crate) fn lift_cap(&mut self) {
        self.extra = usize::MAX;
    }

    /// The cap after a change of the text size: with larger text the same
    /// lines take more rows, and the cap covers them. At the `configured`
    /// size it is `max` again, and the rows past it leave with the next one
    /// pushed; if they are more than `slack`, which is what the screen could
    /// have given (its rows moved up while it was shorter), there was output
    /// meanwhile, and they leave now.
    pub(crate) fn settle_cap(&mut self, configured: bool, slack: usize) {
        self.extra = if configured { 0 } else { self.rows.saturating_sub(self.max) };
        if self.rows > self.cap() + slack {
            self.evict_to_cap();
        }
    }

    fn evict_to_cap(&mut self) {
        while self.rows > self.cap() {
            let excess = self.rows - self.cap();
            if self.pages.len() > 1 && self.pages[0].rows <= excess {
                // The whole oldest page goes: no need to thaw it.
                if let Some(p) = self.pages.pop_front() {
                    self.rows -= p.rows;
                    self.recycle(p);
                }
            } else {
                self.evict_oldest_row();
            }
        }
    }

    fn evict_oldest_row(&mut self) {
        let Some(p) = self.pages.front_mut() else { return };
        if p.is_cold() && p.seg(p.first).rows == 1 {
            // A whole segment goes: the encoding stays as it is.
            p.first += 1;
            p.rows -= 1;
            self.rows -= 1;
            let (seq, done) = (p.seq, p.first == p.segs);
            self.forget_cached(seq);
            if done && let Some(page) = self.pages.pop_front() {
                self.recycle(page);
            }
            return;
        }
        // Dropping a row of a longer line changes the segment's cells.
        self.thaw(0);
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

    fn recycle(&mut self, page: Page) {
        for &slot in &page.links {
            self.links.release(slot);
        }
        if !page.buf.is_empty() && self.pool.len() < POOL_MAX {
            self.pool.push(page.buf);
        }
    }

    /// Drops the decoded copy of page `seq`, if cached.
    fn forget_cached(&mut self, seq: u64) {
        for c in &mut self.cache {
            if c.seq == seq {
                c.seq = NO_SEQ;
            }
        }
    }

    /// Page `pi` with its cells: the page itself if hot, else its decoded
    /// copy from the cache (decoded now on a miss, into the least recently
    /// used slot).
    fn view(&mut self, pi: usize) -> &Page {
        self.view_links(pi).0
    }

    /// `view`, with the store its links resolve in.
    fn view_links(&mut self, pi: usize) -> (&Page, &LinkStore) {
        if !self.pages[pi].is_cold() {
            return (&self.pages[pi], &self.links);
        }
        let seq = self.pages[pi].seq;
        let k = match self.cache.iter().position(|c| c.seq == seq) {
            Some(k) => k,
            None => {
                let k = if self.cache.len() < CACHE_PAGES {
                    let page = Page::new(self.take_buf());
                    self.cache.push(page);
                    self.cache.len() - 1
                } else {
                    // An unused slot, else the least recently used of two.
                    self.cache.iter().position(|c| c.seq == NO_SEQ).unwrap_or(1 - self.cache_mru)
                };
                decode(&self.pages[pi], &mut self.cache[k]);
                k
            }
        };
        self.cache_mru = k;
        (&self.cache[k], &self.links)
    }

    /// Turns cold page `pi` back into a hot page (to change it).
    fn thaw(&mut self, pi: usize) {
        if !self.pages[pi].is_cold() {
            return;
        }
        let seq = self.pages[pi].seq;
        let hot = match self.cache.iter().position(|c| c.seq == seq) {
            Some(k) => {
                self.cache_mru = 0;
                self.cache.swap_remove(k)
            }
            None => {
                let mut hot = Page::new(self.take_buf());
                decode(&self.pages[pi], &mut hot);
                hot
            }
        };
        self.pages[pi] = hot;
    }

    /// Lays every line out again at `cols`: recounts rows, copies nothing.
    /// Cold pages without wide chars are recounted from their headers;
    /// the others are decoded through the cache. Rows past the cap after
    /// narrowing are evicted.
    pub fn set_width(&mut self, cols: usize) {
        self.set_width_following(cols, &mut []);
    }

    /// `set_width`, following the `Spot::Scrollback` entries of `spots` (in
    /// row order; other entries are skipped) to their new row and column,
    /// or to `Spot::Gone` if narrowing evicted their row. Mapped from the
    /// headers like the row counts, so no more pages are decoded.
    pub(crate) fn set_width_following(&mut self, cols: usize, all: &mut [Spot]) {
        let cols = cols.max(1);
        if cols == self.cols {
            return;
        }
        let old_cols = self.cols;
        self.cols = cols;
        let mut spots = all.iter_mut().filter(|x| matches!(x, Spot::Scrollback(..))).peekable();
        let mut counts = std::mem::take(&mut self.seg_rows);
        let mut total = 0;
        let mut old_base = 0;
        for pi in 0..self.pages.len() {
            counts.clear();
            let p = &self.pages[pi];
            let plain = p.cold.as_ref().is_some_and(|c| !c.wide);
            if plain {
                counts.extend((p.first..p.segs).map(|i| (p.seg(i).len as usize).div_ceil(cols).max(1) as u16));
            } else {
                let p = self.view(pi);
                counts.extend((p.first..p.segs).map(|i| {
                    let s = p.seg(i);
                    count_rows(p.cells(s), cols, s.wide) as u16
                }));
            }
            let page_rows = self.pages[pi].rows;
            if spots.peek().is_some_and(|x| matches!(**x, Spot::Scrollback(row, _) if row < old_base + page_rows)) {
                // The headers still hold the old row counts.
                let p = if plain { &self.pages[pi] } else { self.view(pi) };
                let (mut ob, mut nb) = (old_base, total);
                for (i, &r) in (p.first..p.segs).zip(&counts) {
                    let s = p.seg(i);
                    let c = if plain || !s.wide { Content::Plain(s.len as usize) } else { Content::Wide(p.cells(s)) };
                    let end = ob + s.rows as usize;
                    while let Some(x) = spots.next_if(|x| matches!(**x, Spot::Scrollback(row, _) if row < end)) {
                        if let Spot::Scrollback(row, col) = *x {
                            let (j, col) = pos_at(c, offset_at(c, row - ob, col, old_cols), cols);
                            *x = Spot::Scrollback(nb + j.min(r as usize - 1), col);
                        }
                    }
                    ob = end;
                    nb += r as usize;
                }
            }
            old_base += page_rows;
            let p = &mut self.pages[pi];
            let mut rows = 0;
            for (i, &r) in (p.first..p.segs).zip(&counts) {
                let mut s = p.seg(i);
                s.rows = r;
                p.set_seg(i, s);
                rows += r as usize;
            }
            p.rows = rows;
            total += rows;
        }
        self.seg_rows = counts;
        // Cached copies hold the old row counts.
        for c in &mut self.cache {
            c.seq = NO_SEQ;
        }
        self.rows = total;
        // Past the old rows (not expected): on the last one.
        for x in spots {
            *x = Spot::Scrollback(total.saturating_sub(1), 0);
        }
        self.evict_to_cap();
        let evicted = total - self.rows;
        if evicted > 0 {
            for x in all.iter_mut() {
                if let Spot::Scrollback(row, col) = *x {
                    *x = if row < evicted { Spot::Gone } else { Spot::Scrollback(row - evicted, col) };
                }
            }
        }
    }

    /// If the newest line continues on the screen, removes its last segment
    /// and appends its cells to `out` with ids from the terminal's tables,
    /// so the screen can rewrap it with its tail. Returns the rows removed.
    /// `Spot::Scrollback` entries of `spots` in those rows become
    /// `Spot::Head` offsets into `out`'s new cells.
    pub(crate) fn pop_wrapped_tail(
        &mut self,
        out: &mut Vec<Cell>,
        styles: &mut StyleTable,
        graphemes: &mut GraphemeTable,
        screen_links: &mut LinkTable,
        spots: &mut [Spot],
    ) -> usize {
        let cols = self.cols;
        let first_row = self.rows;
        let Some(p) = self.pages.back_mut() else { return 0 };
        let Some(s) = p.last_seg().filter(|s| s.wrapped) else { return 0 };
        let first_row = first_row - s.rows as usize;
        let c = if s.wide { Content::Wide(p.cells(s)) } else { Content::Plain(s.len as usize) };
        for x in spots.iter_mut() {
            if let Spot::Scrollback(row, col) = *x
                && row >= first_row
            {
                *x = Spot::Head(offset_at(c, row - first_row, col, cols));
            }
        }
        let t = p.tables(&self.links);
        out.reserve(s.len as usize);
        for &c in p.cells(s) {
            // No collection while the cells live outside the screens.
            let sid = if c.style() == 0 { 0 } else { styles.intern(*t.style(c)) };
            let key = t.link_key(c);
            let lid = if key.is_empty() { 0 } else { screen_links.intern(key).unwrap_or(0) };
            out.push(if !c.is_grapheme() {
                c.with_style(sid).with_link(lid)
            } else if let Some(g) = graphemes.intern(t.cluster(c)) {
                Cell::cluster(g, sid).with_flags(c.flags()).with_link(lid)
            } else {
                let base = char::from_u32(t.base(c)).unwrap_or(' ');
                Cell::new(base, sid).with_flags(c.flags() & !GRAPHEME).with_link(lid)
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
            // The page written next must be hot.
            if let Some(k) = self.pages.len().checked_sub(1) {
                self.thaw(k);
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
    /// Takes `&mut self` to decode a cold page into the cache.
    pub fn row(&mut self, idx: usize) -> Option<(&[Cell], Tables<'_>)> {
        self.row_wrapped(idx).map(|(cells, tables, _)| (cells, tables))
    }

    /// Like `row`, plus whether the row's line continues on the next row
    /// (the newest row's line may continue on the screen).
    pub fn row_wrapped(&mut self, idx: usize) -> Option<(&[Cell], Tables<'_>, bool)> {
        let (pi, si, j) = self.locate(idx)?;
        let cols = self.cols;
        let (p, store) = self.view_links(pi);
        let s = p.seg(si);
        let cells = p.cells(s);
        let wrapped = j + 1 < s.rows as usize || s.wrapped;
        Some((&cells[s.row(cells, j, cols)], p.tables(store), wrapped))
    }

    /// Visits up to `count` rows starting at `start` (`0` = the oldest), in
    /// order, each with the tables of its page.
    pub fn for_each_row(&mut self, start: usize, count: usize, mut f: impl FnMut(&[Cell], Tables<'_>)) {
        let Some((mut pi, mut si, mut j)) = self.locate(start) else { return };
        let cols = self.cols;
        let mut left = count.min(self.rows - start);
        while left > 0 && pi < self.pages.len() {
            let (p, store) = self.view_links(pi);
            let tables = p.tables(store);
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
    pub fn anchor(&mut self, idx: usize) -> Option<Anchor> {
        let (pi, si, j) = self.locate(idx)?;
        let cols = self.cols;
        let p = self.view(pi);
        let s = p.seg(si);
        let pos = s.start as usize + s.row(p.cells(s), j, cols).start;
        Some(Anchor { seq: p.seq, seg: si, pos })
    }

    /// Current index of the row holding the anchored cell. If that part of
    /// its line was evicted, the line's first live row; `None` if the whole
    /// page is gone.
    pub fn find(&mut self, a: Anchor) -> Option<usize> {
        let mut base = 0;
        let mut found = None;
        for (pi, p) in self.pages.iter().enumerate() {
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
            found = Some(pi);
            break;
        }
        let cols = self.cols;
        let p = self.view(found?);
        let s = p.seg(a.seg);
        let cells = p.cells(s);
        let off = a.pos.saturating_sub(s.start as usize);
        let (mut pos, mut j) = (0, 0);
        while j + 1 < s.rows as usize {
            let end = s.row_end(cells, pos, cols);
            if end > off {
                break;
            }
            pos = end;
            j += 1;
        }
        Some(base + j)
    }

    /// Changes the row cap (`scrollback.lines` reloaded; a larger text's
    /// `extra` stays). The oldest rows past a lower cap are evicted; 0 drops
    /// everything.
    pub fn set_max(&mut self, max: usize) {
        self.max = max;
        if max == 0 {
            self.clear();
        } else if self.rows > self.cap() {
            self.evict_to_cap();
            self.pages.shrink_to_fit();
        }
    }

    /// Drops every row, the decode cache and the pool: a clear is explicit
    /// (ED 3, RIS, a cap of 0), so its memory goes back to the allocator
    /// instead of waiting for output that may never come.
    pub fn clear(&mut self) {
        self.pages = VecDeque::new();
        self.cache = Vec::new();
        self.pool = Vec::new();
        self.rows = 0;
        self.extra = 0;
        self.dedup = Dedup::default();
        self.links = LinkStore::default();
        self.enc_meta = Vec::new();
        self.enc_text = String::new();
        self.seg_rows = Vec::new();
        brizna_trace::plot!("scrollback hot pages", 0);
        brizna_trace::plot!("scrollback cold pages", 0);
    }

    /// Frees the decoded copies of cold pages (a hidden or minimized
    /// view). The next scroll into cold pages decodes them again.
    pub fn release_cache(&mut self) {
        self.cache = Vec::new();
        self.cache_mru = 0;
    }

    /// Bytes of live cells, as if every page were hot (for tests and
    /// `mem-bench`).
    pub fn cell_bytes(&self) -> usize {
        self.pages.iter().map(Page::live_cells).sum::<usize>() * size_of::<Cell>()
    }

    /// Pages in use and how many of them are cold.
    pub fn page_counts(&self) -> (usize, usize) {
        (self.pages.len(), self.pages.iter().filter(|p| p.is_cold()).count())
    }

    /// Heap bytes owned by the scrollback: pages in use (hot cells or
    /// compressed text), the pool, the decode cache, their tables, the
    /// dedup maps and scratch. Excludes allocator overhead (`mem-bench`
    /// measures the real process cost).
    pub fn heap_bytes(&self) -> usize {
        (self.pages.capacity() + self.cache.capacity()) * size_of::<Page>()
            + self.pool.capacity() * size_of::<Box<[Cell]>>()
            + self.pool.len() * PAGE_BYTES
            + self.pages.iter().chain(&self.cache).map(Page::heap_bytes).sum::<usize>()
            + self.dedup.heap_bytes()
            + self.links.heap_bytes()
            + self.enc_meta.capacity()
            + self.enc_text.capacity()
            + self.seg_rows.capacity() * size_of::<u16>()
    }

    /// The segment before segment `si` of page `pi`, if any is live.
    fn prev_seg(&self, pi: usize, si: usize) -> Option<(usize, usize)> {
        if si > self.pages[pi].first {
            Some((pi, si - 1))
        } else {
            let pi = pi.checked_sub(1)?;
            Some((pi, self.pages[pi].segs - 1))
        }
    }

    /// The segment after segment `si` of page `pi`, if any.
    fn next_seg(&self, pi: usize, si: usize) -> Option<(usize, usize)> {
        if si + 1 < self.pages[pi].segs {
            Some((pi, si + 1))
        } else {
            let pi = pi + 1;
            self.pages.get(pi).map(|p| (pi, p.first))
        }
    }

    /// First row of the logical line holding row `idx` (or of what is left
    /// of it: its start may have been evicted).
    pub(crate) fn line_start(&self, idx: usize) -> usize {
        let Some((mut pi, mut si, j)) = self.locate(idx) else { return idx.min(self.rows) };
        let mut row = idx - j;
        while let Some((ppi, psi)) = self.prev_seg(pi, si) {
            let s = self.pages[ppi].seg(psi);
            if !s.wrapped {
                break;
            }
            row -= s.rows as usize;
            (pi, si) = (ppi, psi);
        }
        row
    }

    /// The row after the logical line holding row `idx`, and whether that
    /// line continues on the screen (the newest one may).
    pub(crate) fn line_end(&self, idx: usize) -> (usize, bool) {
        let Some((mut pi, mut si, j)) = self.locate(idx) else { return (idx.min(self.rows), false) };
        let mut s = self.pages[pi].seg(si);
        let mut row = idx - j + s.rows as usize;
        while s.wrapped {
            let Some(next) = self.next_seg(pi, si) else { return (row, true) };
            (pi, si) = next;
            s = self.pages[pi].seg(si);
            row += s.rows as usize;
        }
        (row, false)
    }

    /// Where a backward scan's next unit starts when it ends at row `end`
    /// (a logical line's start, `> 0`): the start of the logical line
    /// holding the first live row of row `end - 1`'s page. A unit is about
    /// a page, so a cold page's runs are walked once per unit.
    pub(crate) fn unit_start(&self, end: usize) -> usize {
        let Some((pi, si, j)) = self.locate(end - 1) else { return 0 };
        let p = &self.pages[pi];
        let before: usize = (p.first..si).map(|i| p.seg(i).rows as usize).sum();
        self.line_start(end - 1 - j - before)
    }

    /// Streams the text of the segments from the one holding row `start`
    /// (from its first row) up to row `end` into `sink`, each char with its
    /// line (`base` + row) and column at the current width, laid out as
    /// `row`/`for_each_row` would. Cold pages are read in their compressed
    /// form: nothing is decoded and the cache is not touched. Calls
    /// `sink.brk` at the end of each logical line (not after a newest line
    /// that continues on the screen). Returns the row after the last
    /// segment streamed, and whether `sink.brk` stopped the scan there.
    pub(crate) fn stream(&self, base: u64, start: usize, end: usize, sink: &mut impl Sink) -> (usize, bool) {
        let Some((mut pi, mut si, j)) = self.locate(start) else { return (start.min(self.rows), false) };
        let cols = self.cols;
        let mut row = start - j;
        // The runs and text of the cold page being read, from segment `si`.
        let mut cold: Option<(Varints<'_>, &str)> = None;
        while row < end {
            let p = &self.pages[pi];
            let s = p.seg(si);
            let mut lay = Layout::new(cols, base + row as u64);
            match &p.cold {
                None => {
                    let t = p.local_tables();
                    for &c in p.cells(s) {
                        if c.is_spacer() {
                            continue;
                        }
                        let w = 1 + c.is_wide() as u16;
                        let (line, col) = lay.place(w);
                        if c.is_grapheme() {
                            t.cluster(c).chars().for_each(|ch| sink.ch(ch, line, col, w));
                        } else {
                            let ch = match c.codepoint() {
                                0 => ' ',
                                cp => char::from_u32(cp).unwrap_or(' '),
                            };
                            sink.ch(ch, line, col, w);
                        }
                    }
                }
                Some(c) => {
                    let (runs, text) = cold.get_or_insert_with(|| cold_cursor(c, si, p.segs));
                    let mut chars = text.chars();
                    let mut cells = 0;
                    while cells < s.len as usize {
                        let n = runs.next() as usize;
                        let a = runs.next();
                        let w = 1 + (a & 1) as u16;
                        if a & 2 != 0 {
                            let (line, col) = lay.place(w);
                            for _ in 0..n {
                                sink.ch(chars.next().unwrap_or(' '), line, col, w);
                            }
                            cells += w as usize;
                        } else {
                            for _ in 0..n {
                                let (line, col) = lay.place(w);
                                sink.ch(chars.next().unwrap_or(' '), line, col, w);
                            }
                            cells += n * w as usize;
                        }
                    }
                    *text = chars.as_str();
                }
            }
            row += s.rows as usize;
            if !s.wrapped && !sink.brk(base + row as u64) {
                return (row, true);
            }
            match self.next_seg(pi, si) {
                Some((npi, nsi)) => {
                    if npi != pi {
                        cold = None;
                    }
                    (pi, si) = (npi, nsi);
                }
                None => break,
            }
        }
        (row, false)
    }

    /// Tests: keeps only the newest pages holding `rows` rows hot.
    #[cfg(test)]
    pub(crate) fn set_hot_rows(&mut self, rows: usize) {
        self.hot_rows = rows;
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
        links: LinkTable,
    }

    impl Src {
        fn new() -> Self {
            Self { styles: StyleTable::new(), graphemes: GraphemeTable::new(), links: LinkTable::new() }
        }

        fn t(&self) -> Tables<'_> {
            Tables::new(&self.styles, &self.graphemes, &self.links)
        }
    }

    fn row(text: &str, cols: usize) -> Vec<Cell> {
        let mut v: Vec<Cell> = text.chars().map(|c| Cell::new(c, 0)).collect();
        v.resize(cols, Cell::EMPTY);
        v
    }

    fn text(sb: &mut Scrollback, idx: usize) -> String {
        let (cells, t) = sb.row(idx).unwrap();
        let mut s = String::new();
        cells.iter().for_each(|&c| t.push_text(c, &mut s));
        s
    }

    fn all_text(sb: &mut Scrollback) -> Vec<String> {
        (0..sb.len()).map(|i| text(sb, i)).collect()
    }

    /// Rows as `for_each_row` hands them out.
    fn visited(sb: &mut Scrollback) -> Vec<String> {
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
        assert_eq!(all_text(&mut sb), ["one", "", "three"]);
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
        assert_eq!(all_text(&mut sb), ["abcd", "    ", "ef", "next"]);
        assert_eq!(visited(&mut sb), all_text(&mut sb));
    }

    #[test]
    fn empty_last_row_of_a_wrapped_line_is_its_own_line() {
        let src = Src::new();
        let mut sb = Scrollback::new(100, 4);
        sb.push(&row("abcd", 4), true, src.t());
        sb.push(&row("", 4), false, src.t());
        assert_eq!(sb.segments(), 2);
        assert_eq!(all_text(&mut sb), ["abcd", ""]);
    }

    #[test]
    fn set_width_relays_lines_out() {
        let src = Src::new();
        let mut sb = Scrollback::new(100, 4);
        sb.push(&row("abcd", 4), true, src.t());
        sb.push(&row("efgh", 4), true, src.t());
        sb.push(&row("ij", 4), false, src.t());
        sb.push(&row("kl", 4), false, src.t());
        assert_eq!(all_text(&mut sb), ["abcd", "efgh", "ij", "kl"]);
        sb.set_width(6);
        assert_eq!(all_text(&mut sb), ["abcdef", "ghij", "kl"]);
        assert_eq!(visited(&mut sb), all_text(&mut sb));
        sb.set_width(3);
        assert_eq!(all_text(&mut sb), ["abc", "def", "ghi", "j", "kl"]);
        // New rows are laid out at the new width.
        sb.push(&row("mno", 3), true, src.t());
        sb.push(&row("p", 3), false, src.t());
        assert_eq!(&all_text(&mut sb)[5..], ["mno", "p"]);
        sb.set_width(4);
        assert_eq!(all_text(&mut sb), ["abcd", "efgh", "ij", "kl", "mnop"]);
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
        assert_eq!(all_text(&mut sb), ["ab日c"]);
        sb.set_width(3);
        // "ab" + pad, then the wide char.
        assert_eq!(all_text(&mut sb), ["ab", "日c"]);
        assert_eq!(visited(&mut sb), all_text(&mut sb));
        // A pad stored on a wrapped row is dropped.
        let mut sb = Scrollback::new(100, 3);
        let mut first = row("ab", 3);
        first[2] = Cell::EMPTY.with_flags(SPACER);
        let mut second = row("", 3);
        second[0] = Cell::new('日', 0).with_flags(WIDE);
        second[1] = Cell::EMPTY.with_flags(SPACER);
        sb.push(&first, true, src.t());
        sb.push(&second, false, src.t());
        assert_eq!(all_text(&mut sb), ["ab", "日"]);
        sb.set_width(4);
        assert_eq!(all_text(&mut sb), ["ab日"]);
    }

    #[test]
    fn narrowing_past_the_cap_evicts() {
        let src = Src::new();
        let mut sb = Scrollback::new(4, 8);
        sb.push(&row("abcdefgh", 8), false, src.t());
        sb.push(&row("ijklmnop", 8), false, src.t());
        sb.set_width(2);
        assert_eq!(all_text(&mut sb), ["ij", "kl", "mn", "op"]);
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
        assert_eq!(
            {
                let r = sb.find(a).unwrap();
                text(&mut sb, r)
            },
            "cc"
        );
        let a = sb.anchor(4).unwrap();
        assert_eq!(text(&mut sb, 4), "cc");
        sb.set_width(3);
        // "aaa", "abb", "bbc", "c": the anchored 'c' is on row 2.
        assert_eq!(
            {
                let r = sb.find(a).unwrap();
                text(&mut sb, r)
            },
            "bbc"
        );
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
        assert_eq!(sb.pop_wrapped_tail(&mut out, &mut styles, &mut graphemes, &mut LinkTable::new(), &mut []), 2);
        assert_eq!(sb.len(), 1);
        assert_eq!(out.len(), 8);
        assert_eq!(styles.get(out[0].style()).fg, Color::Indexed(1));
        assert_eq!(sb.pop_wrapped_tail(&mut out, &mut styles, &mut graphemes, &mut LinkTable::new(), &mut []), 0);
        // Pushing continues from where it was.
        sb.push(&row("yz", 4), false, src.t());
        assert_eq!(all_text(&mut sb), ["x", "yz"]);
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
        while sb.pop_wrapped_tail(&mut out, &mut st, &mut gr, &mut LinkTable::new(), &mut []) > 0 {}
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
        let tail: Vec<_> = all_text(&mut sb)[n - 3..].to_vec();
        assert_eq!(tail[0].len(), 150);
        assert_eq!(tail[2].len(), 100);
        assert_eq!(visited(&mut sb), all_text(&mut sb));
    }

    #[test]
    fn cap_evicts_single_rows_of_long_lines() {
        let src = Src::new();
        let mut sb = Scrollback::new(3, 4);
        assert!(!sb.push(&row("aaaa", 4), true, src.t()));
        sb.push(&row("bbbb", 4), true, src.t());
        sb.push(&row("cc", 4), false, src.t());
        assert!(sb.push(&row("d", 4), false, src.t()));
        assert_eq!(all_text(&mut sb), ["bbbb", "cc", "d"]);
        sb.push(&row("e", 4), false, src.t());
        sb.push(&row("f", 4), false, src.t());
        assert_eq!(all_text(&mut sb), ["d", "e", "f"]);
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
    fn lowering_the_cap_evicts_the_oldest_rows() {
        let src = Src::new();
        let cols = 100;
        let mut sb = Scrollback::new(5000, cols);
        for i in 0..3000 {
            sb.push(&row(&format!("{i:0>100}"), cols), false, src.t());
        }
        let full = sb.heap_bytes();
        sb.set_max(100);
        assert_eq!(sb.len(), 100);
        assert_eq!(text(&mut sb, 0), format!("{:0>100}", 2900));
        assert_eq!(text(&mut sb, 99), format!("{:0>100}", 2999));
        assert!(sb.heap_bytes() < full / 4, "{} of {full}", sb.heap_bytes());
        // Raising it keeps what is there and lets it grow again.
        sb.set_max(200);
        for i in 3000..3150 {
            sb.push(&row(&format!("{i:0>100}"), cols), false, src.t());
        }
        assert_eq!(sb.len(), 200);
        assert_eq!(text(&mut sb, 0), format!("{:0>100}", 2950));
        sb.set_max(0);
        assert_eq!(sb.len(), 0);
        assert!(sb.push(&row("x", cols), false, src.t()));
        assert_eq!(sb.len(), 0);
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
            assert_eq!(text(&mut sb, k), format!("{:0>100}", 4000 + k), "row {k}");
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
            assert_eq!(text(&mut sb, r), std::iter::repeat_n(c, cols).collect::<String>(), "row {r}");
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
        assert_eq!(text(&mut sb, 0), "ae\u{301}日 ");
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
    fn links_are_stored_once_and_freed_with_their_last_page() {
        let mut src = Src::new();
        let ids: Vec<u16> = (0..3).map(|k| src.links.intern(&format!("id={k}\u{1f}https://e/{k}")).unwrap()).collect();
        let cols = 100;
        let mut sb = Scrollback::new(1000, cols);
        sb.set_hot_rows(100);
        for i in 0..1000 {
            let mut r = row(&format!("line {i} {}", "x".repeat(80)), cols);
            r[0] = r[0].with_link(ids[i % 3]);
            sb.push(&r, false, src.t());
        }
        let (pages, cold) = sb.page_counts();
        assert!(pages > 3 && cold > 0, "{pages} pages, {cold} cold");
        // Three keys, whatever the number of pages that hold them.
        assert_eq!(sb.links.len(), 3);
        let first = sb_first(&mut sb);
        for idx in [0, 1, 500, 999] {
            let k = (idx + first) % 3;
            let (cells, t) = sb.row(idx).unwrap();
            assert_eq!(t.link(cells[0]).map(|l| l.uri.to_string()), Some(format!("https://e/{k}")));
            assert_eq!(t.link(cells[1]), None);
        }
        // Rows of one link only from here on: the others go with the pages
        // that held them (the one shared with the new rows too).
        for _ in 0..1200 {
            let mut r = row(&"y".repeat(90), cols);
            r[0] = r[0].with_link(ids[0]);
            sb.push(&r, false, src.t());
        }
        assert_eq!(sb.links.len(), 1);
        sb.clear();
        assert_eq!(sb.links.len(), 0);
    }

    /// The corpus index of the oldest row in
    /// `links_are_stored_once_and_freed_with_their_last_page`.
    fn sb_first(sb: &mut Scrollback) -> usize {
        let (cells, t) = sb.row(0).unwrap();
        let mut s = String::new();
        cells.iter().for_each(|&c| t.push_text(c, &mut s));
        s.split(' ').nth(1).and_then(|n| n.parse().ok()).unwrap_or(0)
    }

    #[test]
    fn clear_gives_every_page_back() {
        let src = Src::new();
        let mut sb = Scrollback::new(100_000, 100);
        for i in 0..2000 {
            sb.push(&row(&format!("{i:0>100}"), 100), false, src.t());
        }
        assert!(sb.pages.len() > POOL_MAX);
        sb.clear();
        assert_eq!(sb.len(), 0);
        assert_eq!(sb.pool.len(), 0);
        assert_eq!(sb.heap_bytes(), 0);
        sb.push(&row("again", 100), false, src.t());
        assert_eq!(all_text(&mut sb), ["again"]);
    }

    /// Counts allocations made by the current thread (tests run in
    /// parallel, so a global count would be noisy).
    mod alloc_count {
        use std::alloc::{GlobalAlloc, Layout, System};
        use std::cell::Cell;

        thread_local! {
            static COUNT: Cell<usize> = const { Cell::new(0) };
        }

        struct Counting;

        // SAFETY: forwards to the system allocator; the counter is a
        // const-initialized thread local without a destructor, so touching
        // it never allocates.
        unsafe impl GlobalAlloc for Counting {
            unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                let _ = COUNT.try_with(|c| c.set(c.get() + 1));
                unsafe { System.alloc(layout) }
            }

            unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
                unsafe { System.dealloc(ptr, layout) }
            }

            unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
                let _ = COUNT.try_with(|c| c.set(c.get() + 1));
                unsafe { System.realloc(ptr, layout, size) }
            }
        }

        #[global_allocator]
        static ALLOC: Counting = Counting;

        pub fn count() -> usize {
            COUNT.with(Cell::get)
        }
    }

    /// xorshift64*
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            let mut x = self.0;
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            self.0 = x;
            (x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as usize % n
        }
    }

    type Resolved = Vec<(String, Style, u8, String)>;

    fn resolve(cells: &[Cell], t: Tables<'_>) -> Resolved {
        cells
            .iter()
            .map(|&c| {
                let mut s = String::new();
                t.push_text(c, &mut s);
                (s, *t.style(c), c.flags(), t.link_key(c).to_string())
            })
            .collect()
    }

    /// Every row, resolved, as `for_each_row` hands them out.
    fn dump(sb: &mut Scrollback) -> Vec<Resolved> {
        let mut out = Vec::new();
        sb.for_each_row(0, sb.len(), |cells, t| out.push(resolve(cells, t)));
        out
    }

    /// A random row: plain and styled chars, wide chars, clusters (narrow
    /// and wide), styled blanks and links.
    fn random_row(rng: &mut Rng, src: &mut Src, ids: &[StyleId], cols: usize) -> Vec<Cell> {
        let mut v = vec![Cell::EMPTY; cols];
        let n = rng.below(cols + 1);
        let mut i = 0;
        while i < n {
            let sid = ids[rng.below(ids.len())];
            let link = match rng.below(20) {
                0 => src.links.intern(&format!("\u{1f}https://x/{}", rng.below(3))).unwrap(),
                1 => src.links.intern("id=1\u{1f}file:///C:/a;b").unwrap(),
                _ => 0,
            };
            match rng.below(12) {
                0 | 1 if i + 1 < cols => {
                    let c = if rng.below(2) == 0 {
                        Cell::new('日', sid)
                    } else {
                        Cell::cluster(src.graphemes.intern("文\u{301}").unwrap(), sid)
                    };
                    v[i] = c.with_flags(c.flags() | WIDE).with_link(link);
                    v[i + 1] = Cell::blank(sid).with_flags(SPACER).with_link(link);
                    i += 2;
                    continue;
                }
                2 => v[i] = Cell::cluster(src.graphemes.intern("e\u{301}").unwrap(), sid),
                3 => v[i] = Cell::blank(sid),
                4 => v[i] = Cell::new('ñ', sid),
                _ => v[i] = Cell::new(char::from(b'a' + rng.below(26) as u8), sid),
            }
            v[i] = v[i].with_link(link);
            i += 1;
        }
        v
    }

    fn styled_src() -> (Src, Vec<StyleId>) {
        let mut src = Src::new();
        let mut ids = vec![0];
        for i in 0..5 {
            ids.push(src.styles.intern(Style { fg: Color::Indexed(i + 1), ..Default::default() }));
        }
        ids.push(src.styles.intern(Style { bg: Color::Rgb(10, 20, 30), ..Default::default() }));
        (src, ids)
    }

    #[test]
    fn varints_roundtrip() {
        let mut buf = Vec::new();
        let vals = [0, 1, 127, 128, 300, 16_383, 16_384, u32::MAX as u64, u64::MAX];
        vals.iter().for_each(|&v| put_varint(&mut buf, v));
        let mut r = Varints { bytes: &buf, pos: 0 };
        for &v in &vals {
            assert_eq!(r.next(), v);
        }
        assert_eq!(r.pos, buf.len());
        // A one-byte run for the common case: short, default style.
        buf.clear();
        put_varint(&mut buf, 60);
        put_varint(&mut buf, attr(Cell::new('a', 0)));
        assert_eq!(buf.len(), 2);
    }

    #[test]
    fn cold_pages_read_back_like_hot_ones() {
        let (mut src, ids) = styled_src();
        let mut rng = Rng(0x1234_5678_9abc_def1);
        // Same input into a scrollback that never compresses and one that
        // compresses every page but the newest.
        let mut hot = Scrollback::new(3000, 40);
        hot.hot_rows = usize::MAX;
        let mut cold = Scrollback::new(3000, 40);
        cold.hot_rows = 0;
        let mut cols = 40;
        for step in 0..8000 {
            let r = random_row(&mut rng, &mut src, &ids, cols);
            let wrapped = rng.below(4) == 0;
            assert_eq!(hot.push(&r, wrapped, src.t()), cold.push(&r, wrapped, src.t()), "step {step}");
            if step % 1000 == 999 {
                let idx = rng.below(hot.len());
                let (ha, ca) = (hot.anchor(idx).unwrap(), cold.anchor(idx).unwrap());
                cols = [17, 60, 33, 80, 9, 120, 40, 25][step / 1000];
                hot.set_width(cols);
                cold.set_width(cols);
                assert_eq!(hot.find(ha), cold.find(ca), "anchor at step {step}");
                assert_eq!(hot.len(), cold.len());
            }
        }
        let (pages, colds) = cold.page_counts();
        assert!(colds + 2 >= pages && colds >= 4, "{colds} of {pages} pages cold");
        assert_eq!(hot.page_counts().1, 0);
        assert_eq!(dump(&mut hot), dump(&mut cold));
        for _ in 0..300 {
            let i = rng.below(hot.len());
            let (c, t) = hot.row(i).unwrap();
            let want = resolve(c, t);
            let (c, t) = cold.row(i).unwrap();
            assert_eq!(resolve(c, t), want, "row {i}");
        }
    }

    #[test]
    fn eviction_drops_whole_segments_of_cold_pages_without_thawing() {
        let src = Src::new();
        let mut sb = Scrollback::new(1000, 100);
        sb.hot_rows = 200;
        for i in 0..5000 {
            sb.push(&row(&format!("{i:0>100}"), 100), false, src.t());
        }
        assert_eq!(sb.len(), 1000);
        for k in (0..1000).step_by(37) {
            assert_eq!(text(&mut sb, k), format!("{:0>100}", 4000 + k), "row {k}");
        }
        // The oldest page is draining and still cold, then cold pages, then
        // about `hot_rows` worth of hot pages.
        assert!(sb.pages[0].draining() && sb.pages[0].is_cold());
        let hot: usize = sb.pages.iter().filter(|p| !p.is_cold()).map(|p| p.rows).sum();
        assert!((200..200 + 81 * 2).contains(&hot), "{hot} hot rows");
        // Reading the draining page, then evicting from it again, reads
        // the new oldest row (its decoded copy was dropped).
        assert_eq!(text(&mut sb, 0), format!("{:0>100}", 4000));
        sb.push(&row("next", 100), false, src.t());
        assert_eq!(text(&mut sb, 0), format!("{:0>100}", 4001));
        assert!(sb.pages[0].is_cold());
    }

    #[test]
    fn evicting_a_row_of_a_longer_line_thaws_only_the_oldest_page() {
        let src = Src::new();
        let mut sb = Scrollback::new(1000, 100);
        sb.hot_rows = 200;
        // Each line takes two rows.
        for i in 0..5000 {
            sb.push(&row(&format!("{i:0>150}"), 150), false, src.t());
        }
        assert_eq!(sb.len(), 1000);
        assert_eq!(text(&mut sb, 0), format!("{:0>150}", 4500)[..100]);
        assert!(sb.pages[0].draining() && !sb.pages[0].is_cold());
        assert!(sb.pages.iter().skip(1).take(3).all(|p| p.is_cold()));
    }

    #[test]
    fn popping_back_to_a_cold_page_thaws_it() {
        let src = Src::new();
        let cols = 100;
        let mut sb = Scrollback::new(100_000, cols);
        sb.hot_rows = 0;
        let mut n = 0;
        while sb.pages.is_empty() || sb.pages[0].free() > cols {
            sb.push(&row(&format!("{n:0>100}"), cols), false, src.t());
            n += 1;
        }
        // A line that continues on the screen opens the second page, which
        // sends the first one cold.
        sb.push(&row(&"w".repeat(cols), cols), true, src.t());
        assert_eq!(sb.page_counts(), (2, 1));
        let mut out = Vec::new();
        let (mut st, mut gr) = (StyleTable::new(), GraphemeTable::new());
        assert_eq!(sb.pop_wrapped_tail(&mut out, &mut st, &mut gr, &mut LinkTable::new(), &mut []), 1);
        assert_eq!(sb.page_counts(), (1, 0));
        sb.push(&row("tail", cols), false, src.t());
        let all = all_text(&mut sb);
        assert_eq!(all.len(), n + 1);
        assert_eq!(all[n - 1], format!("{:0>100}", n - 1));
        assert_eq!(all[n], "tail");
    }

    #[test]
    fn a_page_that_cannot_be_compressed_stays_hot() {
        let src = Src::new();
        let mut sb = Scrollback::new(100_000, 100);
        sb.hot_rows = 0;
        // A spacer with no wide char before it does not round-trip.
        let mut odd = row("a b", 100);
        odd[1] = Cell::EMPTY.with_flags(SPACER);
        sb.push(&odd, false, src.t());
        for i in 0..300 {
            sb.push(&row(&format!("{i:0>100}"), 100), false, src.t());
        }
        assert!(sb.pages[0].keep_hot && !sb.pages[0].is_cold());
        assert!(sb.pages[1].is_cold());
        let (cells, _) = sb.row(0).unwrap();
        assert!(cells[1].is_spacer());
    }

    #[test]
    fn cold_pages_shrink_the_heap() {
        let src = Src::new();
        let lines = 50_000;
        let mut sb = Scrollback::new(100_000, 120);
        for i in 0..lines {
            sb.push(&row(&format!("line {i:0>55}"), 120), false, src.t());
        }
        let (pages, cold) = sb.page_counts();
        // 2048 hot rows of 60 cells is about 15 pages.
        assert!(pages - cold <= 18, "{} hot pages", pages - cold);
        let per_line = sb.heap_bytes() / lines;
        // Hot, a line takes 488 B; cold, its 60 chars + one run + a header.
        assert!(per_line < 100, "{per_line} B/line");
        assert_eq!(text(&mut sb, 0), format!("line {:0>55}", 0));
        assert_eq!(text(&mut sb, lines - 1), format!("line {:0>55}", lines - 1));
        assert_eq!(sb.cell_bytes(), lines * 60 * 8);
    }

    #[test]
    fn scrolling_through_cold_pages_does_not_allocate() {
        let (mut src, ids) = styled_src();
        let mut rng = Rng(42);
        let mut sb = Scrollback::new(100_000, 80);
        sb.hot_rows = 100;
        for _ in 0..6000 {
            let r = random_row(&mut rng, &mut src, &ids, 80);
            sb.push(&r, rng.below(5) == 0, src.t());
        }
        assert!(sb.page_counts().1 > 10);
        let view = 50;
        let mut sum = 0usize;
        let mut scroll = |sb: &mut Scrollback| {
            for start in (0..sb.len() - view).step_by(7) {
                sb.for_each_row(start, view, |cells, t| sum += cells.len() + t.base(Cell::EMPTY) as usize);
            }
        };
        // The first pass grows the cache's tables to their high mark.
        scroll(&mut sb);
        let before = alloc_count::count();
        scroll(&mut sb);
        assert_eq!(alloc_count::count() - before, 0);
        assert!(sum > 0);
    }

    #[test]
    fn clear_drops_cold_pages_and_the_cache() {
        let src = Src::new();
        let mut sb = Scrollback::new(100_000, 100);
        sb.hot_rows = 100;
        for i in 0..3000 {
            sb.push(&row(&format!("{i:0>100}"), 100), false, src.t());
        }
        assert_eq!(text(&mut sb, 5), format!("{:0>100}", 5));
        assert!(!sb.cache.is_empty());
        sb.clear();
        assert!(sb.cache.is_empty());
        assert!(sb.heap_bytes() < (POOL_MAX + 1) * PAGE_BYTES);
    }

    #[test]
    fn release_cache_frees_decoded_pages_and_keeps_rows() {
        let src = Src::new();
        let mut sb = Scrollback::new(100_000, 100);
        sb.hot_rows = 100;
        for i in 0..3000 {
            sb.push(&row(&format!("{i:0>100}"), 100), false, src.t());
        }
        assert_eq!(text(&mut sb, 5), format!("{:0>100}", 5));
        assert_eq!(text(&mut sb, 1500), format!("{:0>100}", 1500));
        let before = sb.heap_bytes();
        sb.release_cache();
        assert!(sb.cache.is_empty());
        assert!(before - sb.heap_bytes() >= PAGE_BYTES);
        assert_eq!(sb.len(), 3000);
        // Decoded again on demand.
        assert_eq!(text(&mut sb, 5), format!("{:0>100}", 5));
        assert_eq!(text(&mut sb, 1500), format!("{:0>100}", 1500));
    }
}
