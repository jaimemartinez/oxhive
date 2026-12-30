// Own
//! What `qemu-io` does, with the same words.

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    std::process::exit(oxhive_blocks::io::main(&args));
}
