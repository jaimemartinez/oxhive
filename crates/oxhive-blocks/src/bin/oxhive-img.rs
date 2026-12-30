// Own
//! What `qemu-img` does, with the same words.

use std::io::Write;

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let mut out = std::io::BufWriter::new(std::io::stdout());
    let code = oxhive_blocks::img::main(&args, &mut out, &mut std::io::stderr());
    let kept = out.flush();
    std::process::exit(if kept.is_err() && code == 0 { 1 } else { code });
}
