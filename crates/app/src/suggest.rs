//! The editor's inline suggestion: the newest history entry that starts
//! with the whole buffer, shown after the cursor as a ghost and taken with
//! Right or End (all of it) or Ctrl+Right (its next word). Pure, no Win32.
//!
//! The lookup runs once per edit, not per frame: a pane keeps the entry it
//! found with the editor's revision and the history's generation it was
//! for, and the frame reads the entry's tail straight from the history.
//! Looking up loads the history, so it loads on the first char typed into
//! an editor, not at startup.

use crate::editor::Editor;
use crate::history::{Entries, History};
use brizna_term::WORD_SEPARATORS;

/// The newest entry that starts with `text` and is longer, for a non-empty
/// one-line `text`.
pub fn find(entries: &Entries, text: &str) -> Option<usize> {
    if text.is_empty() || text.contains('\n') {
        return None;
    }
    entries.older(text, entries.len())
}

/// The start of `tail` up to the end of its next word (the editor's word
/// chars, so a path is one word), within its first line; a tail that starts
/// with a line break is taken whole.
pub fn next_word(tail: &str) -> &str {
    let line = &tail[..tail.find('\n').unwrap_or(tail.len())];
    if line.is_empty() {
        return tail;
    }
    let sep = |c: char| c.is_whitespace() || WORD_SEPARATORS.contains(c);
    let start = line.find(|c| !sep(c)).unwrap_or(line.len());
    let end = line[start..].find(sep).map_or(line.len(), |n| start + n);
    &line[..end]
}

/// A pane's last lookup.
#[derive(Debug, Default)]
pub struct Suggest {
    /// The editor's revision and the history's generation it was for.
    key: Option<(u64, u64)>,
    entry: Option<usize>,
}

impl Suggest {
    /// Looks up the suggestion again if the buffer or the history changed
    /// since the last lookup, loading the history if a non-empty one-line
    /// buffer needs it.
    pub fn refresh(&mut self, editor: &Editor, history: &mut History) {
        let text = editor.text();
        if text.is_empty() || text.contains('\n') {
            (self.key, self.entry) = (None, None);
            return;
        }
        if self.key == Some((editor.revision(), history.generation())) {
            return;
        }
        self.entry = find(history.load(), text);
        // After the load, which moves the generation.
        self.key = Some((editor.revision(), history.generation()));
    }

    /// The suggestion's text after the buffer, if it shows: the lookup is
    /// current, the cursor is at the buffer's end with no selection, and
    /// neither an IME composition (`composing`) nor a history walk showing
    /// an entry (`walking`) is going on.
    pub fn tail<'h>(&self, editor: &Editor, composing: bool, walking: bool, history: &'h History) -> Option<&'h str> {
        let text = editor.text();
        if composing || walking || editor.cursor() != text.len() || editor.selection().is_some() {
            return None;
        }
        if self.key != Some((editor.revision(), history.generation())) {
            return None;
        }
        let entry = history.loaded()?.get(self.entry?);
        entry.get(text.len()..).filter(|t| !t.is_empty() && entry.starts_with(text))
    }
}

/// Right or End (all of it) or Ctrl+Right (`word`, its next word) at the
/// end of the buffer: takes the suggestion if one shows, as one undo step.
/// Returns whether it did (else the key does what it does without one).
pub fn accept(
    s: &mut Suggest,
    editor: &mut Editor,
    composing: bool,
    walking: bool,
    history: &mut History,
    word: bool,
) -> bool {
    s.refresh(editor, history);
    let Some(tail) = s.tail(editor, composing, walking, history) else { return false };
    editor.insert(if word { next_word(tail) } else { tail });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::Limits;
    use std::path::PathBuf;

    struct Dir(PathBuf);

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A history file with `entries`, oldest first.
    fn history(name: &str, entries: &[&str]) -> (Dir, History) {
        let dir = std::env::temp_dir().join(format!("brizna-suggest-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history");
        let mut h = History::new(Some(path), Limits::default());
        for e in entries {
            h.record(e);
        }
        h.unload();
        (Dir(dir), h)
    }

    fn typed(text: &str) -> Editor {
        let mut e = Editor::default();
        e.type_text(text);
        e
    }

    /// The pane's one editor with just `text` typed (its revision keeps
    /// going up, as in a pane).
    fn set<'a>(e: &'a mut Editor, text: &str) -> &'a Editor {
        e.reset();
        e.type_text(text);
        e
    }
    fn shown<'h>(s: &mut Suggest, e: &Editor, h: &'h mut History) -> Option<&'h str> {
        s.refresh(e, h);
        s.tail(e, false, false, h)
    }

    #[test]
    fn the_newest_match_shows() {
        let (_d, mut h) = history("newest", &["git status", "git log", "ls", "git log --oneline", "git log"]);
        assert!(h.loaded().is_none());
        let (mut s, mut e) = (Suggest::default(), Editor::default());
        // An empty buffer loads nothing and shows nothing.
        assert_eq!(shown(&mut s, &Editor::default(), &mut h), None);
        assert!(h.loaded().is_none());
        // The first char loads the history; the newest match wins, and a
        // duplicate counts at its newest position.
        assert_eq!(shown(&mut s, set(&mut e, "g"), &mut h), Some("it log"));
        assert!(h.loaded().is_some());
        assert_eq!(shown(&mut s, set(&mut e, "git log "), &mut h), Some("--oneline"));
        assert_eq!(shown(&mut s, set(&mut e, "git s"), &mut h), Some("tatus"));
        // An exact match shows nothing; neither does no match.
        assert_eq!(shown(&mut s, set(&mut e, "git log --oneline"), &mut h), None);
        assert_eq!(shown(&mut s, set(&mut e, "cargo"), &mut h), None);
        // Case-sensitive, as the walk is.
        assert_eq!(shown(&mut s, set(&mut e, "LS"), &mut h), None);
    }

    #[test]
    fn only_at_the_end_of_one_line() {
        let (_d, mut h) = history("where", &["echo hello"]);
        let mut s = Suggest::default();
        let mut e = typed("echo");
        assert_eq!(shown(&mut s, &e, &mut h), Some(" hello"));
        // The cursor not at the end, a selection, a composition, a walk.
        e.left(false, false);
        assert_eq!(shown(&mut s, &e, &mut h), None);
        e.right(false, false);
        e.left(false, true);
        assert_eq!(shown(&mut s, &e, &mut h), None);
        e.right(false, false);
        assert!(s.tail(&e, false, false, &h).is_some());
        assert_eq!(s.tail(&e, true, false, &h), None);
        assert_eq!(s.tail(&e, false, true, &h), None);
        // Two lines.
        e.newline();
        e.type_text("echo");
        assert_eq!(shown(&mut s, &e, &mut h), None);
    }

    #[test]
    fn looked_up_again_only_on_a_change() {
        let (_d, mut h) = history("change", &["make build"]);
        let mut s = Suggest::default();
        let mut e = typed("make");
        assert_eq!(shown(&mut s, &e, &mut h), Some(" build"));
        // A stale lookup shows nothing until refreshed.
        e.type_text(" t");
        assert_eq!(s.tail(&e, false, false, &h), None);
        assert_eq!(shown(&mut s, &e, &mut h), None);
        // A command recorded meanwhile (a new generation) is found.
        h.record("make test");
        assert_eq!(s.tail(&e, false, false, &h), None);
        assert_eq!(shown(&mut s, &e, &mut h), Some("est"));
        // Dropped (every window minimized): nothing shows, and the next
        // refresh loads it again.
        h.unload();
        assert_eq!(s.tail(&e, false, false, &h), None);
        assert_eq!(shown(&mut s, &e, &mut h), Some("est"));
    }

    #[test]
    fn accepting_whole_and_by_word() {
        let (_d, mut h) = history("accept", &[r"cd C:\Program Files\x && ls -la"]);
        let mut s = Suggest::default();
        let mut e = typed("cd");
        // By word: a path is one word (spaces split it), each one undo step.
        assert!(accept(&mut s, &mut e, false, false, &mut h, true));
        assert_eq!(e.text(), r"cd C:\Program");
        assert!(accept(&mut s, &mut e, false, false, &mut h, true));
        assert_eq!(e.text(), r"cd C:\Program Files\x");
        e.undo();
        assert_eq!(e.text(), r"cd C:\Program");
        // Whole.
        assert!(accept(&mut s, &mut e, false, false, &mut h, false));
        assert_eq!(e.text(), r"cd C:\Program Files\x && ls -la");
        // Nothing left: the key does its usual thing.
        assert!(!accept(&mut s, &mut e, false, false, &mut h, false));
        // Not with the cursor before the end.
        let mut e = typed("cd");
        e.left(false, false);
        assert!(!accept(&mut s, &mut e, false, false, &mut h, false));
        assert_eq!(e.text(), "cd");
    }

    #[test]
    fn a_multi_line_entry() {
        let (_d, mut h) = history("multi", &["for x in 1 2\ndo echo $x\ndone"]);
        let mut s = Suggest::default();
        let mut e = typed("for x");
        assert_eq!(shown(&mut s, &e, &mut h), Some(" in 1 2\ndo echo $x\ndone"));
        // A word stops at the line's end; at a line break the rest is taken.
        assert_eq!(next_word(" in 1 2\ndo"), " in");
        assert_eq!(next_word("\ndo echo"), "\ndo echo");
        assert!(accept(&mut s, &mut e, false, false, &mut h, false));
        assert_eq!(e.text(), "for x in 1 2\ndo echo $x\ndone");
    }

    #[test]
    fn next_word_skips_separators_first() {
        assert_eq!(next_word(" --shutdown now"), " --shutdown");
        assert_eq!(next_word("tatus"), "tatus");
        assert_eq!(next_word(" | grep x"), " | grep");
        assert_eq!(next_word("  "), "  ");
    }
}
