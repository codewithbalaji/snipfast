//! Windows (MSVC): Media Foundation and Direct3D 11 are loaded when a recording starts, not at program start, so SnipFast
//! still starts on Windows N without the Media Feature Pack; winrec.rs loads them from System32 before the first call.
//! The args also reach examples/ui_gallery.rs, which imports none of them: the linker may print LNK4199 (harmless).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") == "windows" && var("CARGO_CFG_TARGET_ENV") == "msvc" {
        for a in [
            "/DELAYLOAD:mfplat.dll",
            "/DELAYLOAD:mfreadwrite.dll",
            "/DELAYLOAD:d3d11.dll",
            "delayimp.lib",
        ] {
            println!("cargo:rustc-link-arg={a}");
        }
    }
}
