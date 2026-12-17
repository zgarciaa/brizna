//! Embeds the application manifest (Segment Heap, PerMonitorV2 DPI, UTF-8
//! code page), the app icon (`assets/icon/brizna.ico`, drawn by
//! `cargo xtask icon`) and a version resource into the executable via the
//! MSVC linker.

use std::path::{Path, PathBuf};
use std::process::Command;

/// `rc.exe` from the Windows SDK, found like `fxc.exe` in `brizna-render`.
fn find_rc() -> PathBuf {
    if let Some(p) = std::env::var_os("RC") {
        return p.into();
    }
    if let Some(dir) = std::env::var_os("WindowsSdkVerBinPath") {
        let p = Path::new(&dir).join("x64").join("rc.exe");
        if p.exists() {
            return p;
        }
    }
    let root = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("x64").join("rc.exe"))
        .filter(|p| p.exists())
        .collect();
    versions.sort();
    versions.pop().unwrap_or_else(|| panic!("rc.exe not found: install the Windows SDK or set the RC env var"))
}

/// The `VERSIONINFO` resource: the name and version the file's properties
/// and Task Manager show, from the package version.
fn version_info() -> String {
    let part = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u16>().ok()).unwrap_or(0);
    let (major, minor, patch) =
        (part("CARGO_PKG_VERSION_MAJOR"), part("CARGO_PKG_VERSION_MINOR"), part("CARGO_PKG_VERSION_PATCH"));
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    // FILEOS 0x40004: VOS_NT_WINDOWS32; FILETYPE 1: VFT_APP. Block 040904B0
    // and Translation 0x409, 1200: U.S. English, UTF-16.
    format!(
        r#"1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3F
FILEFLAGS 0x0
FILEOS 0x40004
FILETYPE 0x1
FILESUBTYPE 0x0
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "brizna"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "brizna"
      VALUE "OriginalFilename", "brizna.exe"
      VALUE "ProductName", "brizna"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    )
}

fn main() {
    let dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let manifest = dir.join("brizna.manifest");
    let icon = dir.join("..").join("..").join("assets").join("icon").join("brizna.ico");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-env-changed=RC");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());

    // Icon resource 1: the first icon is the one the shell shows for the
    // exe, and the app loads it by this ordinal for its windows.
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let rc_src = out.join("brizna.rc");
    let icon = icon.canonicalize().expect("assets/icon/brizna.ico is missing: run `cargo xtask icon`");
    let icon = icon.to_str().unwrap().trim_start_matches(r"\\?\").replace('\\', "\\\\");
    std::fs::write(&rc_src, format!("1 ICON \"{icon}\"\n{}", version_info())).unwrap();
    let res = out.join("brizna.res");
    let output =
        Command::new(find_rc()).args(["/nologo", "/fo"]).arg(&res).arg(&rc_src).output().expect("failed to run rc.exe");
    if !output.status.success() {
        panic!("rc failed:\n{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    }
    println!("cargo:rustc-link-arg-bins={}", res.display());
}
