//! OSC 133 semantic prompts: the marks a shell integration emits around
//! every command, kept as a `BlockList` (see `blocks.rs`).
//!
//! `OSC 133 ; A` prompt start, `; B` input start, `; C` output start,
//! `; D [; <exit>]` command finished (FinalTerm / iTerm2 / VS Code
//! semantics; xterm has none). Extra `key=value` parameters (`aid=`, `k=`,
//! `cl=`) are accepted and ignored; the exit code is the first parameter
//! after `D` that is a number, and a missing one is unknown, not 0. Exit
//! codes past `i32` (a Windows NTSTATUS such as `3221225477`) wrap into it.
//!
//! A mark is taken at the cursor, in absolute lines (see `selection.rs`);
//! a pending wrap puts it at column `cols`. Marks on the alternate screen
//! are ignored: it has no blocks. ED 3 and RIS clear the list; rows
//! evicted from the scrollback drop the blocks that ended in them.

use super::{State, Term};
use crate::blocks::{BlockEvents, BlockList, LinePos};
use crate::cell::{Cell, trimmed_len};
use crate::reflow::Spot;
use crate::tables::Tables;

/// Where the prompt the shell is waiting at starts, and where its input
/// starts once `B` arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptInfo {
    pub prompt: LinePos,
    pub input: Option<LinePos>,
}

impl Term {
    /// The command blocks of the primary screen and the scrollback.
    pub fn blocks(&self) -> &BlockList {
        &self.s.blocks
    }

    /// The prompt the shell is waiting at: an open block whose command has
    /// not run yet. `None` on the alternate screen.
    pub fn at_prompt(&self) -> Option<PromptInfo> {
        if self.s.alt {
            return None;
        }
        self.s.blocks.at_prompt().map(|b| PromptInfo { prompt: b.prompt(), input: b.input() })
    }

    /// Whether the shell's own line at its prompt has text: something not
    /// blank between `B` and the cursor (keys typed before the prompt came,
    /// which the shell echoes once it reads them). Text after the cursor
    /// (PSReadLine's prediction, a right prompt) does not count.
    pub fn shell_line_has_text(&self) -> bool {
        let Some(b) = self.at_prompt().and_then(|p| p.input) else { return false };
        let end = self.s.cursor_pos();
        (b.line..=end.line).any(|line| {
            let Some((cells, _)) = self.screen_line(line) else { return false };
            let from = if line == b.line { b.col as usize } else { 0 };
            let to = if line == end.line { end.col as usize } else { cells.len() }.min(cells.len());
            from < to && trimmed_len(&cells[from..to]) > 0
        })
    }

    /// What changed in the blocks since the last call (for the UI's
    /// damage).
    pub fn take_block_event(&mut self) -> BlockEvents {
        self.s.blocks.take_events()
    }

    /// Prompts started (`OSC 133 ; A` on the primary screen) since the
    /// terminal was created: tells a new prompt from the same one, also one
    /// redrawn at the same position. Never goes back (ED 3 and RIS keep it).
    pub fn prompt_count(&self) -> u64 {
        self.s.prompts
    }

    /// The view row showing absolute line `line` of the primary screen or
    /// the scrollback, if it is in view. `None` on the alternate screen.
    pub fn view_row(&self, line: u64) -> Option<usize> {
        if self.s.alt {
            return None;
        }
        self.s.view_row_in(line)
    }

    /// The cells of absolute line `line` if it is a row of the primary
    /// screen (not the scrollback), with the tables that resolve them.
    /// `None` on the alternate screen.
    pub fn screen_line(&self, line: u64) -> Option<(&[Cell], Tables<'_>)> {
        let s = &self.s;
        if s.alt {
            return None;
        }
        let r = line.checked_sub(s.top_line).map(|r| r as usize).filter(|&r| r < s.lines)?;
        Some((&s.screens[0].rows[r].cells, Tables::new(&s.styles, &s.graphemes, &s.links)))
    }
}

impl State {
    /// The cursor as a block position.
    fn cursor_pos(&self) -> LinePos {
        let col = self.cursor.col + self.cursor.pending_wrap as usize;
        LinePos::new(self.top_line + self.cursor.row as u64, col.min(u16::MAX as usize) as u16)
    }

    /// Milliseconds since the terminal was created.
    fn now_ms(&self) -> u32 {
        #[cfg(test)]
        if let Some(ms) = self.fake_ms {
            return ms;
        }
        self.epoch.elapsed().as_millis().min(u32::MAX as u128) as u32
    }

    /// `OSC 133 ; <kind> [; <params>]`; `params` starts at the kind.
    pub(super) fn osc_133(&mut self, params: &[&[u8]]) {
        if self.alt {
            return;
        }
        let pos = self.cursor_pos();
        match params[0] {
            b"A" => {
                self.prompts += 1;
                self.blocks.prompt(pos);
            }
            b"B" => self.blocks.input(pos),
            b"C" => {
                let now = self.now_ms();
                self.blocks.output(pos, now);
            }
            b"D" => {
                // The command is over: kitty keyboard flags it left behind
                // (it died without popping them) would leave the shell's
                // keys encoded, Ctrl+C no longer ^C.
                self.kitty[0] = Default::default();
                let exit = params[1..].iter().find_map(|p| std::str::from_utf8(p).ok()?.parse::<i64>().ok());
                let now = self.now_ms();
                let open = self.blocks.open().is_some();
                self.blocks.end(pos, exit.map(|e| e as i32), now);
                if open {
                    self.command_finished();
                }
                // The prompt row heads the block's card (milestone 5).
                if let Some(prompt) = self.blocks.iter().next_back().map(|b| b.prompt())
                    && let Some(row) = prompt.line.checked_sub(self.top_line)
                {
                    self.screens[0].mark(row as usize);
                }
            }
            // P (prompt kind), L (fresh line) and anything else: ignored.
            _ => return,
        }
        let row = self.cursor.row;
        self.scr().mark(row);
    }

    /// The blocks' marks as spots for a resize to follow (`Term::resize`),
    /// in the order `BlockList::remap` visits them.
    pub(super) fn block_spots(&mut self) -> Vec<Spot> {
        let mut spots = std::mem::take(&mut self.spots);
        spots.clear();
        let (top, first) = (self.top_line, self.top_line - self.scrollback.len() as u64);
        let last_row = self.screens[0].lines() - 1;
        spots.extend(self.blocks.positions().map(|p| {
            let col = p.col as usize;
            if p.line < first {
                Spot::Gone
            } else if p.line < top {
                Spot::Scrollback((p.line - first) as usize, col)
            } else {
                Spot::Screen(((p.line - top) as usize).min(last_row), col)
            }
        }));
        spots
    }

    /// Puts the followed marks back as absolute lines, once the resize laid
    /// everything out: `overflow` rows left the top of the screen for the
    /// scrollback, which then evicted `evicted` rows.
    pub(super) fn place_blocks(&mut self, mut spots: Vec<Spot>, overflow: usize, evicted: usize) {
        if !spots.is_empty() {
            let (top, first) = (self.top_line, self.top_line - self.scrollback.len() as u64);
            let mut it = spots.iter();
            self.blocks.remap(|_| {
                let (line, col) = match *it.next()? {
                    Spot::Scrollback(row, col) => (first + row.checked_sub(evicted)? as u64, col),
                    Spot::Screen(row, col) => ((top + row as u64).checked_sub(overflow as u64)?, col),
                    _ => return None,
                };
                (line >= first).then(|| LinePos::new(line, col.min(u16::MAX as usize) as u16))
            });
        }
        spots.clear();
        self.spots = spots;
    }

    /// Drops the blocks that ended in rows the scrollback evicted.
    pub(super) fn check_blocks(&mut self) {
        if !self.blocks.is_empty() {
            self.blocks.drop_before(self.top_line - self.scrollback.len() as u64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::Block;

    const A: &[u8] = b"\x1b]133;A\x07";
    const B: &[u8] = b"\x1b]133;B\x07";
    const C: &[u8] = b"\x1b]133;C\x07";

    fn p(line: u64, col: u16) -> LinePos {
        LinePos::new(line, col)
    }

    /// Text of `pos`'s line from its column on, trimmed.
    fn text_at(t: &mut Term, pos: LinePos) -> String {
        let Some((cells, tables, _)) = t.s.line(pos.line) else { return String::new() };
        let mut s = String::new();
        cells.iter().skip(pos.col as usize).for_each(|&c| tables.push_text(c, &mut s));
        s.trim_end().to_string()
    }

    /// View rows that changed, then clears the damage.
    fn dirty(t: &mut Term) -> Vec<usize> {
        let mut v = Vec::new();
        t.for_each_dirty_row(|i, _, _| v.push(i));
        t.clear_damage();
        v
    }

    /// A whole command as a shell integration prints it: prompt, input,
    /// `lines` output lines, then `D;<exit>`.
    fn command(t: &mut Term, cmd: &str, lines: usize, exit: &str) {
        t.advance(A);
        t.advance(b"PS> ");
        t.advance(B);
        t.advance(format!("{cmd}\r\n").as_bytes());
        t.advance(C);
        for i in 0..lines {
            t.advance(format!("{cmd}.{i}\r\n").as_bytes());
        }
        t.advance(format!("\x1b]133;{exit}\x07").as_bytes());
    }

    fn only(t: &Term) -> Block {
        assert_eq!(t.blocks().len(), 1);
        *t.blocks().get(0).unwrap()
    }

    #[test]
    fn marks_make_a_block() {
        let mut t = Term::new(20, 5, 100);
        t.advance(A);
        t.advance(b"PS> ");
        assert_eq!(t.at_prompt(), Some(PromptInfo { prompt: p(0, 0), input: None }));
        t.advance(B);
        assert_eq!(t.at_prompt(), Some(PromptInfo { prompt: p(0, 0), input: Some(p(0, 4)) }));
        t.advance(b"echo hi\r\n");
        t.advance(C);
        assert_eq!(t.at_prompt(), None);
        assert!(t.blocks().open().is_some_and(Block::is_running));
        t.advance(b"hi\r\n\x1b]133;D;0\x07");
        let b = only(&t);
        assert_eq!(
            (b.prompt(), b.input(), b.output(), b.end()),
            (p(0, 0), Some(p(0, 4)), Some(p(1, 0)), Some(p(2, 0)))
        );
        assert_eq!(b.exit(), Some(0));
        assert_eq!(text_at(&mut t, b.prompt()), "PS> echo hi");
        assert_eq!(text_at(&mut t, b.input().unwrap()), "echo hi");
        assert_eq!(text_at(&mut t, b.output().unwrap()), "hi");
    }

    #[test]
    fn prompt_count_and_the_live_prompt_line() {
        let mut t = Term::new(10, 3, 100);
        assert_eq!(t.prompt_count(), 0);
        t.advance(A);
        t.advance(b"PS> ");
        t.advance(B);
        assert_eq!(t.prompt_count(), 1);
        // Redrawn at the same place: the same position, a new prompt.
        t.advance(b"\r");
        t.advance(A);
        t.advance(b"PS> ");
        t.advance(B);
        assert_eq!((t.prompt_count(), t.blocks().len()), (2, 1));
        let (cells, tables) = t.screen_line(0).unwrap();
        let mut s = String::new();
        cells.iter().for_each(|&c| tables.push_text(c, &mut s));
        assert_eq!(s.trim_end(), "PS>");
        // Scrolled into the scrollback: off the screen, still in view
        // through the display offset.
        t.advance(b"\r\n1\r\n2\r\n3");
        assert_eq!(t.screen_line(0).map(|(c, _)| c.len()), None);
        assert_eq!((t.view_row(0), t.view_row(1), t.view_row(3)), (None, Some(0), Some(2)));
        t.scroll_display(1);
        assert_eq!((t.view_row(0), t.view_row(3)), (Some(0), None));
        // The alternate screen has no prompt lines; ED 3 and RIS keep the
        // count.
        t.advance(b"\x1b[?1049h");
        assert_eq!((t.view_row(1), t.screen_line(1).map(|(c, _)| c.len())), (None, None));
        t.advance(A);
        assert_eq!(t.prompt_count(), 2);
        t.advance(b"\x1b[?1049l\x1b[3J\x1bc");
        assert_eq!(t.prompt_count(), 2);
    }

    #[test]
    fn text_in_the_shell_line() {
        let mut t = Term::new(10, 4, 100);
        // Typed before the prompt: not the prompt's line.
        t.advance(b"ab\r\n");
        assert!(!t.shell_line_has_text());
        t.advance(A);
        t.advance(b"PS> ");
        assert!(!t.shell_line_has_text());
        t.advance(B);
        assert!(!t.shell_line_has_text());
        // A prediction after the cursor and blanks are not text.
        t.advance(b"\x1b7dir\x1b8");
        assert!(!t.shell_line_has_text());
        t.advance(b"\x1b[K  ");
        assert!(!t.shell_line_has_text());
        t.advance(b"\x08\x08c");
        assert!(t.shell_line_has_text());
        t.advance(b"\x08 \x08");
        assert!(!t.shell_line_has_text());
        // Up to the last column (a pending wrap), and wrapped.
        t.advance(b"     x");
        assert!(t.shell_line_has_text());
        t.advance(b"y");
        assert!(t.shell_line_has_text());
        // The command runs.
        t.advance(b"\r\n\x1b]133;C\x07out");
        assert!(!t.shell_line_has_text());
    }

    #[test]
    fn st_terminator_and_extra_parameters() {
        let mut t = Term::new(20, 5, 100);
        t.advance(b"\x1b]133;A;aid=1;cl=m\x1b\\PS> \x1b]133;B;k=i\x1b\\");
        assert_eq!(t.at_prompt(), Some(PromptInfo { prompt: p(0, 0), input: Some(p(0, 4)) }));
        // Nothing of the prompt leaked as text.
        assert_eq!(text_at(&mut t, p(0, 0)), "PS>");
    }

    #[test]
    fn exit_codes() {
        for (d, exit) in [
            ("D;0", Some(0)),
            ("D;1", Some(1)),
            ("D;-1", Some(-1)),
            ("D", None),
            ("D;", None),
            ("D;x", None),
            ("D;aid=7;2", Some(2)),
            // STATUS_ACCESS_VIOLATION as a Windows exit code.
            ("D;3221225477", Some(-1073741819)),
        ] {
            let mut t = Term::new(20, 5, 100);
            command(&mut t, "c", 1, d);
            assert_eq!(only(&t).exit(), exit, "{d}");
            assert!(only(&t).is_finished(), "{d}");
        }
    }

    #[test]
    fn other_kinds_are_ignored() {
        let mut t = Term::new(20, 5, 100);
        t.advance(b"\x1b]133;P;k=i\x07\x1b]133;L\x07\x1b]133\x07\x1b]133;E;ls\x07");
        assert!(t.blocks().is_empty());
        assert!(t.take_block_event().is_empty());
    }

    #[test]
    fn pending_wrap_puts_the_mark_past_the_last_column() {
        let mut t = Term::new(4, 3, 100);
        t.advance(A);
        t.advance(b"PS> ");
        t.advance(B);
        assert_eq!(t.at_prompt().and_then(|i| i.input), Some(p(0, 4)));
        t.advance(b"x");
        assert_eq!(text_at(&mut t, p(1, 0)), "x");
    }

    #[test]
    fn block_from_the_scrollback_to_the_screen() {
        let mut t = Term::new(20, 3, 100);
        command(&mut t, "cmd", 10, "D;0");
        let b = only(&t);
        // The prompt and most of the output scrolled off the 3-row screen.
        assert_eq!((b.prompt(), b.output(), b.end()), (p(0, 0), Some(p(1, 0)), Some(p(11, 0))));
        assert!(t.scrollback_len() > 0 && b.prompt().line < t.s.top_line);
        assert_eq!(text_at(&mut t, b.prompt()), "PS> cmd");
        assert_eq!(text_at(&mut t, b.output().unwrap()), "cmd.0");
        assert_eq!(text_at(&mut t, p(10, 0)), "cmd.9");
    }

    #[test]
    fn blocks_in_cold_pages_read_back() {
        let mut t = Term::new(20, 3, 100_000);
        t.s.scrollback.set_hot_rows(0);
        for i in 0..300 {
            command(&mut t, &format!("cmd{i}"), 10, "D;0");
        }
        assert!(t.s.scrollback.page_counts().1 > 0, "no cold page");
        assert_eq!(t.blocks().len(), 300);
        for i in [0, 1, 150, 298, 299] {
            let b = *t.blocks().get(i).unwrap();
            assert_eq!(text_at(&mut t, b.prompt()), format!("PS> cmd{i}"));
            assert_eq!(text_at(&mut t, b.output().unwrap()), format!("cmd{i}.0"));
            assert_eq!(b.end().unwrap().line - b.prompt().line, 11);
        }
    }

    #[test]
    fn evicted_blocks_are_dropped() {
        // Each block takes 2 lines (prompt, one output line): 20 lines,
        // 3 on the screen and 5 in the scrollback.
        let mut t = Term::new(20, 3, 5);
        for i in 0..10 {
            t.advance(A);
            t.advance(format!("PS> c{i}\r\n").as_bytes());
            t.advance(C);
            t.advance(b"o\r\n\x1b]133;D;0\x07");
        }
        let first = t.s.top_line - t.scrollback_len() as u64;
        assert_eq!(first, 13);
        assert_eq!(t.blocks().len(), 4);
        assert_eq!(t.blocks().get(0).unwrap().prompt(), p(12, 0));
        assert!(t.take_block_event().contains(BlockEvents::DROPPED));
        // A running block stays after its prompt is evicted; the finished
        // ones before it go.
        t.advance(A);
        t.advance(b"PS> big\r\n");
        t.advance(C);
        for _ in 0..20 {
            t.advance(b"o\r\n");
        }
        assert_eq!(t.blocks().len(), 1);
        assert!(t.blocks().open().is_some_and(Block::is_running));
        // It ends on line 41; with 4 more lines the scrollback (5 rows)
        // still holds it, and a lower cap evicts it.
        t.advance(b"\x1b]133;D;0\x07");
        for _ in 0..4 {
            t.advance(b"o\r\n");
        }
        assert_eq!(t.blocks().len(), 1);
        t.set_scrollback_lines(1);
        assert!(t.blocks().is_empty());
    }

    #[test]
    fn ed3_and_ris_clear_the_blocks_ed2_does_not() {
        let mut t = Term::new(20, 5, 100);
        command(&mut t, "c", 1, "D;0");
        let _ = t.take_block_event();
        t.advance(b"\x1b[2J");
        assert_eq!(t.blocks().len(), 1);
        assert!(t.take_block_event().is_empty());
        t.advance(b"\x1b[3J");
        assert!(t.blocks().is_empty());
        assert_eq!(t.blocks().heap_bytes(), 0);
        assert_eq!(t.take_block_event(), BlockEvents::DROPPED);
        command(&mut t, "c", 1, "D;0");
        t.advance(b"\x1bc");
        assert!(t.blocks().is_empty());
    }

    #[test]
    fn alt_screen_marks_are_ignored() {
        let mut t = Term::new(20, 5, 100);
        t.advance(A);
        t.advance(b"PS> ");
        t.advance(b"\x1b[?1049h");
        assert_eq!(t.at_prompt(), None);
        t.advance(b"\x1b[?1049l");
        assert!(t.at_prompt().is_some());
        // vim runs inside a block; marks it prints are not the shell's.
        t.advance(B);
        t.advance(b"vim\r\n");
        t.advance(C);
        t.advance(b"\x1b[?1049h\x1b]133;D;1\x07\x1b]133;A\x07\x1b[?1049l");
        assert!(t.blocks().open().is_some_and(Block::is_running));
        t.advance(b"\x1b]133;D;0\x07");
        assert_eq!(only(&t).exit(), Some(0));
    }

    #[test]
    fn marks_damage_their_rows() {
        let mut t = Term::new(20, 5, 100);
        t.advance(b"line0\r\nline1\r\n");
        dirty(&mut t);
        t.advance(A);
        assert_eq!(dirty(&mut t), [2]);
        t.advance(b"PS> ");
        t.advance(B);
        t.advance(b"cmd\r\n");
        t.advance(C);
        t.advance(b"x\r\n");
        dirty(&mut t);
        // D damages its row and the prompt's (the card header).
        t.advance(b"\x1b]133;D;0\x07");
        assert_eq!(dirty(&mut t), [2, 4]);
    }

    #[test]
    fn duration_from_output_to_end() {
        let mut t = Term::new(20, 5, 100);
        t.advance(A);
        t.advance(B);
        t.s.fake_ms = Some(1000);
        t.advance(C);
        t.s.fake_ms = Some(1750);
        t.advance(b"\x1b]133;D;0\x07");
        let b = only(&t);
        assert_eq!((b.started_ms(), b.duration_ms()), (Some(1000), Some(750)));
    }

    /// The char at `pos` (a space past the content).
    fn cell_at(t: &mut Term, pos: LinePos) -> char {
        let Some((cells, tables, _)) = t.s.line(pos.line) else { return '?' };
        let mut s = String::new();
        if let Some(&c) = cells.get(pos.col as usize) {
            tables.push_text(c, &mut s);
        }
        s.chars().next().unwrap_or(' ')
    }

    #[test]
    fn narrowing_and_widening_keep_marks_on_their_text() {
        let mut t = Term::new(20, 6, 100);
        command(&mut t, "echo hello", 2, "D;3");
        t.advance(A);
        t.advance(b"PS> ");
        t.advance(B);
        let before: Vec<LinePos> = t.blocks().positions().collect();
        // 3 columns: every line wraps, rows leave for the scrollback.
        t.resize(3, 6);
        assert_eq!(t.blocks().len(), 2);
        let b = *t.blocks().get(0).unwrap();
        assert_eq!(cell_at(&mut t, b.prompt()), 'P');
        let input = b.input().unwrap();
        assert_eq!((input.line - b.prompt().line, input.col), (1, 1));
        assert_eq!(cell_at(&mut t, input), 'e');
        assert_eq!(cell_at(&mut t, b.output().unwrap()), 'e');
        assert_eq!(text_at(&mut t, b.output().unwrap()), "ech");
        let next = *t.blocks().get(1).unwrap();
        assert_eq!(b.end(), Some(next.prompt()));
        assert_eq!(cell_at(&mut t, next.prompt()), 'P');
        assert_eq!((b.exit(), b.is_finished()), (Some(3), true));
        // Back to 20: the same layout, so the same columns and line gaps.
        // Not for the open prompt's input: it was past the content ("PS> "
        // is stored as "PS>"), where the relayout keeps the cursor on the
        // last column, and the mark goes with the cursor.
        t.resize(20, 6);
        let after: Vec<LinePos> = t.blocks().positions().collect();
        let shift = after[0].line as i64 - before[0].line as i64;
        let moved: Vec<LinePos> = before.iter().map(|p| LinePos::new((p.line as i64 + shift) as u64, p.col)).collect();
        let n = after.len() - 1;
        assert_eq!(after[..n], moved[..n]);
        assert_eq!(t.cursor().map(|(_, col)| col as u16), Some(after[n].col));
        // The shell's cursor is still where its input starts.
        t.advance(b"x");
        let input = t.at_prompt().unwrap().input.unwrap();
        assert_eq!(cell_at(&mut t, input), 'x');
    }

    #[test]
    fn marks_in_the_scrollback_follow_a_width_change() {
        let mut t = Term::new(30, 3, 100_000);
        t.s.scrollback.set_hot_rows(0);
        for i in 0..300 {
            command(&mut t, &format!("cmd{i}"), 10, "D;0");
        }
        assert!(t.s.scrollback.page_counts().1 > 0, "no cold page");
        // "PS> cmd150" and "cmd150.0" take 2 rows each at 5 columns.
        for (cols, rows) in [(5, 2 + 10 * 2), (40, 1 + 10)] {
            t.resize(cols, 3);
            assert_eq!(t.blocks().len(), 300);
            for i in [0, 1, 150, 298, 299] {
                let b = *t.blocks().get(i).unwrap();
                assert_eq!(cell_at(&mut t, b.prompt()), 'P', "block {i} at {cols}");
                assert_eq!(cell_at(&mut t, b.input().unwrap()), 'c', "block {i} at {cols}");
                assert_eq!(cell_at(&mut t, b.output().unwrap()), 'c', "block {i} at {cols}");
                assert_eq!(b.end().unwrap().line - b.prompt().line, rows, "block {i} at {cols}");
            }
        }
    }

    #[test]
    fn wide_chars_are_followed_exactly() {
        let mut t = Term::new(10, 3, 100);
        t.advance(A);
        t.advance("漢> ".as_bytes());
        t.advance(B);
        t.advance(b"ls\r\n");
        t.advance(C);
        t.advance(b"a\r\nb\r\nc\r\nd\r\n\x1b]133;D;0\x07");
        assert!(t.blocks().get(0).unwrap().prompt().line < t.s.top_line);
        // [漢 >] [  l s]: the input moves to the second row.
        t.resize(3, 3);
        let b = *t.blocks().get(0).unwrap();
        let input = b.input().unwrap();
        assert_eq!((input.line - b.prompt().line, input.col), (1, 1));
        assert_eq!(cell_at(&mut t, input), 'l');
        assert_eq!(cell_at(&mut t, b.output().unwrap()), 'a');
    }

    #[test]
    fn a_line_popped_back_onto_the_screen_keeps_its_marks() {
        // "PS> abcdefgh" over 3 rows of 4; the first scrolled off.
        let mut t = Term::new(4, 2, 100);
        t.advance(A);
        t.advance(b"PS> ");
        t.advance(B);
        t.advance(b"abcdefgh");
        assert_eq!(t.scrollback_len(), 1);
        t.resize(12, 2);
        assert_eq!(t.scrollback_len(), 0);
        let info = t.at_prompt().unwrap();
        assert_eq!(info.prompt.line, info.input.unwrap().line);
        assert_eq!(cell_at(&mut t, info.prompt), 'P');
        assert_eq!(cell_at(&mut t, info.input.unwrap()), 'a');
        assert_eq!(text_at(&mut t, info.prompt), "PS> abcdefgh");
    }

    #[test]
    fn row_only_resizes_keep_marks_on_their_text() {
        let mut t = Term::new(20, 5, 100);
        command(&mut t, "cmd", 10, "D;0");
        for lines in [3, 8, 2] {
            t.resize(20, lines);
            let b = *t.blocks().get(0).unwrap();
            assert_eq!(text_at(&mut t, b.prompt()), "PS> cmd", "{lines} lines");
            assert_eq!(text_at(&mut t, b.output().unwrap()), "cmd.0", "{lines} lines");
            assert_eq!(b.end().unwrap().line - b.prompt().line, 11, "{lines} lines");
        }
    }

    #[test]
    fn narrowing_evicts_blocks_with_their_lines() {
        let mut t = Term::new(20, 3, 10);
        for i in 0..3 {
            command(&mut t, &format!("c{i}"), 2, "D;0");
        }
        t.advance(A);
        assert_eq!(t.blocks().len(), 4);
        let _ = t.take_block_event();
        // At 2 columns every line takes 3 rows: the first blocks no longer fit.
        t.resize(2, 3);
        let first = t.s.top_line - t.scrollback_len() as u64;
        assert!(t.blocks().len() < 4);
        assert!(t.at_prompt().is_some());
        assert!(t.blocks().iter().all(|b| b.end().is_none_or(|e| e.line >= first)));
        assert!(t.take_block_event().contains(BlockEvents::DROPPED));
    }

    #[test]
    fn events_for_the_ui() {
        let mut t = Term::new(20, 5, 100);
        assert!(t.take_block_event().is_empty());
        t.advance(A);
        assert_eq!(t.take_block_event(), BlockEvents::OPENED);
        t.advance(B);
        t.advance(C);
        assert!(t.take_block_event().is_empty());
        t.advance(b"\x1b]133;D\x07");
        assert_eq!(t.take_block_event(), BlockEvents::FINISHED);
    }
}
