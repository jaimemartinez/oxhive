//! Reads and writes a disk from a program, as if it were a file.

use crate::BLOCK;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

const OPTION: u64 = 0x4948_4156_454f_5054;
const PIECE: usize = 1 << 20;

pub struct Device<S> {
    s: S,
    at: u64,
    pub len: u64,
}

#[cfg(unix)]
pub fn open(disk: &Path) -> io::Result<Device<std::os::unix::net::UnixStream>> {
    let s = std::os::unix::net::UnixStream::connect(disk).map_err(|e| match e.kind() {
        io::ErrorKind::ConnectionRefused => io::Error::other("the store (oxhive-store) is not running on this node"),
        _ => e,
    })?;
    Device::greet(s)
}

#[cfg(not(unix))]
pub fn open(_: &Path) -> io::Result<Device<std::net::TcpStream>> {
    Err(io::Error::other("replicated disks need Linux"))
}

/// Asks for a disk by the name of a session, or none. Its size in bytes.
pub(crate) fn greet(s: &mut (impl Read + Write), name: &str) -> io::Result<u64> {
    let mut hello = [0; 18];
    s.read_exact(&mut hello)?;
    let mut out = 3u32.to_be_bytes().to_vec();
    out.extend(OPTION.to_be_bytes());
    out.extend([0, 0, 0, 7]);
    out.extend((name.len() as u32 + 6).to_be_bytes());
    out.extend((name.len() as u32).to_be_bytes());
    out.extend(name.as_bytes());
    out.extend([0, 0]);
    s.write_all(&out)?;
    let mut len = 0;
    loop {
        let mut head = [0; 20];
        s.read_exact(&mut head)?;
        let number = |at: usize| u32::from_be_bytes(head[at..at + 4].try_into().expect("4 bytes"));
        let mut data = vec![0; number(16).min(64 << 10) as usize];
        s.read_exact(&mut data)?;
        match number(12) {
            1 => return Ok(len),
            3 if data.len() >= 10 && data[..2] == [0, 0] => len = u64::from_be_bytes(data[2..10].try_into().expect("8 bytes")),
            3 => {}
            _ => return Err(io::Error::other(String::from_utf8_lossy(&data).into_owned())),
        }
    }
}

pub(crate) fn request(s: &mut impl Write, kind: u8, id: u64, at: u64, len: u32, data: &[u8]) -> io::Result<()> {
    let mut out = Vec::with_capacity(28 + data.len());
    out.extend(0x2560_9513u32.to_be_bytes());
    out.extend([0, 0, 0, kind]);
    out.extend(id.to_be_bytes());
    out.extend(at.to_be_bytes());
    out.extend(len.to_be_bytes());
    out.extend(data);
    s.write_all(&out)
}

impl<S: Read + Write> Device<S> {
    pub fn greet(mut s: S) -> io::Result<Self> {
        let len = greet(&mut s, "")?;
        Ok(Self { s, at: 0, len })
    }

    fn ask(&mut self, kind: u8, at: u64, len: usize, data: &[u8]) -> io::Result<()> {
        request(&mut self.s, kind, 0, at, len as u32, data)?;
        let mut head = [0; 16];
        self.s.read_exact(&mut head)?;
        match u32::from_be_bytes(head[4..8].try_into().expect("4 bytes")) {
            0 => Ok(()),
            28 => Err(io::Error::new(io::ErrorKind::StorageFull, "no space left in the nodes that keep the disk")),
            _ => Err(io::Error::other("no node has a good copy of that part of the disk")),
        }
    }

    /// Whole blocks around `len` bytes from where we are, and how much of the first one is before.
    fn around(&self, len: usize) -> (u64, usize, usize) {
        let before = (self.at % BLOCK as u64) as usize;
        (self.at - before as u64, before, (before + len).next_multiple_of(BLOCK))
    }

    fn fetch(&mut self, at: u64, len: usize) -> io::Result<Vec<u8>> {
        self.ask(0, at, len, &[])?;
        let mut data = vec![0; len];
        self.s.read_exact(&mut data)?;
        Ok(data)
    }
}

impl<S: Read + Write> Read for Device<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = (buf.len().min(PIECE) as u64).min(self.len.saturating_sub(self.at)) as usize;
        if len == 0 {
            return Ok(0);
        }
        let (at, before, all) = self.around(len);
        let data = self.fetch(at, all)?;
        buf[..len].copy_from_slice(&data[before..before + len]);
        self.at += len as u64;
        Ok(len)
    }
}

impl<S: Read + Write> Write for Device<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let len = (buf.len().min(PIECE) as u64).min(self.len.saturating_sub(self.at)) as usize;
        if len == 0 {
            return Ok(0);
        }
        let (at, before, all) = self.around(len);
        if before == 0 && all == len {
            self.ask(1, at, len, &buf[..len])?;
        } else {
            let mut data = self.fetch(at, all)?;
            data[before..before + len].copy_from_slice(&buf[..len]);
            self.ask(1, at, all, &data)?;
        }
        self.at += len as u64;
        Ok(len)
    }

    /// Whatever was answered is already on disk.
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<S> Seek for Device<S> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = at.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}
