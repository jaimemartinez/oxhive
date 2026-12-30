// Own
//! A plugin looks for these names in the program that opens it: see src/plugins.rs.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-link-arg-bins=-Wl,--export-dynamic-symbol=qemu_plugin_*");
}
