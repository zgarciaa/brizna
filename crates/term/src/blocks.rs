//! Command blocks from OSC 133 semantic prompts.
//!
//! A shell integration marks four points of every command: `A` the prompt
//! starts, `B` the input starts (the prompt ends), `C` the command runs
//! (its output starts), `D` it finished, with its exit code. A `Block` keeps
//! where each mark happened and the command's exit code and timing; the
//! `BlockList` keeps them oldest first.
//!
//! Positions are *absolute lines* (as in the selection, see
//! `term/selection.rs`) plus a column, so a block follows its text into
//! the scrollback for free; the terminal renumbers them on resize
//! (`remap`) and drops the blocks whose lines were evicted (`drop_before`).
//!
//! The list stays sorted: the marks of a block never go back (a mark before
//! the previous one is moved up to it), and a prompt that starts above
//! existing blocks (the screen was cleared and the cursor went home, as
//! bash's Ctrl+L does) drops the blocks at or below it and cuts the one it
//! lands in.
//!
//! Marks out of order are tolerated: `A` while a command runs closes it
//! with an unknown exit; `A` again before `C` (a prompt redrawn) replaces
//! the open block; `B` or `C` without an open block opens one at the same
//! position; `C` without `B` takes `B = C`; `D` without `C` gives an empty
//! output; `D` without an open block is ignored.
//!
//! Memory: 48 bytes per block. The deque grows by an eighth at a time
//! instead of doubling (10k blocks would otherwise sit in room for 16k, past
//! the 64-byte budget) and shrinks when it drops below a quarter.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

/// An absolute line and a column. The column may equal the terminal's width:
/// the mark came after the last column, with a wrap pending.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LinePos {
    pub line: u64,
    pub col: u16,
}

impl LinePos {
    pub const fn new(line: u64, col: u16) -> Self {
        Self { line, col }
    }
}

/// The four OSC 133 marks, in the order a command goes through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mark {
    /// `A`: the prompt starts.
    Prompt = 0,
    /// `B`: the input starts.
    Input = 1,
    /// `C`: the command runs, its output starts.
    Output = 2,
    /// `D`: the command finished.
    End = 3,
}

const MARKS: [Mark; 4] = [Mark::Prompt, Mark::Input, Mark::Output, Mark::End];

/// A delta of a mark that has not happened yet.
const UNSET: u32 = u32::MAX;
/// Flag: the exit code is known.
const EXIT_KNOWN: u8 = 1;
/// Flag: `C` arrived, so `started` (and `duration_ms` once finished) hold.
const TIMED: u8 = 2;

/// One command: where its marks happened, its exit code and timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    /// Absolute line of the prompt (`A`).
    line: u64,
    /// Lines from the prompt to `B`, `C` and `D` (`UNSET` until they arrive).
    delta: [u32; 3],
    /// Columns of `A`, `B`, `C` and `D`.
    cols: [u16; 4],
    exit: i32,
    /// Milliseconds since the terminal was created, when `C` arrived.
    started: u32,
    duration_ms: u32,
    flags: u8,
}

const _: () = assert!(size_of::<Block>() == 48);

impl Block {
    fn new(prompt: LinePos) -> Self {
        Self {
            line: prompt.line,
            delta: [UNSET; 3],
            cols: [prompt.col, 0, 0, 0],
            exit: 0,
            started: 0,
            duration_ms: 0,
            flags: 0,
        }
    }

    /// Where mark `m` happened, if it did.
    pub fn pos(&self, m: Mark) -> Option<LinePos> {
        let i = m as usize;
        if i == 0 {
            return Some(LinePos::new(self.line, self.cols[0]));
        }
        let d = self.delta[i - 1];
        (d != UNSET).then(|| LinePos::new(self.line + d as u64, self.cols[i]))
    }

    /// Its first row: its prompt's line, or the next one when the prompt
    /// started after output on that line and moved itself to a new line
    /// (zsh's PROMPT_SP), so the output's last line stays with its block.
    pub fn first_row(&self) -> u64 {
        let a = self.prompt();
        match self.input() {
            Some(i) if a.col > 0 && i.line > a.line => a.line + 1,
            _ => a.line,
        }
    }

    pub fn prompt(&self) -> LinePos {
        LinePos::new(self.line, self.cols[0])
    }

    pub fn input(&self) -> Option<LinePos> {
        self.pos(Mark::Input)
    }

    pub fn output(&self) -> Option<LinePos> {
        self.pos(Mark::Output)
    }

    pub fn end(&self) -> Option<LinePos> {
        self.pos(Mark::End)
    }

    /// `D` arrived.
    pub fn is_finished(&self) -> bool {
        self.delta[2] != UNSET
    }

    /// The command ran (`C` arrived) and has not finished.
    pub fn is_running(&self) -> bool {
        self.delta[1] != UNSET && !self.is_finished()
    }

    /// The exit code `D` reported; `None` while running or if it gave none.
    pub fn exit(&self) -> Option<i32> {
        (self.flags & EXIT_KNOWN != 0).then_some(self.exit)
    }

    /// When the command ran, in milliseconds since the terminal was created.
    pub fn started_ms(&self) -> Option<u32> {
        (self.flags & TIMED != 0).then_some(self.started)
    }

    /// How long the command ran, from `C` to `D`.
    pub fn duration_ms(&self) -> Option<u32> {
        (self.flags & TIMED != 0 && self.is_finished()).then_some(self.duration_ms)
    }

    /// The last mark that happened.
    fn last(&self) -> LinePos {
        MARKS.iter().rev().find_map(|&m| self.pos(m)).unwrap_or(self.prompt())
    }

    /// Sets mark `m` (not `Prompt`) at `pos`, moved up to the previous mark
    /// if it is before it.
    fn set(&mut self, m: Mark, pos: LinePos) {
        let i = m as usize;
        debug_assert!(i > 0);
        let floor = MARKS[..i].iter().rev().find_map(|&p| self.pos(p)).unwrap_or(self.prompt());
        let pos = pos.max(floor);
        self.delta[i - 1] = (pos.line - self.line).min(UNSET as u64 - 1) as u32;
        self.cols[i] = pos.col;
    }

    /// Cuts the block at `pos` (a prompt that started inside it): marks
    /// past it move back to it, and it is finished there if it was not.
    fn cut(&mut self, pos: LinePos) {
        let pos = pos.max(self.prompt());
        for i in 1..MARKS.len() {
            if self.pos(MARKS[i]).is_some_and(|p| p > pos) {
                self.delta[i - 1] = (pos.line - self.line).min(UNSET as u64 - 1) as u32;
                self.cols[i] = pos.col;
            }
        }
        if !self.is_finished() {
            self.set(Mark::End, pos);
        }
    }
}

/// What changed in the blocks (or the working directory) since the UI last
/// asked: a set of flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockEvents(u8);

impl BlockEvents {
    /// A block was opened (or an open one replaced by a redrawn prompt).
    pub const OPENED: Self = Self(1);
    /// A block finished.
    pub const FINISHED: Self = Self(2);
    /// Blocks were dropped (evicted, cleared or cut by a prompt above them).
    pub const DROPPED: Self = Self(4);
    /// The working directory changed.
    pub const CWD: Self = Self(8);

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// The rows a finished block's card covers, in absolute lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardRows {
    /// Its first row: the prompt's line (`Block::first_row`).
    pub first: u64,
    /// The header's last row: `B`'s line (the input line).
    pub header_last: u64,
    /// Its last row.
    pub last: u64,
}

/// The blocks of a terminal's primary screen and scrollback, oldest first.
#[derive(Debug, Default)]
pub struct BlockList {
    blocks: VecDeque<Block>,
    events: BlockEvents,
    /// The first rows of the blocks before the newest that get no padding
    /// (`padded_card`; normally none), oldest first: worked out on demand,
    /// as the view asks every frame, and again after any change
    /// (`unpadded_ok`).
    unpadded: RefCell<Vec<u64>>,
    unpadded_ok: Cell<bool>,
}

impl BlockList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    pub fn get(&self, i: usize) -> Option<&Block> {
        self.blocks.get(i)
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Block> + ExactSizeIterator {
        self.blocks.iter()
    }

    /// Every mark that happened, oldest block first and in mark order: the
    /// order `remap` visits them in.
    pub fn positions(&self) -> impl Iterator<Item = LinePos> + '_ {
        self.blocks.iter().flat_map(|b| MARKS.iter().filter_map(|&m| b.pos(m)))
    }

    /// The index of the first block whose first row (`Block::first_row`)
    /// is not before `line`.
    pub fn first_from(&self, line: u64) -> usize {
        self.blocks.partition_point(|b| b.first_row() < line)
    }

    /// The rows block `i`'s card covers, if it finished: from its first row
    /// to the line before its `D` when `D` is at a line's start (it
    /// belongs to the next line), never past the row before the next
    /// block's.
    pub fn card_rows(&self, i: usize) -> Option<CardRows> {
        let b = self.blocks.get(i)?;
        let end = b.end()?;
        let first = b.first_row();
        let mut last = if end.col == 0 && end.line > first { end.line - 1 } else { end.line };
        if let Some(next) = self.blocks.get(i + 1).map(Block::first_row).filter(|&n| n > first) {
            last = last.min(next - 1);
        }
        let last = last.max(first);
        let header_last = b.input().unwrap_or(b.prompt()).line.clamp(first, last);
        Some(CardRows { first, header_last, last })
    }

    /// Block `i`'s card if it gets padding: a card is the one of the lines
    /// from its first row to the next block's, so a block another one
    /// starts on the same row as has none.
    fn padded_card(&self, i: usize) -> Option<CardRows> {
        let row = self.blocks.get(i)?.first_row();
        if self.blocks.get(i + 1).is_some_and(|b| b.first_row() <= row) {
            return None;
        }
        self.card_rows(i)
    }

    /// Padding below and above `line`: whether it is the last row, the
    /// first, of the card of the lines it is in (`padded_card`).
    pub fn pads_at(&self, line: u64) -> (bool, bool) {
        let c = self.first_from(line + 1).checked_sub(1).and_then(|i| self.card_rows(i));
        (c.is_some_and(|c| c.last == line), c.is_some_and(|c| c.first == line))
    }

    /// How many padding rows' sides lines `lo..hi` have: one for a card's
    /// first row, one for its last (both for a card of one row). The cards
    /// between the two blocks around the range have both, so only those
    /// two are visited: a few binary searches, however long the range.
    pub fn pad_sides(&self, lo: u64, hi: u64) -> usize {
        if lo >= hi {
            return 0;
        }
        let (start, end) = (self.first_from(lo), self.first_from(hi));
        let sides = |i: usize| {
            self.padded_card(i)
                .map_or(0, |c| usize::from((lo..hi).contains(&c.first)) + usize::from((lo..hi).contains(&c.last)))
        };
        // The block before `lo`'s row, and the last one before `hi`'s.
        let mut n = start.checked_sub(1).map_or(0, sides);
        if end > start {
            n += sides(end - 1);
        }
        if end > start + 1 {
            // Those between, from `start` to `end - 2`: by their rows, from
            // `lo` to the last one's (whose own entry, if any, is not
            // theirs).
            let last = self.blocks[end - 1].first_row();
            let mut unpadded = self.unpadded_in(lo, last);
            if end < self.len() && self.padded_card(end - 1).is_none() {
                unpadded -= 1;
            }
            n += 2 * (end - 1 - start - unpadded);
        }
        n
    }

    /// How many blocks before the newest whose first rows are in
    /// `lo..=hi` get no padding.
    fn unpadded_in(&self, lo: u64, hi: u64) -> usize {
        if !self.unpadded_ok.get() {
            let mut rows = self.unpadded.borrow_mut();
            rows.clear();
            let older = 0..self.len().saturating_sub(1);
            rows.extend(older.filter(|&i| self.padded_card(i).is_none()).map(|i| self.blocks[i].first_row()));
            self.unpadded_ok.set(true);
        }
        let rows = self.unpadded.borrow();
        rows.partition_point(|&r| r <= hi) - rows.partition_point(|&r| r < lo)
    }

    /// The newest block, if it has not finished.
    pub fn open(&self) -> Option<&Block> {
        self.blocks.back().filter(|b| !b.is_finished())
    }

    /// The open block, if its command has not run yet (the shell is at its
    /// prompt).
    pub fn at_prompt(&self) -> Option<&Block> {
        self.open().filter(|b| b.output().is_none())
    }

    /// Heap bytes held (the deque's capacity).
    pub fn heap_bytes(&self) -> usize {
        self.blocks.capacity() * size_of::<Block>()
    }

    /// What changed since the last call.
    pub fn take_events(&mut self) -> BlockEvents {
        std::mem::take(&mut self.events)
    }

    pub fn add_events(&mut self, e: BlockEvents) {
        self.events.insert(e);
    }

    /// `A` at `pos`.
    pub fn prompt(&mut self, pos: LinePos) {
        self.unpadded_ok.set(false);
        match self.blocks.back_mut() {
            // A prompt redrawn before the command ran: start over.
            Some(b) if !b.is_finished() && b.output().is_none() => {
                self.blocks.pop_back();
            }
            Some(b) if !b.is_finished() => {
                b.set(Mark::End, pos);
                self.events.insert(BlockEvents::FINISHED);
            }
            _ => {}
        }
        // Blocks at or below a prompt that started above them are gone.
        let before = self.blocks.len();
        while self.blocks.back().is_some_and(|b| b.prompt() >= pos) {
            self.blocks.pop_back();
        }
        let mut cut = self.blocks.len() < before;
        if let Some(b) = self.blocks.back_mut()
            && b.last() > pos
        {
            b.cut(pos);
            cut = true;
        }
        if cut {
            self.events.insert(BlockEvents::DROPPED);
            self.shrink();
        }
        self.push(Block::new(pos));
        self.events.insert(BlockEvents::OPENED);
    }

    /// `B` at `pos`.
    pub fn input(&mut self, pos: LinePos) {
        self.unpadded_ok.set(false);
        if self.at_prompt().is_none() {
            if self.open().is_some() {
                // The command already runs.
                return;
            }
            self.prompt(pos);
        }
        if let Some(b) = self.blocks.back_mut() {
            b.set(Mark::Input, pos);
        }
    }

    /// `C` at `pos`, `now` in milliseconds since the terminal was created.
    pub fn output(&mut self, pos: LinePos, now: u32) {
        self.unpadded_ok.set(false);
        if self.at_prompt().is_none() {
            if self.open().is_some() {
                return;
            }
            self.prompt(pos);
        }
        let Some(b) = self.blocks.back_mut() else { return };
        if b.input().is_none() {
            b.set(Mark::Input, pos);
        }
        b.set(Mark::Output, pos);
        b.started = now;
        b.flags |= TIMED;
    }

    /// `D` at `pos` with its exit code, if it gave one.
    pub fn end(&mut self, pos: LinePos, exit: Option<i32>, now: u32) {
        self.unpadded_ok.set(false);
        let Some(b) = self.blocks.back_mut().filter(|b| !b.is_finished()) else { return };
        if b.input().is_none() {
            b.set(Mark::Input, pos);
        }
        if b.output().is_none() {
            b.set(Mark::Output, pos);
        }
        b.set(Mark::End, pos);
        if let Some(code) = exit {
            b.exit = code;
            b.flags |= EXIT_KNOWN;
        }
        if b.flags & TIMED != 0 {
            b.duration_ms = now.wrapping_sub(b.started);
        }
        self.events.insert(BlockEvents::FINISHED);
    }

    /// Drops the oldest blocks that finished above `first_line` (their lines
    /// were evicted). An open block stays, wherever it started.
    pub fn drop_before(&mut self, first_line: u64) {
        self.unpadded_ok.set(false);
        let before = self.blocks.len();
        while self.blocks.front().and_then(Block::end).is_some_and(|e| e.line < first_line) {
            self.blocks.pop_front();
        }
        if self.blocks.len() < before {
            self.events.insert(BlockEvents::DROPPED);
            self.shrink();
        }
    }

    /// Drops every block and gives the memory back (ED 3, RIS).
    pub fn clear(&mut self) {
        self.unpadded_ok.set(false);
        if !self.blocks.is_empty() {
            self.events.insert(BlockEvents::DROPPED);
        }
        self.blocks = VecDeque::new();
    }

    /// Renumbers every position through `f`, called once per mark that
    /// happened, oldest block first and in mark order (so in line order).
    /// `None` means the line was evicted: such marks move to the block's
    /// first live mark after them, and a block with none left is dropped.
    pub fn remap(&mut self, mut f: impl FnMut(LinePos) -> Option<LinePos>) {
        self.unpadded_ok.set(false);
        let before = self.blocks.len();
        self.blocks.retain_mut(|b| {
            let mut new = [None; 4];
            for (i, &m) in MARKS.iter().enumerate() {
                if let Some(p) = b.pos(m) {
                    new[i] = Some(f(p));
                }
            }
            let Some(first) = new.iter().flatten().flatten().next().copied() else {
                return false;
            };
            let mut nb = Block { line: first.line, delta: [UNSET; 3], cols: [first.col, 0, 0, 0], ..*b };
            if let Some(Some(p)) = new[0] {
                nb.line = p.line;
                nb.cols[0] = p.col;
            }
            for (i, &m) in MARKS.iter().enumerate().skip(1) {
                if let Some(p) = new[i] {
                    nb.set(m, p.unwrap_or(first));
                }
            }
            *b = nb;
            true
        });
        if self.blocks.len() < before {
            self.events.insert(BlockEvents::DROPPED);
            self.shrink();
        }
    }

    fn push(&mut self, b: Block) {
        self.unpadded_ok.set(false);
        if self.blocks.len() == self.blocks.capacity() {
            self.blocks.reserve_exact((self.blocks.capacity() / 8).max(16));
        }
        self.blocks.push_back(b);
    }

    fn shrink(&mut self) {
        let (len, cap) = (self.blocks.len(), self.blocks.capacity());
        if cap > 64 && len < cap / 4 {
            self.blocks.shrink_to(len * 2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: u64, col: u16) -> LinePos {
        LinePos::new(line, col)
    }

    /// A whole command: prompt at `line`, input after a 4-column prompt,
    /// output on the next line, finished `lines` lines later.
    fn command(l: &mut BlockList, line: u64, lines: u64, exit: Option<i32>) {
        l.prompt(p(line, 0));
        l.input(p(line, 4));
        l.output(p(line + 1, 0), 100);
        l.end(p(line + 1 + lines, 0), exit, 150);
    }

    #[test]
    fn a_block_is_48_bytes() {
        assert_eq!(size_of::<Block>(), 48);
    }

    #[test]
    fn marks_in_order_make_a_block() {
        let mut l = BlockList::new();
        l.prompt(p(10, 0));
        assert_eq!(l.take_events(), BlockEvents::OPENED);
        let b = *l.at_prompt().expect("at the prompt");
        assert_eq!((b.prompt(), b.input(), b.output(), b.end()), (p(10, 0), None, None, None));
        l.input(p(10, 4));
        assert_eq!(l.at_prompt().and_then(Block::input), Some(p(10, 4)));
        l.output(p(11, 0), 1000);
        assert!(l.at_prompt().is_none());
        assert!(l.open().is_some_and(Block::is_running));
        assert_eq!(l.open().and_then(Block::started_ms), Some(1000));
        assert_eq!(l.open().and_then(Block::duration_ms), None);
        l.end(p(20, 0), Some(1), 1250);
        assert_eq!(l.take_events(), BlockEvents::FINISHED);
        assert!(l.open().is_none());
        let b = l.get(0).unwrap();
        assert_eq!((b.input(), b.output(), b.end()), (Some(p(10, 4)), Some(p(11, 0)), Some(p(20, 0))));
        assert_eq!((b.exit(), b.duration_ms()), (Some(1), Some(1250 - 1000)));
        assert!(b.is_finished() && !b.is_running());
    }

    #[test]
    fn missing_exit_code_is_unknown_not_zero() {
        let mut l = BlockList::new();
        command(&mut l, 0, 2, None);
        command(&mut l, 4, 2, Some(0));
        assert_eq!(l.get(0).unwrap().exit(), None);
        assert_eq!(l.get(1).unwrap().exit(), Some(0));
    }

    #[test]
    fn prompt_while_running_closes_with_unknown_exit() {
        let mut l = BlockList::new();
        l.prompt(p(0, 0));
        l.output(p(1, 0), 0);
        l.prompt(p(5, 0));
        assert_eq!(l.len(), 2);
        let b = l.get(0).unwrap();
        assert_eq!((b.end(), b.exit()), (Some(p(5, 0)), None));
        assert!(l.at_prompt().is_some());
        assert_eq!(l.take_events(), BlockEvents(BlockEvents::OPENED.0 | BlockEvents::FINISHED.0));
    }

    #[test]
    fn prompt_redrawn_replaces_the_open_block() {
        let mut l = BlockList::new();
        command(&mut l, 0, 1, Some(0));
        l.prompt(p(3, 0));
        l.input(p(3, 4));
        // PSReadLine redraws the prompt on resize, a row lower.
        l.prompt(p(4, 0));
        assert_eq!(l.len(), 2);
        let b = l.at_prompt().unwrap();
        assert_eq!((b.prompt(), b.input()), (p(4, 0), None));
        // And at the same place.
        l.prompt(p(4, 0));
        assert_eq!(l.len(), 2);
    }

    #[test]
    fn input_and_output_without_prompt_open_a_block() {
        let mut l = BlockList::new();
        l.input(p(2, 3));
        let b = *l.at_prompt().unwrap();
        assert_eq!((b.prompt(), b.input()), (p(2, 3), Some(p(2, 3))));
        l.end(p(3, 0), Some(0), 0);
        // C alone: B takes the same place.
        l.output(p(5, 0), 0);
        let b = *l.open().unwrap();
        assert_eq!((b.prompt(), b.input(), b.output()), (p(5, 0), Some(p(5, 0)), Some(p(5, 0))));
    }

    #[test]
    fn output_without_input_takes_it_and_end_without_output_is_empty() {
        let mut l = BlockList::new();
        l.prompt(p(0, 0));
        l.output(p(1, 0), 7);
        assert_eq!(l.open().unwrap().input(), Some(p(1, 0)));
        l.end(p(2, 0), Some(0), 9);
        l.prompt(p(2, 0));
        l.input(p(2, 4));
        l.end(p(3, 0), Some(2), 9);
        let b = l.get(1).unwrap();
        assert_eq!((b.output(), b.end(), b.exit()), (Some(p(3, 0)), Some(p(3, 0)), Some(2)));
        // No C, no timing.
        assert_eq!((b.started_ms(), b.duration_ms()), (None, None));
    }

    #[test]
    fn stray_marks_are_ignored() {
        let mut l = BlockList::new();
        // D with nothing open.
        l.end(p(0, 0), Some(0), 0);
        assert!(l.is_empty());
        command(&mut l, 0, 1, Some(0));
        l.end(p(5, 0), Some(1), 0);
        assert_eq!(l.get(0).unwrap().exit(), Some(0));
        // B and C again while the command runs.
        l.prompt(p(6, 0));
        l.output(p(7, 0), 0);
        l.input(p(8, 0));
        l.output(p(9, 0), 0);
        assert_eq!(l.open().unwrap().input(), Some(p(7, 0)));
        assert_eq!(l.open().unwrap().output(), Some(p(7, 0)));
    }

    #[test]
    fn marks_never_go_back() {
        let mut l = BlockList::new();
        l.prompt(p(5, 10));
        l.input(p(4, 0));
        assert_eq!(l.open().unwrap().input(), Some(p(5, 10)));
        l.output(p(6, 0), 0);
        l.end(p(5, 20), None, 0);
        assert_eq!(l.get(0).unwrap().end(), Some(p(6, 0)));
    }

    #[test]
    fn prompt_above_blocks_drops_and_cuts_them() {
        let mut l = BlockList::new();
        command(&mut l, 0, 5, Some(0)); // lines 0..=6
        command(&mut l, 6, 2, Some(0)); // lines 6..=9
        command(&mut l, 9, 2, Some(0)); // lines 9..=12
        l.take_events();
        // The screen was cleared and the prompt drawn at line 4.
        l.prompt(p(4, 0));
        assert_eq!(l.len(), 2);
        let b = l.get(0).unwrap();
        assert_eq!((b.output(), b.end(), b.exit()), (Some(p(1, 0)), Some(p(4, 0)), Some(0)));
        assert!(l.take_events().contains(BlockEvents::DROPPED));
        // A prompt cutting a running block finishes it there.
        l.output(p(5, 0), 0);
        l.prompt(p(4, 2));
        assert_eq!(l.len(), 3);
        let b = l.get(1).unwrap();
        assert_eq!((b.output(), b.end(), b.exit()), (Some(p(4, 2)), Some(p(4, 2)), None));
        assert!(l.at_prompt().is_some());
    }

    #[test]
    fn positions_stay_sorted() {
        let mut l = BlockList::new();
        for i in 0..50 {
            command(&mut l, i * 3, 1, Some(0));
        }
        l.prompt(p(70, 0));
        let all: Vec<LinePos> = l.iter().flat_map(|b| MARKS.iter().filter_map(|&m| b.pos(m))).collect();
        assert!(all.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn eviction_drops_finished_blocks_above_the_first_line() {
        let mut l = BlockList::new();
        command(&mut l, 0, 2, Some(0)); // ends at 3
        command(&mut l, 3, 2, Some(0)); // ends at 6
        l.prompt(p(6, 0));
        l.output(p(7, 0), 0);
        l.take_events();
        l.drop_before(3);
        assert_eq!(l.len(), 3);
        assert!(l.take_events().is_empty());
        l.drop_before(4);
        assert_eq!(l.len(), 2);
        assert_eq!(l.take_events(), BlockEvents::DROPPED);
        // The running block stays even once its prompt is gone.
        l.drop_before(1000);
        assert_eq!(l.len(), 1);
    }

    #[test]
    fn grows_by_an_eighth_and_shrinks_below_a_quarter() {
        let mut l = BlockList::new();
        for i in 0..10_000 {
            command(&mut l, i * 10, 8, Some(0));
        }
        let per_block = l.heap_bytes() as f64 / l.len() as f64;
        assert!(per_block <= 48.0 * 1.13, "{per_block} B per block");
        l.drop_before(9_000 * 10);
        assert!(l.heap_bytes() <= 2 * l.len() * size_of::<Block>(), "{} B for {} blocks", l.heap_bytes(), l.len());
        l.clear();
        assert_eq!((l.len(), l.heap_bytes()), (0, 0));
        assert!(l.take_events().contains(BlockEvents::DROPPED));
        // Clearing nothing is no event.
        l.clear();
        assert!(l.take_events().is_empty());
    }

    #[test]
    fn remap_renumbers_and_keeps_exit_and_timing() {
        let mut l = BlockList::new();
        command(&mut l, 10, 2, Some(3));
        l.prompt(p(14, 0));
        l.input(p(14, 7));
        let mut seen = Vec::new();
        // Twice as many rows, columns halved (a narrower window).
        l.remap(|q| {
            seen.push(q);
            Some(p(q.line * 2, q.col / 2))
        });
        assert_eq!(seen, [p(10, 0), p(10, 4), p(11, 0), p(13, 0), p(14, 0), p(14, 7)]);
        let b = l.get(0).unwrap();
        assert_eq!(
            (b.prompt(), b.input(), b.output(), b.end()),
            (p(20, 0), Some(p(20, 2)), Some(p(22, 0)), Some(p(26, 0)))
        );
        assert_eq!((b.exit(), b.started_ms(), b.duration_ms()), (Some(3), Some(100), Some(50)));
        let b = l.get(1).unwrap();
        assert_eq!((b.prompt(), b.input(), b.end()), (p(28, 0), Some(p(28, 3)), None));
    }

    #[test]
    fn remap_moves_evicted_marks_to_the_first_live_one() {
        let mut l = BlockList::new();
        command(&mut l, 0, 1, Some(0)); // 0, 0, 1, 2
        command(&mut l, 2, 4, Some(0)); // 2, 2, 3, 7
        l.take_events();
        // Lines below 3 were evicted.
        l.remap(|q| (q.line >= 3).then_some(q));
        assert_eq!(l.len(), 1);
        let b = l.get(0).unwrap();
        assert_eq!(
            (b.prompt(), b.input(), b.output(), b.end()),
            (p(3, 0), Some(p(3, 0)), Some(p(3, 0)), Some(p(7, 0)))
        );
        assert_eq!(l.take_events(), BlockEvents::DROPPED);
    }
}
