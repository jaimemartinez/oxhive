// Spec: docs/engine-specs/linux-user.md
// Spec: docs/engine-specs/plugins.md
//! The log: what `-d` asks for goes to the file of `-D`, or to the output of errors.
use std::ffi::OsStr;
use std::io::Write;
use std::sync::OnceLock;

static FILE: OnceLock<std::fs::File> = OnceLock::new();

/// What can be asked for. Only `plugin`, `strace` and `unimp` say something for now.
pub const ITEMS: [&str; 22] = [
    "out_asm", "in_asm", "op", "op_opt", "op_ind", "op_plugin", "int", "exec", "cpu", "fpu", "mmu", "pcall", "cpu_reset", "unimp", "guest_errors", "page", "nochain", "plugin", "strace", "tid", "vpu", "invalid_mem",
];

/// `%d` of the name is the number of the process.
pub fn open(name: &OsStr) -> std::io::Result<()> {
    let name = name.to_string_lossy().replace("%d", &std::process::id().to_string());
    let _ = FILE.set(std::fs::File::create(name)?);
    Ok(())
}

pub fn write(bytes: &[u8]) {
    // If it cannot be written there is nobody to tell.
    let _ = match FILE.get() {
        Some(mut f) => f.write_all(bytes),
        None => std::io::stderr().write_all(bytes),
    };
}
