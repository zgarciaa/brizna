//! Compiles the HLSL shaders with the Windows SDK `fxc.exe`, so there is no
//! runtime shader compilation (and no d3dcompiler_47.dll).

use std::path::{Path, PathBuf};
use std::process::Command;

fn find_fxc() -> PathBuf {
    if let Some(p) = std::env::var_os("FXC") {
        return p.into();
    }
    if let Some(dir) = std::env::var_os("WindowsSdkVerBinPath") {
        let p = Path::new(&dir).join("x64").join("fxc.exe");
        if p.exists() {
            return p;
        }
    }
    let root = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("x64").join("fxc.exe"))
        .filter(|p| p.exists())
        .collect();
    versions.sort();
    versions.pop().unwrap_or_else(|| {
        panic!("fxc.exe not found: install the Windows SDK or set the FXC env var")
    })
}

fn main() {
    let src = "shaders/quad.hlsl";
    println!("cargo:rerun-if-changed={src}");
    println!("cargo:rerun-if-env-changed=FXC");
    let fxc = find_fxc();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    for (entry, profile, file) in [("vs_main", "vs_4_0", "quad_vs.cso"), ("ps_main", "ps_4_0", "quad_ps.cso")] {
        let dst = out.join(file);
        let output = Command::new(&fxc)
            .args(["/nologo", "/O3", "/Qstrip_debug", "/WX", "/T", profile, "/E", entry, "/Fo"])
            .arg(&dst)
            .arg(src)
            .output()
            .expect("failed to run fxc.exe");
        if !output.status.success() {
            panic!(
                "fxc failed on {entry}:\n{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
