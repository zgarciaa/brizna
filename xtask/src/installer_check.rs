//! `cargo xtask installer-check`: installs, updates and uninstalls the
//! installer (docs/phase-5/m04-installer-check.md) and checks the files, the
//! registry entry and the exit code of each step.
//!
//! By default it builds the script's test variant, which shares no name with
//! a real brizna, from the files `cargo xtask dist` staged. With
//! `--published <setup.exe>` it runs the file to be published, under the real
//! names: only on a GitHub-hosted runner without a trace of brizna
//! (`published_allowed`). Neither starts `brizna.exe`.
//!
//! The logs of every installer and uninstaller stay in
//! `target\installer-check\logs`.

use crate::{conpty, descendants, dist, inno, kill, workspace_root};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegDeleteTreeW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, EnumChildWindows, EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WM_GETTEXT,
};
use windows::core::{BOOL, HSTRING};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const SILENT: [&str; 3] = ["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"];
/// Setup's exit code when `PrepareToInstall` stops it.
const REFUSED: i32 = 7;
/// How long an installer, or one of its questions, may take.
const WAIT: Duration = Duration::from_secs(120);

/// The names one variant of the script uses.
#[derive(Debug, PartialEq)]
struct Names {
    /// `AppId`.
    id: String,
    /// The Start menu and the uninstall entry.
    name: String,
    /// The program's folder, the data folders and the Explorer entry's keys.
    folder: String,
}

impl Names {
    /// From the script's `#define`s: the test variant's come first.
    fn of(script: &str, test: bool) -> Result<Self, String> {
        let get = |what: &str| {
            let prefix = format!("#define {what} \"");
            let all: Vec<&str> =
                script.lines().filter_map(|l| l.trim().strip_prefix(&prefix)?.strip_suffix('"')).collect();
            match all[..] {
                [first, second] => Ok(if test { first } else { second }.to_string()),
                _ => Err(format!("{}: expected two `#define {what}`, found {}", inno::SCRIPT, all.len())),
            }
        };
        Ok(Self { id: get("Id")?, name: get("Name")?, folder: get("Folder")? })
    }

    fn uninstall_key(&self) -> String {
        format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{}_is1", self.id)
    }

    /// The keys of *Open brizna here*: on a folder, on the background of an
    /// open one and on a drive.
    fn open_here_keys(&self) -> [String; 3] {
        ["Directory", r"Directory\Background", "Drive"]
            .map(|place| format!(r"Software\Classes\{place}\shell\{}", self.folder))
    }

    /// The folder under `var`, `APPDATA` or `LOCALAPPDATA`, as brizna and the
    /// script read it.
    fn data(&self, var: &str) -> Result<PathBuf, String> {
        Ok(env_path(var)?.join(&self.folder))
    }

    /// The shortcut in `folder`, `Programs` (the Start menu) or `Desktop`.
    fn shortcut(&self, folder: &str) -> Result<PathBuf, String> {
        let key = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders";
        let dir = reg_string(HKEY_CURRENT_USER, key, folder).ok_or(format!("no {folder} folder in the registry"))?;
        Ok(PathBuf::from(dir).join(format!("{}.lnk", self.name)))
    }
}

/// The data files the uninstaller knows, as (variable, file). Tests of
/// `brizna-config` and `brizna-app` keep that list equal to brizna's.
fn data_files(script: &str) -> Vec<(String, String)> {
    script
        .lines()
        .filter_map(|l| {
            let args = l.trim().strip_prefix("DeleteDataFile('")?.strip_suffix("');")?;
            let (var, file) = args.split_once("', '")?;
            Some((var.to_string(), file.to_string()))
        })
        .collect()
}

/// The two locks of `--published`: a machine thrown away afterwards, and no
/// trace of brizna on it.
fn published_allowed(env: impl Fn(&str) -> Option<String>, traces: &[String]) -> Result<(), String> {
    for (var, want) in [("GITHUB_ACTIONS", "true"), ("RUNNER_ENVIRONMENT", "github-hosted")] {
        if env(var).as_deref() != Some(want) {
            return Err(format!("--published uses the names of a real brizna: only on a hosted runner ({var}={want})"));
        }
    }
    if !traces.is_empty() {
        return Err(format!("--published: this machine has a brizna: {}", traces.join(", ")));
    }
    Ok(())
}

/// What a brizna under these names has left on this machine.
fn traces(names: &Names) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut keys = vec![names.uninstall_key()];
    keys.extend(names.open_here_keys());
    for key in &keys {
        for (root, label) in [(HKEY_CURRENT_USER, "HKCU"), (HKEY_LOCAL_MACHINE, "HKLM")] {
            if reg_exists(root, key) {
                found.push(format!(r"{label}\{key}"));
            }
        }
    }
    let paths = [
        names.data("APPDATA")?,
        names.data("LOCALAPPDATA")?,
        default_folder(names)?,
        names.shortcut("Programs")?,
        names.shortcut("Desktop")?,
    ];
    // Also a link to nowhere.
    found.extend(paths.iter().filter(|p| p.symlink_metadata().is_ok()).map(|p| p.display().to_string()));
    Ok(found)
}

/// Where the installer goes when nobody says otherwise.
fn default_folder(names: &Names) -> Result<PathBuf, String> {
    Ok(env_path("LOCALAPPDATA")?.join("Programs").join(&names.folder))
}

fn env_path(var: &str) -> Result<PathBuf, String> {
    let path = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute());
    path.ok_or_else(|| format!("{var} is not set to a full path"))
}

fn reg_exists(root: HKEY, key: &str) -> bool {
    [KEY_WOW64_64KEY, KEY_WOW64_32KEY].iter().any(|view| {
        let mut h = HKEY::default();
        let ok = unsafe { RegOpenKeyExW(root, &HSTRING::from(key), None, KEY_READ | *view, &mut h) } == ERROR_SUCCESS;
        if ok {
            let _ = unsafe { RegCloseKey(h) };
        }
        ok
    })
}

fn reg_string(root: HKEY, key: &str, value: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut bytes = size_of_val(&buf) as u32;
    let (key, value) = (HSTRING::from(key), HSTRING::from(value));
    let data = Some(buf.as_mut_ptr().cast());
    let r = unsafe { RegGetValueW(root, &key, &value, RRF_RT_REG_SZ, None, data, Some(&mut bytes)) };
    (r == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buf[..bytes as usize / 2]).trim_end_matches('\0').into())
}

/// Writes the unnamed value of a key of the user, creating the key.
fn reg_write(key: &str, text: &str) -> Result<(), String> {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let (data, bytes) = (wide.as_ptr().cast(), size_of_val(&wide[..]) as u32);
    let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), None, REG_SZ.0, Some(data), bytes) };
    if r == ERROR_SUCCESS { Ok(()) } else { Err(format!("write {key}: error {}", r.0)) }
}

/// Every file under a folder with its bytes, and every folder in it (its name
/// ends in `\`).
type Tree = BTreeMap<String, Vec<u8>>;

/// Empty if there is no `dir`.
fn tree(dir: &Path) -> Result<Tree, String> {
    fn walk(dir: &Path, prefix: &str, out: &mut Tree) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type()?.is_dir() {
                let name = name + r"\";
                walk(&entry.path(), &name, out)?;
                out.insert(name, Vec::new());
            } else {
                out.insert(name, std::fs::read(entry.path())?);
            }
        }
        Ok(())
    }
    let mut out = Tree::new();
    if dir.exists() {
        walk(dir, "", &mut out).map_err(|e| format!("read {}: {e}", dir.display()))?;
    }
    Ok(out)
}

fn create_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))
}

fn write(path: &Path, bytes: impl AsRef<[u8]>) -> Result<(), String> {
    create_dir(path.parent().ok_or("a file without a folder")?)?;
    std::fs::write(path, bytes).map_err(|e| format!("write {}: {e}", path.display()))
}

fn remove_dir(dir: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("remove {}: {e}", dir.display())),
        _ => Ok(()),
    }
}

/// `xtask hold-dll <dll>`: keeps it loaded, as a running brizna does, until
/// its input closes.
pub fn hold_dll(args: &[String]) -> Result<(), String> {
    let dll = args.first().ok_or("hold-dll needs a file")?;
    unsafe { LoadLibraryW(&HSTRING::from(dll)) }.map_err(|e| format!("load {dll}: {e}"))?;
    println!("held");
    let _ = std::io::stdout().flush();
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    Ok(())
}

/// A process of its own that holds a DLL.
struct Holder(Child);

impl Holder {
    fn new(dll: &Path) -> Result<Self, String> {
        let me = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let mut child = Command::new(me)
            .arg("hold-dll")
            .arg(dll)
            // Its own console: closing it must not reach this process.
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("hold-dll: {e}"))?;
        let out = child.stdout.take().ok_or("hold-dll has no output")?;
        let holder = Self(child);
        let mut line = String::new();
        let _ = BufReader::new(out).read_line(&mut line);
        if line.trim() != "held" {
            return Err(format!("hold-dll could not load {}", dll.display()));
        }
        Ok(holder)
    }

    fn alive(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Waits for `child` and for what it leaves running: the uninstaller's first
/// process ends before the second, which does the work. `child` keeps its
/// process id from being reused meanwhile. Returns `child`'s exit code.
fn wait_all(child: &mut Child) -> Result<i32, String> {
    let t0 = Instant::now();
    loop {
        let status = child.try_wait().map_err(|e| format!("wait: {e}"))?;
        if let Some(status) = status
            && descendants(child.id()).is_empty()
        {
            return Ok(status.code().unwrap_or(-1));
        }
        if t0.elapsed() > WAIT {
            kill_all(child);
            return Err(format!("still running after {} s", WAIT.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn kill_all(child: &mut Child) {
    let below = descendants(child.id());
    let _ = child.kill();
    for (pid, _) in below {
        kill(pid);
    }
}

/// The text of a window or control, also of another process, which
/// `GetWindowTextW` does not read.
fn text_of(hwnd: HWND) -> String {
    let mut buf = [0u16; 1024];
    let mut len = 0usize;
    let (size, text) = (WPARAM(buf.len()), LPARAM(buf.as_mut_ptr() as isize));
    unsafe { SendMessageTimeoutW(hwnd, WM_GETTEXT, size, text, SMTO_ABORTIFHUNG, 1000, Some(&mut len)) };
    String::from_utf16_lossy(&buf[..len.min(buf.len())])
}

unsafe extern "system" fn push_window(hwnd: HWND, lp: LPARAM) -> BOOL {
    unsafe { &mut *(lp.0 as *mut Vec<HWND>) }.push(hwnd);
    BOOL(1)
}

/// The visible windows of `pids`, each with its controls and their texts.
fn windows_of(pids: &[u32]) -> Vec<Vec<(HWND, String)>> {
    let mut top: Vec<HWND> = Vec::new();
    let _ = unsafe { EnumWindows(Some(push_window), LPARAM(&raw mut top as isize)) };
    top.retain(|h| {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(*h, Some(&mut pid)) };
        pids.contains(&pid) && unsafe { IsWindowVisible(*h) }.as_bool()
    });
    top.into_iter()
        .map(|h| {
            let mut all = vec![h];
            let _ = unsafe { EnumChildWindows(Some(h), Some(push_window), LPARAM(&raw mut all as isize)) };
            all.into_iter().map(|h| (h, text_of(h))).collect()
        })
        .collect()
}

/// Waits for the question of `child` that says `phrase`, presses `button` and
/// waits for it to go.
fn answer(child: &Child, phrase: &str, button: &str) -> Result<(), String> {
    let t0 = Instant::now();
    let mut pressed = false;
    loop {
        let mut pids = vec![child.id()];
        pids.extend(descendants(child.id()).iter().map(|(pid, _)| *pid));
        let windows = windows_of(&pids);
        match windows.iter().find(|w| w.iter().any(|(_, t)| t.contains(phrase))) {
            None if pressed => return Ok(()),
            None => {}
            // Again while it is there: a window still opening can miss it.
            Some(w) => {
                if let Some((h, _)) = w.iter().find(|(_, t)| t.replace('&', "") == button) {
                    pressed = unsafe { PostMessageW(Some(*h), BM_CLICK, WPARAM(0), LPARAM(0)) }.is_ok();
                }
            }
        }
        if t0.elapsed() > WAIT {
            let texts: Vec<Vec<&String>> = windows.iter().map(|w| w.iter().map(|(_, t)| t).collect()).collect();
            return Err(format!("no answer to {phrase:?} with {button:?}; its windows: {texts:?}"));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The installers under test, and how it goes.
struct Check {
    names: Names,
    setup: PathBuf,
    older: PathBuf,
    /// What an installed brizna must have: the zip's files.
    files: Tree,
    logs: PathBuf,
    ran: usize,
    ok: bool,
}

impl Check {
    fn check(&mut self, pass: bool, what: &str) {
        println!("  {}  {what}", if pass { "PASS" } else { "FAIL" });
        self.ok &= pass;
    }

    fn command(&mut self, exe: &Path, args: &[&str]) -> Command {
        self.ran += 1;
        let stem = exe.file_stem().unwrap_or_default().to_string_lossy();
        let log = self.logs.join(format!("{:02}-{stem}.log", self.ran));
        let mut c = Command::new(exe);
        // Not in the program's folder: that would hold it.
        c.current_dir(&self.logs).args(args).raw_arg(format!("/LOG=\"{}\"", log.display()));
        c
    }

    fn run(&mut self, mut c: Command) -> Result<i32, String> {
        let what = c.get_program().to_string_lossy().into_owned();
        let mut child = c.spawn().map_err(|e| format!("run {what}: {e}"))?;
        wait_all(&mut child).map_err(|e| format!("{what}: {e}"))
    }

    fn install(&mut self, setup: &Path, dir: Option<&Path>, more: &[&str]) -> Result<i32, String> {
        let mut c = self.command(setup, &[&SILENT[..], more].concat());
        if let Some(dir) = dir {
            // Inno Setup wants the quotes after the `=`.
            c.raw_arg(format!("/DIR=\"{}\"", dir.display()));
        }
        self.run(c)
    }

    fn uninstall(&mut self, dir: &Path) -> Result<i32, String> {
        let c = self.command(&dir.join("unins000.exe"), &SILENT);
        self.run(c)
    }

    fn entry(&self, value: &str) -> Option<String> {
        reg_string(HKEY_CURRENT_USER, &self.names.uninstall_key(), value)
    }

    /// `dir` has the staged files and the uninstaller, and the entry says so.
    fn check_installed(&mut self, dir: &Path, version: &str) -> Result<(), String> {
        let mut found = tree(dir)?;
        let uninstaller = found.remove("unins000.exe").is_some() && found.remove("unins000.dat").is_some();
        self.check(uninstaller && found == self.files, "the files are the staged ones, and the uninstaller");
        let here = self.entry("InstallLocation").is_some_and(|p| Path::new(p.trim_end_matches('\\')) == dir);
        let entry = self.entry("DisplayVersion").as_deref() == Some(version) && here;
        self.check(entry, &format!("the uninstall entry says {version} and this folder"));
        let machine = reg_exists(HKEY_LOCAL_MACHINE, &self.names.uninstall_key());
        self.check(!machine, "no entry for the whole machine");
        let (menu, desktop) = (self.names.shortcut("Programs")?, self.names.shortcut("Desktop")?);
        self.check(menu.is_file() && !desktop.exists(), "a shortcut in the Start menu and none on the desktop");
        Ok(())
    }

    /// *Open brizna here* starts the brizna of `dir`, or is not there at all.
    fn check_open_here(&mut self, dir: Option<&Path>) {
        let keys = self.names.open_here_keys();
        let Some(dir) = dir else {
            let none = !keys.iter().any(|k| reg_exists(HKEY_CURRENT_USER, k));
            return self.check(none, "no Open brizna here in Explorer");
        };
        let exe = format!("\"{}\"", dir.join("brizna.exe").display());
        let (text, command) = (format!("Open {} here", self.names.name), format!(r#"{exe} --cwd "%V\.""#));
        let right = keys.iter().all(|k| {
            let get = |key: &str, value: &str| reg_string(HKEY_CURRENT_USER, key, value);
            get(k, "").as_ref() == Some(&text)
                && get(k, "Icon").as_ref() == Some(&exe)
                && get(&format!(r"{k}\command"), "").as_ref() == Some(&command)
        });
        self.check(right, "Open brizna here on folders, their background and drives");
    }

    /// The entry and the shortcut are gone, and `dir` has only `left`, or is
    /// gone too.
    fn check_uninstalled(&mut self, dir: &Path, left: &Tree) -> Result<(), String> {
        let found = tree(dir)?;
        let names: Vec<&String> = found.keys().collect();
        let what = format!("brizna's files are gone (left: {names:?})");
        self.check(found == *left && dir.exists() != left.is_empty(), &what);
        let entry = reg_exists(HKEY_CURRENT_USER, &self.names.uninstall_key());
        let shortcut = self.names.shortcut("Programs")?.exists();
        self.check(!entry && !shortcut, "the entry and the shortcut are gone");
        Ok(())
    }

    fn data(&self) -> Result<[Tree; 2], String> {
        Ok([tree(&self.names.data("APPDATA")?)?, tree(&self.names.data("LOCALAPPDATA")?)?])
    }

    fn check_data(&mut self, before: &[Tree; 2]) -> Result<(), String> {
        let same = self.data()? == *before;
        self.check(same, "the data is the same, byte for byte");
        Ok(())
    }

    /// Changes every installed file but the one a process will hold, so that
    /// any file an installer writes shows.
    fn spoil(&self, dir: &Path) -> Result<(), String> {
        for name in self.files.keys().filter(|n| *n != "conpty.dll") {
            let path = dir.join(name);
            std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .and_then(|mut f| f.write_all(b"changed"))
                .map_err(|e| format!("change {}: {e}", path.display()))?;
        }
        Ok(())
    }

    /// Nothing changed in `dir` or in its entry, and `holder` still runs.
    fn check_untouched(&mut self, dir: &Path, before: &Tree, holder: &mut Holder) -> Result<(), String> {
        let same = tree(dir)? == *before && self.entry("DisplayVersion").as_deref() == Some(VERSION);
        self.check(same, "it changed nothing");
        self.check(holder.alive(), "what uses brizna is still running");
        Ok(())
    }

    /// The six steps, in `work`. The first install goes to `first`, or where
    /// the installer chooses.
    fn steps(&mut self, work: &Path, first: Option<&Path>, data_files: &[(String, String)]) -> Result<(), String> {
        let (setup, older) = (self.setup.clone(), self.older.clone());

        println!("1. install, silent");
        let program = first.map_or_else(|| default_folder(&self.names), |p| Ok(p.to_path_buf()))?;
        let code = self.install(&setup, first, &[])?;
        self.check(code == 0, &format!("exit code 0 ({code})"));
        self.check_installed(&program, VERSION)?;
        let empty = self.data()?.iter().all(Tree::is_empty);
        self.check(empty, "no data written");
        self.check_open_here(None);
        let code = self.uninstall(&program)?;
        self.check(code == 0, &format!("uninstalled, exit code 0 ({code})"));
        self.check_uninstalled(&program, &Tree::new())?;

        println!("2. update from {}, in another folder", dist::OLDER);
        let app = work.join("another folder");
        let code = self.install(&older, Some(&app), &["/MERGETASKS=openhere"])?;
        self.check(code == 0, &format!("the older one, exit code 0 ({code})"));
        self.check_installed(&app, dist::OLDER)?;
        self.check_open_here(Some(&app));
        for (var, file) in data_files {
            write(&self.names.data(var)?.join(file), format!("the user's {file}\n"))?;
        }
        let data = self.data()?;
        self.spoil(&app)?;
        let code = self.install(&setup, None, &[])?;
        self.check(code == 0, &format!("exit code 0 ({code})"));
        self.check_installed(&app, VERSION)?;
        self.check_data(&data)?;
        self.check_open_here(Some(&app));
        let code = self.install(&setup, None, &["/MERGETASKS=!openhere"])?;
        self.check(code == 0, &format!("again without Open brizna here ({code})"));
        self.check_open_here(None);
        // Somebody's own entry under the same name stays.
        let theirs = format!(r"{}\command", self.names.open_here_keys()[0]);
        reg_write(&theirs, "theirs.exe")?;
        let code = self.install(&setup, None, &[])?;
        let kept = reg_string(HKEY_CURRENT_USER, &theirs, "").as_deref() == Some("theirs.exe");
        self.check(code == 0 && kept, &format!("an entry that is not brizna's stays ({code})"));
        let code = self.install(&setup, None, &["/MERGETASKS=openhere"])?;
        self.check(code == 0, &format!("and with it ({code})"));
        self.check_open_here(Some(&app));

        println!("3. with brizna in use, silent");
        self.spoil(&app)?;
        let before = tree(&app)?;
        let mut holder = Holder::new(&app.join("conpty.dll"))?;
        for more in [&[][..], &["/CLOSEAPPLICATIONS", "/FORCECLOSEAPPLICATIONS"]] {
            let code = self.install(&older, None, more)?;
            self.check(code == REFUSED, &format!("the installer {more:?} exits with {REFUSED} ({code})"));
            self.check_untouched(&app, &before, &mut holder)?;
        }
        let code = self.uninstall(&app)?;
        self.check(code != 0, &format!("the uninstaller fails ({code})"));
        self.check_untouched(&app, &before, &mut holder)?;
        drop(holder);
        let copy = work.join("a copy").join("conpty.dll");
        write(&copy, &self.files["conpty.dll"])?;
        let elsewhere = Holder::new(&copy)?;
        let code = self.install(&setup, None, &[])?;
        self.check(code == 0, &format!("a copy in use elsewhere does not block the installer ({code})"));
        self.check_installed(&app, VERSION)?;

        println!("4. folders that are refused");
        let portable = work.join("portable copy");
        write(&portable.join("portable"), "")?;
        for dir in [self.names.data("APPDATA")?, self.names.data("LOCALAPPDATA")?, portable] {
            let before = tree(&dir)?;
            let code = self.install(&setup, Some(&dir), &[])?;
            let same = tree(&dir)? == before;
            self.check(code == REFUSED && same, &format!("{} ({code})", dir.display()));
        }
        self.check_installed(&app, VERSION)?;

        println!("5. uninstall, silent");
        write(&app.join("mine.txt"), "mine\n")?;
        write(&app.join("data").join("config.toml"), "portable\n")?;
        let mut left = tree(&app)?;
        left.retain(|name, _| name == "mine.txt" || name.starts_with(r"data\"));
        let code = self.uninstall(&app)?;
        self.check(code == 0, &format!("exit code 0, with a copy in use elsewhere ({code})"));
        drop(elsewhere);
        self.check_uninstalled(&app, &left)?;
        self.check_open_here(None);
        self.check_data(&data)?;

        println!("6. uninstall, answering Yes");
        let code = self.install(&setup, Some(&app), &[])?;
        self.check(code == 0, &format!("installed again ({code})"));
        write(&self.names.data("APPDATA")?.join("config.toml.1.tmp"), "cut short\n")?;
        write(&self.names.data("APPDATA")?.join("mine.txt"), "mine\n")?;
        let mut c = self.command(&app.join("unins000.exe"), &["/NORESTART"]);
        let mut child = c.spawn().map_err(|e| format!("run the uninstaller: {e}"))?;
        let answered = answer(&child, "completely remove", "Yes")
            .and_then(|()| answer(&child, "settings and command history", "Yes"))
            .and_then(|()| answer(&child, "successfully removed", "OK"));
        if let Err(e) = answered {
            kill_all(&mut child);
            return Err(e);
        }
        let code = wait_all(&mut child)?;
        self.check(code == 0, &format!("exit code 0 ({code})"));
        self.check_uninstalled(&app, &left)?;
        let [roaming, local] = self.data()?;
        let mine = roaming.len() == 1 && roaming.contains_key("mine.txt");
        self.check(mine, "of the settings' folder, only the file that is not brizna's is left");
        let gone = local.is_empty() && !self.names.data("LOCALAPPDATA")?.exists();
        self.check(gone, "the history, the scripts and their folder are gone");
        Ok(())
    }
}

/// Removes what a run of the test variant leaves. Never the real names.
fn clean_test(names: &Names) -> Result<(), String> {
    if !names.id.ends_with(".test") {
        return Err(format!("{} is not the test variant", names.id));
    }
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(names.uninstall_key())) };
    for key in names.open_here_keys() {
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
    }
    let _ = std::fs::remove_file(names.shortcut("Programs")?);
    remove_dir(&names.data("APPDATA")?)?;
    remove_dir(&names.data("LOCALAPPDATA")?)
}

/// `cargo xtask installer-check [--published <setup.exe> --older <setup.exe>]`.
pub fn installer_check(args: &[String]) -> Result<bool, String> {
    let (mut published, mut older) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let file = match a.as_str() {
            "--published" => &mut published,
            "--older" => &mut older,
            _ => return Err(format!("installer-check: unknown argument {a} (--published, --older)")),
        };
        let path = it.next().ok_or_else(|| format!("{a} needs a file"))?;
        *file = Some(std::path::absolute(path).map_err(|e| format!("{path}: {e}"))?);
    }
    let root = workspace_root();
    let script = std::fs::read_to_string(root.join(inno::SCRIPT)).map_err(|e| format!("read {}: {e}", inno::SCRIPT))?;
    let names = Names::of(&script, published.is_none())?;
    let work = root.join("target").join("installer-check");
    let stage_name = format!("brizna-{VERSION}");

    let (setup, older, stage, first) = match (published, older) {
        (Some(setup), Some(older)) => {
            published_allowed(|v| std::env::var(v).ok(), &traces(&names)?)?;
            remove_dir(&work)?;
            // The zip built with it says which files it must install.
            let dir = work.join("zip");
            create_dir(&dir)?;
            dist::unzip(&setup.with_file_name(format!("{stage_name}-x86_64-windows.zip")), &dir)?;
            (setup, older, dir.join(&stage_name), None)
        }
        (None, None) => {
            let stage = root.join("target").join("dist").join(&stage_name);
            if !stage.is_dir() {
                return Err(format!("{} is missing: run `cargo xtask dist` first", stage.display()));
            }
            clean_test(&names)?;
            remove_dir(&work)?;
            let out = work.join("setup");
            let build = |version: &str| {
                inno::compile(&root, version, &stage, &out, &format!("brizna-test-{version}-setup"), true)
            };
            (build(VERSION)?, build(dist::OLDER)?, stage, Some(work.join("program")))
        }
        _ => return Err("installer-check: --published and --older go together".into()),
    };
    let logs = work.join("logs");
    create_dir(&logs)?;
    let mut files = tree(&stage)?;
    files.remove("README.txt");

    println!("installer-check: {} as {}", setup.display(), names.id);
    println!("  sha256 {}", conpty::sha256(&setup)?);
    let mut check = Check { names, setup, older, files, logs, ran: 0, ok: true };
    let done = check.steps(&work, first.as_deref(), &data_files(&script));
    if first.is_some() {
        clean_test(&check.names)?;
    }
    done?;
    println!("installer-check: {}", if check.ok { "PASS" } else { "FAIL" });
    Ok(check.ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISS: &str = include_str!("../../installer/brizna.iss");

    #[test]
    fn the_test_variant_shares_no_name() {
        let (test, real) = (Names::of(ISS, true).unwrap(), Names::of(ISS, false).unwrap());
        assert_eq!(real, Names { id: "zgarciaa.brizna".into(), name: "brizna".into(), folder: "brizna".into() });
        assert!(test.id.ends_with(".test") && test.id != real.id);
        assert_ne!(test.name, real.name);
        assert_ne!(test.folder, real.folder);
        assert!(clean_test(&real).is_err(), "the real names are never cleaned");
    }

    #[test]
    fn each_lock_closes_on_its_own() {
        let runner = |v: &str| match v {
            "GITHUB_ACTIONS" => Some("true".to_string()),
            "RUNNER_ENVIRONMENT" => Some("github-hosted".to_string()),
            _ => None,
        };
        assert_eq!(published_allowed(runner, &[]), Ok(()));
        for var in ["GITHUB_ACTIONS", "RUNNER_ENVIRONMENT"] {
            assert!(published_allowed(|v| runner(v).filter(|_| v != var), &[]).is_err(), "without {var}");
        }
        let own = |v: &str| if v == "RUNNER_ENVIRONMENT" { Some("self-hosted".into()) } else { runner(v) };
        assert!(published_allowed(own, &[]).is_err(), "someone's own runner");
        assert!(published_allowed(runner, &["a folder".into()]).is_err(), "a machine with brizna");
    }

    #[test]
    fn knows_the_data_files() {
        let files = data_files(ISS);
        assert!(files.contains(&("APPDATA".into(), "config.toml".into())));
        assert!(files.contains(&("LOCALAPPDATA".into(), r"shell\zsh\.zshrc".into())));
        assert_eq!(files.len(), ISS.lines().filter(|l| l.trim().starts_with("DeleteDataFile(")).count());
    }
}
