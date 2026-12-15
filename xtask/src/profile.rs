//! `profile`: the Tracy build (Phase 4, milestone 3).
//!
//! Without flags it builds `brizna-app` with the `profiling` profile
//! (release with line tables) and the `profile` feature, then runs
//! `target\profiling\brizna.exe` until it exits; connect the Tracy
//! profiler to it (same Tracy version as `tracy-client-sys`, see
//! CONTRIBUTING.md). Nothing is collected until the profiler connects, and
//! the client listens on localhost only.
//!
//! `--check` builds the release binary and fails if `brizna.exe` or its
//! `brizna.pdb` holds `tracy` in any case: no Tracy symbol, string or path
//! may reach a release build. An MSVC executable keeps no COFF symbol
//! table (its symbols are in the PDB), so both files' bytes are searched.
//! A profiling build already on disk is searched too, as a check that the
//! search finds Tracy where it is.

use crate::workspace_root;
use std::path::Path;
use std::process::Command;

const NEEDLE: &[u8] = b"tracy";

pub fn profile(args: &[String]) -> Result<bool, String> {
    let mut check = false;
    let mut build = true;
    for a in args {
        match a.as_str() {
            "--check" => check = true,
            "--no-build" => build = false,
            other => return Err(format!("profile: unknown argument {other}")),
        }
    }
    let root = workspace_root();
    let target = root.join("target");
    if check {
        if build {
            cargo(&root, &["build", "--release", "-p", "brizna-app"])?;
        }
        let mut clean = true;
        for name in ["brizna.exe", "brizna.pdb"] {
            let path = target.join("release").join(name);
            let hits = count(&path)?;
            println!("{}: {hits} match(es) for \"tracy\"", path.display());
            clean &= hits == 0;
        }
        let exe = target.join("profiling").join("brizna.exe");
        if exe.exists() {
            let hits = count(&exe)?;
            println!("{} (control, should match): {hits} match(es)", exe.display());
            if hits == 0 {
                return Err("the search found no Tracy in the profiling build either".into());
            }
        }
        println!("profile --check: {}", if clean { "PASS" } else { "FAIL" });
        return Ok(clean);
    }
    if build {
        cargo(&root, &["build", "--profile", "profiling", "-p", "brizna-app", "--features", "profile"])?;
    }
    let exe = target.join("profiling").join("brizna.exe");
    println!("running {}; connect Tracy to it (localhost)", exe.display());
    let st = Command::new(&exe).status().map_err(|e| format!("{}: {e}", exe.display()))?;
    Ok(st.success())
}

fn cargo(root: &Path, args: &[&str]) -> Result<(), String> {
    let st = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(args)
        .current_dir(root)
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    if st.success() { Ok(()) } else { Err(format!("cargo {} failed", args.join(" "))) }
}

/// Occurrences of `tracy` in the file, in any case.
fn count(path: &Path) -> Result<usize, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(matches(&data))
}

fn matches(data: &[u8]) -> usize {
    data.windows(NEEDLE.len()).filter(|w| w.eq_ignore_ascii_case(NEEDLE)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_tracy_in_any_case() {
        assert_eq!(matches(b"___tracy_emit_zone_begin TracyClient TRACY"), 3);
        assert_eq!(matches(b"brizna_trace tracing trac"), 0);
    }
}
