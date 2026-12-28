//! What quick select offers in a line of text: URLs (`url.rs`), paths and
//! hashes, matched by hand. Where two overlap, the first of those kinds
//! wins.
//!
//! A path is rooted (`C:\…`, `\\server\…`, `/…`, `~/…`, `./…`), or relative
//! with a separator and a letter in it, or a file name with an extension and
//! a line (`main.rs:12`). It keeps its `:line:col`, and takes spaces only
//! when it is rooted and between quotes. A hash is a whole word of 7 to 64
//! hexadecimal digits, at least one of them 0–9.

use crate::url;
use std::ops::Range;

/// The byte ranges of every match in `text`, in order and apart, appended to
/// `out`.
pub fn find(text: &str, out: &mut Vec<Range<usize>>) {
    let mut at = 0;
    while let Some(u) = url::next(text, at) {
        plain(text, at..u.start, out);
        at = u.end;
        out.push(u);
    }
    plain(text, at..text.len(), out);
}

/// Chars that are never part of an unquoted path: blanks, quotes, list and
/// shell punctuation, and what draws frames and prompts (box drawing, blocks,
/// the Private Use Area).
fn breaks(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c, '"' | '\'' | '`' | '<' | '>' | '|' | ',' | ';' | '=' | '“' | '”' | '‘' | '’' | '«' | '»' | '→')
        || matches!(c, '\u{2500}'..='\u{259f}' | '\u{e000}'..='\u{f8ff}')
}

/// The paths and hashes in `text[span]`, where there is no URL.
fn plain(text: &str, span: Range<usize>, out: &mut Vec<Range<usize>>) {
    let mut i = span.start;
    while let Some(c) = text[i..span.end].chars().next() {
        if matches!(c, '"' | '\'' | '`')
            && let Some(r) = quoted(text, i..span.end, c)
        {
            i = r.end + 1;
            out.push(r);
            continue;
        }
        if breaks(c) || c == ':' {
            i += c.len_utf8();
            continue;
        }
        let end = word_end(text, i..span.end);
        match path(text, i..end, span.end) {
            Some(r) => {
                i = end.max(r.end);
                out.push(r);
            }
            None => {
                hashes(text, i..end, out);
                i = end;
            }
        }
    }
}

/// Where the word at the start of `span` ends: at a char no path has, at a
/// `:` other than a drive's, or between the halves of a Markdown link.
fn word_end(text: &str, span: Range<usize>) -> usize {
    let s = &text[span.clone()];
    let skip = s.len() - s.trim_start_matches(['(', '[', '{']).len();
    let from = skip + if drive(&s[skip..]) { 2 } else { 0 };
    let mut last = '\0';
    for (k, c) in s[from..].char_indices() {
        if breaks(c) || c == ':' || (last == ']' && c == '(') {
            return span.start + from + k;
        }
        last = c;
    }
    span.end
}

fn is_sep(c: char) -> bool {
    matches!(c, '/' | '\\')
}

/// `C:\` or `C:/`.
fn drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\')
}

/// The part of `s` after its root, if it has one.
fn root(s: &str) -> Option<&str> {
    if drive(s) {
        return Some(&s[3..]);
    }
    if let Some(r) = s.strip_prefix(r"\\") {
        return r.starts_with(char::is_alphanumeric).then_some(r);
    }
    if let Some(r) = s.strip_prefix('/') {
        return (!r.starts_with(is_sep)).then_some(r);
    }
    let r = s.strip_prefix('~').or_else(|| s.strip_prefix("..")).or_else(|| s.strip_prefix('.'))?;
    r.strip_prefix(is_sep)
}

/// The rooted path with spaces between the quote `q` that `span` starts with
/// and the next one, if that is what they hold.
fn quoted(text: &str, span: Range<usize>, q: char) -> Option<Range<usize>> {
    // An apostrophe opens nothing.
    if text[..span.start].chars().next_back().is_some_and(char::is_alphanumeric) {
        return None;
    }
    let start = span.start + 1;
    let inner = &text[start..span.end];
    let inner = &inner[..inner.find(q)?];
    let rest = root(inner)?;
    (inner.contains(' ') && !inner.ends_with(' ') && rest.starts_with(|c: char| c.is_alphanumeric() || c == '.'))
        .then_some(start..start + inner.len())
}

/// The path in the word `word`, with the `:line:col` after it (up to
/// `limit`), if it is one.
fn path(text: &str, word: Range<usize>, limit: usize) -> Option<Range<usize>> {
    let (mut start, mut end) = (word.start, word.end);
    // A bracket around it, not one of its own (`[id]/page.tsx`).
    while let Some((open, close)) =
        [('(', ')'), ('[', ']'), ('{', '}')].into_iter().find(|b| text[start..end].starts_with(b.0))
    {
        match text[start..end].find(close) {
            Some(k) if start + k + 1 < end => break,
            _ => start += open.len_utf8(),
        }
    }
    // A compiler's option: `-I/usr/include`.
    let s = &text[start..end];
    if s.starts_with('-') {
        let glued = s.len() > 2 && s.is_char_boundary(2) && root(&s[2..]).is_some();
        if !glued {
            return None;
        }
        start += 2;
    }
    // What comes after it: punctuation, a prompt's `$`, MSVC's `(line,col)`.
    loop {
        let s = &text[start..end];
        let mut n = url::trim(s);
        n = s[..n].trim_end_matches(['$', '#', '%']).len();
        if let Some(k) = s[..n].rfind('(') {
            let inside = &s[k + 1..n];
            let number = inside.trim_end_matches(')');
            let digits = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
            let next = text[end..].chars().next();
            if (!inside.contains(')') && (digits || inside.is_empty())) || (digits && next == Some(':')) {
                n = k;
            }
        }
        if n == s.len() {
            break;
        }
        end = start + n;
    }
    let s = &text[start..end];
    if s.contains(['*', '?']) || s.starts_with("...") || s.matches('{').count() != s.matches('}').count() {
        return None;
    }
    // Its line and column, only if nothing was cut between them and it.
    let line = if end == word.end { position(&text[..limit], end) } else { None };
    let before = text[..start].chars().next_back();
    let is = match root(s) {
        // Not `</div>`, nor an option such as `/c`.
        Some(rest) => {
            rest.contains(char::is_alphanumeric)
                && before != Some('<')
                && !(s.starts_with('/') && rest.chars().nth(1).is_none())
                || (drive(s) && rest.is_empty())
        }
        None if s.contains(is_sep) => relative(s) && !(before == Some('<') && s.ends_with('/')),
        None => line.is_some() && has_extension(s),
    };
    is.then(|| start..line.unwrap_or(end))
}

/// `s`, with a separator and no root, reads as a path: there is a letter in
/// it, it does not start with a separator (`\d+`, `//todo`), and it is not a
/// unit or an abbreviation (`MB/s`, `n/a`).
fn relative(s: &str) -> bool {
    let mut parts = s.split(is_sep);
    let first = parts.next().unwrap_or("");
    let second = parts.next().unwrap_or("");
    let short = parts.next().is_none() && second.chars().count() == 1;
    first.contains(char::is_alphanumeric) && s.contains(char::is_alphabetic) && !short
}

/// `main.rs`: a name, a dot and 1 to 8 letters or digits, a letter first.
fn has_extension(s: &str) -> bool {
    s.rsplit_once('.').is_some_and(|(name, ext)| {
        name.contains(char::is_alphanumeric)
            && ext.len() <= 8
            && ext.starts_with(|c: char| c.is_ascii_alphabetic())
            && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// The end of the `:line` or `:line:col` at byte `at`, if there is one.
/// `:1.25` and `:8a` are something else.
fn position(text: &str, at: usize) -> Option<usize> {
    let number = |at: usize| {
        let digits = text[at..].strip_prefix(':')?;
        let n = digits.bytes().take_while(u8::is_ascii_digit).count();
        let mut after = digits[n..].chars();
        let glued = match after.next() {
            Some('.') => after.next().is_some_and(|c| c.is_ascii_digit()),
            Some(c) => c.is_alphanumeric() || c == '_',
            None => false,
        };
        (n > 0 && !glued).then_some(at + 1 + n)
    };
    let line = number(at)?;
    Some(number(line).unwrap_or(line))
}

/// The hashes in `text[span]`.
fn hashes(text: &str, span: Range<usize>, out: &mut Vec<Range<usize>>) {
    // A UUID's groups are not hashes, nor the parts of a longer name.
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    let mut i = span.start;
    while i < span.end {
        let s = &text[i..span.end];
        let n = s.find(|c| !part(c)).unwrap_or(s.len());
        if n == 0 {
            i += s.chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let word = &s.as_bytes()[..n];
        if (7..=64).contains(&n)
            && word.iter().all(u8::is_ascii_hexdigit)
            && word.iter().any(u8::is_ascii_digit)
            && !decimal(text, i..i + n)
        {
            out.push(i..i + n);
        }
        i += n;
    }
}

/// The digits in `r` are a side of a number with decimals.
fn decimal(text: &str, r: Range<usize>) -> bool {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let (mut before, mut after) = (text[..r.start].chars().rev(), text[r.end..].chars());
    (before.next() == Some('.') && digit(before.next())) || (after.next() == Some('.') && digit(after.next()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<&str> {
        let mut out = Vec::new();
        find(text, &mut out);
        assert!(out.windows(2).all(|w| w[0].end <= w[1].start), "{text}: {out:?}");
        out.into_iter().map(|r| &text[r]).collect()
    }

    #[track_caller]
    fn none(text: &str) {
        assert_eq!(found(text), Vec::<&str>::new(), "{text}");
    }

    #[test]
    fn rooted_paths() {
        for p in [
            r"C:\Users\x\a.txt",
            "D:/src/app",
            r"C:\",
            r"\\server\share\f.txt",
            r"\\wsl.localhost\Ubuntu\home",
            "/etc/hosts",
            "/tmp",
            "/usr/lib/",
            "~/notes.md",
            "./build.sh",
            "../lib/a.c",
            r".\run.ps1",
            "~/.config/x",
            "/home/ñandú/例え.txt",
        ] {
            // Alone, inside a sentence and at its end, between brackets and
            // quotes, and before punctuation.
            assert_eq!(found(p), [p]);
            assert_eq!(found(&format!("see {p} now")), [p]);
            for (a, b) in [("(", ")"), ("[", "],"), ("\"", "\""), ("'", "':"), ("`", "`"), ("x=", ";"), ("in ", ", or")]
            {
                assert_eq!(found(&format!("{a}{p}{b}")), [p], "{a}{p}{b}");
            }
        }
        assert_eq!(found("open /etc/hosts."), ["/etc/hosts"]);
        assert_eq!(found("/usr/bin:/usr/local/bin"), ["/usr/bin", "/usr/local/bin"]);
        assert_eq!(found("scp me@host:/srv/a.tar ."), ["/srv/a.tar"]);
        assert_eq!(found("cc -I/usr/include -o x"), ["/usr/include"]);
        assert_eq!(found(r"PS C:\src\brizna> "), [r"C:\src\brizna"]);
        assert_eq!(found("me@host:~/src/app$ "), ["~/src/app"]);
        assert_eq!(found("│ /var/log/syslog │"), ["/var/log/syslog"]);
    }

    #[test]
    fn relative_paths() {
        assert_eq!(found("M  crates/app/src/app.rs"), ["crates/app/src/app.rs"]);
        assert_eq!(found(r"copy src\main.rs"), [r"src\main.rs"]);
        assert_eq!(found("a/src/x.rs b/src/x.rs"), ["a/src/x.rs", "b/src/x.rs"]);
        assert_eq!(found("├── target/debug/"), ["target/debug/"]);
        assert_eq!(found("[docs](docs/ROADMAP.md) (docs/x.md)"), ["docs/ROADMAP.md", "docs/x.md"]);
        assert_eq!(found("[docs/a.md](docs/b.md)"), ["docs/a.md", "docs/b.md"]);
        assert_eq!(found("app/[id]/page.tsx [id]/page.tsx"), ["app/[id]/page.tsx", "[id]/page.tsx"]);
        assert_eq!(found("lib/foo(1).txt"), ["lib/foo(1).txt"]);
        // Known: words with a slash between them are one too.
        assert_eq!(found("and/or"), ["and/or"]);
    }

    #[test]
    fn lines_and_columns() {
        assert_eq!(found("  --> src/main.rs:12:5"), ["src/main.rs:12:5"]);
        assert_eq!(found("src/main.rs:12:fn main() {"), ["src/main.rs:12"]);
        assert_eq!(found("src/main.rs:12:5:    let x"), ["src/main.rs:12:5"]);
        assert_eq!(found("main.rs:12: error"), ["main.rs:12"]);
        assert_eq!(found("(main.rs:12:7)"), ["main.rs:12:7"]);
        assert_eq!(found("at main.rs:12."), ["main.rs:12"]);
        assert_eq!(found(r"C:\a\b.rs:3:4, then"), [r"C:\a\b.rs:3:4"]);
        assert_eq!(found("nginx/web:1.25"), ["nginx/web"]);
        // MSVC and TypeScript.
        assert_eq!(found(r"src\a.cpp(12,5): error"), [r"src\a.cpp"]);
        assert_eq!(found(r"src\a.cpp(12): error"), [r"src\a.cpp"]);
        none("main.rs");
        none("12:30:45 10.5:3 127.0.0.1:8080 localhost:8080 note:12");
    }

    #[test]
    fn spaces_only_between_quotes() {
        assert_eq!(found(r#""C:\Program Files\x\a.exe" -v"#), [r"C:\Program Files\x\a.exe"]);
        assert_eq!(found("'/mnt/my disk/a b.txt'"), ["/mnt/my disk/a b.txt"]);
        assert_eq!(found(r"C:\Program Files\app"), [r"C:\Program", r"Files\app"]);
        // A sentence between quotes, and an apostrophe.
        assert_eq!(found("\"failed to read src/main.rs\""), ["src/main.rs"]);
        assert_eq!(found("don't use src/a.rs, it's old"), ["src/a.rs"]);
        assert_eq!(found("an \"open quote src/a.rs"), ["src/a.rs"]);
    }

    #[test]
    fn whole_word_hashes() {
        let sha = "719d1591481c31b52aa9007e4ba53f67e5be362e";
        assert_eq!(found(&format!("commit {sha}")), [sha]);
        assert_eq!(found("719d159 docs: record"), ["719d159"]);
        assert_eq!(found("(3a07778) [cc9c9be], 147D796."), ["3a07778", "cc9c9be", "147D796"]);
        assert_eq!(found("index 3a07778..cc9c9be 100644"), ["3a07778", "cc9c9be"]);
        let sha256 = "0".repeat(64);
        assert_eq!(found(&format!("sha256:{sha256}")), [sha256.as_str()]);
        none(&"0".repeat(65));
        none("deadbeef 3a0777 g3a07778 3a07778_x 0x1234567 1234567.25 0.1234567");
        none("550e8400-e29b-41d4-a716-446655440000");
    }

    #[test]
    fn urls_win() {
        assert_eq!(
            found("https://x.org/a/b?c=719d1591 src/a.rs (http://y.io/719d159)."),
            ["https://x.org/a/b?c=719d1591", "src/a.rs", "http://y.io/719d159"]
        );
        // A hash inside a path is the path's.
        assert_eq!(found(".git/objects/719d159"), [".git/objects/719d159"]);
    }

    #[test]
    fn not_a_match() {
        none("2026/12/27 10/20 a word, or two");
        none("12.5 MB/s n/a I/O w/o");
        none("// comment //todo /* x */ / \\ | \\d+\\w");
        none("<div></div><br/> </span>");
        none("cmd /c dir /s");
        none("src/*.rs src/**/*.rs x/y?");
        none(".../long/name.rs ../.. ./ ~ ~/");
        none("{old => new}/a.rs");
        none("-rw-r--r-- --a/b -");
        none("");
    }
}
