// Spec: docs/engine-specs/linux-user.md
//! `qemu-ARCH PROGRAM`: a program of Linux of another processor, over the kernel of this node. It is one program for all of them, that knows which one it is by the name that it is called with, or by `oxhive-engine-user ARCH PROGRAM`.
//!
//! **It is not a fence**: the program does with the node all that its user can do. It must never be used to run what is not trusted.
#![deny(unsafe_code)]

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod arch;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod arm64;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod calls;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod debug;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod elf;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod line;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod log;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod maps;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod plugins;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod semihost;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod process;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod signals;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod sys;

#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn main() {
    let mut args = std::env::args_os();
    let name = args.next().unwrap_or_default();
    let name = std::path::Path::new(&name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let name = match name.strip_prefix("qemu-") {
        Some(n) => n.trim_end_matches("-static").to_string(),
        None => args.next().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
    };
    let args = args.collect();
    match name.as_str() {
        "x86_64" => process::start::<arch::X64>(args),
        "aarch64" => process::start::<arm64::A64>(args),
        _ => {
            eprintln!("oxhive-engine-user: unknown processor '{name}': there are x86_64 and aarch64");
            std::process::exit(1)
        }
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "linux")))]
fn main() {
    eprintln!("this program is for Linux in a node with x86-64");
    std::process::exit(1)
}
