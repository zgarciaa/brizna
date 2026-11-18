//! Embeds the application manifest (Segment Heap, PerMonitorV2 DPI, UTF-8
//! code page) into the executable via the MSVC linker.

fn main() {
    let manifest = std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("brizna.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
    }
}
