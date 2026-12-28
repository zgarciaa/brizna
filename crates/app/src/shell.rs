//! Shell integration: which shell a pane runs, and the arguments and
//! environment that inject brizna's scripts (`assets/shell/`) into it so
//! every prompt emits the OSC 133 marks and the cwd.
//!
//! The scripts are embedded and written to `%LOCALAPPDATA%\brizna\shell\`
//! at spawn, only when missing or different, through a temporary file and a
//! rename, so a shell starting meanwhile never reads half a file.
//!
//! - pwsh and Windows PowerShell: `-NoExit -Command ". '<dir>\brizna.ps1'"`
//!   after the user's args, unless those already run something (`-Command`,
//!   `-File`, `-EncodedCommand`).
//! - wsl: `-e sh -c 'exec sh "$BRIZNA_SHELL_DIR/brizna.sh"'` with
//!   `BRIZNA_SHELL_DIR` passed through `WSLENV` as a path (`/p`); the
//!   wrapper starts the distro's login shell with the bash or zsh script.
//!   Not when the args already name a program or a command.
//! - Anything else: no injection; blocks appear if the shell emits OSC 133
//!   itself.
//!
//! Every shell, injected or not, gets `COLORTERM=truecolor` (through
//! `WSLENV` into wsl): brizna draws 24-bit color, and without it tools such
//! as Claude Code fall back to the 256-color palette.

use brizna_config::DataFile;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// The scripts, by their path under the shell directory.
const FILES: &[(&str, &str)] = &[
    ("brizna.ps1", include_str!("../../../assets/shell/brizna.ps1")),
    ("brizna.sh", include_str!("../../../assets/shell/brizna.sh")),
    ("brizna.bash", include_str!("../../../assets/shell/brizna.bash")),
    ("zsh/.zshenv", include_str!("../../../assets/shell/zsh/.zshenv")),
    ("zsh/.zprofile", include_str!("../../../assets/shell/zsh/.zprofile")),
    ("zsh/.zshrc", include_str!("../../../assets/shell/zsh/.zshrc")),
    ("zsh/.zlogin", include_str!("../../../assets/shell/zsh/.zlogin")),
];

/// What a program is, from its file stem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    /// pwsh or Windows PowerShell (PSReadLine).
    PowerShell,
    Wsl,
    Other,
}

impl ShellKind {
    pub fn of(stem: &str) -> Self {
        if stem.eq_ignore_ascii_case("pwsh") || stem.eq_ignore_ascii_case("powershell") {
            Self::PowerShell
        } else if stem.eq_ignore_ascii_case("wsl") {
            Self::Wsl
        } else {
            Self::Other
        }
    }
}

/// The directory a new pane starts in: the focused pane's cwd, as its
/// shell reported it, or the one brizna was started with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartDir {
    Windows(PathBuf),
    /// A path inside WSL: only a `wsl` shell can start there (`--cd`).
    Posix(String),
    /// From `--cwd`: it wins over a start directory in the configured args.
    Chosen(PathBuf),
}

/// How to start a shell: its args and environment with the integration
/// injected (or as configured), and its start directory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launch {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
    /// The integration was injected.
    pub injected: bool,
}

/// What every shell gets in its environment: brizna draws 24-bit color.
const COLORTERM: (&str, &str) = ("COLORTERM", "truecolor");

/// `%LOCALAPPDATA%\brizna\shell`, or `shell` in the portable data folder.
fn shell_dir() -> Option<PathBuf> {
    brizna_config::data_path(DataFile::ShellScripts)
}

/// Writes the scripts under `dir` where they are missing or differ.
fn install(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir.join("zsh"))?;
    for (name, text) in FILES {
        let path = dir.join(name);
        if std::fs::read(&path).is_ok_and(|old| old == text.as_bytes()) {
            continue;
        }
        // Unique, so concurrent spawns never share a temporary file.
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!("{name}.{}-{n}.tmp", std::process::id()));
        std::fs::write(&tmp, text)?;
        if let Err(e) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    Ok(())
}

/// The launch of `program` (of kind `kind`) with the configured `args`,
/// starting in `start` (else `default_cwd`). With `integration` the scripts
/// are installed and injected where the shell allows it; a failure to
/// write them is logged and the shell starts without.
pub fn launch(
    kind: ShellKind,
    args: &[String],
    integration: bool,
    start: Option<&StartDir>,
    default_cwd: Option<PathBuf>,
) -> Launch {
    let mut l = Launch { args: args.to_vec(), cwd: default_cwd, ..Default::default() };
    l.env.push((COLORTERM.0.into(), COLORTERM.1.into()));
    match start {
        Some(StartDir::Windows(p)) => l.cwd = Some(p.clone()),
        Some(StartDir::Chosen(p)) => {
            l.cwd = Some(p.clone());
            if kind == ShellKind::Wsl {
                wsl_drop_start(&mut l.args);
            }
        }
        Some(StartDir::Posix(p)) if kind == ShellKind::Wsl && !wsl_has_start(args) => {
            l.args.splice(0..0, ["--cd".to_string(), p.clone()]);
        }
        Some(StartDir::Posix(_)) | None => {}
    }
    if integration
        && kind != ShellKind::Other
        && let Some(dir) = shell_dir()
    {
        match install(&dir) {
            Ok(()) => l.injected = inject(kind, &mut l.args, &mut l.env, &dir),
            Err(e) => eprintln!("shell integration: {}: {e}", dir.display()),
        }
    }
    if kind == ShellKind::Wsl {
        let wslenv = wslenv(std::env::var("WSLENV").ok().as_deref(), l.injected);
        l.env.push(("WSLENV".into(), wslenv));
    }
    l
}

/// `WSLENV` for a wsl shell: the inherited one (`parent`) plus
/// `COLORTERM` and, with the integration, `BRIZNA_SHELL_DIR` as a path.
fn wslenv(parent: Option<&str>, injected: bool) -> String {
    let mut v = parent.unwrap_or("").to_string();
    let mut add = |name: &str| {
        let key = name.split('/').next().unwrap_or(name);
        if !v.split(':').any(|e| e.split('/').next() == Some(key)) {
            if !v.is_empty() {
                v.push(':');
            }
            v.push_str(name);
        }
    };
    add(COLORTERM.0);
    if injected {
        add("BRIZNA_SHELL_DIR/p");
    }
    v
}

/// Adds the integration to `args` and `env` for a shell of `kind` whose
/// scripts are in `dir`. Returns whether it did.
fn inject(kind: ShellKind, args: &mut Vec<String>, env: &mut Vec<(String, String)>, dir: &Path) -> bool {
    match kind {
        ShellKind::PowerShell => {
            if args.iter().any(|a| pwsh_runs_something(a)) {
                return false;
            }
            if !args.iter().any(|a| a.eq_ignore_ascii_case("-NoLogo")) {
                args.push("-NoLogo".into());
            }
            let script = dir.join("brizna.ps1").to_string_lossy().replace('\'', "''");
            args.extend(["-NoExit".into(), "-Command".into(), format!(". '{script}'")]);
            true
        }
        ShellKind::Wsl => {
            if wsl_runs_something(args) {
                return false;
            }
            args.extend(["-e".into(), "sh".into(), "-c".into(), "exec sh \"$BRIZNA_SHELL_DIR/brizna.sh\"".into()]);
            // `launch` passes it through `WSLENV`.
            env.push(("BRIZNA_SHELL_DIR".into(), dir.to_string_lossy().into_owned()));
            true
        }
        ShellKind::Other => false,
    }
}

/// A PowerShell argument that runs a command or a file instead of the
/// interactive shell: `-Command`, `-File`, `-EncodedCommand` or any prefix
/// PowerShell accepts for them (`-c`, `-f`, `-ec`, `/command`).
fn pwsh_runs_something(arg: &str) -> bool {
    let Some(name) = arg.strip_prefix('-').or_else(|| arg.strip_prefix('/')) else { return false };
    let name = name.to_ascii_lowercase();
    if name.is_empty() {
        return false;
    }
    let prefix_of = |full: &str, min: usize| name.len() >= min && full.starts_with(&name);
    prefix_of("command", 1) || prefix_of("file", 1) || prefix_of("encodedcommand", 2) || name == "ec"
}

/// wsl options that take a value.
const WSL_VALUED: &[&str] = &["-d", "--distribution", "-u", "--user", "--cd", "--shell-type", "--distribution-id"];

/// The wsl args name something to run instead of the login shell: `-e`,
/// `--exec`, `--`, a command after the options, or a management command
/// (`--install`, `--list`, ...).
fn wsl_runs_something(args: &[String]) -> bool {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if WSL_VALUED.iter().any(|v| a.eq_ignore_ascii_case(v)) {
            it.next();
        } else if a == "~" || a.eq_ignore_ascii_case("--system") {
            continue;
        } else {
            return true;
        }
    }
    false
}

/// The wsl args already choose the start directory (`--cd` or `~`).
fn wsl_has_start(args: &[String]) -> bool {
    args.iter().any(|a| a == "~" || a.eq_ignore_ascii_case("--cd"))
}

/// Takes the start directory (`--cd <dir>`, `~`) out of the wsl args, not out
/// of the command after the options: `wsl.exe` then starts in its own current
/// directory.
fn wsl_drop_start(args: &mut Vec<String>) {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "~" {
            args.remove(i);
        } else if args[i].eq_ignore_ascii_case("--cd") {
            args.drain(i..(i + 2).min(args.len()));
        } else if WSL_VALUED.iter().any(|v| args[i].eq_ignore_ascii_case(v)) {
            i += 2;
        } else if args[i].eq_ignore_ascii_case("--system") {
            i += 1;
        } else {
            break;
        }
    }
}

/// A file dropped on a pane, as text for its shell (or the program it
/// runs), followed by a space so several drops line up: Windows Terminal's
/// form. Quoted when it has a space or a char a shell would take
/// (double quotes on Windows; single quotes in wsl, where a drive path
/// becomes its `/mnt/<drive>` path).
pub fn dropped_path(path: &Path, kind: ShellKind) -> String {
    const SPECIAL: &[char] =
        &[' ', '&', '(', ')', '[', ']', '{', '}', '^', '=', ';', '!', '\'', '+', ',', '`', '~', '$', '#', '@', '"'];
    let path = path.to_string_lossy();
    let mut out = String::with_capacity(path.len() + 3);
    if kind == ShellKind::Wsl {
        let mut chars = path.chars();
        // A distro's own files (`\\wsl.localhost\<distro>\…`) are its
        // root's.
        let distro = ["\\\\wsl.localhost\\", "\\\\wsl$\\"].iter().find_map(|p| {
            let rest = path.get(p.len()..).filter(|_| path[..p.len()].eq_ignore_ascii_case(p))?;
            Some(rest.find('\\').map_or("", |i| &rest[i..]))
        });
        let unix = match (distro, chars.next(), chars.next(), chars.next()) {
            (Some(rest), ..) => format!("/{}", rest.trim_start_matches('\\').replace('\\', "/")),
            (None, Some(d), Some(':'), Some('\\')) if d.is_ascii_alphabetic() => {
                format!("/mnt/{}/{}", d.to_ascii_lowercase(), chars.as_str().replace('\\', "/"))
            }
            _ => path.replace('\\', "/"),
        };
        if unix.contains(SPECIAL) || unix.contains('\\') {
            out.push('\'');
            out.push_str(&unix.replace('\'', r"'\''"));
            out.push('\'');
        } else {
            out.push_str(&unix);
        }
    } else if path.contains(SPECIAL) && !path.contains('"') {
        out.push('"');
        out.push_str(&path);
        out.push('"');
    } else {
        out.push_str(&path);
    }
    out.push(' ');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shell_gets_colorterm() {
        let ct = ("COLORTERM".to_string(), "truecolor".to_string());
        for kind in [ShellKind::PowerShell, ShellKind::Wsl, ShellKind::Other] {
            for integration in [false, true] {
                let l = launch(kind, &[], integration, None, None);
                assert!(l.env.contains(&ct), "{kind:?} {integration}");
                let wslenv = l.env.iter().find(|(k, _)| k == "WSLENV");
                assert_eq!(wslenv.is_some(), kind == ShellKind::Wsl, "{kind:?}");
            }
        }
        // WSLENV keeps what it had and names each variable once.
        assert_eq!(wslenv(None, false), "COLORTERM");
        assert_eq!(wslenv(Some(""), true), "COLORTERM:BRIZNA_SHELL_DIR/p");
        assert_eq!(wslenv(Some("USERPROFILE/p"), true), "USERPROFILE/p:COLORTERM:BRIZNA_SHELL_DIR/p");
        assert_eq!(wslenv(Some("COLORTERM/u:X"), false), "COLORTERM/u:X");
    }

    #[test]
    fn dropped_paths() {
        let p = |s: &str, k| dropped_path(Path::new(s), k);
        assert_eq!(p(r"C:\Users\me\a.png", ShellKind::PowerShell), r"C:\Users\me\a.png ");
        assert_eq!(
            p(r"C:\Users\me\Capturas de pantalla\b 1.png", ShellKind::PowerShell),
            r#""C:\Users\me\Capturas de pantalla\b 1.png" "#
        );
        assert_eq!(p(r"C:\x\Imágenes\c.txt", ShellKind::Other), r"C:\x\Imágenes\c.txt ");
        assert_eq!(p(r"C:\Users\me\a.png", ShellKind::Wsl), "/mnt/c/Users/me/a.png ");
        assert_eq!(p(r"D:\it's here\a.png", ShellKind::Wsl), r"'/mnt/d/it'\''s here/a.png' ");
        assert_eq!(p(r"\\wsl.localhost\Ubuntu\home\me", ShellKind::Wsl), "/home/me ");
        assert_eq!(p(r"\\wsl$\Ubuntu", ShellKind::Wsl), "/ ");
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    type Injected = (Vec<String>, Vec<(String, String)>);

    fn injected(kind: ShellKind, args: &[&str]) -> Option<Injected> {
        let (mut args, mut env) = (strings(args), Vec::new());
        inject(kind, &mut args, &mut env, Path::new(r"C:\Users\o'brien\AppData\Local\brizna\shell"))
            .then_some((args, env))
    }

    #[test]
    fn kinds() {
        assert_eq!(ShellKind::of("pwsh"), ShellKind::PowerShell);
        assert_eq!(ShellKind::of("PowerShell"), ShellKind::PowerShell);
        assert_eq!(ShellKind::of("wsl"), ShellKind::Wsl);
        assert_eq!(ShellKind::of("cmd"), ShellKind::Other);
        assert_eq!(ShellKind::of("nu"), ShellKind::Other);
    }

    #[test]
    fn powershell() {
        let (args, env) = injected(ShellKind::PowerShell, &["-NoLogo"]).unwrap();
        assert_eq!(
            args,
            ["-NoLogo", "-NoExit", "-Command", r". 'C:\Users\o''brien\AppData\Local\brizna\shell\brizna.ps1'"]
        );
        assert!(env.is_empty());
        // The user's args stay first; -NoLogo is added once.
        let (args, _) = injected(ShellKind::PowerShell, &["-NoProfile"]).unwrap();
        assert_eq!(&args[..3], ["-NoProfile", "-NoLogo", "-NoExit"]);
        // Running something else: no injection.
        for a in ["-Command", "-c", "-COM", "-File", "-f", "-ec", "-EncodedCommand", "/command"] {
            assert!(injected(ShellKind::PowerShell, &["-NoLogo", a, "x"]).is_none(), "{a}");
        }
        for a in ["-NoExit", "-NoProfile", "-ExecutionPolicy", "-WorkingDirectory", "-", "x"] {
            assert!(injected(ShellKind::PowerShell, &[a]).is_some(), "{a}");
        }
    }

    #[test]
    fn wsl() {
        let (args, env) = injected(ShellKind::Wsl, &["-d", "Ubuntu"]).unwrap();
        assert_eq!(args, ["-d", "Ubuntu", "-e", "sh", "-c", "exec sh \"$BRIZNA_SHELL_DIR/brizna.sh\""]);
        assert_eq!(env, [("BRIZNA_SHELL_DIR".into(), r"C:\Users\o'brien\AppData\Local\brizna\shell".into())]);
        assert!(injected(ShellKind::Wsl, &[]).is_some());
        assert!(injected(ShellKind::Wsl, &["~", "--cd", "/tmp", "-u", "root", "--system"]).is_some());
        // A program or a command named: no injection.
        for args in [&["-e", "htop"][..], &["--exec", "ls"], &["--", "ls"], &["-d", "Ubuntu", "ls"], &["--list"]] {
            assert!(injected(ShellKind::Wsl, args).is_none(), "{args:?}");
        }
        assert!(injected(ShellKind::Other, &[]).is_none());
    }

    #[test]
    fn start_directory() {
        let win = StartDir::Windows(PathBuf::from(r"C:\src"));
        let l = launch(ShellKind::Other, &strings(&["/k"]), false, Some(&win), None);
        assert_eq!((l.cwd, l.args, l.injected), (Some(PathBuf::from(r"C:\src")), strings(&["/k"]), false));
        let posix = StartDir::Posix("/home/me/src".into());
        let l = launch(ShellKind::Wsl, &strings(&["-d", "Ubuntu"]), false, Some(&posix), Some("C:\\".into()));
        assert_eq!(l.args, strings(&["--cd", "/home/me/src", "-d", "Ubuntu"]));
        // The user's own start directory wins; a POSIX cwd means nothing to
        // another shell.
        let l = launch(ShellKind::Wsl, &strings(&["~"]), false, Some(&posix), None);
        assert_eq!(l.args, strings(&["~"]));
        let l = launch(ShellKind::PowerShell, &[], false, Some(&posix), Some("C:\\".into()));
        assert_eq!((l.args.len(), l.cwd), (0, Some(PathBuf::from("C:\\"))));
    }

    #[test]
    fn a_chosen_directory_wins() {
        let chosen = StartDir::Chosen(PathBuf::from(r"C:\src"));
        let start = |kind, args: &[&str]| {
            let l = launch(kind, &strings(args), false, Some(&chosen), Some("D:\\".into()));
            assert_eq!(l.cwd, Some(PathBuf::from(r"C:\src")), "{args:?}");
            l.args
        };
        for (args, want) in [
            (&["-d", "Ubuntu"][..], &["-d", "Ubuntu"][..]),
            (&["-d", "Ubuntu", "--cd", "~"], &["-d", "Ubuntu"]),
            (&["--CD", "/tmp", "-u", "root", "--system"], &["-u", "root", "--system"]),
            (&["~", "-d", "Ubuntu"], &["-d", "Ubuntu"]),
            (&["--cd"], &[]),
            // What the command after the options takes is not wsl's.
            (&["~", "-e", "ls", "~"], &["-e", "ls", "~"]),
            (&["-d", "~", "--", "x", "--cd", "y"], &["-d", "~", "--", "x", "--cd", "y"]),
        ] {
            assert_eq!(start(ShellKind::Wsl, args), strings(want), "{args:?}");
        }
        assert_eq!(start(ShellKind::Other, &["~", "--cd", "x"]), strings(&["~", "--cd", "x"]));
    }

    /// The ConPTY of the live tests: the inbox one, or with
    /// `BRIZNA_LIVE_CONPTY=bundled` Windows Terminal's, whose files are
    /// first copied next to the test binary from the nearest folder above it
    /// that has them (`target\<profile>`, where `cargo xtask fetch-conpty`
    /// puts them).
    fn live_conpty() -> brizna_pty::Conpty {
        if std::env::var("BRIZNA_LIVE_CONPTY").as_deref() != Ok("bundled") {
            return brizna_pty::Conpty::Inbox;
        }
        // Once for all the tests running in parallel.
        static STAGED: std::sync::Once = std::sync::Once::new();
        STAGED.call_once(|| {
            let here = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
            let has = |d: &Path| brizna_pty::BUNDLED_FILES.iter().all(|f| d.join(f).is_file());
            if !has(&here) {
                let from = here.ancestors().find(|d| has(d)).expect("run `cargo xtask fetch-conpty` first");
                for f in brizna_pty::BUNDLED_FILES {
                    std::fs::copy(from.join(f), here.join(f)).unwrap();
                }
            }
        });
        brizna_pty::Conpty::Bundled
    }

    /// A real shell through ConPTY, its output parsed by a `Term`.
    struct Live {
        term: brizna_term::Term,
        rx: std::sync::mpsc::Receiver<Vec<u8>>,
        writer: std::fs::File,
        _pty: brizna_pty::Pty,
        log: Vec<u8>,
        wait: std::time::Duration,
    }

    impl Live {
        fn spawn(program: &str, args: &[&str]) -> Self {
            Self::spawn_edited(program, args, None, |_| {})
        }

        /// Like `spawn`, in `start` if given and with `edit` applied to the
        /// injected args.
        fn spawn_edited(
            program: &str,
            args: &[&str],
            start: Option<&StartDir>,
            edit: impl FnOnce(&mut Vec<String>),
        ) -> Self {
            use std::io::Read;
            let stem = Path::new(program).file_stem().unwrap().to_string_lossy().into_owned();
            let kind = ShellKind::of(&stem);
            let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
            let mut l = launch(kind, &strings(args), true, start, home);
            assert_eq!(l.injected, kind != ShellKind::Other);
            edit(&mut l.args);
            let conpty = live_conpty();
            let cfg = brizna_pty::PtyConfig {
                program: program.into(),
                args: l.args,
                cwd: l.cwd,
                env: l.env,
                cols: 100,
                rows: 30,
                conpty,
            };
            let (pty, mut reader, writer) = brizna_pty::Pty::spawn(&cfg).expect("spawn");
            assert_eq!(pty.conpty(), conpty, "the bundled ConPTY did not start");
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut buf = vec![0; 65536];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            });
            Self {
                term: brizna_term::Term::new(100, 30, 1000),
                rx,
                writer,
                _pty: pty,
                log: Vec::new(),
                wait: std::time::Duration::from_secs(20),
            }
        }

        fn write(&mut self, s: &str) {
            use std::io::Write;
            self.writer.write_all(s.as_bytes()).unwrap();
        }

        /// Feeds output until `done` holds; panics with the output after `self.wait`.
        fn until(&mut self, what: &str, done: impl Fn(&brizna_term::Term) -> bool) {
            let end = std::time::Instant::now() + self.wait;
            while !done(&self.term) {
                let left = end.saturating_duration_since(std::time::Instant::now());
                match self.rx.recv_timeout(left) {
                    Ok(b) => {
                        self.term.advance(&b);
                        self.log.extend_from_slice(&b);
                        let mut replies = Vec::new();
                        self.term.take_responses(&mut replies);
                        if !replies.is_empty() {
                            use std::io::Write;
                            self.writer.write_all(&replies).unwrap();
                        }
                    }
                    Err(_) => panic!("timed out waiting for {what}; output:\n{}", String::from_utf8_lossy(&self.log)),
                }
            }
        }

        fn prompt(&mut self) {
            self.until("a prompt", |t| t.at_prompt().is_some_and(|p| p.input.is_some()));
        }

        /// Runs `cmd` at the prompt; returns the exit code of its block.
        fn run(&mut self, cmd: &str) -> Option<i32> {
            let before = self.term.blocks().iter().filter(|b| b.is_finished()).count();
            self.write(cmd);
            self.write("\r");
            self.until(cmd, |t| {
                t.blocks().iter().filter(|b| b.is_finished()).count() > before
                    && t.at_prompt().is_some_and(|p| p.input.is_some())
            });
            let b = self.term.blocks().iter().rev().find(|b| b.is_finished()).unwrap();
            assert!(b.output().is_some(), "{cmd}: no C mark");
            b.exit()
        }
    }

    /// The checklist's blocks on pwsh 7 (`cargo test -p brizna-app -- --ignored live_`).
    #[test]
    #[ignore = "starts pwsh"]
    fn live_pwsh() {
        live_powershell("pwsh.exe");
    }

    #[test]
    #[ignore = "starts Windows PowerShell"]
    fn live_windows_powershell() {
        live_powershell("powershell.exe");
    }

    fn live_powershell(program: &str) {
        let mut s = Live::spawn(program, &["-NoLogo"]);
        s.prompt();
        assert_eq!(s.run("cmd /c exit 3"), Some(3));
        assert_eq!(s.run("Get-Item C:\\does-not-exist"), Some(1));
        assert_eq!(s.run("Write-Output ok"), Some(0));
        // brizna says it draws 24-bit color.
        assert_eq!(s.run("cmd /c exit $(if ($env:COLORTERM -eq 'truecolor') { 0 } else { 5 })"), Some(0));
        assert_eq!(s.run("Set-Location C:\\Windows"), Some(0));
        assert_eq!(
            s.term.cwd().map(|c| (c.path().to_string(), c.kind())),
            Some(("C:\\Windows".into(), brizna_term::CwdKind::Windows))
        );
        s.editor(ShellKind::PowerShell);
        // Ctrl+C as the app sends it in win32-input-mode (a bare ^C does not
        // reach PSReadLine as the key).
        s.empty_line_and_ctrl_c("\x1b[67;46;3;1;8;1_\x1b[67;46;3;0;8;1_");
        // The user's prompt sees the previous command's $? (a prompt that
        // colors a failure, or emits its own D with the exit code).
        s.run("$global:__brizna_prompt = { if ($?) { 'OK> ' } else { 'FAIL> ' } }");
        let at = s.log.len();
        assert_eq!(s.run("cmd /c exit 3"), Some(3));
        assert!(String::from_utf8_lossy(&s.log[at..]).contains("FAIL> "), "the prompt saw $? as true");
        // A prompt that emits its own marks (oh-my-posh, starship) keeps
        // them: none of brizna's are added, so each mark comes once.
        s.run(
            "$global:__brizna_prompt = { $e = [char]27; $b = [char]7; \
             \"$e]133;D$b$e]133;A$b`OMP> $e]133;B$b\" }",
        );
        let (at, n) = (s.log.len(), s.term.prompt_count());
        s.write("Write-Output own\r");
        s.until("the next prompt", |t| t.prompt_count() > n && t.at_prompt().is_some_and(|p| p.input.is_some()));
        let out = String::from_utf8_lossy(&s.log[at..]).into_owned();
        for mark in ["]133;A", "]133;B", "]133;D"] {
            assert_eq!(out.matches(mark).count(), 1, "{mark} in {out:?}");
        }
        assert!(!out.contains("]133;C"), "{out:?}");
        s.write("exit\r");
    }

    /// A key typed while the shell starts ends up in the shell's own line,
    /// after the prompt's marks: the editor sees it there and hands the rest
    /// of the line over, so it can be erased and runs whole.
    #[test]
    #[ignore = "starts pwsh"]
    fn live_pwsh_typed_ahead() {
        live_typed_ahead("pwsh.exe");
    }

    #[test]
    #[ignore = "starts Windows PowerShell"]
    fn live_windows_powershell_typed_ahead() {
        live_typed_ahead("powershell.exe");
    }

    fn live_typed_ahead(program: &str) {
        let mut s = Live::spawn(program, &["-NoLogo"]);
        s.write("c");
        s.prompt();
        s.until("the echo of the key", |t| t.shell_line_has_text());
        assert_eq!(s.run("md /c exit 3"), Some(3));
        assert!(!s.term.shell_line_has_text());
        // The same while a command runs.
        let n = s.term.prompt_count();
        s.write("Start-Sleep 1\r");
        s.until("the command", |t| t.blocks().open().is_some_and(|b| b.is_running()));
        s.write("c");
        s.until("the next prompt", |t| t.prompt_count() > n && t.at_prompt().is_some_and(|p| p.input.is_some()));
        s.until("the echo of the key", |t| t.shell_line_has_text());
        assert_eq!(s.run("md /c exit 4"), Some(4));
        s.write("exit\r");
    }

    /// A real oh-my-posh prompt with its own shell integration, set up as a
    /// profile would before brizna's script wraps it: every mark comes
    /// once, and blocks still get their exit codes. Needs `oh-my-posh` on
    /// the PATH.
    #[test]
    #[ignore = "starts pwsh with oh-my-posh"]
    fn live_pwsh_oh_my_posh() {
        let dir = std::env::temp_dir().join(format!("brizna-omp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join("prompt.omp.json");
        std::fs::write(
            &config,
            r#"{"version": 2, "shell_integration": true, "final_space": true, "blocks": [{"type": "prompt",
                "alignment": "left", "segments": [{"type": "text", "style": "plain", "template": "OMP>"}]}]}"#,
        )
        .unwrap();
        let mut s = Live::spawn("pwsh.exe", &["-NoLogo"]);
        s.prompt();
        // What a profile does before brizna's script runs: oh-my-posh's
        // prompt becomes the one brizna wraps.
        let config = config.to_string_lossy().replace('\'', "''");
        let (at, n) = (s.log.len(), s.term.prompt_count());
        s.write(&format!(
            "$__b = $function:prompt; oh-my-posh init pwsh --config '{config}' | Invoke-Expression; \
             $global:__brizna_prompt = $function:prompt; $function:global:prompt = $__b\r"
        ));
        s.until("the oh-my-posh prompt", |t| t.prompt_count() > n && t.at_prompt().is_some_and(|p| p.input.is_some()));
        assert!(String::from_utf8_lossy(&s.log[at..]).contains("OMP>"), "no oh-my-posh prompt");
        // The marks are oh-my-posh's: brizna added none at this prompt.
        assert_eq!(s.run("cmd /c exit $(if ($global:__brizna_marks) { 9 } else { 0 })"), Some(0));
        for (cmd, exit) in [("cmd /c exit 4", 4), ("Write-Output ok", 0)] {
            let (at, n) = (s.log.len(), s.term.prompt_count());
            assert_eq!(s.run(cmd), Some(exit), "{cmd}");
            s.until("the next prompt", |t| t.prompt_count() > n);
            let out = String::from_utf8_lossy(&s.log[at..]).into_owned();
            for mark in ["]133;A", "]133;B", "]133;D"] {
                assert_eq!(out.matches(mark).count(), 1, "{mark} in {out:?}");
            }
        }
        s.write("exit\r");
        let _ = std::fs::remove_dir_all(&dir);
    }

    impl Live {
        /// Writes `bytes` (an editor submit) and waits for the next prompt.
        /// Returns the blocks that finished meanwhile and the output.
        fn submit(&mut self, bytes: &[u8]) -> (Vec<brizna_term::Block>, String) {
            use std::io::Write;
            std::thread::sleep(std::time::Duration::from_millis(300));
            let (at, n, before) = (self.log.len(), self.term.prompt_count(), self.term.blocks().len());
            self.writer.write_all(bytes).unwrap();
            self.until("the next prompt", |t| t.prompt_count() > n && t.at_prompt().is_some_and(|p| p.input.is_some()));
            let blocks =
                self.term.blocks().iter().skip(before.saturating_sub(1)).filter(|b| b.is_finished()).copied().collect();
            (blocks, String::from_utf8_lossy(&self.log[at..]).into_owned())
        }

        /// What the editor writes for Enter, and a handover then the key.
        fn editor(&mut self, kind: ShellKind) {
            use crate::editor::{Multiline, handover_bytes, submit_bytes};
            if kind != ShellKind::PowerShell {
                // zle turns bracketed paste on after its prompt's B mark
                // comes through ConPTY; the editor reads the mode at Enter,
                // well after that.
                self.until("bracketed paste", |t| t.modes().bracketed_paste);
            }
            let m = self.term.modes();
            let mode = if m.bracketed_paste {
                Multiline::Bracketed
            } else if kind == ShellKind::PowerShell && m.win32_input {
                Multiline::ShiftEnter
            } else {
                Multiline::Joined
            };
            let want = if kind == ShellKind::PowerShell { Multiline::ShiftEnter } else { Multiline::Bracketed };
            assert_eq!(mode, want, "{:?}", self.term.modes());
            // A multi-line buffer runs as one command: one block, both lines'
            // output.
            let text = if kind == ShellKind::PowerShell {
                "Write-Output first\nWrite-Output second"
            } else {
                "echo first\necho second"
            };
            let mut buf = Vec::new();
            submit_bytes(text, mode, &mut buf);
            let (blocks, out) = self.submit(&buf);
            assert_eq!(blocks.len(), 1, "{out:?}");
            assert_eq!(blocks[0].exit(), Some(0));
            assert!(out.contains("first\r\n") && out.contains("second\r\n"), "{out:?}");
            // Tab hands the line to the shell, which completes it; the line
            // is then the shell's.
            let (partial, tab, rest) = if kind == ShellKind::PowerShell {
                ("Write-Outp", "\x1b[9;15;9;1;0;1_\x1b[9;15;9;0;0;1_", " handed\r")
            } else {
                ("ech", "\t", " handed\r")
            };
            let mut buf = Vec::new();
            handover_bytes(partial, mode, &mut buf);
            buf.extend_from_slice(tab.as_bytes());
            std::thread::sleep(std::time::Duration::from_millis(300));
            self.writer_write(&buf);
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let (blocks, out) = self.submit(rest.as_bytes());
            assert_eq!(blocks.last().and_then(|b| b.exit()), Some(0), "{out:?}");
            assert!(out.contains("handed\r\n"), "{out:?}");
        }

        /// Runs a TUI app (`cmd`) on the alternate screen: the editor is
        /// out of the way while it runs, and back at the next prompt once
        /// `quit` ends it.
        fn tui(&mut self, cmd: &str, quit: &str) {
            use crate::dock::active_prompt;
            std::thread::sleep(std::time::Duration::from_millis(300));
            let n = self.term.prompt_count();
            self.write(cmd);
            self.write("\r");
            self.until(cmd, |t| t.is_alt_screen());
            // Let the app draw its first screen.
            std::thread::sleep(std::time::Duration::from_millis(1000));
            self.drain();
            assert!(active_prompt(&self.term, true, None).is_none(), "{cmd}: the editor is active on its screen");
            self.write(quit);
            self.until("the next prompt", |t| {
                !t.is_alt_screen() && t.prompt_count() > n && t.at_prompt().is_some_and(|p| p.input.is_some())
            });
            assert!(active_prompt(&self.term, true, None).is_some(), "{cmd}: no editor at the next prompt");
            let b = self.term.blocks().iter().rev().find(|b| b.is_finished()).unwrap();
            assert_eq!(b.exit(), Some(0), "{cmd}");
        }

        /// Feeds what output has arrived, without waiting.
        fn drain(&mut self) {
            while let Ok(b) = self.rx.try_recv() {
                self.term.advance(&b);
                self.log.extend_from_slice(&b);
                let mut replies = Vec::new();
                self.term.take_responses(&mut replies);
                self.writer_write(&replies);
            }
        }

        fn writer_write(&mut self, bytes: &[u8]) {
            use std::io::Write;
            self.writer.write_all(bytes).unwrap();
        }

        /// An empty line and Ctrl+C at a prompt run nothing: a new prompt,
        /// no block finished.
        fn empty_line_and_ctrl_c(&mut self, ctrl_c: &str) {
            let finished = self.term.blocks().iter().filter(|b| b.is_finished()).count();
            for key in ["\r", ctrl_c] {
                // PSReadLine reads Ctrl+C as a key only once it is reading;
                // before that the console turns it into a signal.
                std::thread::sleep(std::time::Duration::from_millis(300));
                let n = self.term.prompt_count();
                self.write(key);
                self.until("a new prompt", |t| {
                    t.prompt_count() > n && t.at_prompt().is_some_and(|p| p.input.is_some())
                });
            }
            assert_eq!(self.term.blocks().iter().filter(|b| b.is_finished()).count(), finished);
        }
    }

    /// `--cwd` on a real shell: a drive's root, and a name with spaces and
    /// accents. `cwd` is how the shell writes the folder.
    fn live_chosen(program: &str, args: &[&str], cwd: impl Fn(&Path) -> String + Sync) {
        let stem = Path::new(program).file_stem().unwrap().to_string_lossy();
        let named = std::env::temp_dir().join(format!("brizna año nuevo {stem} {}", std::process::id()));
        std::fs::create_dir_all(&named).unwrap();
        let check = |dir: &Path| {
            let start = StartDir::Chosen(dir.into());
            let mut s = Live::spawn_edited(program, args, Some(&start), |_| {});
            // The user's profile loads first, however long it takes.
            s.wait = std::time::Duration::from_secs(150);
            s.prompt();
            assert_eq!(s.term.cwd().map(|c| c.path().to_string()), Some(cwd(dir)));
        };
        // Together: a slow profile is waited for once.
        std::thread::scope(|s| {
            for dir in [Path::new("C:\\"), &named] {
                let check = &check;
                s.spawn(move || check(dir));
            }
        });
        let _ = std::fs::remove_dir(&named);
    }

    #[test]
    #[ignore = "starts pwsh"]
    fn live_pwsh_chosen_directory() {
        live_chosen("pwsh.exe", &["-NoLogo"], |dir| dir.to_string_lossy().into_owned());
    }

    /// Over the config's own `--cd`.
    #[test]
    #[ignore = "starts WSL"]
    fn live_wsl_chosen_directory() {
        live_chosen("wsl.exe", &["--cd", "~"], |dir| {
            let unix = dropped_path(dir, ShellKind::Wsl);
            unix.trim_matches([' ', '\'']).trim_end_matches('/').to_string()
        });
    }

    /// Every shell the palette would offer on this machine reaches its
    /// prompt: with the integration's marks, or cmd's own.
    #[test]
    #[ignore = "starts every shell of the machine"]
    fn live_found_shells() {
        let found = crate::shells::list(&brizna_config::Config::default());
        assert!(found.len() >= 2, "{found:?}");
        let check = |s: crate::shells::Shell| {
            println!("{}: {} {:?}", s.name, s.program, s.args);
            let args: Vec<&str> = s.args.iter().map(String::as_str).collect();
            let mut live = Live::spawn(&s.program, &args);
            live.wait = std::time::Duration::from_secs(150);
            if s.name == "Command Prompt" {
                let home = std::env::var("USERPROFILE").unwrap();
                live.until("cmd's prompt", |t| {
                    (0..t.lines()).any(|r| {
                        let Some((cells, tables)) = t.screen_line(r as u64) else { return false };
                        let mut text = String::new();
                        cells.iter().for_each(|&c| tables.push_text(c, &mut text));
                        text.trim_end() == format!("{home}>")
                    })
                });
            } else {
                live.prompt();
                assert_eq!(live.run("echo ok"), Some(0), "{}", s.name);
            }
        };
        // Together: the slowest profile is waited for once.
        std::thread::scope(|scope| {
            for s in found {
                let (check, s) = (&check, (*s).clone());
                scope.spawn(move || check(s));
            }
        });
    }

    #[test]
    #[ignore = "starts WSL"]
    fn live_wsl_bash() {
        let mut s = Live::spawn("wsl.exe", &[]);
        live_posix(&mut s, "BASH_VERSION");
    }

    /// The same checklist on zsh, which must be installed in the default
    /// distro. WSL sets `SHELL` from the passwd entry whatever `WSLENV`
    /// says, so the wrapper gets zsh as `SHELL` inside the distro and takes
    /// its zsh branch, as for a user whose login shell is zsh.
    #[test]
    #[ignore = "starts WSL with zsh"]
    fn live_wsl_zsh() {
        let mut s = Live::spawn_edited("wsl.exe", &[], None, |args| {
            let last = args.last_mut().unwrap();
            assert_eq!(last, "exec sh \"$BRIZNA_SHELL_DIR/brizna.sh\"");
            *last = "exec env SHELL=\"$(command -v zsh)\" sh \"$BRIZNA_SHELL_DIR/brizna.sh\"".into();
        });
        live_posix(&mut s, "ZSH_VERSION");
    }

    /// The checklist on a WSL shell (bash or zsh), which sets `version`.
    fn live_posix(s: &mut Live, version: &str) {
        // The user's profile loads first, however long it takes.
        s.wait = std::time::Duration::from_secs(150);
        s.prompt();
        s.wait = std::time::Duration::from_secs(20);
        assert_eq!(s.run(&format!("[ -n \"${version}\" ]")), Some(0), "not the expected shell");
        assert_eq!(s.run("false"), Some(1));
        assert_eq!(s.run("(exit 7)"), Some(7));
        assert_eq!(s.run("true"), Some(0));
        // COLORTERM crosses into wsl through WSLENV.
        assert_eq!(s.run("[ \"$COLORTERM\" = truecolor ]"), Some(0));
        assert_eq!(s.run("cd /tmp"), Some(0));
        assert_eq!(
            s.term.cwd().map(|c| (c.path().to_string(), c.kind())),
            Some(("/tmp".into(), brizna_term::CwdKind::Posix))
        );
        // A multi-line command is one block.
        assert_eq!(s.run("for i in 1 2; do\necho $i\ndone"), Some(0));
        s.editor(ShellKind::Wsl);
        s.tui("vim -u NONE -N", ":q\r");
        s.tui("htop", "q");
        s.empty_line_and_ctrl_c("\x03");
        s.write("exit\r");
    }

    /// The uninstaller deletes the data by name (the rest: the test in
    /// `crates/config/src/lib.rs`).
    #[test]
    fn the_uninstaller_knows_every_script() {
        let ours: Vec<String> = FILES
            .iter()
            .map(|(name, _)| format!(r"DeleteDataFile('LOCALAPPDATA', 'shell\{}');", name.replace('/', r"\")))
            .collect();
        let theirs: Vec<&str> = include_str!("../../../installer/brizna.iss")
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with(r"DeleteDataFile('LOCALAPPDATA', 'shell\"))
            .collect();
        assert_eq!(theirs, ours);
    }

    #[test]
    fn scripts_install_once() {
        let dir = std::env::temp_dir().join(format!("brizna-shell-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        install(&dir).unwrap();
        for (name, text) in FILES {
            assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), *text);
            // Shell scripts must keep LF line ends for bash and zsh.
            assert!(!text.contains('\r'), "{name} has CR");
        }
        let ps1 = dir.join("brizna.ps1");
        let before = std::fs::metadata(&ps1).unwrap().modified().unwrap();
        std::fs::write(dir.join("brizna.sh"), "stale").unwrap();
        install(&dir).unwrap();
        assert_eq!(std::fs::metadata(&ps1).unwrap().modified().unwrap(), before);
        assert_eq!(std::fs::read_to_string(dir.join("brizna.sh")).unwrap(), FILES[1].1);
        // No temporary file left behind.
        assert!(std::fs::read_dir(&dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
