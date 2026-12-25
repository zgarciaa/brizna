//! `cargo xtask dist`: the zip and the installer a user downloads.
//!
//! Builds `brizna.exe` for x86-64-v2 (any CPU Windows 11 supports) into
//! `target\dist\build`, so the local `target-cpu=native` release build stays
//! as it is, then stages `target\dist\brizna-<version>\` with the exe,
//! Windows Terminal's ConPTY (`cargo xtask fetch-conpty`'s pinned files),
//! brizna's licenses, a generated `THIRD-PARTY.md` and a `README.txt`, and
//! zips it with Windows' own `tar.exe` into
//! `target\dist\brizna-<version>-x86_64-windows.zip` plus its SHA-256 in
//! `<zip>.sha256`. The same files, without `README.txt`, go into the
//! installer (`inno.rs`), `brizna-<version>-x86_64-setup.exe`. The version's
//! section of `CHANGELOG.md` goes to `target\dist\brizna-<version>-notes.md`,
//! the notes of its GitHub release.
//!
//! `--tag <tag>` (the release workflow, on a pushed tag) fails unless the
//! tag is `v` plus the workspace's version and its changelog section has a
//! date.
//!
//! `--older` also builds the installer as an older version into
//! `target\dist\older`, for `installer-check` (`installer_check.rs`).
//!
//! `--check` then unpacks the zip into an empty folder, turns portable mode
//! on and runs it like a user, with `APPDATA` and `LOCALAPPDATA` pointed at
//! empty folders: a command typed at the prompt and the window closed, its
//! config, window state, history and shell scripts must all be in `data\`
//! beside the exe and nothing of brizna's under either variable. It types
//! and clicks: leave the machine alone while it runs.

use crate::chrome::{click, key, point_at, raise};
use crate::{conpty, inno, window_of, workspace_root};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_RETURN, VK_SPACE};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, PostMessageW, WM_CLOSE};
use windows::core::HSTRING;

/// Replaces every rustflags of `.cargo/config.toml` (as the CI does):
/// x86-64-v2 is SSE4.2 and POPCNT, on every CPU Windows 11 supports.
const RUSTFLAGS: &str = "-C target-cpu=x86-64-v2 -C target-feature=+crt-static";
const TARGET: &str = "x86_64-pc-windows-msvc";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = "https://github.com/zgarciaa/brizna";
/// The version `--older` gives the same files, for `installer-check` to update
/// from. Once an installer is published, the last one takes its place, pinned
/// by its SHA-256 (docs/phase-5/m04-installer-check.md).
pub const OLDER: &str = "0.1.99";

/// `cargo xtask dist [--no-build] [--check] [--older] [--tag <tag>]`.
pub fn dist(args: &[String]) -> Result<bool, String> {
    let (mut build, mut check, mut older, mut tag) = (true, false, false, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--no-build" => build = false,
            "--check" => check = true,
            "--older" => older = true,
            "--tag" => tag = Some(it.next().ok_or("--tag needs a tag")?),
            _ => return Err(format!("dist: unknown argument {a} (--no-build, --check, --older, --tag)")),
        }
    }
    let root = workspace_root();
    // Before the build: a wrong tag or changelog fails at once.
    let changelog =
        std::fs::read_to_string(root.join("CHANGELOG.md")).map_err(|e| format!("read CHANGELOG.md: {e}"))?;
    let notes = release_notes(&changelog, VERSION)?;
    if let Some(tag) = tag {
        check_tag(tag, VERSION, &notes)?;
    }
    let out = root.join("target").join("dist");
    let exe = out.join("build").join("release").join("brizna.exe");
    if build {
        build_exe(&root, &out.join("build"))?;
    }
    if !exe.is_file() {
        return Err(format!("{} is missing: run `cargo xtask dist` without --no-build", exe.display()));
    }
    // `--no-build` after a version bump: an old exe under the new name.
    let built = file_version(&exe)?;
    if built != VERSION {
        return Err(format!("{} is {built}, not {VERSION}: run `cargo xtask dist` without --no-build", exe.display()));
    }
    let (conpty_dir, _) = conpty::ensure(&root)?;

    let name = format!("brizna-{VERSION}");
    let stage = out.join(&name);
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(|e| format!("create {}: {e}", stage.display()))?;
    let copy = |from: &Path, to: &str| {
        std::fs::copy(from, stage.join(to)).map(|_| ()).map_err(|e| format!("copy {}: {e}", from.display()))
    };
    copy(&exe, "brizna.exe")?;
    for (_, file) in conpty::FILES {
        copy(&conpty_dir.join(file), file)?;
    }
    copy(&root.join("LICENSE-MIT"), "LICENSE-MIT")?;
    copy(&root.join("LICENSE-APACHE"), "LICENSE-APACHE")?;
    let third = third_party(&root)?;
    write(&stage.join("THIRD-PARTY.md"), &third)?;
    write(&stage.join("README.txt"), &readme().replace('\n', "\r\n"))?;

    let zip = out.join(format!("{name}-x86_64-windows.zip"));
    let _ = std::fs::remove_file(&zip);
    let st = Command::new(conpty::system32("tar.exe"))
        .arg("-a")
        .arg("-c")
        .arg("-f")
        .arg(&zip)
        .arg("-C")
        .arg(&out)
        .arg(&name)
        .status()
        .map_err(|e| format!("tar: {e}"))?;
    if !st.success() {
        return Err(format!("tar -a -c -f {} failed", zip.display()));
    }
    let hash = write_sha256(&zip)?;
    let setup = inno::compile(&root, VERSION, &stage, &out, &format!("{name}-x86_64-setup"), false)?;
    let setup_hash = write_sha256(&setup)?;
    if older {
        inno::compile(&root, OLDER, &stage, &out.join("older"), &format!("brizna-{OLDER}-x86_64-setup"), false)?;
    }
    let notes_path = out.join(format!("{name}-notes.md"));
    write(&notes_path, &notes.text)?;

    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len() as f64 / (1024.0 * 1024.0)).unwrap_or(0.0);
    println!("dist: {name}");
    println!("  brizna.exe   {:.2} MB, version {built}", size(&stage.join("brizna.exe")));
    println!("  staged       {}", stage.display());
    println!("  zip          {} ({:.2} MB)", zip.display(), size(&zip));
    println!("  sha256       {hash}");
    println!("  installer    {} ({:.2} MB)", setup.display(), size(&setup));
    println!("  sha256       {setup_hash}");
    println!("  notes        {} (changelog: {})", notes_path.display(), notes.date);
    if check {
        return portable_check(&zip, &name);
    }
    Ok(true)
}

/// Writes `<file>.sha256` beside `file`, in `sha256sum` form. Returns the
/// hash.
fn write_sha256(file: &Path) -> Result<String, String> {
    let hash = conpty::sha256(file)?;
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    write(&file.with_file_name(format!("{name}.sha256")), &format!("{hash}  {name}\n"))?;
    Ok(hash)
}

/// A version's section of `CHANGELOG.md`.
#[derive(Debug, PartialEq)]
struct Notes {
    /// What follows the version in its heading: `2027-01-15`, `Unreleased`.
    date: String,
    text: String,
}

/// The section under `## [<version>] - <date>`, up to the next version or
/// the link references at the end of the file.
fn release_notes(changelog: &str, version: &str) -> Result<Notes, String> {
    let heading = format!("## [{version}]");
    let mut lines = changelog.lines();
    let date = lines
        .find_map(|l| l.strip_prefix(&heading))
        .ok_or_else(|| format!("CHANGELOG.md has no `{heading}` section"))?
        .trim_start_matches([' ', '-'])
        .trim_end()
        .to_string();
    let link = |l: &str| l.starts_with('[') && l.contains("]: ");
    let body: Vec<&str> = lines.take_while(|l| !l.starts_with("## ") && !link(l)).collect();
    let text = body.join("\n").trim().to_string();
    if text.is_empty() {
        return Err(format!("the `{heading}` section of CHANGELOG.md is empty"));
    }
    Ok(Notes { date, text: text + "\n" })
}

/// A release's tag is `v` plus the workspace's version, and its changelog
/// section says when (`YYYY-MM-DD`).
fn check_tag(tag: &str, version: &str, notes: &Notes) -> Result<(), String> {
    if tag.strip_prefix('v') != Some(version) {
        return Err(format!("tag {tag} is not v{version}, the version in Cargo.toml"));
    }
    let d = notes.date.as_bytes();
    let dated = d.len() == 10
        && d.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() });
    if !dated {
        return Err(format!("CHANGELOG.md: {version} needs its date (YYYY-MM-DD), not {:?}", notes.date));
    }
    Ok(())
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("write {}: {e}", path.display()))
}

fn build_exe(root: &Path, target_dir: &Path) -> Result<(), String> {
    println!("dist: cargo build --release --locked -p brizna-app, RUSTFLAGS={RUSTFLAGS}");
    let st = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["build", "--release", "--locked", "-p", "brizna-app", "--target", TARGET, "--target-dir"])
        .arg(target_dir)
        .env("RUSTFLAGS", RUSTFLAGS)
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .current_dir(root)
        .status()
        .map_err(|e| format!("cargo build: {e}"))?;
    if !st.success() {
        return Err("dist build failed".into());
    }
    // `--target` puts the exe under the triple; keep it where `--no-build`
    // and `mem-bench --exe` look for it.
    let built = target_dir.join(TARGET).join("release").join("brizna.exe");
    let to = target_dir.join("release");
    std::fs::create_dir_all(&to).map_err(|e| format!("create {}: {e}", to.display()))?;
    std::fs::copy(&built, to.join("brizna.exe")).map_err(|e| format!("copy {}: {e}", built.display()))?;
    Ok(())
}

/// The `FileVersion` string of `exe`'s version resource.
fn file_version(exe: &Path) -> Result<String, String> {
    let path = HSTRING::from(exe);
    unsafe {
        let len = GetFileVersionInfoSizeW(&path, None);
        if len == 0 {
            return Err(format!("{} has no version resource", exe.display()));
        }
        let mut data = vec![0u8; len as usize];
        GetFileVersionInfoW(&path, None, len, data.as_mut_ptr().cast())
            .map_err(|e| format!("GetFileVersionInfoW: {e}"))?;
        let mut value = std::ptr::null_mut();
        let mut chars = 0u32;
        if !VerQueryValueW(
            data.as_ptr().cast(),
            &HSTRING::from(r"\StringFileInfo\040904B0\FileVersion"),
            &mut value,
            &mut chars,
        )
        .as_bool()
            || value.is_null()
        {
            return Err(format!("{} has no FileVersion", exe.display()));
        }
        let s = std::slice::from_raw_parts(value as *const u16, chars as usize);
        Ok(String::from_utf16_lossy(s).trim_end_matches('\0').to_string())
    }
}

/// A crate compiled into `brizna.exe`.
struct Crate {
    name: String,
    version: String,
    license: String,
    repository: String,
}

/// The crates in `brizna-app`'s normal dependencies for the Windows target,
/// without proc macros (they run at build time, nothing of theirs is in the
/// exe) and without brizna's own, from `cargo tree`.
fn crates(root: &Path) -> Result<Vec<Crate>, String> {
    let out = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["tree", "-p", "brizna-app", "-e", "normal,no-proc-macro", "--target", TARGET])
        .args(["--prefix", "none", "--locked", "-f", "{p}|{l}|{r}"])
        .current_dir(root)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("cargo tree: {e}"))?;
    if !out.status.success() {
        return Err("cargo tree failed".into());
    }
    let mut seen = BTreeMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let line = line.trim().trim_end_matches(" (*)");
        let mut parts = line.splitn(3, '|');
        let (Some(pkg), Some(license), Some(repository)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        // `name vX.Y.Z`, followed by ` (<path>)` for a path dependency.
        let (id, source) = pkg.split_once(" (").unwrap_or((pkg, ""));
        let Some((name, version)) = id.split_once(" v") else {
            return Err(format!("cargo tree: unexpected package {pkg:?}"));
        };
        if !source.is_empty() {
            if name.starts_with("brizna-") {
                continue;
            }
            return Err(format!("{name} is not from crates.io ({source}: add its license by hand"));
        }
        if license.is_empty() {
            return Err(format!("{name} {version} declares no license"));
        }
        seen.entry((name.to_string(), version.to_string())).or_insert_with(|| Crate {
            name: name.to_string(),
            version: version.to_string(),
            license: license.to_string(),
            repository: repository.to_string(),
        });
    }
    if seen.is_empty() {
        return Err("cargo tree listed no crates".into());
    }
    Ok(seen.into_values().collect())
}

/// The license files at the top of `c`'s source in cargo's registry
/// (`LICENSE*`, `LICENCE*`, `COPYING*`, `COPYRIGHT*`, `NOTICE*`,
/// `UNLICENSE*`), name and text. None is an error: the zip would ship the
/// crate without its license.
fn license_files(c: &Crate) -> Result<Vec<(String, String)>, String> {
    let home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(".cargo")))
        .ok_or("neither CARGO_HOME nor USERPROFILE is set")?;
    let src = home.join("registry").join("src");
    let dir_name = format!("{}-{}", c.name, c.version);
    let dir = std::fs::read_dir(&src)
        .map_err(|e| format!("read {}: {e}", src.display()))?
        .flatten()
        .map(|index| index.path().join(&dir_name))
        .find(|d| d.is_dir())
        .ok_or_else(|| format!("{dir_name} is not in {}: run `cargo fetch`", src.display()))?;
    const PREFIXES: [&str; 6] = ["LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE"];
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| format!("read {}: {e}", dir.display()))?.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let upper = file.to_ascii_uppercase();
        if entry.path().is_file() && PREFIXES.iter().any(|p| upper.starts_with(p)) {
            let text = std::fs::read_to_string(entry.path()).map_err(|e| format!("read {file} of {dir_name}: {e}"))?;
            files.push((file, text.replace("\r\n", "\n").trim_end().to_string()));
        }
    }
    if files.is_empty() {
        return Err(format!("{dir_name} has no license file in {}", dir.display()));
    }
    files.sort();
    Ok(files)
}

/// `THIRD-PARTY.md`: the crates compiled into the exe with their licenses,
/// the Hack font it embeds, the ConPTY that ships beside it and Inno Setup,
/// whose code is in the installer, then every license text once, with the
/// files that hold it.
fn third_party(root: &Path) -> Result<String, String> {
    let crates = crates(root)?;
    let mut md = format!(
        "# Third-party software in brizna {VERSION}\n\n\
         `brizna.exe` is built from brizna's own crates (MIT OR Apache-2.0: `LICENSE-MIT`,\n\
         `LICENSE-APACHE`), the Rust standard library (MIT OR Apache-2.0) and the\n\
         crates below, compiled into it. It embeds the Hack font. `conpty.dll` and\n\
         `OpenConsole.exe` are Windows Terminal's ConPTY. The installer is built with\n\
         Inno Setup. Generated by `cargo xtask dist`.\n\n\
         ## Crates\n\n\
         | Crate | Version | License | Repository |\n\
         |---|---|---|---|\n"
    );
    for c in &crates {
        md.push_str(&format!("| {} | {} | {} | {} |\n", c.name, c.version, c.license, c.repository));
    }
    let hack = std::fs::read_to_string(root.join("assets").join("fonts").join("LICENSE-Hack.md"))
        .map_err(|e| format!("read LICENSE-Hack.md: {e}"))?;
    md.push_str(&format!("\n## Hack font\n\nhttps://github.com/source-foundry/Hack\n\n{}\n", hack.trim_end()));
    md.push_str(&format!(
        "\n## Windows Terminal's ConPTY\n\n\
         `conpty.dll` and `OpenConsole.exe` from Microsoft.Windows.Console.ConPTY {}, {}\n\n\
         ````text\n{}\n````\n",
        conpty::VERSION,
        conpty::PROJECT,
        conpty::LICENSE.trim_end()
    ));

    let license = inno::license(root)?;
    md.push_str(&format!(
        "\n## Inno Setup\n\n\
         The installer and the uninstaller are built with Inno Setup {}, {}. The zip has nothing of it.\n\n\
         ````text\n{}\n````\n",
        inno::VERSION,
        inno::PROJECT,
        license.trim_end()
    ));

    // Identical texts once, in the order first seen.
    let mut texts: Vec<(String, Vec<String>)> = Vec::new();
    for c in &crates {
        for (file, text) in license_files(c)? {
            let holder = format!("{} {} (`{file}`)", c.name, c.version);
            match texts.iter_mut().find(|(t, _)| *t == text) {
                Some((_, holders)) => holders.push(holder),
                None => texts.push((text, vec![holder])),
            }
        }
    }
    md.push_str("\n## Crate license texts\n\nEach text once, after the crates' files that hold it.\n");
    for (text, holders) in &texts {
        md.push_str(&format!("\n### {}\n\n````text\n{text}\n````\n", holders.join(", ")));
    }
    Ok(md)
}

/// `README.txt`, LF line ends (written with CRLF).
fn readme() -> String {
    format!(
        "brizna {VERSION}
============

A light, fast terminal for Windows, with a dark theme by default.
{REPO}

Run brizna.exe: nothing to install. It needs Windows 10 1809 or later,
x64, and a CPU with SSE4.2 (every CPU Windows 11 supports).

Files
-----

  brizna.exe        the terminal
  conpty.dll,       Windows Terminal's ConPTY, which runs the shells when
  OpenConsole.exe   [shell] conpty is \"auto\" (the default) or \"bundled\"
  LICENSE-MIT,      brizna's license: either one, at your option
  LICENSE-APACHE
  THIRD-PARTY.md    what brizna is built with, and their licenses

Where brizna keeps its files
---------------------------

By default, in your user profile:

  %APPDATA%\\brizna\\config.toml     settings (Ctrl+Shift+P, \"Open the config file\")
  %APPDATA%\\brizna\\window.toml     the size of the last window closed
  %LOCALAPPDATA%\\brizna\\history    commands run from the input editor
  %LOCALAPPDATA%\\brizna\\shell\\     the shell integration scripts

Portable mode: create an empty file named \"portable\" (no extension) next
to brizna.exe. brizna then keeps all four in a \"data\" folder beside it and
writes nothing under %APPDATA% or %LOCALAPPDATA%; move or copy the whole
folder to take your settings along. The shells you run keep their own
files where they always do (PowerShell's history, for one).

Every setting: {REPO}/blob/v{VERSION}/docs/config.md
"
    )
}

/// How long the portable check waits for each step.
const WAIT: Duration = Duration::from_secs(30);
/// What the portable check types at the prompt.
const COMMAND: &str = "echo portable";

fn wait_until(what: &str, cond: impl Fn() -> bool) -> Result<(), String> {
    let t0 = Instant::now();
    while !cond() {
        if t0.elapsed() > WAIT {
            return Err(format!("timed out waiting for {what}"));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

fn client(hwnd: HWND) -> RECT {
    let mut rc = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut rc) };
    rc
}

/// Types `text` (lowercase letters and spaces) and Enter with the real
/// keyboard.
fn type_line(text: &str) {
    for c in text.chars() {
        let vk = if c == ' ' { VK_SPACE } else { VIRTUAL_KEY(c.to_ascii_uppercase() as u16) };
        key(vk);
        std::thread::sleep(Duration::from_millis(30));
    }
    key(VK_RETURN);
}

/// Unpacks `zip` into `dir`.
pub fn unzip(zip: &Path, dir: &Path) -> Result<(), String> {
    let st = Command::new(conpty::system32("tar.exe"))
        .arg("-x")
        .arg("-f")
        .arg(zip)
        .arg("-C")
        .arg(dir)
        .status()
        .map_err(|e| format!("tar: {e}"))?;
    if !st.success() {
        return Err(format!("tar -x -f {} failed", zip.display()));
    }
    Ok(())
}

/// The unpacked zip, run portable: see the module doc.
fn portable_check(zip: &Path, name: &str) -> Result<bool, String> {
    let dir = zip.with_file_name("check");
    let _ = std::fs::remove_dir_all(&dir);
    let (appdata, local) = (dir.join("appdata"), dir.join("localappdata"));
    for d in [&dir, &appdata, &local] {
        std::fs::create_dir_all(d).map_err(|e| format!("create {}: {e}", d.display()))?;
    }
    unzip(zip, &dir)?;
    let app = dir.join(name);
    let shipped = top_entries(&app)?;
    write(&app.join("portable"), "")?;
    // Read from data\ or not: the window opens 900×500 only if it is.
    let data = app.join("data");
    std::fs::create_dir_all(&data).map_err(|e| format!("create {}: {e}", data.display()))?;
    write(&data.join("config.toml"), "[window]\nwidth = 900\nheight = 500\n")?;

    println!("dist --check: {} portable, APPDATA and LOCALAPPDATA empty", app.display());
    let mut child = Command::new(app.join("brizna.exe"))
        .current_dir(&dir)
        .env("APPDATA", &appdata)
        .env("LOCALAPPDATA", &local)
        .env_remove("BRIZNA_HISTORY")
        .env_remove("BRIZNA_BENCH")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("launch brizna.exe: {e}"))?;
    let pid = child.id();
    let run = (|| {
        // Shown before its first frame sizes it.
        wait_until("the window", || window_of(pid).is_some_and(|h| client(h).right > 0))?;
        let hwnd = window_of(pid).ok_or("the window went away")?;
        wait_until("the shell scripts in data\\shell", || data.join("shell").join("brizna.ps1").is_file())?;
        let history = data.join("history");
        let typed = || std::fs::read(&history).is_ok_and(|h| h.windows(COMMAND.len()).any(|w| w == COMMAND.as_bytes()));
        // The editor takes keys once the prompt is up: type until the
        // command reaches the history.
        let mut recorded = false;
        for _ in 0..4 {
            std::thread::sleep(Duration::from_secs(3));
            raise(hwnd);
            let rc = client(hwnd);
            point_at(hwnd, rc.right / 2, rc.bottom / 2)?;
            click();
            type_line(COMMAND);
            if wait_until("the history", typed).is_ok() {
                recorded = true;
                break;
            }
        }
        if !recorded {
            return Err("the command typed never reached data\\history".to_string());
        }
        unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.map_err(|e| format!("PostMessageW: {e}"))
    })();
    let exited = {
        let t0 = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break true,
                _ if t0.elapsed() > WAIT => break false,
                _ => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    };
    if !exited {
        let _ = child.kill();
    }
    run?;

    let mut ok = true;
    let mut check = |pass: bool, what: &str| {
        println!("  {what}: {}", if pass { "PASS" } else { "FAIL" });
        ok &= pass;
    };
    check(exited, "closing the window ends brizna");
    let state = std::fs::read_to_string(data.join("window.toml")).unwrap_or_default();
    let size =
        |k: &str| state.lines().find_map(|l| l.strip_prefix(k)?.trim().strip_prefix('=')?.trim().parse::<f32>().ok());
    let sized = matches!((size("width"), size("height")), (Some(w), Some(h)) if (w - 900.0).abs() <= 2.0 && (h - 500.0).abs() <= 2.0);
    check(sized, "data\\config.toml read (900×500) and data\\window.toml written with it");
    check(data.join("history").is_file(), "data\\history holds the command typed");
    check(data.join("shell").join("brizna.ps1").is_file(), "data\\shell holds the shell scripts");
    for (var, d) in [("APPDATA", &appdata), ("LOCALAPPDATA", &local)] {
        let theirs = top_entries(d)?;
        let pass = !theirs.iter().any(|e| e.eq_ignore_ascii_case("brizna"));
        check(pass, &format!("nothing of brizna's under {var} (found: {})", list(&theirs)));
    }
    let now = top_entries(&app)?;
    let added: Vec<String> = now.into_iter().filter(|e| !shipped.contains(e)).collect();
    let pass = added.iter().all(|e| e == "portable" || e == "data");
    check(pass, &format!("beside the exe only `portable` and `data` were added ({})", list(&added)));
    println!("dist --check: {}", if ok { "PASS" } else { "FAIL" });
    Ok(ok)
}

fn top_entries(dir: &Path) -> Result<Vec<String>, String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    Ok(v)
}

fn list(v: &[String]) -> String {
    if v.is_empty() { "nothing".into() } else { v.join(", ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "# Changelog\n\n## [Unreleased]\n\n## [0.2.0] - 2027-03-01\n\n### Fixed\n\n- b [link](x)\n\n\
                       ## [0.1.0] - Unreleased\n\nFirst.\n\n[0.1.0]: https://example.com\n";

    #[test]
    fn notes_are_the_version_section() {
        let n = release_notes(LOG, "0.2.0").unwrap();
        assert_eq!((n.date.as_str(), n.text.as_str()), ("2027-03-01", "### Fixed\n\n- b [link](x)\n"));
        let n = release_notes(&LOG.replace('\n', "\r\n"), "0.1.0").unwrap();
        assert_eq!((n.date.as_str(), n.text.as_str()), ("Unreleased", "First.\n"));
        assert!(release_notes(LOG, "0.3.0").is_err());
        assert!(release_notes(LOG, "Unreleased").is_err(), "an empty section");
    }

    #[test]
    fn a_tag_needs_the_version_and_a_date() {
        let (dated, not) = (release_notes(LOG, "0.2.0").unwrap(), release_notes(LOG, "0.1.0").unwrap());
        assert_eq!(check_tag("v0.2.0", "0.2.0", &dated), Ok(()));
        for tag in ["0.2.0", "v0.2.1", "v0.2.0-rc1", "vv0.2.0", ""] {
            assert!(check_tag(tag, "0.2.0", &dated).is_err(), "{tag}");
        }
        assert!(check_tag("v0.1.0", "0.1.0", &not).is_err());
    }

    #[test]
    fn the_changelog_has_this_version() {
        release_notes(include_str!("../../CHANGELOG.md"), VERSION).unwrap();
    }
}
