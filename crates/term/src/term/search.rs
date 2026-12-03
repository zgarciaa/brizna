//! Scrollback search: finds a literal text in the primary screen and the
//! whole scrollback (matching in `crate::search`), in chunks the UI runs
//! under the lock, and keeps the matches for drawing and for moving
//! through them.
//!
//! **Chunks.** `Term::search_step` scans for a time budget and records
//! where it stopped, so the PTY reader is never held longer than a chunk.
//! The first scan goes from the bottom up in *units* of whole logical lines
//! (about one scrollback page each, scanned forward), so the nearest
//! matches come first. Cold pages are read in their compressed form
//! (`Scrollback::stream`): their text is already UTF-8.
//!
//! **Matches** are kept newest first in a window of at most `MATCH_CAP`;
//! `base` matches are newer than its first. Past the cap the count goes
//! on, and moving past either end of the window refills it from the
//! current match (a chunked scan older or newer from there).
//!
//! **Changes under it.** Lines above the screen never change (absolute
//! lines, see `selection.rs`), except by eviction, which drops the matches
//! above the oldest line. Everything from `stable_end` (the start of the
//! logical line holding the screen's top row when it was scanned) down is
//! *volatile*: when the primary screen changes or scrolls, its matches are
//! dropped, the lines that left the screen since are scanned as new stable
//! ones, and the screen is scanned again. A resize (rows laid out again),
//! ED 3 and RIS restart the search.

use super::{State, Term};
use crate::cell::Cell;
use crate::reflow::content_len;
use crate::search::{Match, Matcher, Query, Sink};
use crate::tables::Tables;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Matches kept at most; past it they are counted only.
pub const MATCH_CAP: usize = 10_000;

/// Part of a match on one row of the view: cells `start..end` of `row`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchHit {
    pub row: usize,
    pub start: usize,
    pub end: usize,
    /// The current match.
    pub current: bool,
}

/// What the search bar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchStatus {
    /// The current match's number, counting from the newest (1-based).
    pub current: Option<usize>,
    /// Matches found so far.
    pub total: usize,
    /// Still scanning.
    pub running: bool,
}

/// What a `search_step` did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchStep {
    /// Work is left: call it again.
    pub running: bool,
    /// The matches or the current one changed (redraw).
    pub changed: bool,
    /// The current match moved and the view went to it.
    pub moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Count {
    No,
    /// Every match adds to `total` (the first scan).
    Live,
    /// Matches older than the window, counted again after an eviction.
    Recount(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    Idle,
    /// Units of lines from `pos` (exclusive, a logical line's start) up to
    /// the oldest line; matches before `before` only. `store`: they fill
    /// the window's back while it has room.
    Older {
        pos: u64,
        before: Option<(u64, u16)>,
        store: bool,
        count: Count,
    },
    /// Lines from `pos` (a logical line's start) down to `stable_end`;
    /// matches after `after` go to the window's front while `base > 0`.
    Newer {
        pos: u64,
        after: Option<(u64, u16)>,
    },
}

/// Where the current match goes once the job finds one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Land {
    /// The window's first (newest) match.
    Newest,
    /// Its last.
    Oldest,
}

pub(super) struct Search {
    query: Query,
    cap: usize,
    /// Newest first.
    matches: VecDeque<Match>,
    /// Matches newer than `matches[0]`.
    base: usize,
    total: usize,
    current: Option<Match>,
    /// The current match lands on the next match found; `true`: the view
    /// goes to it.
    pending: Option<(Land, bool)>,
    job: Job,
    /// Lines from here down are volatile (see the module docs).
    stable_end: u64,
    /// Matches found in the volatile lines (the newest `vol_count`).
    vol_count: usize,
    /// The volatile lines need scanning.
    vol_dirty: bool,
    /// The primary screen's changes and top line when last scanned, the
    /// oldest line and the layout generation last seen.
    seen_changes: u64,
    seen_top: u64,
    seen_first: u64,
    seen_layout: u64,
    /// Older matches than the window's may have been evicted: count them
    /// again when idle.
    recount: bool,
    /// Scratch: the matcher's positions, and a unit's matches.
    ring: Vec<(u64, u16)>,
    unit: VecDeque<Match>,
    changed: bool,
    moved: bool,
}

impl Search {
    fn new() -> Self {
        Self {
            query: Query::default(),
            cap: MATCH_CAP,
            matches: VecDeque::new(),
            base: 0,
            total: 0,
            current: None,
            pending: None,
            job: Job::Idle,
            stable_end: 0,
            vol_count: 0,
            vol_dirty: false,
            seen_changes: 0,
            seen_top: 0,
            seen_first: 0,
            seen_layout: 0,
            recount: false,
            ring: Vec::new(),
            unit: VecDeque::new(),
            changed: false,
            moved: false,
        }
    }

    /// The window index of `m`, or where it would go.
    fn find(&self, m: Match) -> Result<usize, usize> {
        // Newest first: a newer probe sorts before `m`.
        self.matches.binary_search_by(|p| m.key().cmp(&p.key()))
    }

    /// Drops the volatile lines' matches (see the module docs).
    fn drop_volatile(&mut self) {
        let mut r = 0;
        while self.matches.front().is_some_and(|m| m.line >= self.stable_end) {
            self.matches.pop_front();
            r += 1;
        }
        // The rest of them were newer than the window.
        self.base = self.base.saturating_sub(self.vol_count.saturating_sub(r));
        self.total = self.total.saturating_sub(self.vol_count);
        self.vol_count = 0;
        self.changed |= r > 0;
    }

    /// A new match, newer than every other: at the window's front if the
    /// window starts at the newest.
    fn add_newest(&mut self, m: Match, volatile: bool) {
        self.total += 1;
        self.vol_count += volatile as usize;
        if self.base == 0 {
            self.matches.push_front(m);
            if self.matches.len() > self.cap {
                self.matches.pop_back();
            }
            self.changed = true;
        } else {
            self.base += 1;
        }
    }

    /// Lands a pending current match if the job found one.
    fn land(&mut self) {
        let Some((land, scroll)) = self.pending else { return };
        let m = match land {
            Land::Newest => self.matches.front(),
            Land::Oldest => self.matches.back(),
        };
        if let Some(&m) = m {
            self.current = Some(m);
            self.pending = None;
            self.changed = true;
            self.moved |= scroll;
        } else if self.job == Job::Idle && !self.vol_dirty {
            self.pending = None;
        }
    }

    fn heap_bytes(&self) -> usize {
        size_of::<Self>()
            + self.query.heap_bytes()
            + (self.matches.capacity() + self.unit.capacity()) * size_of::<Match>()
            + self.ring.capacity() * size_of::<(u64, u16)>()
    }
}

impl State {
    /// The oldest line of the primary screen's scrollback.
    fn sb_first_line(&self) -> u64 {
        self.top_line - self.scrollback.len() as u64
    }

    /// First line of the logical line holding `line` (primary screen and
    /// scrollback).
    fn logical_start(&self, line: u64) -> u64 {
        let first = self.sb_first_line();
        if line < self.top_line {
            return first + self.scrollback.line_start((line.max(first) - first) as usize) as u64;
        }
        let rows = &self.screens[0].rows;
        let mut r = ((line - self.top_line) as usize).min(rows.len() - 1);
        while r > 0 && rows[r - 1].wrapped {
            r -= 1;
        }
        if r == 0 && self.scrollback.continues() {
            return first + self.scrollback.line_start(self.scrollback.len() - 1) as u64;
        }
        self.top_line + r as u64
    }

    /// The line after the logical line holding `line`.
    fn logical_end(&self, line: u64) -> u64 {
        let first = self.sb_first_line();
        let mut line = line.max(first);
        if line < self.top_line {
            let (row, on_screen) = self.scrollback.line_end((line - first) as usize);
            if !on_screen {
                return first + row as u64;
            }
            line = self.top_line;
        }
        let rows = &self.screens[0].rows;
        let mut r = ((line - self.top_line) as usize).min(rows.len() - 1);
        while r + 1 < rows.len() && rows[r].wrapped {
            r += 1;
        }
        self.top_line + r as u64 + 1
    }

    /// Where a backward unit ending at `end` starts: the screen's lines
    /// (with the scrollback line its top row continues) as one unit, then
    /// about a page of the scrollback each.
    fn unit_start(&self, end: u64) -> u64 {
        let screen = self.logical_start(self.top_line);
        if end > screen {
            return screen;
        }
        let first = self.sb_first_line();
        first + self.scrollback.unit_start((end - first) as usize) as u64
    }

    /// Streams the text of the primary screen's and the scrollback's lines
    /// from `start` (a logical line's start) up to `end` into `sink`.
    /// Returns where it stopped and whether `sink` stopped it.
    fn stream(&self, start: u64, end: u64, sink: &mut impl Sink) -> (u64, bool) {
        let first = self.sb_first_line();
        let mut at = start.max(first);
        if at < self.top_line && at < end {
            let stop = (end.min(self.top_line) - first) as usize;
            let (row, stopped) = self.scrollback.stream(first, (at - first) as usize, stop, sink);
            at = first + row as u64;
            if stopped || at < self.top_line {
                return (at, stopped);
            }
        }
        let scr = &self.screens[0];
        let bottom = self.top_line + scr.lines() as u64;
        let tables = Tables::new(&self.styles, &self.graphemes, &self.links);
        while at < end.min(bottom) {
            let row = &scr.rows[(at - self.top_line) as usize];
            let n = content_len(&row.cells, row.wrapped);
            for (i, &c) in row.cells[..n].iter().enumerate() {
                if c.is_spacer() {
                    continue;
                }
                let (w, col) = (1 + c.is_wide() as u16, i.min(u16::MAX as usize) as u16);
                if c.is_grapheme() {
                    tables.cluster(c).chars().for_each(|ch| sink.ch(ch, at, col, w));
                } else {
                    sink.ch(text_of(c), at, col, w);
                }
            }
            at += 1;
            if (!row.wrapped || at == bottom) && !sink.brk(at) {
                return (at, true);
            }
        }
        (at, false)
    }

    /// Scans `from..to` top-down for matches newer than every other.
    /// Returns where it stopped and whether it got to `to`.
    fn scan_newest(
        &self,
        s: &mut Search,
        from: u64,
        to: u64,
        deadline: Option<Instant>,
        volatile: bool,
    ) -> (u64, bool) {
        let mut found = std::mem::take(&mut s.unit);
        found.clear();
        let (pos, timed_out) = {
            let mut m = Matcher::new(&s.query, &mut s.ring, deadline, |m| {
                found.push_back(m);
                true
            });
            let (pos, _) = self.stream(from, to, &mut m);
            (pos, m.timed_out)
        };
        for &m in &found {
            s.add_newest(m, volatile);
        }
        s.unit = found;
        (pos, !timed_out)
    }

    /// One unit of an `Older` job: lines `start..pos`. Returns the matches
    /// found (before `before`); the newest `room` of them go to the
    /// window's back.
    fn older_unit(&self, s: &mut Search, start: u64, pos: u64, before: Option<(u64, u16)>, room: usize) -> usize {
        let mut unit = std::mem::take(&mut s.unit);
        unit.clear();
        let mut found = 0;
        {
            let mut m = Matcher::new(&s.query, &mut s.ring, None, |m| {
                if before.is_some_and(|b| m.key() >= b) {
                    return true;
                }
                found += 1;
                if room > 0 {
                    unit.push_back(m);
                    if unit.len() > room {
                        unit.pop_front();
                    }
                }
                true
            });
            self.stream(start, pos, &mut m);
        }
        s.changed |= !unit.is_empty();
        s.matches.extend(unit.iter().rev());
        s.unit = unit;
        found
    }

    /// Runs the job until `deadline`.
    fn run_job(&self, s: &mut Search, deadline: Instant) {
        match s.job {
            Job::Idle => {}
            Job::Older { mut pos, mut before, store, mut count } => {
                let first = self.sb_first_line();
                loop {
                    if pos <= first {
                        if let Count::Recount(n) = count {
                            s.total = s.base + s.matches.len() + n;
                            s.changed = true;
                        }
                        s.job = Job::Idle;
                        return;
                    }
                    let room = if store { s.cap - s.matches.len().min(s.cap) } else { 0 };
                    if room == 0 && count == Count::No {
                        s.job = Job::Idle;
                        return;
                    }
                    let start = self.unit_start(pos);
                    let n = self.older_unit(s, start, pos, before, room);
                    match &mut count {
                        Count::Live => {
                            s.total += n;
                            s.changed |= n > 0;
                        }
                        Count::Recount(c) => *c += n,
                        Count::No => {}
                    }
                    (pos, before) = (start, None);
                    s.job = Job::Older { pos, before, store, count };
                    s.land();
                    if Instant::now() >= deadline {
                        return;
                    }
                }
            }
            Job::Newer { pos, after } => {
                let mut found = std::mem::take(&mut s.unit);
                found.clear();
                let (cap, base) = (s.cap, s.base);
                let (end, stopped, timed_out) = {
                    let mut m = Matcher::new(&s.query, &mut s.ring, Some(deadline), |m| {
                        if after.is_some_and(|a| m.key() <= a) {
                            return true;
                        }
                        if found.len() < base.min(cap) {
                            found.push_back(m);
                        }
                        found.len() < base.min(cap)
                    });
                    let (end, stopped) = self.stream(pos, s.stable_end, &mut m);
                    (end, stopped, m.timed_out)
                };
                for &m in &found {
                    s.matches.push_front(m);
                    s.base -= 1;
                }
                s.changed |= !found.is_empty();
                s.unit = found;
                if timed_out {
                    s.job = Job::Newer { pos: end, after };
                } else {
                    s.job = Job::Idle;
                    if !stopped && s.base > 0 {
                        // What is left newer is in the volatile lines:
                        // scanned again into the window's front.
                        s.total = s.total.saturating_sub(s.vol_count);
                        s.vol_count = 0;
                        s.base = 0;
                        s.vol_dirty = true;
                    }
                }
                s.land();
            }
        }
    }

    /// Starts over: the query is new, or the rows were laid out again.
    fn restart(&self, s: &mut Search, scroll: bool) {
        s.matches.clear();
        (s.base, s.total, s.vol_count) = (0, 0, 0);
        s.current = None;
        s.recount = false;
        s.stable_end = self.logical_start(self.top_line);
        s.seen_first = self.sb_first_line();
        s.seen_layout = self.layout_gen;
        s.changed = true;
        if s.query.is_empty() {
            (s.job, s.pending, s.vol_dirty) = (Job::Idle, None, false);
        } else {
            s.job = Job::Older { pos: s.stable_end, before: None, store: true, count: Count::Live };
            s.pending = Some((Land::Newest, scroll));
            s.vol_dirty = true;
        }
    }

    /// One chunk of the search (see the module docs).
    fn search_run(&mut self, s: &mut Search, deadline: Instant) {
        if s.query.is_empty() {
            return;
        }
        if s.seen_layout != self.layout_gen {
            self.restart(s, false);
        }
        // Evicted lines.
        let first = self.sb_first_line();
        if first > s.seen_first {
            s.seen_first = first;
            let complete = s.base + s.matches.len() == s.total;
            let mut popped = 0;
            while s.matches.back().is_some_and(|m| m.line < first) {
                s.matches.pop_back();
                popped += 1;
            }
            if popped > 0 {
                // Every older match went with them.
                s.total = s.base + s.matches.len();
                s.changed = true;
            } else if !complete {
                s.recount = true;
            }
            s.stable_end = s.stable_end.max(first);
        }
        // The screen changed or scrolled.
        let top = self.top_line;
        let changes = self.screens[0].changes();
        if (changes != s.seen_changes || top != s.seen_top) && !s.vol_dirty {
            s.drop_volatile();
            s.vol_dirty = true;
        }
        if s.vol_dirty {
            // Lines that left the screen since are stable now.
            let target = self.logical_start(top);
            if s.stable_end < target {
                let (pos, done) = self.scan_newest(s, s.stable_end, target, Some(deadline), false);
                s.stable_end = pos;
                if !done {
                    return;
                }
            }
            s.seen_changes = changes;
            s.seen_top = top;
            self.scan_newest(s, s.stable_end, top + self.screens[0].lines() as u64, None, true);
            s.vol_dirty = false;
        }
        s.land();
        self.run_job(s, deadline);
        if s.job == Job::Idle && s.recount && s.pending.is_none() {
            s.recount = false;
            if let Some(&back) = s.matches.back() {
                let pos = self.logical_end(back.line);
                s.job = Job::Older { pos, before: Some(back.key()), store: false, count: Count::Recount(0) };
            }
        }
    }

    /// Work left for `search_step`.
    fn search_busy(&self, s: &Search) -> bool {
        !s.query.is_empty()
            && (s.job != Job::Idle
                || s.vol_dirty
                || s.recount
                || s.seen_layout != self.layout_gen
                || s.seen_first != self.sb_first_line()
                || s.seen_changes != self.screens[0].changes()
                || s.seen_top != self.top_line)
    }

    /// Scrolls the view so match `m` is in its middle third, unless it is
    /// there already.
    fn scroll_to_match(&mut self, m: Match) {
        if self.alt {
            return;
        }
        let third = (self.lines / 3) as u64;
        let top = self.top_line - self.display_offset as u64;
        if m.line >= top + third && m.end_line() < top + self.lines as u64 - third {
            return;
        }
        let want = m.line.saturating_sub(third);
        let offset = self.top_line.saturating_sub(want).min(self.scrollback.len() as u64) as usize;
        if offset != self.display_offset {
            self.display_offset = offset;
            self.full_damage = true;
        }
    }
}

/// The char of a non-grapheme cell (a space for an empty one).
#[inline]
fn text_of(c: Cell) -> char {
    match c.codepoint() {
        0 => ' ',
        cp => char::from_u32(cp).unwrap_or(' '),
    }
}

impl Term {
    /// Starts searching for `query` (literal; folded by `fold` unless
    /// `case_sensitive`), or starts over with a new one. The matches come
    /// from `search_step`; the first one found becomes the current one and
    /// the view goes to it. An empty query finds nothing.
    pub fn search_start(&mut self, query: &str, case_sensitive: bool) {
        let s = &mut self.s;
        let mut search = s.search.take().unwrap_or_else(|| Box::new(Search::new()));
        search.query.set(query, case_sensitive);
        s.restart(&mut search, true);
        s.search = Some(search);
        s.full_damage = true;
    }

    /// Ends the search and frees everything it held.
    pub fn search_close(&mut self) {
        if self.s.search.take().is_some() {
            self.s.full_damage = true;
        }
    }

    pub fn search_is_open(&self) -> bool {
        self.s.search.is_some()
    }

    /// Runs the search for about `budget` (see the module docs).
    pub fn search_step(&mut self, budget: Duration) -> SearchStep {
        let deadline = Instant::now() + budget;
        let st = &mut self.s;
        let Some(mut s) = st.search.take() else { return SearchStep::default() };
        (s.changed, s.moved) = (false, false);
        st.search_run(&mut s, deadline);
        if s.moved
            && let Some(m) = s.current
        {
            st.scroll_to_match(m);
        }
        let step = SearchStep { running: st.search_busy(&s), changed: s.changed, moved: s.moved };
        if s.changed {
            st.full_damage = true;
        }
        st.search = Some(s);
        step
    }

    /// The search has work for `search_step` (a scan, or output that
    /// changed the lines it scanned).
    pub fn search_pending(&self) -> bool {
        self.s.search.as_ref().is_some_and(|s| self.s.search_busy(s))
    }

    /// Moves the current match to the next older one (`older`), or newer,
    /// wrapping at either end, and the view to it. Returns `false` if
    /// there is none to move to yet. Past the window's ends the next match
    /// is found by `search_step`.
    pub fn search_move(&mut self, older: bool) -> bool {
        let st = &mut self.s;
        let Some(mut s) = st.search.take() else { return false };
        let moved = st.search_move(&mut s, older);
        st.search = Some(s);
        moved
    }
}

impl State {
    fn search_move(&mut self, s: &mut Search, older: bool) -> bool {
        let st = self;
        if s.pending.is_some() || s.total == 0 {
            return false;
        }
        let len = s.matches.len();
        let target = match s.current {
            None => s.matches.front().copied(),
            Some(cur) => {
                let at = s.find(cur);
                let i = match at {
                    Ok(i) if older => i + 1,
                    Err(i) if older => i,
                    Ok(i) | Err(i) => i.wrapping_sub(1),
                };
                match s.matches.get(i) {
                    Some(&m) => Some(m),
                    // Past the window's end: refills need an idle job.
                    None if s.job != Job::Idle => return false,
                    None if older && s.base + len < s.total => {
                        s.base += len;
                        s.matches.clear();
                        let pos = st.logical_end(cur.line);
                        s.job = Job::Older { pos, before: Some(cur.key()), store: true, count: Count::No };
                        s.pending = Some((Land::Newest, true));
                        None
                    }
                    None if older => {
                        // Wrap to the newest.
                        if s.base == 0 {
                            s.matches.front().copied()
                        } else {
                            s.matches.clear();
                            s.total = s.total.saturating_sub(s.vol_count);
                            (s.vol_count, s.base, s.vol_dirty) = (0, 0, true);
                            s.job = Job::Older { pos: s.stable_end, before: None, store: true, count: Count::No };
                            s.pending = Some((Land::Newest, true));
                            None
                        }
                    }
                    None if s.base > 0 => {
                        s.matches.clear();
                        let pos = st.logical_start(cur.line);
                        s.job = Job::Newer { pos, after: Some(cur.key()) };
                        s.pending = Some((Land::Oldest, true));
                        None
                    }
                    None => {
                        // Wrap to the oldest.
                        if s.base + len == s.total {
                            s.matches.back().copied()
                        } else {
                            s.matches.clear();
                            s.base = s.total;
                            s.job = Job::Newer { pos: st.sb_first_line(), after: None };
                            s.pending = Some((Land::Oldest, true));
                            None
                        }
                    }
                }
            }
        };
        let Some(m) = target else { return s.pending.is_some() };
        s.current = Some(m);
        st.full_damage = true;
        st.scroll_to_match(m);
        true
    }
}

impl Term {
    /// The search's counts and current match, if a search is open.
    pub fn search_status(&self) -> Option<SearchStatus> {
        let s = self.s.search.as_deref()?;
        let current = s.current.and_then(|c| s.find(c).ok()).map(|i| s.base + i + 1);
        Some(SearchStatus { current, total: s.total, running: self.s.search_busy(s) || s.pending.is_some() })
    }

    /// The current match, if any.
    pub fn search_current(&self) -> Option<Match> {
        self.s.search.as_deref()?.current
    }

    /// The parts of the matches in the view, by row and column, into `out`
    /// (cleared first). Nothing on the alternate screen.
    pub fn search_hits(&self, out: &mut Vec<SearchHit>) {
        out.clear();
        let st = &self.s;
        let Some(s) = st.search.as_deref() else { return };
        if st.alt {
            return;
        }
        let top = st.top_line - st.display_offset as u64;
        let bottom = top + st.lines as u64;
        let span = s.query.len() as u64;
        let cols = st.cols;
        let mut push = |m: &Match, current: bool| {
            for line in m.line.max(top)..=m.end_line().min(bottom - 1) {
                let start = if line == m.line { m.col as usize } else { 0 };
                let end = if line == m.end_line() { m.end_col as usize } else { cols };
                out.push(SearchHit { row: (line - top) as usize, start, end: end.min(cols), current });
            }
        };
        let mut seen = false;
        let first = s.matches.partition_point(|m| m.line >= bottom);
        for m in s.matches.range(first..) {
            if m.line + span < top {
                break;
            }
            let current = s.current == Some(*m);
            seen |= current;
            push(m, current);
        }
        if !seen && let Some(c) = s.current.filter(|c| c.line < bottom && c.end_line() >= top) {
            push(&c, true);
        }
        out.sort_unstable_by_key(|h| (h.row, h.start));
    }

    /// Heap bytes the search holds (0 when closed).
    pub fn search_heap_bytes(&self) -> usize {
        self.s.search.as_deref().map_or(0, Search::heap_bytes)
    }

    /// Tests: a smaller window.
    #[cfg(test)]
    pub(crate) fn search_set_cap(&mut self, cap: usize) {
        if let Some(s) = self.s.search.as_deref_mut() {
            s.cap = cap;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::fold;

    /// (line, col, rows, end_col)
    type M = (u64, u16, u16, u16);

    fn m(x: &Match) -> M {
        (x.line, x.col, x.rows, x.end_col)
    }

    fn term(cols: usize, lines: usize, sb: usize, hot_rows: usize) -> Term {
        let mut t = Term::new(cols, lines, sb);
        t.s.scrollback.set_hot_rows(hot_rows);
        t
    }

    /// Runs the search to the end in long steps.
    fn finish(t: &mut Term) {
        for _ in 0..1000 {
            if !t.search_step(Duration::from_secs(10)).running {
                return;
            }
        }
        panic!("the search never ends");
    }

    fn search(t: &mut Term, q: &str) {
        t.search_start(q, false);
        finish(t);
    }

    /// The window's matches, oldest first, and the total.
    fn found(t: &Term) -> (Vec<M>, usize) {
        let s = t.s.search.as_deref().unwrap();
        (s.matches.iter().rev().map(m).collect(), s.total)
    }

    /// Every match by a naive search over the logical lines rebuilt row by
    /// row through `State::line` (which decodes cold pages): what the
    /// streamed, chunked scan must find.
    fn oracle(t: &mut Term, q: &str) -> Vec<M> {
        let q: Vec<char> = q.chars().map(fold).collect();
        let (first, last) = (t.s.sb_first_line(), t.s.top_line + t.s.lines as u64 - 1);
        let mut out = Vec::new();
        let mut text: Vec<(char, u64, u16, u16)> = Vec::new();
        for line in first..=last {
            let (cells, tables, wrapped) = t.s.line(line).unwrap();
            let wrapped = wrapped && line != last;
            let n = content_len(cells, wrapped);
            for (i, &c) in cells[..n].iter().enumerate() {
                if c.is_spacer() {
                    continue;
                }
                let w = 1 + c.is_wide() as u16;
                if c.is_grapheme() {
                    text.extend(tables.cluster(c).chars().map(|ch| (fold(ch), line, i as u16, w)));
                } else {
                    text.push((fold(text_of(c)), line, i as u16, w));
                }
            }
            if !wrapped {
                let mut i = 0;
                while !q.is_empty() && i + q.len() <= text.len() {
                    if text[i..i + q.len()].iter().map(|x| x.0).eq(q.iter().copied()) {
                        let (a, b) = (text[i], text[i + q.len() - 1]);
                        out.push((a.1, a.2, (b.1 - a.1) as u16, b.2 + b.3));
                        i += q.len();
                    } else {
                        i += 1;
                    }
                }
                text.clear();
            }
        }
        out
    }

    /// `n` log lines, every seventh with "Needle" somewhere.
    fn feed_lines(t: &mut Term, from: usize, n: usize) {
        for i in from..from + n {
            let pad = "x".repeat(i % 13);
            let s = if i % 7 == 0 {
                format!("{i:06} {pad}Needle in line\r\n")
            } else {
                format!("{i:06} {pad}nothing here\r\n")
            };
            t.advance(s.as_bytes());
        }
    }

    #[test]
    fn screen_hot_and_cold_scrollback() {
        let mut t = term(40, 10, 10_000, 64);
        feed_lines(&mut t, 0, 3000);
        let (pages, cold) = t.s.scrollback.page_counts();
        assert!(pages > 3 && cold > 1, "{pages} pages, {cold} cold");
        let heap = t.s.scrollback.heap_bytes();
        search(&mut t, "needle");
        let want = oracle(&mut t, "needle");
        assert_eq!(want.len(), 3000_usize.div_ceil(7));
        assert_eq!(found(&t), (want, 3000_usize.div_ceil(7)));
        // The newest is the current one.
        assert_eq!(t.search_status().unwrap().current, Some(1));
        let _ = heap;
    }

    #[test]
    fn the_scan_decodes_no_cold_page() {
        let mut t = term(40, 10, 10_000, 64);
        feed_lines(&mut t, 0, 3000);
        let heap = t.s.scrollback.heap_bytes();
        t.search_start("needle", false);
        finish(&mut t);
        assert_eq!(t.s.scrollback.heap_bytes(), heap);
    }

    #[test]
    fn across_a_page_boundary_and_soft_wraps() {
        // A 30k-char line is split across pages; "cab" spans every "abc".
        let mut t = term(50, 5, 10_000, 32);
        t.advance("abc".repeat(10_000).as_bytes());
        t.advance(b"\r\n");
        feed_lines(&mut t, 0, 500);
        search(&mut t, "cab");
        let want = oracle(&mut t, "cab");
        assert_eq!(want.len(), 9_999);
        assert!(want.iter().any(|w| w.2 == 1), "some match crosses a wrap");
        assert_eq!(found(&t).0, want);
    }

    #[test]
    fn soft_wraps_join_and_newlines_do_not() {
        let mut t = term(10, 4, 100, 64);
        t.advance(b"xxxxxxxxabcd\r\nxxab\r\ncd");
        search(&mut t, "abcd");
        assert_eq!(found(&t), (vec![(0, 8, 1, 2)], 1));
        // The same after the lines went to the scrollback.
        t.advance(b"\r\n\r\n\r\n\r\n\r\n");
        search(&mut t, "abcd");
        assert_eq!(found(&t), (vec![(0, 8, 1, 2)], 1));
        assert!(t.s.scrollback.len() >= 3);
    }

    #[test]
    fn case_folding() {
        let mut t = term(40, 4, 100, 64);
        t.advance("İstanbul ISTANBUL\r\nstraße STRASSE\r\nΣΊΣΥΦΟΣ σίσυφος\r\n".as_bytes());
        search(&mut t, "istanbul");
        assert_eq!(found(&t).1, 2);
        search(&mut t, "straße");
        assert_eq!(found(&t).0, [(1, 0, 0, 6)]);
        search(&mut t, "σ");
        // Σ and σ, not the final ς.
        assert_eq!(found(&t).1, 5);
        t.search_start("ISTANBUL", true);
        finish(&mut t);
        assert_eq!(found(&t).0, [(0, 9, 0, 17)]);
    }

    #[test]
    fn wide_chars_and_clusters() {
        let mut t = term(9, 4, 100, 64);
        // A wide char that does not fit the last column wraps (a pad).
        t.advance("日本語ab本語\r\ne\u{301}x e\u{301}\r\n".as_bytes());
        search(&mut t, "本語");
        assert_eq!(found(&t).0, oracle(&mut t, "本語"));
        assert_eq!(found(&t).0, [(0, 2, 0, 6), (1, 0, 0, 4)]);
        search(&mut t, "dx");
        assert_eq!(found(&t).1, 0);
        search(&mut t, "e\u{301}x");
        assert_eq!(found(&t).0, [(2, 0, 0, 2)]);
        search(&mut t, "\u{301}");
        assert_eq!(found(&t).1, 2);
        // The same once in cold pages.
        let mut t = term(9, 4, 10_000, 8);
        t.advance("日本語ab本語\r\ne\u{301}x\r\n".as_bytes());
        feed_lines(&mut t, 0, 1500);
        assert!(t.s.scrollback.page_counts().1 > 0);
        search(&mut t, "本語");
        assert_eq!(found(&t).0, oracle(&mut t, "本語"));
        assert_eq!(found(&t).1, 2);
        search(&mut t, "e\u{301}x");
        assert_eq!(found(&t).0, [(2, 0, 0, 2)]);
    }

    #[test]
    fn chunks_give_the_same_matches_as_one_pass() {
        let mut t = term(30, 8, 20_000, 128);
        feed_lines(&mut t, 0, 6000);
        search(&mut t, "needle");
        let whole = found(&t);
        t.search_start("needle", false);
        let mut steps = 0;
        while t.search_step(Duration::ZERO).running {
            steps += 1;
        }
        assert!(steps > 10, "{steps} steps");
        assert_eq!(found(&t), whole);
        assert_eq!(found(&t).0, oracle(&mut t, "needle"));
    }

    #[test]
    fn the_cap_and_the_count_past_it() {
        let mut t = term(30, 4, 1000, 64);
        feed_lines(&mut t, 0, 70);
        t.search_start("needle", false);
        t.search_set_cap(4);
        finish(&mut t);
        let all = oracle(&mut t, "needle");
        assert_eq!(all.len(), 10);
        let (window, total) = found(&t);
        assert_eq!((window.as_slice(), total), (&all[6..], 10));
        // Older through all ten (refilling past the window), then wrap.
        let mut seen = vec![m(&t.search_current().unwrap())];
        for _ in 0..10 {
            t.search_move(true);
            finish(&mut t);
            seen.push(m(&t.search_current().unwrap()));
            let st = t.search_status().unwrap();
            assert_eq!(st.total, 10);
            assert_eq!(st.current.map(|c| all[10 - c]), Some(*seen.last().unwrap()));
        }
        let mut want: Vec<M> = all.iter().rev().copied().collect();
        want.push(all[9]);
        assert_eq!(seen, want);
        // Newer from the newest wraps to the oldest, then on to newer.
        t.search_move(false);
        finish(&mut t);
        assert_eq!(m(&t.search_current().unwrap()), all[0]);
        t.search_move(false);
        finish(&mut t);
        assert_eq!(m(&t.search_current().unwrap()), all[1]);
        assert_eq!(t.search_status().unwrap().current, Some(9));
        // On newer, past the window's front.
        for want in &all[2..] {
            t.search_move(false);
            finish(&mut t);
            assert_eq!(m(&t.search_current().unwrap()), *want);
        }
    }

    #[test]
    fn eviction_during_a_search() {
        let mut t = term(30, 4, 500, 32);
        feed_lines(&mut t, 0, 700);
        t.search_start("needle", false);
        t.search_step(Duration::ZERO);
        t.search_step(Duration::ZERO);
        assert!(t.search_pending());
        feed_lines(&mut t, 700, 300);
        finish(&mut t);
        let want = oracle(&mut t, "needle");
        assert_eq!(found(&t), (want.clone(), want.len()));
        assert!(want[0].0 >= t.s.sb_first_line());
        // With a full window past the cap, the count is recounted.
        t.search_start("needle", false);
        t.search_set_cap(5);
        finish(&mut t);
        feed_lines(&mut t, 1000, 140);
        finish(&mut t);
        assert_eq!(found(&t).1, oracle(&mut t, "needle").len());
    }

    #[test]
    fn output_after_the_scan_is_found() {
        let mut t = term(30, 6, 1000, 64);
        feed_lines(&mut t, 0, 50);
        search(&mut t, "needle");
        let before = found(&t).1;
        assert!(!t.search_pending());
        // New lines, some scrolling the old screen into the scrollback.
        feed_lines(&mut t, 50, 30);
        assert!(t.search_pending());
        finish(&mut t);
        assert_eq!(found(&t).0, oracle(&mut t, "needle"));
        assert!(found(&t).1 > before);
        // A match erased on the screen goes away.
        t.advance(b"Needle");
        finish(&mut t);
        let with = found(&t).1;
        t.advance(b"\r\x1b[2K");
        finish(&mut t);
        assert_eq!(found(&t).1, with - 1);
        assert_eq!(found(&t).0, oracle(&mut t, "needle"));
    }

    #[test]
    fn a_resize_and_a_clear_restart_it() {
        let mut t = term(30, 6, 1000, 64);
        feed_lines(&mut t, 0, 100);
        search(&mut t, "needle in");
        t.resize(12, 6);
        assert!(t.search_pending());
        finish(&mut t);
        let want = oracle(&mut t, "needle in");
        assert!(want.iter().any(|w| w.2 > 0));
        assert_eq!(found(&t).0, want);
        t.advance(b"\x1b[3J");
        finish(&mut t);
        assert_eq!(found(&t).0, oracle(&mut t, "needle in"));
    }

    #[test]
    fn hits_in_the_view_and_the_scroll_to_the_current_match() {
        let mut t = term(10, 4, 100, 64);
        t.advance(b"ab\r\nxxxxxxxxabcd\r\nab\r\n");
        for _ in 0..20 {
            t.advance(b"zz\r\n");
        }
        t.search_start("abcd", false);
        finish(&mut t);
        // The view went to the match, in its middle third if it can.
        let cur = t.search_current().unwrap();
        assert_eq!(m(&cur), (1, 8, 1, 2));
        assert!(t.display_offset() > 0);
        let mut hits = Vec::new();
        t.search_hits(&mut hits);
        let row = (1 - t.view_top_line()) as usize;
        let want = [
            SearchHit { row, start: 8, end: 10, current: true },
            SearchHit { row: row + 1, start: 0, end: 2, current: true },
        ];
        assert_eq!(hits, want);
        t.search_close();
        assert_eq!(t.search_heap_bytes(), 0);
        t.search_hits(&mut hits);
        assert!(hits.is_empty());
    }
}
