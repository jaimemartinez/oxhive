// Own
//! What `qemu-nbd` does, with the same words.

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    std::process::exit(oxhive_blocks::nbd::tool::main(&args));
}
