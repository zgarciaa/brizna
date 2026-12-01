//! brizna's line editor: the buffer behind the dock (see `dock.rs`). Pure,
//! no Win32.
//!
//! A `String`, with the cursor and the selection anchor as byte offsets
//! always on cluster boundaries (the grid's clustering, `brizna_term::
//! grapheme`), so the cursor never splits a cluster the shell will see as
//! one cell. Word moves use the selection's word chars, so a Windows path or
//! a URL is one word. An undo stack keeps the edits (removed and inserted
//! text, and the cursor around them), at most `UNDO_STEPS` or `UNDO_BYTES`
//! of text, oldest dropped first; consecutive typed chars are one step.
//!
//! The bytes a submit or a handover writes to the shell come from
//! `submit_bytes` and `handover_bytes`.

use crate::input::{Win32Key, cs, encode_paste, encode_win32};
use brizna_term::WORD_SEPARATORS;
use brizna_term::grapheme::{char_width, next_cluster, prev_cluster};
use std::ops::Range;

const UNDO_STEPS: usize = 100;
const UNDO_BYTES: usize = 64 * 1024;

/// One undoable change: `removed` at `at` became `inserted`.
#[derive(Debug)]
struct Edit {
    at: usize,
    removed: String,
    inserted: String,
    /// Cursor and anchor before the change.
    before: (usize, Option<usize>),
    /// A history recall (`Editor::recall`): the next one in the same walk
    /// amends it.
    recall: bool,
}

impl Edit {
    fn bytes(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }
}

#[derive(Debug, Default)]
pub struct Editor {
    text: String,
    cursor: usize,
    /// Where a selection started; the selection is between it and the
    /// cursor (empty when they meet).
    anchor: Option<usize>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// Text bytes the undo stack holds.
    undo_bytes: usize,
    /// The last edit was typing: the next typed char joins its step.
    typing: bool,
    /// The column Up and Down keep while moving between lines.
    goal: Option<usize>,
    /// Changes with every change of the text (a history walk ends at one).
    revision: u64,
}

/// What a char is for word moves.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Blank,
    Word,
    Separator,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Blank
    } else if WORD_SEPARATORS.contains(c) {
        Class::Separator
    } else {
        Class::Word
    }
}

/// Columns a cluster takes in the dock: its first char's width; a tab or
/// another control char takes one.
pub fn cluster_width(cluster: &str) -> usize {
    cluster.chars().next().map_or(0, |c| char_width(c).unwrap_or(1))
}

/// Keeps the chars an editor line can hold: none of the control chars but
/// tabs (a line break is `\n`).
fn keep(c: char) -> bool {
    !c.is_control() || c == '\t'
}

impl Editor {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The selected bytes, if any.
    pub fn selection(&self) -> Option<Range<usize>> {
        let a = self.anchor.filter(|&a| a != self.cursor)?;
        Some(a.min(self.cursor)..a.max(self.cursor))
    }

    pub fn selected_text(&self) -> Option<&str> {
        self.selection().map(|r| &self.text[r])
    }

    /// Empties the buffer and its history, keeping the capacity (a submit,
    /// or Ctrl+C).
    pub fn reset(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = None;
        self.undo.clear();
        self.redo.clear();
        self.undo_bytes = 0;
        self.typing = false;
        self.goal = None;
        self.revision += 1;
    }

    /// Replaces the whole buffer with a history entry (or, at the end of a
    /// walk, the text typed before it), the cursor at its end. One undo
    /// step for the walk: with `amend`, a recall that is the last step is
    /// changed instead of a new one pushed, and dropped when it gets back
    /// to the text it replaced.
    pub fn recall(&mut self, text: &str, amend: bool) {
        let len = self.text.len();
        let last = self.undo.last_mut().filter(|e| amend && e.recall && e.at == 0 && e.inserted.len() == len);
        if let Some(e) = last {
            self.undo_bytes -= e.inserted.len();
            e.inserted.clear();
            e.inserted.push_str(text);
            self.undo_bytes += text.len();
            if e.inserted == e.removed {
                let e = self.undo.pop().unwrap_or_else(|| unreachable!());
                self.undo_bytes -= e.bytes();
            }
            self.trim_undo();
            self.redo.clear();
            self.text.clear();
            self.text.push_str(text);
            self.cursor = text.len();
            self.anchor = None;
            self.typing = false;
            self.goal = None;
            self.revision += 1;
        } else if len > 0 || !text.is_empty() {
            self.replace(0..len, text, false);
            // Its step, unless the step alone was past the undo bounds.
            if let Some(e) = self.undo.last_mut().filter(|e| e.at == 0 && e.inserted.len() == text.len()) {
                e.recall = true;
            }
        }
    }

    /// Replaces `range` with `ins` as one undoable step (joined to the last
    /// one when both are typing), leaving the cursor after `ins`.
    fn replace(&mut self, range: Range<usize>, ins: &str, typing: bool) {
        if range.is_empty() && ins.is_empty() {
            return;
        }
        let before = (self.cursor, self.anchor);
        let joined = typing
            && self.typing
            && range.is_empty()
            && self.undo.last().is_some_and(|e| e.removed.is_empty() && e.at + e.inserted.len() == range.start);
        if joined {
            if let Some(e) = self.undo.last_mut() {
                e.inserted.push_str(ins);
            }
            self.undo_bytes += ins.len();
        } else {
            let removed = self.text[range.clone()].to_string();
            let e = Edit { at: range.start, removed, inserted: ins.to_string(), before, recall: false };
            self.undo_bytes += e.bytes();
            self.undo.push(e);
        }
        self.trim_undo();
        self.redo.clear();
        self.text.replace_range(range.clone(), ins);
        self.cursor = range.start + ins.len();
        self.anchor = None;
        self.typing = typing;
        self.goal = None;
        self.revision += 1;
    }

    fn trim_undo(&mut self) {
        let mut drop = 0;
        let mut bytes = self.undo_bytes;
        while drop < self.undo.len() && (self.undo.len() - drop > UNDO_STEPS || bytes > UNDO_BYTES) {
            bytes -= self.undo[drop].bytes();
            drop += 1;
        }
        if drop > 0 {
            self.undo.drain(..drop);
            self.undo_bytes = bytes;
        }
    }

    /// Typed text (a key or an IME commit): replaces the selection; runs of
    /// typed chars undo as one step.
    pub fn type_text(&mut self, text: &str) {
        let range = self.selection().unwrap_or(self.cursor..self.cursor);
        let typing = range.is_empty() && text.chars().all(keep);
        if typing {
            self.replace(range, text, true);
        } else {
            self.insert(text);
        }
    }

    /// Inserts text (a paste): `\r\n` and `\r` become `\n`, other control
    /// chars but tabs are dropped; replaces the selection; one undo step.
    pub fn insert(&mut self, text: &str) {
        let mut clean = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    clean.push('\n');
                }
                '\n' => clean.push('\n'),
                c if keep(c) => clean.push(c),
                _ => {}
            }
        }
        let range = self.selection().unwrap_or(self.cursor..self.cursor);
        self.replace(range, &clean, false);
    }

    /// Shift+Enter.
    pub fn newline(&mut self) {
        let range = self.selection().unwrap_or(self.cursor..self.cursor);
        self.replace(range, "\n", false);
    }

    fn move_to(&mut self, pos: usize, select: bool) {
        if select {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = pos;
        self.typing = false;
    }

    /// The cluster boundary before `i`, or the start of the word before it.
    fn back(&self, i: usize, word: bool) -> usize {
        if !word {
            return prev_cluster(&self.text, i);
        }
        let class_before = |j: usize| self.text[..j].chars().next_back().map(class);
        let mut j = i;
        while j > 0 && class_before(j) == Some(Class::Blank) {
            j = prev_cluster(&self.text, j);
        }
        if let Some(k) = class_before(j) {
            while j > 0 && class_before(j) == Some(k) {
                j = prev_cluster(&self.text, j);
            }
        }
        j
    }

    /// The cluster boundary after `i`, or the start of the next word.
    fn forward(&self, i: usize, word: bool) -> usize {
        if !word {
            return next_cluster(&self.text, i);
        }
        let class_at = |j: usize| self.text[j..].chars().next().map(class);
        let mut j = i;
        if let Some(k) = class_at(j).filter(|&k| k != Class::Blank) {
            while class_at(j) == Some(k) {
                j = next_cluster(&self.text, j);
            }
        }
        while class_at(j) == Some(Class::Blank) {
            j = next_cluster(&self.text, j);
        }
        j
    }

    /// Left (a cluster) or Ctrl+Left (a word); a selection without Shift
    /// collapses to its start.
    pub fn left(&mut self, word: bool, select: bool) {
        if !select && let Some(r) = self.selection() {
            self.move_to(r.start, false);
        } else {
            self.move_to(self.back(self.cursor, word), select);
        }
        self.goal = None;
    }

    pub fn right(&mut self, word: bool, select: bool) {
        if !select && let Some(r) = self.selection() {
            self.move_to(r.end, false);
        } else {
            self.move_to(self.forward(self.cursor, word), select);
        }
        self.goal = None;
    }

    fn line_start(&self, i: usize) -> usize {
        self.text[..i].rfind('\n').map_or(0, |n| n + 1)
    }

    fn line_end(&self, i: usize) -> usize {
        self.text[i..].find('\n').map_or(self.text.len(), |n| i + n)
    }

    /// Home (the line's start) or Ctrl+Home (the buffer's).
    pub fn home(&mut self, buffer: bool, select: bool) {
        let to = if buffer { 0 } else { self.line_start(self.cursor) };
        self.move_to(to, select);
        self.goal = None;
    }

    pub fn end(&mut self, buffer: bool, select: bool) {
        let to = if buffer { self.text.len() } else { self.line_end(self.cursor) };
        self.move_to(to, select);
        self.goal = None;
    }

    /// Columns from the line's start to `i`.
    fn column(&self, i: usize) -> usize {
        let mut j = self.line_start(i);
        let mut col = 0;
        while j < i {
            let k = next_cluster(&self.text, j);
            col += cluster_width(&self.text[j..k]);
            j = k;
        }
        col
    }

    /// The offset in the line starting at `start` nearest column `col`
    /// (never past its end, never inside a cluster).
    fn at_column(&self, start: usize, col: usize) -> usize {
        let end = self.line_end(start);
        let (mut j, mut c) = (start, 0);
        while j < end {
            let k = next_cluster(&self.text, j);
            let w = cluster_width(&self.text[j..k]);
            if c + w > col {
                break;
            }
            c += w;
            j = k;
        }
        j
    }

    /// Up: the line above at the same column (the one Up and Down keep).
    /// Returns `false` on the first line, where it moves nothing (history,
    /// milestone 8).
    pub fn up(&mut self, select: bool) -> bool {
        let start = self.line_start(self.cursor);
        if start == 0 {
            return false;
        }
        let goal = self.goal.unwrap_or_else(|| self.column(self.cursor));
        let prev = self.line_start(start - 1);
        self.move_to(self.at_column(prev, goal), select);
        self.goal = Some(goal);
        true
    }

    /// Down; `false` on the last line.
    pub fn down(&mut self, select: bool) -> bool {
        let end = self.line_end(self.cursor);
        if end == self.text.len() {
            return false;
        }
        let goal = self.goal.unwrap_or_else(|| self.column(self.cursor));
        self.move_to(self.at_column(end + 1, goal), select);
        self.goal = Some(goal);
        true
    }

    /// Backspace (a cluster) or Ctrl+Backspace (a word); a selection goes
    /// first.
    pub fn backspace(&mut self, word: bool) {
        let range = self.selection().unwrap_or_else(|| self.back(self.cursor, word)..self.cursor);
        self.replace(range, "", false);
    }

    /// Delete or Ctrl+Delete.
    pub fn delete(&mut self, word: bool) {
        let range = self.selection().unwrap_or_else(|| self.cursor..self.forward(self.cursor, word));
        self.replace(range, "", false);
    }

    /// Ctrl+A.
    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.text.len();
        self.typing = false;
    }

    /// Esc: drops the selection, else empties the buffer (undoable).
    pub fn escape(&mut self) {
        if self.selection().is_some() {
            self.anchor = None;
        } else {
            self.replace(0..self.text.len(), "", false);
        }
    }

    /// Ctrl+Z. Returns whether something changed.
    pub fn undo(&mut self) -> bool {
        let Some(e) = self.undo.pop() else { return false };
        self.undo_bytes -= e.bytes();
        self.text.replace_range(e.at..e.at + e.inserted.len(), &e.removed);
        (self.cursor, self.anchor) = e.before;
        self.redo.push(e);
        self.typing = false;
        self.goal = None;
        self.revision += 1;
        true
    }

    /// Ctrl+Y or Ctrl+Shift+Z.
    pub fn redo(&mut self) -> bool {
        let Some(e) = self.redo.pop() else { return false };
        self.text.replace_range(e.at..e.at + e.removed.len(), &e.inserted);
        self.cursor = e.at + e.inserted.len();
        self.anchor = None;
        self.undo_bytes += e.bytes();
        self.undo.push(e);
        self.typing = false;
        self.goal = None;
        self.revision += 1;
        true
    }
}

/// How a multi-line buffer reaches the shell as one command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Multiline {
    /// The shell turned bracketed paste on (bash, zsh): the lines go inside
    /// one paste.
    Bracketed,
    /// PSReadLine in win32-input-mode: Shift+Enter between the lines (its
    /// `AddLine`).
    ShiftEnter,
    /// Anything else: the lines joined by `\r`, each one run as it comes.
    Joined,
}

/// Shift+Enter, pressed and released, as win32-input-mode records.
fn shift_enter(out: &mut Vec<u8>) {
    for down in [true, false] {
        encode_win32(Win32Key { vk: 0x0d, sc: 0x1c, uc: 13, down, cs: cs::SHIFT }, out);
    }
}

/// `text`'s lines for the shell's line editor, without a final Enter.
fn lines(text: &str, mode: Multiline, out: &mut Vec<u8>) {
    match mode {
        Multiline::Bracketed => encode_paste(text, true, out),
        Multiline::ShiftEnter => {
            for (i, line) in text.split('\n').enumerate() {
                if i > 0 {
                    shift_enter(out);
                }
                out.extend_from_slice(line.as_bytes());
            }
        }
        Multiline::Joined => encode_paste(text, false, out),
    }
}

/// What Enter writes: the buffer as one write, then `\r`. A single line
/// goes as typed; a multi-line one the way `mode` says.
pub fn submit_bytes(text: &str, mode: Multiline, out: &mut Vec<u8>) {
    if text.contains('\n') {
        lines(text, mode, out);
    } else {
        out.extend_from_slice(text.as_bytes());
    }
    out.push(b'\r');
}

/// What a handover (Tab, Ctrl+R) writes before the key itself: the buffer
/// without `\r`, inside a bracketed paste when the shell has it on (so keys
/// inside it are not interpreted), else as `submit_bytes` would minus the
/// Enter.
pub fn handover_bytes(text: &str, mode: Multiline, out: &mut Vec<u8>) {
    if text.is_empty() {
        return;
    }
    if mode == Multiline::Bracketed || text.contains('\n') {
        lines(text, mode, out);
    } else {
        out.extend_from_slice(text.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(text: &str) -> Editor {
        let mut e = Editor::default();
        e.insert(text);
        e
    }

    /// The cursor positions Right visits from the start.
    fn stops(e: &mut Editor, word: bool) -> Vec<usize> {
        e.home(true, false);
        let mut v = vec![e.cursor()];
        loop {
            e.right(word, false);
            if e.cursor() == *v.last().unwrap() {
                return v;
            }
            v.push(e.cursor());
        }
    }

    /// The cursor positions Left visits from the end.
    fn stops_back(e: &mut Editor, word: bool) -> Vec<usize> {
        e.end(true, false);
        let mut v = vec![e.cursor()];
        loop {
            e.left(word, false);
            if e.cursor() == *v.last().unwrap() {
                v.reverse();
                return v;
            }
            v.push(e.cursor());
        }
    }

    #[test]
    fn cursor_moves_over_clusters() {
        // ASCII.
        let mut e = ed("ab");
        assert_eq!(stops(&mut e, false), [0, 1, 2]);
        // Wide chars: one stop each.
        let mut e = ed("日本");
        assert_eq!(stops(&mut e, false), [0, 3, 6]);
        // Combining marks stay with their base.
        let mut e = ed("e\u{301}x");
        assert_eq!(stops(&mut e, false), [0, 3, 4]);
        assert_eq!(stops_back(&mut e, false), [0, 3, 4]);
        // An emoji ZWJ sequence: one stop per emoji, as the grid lays it out.
        let family = "👨\u{200d}👩\u{200d}👧";
        let mut e = ed(family);
        assert_eq!(stops(&mut e, false), [0, 7, 14, 18]);
        assert_eq!(stops_back(&mut e, false), [0, 7, 14, 18]);
        // Backspace and Delete take whole clusters.
        let mut e = ed("ae\u{301}");
        e.backspace(false);
        assert_eq!(e.text(), "a");
        let mut e = ed("e\u{301}a");
        e.home(true, false);
        e.delete(false);
        assert_eq!(e.text(), "a");
    }

    #[test]
    fn word_moves_on_paths_and_urls() {
        // Paths and URLs are one word (the selection's word chars); blanks
        // and separators split.
        let mut e = ed(r"cd C:\Users\me\src && git log");
        assert_eq!(stops(&mut e, true), [0, 3, 19, 22, 26, 29]);
        assert_eq!(stops_back(&mut e, true), [0, 3, 19, 22, 26, 29]);
        let mut e = ed("curl https://example.com/a?b=1 (x)");
        assert_eq!(stops(&mut e, true), [0, 5, 31, 32, 33, 34]);
        // Ctrl+Backspace and Ctrl+Delete take a word.
        let mut e = ed("git checkout main");
        e.backspace(true);
        assert_eq!(e.text(), "git checkout ");
        e.backspace(true);
        assert_eq!(e.text(), "git ");
        e.home(true, false);
        e.delete(true);
        assert_eq!(e.text(), "");
    }

    #[test]
    fn selection_with_every_move() {
        let mut e = ed("one two\nthree");
        e.home(true, false);
        e.right(false, true);
        assert_eq!(e.selected_text(), Some("o"));
        e.right(true, true);
        assert_eq!(e.selected_text(), Some("one "));
        e.end(false, true);
        assert_eq!(e.selected_text(), Some("one two"));
        assert!(e.down(true));
        assert_eq!(e.selected_text(), Some("one two\nthree"));
        e.end(true, true);
        e.left(true, true);
        assert_eq!(e.selected_text(), Some("one two\n"));
        assert!(e.up(true));
        e.home(false, true);
        assert_eq!(e.selection(), None);
        // A move without Shift collapses the selection to its side.
        e.select_all();
        assert_eq!(e.selected_text(), Some("one two\nthree"));
        e.left(false, false);
        assert_eq!((e.cursor(), e.selection()), (0, None));
        e.select_all();
        e.right(false, false);
        assert_eq!(e.cursor(), 13);
        // Typing replaces the selection; Esc drops it, then the buffer.
        e.home(true, false);
        e.right(true, true);
        e.type_text("1");
        assert_eq!(e.text(), "1two\nthree");
        e.select_all();
        e.escape();
        assert_eq!((e.text(), e.selection()), ("1two\nthree", None));
        e.escape();
        assert_eq!(e.text(), "");
        assert!(e.undo());
        assert_eq!(e.text(), "1two\nthree");
    }

    #[test]
    fn undo_merges_typing_and_is_bounded() {
        let mut e = Editor::default();
        for c in ["g", "i", "t"] {
            e.type_text(c);
        }
        e.type_text(" ");
        e.type_text("s");
        e.left(false, false);
        e.type_text("x");
        assert_eq!(e.text(), "git xs");
        // The move ended the first run of typing.
        assert!(e.undo());
        assert_eq!((e.text(), e.cursor()), ("git s", 4));
        assert!(e.undo());
        assert_eq!(e.text(), "");
        assert!(!e.undo());
        assert!(e.redo());
        assert_eq!((e.text(), e.cursor()), ("git s", 5));
        assert!(e.redo());
        assert_eq!(e.text(), "git xs");
        assert!(!e.redo());
        // A new edit drops what could be redone.
        e.undo();
        e.backspace(false);
        assert!(!e.redo());
        // At most 100 steps.
        let mut e = Editor::default();
        for _ in 0..150 {
            e.newline();
        }
        let mut n = 0;
        while e.undo() {
            n += 1;
        }
        assert_eq!((n, e.text().len()), (100, 50));
        // At most 64 KiB of text: the oldest steps go first; a step past it
        // alone is not kept.
        let mut e = Editor::default();
        let chunk = "x".repeat(20 * 1024);
        for _ in 0..4 {
            e.insert(&chunk);
            e.insert(" ");
        }
        assert!(e.undo_bytes <= UNDO_BYTES);
        let mut n = 0;
        while e.undo() {
            n += 1;
        }
        assert_eq!((n, e.text().len()), (7, 20 * 1024));
        e.insert(&"y".repeat(UNDO_BYTES + 1));
        assert!(!e.undo());
    }

    #[test]
    fn up_and_down_keep_the_column() {
        let mut e = ed("abcdef\nab\n日本語x");
        e.home(true, false);
        e.right(false, false);
        e.right(false, false);
        e.right(false, false);
        e.right(false, false);
        assert!(!e.up(false));
        assert!(e.down(false));
        // Clamped to the short line's end, column 4 kept.
        assert_eq!(e.cursor(), 9);
        assert!(e.down(false));
        // Column 4 falls after 日本 (two wide chars).
        assert_eq!(e.cursor(), 10 + 6);
        assert!(!e.down(false));
        assert!(e.up(false));
        assert!(e.up(false));
        assert_eq!(e.cursor(), 4);
        // A horizontal move forgets the column.
        e.end(false, false);
        assert!(e.down(false));
        assert_eq!(e.cursor(), 9);
    }

    #[test]
    fn a_history_walk_is_one_undo_step() {
        let mut e = ed("git");
        let r0 = e.revision();
        e.recall("git status", false);
        assert_eq!((e.text(), e.cursor()), ("git status", 10));
        assert_ne!(e.revision(), r0);
        e.recall("git log", true);
        e.recall("git push", true);
        assert_eq!(e.text(), "git push");
        // One step back to the typed text.
        assert!(e.undo());
        assert_eq!((e.text(), e.cursor()), ("git", 3));
        assert!(e.redo());
        assert_eq!(e.text(), "git push");
        // Back to the typed text by recalling it: no step left behind.
        let mut e = ed("ls");
        e.recall("ls -la", false);
        e.recall("ls", true);
        assert_eq!(e.text(), "ls");
        assert!(e.undo());
        assert_eq!(e.text(), "");
        // A recall after an edit is a step of its own.
        let mut e = ed("a");
        e.recall("ab", false);
        e.type_text("c");
        e.recall("abd", true);
        assert!(e.undo());
        assert_eq!(e.text(), "abc");
        // Nothing over nothing changes nothing.
        let mut e = Editor::default();
        e.recall("", false);
        assert!(!e.undo());
    }

    #[test]
    fn paste_normalization() {
        let mut e = Editor::default();
        e.insert("a\r\nb\rc\nd\x1b[A\te");
        assert_eq!(e.text(), "a\nb\nc\nd[A\te");
        // One undo step.
        assert!(e.undo());
        assert_eq!(e.text(), "");
        // Typed control chars are dropped too.
        e.type_text("\x07x");
        assert_eq!(e.text(), "x");
    }

    #[test]
    fn submit_bytes_with_and_without_bracketed_paste() {
        let bytes = |text: &str, mode| {
            let mut v = Vec::new();
            submit_bytes(text, mode, &mut v);
            String::from_utf8(v).unwrap()
        };
        // A single line goes as typed, whatever the mode.
        for mode in [Multiline::Bracketed, Multiline::ShiftEnter, Multiline::Joined] {
            assert_eq!(bytes("ls -la", mode), "ls -la\r");
        }
        assert_eq!(bytes("", Multiline::Joined), "\r");
        assert_eq!(bytes("for i\ndo\ndone", Multiline::Bracketed), "\x1b[200~for i\rdo\rdone\x1b[201~\r");
        // A paste end inside the text cannot end the paste early.
        assert_eq!(bytes("a\n\x1b[201~b", Multiline::Bracketed), "\x1b[200~a\rb\x1b[201~\r");
        assert_eq!(
            bytes("if ($x) {\n  1\n}", Multiline::ShiftEnter),
            "if ($x) {\x1b[13;28;13;1;16;1_\x1b[13;28;13;0;16;1_  1\x1b[13;28;13;1;16;1_\x1b[13;28;13;0;16;1_}\r"
        );
        assert_eq!(bytes("a\nb", Multiline::Joined), "a\rb\r");
    }

    #[test]
    fn handover_bytes() {
        let bytes = |text: &str, mode| {
            let mut v = Vec::new();
            super::handover_bytes(text, mode, &mut v);
            String::from_utf8(v).unwrap()
        };
        assert_eq!(bytes("", Multiline::Bracketed), "");
        assert_eq!(bytes("git ch", Multiline::Bracketed), "\x1b[200~git ch\x1b[201~");
        assert_eq!(bytes("git ch", Multiline::ShiftEnter), "git ch");
        assert_eq!(bytes("git ch", Multiline::Joined), "git ch");
        assert_eq!(bytes("a\nb", Multiline::ShiftEnter), "a\x1b[13;28;13;1;16;1_\x1b[13;28;13;0;16;1_b");
    }
}
