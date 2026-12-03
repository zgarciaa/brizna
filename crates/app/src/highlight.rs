//! Syntax highlighting for the editor's buffer, as PSReadLine colors its
//! line: by token kind from the line's shape alone. The first word of a
//! command is a command whether or not it exists, so nothing is looked up.
//! Pure, no Win32.
//!
//! A `Lexer` classifies the buffer one char (one cluster) at a time while
//! the dock lays it out: it keeps a few bytes of state and looks ahead in
//! the rest of the text, so it needs no buffer and allocates nothing. It is
//! not a parser: one level of quotes, no here-strings, no nesting beyond
//! `$(`; an unclosed construct colors to the end, as PSReadLine's does
//! while typing.

use crate::shell::ShellKind;
use brizna_theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    /// pwsh and Windows PowerShell: backtick escapes, case-insensitive
    /// keywords, `$env:NAME`, `@splat`, `$x = cmd`.
    PowerShell,
    /// bash, zsh and the rest: backslash escapes, `NAME=value cmd`.
    Posix,
}

impl Dialect {
    pub fn of(kind: ShellKind) -> Self {
        if kind == ShellKind::PowerShell { Self::PowerShell } else { Self::Posix }
    }

    fn escape(self) -> char {
        match self {
            Self::PowerShell => '`',
            Self::Posix => '\\',
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Default,
    Command,
    Parameter,
    Operator,
    String,
    Variable,
    Keyword,
    Comment,
}

impl Kind {
    /// The kind's color: PSReadLine 2's defaults (`Get-PSReadLineOption`),
    /// taken from the theme's palette so the line keeps its colors when it
    /// is handed to PSReadLine. Its white numbers, types and members (and
    /// its default token, SGR 37) are the foreground here: white is
    /// unreadable on the light theme's dock.
    pub fn color(self, theme: &Theme) -> u32 {
        match self {
            Kind::Default => theme.foreground.0,
            Kind::Command => theme.ansi[11].0,
            Kind::Parameter | Kind::Operator => theme.ansi[8].0,
            Kind::String => theme.ansi[6].0,
            Kind::Variable | Kind::Keyword => theme.ansi[10].0,
            Kind::Comment => theme.ansi[2].0,
        }
    }
}

const PS_KEYWORDS: &[&str] = &[
    "begin", "break", "catch", "continue", "data", "do", "else", "elseif", "end", "exit", "filter", "finally", "for",
    "foreach", "function", "if", "param", "process", "return", "switch", "throw", "trap", "try", "until", "while",
];
/// Keywords a command can follow (`return Get-Item`, `do cmd`).
const PS_COMMAND_AFTER: &[&str] = &["do", "else", "return", "throw", "try", "finally", "begin", "process", "end"];

const POSIX_KEYWORDS: &[&str] = &[
    "!", "case", "do", "done", "elif", "else", "esac", "fi", "for", "function", "if", "select", "then", "time",
    "until", "while",
];
const POSIX_COMMAND_AFTER: &[&str] = &["!", "do", "elif", "else", "if", "then", "time", "until", "while"];

/// PowerShell's assignment operators, as words of their own.
const PS_ASSIGN: &[&str] = &["=", "+=", "-=", "*=", "/=", "%=", "??="];

/// Chars that end a word (besides whitespace) and are tokens of their own.
fn is_operator(c: char) -> bool {
    matches!(c, '|' | ';' | '&' | '<' | '>' | '(' | ')' | '{' | '}')
}

/// A variable being read after its `$`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Var {
    #[default]
    None,
    /// `$name`: name chars follow.
    Name,
    /// `${...}`: up to the `}`.
    Braced,
    /// `$?`, `$1`: one char follows.
    One,
}

#[derive(Debug)]
pub struct Lexer {
    dialect: Dialect,
    /// The next word starts a command.
    command: bool,
    /// The kind of the word being read, `None` between words.
    word: Option<Kind>,
    /// The open quote, if inside one.
    quote: Option<char>,
    /// The previous char was the escape char.
    escaped: bool,
    /// Inside a comment, to the end of the line.
    comment: bool,
    var: Var,
    prev: char,
}

impl Lexer {
    pub fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            command: true,
            word: None,
            quote: None,
            escaped: false,
            comment: false,
            var: Var::None,
            prev: ' ',
        }
    }

    /// The kind of `rest`'s first char, the next one of the buffer (`rest`
    /// is the buffer from it on). Call it for each char, or for the first
    /// char of each cluster, in order.
    pub fn next(&mut self, rest: &str) -> Kind {
        let mut chars = rest.chars();
        let Some(c) = chars.next() else { return Kind::Default };
        let n = chars.next();
        let kind = self.classify(c, n, rest);
        self.prev = c;
        kind
    }

    fn classify(&mut self, c: char, n: Option<char>, rest: &str) -> Kind {
        let ps = self.dialect == Dialect::PowerShell;
        if c == '\n' {
            self.comment = false;
            self.escaped = false;
            self.var = Var::None;
            if self.quote.is_none() {
                (self.command, self.word) = (true, None);
            }
            return Kind::Default;
        }
        if self.comment {
            return Kind::Comment;
        }
        if self.escaped {
            self.escaped = false;
            return if self.quote.is_some() { Kind::String } else { self.word.unwrap_or(Kind::Default) };
        }
        match self.var {
            Var::None => {}
            Var::One => {
                self.var = Var::None;
                return Kind::Variable;
            }
            Var::Braced => {
                if c == '}' {
                    self.var = Var::None;
                }
                return Kind::Variable;
            }
            Var::Name => {
                // `$env:PATH`, but not the `:` of `"$x:"`.
                let scope = ps && c == ':' && n.is_some_and(is_name_char);
                if is_name_char(c) || scope {
                    return Kind::Variable;
                }
                self.var = Var::None;
            }
        }
        if let Some(q) = self.quote {
            if q == '"' && c == self.dialect.escape() {
                self.escaped = true;
            } else if c == q {
                self.quote = None;
            } else if q == '"' && c == '$' && self.variable(n) {
                return Kind::Variable;
            }
            return Kind::String;
        }
        if c.is_whitespace() {
            self.word = None;
            return Kind::Default;
        }
        if is_operator(c) {
            self.word = None;
            return match c {
                '|' | ';' => {
                    self.command = true;
                    Kind::Operator
                }
                // `2>&1` is a redirection, not a separator.
                '&' if matches!(self.prev, '>' | '<') => Kind::Operator,
                '&' => {
                    self.command = true;
                    Kind::Operator
                }
                '<' | '>' => Kind::Operator,
                '(' | '{' => {
                    self.command = true;
                    Kind::Default
                }
                _ => {
                    self.command = false;
                    Kind::Default
                }
            };
        }
        if c == '#' && self.word.is_none() {
            self.comment = true;
            return Kind::Comment;
        }
        // `$(` opens a command; `$name`, `${...}`, `$?` (and `@splat`) are
        // variables, at the start of a word or inside one.
        if c == '$' && n == Some('(') {
            self.word.get_or_insert(Kind::Default);
            return Kind::Operator;
        }
        if (c == '$' || (ps && c == '@' && n.is_some_and(is_name_char))) && self.variable(n) {
            if self.word.is_none() {
                self.word = Some(Kind::Default);
                self.command = false;
            }
            return Kind::Variable;
        }
        if c == '"' || c == '\'' {
            self.quote = Some(c);
            if self.word.is_none() {
                self.word = Some(Kind::Default);
                self.command = false;
            }
            return Kind::String;
        }
        let kind = match self.word {
            Some(k) => k,
            None => {
                let k = self.start_word(rest);
                self.word = Some(k);
                k
            }
        };
        if c == self.dialect.escape() {
            self.escaped = true;
        }
        kind
    }

    /// After a `$` (or `@`) followed by `n`: starts reading a variable if
    /// that makes one.
    fn variable(&mut self, n: Option<char>) -> bool {
        let ps = self.dialect == Dialect::PowerShell;
        self.var = match n {
            Some('{') => Var::Braced,
            Some(c) if is_name_char(c) && !(c.is_ascii_digit() && !ps) => Var::Name,
            Some('?' | '$') => Var::One,
            Some('^') if ps => Var::One,
            Some('@' | '#' | '*' | '!' | '-' | '0'..='9') if !ps => Var::One,
            _ => return false,
        };
        true
    }

    /// The kind of the word starting at `rest`, and whether a command can
    /// follow it.
    fn start_word(&mut self, rest: &str) -> Kind {
        let ps = self.dialect == Dialect::PowerShell;
        let end =
            rest.find(|c: char| c.is_whitespace() || is_operator(c) || c == '"' || c == '\'').unwrap_or(rest.len());
        let word = &rest[..end];
        let is = |list: &[&str]| list.iter().any(|k| if ps { k.eq_ignore_ascii_case(word) } else { *k == word });
        if self.command {
            let (keywords, after) =
                if ps { (PS_KEYWORDS, PS_COMMAND_AFTER) } else { (POSIX_KEYWORDS, POSIX_COMMAND_AFTER) };
            if !ps && is_assignment(word) {
                return Kind::Default;
            }
            if is(keywords) {
                self.command = is(after);
                return Kind::Keyword;
            }
            self.command = false;
            if is_number(word) {
                return Kind::Default;
            }
            return Kind::Command;
        }
        if ps && is(PS_ASSIGN) {
            self.command = true;
            return Kind::Operator;
        }
        let mut chars = word.chars();
        match (chars.next(), chars.next()) {
            (Some('-'), Some(d)) if d.is_ascii_digit() || d == '.' => Kind::Default,
            (Some('-'), _) => Kind::Parameter,
            _ => Kind::Default,
        }
    }
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// `NAME=value`, a Posix assignment before a command.
fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else { return false };
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit()) && word.chars().all(|c| c.is_ascii_digit() || c == '.')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One letter per char: `.` default, `c` command, `p` parameter, `o`
    /// operator, `s` string, `v` variable, `k` keyword, `#` comment.
    fn kinds(d: Dialect, text: &str) -> String {
        let mut l = Lexer::new(d);
        text.char_indices()
            .map(|(i, _)| match l.next(&text[i..]) {
                Kind::Default => '.',
                Kind::Command => 'c',
                Kind::Parameter => 'p',
                Kind::Operator => 'o',
                Kind::String => 's',
                Kind::Variable => 'v',
                Kind::Keyword => 'k',
                Kind::Comment => '#',
            })
            .collect()
    }

    fn both(text: &str, want: &str) {
        assert_eq!(kinds(Dialect::PowerShell, text), want, "pwsh: {text}");
        assert_eq!(kinds(Dialect::Posix, text), want, "posix: {text}");
    }

    #[test]
    fn commands_and_parameters() {
        // The line of the issue: the first word is a command, by position.
        both("wsl --shutdown", "ccc.pppppppppp");
        both("  git  log -3", "..ccc........");
        both("ls a-b -", "cc.....p");
        // A negative number is not a parameter.
        both("sleep -1", "ccccc...");
        // A number where a command goes is not one; 7z is.
        both("42 x", "....");
        both("7z x", "cc..");
        // Paths are commands.
        both(r".\build.ps1 -v", "ccccccccccc.pp");
    }

    #[test]
    fn separators_start_a_command() {
        both("a | b; c && d || e", "c.o.co.c.oo.c.oo.c");
        both("a & b", "c.o.c");
        // A redirection does not.
        both("a 2>&1 >out", "c..oo..o...");
        // Parentheses and braces do.
        both("(a) {b}", ".c...c.");
        both("x $(y)", "c.o.c.");
    }

    #[test]
    fn strings() {
        both(r#"echo "a b" 'c|d'"#, "cccc.sssss.sssss");
        // Separators inside quotes are text; the word goes on after one.
        both(r#"git --x="a;b" y"#, "ccc.ppppsssss..");
        // A quote where a command goes is a string.
        both(r#""C:\a b\x.exe" y"#, "ssssssssssssss..");
        // Unclosed: to the end.
        both("echo 'abc", "cccc.ssss");
    }

    #[test]
    fn escapes() {
        // pwsh escapes with a backtick, Posix with a backslash.
        assert_eq!(kinds(Dialect::PowerShell, "echo `| x"), "cccc.....");
        assert_eq!(kinds(Dialect::Posix, r"echo \| x"), "cccc.....");
        assert_eq!(kinds(Dialect::PowerShell, r#"echo "a`"b""#), "cccc.ssssss");
        assert_eq!(kinds(Dialect::Posix, r#"echo "a\"b""#), "cccc.ssssss");
        // A backslash is a path char in pwsh.
        assert_eq!(kinds(Dialect::PowerShell, r"cd C:\x | y"), "cc......o.c");
    }

    #[test]
    fn variables() {
        both("echo $HOME/x", "cccc.vvvvv..");
        both("echo ${a b}", "cccc.vvvvvv");
        both(r#"echo "x $y z""#, "cccc.sssvvsss");
        both("echo $? $$", "cccc.vv.vv");
        assert_eq!(kinds(Dialect::PowerShell, "$env:PATH"), "vvvvvvvvv");
        assert_eq!(kinds(Dialect::PowerShell, r#""$x:""#), "svvss");
        assert_eq!(kinds(Dialect::PowerShell, "f @args"), "c.vvvvv");
        assert_eq!(kinds(Dialect::Posix, "echo $1 $@"), "cccc.vv.vv");
        // A variable where a command goes is a variable, and an assignment
        // makes the next word a command.
        assert_eq!(kinds(Dialect::PowerShell, "$x = Get-Item a"), "vv.o.cccccccc..");
        assert_eq!(kinds(Dialect::PowerShell, "$x.Length"), "vv.......");
        // Posix: assignments before the command.
        assert_eq!(kinds(Dialect::Posix, "A=1 B=x make"), "........cccc");
    }

    #[test]
    fn keywords() {
        assert_eq!(kinds(Dialect::PowerShell, "foreach ($x in $y) { f }"), "kkkkkkk..vv....vv....c..");
        assert_eq!(kinds(Dialect::PowerShell, "If (1) { Return Get-X }"), "kk.......kkkkkk.ccccc..");
        assert_eq!(kinds(Dialect::Posix, "if true; then ls; fi"), "kk.cccco.kkkk.cco.kk");
        assert_eq!(kinds(Dialect::Posix, "for f in a; do rm $f; done"), "kkk.......o.kk.cc.vvo.kkkk");
        // Case-sensitive in Posix: If is a command there.
        assert_eq!(kinds(Dialect::Posix, "If"), "cc");
        // Only where a command goes.
        both("echo if", "cccc...");
    }

    #[test]
    fn comments() {
        both("ls # all | x", "cc.#########");
        // A # inside a word is not one.
        both("echo a#b", "cccc....");
        // A comment ends with its line; the next line starts a command.
        both("a # x\nb c", "c.###.c..");
    }
}
