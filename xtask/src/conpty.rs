//! `cargo xtask fetch-conpty`: Windows Terminal's ConPTY (`conpty.dll` and
//! `OpenConsole.exe`, MIT) from its NuGet package, pinned by version and
//! SHA-256, next to the brizna builds in `target`. Only Windows' own tools:
//! `curl.exe` downloads, `certutil` hashes, `tar.exe` extracts (taken from
//! System32, so a Git Bash `curl` or GNU `tar` on the PATH is never used).
//! Nothing binary is checked in.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The pinned package. Updating it is a reviewed commit: the version, the
/// hash of its `.nupkg`, and the exports `brizna-pty` resolves checked with
/// `dumpbin /exports` on the new `conpty.dll`.
pub const VERSION: &str = "1.25.261109001";
const SHA256: &str = "3d77f535df848e44225c2a8912ac844fecb23f3057732b639f3034b587496f09";
const URL: &str = "https://www.nuget.org/api/v2/package/Microsoft.Windows.Console.ConPTY/";

/// The x64 files in the package and the names they take beside the exe
/// (`conpty.dll` looks for `OpenConsole.exe` in its own folder first).
const FILES: [(&str, &str); 2] = [
    ("runtimes/win-x64/native/conpty.dll", "conpty.dll"),
    ("build/native/runtimes/x64/OpenConsole.exe", "OpenConsole.exe"),
];

/// The build folders whose `brizna.exe` gets the files.
const PROFILES: [&str; 3] = ["debug", "release", "profiling"];

fn system32(tool: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32").join(tool)
}

/// `file`'s SHA-256 in lowercase hex, by `certutil -hashfile`. Its output
/// is localized: the hash is the line of 64 hex digits (older versions put
/// spaces between the bytes).
fn sha256(file: &Path) -> Result<String, String> {
    let out = Command::new(system32("certutil.exe"))
        .arg("-hashfile")
        .arg(file)
        .arg("SHA256")
        .output()
        .map_err(|e| format!("certutil: {e}"))?;
    if !out.status.success() {
        return Err(format!("certutil -hashfile {} failed", file.display()));
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.replace(' ', "").to_ascii_lowercase())
        .find(|l| l.len() == 64 && l.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| format!("no SHA-256 in certutil's output for {}", file.display()))
}

/// Downloads the package to `nupkg` and checks its hash; a mismatch deletes
/// it and fails.
fn download(nupkg: &Path) -> Result<(), String> {
    let part = nupkg.with_extension("part");
    let url = format!("{URL}{VERSION}");
    println!("fetch-conpty: downloading {url}");
    let st = Command::new(system32("curl.exe"))
        .args(["-fsSL", "--retry", "2", "-o"])
        .arg(&part)
        .arg(&url)
        .status()
        .map_err(|e| format!("curl: {e}"))?;
    if !st.success() {
        let _ = std::fs::remove_file(&part);
        return Err(format!("curl failed on {url}"));
    }
    let got = sha256(&part)?;
    if got != SHA256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{url}: SHA-256 {got}, expected {SHA256}; deleted"));
    }
    std::fs::rename(&part, nupkg).map_err(|e| format!("rename {}: {e}", part.display()))
}

/// Extracts the x64 files from `nupkg` into `dir`, flat.
fn extract(nupkg: &Path, dir: &Path) -> Result<(), String> {
    let tmp = dir.join("extract");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
    let st = Command::new(system32("tar.exe"))
        .arg("-xf")
        .arg(nupkg)
        .arg("-C")
        .arg(&tmp)
        .args(FILES.map(|(inner, _)| inner))
        .status()
        .map_err(|e| format!("tar: {e}"))?;
    if !st.success() {
        return Err(format!("tar -xf {} failed", nupkg.display()));
    }
    for (inner, name) in FILES {
        std::fs::rename(tmp.join(inner), dir.join(name)).map_err(|e| format!("move {name}: {e}"))?;
    }
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

/// Copies `from` to `to` unless `to` already holds the same bytes.
/// Returns whether it copied.
fn copy_if_changed(from: &Path, to: &Path) -> Result<bool, String> {
    let same = match (std::fs::read(from), std::fs::read(to)) {
        (Ok(a), Ok(b)) => a == b,
        (Err(e), _) => return Err(format!("read {}: {e}", from.display())),
        _ => false,
    };
    if same {
        return Ok(false);
    }
    std::fs::copy(from, to).map_err(|e| format!("copy to {}: {e}", to.display()))?;
    Ok(true)
}

/// Makes sure the pinned files are in `target\conpty\<VERSION>` (fetched
/// and hashed when they are not), then copies them next to every
/// `target\<profile>\brizna.exe` and into each of `also`. Returns the
/// folder with the files.
pub fn fetch(root: &Path, also: &[PathBuf]) -> Result<PathBuf, String> {
    let base = root.join("target").join("conpty");
    let dir = base.join(VERSION);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let nupkg = base.join(format!("Microsoft.Windows.Console.ConPTY.{VERSION}.nupkg"));
    let hashed = nupkg.is_file() && sha256(&nupkg)? == SHA256;
    let extracted = FILES.iter().all(|(_, name)| dir.join(name).is_file());
    if !hashed {
        download(&nupkg)?;
    }
    if !hashed || !extracted {
        extract(&nupkg, &dir)?;
        println!("fetch-conpty: {VERSION} in {}", dir.display());
    }

    let targets = PROFILES
        .iter()
        .map(|p| root.join("target").join(p))
        .filter(|d| d.join("brizna.exe").is_file())
        .chain(also.iter().cloned());
    let mut copied = Vec::new();
    for to in targets {
        for (_, name) in FILES {
            if copy_if_changed(&dir.join(name), &to.join(name))? {
                copied.push(to.join(name));
            }
        }
    }
    for c in &copied {
        println!("fetch-conpty: copied {}", c.display());
    }
    if hashed && extracted && copied.is_empty() {
        println!("fetch-conpty: {VERSION} up to date");
    }
    Ok(dir)
}

/// `cargo xtask fetch-conpty`.
pub fn fetch_conpty(args: &[String], root: &Path) -> Result<bool, String> {
    if let Some(a) = args.first() {
        return Err(format!("fetch-conpty takes no arguments, got {a}"));
    }
    fetch(root, &[]).map(|_| true)
}
