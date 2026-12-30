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
pub mod vma;
pub mod wire;
mod xfs;
mod zip;

mod work;

use std::io::{BufReader, BufWriter, Write, stdin, stdout};

/// Reads a backup of Proxmox VE from the input, and gives what is in it through the output: `J` with its
/// head, `D` with a disk (4 bytes), a place (8) and what is there, `J` with whether something around it
/// had a sum of the data, and then the end, as in `wire`. Nothing else may be running in the process.
pub fn read_vma() -> anyhow::Result<()> {
    let mut out = BufWriter::with_capacity(1 << 20, stdout());
    #[cfg(target_os = "linux")]
    if let Err(e) = shut::shut() {
        work::frame(&mut out, b'E', format!("the reader of backups cannot be confined: {e:#}").as_bytes())?;
        return Ok(out.flush()?);
    }
    let end = vma::read(stdin().lock(), &mut |piece| match piece {
        vma::Piece::Head(h) => {
            work::frame(&mut out, b'J', &serde_json::to_vec(h)?)?;
            Ok(out.flush()?)
        }
        vma::Piece::Data(disk, at, data) => work::frame(&mut out, b'D', &[&(disk as u32).to_le_bytes()[..], &at.to_le_bytes(), data].concat()),
    });
    match end {
        Ok(checked) => {
            work::frame(&mut out, b'J', checked.to_string().as_bytes())?;
            work::frame(&mut out, b'Z', &[])?;
        }
        Err(e) => work::frame(&mut out, b'E', format!("{e:#}").as_bytes())?,
    }
    Ok(out.flush()?)
}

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
