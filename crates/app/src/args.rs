//! The command line: `--cwd <folder>`, where the first pane starts. Explorer's
//! *Open brizna here* passes it (docs/phase-5/m05-open-here.md).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The folder `args` (without the program) asks for, and a line for each
/// argument that is not used: a mistake here never keeps brizna from starting.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> (Option<PathBuf>, Vec<String>) {
    let (mut cwd, mut problems) = (None, Vec::new());
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg != "--cwd" {
            problems.push(format!("unknown argument {} (brizna only takes --cwd <folder>)", arg.display()));
            continue;
        }
        match args.next().filter(|v| !v.is_empty()) {
            None => problems.push("--cwd needs a folder".into()),
            Some(value) => match folder(&value) {
                Some(dir) => cwd = Some(dir),
                None => problems.push(format!("--cwd: no folder {}", value.display())),
            },
        }
    }
    (cwd, problems)
}

/// `value` as a full path in its plain form (`C:\\.` is `C:\`), if it is a
/// folder.
fn folder(value: &OsStr) -> Option<PathBuf> {
    // `"C:\"` arrives as `C:"`: the quote, which no path can have, stands for
    // the backslash before it. Without one, `C:` would be another folder.
    let value = match value.to_str().and_then(|v| v.strip_suffix('"')) {
        Some(v) => OsString::from(format!("{v}\\")),
        None => value.to_owned(),
    };
    // `components` drops the backslash at the end, but a root's.
    let dir: PathBuf = std::path::absolute(Path::new(&value)).ok()?.components().collect();
    dir.is_dir().then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> (Option<PathBuf>, usize) {
        let (cwd, problems) = parse(args.iter().map(OsString::from));
        (cwd, problems.len())
    }

    #[test]
    fn a_folder() {
        assert_eq!(run(&[]), (None, 0));
        // As Explorer's command ends it, as people write it, and with the
        // quote that a backslash before it leaves.
        for (arg, want) in [
            (r"C:\\.", r"C:\"),
            (r"C:\", r"C:\"),
            ("C:\"", r"C:\"),
            (r"C:\Windows\.", r"C:\Windows"),
            (r"C:\Windows\", r"C:\Windows"),
            (r"C:\Windows", r"C:\Windows"),
            ("C:\\Windows\"", r"C:\Windows"),
            ("C:/Windows/System32/..", r"C:\Windows"),
        ] {
            let (cwd, problems) = run(&["--cwd", arg]);
            // As text: paths compare equal with and without the backslash.
            assert_eq!((cwd.unwrap().to_str(), problems), (Some(want), 0), "{arg}");
        }
        let dir = std::env::temp_dir().join(format!("brizna args ñandú {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (cwd, problems) = run(&["--cwd", &format!(r"{}\.", dir.display())]);
        std::fs::remove_dir(&dir).unwrap();
        assert_eq!((cwd, problems), (Some(dir), 0));
        // A relative one is from the folder brizna was started in.
        assert_eq!(run(&["--cwd", "src"]), (Some(std::env::current_dir().unwrap().join("src")), 0));
    }

    #[test]
    fn mistakes_are_told_and_skipped() {
        assert_eq!(run(&["--cwd"]), (None, 1));
        assert_eq!(run(&["--cwd", ""]), (None, 1));
        assert_eq!(run(&["--cwd", r"C:\does-not-exist"]), (None, 1));
        assert_eq!(run(&["--cwd", r"C:\Windows\explorer.exe"]), (None, 1), "a file");
        assert_eq!(run(&["--help"]), (None, 1));
        assert_eq!(run(&["-x", "--cwd", r"C:\Windows", "y"]), (Some(r"C:\Windows".into()), 2));
    }
}
