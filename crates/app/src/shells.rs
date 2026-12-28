//! The shells the command palette opens a tab with: the ones found on the
//! machine (PowerShell 7, Windows PowerShell, cmd and each WSL distribution)
//! and the config's `[[shells]]`.
//!
//! The list is made each time the palette opens, without starting any
//! process: the PATH, the system folder and the registry say what there is.

use brizna_config::{Config, ShellEntry};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_VALUE_TYPE, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
    RegOpenKeyExW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

/// A shell to start instead of `[shell]`. A pane keeps the one it was opened
/// with, and its splits get the same.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shell {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    /// Where a tab opened with it starts, instead of the focused pane's
    /// folder.
    pub cwd: Option<PathBuf>,
}

/// What the palette offers now: the shells found, then the config's.
pub fn list(cfg: &Config) -> Vec<Rc<Shell>> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let system = std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32")).unwrap_or_default();
    let distros = Lxss::open().map(|l| l.names()).unwrap_or_default();
    merge(find(&path, &system, distros), &cfg.shells).into_iter().map(Rc::new).collect()
}

/// The shells of the machine: PowerShell 7 if `path` has it, the two of the
/// `system` folder, and the WSL distributions by name.
fn find(path: &OsStr, system: &Path, mut distros: Vec<String>) -> Vec<Shell> {
    // Without following links: `metadata` fails on the alias the Microsoft
    // Store's PowerShell leaves on the PATH, which starts fine.
    let there = |p: &Path| p.symlink_metadata().is_ok();
    let shell = |name: &str, program: String, args: &[&str]| Shell {
        name: name.into(),
        program,
        args: args.iter().map(|a| a.to_string()).collect(),
        cwd: None,
    };
    let mut out = Vec::new();
    if std::env::split_paths(path).any(|d| !d.as_os_str().is_empty() && there(&d.join("pwsh.exe"))) {
        out.push(shell("PowerShell", "pwsh.exe".into(), &["-NoLogo"]));
    }
    for (name, file, args) in [
        ("Windows PowerShell", r"WindowsPowerShell\v1.0\powershell.exe", &["-NoLogo"][..]),
        ("Command Prompt", "cmd.exe", &[]),
    ] {
        let program = system.join(file);
        if there(&program) {
            out.push(shell(name, program.to_string_lossy().into_owned(), args));
        }
    }
    // Docker Desktop's are not for working in.
    distros.retain(|d| !d.is_empty() && d != "docker-desktop" && d != "docker-desktop-data");
    distros.sort_by_cached_key(|d| d.to_lowercase());
    out.extend(distros.iter().map(|d| shell(d, "wsl.exe".into(), &["-d", d])));
    out
}

/// `found` with the config's entries: one with the name of a shell already
/// there takes its place, the others go at the end in the file's order.
fn merge(mut found: Vec<Shell>, entries: &[ShellEntry]) -> Vec<Shell> {
    for e in entries {
        let s = Shell { name: e.name.clone(), program: e.program.clone(), args: e.args.clone(), cwd: e.cwd.clone() };
        match found.iter_mut().find(|f| f.name.eq_ignore_ascii_case(&s.name)) {
            Some(f) => *f = s,
            None => found.push(s),
        }
    }
    found
}

/// Whether a folder inside WSL, reported by a pane of the shell `from`, means
/// the same to the shell `to`: they run the same distribution, or it is a
/// Windows drive, which every one mounts. In another distribution `wsl.exe`
/// would complain and start in `/`. `None` is `[shell]`.
pub fn shares_folder(cfg: &Config, from: Option<&Shell>, to: Option<&Shell>, folder: &str) -> bool {
    let distro = |s: Option<&Shell>| distro_of(s.map_or(&cfg.shell.args, |s| &s.args)).map(str::to_string);
    let (a, b) = (distro(from), distro(to));
    if a == b || folder.starts_with("/mnt/") {
        return true;
    }
    // One of them may be the default distribution without naming it.
    let default = Lxss::open().and_then(|l| l.default_name());
    same_distro(a.or_else(|| default.clone()), b.or(default))
}

fn same_distro(a: Option<String>, b: Option<String>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a.eq_ignore_ascii_case(&b))
}

/// The distribution `wsl.exe` args name.
fn distro_of(args: &[String]) -> Option<&str> {
    let i = args.iter().position(|a| a == "-d" || a.eq_ignore_ascii_case("--distribution"))?;
    args.get(i + 1).map(String::as_str)
}

/// The registry key with a subkey per WSL distribution of the user.
struct Lxss(HKEY);

impl Drop for Lxss {
    fn drop(&mut self) {
        // SAFETY: opened by `open`, closed once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

impl Lxss {
    /// `None` without WSL.
    fn open() -> Option<Self> {
        let mut key = HKEY::default();
        let path = w!(r"Software\Microsoft\Windows\CurrentVersion\Lxss");
        // SAFETY: `key` outlives the call.
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path, None, KEY_READ, &mut key) }.is_ok().then_some(Self(key))
    }

    /// Every distribution's name, in the registry's order.
    fn names(&self) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0.. {
            // A GUID with its braces.
            let mut buf = [0u16; 64];
            let mut len = buf.len() as u32;
            // SAFETY: `buf` and `len` outlive the call, and `len` is its size.
            let r =
                unsafe { RegEnumKeyExW(self.0, i, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
            if r.is_err() {
                break;
            }
            out.extend(self.string(PCWSTR(buf.as_ptr()), w!("DistributionName")));
        }
        out
    }

    /// The name of the one `wsl.exe` starts when it is given none.
    fn default_name(&self) -> Option<String> {
        let id = self.string(PCWSTR::null(), w!("DefaultDistribution"))?;
        self.string(PCWSTR(HSTRING::from(id).as_ptr()), w!("DistributionName"))
    }

    fn string(&self, subkey: PCWSTR, value: PCWSTR) -> Option<String> {
        let mut buf = [0u16; 256];
        let mut size = size_of_val(&buf) as u32;
        let mut kind = REG_VALUE_TYPE::default();
        // SAFETY: `buf` and `size` outlive the call, and `size` is its size in
        // bytes; the string it writes ends in a NUL.
        let r = unsafe {
            RegGetValueW(
                self.0,
                subkey,
                value,
                RRF_RT_REG_SZ,
                Some(&mut kind),
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        let len = buf.iter().position(|&c| c == 0)?;
        r.is_ok().then(|| String::from_utf16_lossy(&buf[..len]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[Shell]) -> Vec<&str> {
        v.iter().map(|s| s.name.as_str()).collect()
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// A PATH folder with pwsh and a system folder, and one without.
    struct Fake(PathBuf);

    impl Fake {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("brizna-shells-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let ps = dir.join(r"system\WindowsPowerShell\v1.0");
            for d in [&dir.join("bin"), &dir.join("empty"), &ps] {
                std::fs::create_dir_all(d).unwrap();
            }
            for f in [dir.join(r"bin\pwsh.exe"), ps.join("powershell.exe"), dir.join(r"system\cmd.exe")] {
                std::fs::write(f, "").unwrap();
            }
            Self(dir)
        }

        fn path(&self, dirs: &[&str]) -> std::ffi::OsString {
            std::env::join_paths(dirs.iter().map(|d| self.0.join(d))).unwrap()
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_shells_of_a_machine() {
        let f = Fake::new("find");
        let system = f.0.join("system");
        // Everything: the distributions by name, without Docker's.
        let distros = strings(&["Ubuntu", "docker-desktop", "debian", "docker-desktop-data"]);
        let all = find(&f.path(&["empty", "bin"]), &system, distros);
        assert_eq!(names(&all), ["PowerShell", "Windows PowerShell", "Command Prompt", "debian", "Ubuntu"]);
        assert_eq!((all[0].program.as_str(), all[0].args.as_slice()), ("pwsh.exe", strings(&["-NoLogo"]).as_slice()));
        assert!(all[1].program.ends_with(r"WindowsPowerShell\v1.0\powershell.exe"));
        assert!(all[2].program.ends_with("cmd.exe") && all[2].args.is_empty());
        assert_eq!((all[4].program.as_str(), &all[4].args), ("wsl.exe", &strings(&["-d", "Ubuntu"])));
        // No PowerShell 7, no WSL.
        assert_eq!(names(&find(&f.path(&["empty"]), &system, Vec::new())), ["Windows PowerShell", "Command Prompt"]);
        // Nothing at all.
        assert!(find(OsStr::new(""), &f.0.join("empty"), Vec::new()).is_empty());
    }

    #[test]
    fn config_entries_replace_by_name_or_go_last() {
        let shell = |n: &str| Shell { name: n.into(), program: format!("{n}.exe"), ..Default::default() };
        let entry =
            |n: &str, p: &str| ShellEntry { name: n.into(), program: p.into(), args: strings(&["-x"]), cwd: None };
        let found = vec![shell("PowerShell"), shell("Ubuntu")];
        let all = merge(found.clone(), &[entry("Work", "w"), entry("powershell", "mine"), entry("Api", "a")]);
        assert_eq!(names(&all), ["powershell", "Ubuntu", "Work", "Api"]);
        assert_eq!((all[0].program.as_str(), &all[0].args), ("mine", &strings(&["-x"])));
        assert_eq!(merge(found.clone(), &[]), found);
    }

    #[test]
    fn a_wsl_folder_stays_in_its_distribution() {
        let wsl = |d: &str| Shell { args: strings(&["-d", d]), ..Default::default() };
        let (ubuntu, debian) = (wsl("Ubuntu"), wsl("Debian"));
        let cfg = Config::default();
        let shares = |a: &Shell, b: &Shell, dir| shares_folder(&cfg, Some(a), Some(b), dir);
        assert!(shares(&ubuntu, &ubuntu, "/home/me"));
        assert!(!shares(&ubuntu, &debian, "/home/me"));
        // Every distribution mounts the drives.
        assert!(shares(&ubuntu, &debian, "/mnt/c/src"));
        // The same shell without a name: the default distribution's.
        assert!(shares_folder(&cfg, None, None, "/home/me"));
        assert!(same_distro(Some("ubuntu".into()), Some("Ubuntu".into())) && !same_distro(None, None));
        assert_eq!(distro_of(&strings(&["--cd", "~", "--Distribution", "x"])), Some("x"));
        assert_eq!((distro_of(&strings(&["-d"])), distro_of(&[])), (None, None));
    }
}
