//! Hyperlinks: OSC 8 links stored in the cells' 16-bit `link` field.
//!
//! A link is its `id` parameter and its URI, kept as one key string
//! (`id`, `\x1f`, `uri`). Link ids are local to a table, as style ids are:
//! the screens share the terminal's `LinkTable` (mark-and-sweep, collected
//! with the styles and clusters), and each scrollback page maps its own ids
//! to entries of the scrollback's `LinkStore` (remapped when a row is copied
//! in, kept while the page is cold). A store entry counts the pages that
//! hold it and is freed with the last one, so a link repeated over many
//! pages is stored once. Id 0 is "no link".
//!
//! ConPTY rewrites the `id` parameter on the way: an explicit `id=7` arrives
//! as `id=u-7%<hash>` (the same for the same id and URI), and a link without
//! one gets an id of its own at every occurrence (`<n>-<m>`). The id is kept
//! opaque, except that those synthesized ids are dropped, so repeats of a
//! link without an id share one entry (and hover as one link, as WezTerm
//! treats links with equal parameters and URI).

use crate::grapheme::{GraphemeTable, hash};
use std::collections::HashMap;

/// Separates the id from the URI in a key; neither may hold control chars.
const SEP: char = '\u{1f}';
/// Longest URI kept, in bytes. vte cuts OSC strings at 1 KiB anyway
/// (`MAX_OSC_RAW`), so this is a bound for other paths.
pub const MAX_URI: usize = 2048;
/// vte's OSC buffer and parameter limits (`vte` 0.15 without `std`): a
/// string that reaches them was cut, and its link is dropped, not stored
/// cut.
pub(crate) const OSC_RAW_MAX: usize = 1024;
pub(crate) const OSC_PARAMS_MAX: usize = 16;

/// A hyperlink's parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link<'a> {
    /// The `id` parameter, opaque (`""` without one).
    pub id: &'a str,
    pub uri: &'a str,
}

impl<'a> Link<'a> {
    /// The link of a stored key.
    pub(crate) fn from_key(key: &'a str) -> Option<Self> {
        let (id, uri) = key.split_once(SEP)?;
        Some(Self { id, uri })
    }
}

/// Builds the key of the OSC 8 parameters `params` (`[b"8", options, uri
/// parts...]`, as vte splits them at `;`) into `out`. Returns `false` for a
/// close (an empty URI) and for a link that is not kept: a cut string, a URI
/// over `MAX_URI`, not UTF-8, with control chars or spaces, or without a
/// valid scheme.
pub(crate) fn osc8_key(params: &[&[u8]], out: &mut String) -> bool {
    out.clear();
    let Some((options, uri)) = params.get(1).zip(params.get(2..)) else { return false };
    let raw: usize = params.iter().map(|p| p.len()).sum();
    if uri.iter().all(|p| p.is_empty()) || raw >= OSC_RAW_MAX || params.len() >= OSC_PARAMS_MAX {
        return false;
    }
    let Ok(options) = std::str::from_utf8(options) else { return false };
    let id = options.split(':').find_map(|kv| kv.strip_prefix("id=")).unwrap_or("");
    if !synthesized(id) {
        out.push_str(id);
    }
    if out.chars().any(|c| c.is_control()) {
        return false;
    }
    out.push(SEP);
    let start = out.len();
    for (i, part) in uri.iter().enumerate() {
        let Ok(part) = std::str::from_utf8(part) else { return false };
        if i > 0 {
            out.push(';');
        }
        out.push_str(part);
    }
    let uri = &out[start..];
    uri.len() <= MAX_URI && !uri.chars().any(|c| c.is_control() || c == ' ') && has_scheme(uri)
}

/// An id ConPTY made up for a link that had none: `<digits>-<digits>`.
fn synthesized(id: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    id.split_once('-').is_some_and(|(a, b)| digits(a) && digits(b))
}

/// `scheme:` with a scheme of a letter and then letters, digits, `+`, `-`,
/// `.` (RFC 3986).
pub fn has_scheme(uri: &str) -> bool {
    let Some((scheme, _)) = uri.split_once(':') else { return false };
    let mut b = scheme.bytes();
    b.next().is_some_and(|c| c.is_ascii_alphabetic())
        && b.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.'))
}

/// The screens' links: keys with 16-bit ids, slot 0 unused.
pub struct LinkTable(GraphemeTable);

impl Default for LinkTable {
    fn default() -> Self {
        Self::new()
    }
}

impl LinkTable {
    pub fn new() -> Self {
        Self(GraphemeTable::with_cap(u16::MAX as usize + 1))
    }

    /// The id of `key`, inserting it if needed. `None` when full.
    pub(crate) fn intern(&mut self, key: &str) -> Option<u16> {
        self.0.intern(key).map(|id| id as u16)
    }

    /// The key of `id` (`""` for an unknown id).
    pub(crate) fn key(&self, id: u16) -> &str {
        self.0.get(id as u32)
    }

    /// Live links.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn slots(&self) -> usize {
        self.0.slots()
    }

    pub(crate) fn needs_gc(&self) -> bool {
        self.0.needs_gc()
    }

    /// Frees every id whose bit in `marked` is clear.
    pub(crate) fn sweep(&mut self, marked: &[u64]) {
        self.0.sweep(marked);
    }
}

/// The scrollback's links: keys counted by the pages that hold them.
/// Slot 0 is never used.
#[derive(Default)]
pub(crate) struct LinkStore {
    /// Freed slots hold `""` and are listed in `free`.
    keys: Vec<Box<str>>,
    /// Pages holding each key.
    refs: Vec<u32>,
    /// Key hash -> slot. On a (rare) collision the second key is stored
    /// again.
    lookup: HashMap<u64, u32>,
    free: Vec<u32>,
}

impl LinkStore {
    /// The slot of `key`, inserted if needed. A new slot holds no page
    /// yet: `acquire` it at once.
    pub(crate) fn intern(&mut self, key: &str) -> u32 {
        let h = hash(key);
        if let Some(&id) = self.lookup.get(&h)
            && *self.keys[id as usize] == *key
        {
            return id;
        }
        if self.keys.is_empty() {
            self.keys.push(Box::from(""));
            self.refs.push(0);
        }
        let id = match self.free.pop() {
            Some(id) => {
                self.keys[id as usize] = key.into();
                id
            }
            None => {
                self.keys.push(key.into());
                self.refs.push(0);
                (self.keys.len() - 1) as u32
            }
        };
        self.lookup.entry(h).or_insert(id);
        id
    }

    /// One more page holds `id`.
    pub(crate) fn acquire(&mut self, id: u32) {
        self.refs[id as usize] += 1;
    }

    /// A page holding `id` is gone: frees it with the last one.
    pub(crate) fn release(&mut self, id: u32) {
        let Some(r) = self.refs.get_mut(id as usize).filter(|r| **r > 0) else { return };
        *r -= 1;
        if *r == 0 {
            let key = std::mem::take(&mut self.keys[id as usize]);
            let h = hash(&key);
            if self.lookup.get(&h) == Some(&id) {
                self.lookup.remove(&h);
            }
            self.free.push(id);
        }
    }

    /// The key of `id` (`""` for a free or unknown slot).
    #[inline]
    pub(crate) fn key(&self, id: u32) -> &str {
        self.keys.get(id as usize).map_or("", |k| k)
    }

    /// Live keys.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.keys.len().saturating_sub(1) - self.free.len()
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.keys.capacity() * size_of::<Box<str>>()
            + self.keys.iter().map(|k| k.len()).sum::<usize>()
            + self.refs.capacity() * size_of::<u32>()
            + self.lookup.capacity() * (size_of::<(u64, u32)>() + 1)
            + self.free.capacity() * size_of::<u32>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(params: &[&[u8]]) -> Option<String> {
        let mut out = String::new();
        osc8_key(params, &mut out).then_some(out)
    }

    #[test]
    fn keys_of_osc8_parameters() {
        let k = key(&[b"8", b"", b"https://example.com/a"]).unwrap();
        assert_eq!(Link::from_key(&k), Some(Link { id: "", uri: "https://example.com/a" }));
        // The id among other options; the URI's own `;` come back.
        let k = key(&[b"8", b"foo=1:id=u-7%123", b"https://x.org/?a=1", b"b=2"]).unwrap();
        assert_eq!(Link::from_key(&k), Some(Link { id: "u-7%123", uri: "https://x.org/?a=1;b=2" }));
        // ConPTY's ids for links without one are dropped.
        let k = key(&[b"8", b"id=7052-3", b"file:///C:/x"]).unwrap();
        assert_eq!(Link::from_key(&k).map(|l| l.id), Some(""));
        // A close: no URI.
        assert_eq!(key(&[b"8", b"", b""]), None);
        assert_eq!(key(&[b"8", b"id=1", b""]), None);
        assert_eq!(key(&[b"8"]), None);
    }

    #[test]
    fn links_not_kept() {
        // No scheme, a bad scheme, a space or a control char.
        assert_eq!(key(&[b"8", b"", b"example.com"]), None);
        assert_eq!(key(&[b"8", b"", b"1http://x"]), None);
        assert_eq!(key(&[b"8", b"", b"http://a b"]), None);
        assert_eq!(key(&[b"8", b"", b"http://a\x07b"]), None);
        assert_eq!(key(&[b"8", b"id=\x01", b"http://x"]), None);
        // Not UTF-8.
        assert_eq!(key(&[b"8", b"", b"http://\xff"]), None);
        // Cut by vte: the raw string reached its buffer, or its parameters.
        let long = format!("https://x/{}", "a".repeat(OSC_RAW_MAX));
        assert_eq!(key(&[b"8", b"", long.as_bytes()]), None);
        let many: Vec<&[u8]> = std::iter::once(&b"8"[..]).chain(std::iter::repeat_n(&b"x:a"[..], 15)).collect();
        assert_eq!(key(&many), None);
        // Valid schemes.
        assert!(has_scheme("vscode-insiders+x.y:open"));
        assert!(!has_scheme(":x") && !has_scheme("no-colon"));
    }

    #[test]
    fn store_counts_pages() {
        let mut s = LinkStore::default();
        let a = s.intern("\u{1f}http://a");
        s.acquire(a);
        assert_eq!(s.intern("\u{1f}http://a"), a);
        s.acquire(a);
        s.release(a);
        assert_eq!((s.key(a), s.len()), ("\u{1f}http://a", 1));
        s.release(a);
        assert_eq!((s.key(a), s.len()), ("", 0));
        // The slot is reused, and found by its new key only.
        let b = s.intern("\u{1f}http://b");
        assert_eq!(b, a);
        s.acquire(b);
        assert_eq!(s.intern("\u{1f}http://b"), b);
        assert_ne!(s.intern("\u{1f}http://a"), b);
    }

    #[test]
    fn table_ids_fit_16_bits() {
        let mut t = LinkTable::new();
        let a = t.intern("\u{1f}http://a").unwrap();
        assert_eq!(t.intern("\u{1f}http://a"), Some(a));
        assert_ne!(a, 0);
        assert_eq!(t.key(a), "\u{1f}http://a");
        assert_eq!(t.key(999), "");
        assert_eq!(t.len(), 1);
    }
}
