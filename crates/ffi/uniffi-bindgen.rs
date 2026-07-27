//! Host-only entry point for generating UniFFI bindings.
//!
//! Run via: `cargo run -p pohjannaula --features uniffi-cli --bin uniffi-bindgen
//!           -- generate --library <lib.a> --language swift --out-dir <dir>`
fn main() {
    uniffi::uniffi_bindgen_main()
}
