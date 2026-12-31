//! The tests in tests/goon.rs read Goonstation's skin, which is not ours to pass on: without it they are shown as ignored.
fn main() {
    let skin = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../goonstation/interface/skin.dmf");
    println!("cargo:rustc-check-cfg=cfg(no_goonstation)");
    println!("cargo:rerun-if-changed={}", skin.display());
    if !skin.exists() {
        println!("cargo:rustc-cfg=no_goonstation");
    }
}
