//! Reads the files inside the disks of a machine, without mounting them.

pub mod disk;
mod ext;
mod fat;
pub mod fs;
mod ntfs;
pub mod parts;
#[cfg(target_os = "linux")]
mod shut;
pub mod survey;
pub mod wire;
mod xfs;
mod zip;

mod work;

use std::io::{BufReader, BufWriter, stdin, stdout};

/// Answers one request through the input and the output, and that is all that the process does.
/// Nothing else may be running in it.
pub fn main(request: &str) -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    if let Err(e) = shut::shut() {
        // Not without its confinement.
        return work::frame(&mut stdout(), b'E', format!("the reader of files cannot be confined: {e:#}").as_bytes());
    }
    work::answer(request, BufReader::with_capacity(1 << 20, stdin()), BufWriter::with_capacity(1 << 20, stdout()))
}
