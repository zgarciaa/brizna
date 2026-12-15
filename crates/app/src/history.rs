//! Command history for the editor: the commands submitted in any pane,
//! persisted in `%LOCALAPPDATA%\brizna\history` and walked with Up / Down
//! filtered by the text typed before the walk began.
//!
//! The file is UTF-8, one record per entry: the command with `\` written as
//! `\\` and a line break as `\n`, then a real `\n`. Every submit appends one
//! record with one write to a handle opened with `FILE_APPEND_DATA` only, so
//! two processes appending at once interleave whole records. When the file
//! passes its cap (`Limits`) by a quarter it is rewritten without its oldest
//! entries and duplicates; the rewriting process holds the file without
//! write sharing meanwhile, so an append waits instead of landing in the
//! file being replaced.
//!
//! Nothing is read at startup: the first Up in any pane loads the file into
//! one `String` with the entries back to back (oldest first, each one only
//! at its newest position) and a `Vec<u32>` of their end offsets, shared by
//! every pane of the process. It is dropped when every window is minimized
//! and loaded again on the next Up.

use crate::editor::Editor;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How much history is kept, in memory and in the file.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub entries: usize,
    pub bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { entries: 10_000, bytes: 1 << 20 }
    }
}

impl Limits {
    /// The file is rewritten past these: the cap plus a quarter.
    fn over(self, records: usize, bytes: u64) -> bool {
        records > self.entries + self.entries / 4 || bytes > (self.bytes + self.bytes / 4) as u64
    }
}

/// Longer commands are not recorded: a pasted script is not something to
/// recall, and one near the byte cap would push every other entry out.
const MAX_ENTRY: usize = 64 * 1024;

/// `ERROR_SHARING_VIOLATION`: another process is rewriting the file.
const SHARING_VIOLATION: i32 = 32;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_DELETE: u32 = 4;

/// Appends `cmd` as one record to `out`.
fn escape(cmd: &str, out: &mut Vec<u8>) {
    for b in cmd.bytes() {
        match b {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b => out.push(b),
        }
    }
    out.push(b'\n');
}

/// Appends the command a record (without its `\n`) holds to `out`. A `\`
/// before anything but `\` or `n` is kept as written.
fn unescape(rec: &str, out: &mut String) {
    let mut chars = rec.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('\\') => out.push('\\'),
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
}

/// The history in memory: unique entries, oldest first.
#[derive(Debug, Default)]
pub struct Entries {
    text: String,
    ends: Vec<u32>,
}

impl Entries {
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    fn start(&self, i: usize) -> usize {
        if i == 0 { 0 } else { self.ends[i - 1] as usize }
    }

    /// Entry `i`, 0 the oldest.
    pub fn get(&self, i: usize) -> &str {
        &self.text[self.start(i)..self.ends[i] as usize]
    }

    /// Heap bytes held.
    pub fn heap_bytes(&self) -> usize {
        self.text.capacity() + self.ends.capacity() * size_of::<u32>()
    }

    /// Parses a history file: each command once, at its newest position,
    /// and only the newest that fit `limits`. Returns them and the number
    /// of records the file had.
    fn parse(data: &[u8], limits: Limits) -> (Self, usize) {
        let data = String::from_utf8_lossy(data);
        // Every record unescaped, back to back.
        let mut all = String::with_capacity(data.len());
        let mut all_ends = Vec::new();
        for rec in data.split('\n') {
            let rec = rec.strip_suffix('\r').unwrap_or(rec);
            if rec.is_empty() {
                continue;
            }
            unescape(rec, &mut all);
            all_ends.push(all.len());
        }
        let records = all_ends.len();
        // Newest first: the first time a command is seen is its newest.
        let mut seen = std::collections::HashSet::with_capacity(records.min(limits.entries));
        let mut keep = Vec::with_capacity(records.min(limits.entries));
        let mut bytes = 0;
        for i in (0..records).rev() {
            let cmd = &all[if i == 0 { 0 } else { all_ends[i - 1] }..all_ends[i]];
            if keep.len() == limits.entries || bytes + cmd.len() > limits.bytes {
                break;
            }
            if seen.insert(cmd) {
                bytes += cmd.len();
                keep.push(cmd);
            }
        }
        let mut e = Entries { text: String::with_capacity(bytes + 4096), ends: Vec::with_capacity(keep.len() + 128) };
        for cmd in keep.iter().rev() {
            e.text.push_str(cmd);
            e.ends.push(e.text.len() as u32);
        }
        (e, records)
    }

    /// Removes entry `i`.
    fn remove(&mut self, i: usize) {
        let (start, end) = (self.start(i), self.ends[i] as usize);
        let n = (end - start) as u32;
        self.text.replace_range(start..end, "");
        self.ends.remove(i);
        for e in &mut self.ends[i..] {
            *e -= n;
        }
    }

    /// Drops the `n` oldest entries.
    fn drop_oldest(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        let cut = self.ends[n - 1];
        self.text.replace_range(..cut as usize, "");
        self.ends.drain(..n);
        for e in &mut self.ends {
            *e -= cut;
        }
    }

    /// Adds `cmd` as the newest entry, removing an older copy of it, and
    /// drops the oldest past `limits`. Grows by an eighth at a time, not by
    /// doubling.
    fn push(&mut self, cmd: &str, limits: Limits) {
        if let Some(i) = (0..self.len()).rev().find(|&i| self.get(i) == cmd) {
            self.remove(i);
        }
        if self.text.capacity() - self.text.len() < cmd.len() {
            self.text.reserve_exact(cmd.len() + self.text.len() / 8 + 1024);
        }
        if self.ends.len() == self.ends.capacity() {
            self.ends.reserve_exact(self.ends.len() / 8 + 64);
        }
        self.text.push_str(cmd);
        self.ends.push(self.text.len() as u32);
        let mut n = self.len().saturating_sub(limits.entries);
        while n < self.len() && self.text.len() - self.start(n) > limits.bytes {
            n += 1;
        }
        self.drop_oldest(n);
    }

    /// Whether entry `i` is one a walk with `prefix` shows: it starts with
    /// it and is not just it (that would show no change).
    fn matches(&self, i: usize, prefix: &str) -> bool {
        let e = self.get(i);
        e.len() > prefix.len() && e.starts_with(prefix)
    }

    /// The newest entry before `before` that a walk with `prefix` shows.
    pub fn older(&self, prefix: &str, before: usize) -> Option<usize> {
        (0..before.min(self.len())).rev().find(|&i| self.matches(i, prefix))
    }

    /// The oldest entry after `after` that a walk with `prefix` shows.
    pub fn newer(&self, prefix: &str, after: usize) -> Option<usize> {
        (after + 1..self.len()).find(|&i| self.matches(i, prefix))
    }
}

/// Opens `path` for appending, creating it (and its directory), waiting
/// while another process rewrites it.
fn open_append(path: &Path) -> io::Result<File> {
    let mut tries = 0;
    loop {
        match OpenOptions::new().append(true).create(true).open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && tries == 0 => {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
            }
            Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) && tries < 200 => {
                std::thread::sleep(Duration::from_millis(1));
            }
            r => return r,
        }
        tries += 1;
    }
}

/// Appends `cmd` to the file as one write. Returns the file's length after.
fn append(path: &Path, cmd: &str, buf: &mut Vec<u8>) -> io::Result<u64> {
    buf.clear();
    escape(cmd, buf);
    let mut f = open_append(path)?;
    f.write_all(buf)?;
    Ok(f.metadata()?.len())
}

/// Rewrites the file with the entries `Entries::parse` keeps, through a
/// temporary file renamed over it. Returns the records it now has, or
/// `None` when another process holds the file (an append in progress or
/// another rewrite): the next append tries again.
fn compact(path: &Path, limits: Limits) -> io::Result<Option<usize>> {
    // No write sharing: appends wait (`open_append`) until the rename.
    let mut f = match OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE).open(path) {
        Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => return Ok(None),
        r => r?,
    };
    let mut data = Vec::new();
    f.read_to_end(&mut data)?;
    let (entries, _) = Entries::parse(&data, limits);
    let mut out = Vec::with_capacity(entries.text.len() + entries.len() * 2);
    for i in 0..entries.len() {
        escape(entries.get(i), &mut out);
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, &out)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    drop(f);
    Ok(Some(entries.len()))
}

/// The process's history, shared by every window and pane.
#[derive(Debug, Default)]
pub struct History {
    path: Option<PathBuf>,
    limits: Limits,
    entries: Option<Entries>,
    /// Records in the file: counted at the last load or rewrite, plus this
    /// process's appends since (other processes' are not counted).
    file_records: Option<usize>,
    /// Changes whenever entry indices may have (a load, a record, an
    /// unload): a walk from another generation is over.
    generation: u64,
    /// How long the last load took.
    pub last_load: Duration,
    /// Reused for each record written.
    buf: Vec<u8>,
}

impl History {
    pub fn new(path: Option<PathBuf>, limits: Limits) -> Self {
        Self { path, limits, ..Default::default() }
    }

    /// `BRIZNA_HISTORY` if set (`xtask` points it into its own directory),
    /// else `%LOCALAPPDATA%\brizna\history`.
    pub fn default_path() -> Option<PathBuf> {
        std::env::var_os("BRIZNA_HISTORY").map(PathBuf::from).or_else(|| {
            std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(brizna_config::APP_NAME).join("history"))
        })
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The entries, if loaded.
    pub fn loaded(&self) -> Option<&Entries> {
        self.entries.as_ref()
    }

    /// The entries, read from the file first if they are not loaded. A
    /// missing file is an empty history; another error is logged and gives
    /// one too (tried again after the next unload).
    pub fn load(&mut self) -> &Entries {
        if self.entries.is_none() {
            brizna_trace::span!("history load");
            let t0 = Instant::now();
            let data = match self.path.as_deref().map(std::fs::read) {
                Some(Ok(d)) => d,
                Some(Err(e)) if e.kind() != io::ErrorKind::NotFound => {
                    eprintln!("history: read: {e}");
                    Vec::new()
                }
                _ => Vec::new(),
            };
            let (entries, records) = Entries::parse(&data, self.limits);
            self.file_records = Some(records);
            if self.limits.over(records, data.len() as u64) {
                self.compact();
            }
            self.last_load = t0.elapsed();
            self.entries = Some(entries);
            self.generation += 1;
        }
        self.entries.as_ref().unwrap_or_else(|| unreachable!())
    }

    /// Frees the entries (every window minimized); the next `load` reads
    /// the file again.
    pub fn unload(&mut self) {
        if self.entries.take().is_some() {
            self.generation += 1;
        }
    }

    /// Records a submitted command: in memory if loaded, and appended to
    /// the file. Blank commands, those starting with a space (as bash's
    /// `ignorespace`) and those over `MAX_ENTRY` are not.
    pub fn record(&mut self, cmd: &str) {
        if cmd.trim().is_empty() || cmd.starts_with(' ') || cmd.len() > MAX_ENTRY {
            return;
        }
        if let Some(e) = &mut self.entries {
            e.push(cmd, self.limits);
            self.generation += 1;
        }
        let Some(path) = self.path.as_deref() else { return };
        match append(path, cmd, &mut self.buf) {
            Ok(len) => {
                let records = self.file_records.map(|n| n + 1);
                self.file_records = records;
                if self.limits.over(records.unwrap_or(0), len) {
                    self.compact();
                }
            }
            Err(e) => eprintln!("history: append: {e}"),
        }
        if self.buf.capacity() > 4096 {
            self.buf = Vec::new();
        }
    }

    fn compact(&mut self) {
        let Some(path) = self.path.as_deref() else { return };
        match compact(path, self.limits) {
            Ok(Some(n)) => self.file_records = Some(n),
            Ok(None) => {}
            Err(e) => eprintln!("history: rewrite: {e}"),
        }
    }
}

/// An Up / Down walk through the history in one editor.
#[derive(Debug, Default)]
pub struct Walk {
    /// The text typed before the walk began; the entries shown start with
    /// it, and Down past the newest gives it back.
    prefix: String,
    /// The entry shown, `None` for the typed text (or an entry from before
    /// the history changed: the next Up starts from the newest again).
    at: Option<usize>,
    /// The buffer holds an entry: the editor's last undo step is the walk's.
    recalled: bool,
    /// The editor's revision after the walk's last step: any other means an
    /// edit (or a submit) ended the walk.
    revision: u64,
    /// The history's generation then: any other means its indices moved.
    generation: u64,
}

/// Up (`up`) at the editor's first line or Down at its last: the next
/// older or newer entry that starts with the text typed before the walk
/// began (and is not just it); Down past the newest gives that text back.
/// Up with no walk going begins one, loading the history if it is not
/// loaded; Down with none does nothing. Any edit ends a walk (the editor's
/// revision moves); when the history changes under it (a command recorded
/// in another pane, a reload) it keeps its prefix and the next Up starts
/// from the newest. The whole walk is one undo step. Returns whether the
/// buffer changed.
pub fn walk_step(walk: &mut Option<Walk>, editor: &mut Editor, history: &mut History, up: bool) -> bool {
    match walk.as_mut().filter(|k| k.revision == editor.revision()) {
        Some(k) if k.generation != history.generation() => k.at = None,
        Some(_) => {}
        None if !up => return false,
        None => {
            let k = walk.get_or_insert_with(Walk::default);
            k.prefix.clear();
            k.prefix.push_str(editor.text());
            (k.at, k.recalled) = (None, false);
        }
    }
    let Some(k) = walk.as_mut() else { return false };
    let entries = history.load();
    let next = match (up, k.at) {
        (true, at) => entries.older(&k.prefix, at.unwrap_or(entries.len())).map(Some),
        (false, Some(at)) => Some(entries.newer(&k.prefix, at)),
        (false, None) => None,
    };
    if let Some(next) = next {
        editor.recall(next.map_or(k.prefix.as_str(), |i| entries.get(i)), k.recalled);
        (k.at, k.recalled) = (next, next.is_some());
    }
    k.revision = editor.revision();
    k.generation = history.generation();
    next.is_some()
}

/// Whether a walk shows an entry in `editor` (no edit since its last step).
pub fn walk_showing(walk: &Option<Walk>, editor: &Editor) -> bool {
    walk.as_ref().is_some_and(|k| k.revision == editor.revision() && k.recalled)
}

/// Esc while a walk shows an entry: the typed text comes back and the walk
/// ends. Returns `false` (Esc does what it does without a walk) otherwise.
pub fn walk_escape(walk: &mut Option<Walk>, editor: &mut Editor) -> bool {
    let showing = walk_showing(walk, editor);
    if let Some(k) = walk.take_if(|_| showing) {
        editor.recall(&k.prefix, true);
    }
    showing
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("brizna-history-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("history")
    }

    fn all(e: &Entries) -> Vec<&str> {
        (0..e.len()).map(|i| e.get(i)).collect()
    }

    #[test]
    fn escaping_round_trip() {
        for cmd in ["ls", r"cd C:\Users\me", "a\nb", r"echo \n is not a break", "\\", "\\\n\\n", "日本 👨\u{200d}👩"]
        {
            let mut rec = Vec::new();
            escape(cmd, &mut rec);
            assert_eq!(rec.iter().filter(|&&b| b == b'\n').count(), 1, "{cmd:?}");
            assert_eq!(rec.last(), Some(&b'\n'));
            let mut back = String::new();
            unescape(std::str::from_utf8(&rec[..rec.len() - 1]).unwrap(), &mut back);
            assert_eq!(back, cmd);
        }
        // A file edited by hand: CRLF and an unknown escape are kept.
        let (e, records) = Entries::parse(b"one\r\n\\t\\\n\n", Limits::default());
        assert_eq!((all(&e), records), (vec!["one", "\\t\\"], 2));
    }

    #[test]
    fn duplicates_stay_at_their_newest_position() {
        let (mut e, records) = Entries::parse(b"a\nb\na\nc\nb\n", Limits::default());
        assert_eq!((all(&e), records), (vec!["a", "c", "b"], 5));
        e.push("a", Limits::default());
        assert_eq!(all(&e), ["c", "b", "a"]);
        e.push("d", Limits::default());
        assert_eq!(all(&e), ["c", "b", "a", "d"]);
    }

    #[test]
    fn prefix_walk() {
        let (e, _) =
            Entries::parse(b"git status\nls\ngit log\ngit\ncargo test\ngit log --oneline\n", Limits::default());
        // Newest first among those starting with the prefix, never the
        // prefix itself.
        let mut seen = Vec::new();
        let mut at = e.len();
        while let Some(i) = e.older("git", at) {
            seen.push(e.get(i));
            at = i;
        }
        assert_eq!(seen, ["git log --oneline", "git log", "git status"]);
        // Past the oldest: nothing; back down to the newest, then past it.
        assert_eq!(e.older("git", at), None);
        let mut back = Vec::new();
        while let Some(i) = e.newer("git", at) {
            back.push(e.get(i));
            at = i;
        }
        assert_eq!(back, ["git log", "git log --oneline"]);
        assert_eq!(e.newer("git", at), None);
        // An empty prefix walks everything.
        assert_eq!(e.older("", e.len()).map(|i| e.get(i)), Some("git log --oneline"));
        assert_eq!(e.older("nope", e.len()), None);
    }

    /// A history with `cmds` in a file, loaded on the first Up.
    fn history_of(name: &str, cmds: &[&str]) -> (History, PathBuf) {
        let path = temp(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut data = Vec::new();
        for c in cmds {
            escape(c, &mut data);
        }
        std::fs::write(&path, data).unwrap();
        (History::new(Some(path.clone()), Limits::default()), path)
    }

    fn typed(text: &str) -> Editor {
        let mut e = Editor::default();
        e.type_text(text);
        e
    }

    #[test]
    fn walking_the_history_in_the_editor() {
        let (mut h, path) = history_of("walk", &["git status", "ls", "git log", "git status", "git push", "cargo b"]);
        let (mut walk, mut e) = (None, typed("git"));
        // Down with no walk: nothing (and nothing loaded).
        assert!(!walk_step(&mut walk, &mut e, &mut h, false));
        assert!(h.loaded().is_none());
        // Up: newest first, the duplicate once, at its newest position.
        let mut seen = Vec::new();
        while walk_step(&mut walk, &mut e, &mut h, true) {
            seen.push(e.text().to_string());
        }
        assert_eq!(seen, ["git push", "git status", "git log"]);
        // Past the oldest, the oldest stays.
        assert_eq!(e.text(), "git log");
        // Down back to the newest, then the typed text.
        assert!(walk_step(&mut walk, &mut e, &mut h, false));
        assert!(walk_step(&mut walk, &mut e, &mut h, false));
        assert_eq!(e.text(), "git push");
        assert!(walk_step(&mut walk, &mut e, &mut h, false));
        assert_eq!((e.text(), e.cursor()), ("git", 3));
        assert!(!walk_step(&mut walk, &mut e, &mut h, false));
        // Esc restores the typed text; without a walk it does nothing here.
        walk_step(&mut walk, &mut e, &mut h, true);
        walk_step(&mut walk, &mut e, &mut h, true);
        assert_eq!(e.text(), "git status");
        assert!(walk_escape(&mut walk, &mut e));
        assert_eq!(e.text(), "git");
        assert!(!walk_escape(&mut walk, &mut e));
        // The walk is one undo step back to the typed text.
        walk_step(&mut walk, &mut e, &mut h, true);
        walk_step(&mut walk, &mut e, &mut h, true);
        assert!(e.undo());
        assert_eq!(e.text(), "git");
        // An edit ends the walk: the next Up filters by the new text.
        walk_step(&mut walk, &mut e, &mut h, true);
        assert_eq!(e.text(), "git push");
        e.backspace(true);
        e.type_text("st");
        assert_eq!(e.text(), "git st");
        assert!(walk_step(&mut walk, &mut e, &mut h, true));
        assert_eq!(e.text(), "git status");
        assert!(!walk_step(&mut walk, &mut e, &mut h, true));
        // A command recorded meanwhile (another pane) ends it too.
        h.record("git stash");
        assert!(walk_step(&mut walk, &mut e, &mut h, true));
        assert_eq!(e.text(), "git stash");
        // An empty buffer walks everything.
        let (mut walk, mut e) = (None, Editor::default());
        walk_step(&mut walk, &mut e, &mut h, true);
        assert_eq!(e.text(), "git stash");
        walk_step(&mut walk, &mut e, &mut h, true);
        assert_eq!(e.text(), "cargo b");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_cap() {
        let limits = Limits { entries: 3, bytes: 12 };
        // On load: the newest that fit.
        let (e, records) = Entries::parse(b"aaaa\nbbbb\ncc\ndd\nee\n", limits);
        assert_eq!((all(&e), records), (vec!["cc", "dd", "ee"], 5));
        let (e, _) = Entries::parse(b"aaaa\nbbbbbbbb\ncccc\n", limits);
        assert_eq!(all(&e), ["bbbbbbbb", "cccc"]);
        // On push: the oldest go.
        let mut e = Entries::default();
        for c in ["1", "2", "3", "4"] {
            e.push(c, limits);
        }
        assert_eq!(all(&e), ["2", "3", "4"]);
        e.push("01234567890", limits);
        assert_eq!(all(&e), ["4", "01234567890"]);
        // The file: rewritten past the cap plus a quarter, newest kept.
        let path = temp("cap");
        let limits = Limits { entries: 8, bytes: 1 << 20 };
        let mut h = History::new(Some(path.clone()), limits);
        h.load();
        for i in 0..10 {
            h.record(&format!("cmd {i}"));
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 10);
        h.record("cmd 10");
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().collect::<Vec<_>>(), (3..=10).map(|i| format!("cmd {i}")).collect::<Vec<_>>());
        assert_eq!(all(h.loaded().unwrap()), (3..=10).map(|i| format!("cmd {i}")).collect::<Vec<_>>());
        // Not recorded: blank, a leading space, too long.
        h.record("  ");
        h.record(" secret");
        h.record(&"x".repeat(MAX_ENTRY + 1));
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 8);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn nothing_is_read_before_the_first_load() {
        let path = temp("lazy");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "old\n").unwrap();
        let mut h = History::new(Some(path.clone()), Limits::default());
        h.record("new");
        assert!(h.loaded().is_none());
        assert_eq!(all(h.load()), ["old", "new"]);
        let g = h.generation();
        h.unload();
        assert!(h.loaded().is_none() && h.generation() != g);
        assert_eq!(all(h.load()), ["old", "new"]);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Two writers (separate handles, as two processes have) append to one
    /// file at once, and rewrite it past a small cap: no record is torn and
    /// none is lost, so what each writer has left in the file is a gapless
    /// run of its newest commands.
    #[test]
    fn two_writers_append_to_one_file() {
        let path = temp("writers");
        const N: usize = 600;
        let writers: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|name| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let mut h = History::new(Some(path), Limits { entries: 200, bytes: 1 << 20 });
                    h.load();
                    for i in 0..N {
                        h.record(&format!("{name} {i:04} {}", "x".repeat(i % 40)));
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let mut runs: [Vec<usize>; 2] = Default::default();
        for line in text.lines() {
            let (name, rest) = line.split_once(' ').unwrap();
            let (i, xs) = rest.split_once(' ').unwrap();
            let i: usize = i.parse().unwrap();
            assert_eq!(xs, "x".repeat(i % 40), "torn record {line:?}");
            runs[usize::from(name == "b")].push(i);
        }
        for run in &runs {
            assert_eq!(run.last(), Some(&(N - 1)));
            assert!(run.windows(2).all(|w| w[1] == w[0] + 1), "a lost entry: {run:?}");
        }
        let kept = runs[0].len() + runs[1].len();
        // Rewritten (it would hold all 2N otherwise), never below the cap.
        assert!((200..N).contains(&kept), "{kept} records");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn ten_thousand_entries_load_within_budget() {
        let mut data = Vec::new();
        for i in 0..10_000 {
            escape(&format!("git commit -m \"change number {i}\" --quiet"), &mut data);
        }
        let t0 = Instant::now();
        let (e, _) = Entries::parse(&data, Limits::default());
        let took = t0.elapsed();
        assert_eq!(e.len(), 10_000);
        assert!(e.heap_bytes() < 1 << 20, "{} bytes", e.heap_bytes());
        // Debug builds are slower; the release number is in mem-bench.
        assert!(took < Duration::from_millis(if cfg!(debug_assertions) { 200 } else { 20 }), "{took:?}");
    }
}
