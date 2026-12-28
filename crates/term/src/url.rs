//! Plain URLs in text (the links no OSC 8 marked): `https://`, `http://`
//! and `file://` followed by URL chars, as Alacritty's default hint
//! matches them, trimmed of trailing punctuation and of a closing bracket
//! the URL does not open.

use std::ops::Range;

const SCHEMES: [&str; 3] = ["https://", "http://", "file://"];
/// Longest URL found, in bytes: past it the text is not a URL anyone typed.
const MAX_URL: usize = 4096;

/// Chars that end a URL: whitespace, controls and `<>"{}|\^⟨⟩` and the
/// backtick (Alacritty's set).
fn ends_url(c: char) -> bool {
    c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`' | '⟨' | '⟩')
}

/// The byte range of the URL in `text` that holds byte `at`, if any.
pub fn find_at(text: &str, at: usize) -> Option<Range<usize>> {
    let mut from = 0;
    while let Some(r) = next(text, from) {
        if r.start > at {
            return None;
        }
        if at < r.end {
            return Some(r);
        }
        from = r.end;
    }
    None
}

/// The first URL in `text` at or after byte `from`.
pub fn next(text: &str, from: usize) -> Option<Range<usize>> {
    let bytes = text.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        // Schemes start with `h` or `f`, either case.
        let Some(k) = bytes[i..].iter().position(|b| matches!(b | 0x20, b'h' | b'f')) else { break };
        let start = i + k;
        i = start + 1;
        let Some(scheme) = SCHEMES.iter().find(|s| {
            bytes.len() >= start + s.len() && bytes[start..start + s.len()].eq_ignore_ascii_case(s.as_bytes())
        }) else {
            continue;
        };
        // Inside a word (`xhttps://`) is not a URL.
        if text[..start].chars().next_back().is_some_and(|c| c.is_alphanumeric()) {
            continue;
        }
        let body = start + scheme.len();
        let mut end = text[body..].find(ends_url).map_or(text.len(), |n| body + n);
        end = trim(&text[start..end]) + start;
        if end > body && end - start <= MAX_URL {
            return Some(start..end);
        }
        i = end.max(body);
    }
    None
}

/// The length of `url` without trailing `.,;:!?'` and without closing
/// `)` or `]` it does not open.
pub(crate) fn trim(url: &str) -> usize {
    let mut s = url;
    loop {
        let Some(last) = s.chars().next_back() else { return 0 };
        let unopened = |open: char, close: char| s.matches(close).count() > s.matches(open).count();
        let cut = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' => true,
            ')' => unopened('(', ')'),
            ']' => unopened('[', ']'),
            _ => false,
        };
        if !cut {
            return s.len();
        }
        s = &s[..s.len() - last.len_utf8()];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(text: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(r) = next(text, from) {
            out.push(&text[r.clone()]);
            from = r.end;
        }
        out
    }

    #[test]
    fn finds_urls_with_ports_queries_and_fragments() {
        assert_eq!(urls("see https://example.com/a/b for more"), ["https://example.com/a/b"]);
        assert_eq!(urls("http://localhost:8080/x?a=1&b=2#top"), ["http://localhost:8080/x?a=1&b=2#top"]);
        assert_eq!(urls("file:///C:/Users/x/a.txt and HTTPS://X.ORG"), ["file:///C:/Users/x/a.txt", "HTTPS://X.ORG"]);
        assert_eq!(urls("two: https://a.io https://b.io"), ["https://a.io", "https://b.io"]);
        assert_eq!(urls("ünïcode https://例え.jp/パス ok"), ["https://例え.jp/パス"]);
    }

    #[test]
    fn trims_punctuation_and_brackets_it_does_not_open() {
        assert_eq!(urls("Go to https://x.org/a."), ["https://x.org/a"]);
        assert_eq!(urls("(see https://x.org/a), then"), ["https://x.org/a"]);
        assert_eq!(
            urls("https://en.wikipedia.org/wiki/Rust_(language)"),
            ["https://en.wikipedia.org/wiki/Rust_(language)"]
        );
        assert_eq!(urls("[docs](https://x.org/d) and [x]"), ["https://x.org/d"]);
        assert_eq!(urls("https://x.org/?q=[1]]"), ["https://x.org/?q=[1]"]);
        assert_eq!(urls("Really?! https://x.org/!?"), ["https://x.org/"]);
        assert_eq!(urls("'https://x.org/a' and \"https://y.org\""), ["https://x.org/a", "https://y.org"]);
        assert_eq!(urls("<https://x.org/a>"), ["https://x.org/a"]);
        assert_eq!(urls("`https://x.org/code`"), ["https://x.org/code"]);
    }

    #[test]
    fn not_urls() {
        assert_eq!(urls("https:// and http:/x and ftp://x"), Vec::<&str>::new());
        assert_eq!(urls("xhttps://x.org"), Vec::<&str>::new());
        assert_eq!(urls("https://."), Vec::<&str>::new());
        assert_eq!(urls("hhhfff"), Vec::<&str>::new());
    }

    #[test]
    fn find_at_picks_the_url_under_a_byte() {
        let t = "a https://x.io b http://y.io";
        assert_eq!(find_at(t, 0), None);
        assert_eq!(find_at(t, 2), Some(2..14));
        assert_eq!(find_at(t, 13), Some(2..14));
        assert_eq!(find_at(t, 14), None);
        assert_eq!(find_at(t, 20).map(|r| &t[r]), Some("http://y.io"));
    }
}
