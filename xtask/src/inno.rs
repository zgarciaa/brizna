//! `cargo xtask fetch-inno`: Inno Setup's compiler, pinned by version and
//! SHA-256, in `target\inno\<version>`; and the installer it builds from
//! `installer\brizna.iss`.
//!
//! The compiler ships only inside Inno Setup's own installer, so that is
//! run, with `/PORTABLE=1`: no uninstall entry, no icons, no file
//! association, nothing outside its folder (compared before and after on a
//! CI runner, docs/phase-5/m03-installer.md).

use crate::conpty;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Updating it is a reviewed commit: the version and the hash that GitHub
/// shows for the installer in its release.
pub const VERSION: &str = "7.1.1";
const SHA256: &str = "8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0";
const URL: &str = "https://github.com/jrsoftware/issrc/releases/download/is-7_1_1/innosetup-7.1.1-x64.exe";

pub const PROJECT: &str = "https://jrsoftware.org/isinfo.php";

/// The installer's script, from the workspace root.
pub const SCRIPT: &str = r"installer\brizna.iss";

/// Makes sure the pinned compiler is in `target\inno\<VERSION>`. Returns
/// `ISCC.exe` and whether it was already there.
pub fn ensure(root: &Path) -> Result<(PathBuf, bool), String> {
    let base = root.join("target").join("inno");
    let dir = base.join(VERSION);
    let iscc = dir.join("ISCC.exe");
    // Written last: an install cut short is done again.
    let done = dir.join("fetched");
    if iscc.is_file() && done.is_file() {
        return Ok((iscc, true));
    }
    std::fs::create_dir_all(&base).map_err(|e| format!("create {}: {e}", base.display()))?;
    let setup = base.join(format!("innosetup-{VERSION}-x64.exe"));
    if !setup.is_file() || conpty::sha256(&setup)? != SHA256 {
        conpty::download("fetch-inno", URL, SHA256, &setup)?;
    }
    let st = Command::new(&setup)
        .args(["/PORTABLE=1", "/CURRENTUSER", "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/NOCLOSEAPPLICATIONS"])
        // Inno Setup wants the quotes after the `=`, not around the whole.
        .raw_arg(format!("/DIR=\"{}\"", dir.display()))
        .status()
        .map_err(|e| format!("run {}: {e}", setup.display()))?;
    if !st.success() || !iscc.is_file() {
        return Err(format!("{} left no ISCC.exe in {} ({st})", setup.display(), dir.display()));
    }
    std::fs::write(&done, "").map_err(|e| format!("write {}: {e}", done.display()))?;
    println!("fetch-inno: {VERSION} in {}", dir.display());
    Ok((iscc, false))
}

/// Inno Setup's license, from the pinned version.
pub fn license(root: &Path) -> Result<String, String> {
    let file = ensure(root)?.0.with_file_name("license.txt");
    let text = std::fs::read_to_string(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
    Ok(text.replace("\r\n", "\n"))
}

/// `cargo xtask fetch-inno`.
pub fn fetch_inno(args: &[String], root: &Path) -> Result<bool, String> {
    if let Some(a) = args.first() {
        return Err(format!("fetch-inno takes no arguments, got {a}"));
    }
    if ensure(root)?.1 {
        println!("fetch-inno: {VERSION} up to date");
    }
    Ok(true)
}

/// Compiles the installer of `version` from the files in `stage` into
/// `out\<name>.exe`. `test`: the variant that shares no name with a real
/// brizna.
pub fn compile(
    root: &Path,
    version: &str,
    stage: &Path,
    out: &Path,
    name: &str,
    test: bool,
) -> Result<PathBuf, String> {
    let (iscc, _) = ensure(root)?;
    let script = root.join(SCRIPT);
    let text = std::fs::read_to_string(&script).map_err(|e| format!("read {SCRIPT}: {e}"))?;
    let staged = std::fs::read_dir(stage)
        .map_err(|e| format!("read {}: {e}", stage.display()))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    same_files(&text, staged)?;
    let exe = out.join(format!("{name}.exe"));
    let _ = std::fs::remove_file(&exe);
    let st = Command::new(&iscc)
        .arg("/Qp")
        .arg(format!("/DVersion={version}"))
        .arg(format!("/DStage={}", stage.display()))
        .arg(format!("/O{}", out.display()))
        .arg(format!("/F{name}"))
        .args(test.then_some("/DTest"))
        .arg(&script)
        .status()
        .map_err(|e| format!("{}: {e}", iscc.display()))?;
    if !st.success() || !exe.is_file() {
        return Err(format!("ISCC failed on {SCRIPT} ({st})"));
    }
    Ok(exe)
}

/// The files the script installs: the `Source` of its `[Files]`, all of
/// them in the staging folder.
fn installed_files(script: &str) -> Vec<String> {
    script
        .lines()
        .filter_map(|l| l.strip_prefix(r#"Source: "{#Stage}\"#)?.split('"').next())
        .map(str::to_string)
        .collect()
}

/// The installer carries what the zip does but `README.txt`, which explains
/// the zip.
fn same_files(script: &str, mut staged: Vec<String>) -> Result<(), String> {
    staged.retain(|f| f != "README.txt");
    staged.sort();
    let mut installed = installed_files(script);
    installed.sort();
    if installed != staged {
        return Err(format!("{SCRIPT} installs {installed:?}, but the zip has {staged:?}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISS: &str = include_str!("../../installer/brizna.iss");

    /// The value of a `[Setup]` directive, which must appear once.
    fn directive(name: &str) -> &'static str {
        let found: Vec<&str> =
            ISS.lines().filter_map(|l| l.strip_prefix(name)?.strip_prefix('=')).map(str::trim).collect();
        assert_eq!(found.len(), 1, "{name}: {found:?}");
        found[0]
    }

    #[test]
    fn the_promises_of_the_script() {
        // An update, and winget, find the installation by it: never change.
        assert_eq!(directive("AppId"), "{#Id}");
        let ids: Vec<&str> = ISS.lines().filter_map(|l| l.trim().strip_prefix("#define Id ")).collect();
        assert_eq!(ids, [r#""zgarciaa.brizna.test""#, r#""zgarciaa.brizna""#]);
        assert_eq!(directive("CloseApplications"), "no");
        assert_eq!(directive("PrivilegesRequired"), "lowest");
        assert!(!ISS.contains("PrivilegesRequiredOverridesAllowed"));
    }

    #[test]
    fn installs_what_the_zip_has() {
        const ZIP: [&str; 7] = [
            "README.txt",
            "THIRD-PARTY.md",
            "LICENSE-APACHE",
            "LICENSE-MIT",
            "OpenConsole.exe",
            "conpty.dll",
            "brizna.exe",
        ];
        let staged = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(same_files(ISS, staged(&ZIP)), Ok(()));
        assert!(same_files(ISS, staged(&ZIP[..6])).is_err(), "a file less in the zip");
        assert!(same_files(ISS, staged(&[&ZIP[..], &["new.dll"]].concat())).is_err(), "a file more in the zip");
    }
}
