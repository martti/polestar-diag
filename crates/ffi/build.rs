//! Turns on `cfg(free_tier)` when the app-only `src/free.rs` is present.
//! That file holds the mobile apps' free tier and isn't in the public
//! repository, so public builds leave it out.

use std::path::Path;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(free_tier)");
    // Watch the directory so adding or removing free.rs is noticed.
    println!("cargo::rerun-if-changed=src");
    let free = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("src/free.rs");
    if free.exists() {
        println!("cargo::rustc-cfg=free_tier");
    }
}
