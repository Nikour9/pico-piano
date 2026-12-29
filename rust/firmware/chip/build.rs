use std::{env, fs, path::PathBuf};

// Puts the linker script where every firmware that uses this crate finds it.
fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("chip.x", out.join("chip.x")).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=chip.x");
}
