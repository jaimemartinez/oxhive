//! Minimal NBD client, the protocol QEMU uses to share disks. Only what a backup needs. The server is in serve.rs.

use anyhow::{Context, Result, bail, ensure};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

const OPTION: u64 = 0x4948_4156_454F_5054; // "IHAVEOPT"
const REPLY: u64 = 0x0003_e889_0455_65a9;
const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug)]
pub enum Address {
    /// Port on 127.0.0.1.
    Tcp(u16),
    Unix(PathBuf),
}

impl Address {
    /// Somebody listens there.
    pub fn reach(&self) -> Result<()> {
        match self {
            Address::Tcp(port) => drop(std::net::TcpStream::connect(("127.0.0.1", *port))?),
            #[cfg(unix)]
            Address::Unix(path) => drop(std::os::unix::net::UnixStream::connect(path)?),
            #[cfg(not(unix))]
            Address::Unix(_) => bail!("Unix sockets are not available on this system"),
        }
        Ok(())
    }
}

/// What the server answered instead of doing it, in the numbers of the protocol.
#[derive(Debug)]
pub struct Refused(pub u32);

impl Refused {
    /// The drive that the disk is written to is full.
    pub fn full(&self) -> bool {
        self.0 == 28
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            28 => f.write_str("there is no space left for the disk"),
            5 => f.write_str("the disk could not be read or written"),
            108 => f.write_str("the backup cannot be read"),
            n => write!(f, "QEMU reported error {n}"),
        }
    }
}

impl std::error::Error for Refused {}

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

pub struct Client {
    s: Box<dyn Stream>,
    pub size: u64,
    next: u64,
}

impl Client {
    pub fn connect(address: &Address, export: &str) -> Result<Self> {
        let s: Box<dyn Stream> = match address {
            Address::Tcp(port) => {
                let s = std::net::TcpStream::connect(("127.0.0.1", *port))?;
                s.set_nodelay(true)?;
                s.set_read_timeout(Some(TIMEOUT))?;
                s.set_write_timeout(Some(TIMEOUT))?;
                Box::new(s)
            }
            #[cfg(unix)]
            Address::Unix(path) => {
                let s = std::os::unix::net::UnixStream::connect(path)?;
                s.set_read_timeout(Some(TIMEOUT))?;
                s.set_write_timeout(Some(TIMEOUT))?;
                Box::new(s)
            }
            #[cfg(not(unix))]
            Address::Unix(_) => bail!("Unix sockets are not available on this system"),
        };
        Self::negotiate(s, export).with_context(|| format!("cannot open the shared disk {export}"))
    }

    fn negotiate(mut s: Box<dyn Stream>, export: &str) -> Result<Self> {
        let hello: [u8; 18] = take(&mut s)?;
        ensure!(&hello[..8] == b"NBDMAGIC" && hello[8..16] == OPTION.to_be_bytes(), "it does not speak NBD");
        ensure!(hello[17] & 1 != 0, "the server is too old");
        let mut m = 3u32.to_be_bytes().to_vec(); // fixed newstyle, without padding
        m.extend(OPTION.to_be_bytes());
        m.extend(7u32.to_be_bytes()); // NBD_OPT_GO
        m.extend((export.len() as u32 + 6).to_be_bytes());
        m.extend((export.len() as u32).to_be_bytes());
        m.extend(export.as_bytes());
        m.extend([0, 0]);
        s.write_all(&m)?;
        let mut size = None;
        loop {
            let h: [u8; 20] = take(&mut s)?;
            ensure!(h[..8] == REPLY.to_be_bytes(), "unexpected reply");
            let kind = u32::from_be_bytes(h[12..16].try_into()?);
            let len = u32::from_be_bytes(h[16..].try_into()?);
            ensure!(len <= 1 << 16, "reply too long");
            let mut data = vec![0; len as usize];
            s.read_exact(&mut data)?;
            match kind {
                1 => break,
                // Information about the export: type 0 carries the size and the flags.
                3 if data.len() >= 12 && data[..2] == [0, 0] => size = Some(u64::from_be_bytes(data[2..10].try_into()?)),
                3 => {}
                _ => bail!("refused: {}", String::from_utf8_lossy(&data)),
            }
        }
        Ok(Self { s, size: size.context("the server did not give the size")?, next: 0 })
    }

    fn request(&mut self, kind: u16, offset: u64, len: u32, data: &[u8]) -> Result<()> {
        self.next += 1;
        let mut m = Vec::with_capacity(28 + data.len());
        m.extend(0x2560_9513u32.to_be_bytes());
        m.extend(0u16.to_be_bytes());
        m.extend(kind.to_be_bytes());
        m.extend(self.next.to_be_bytes());
        m.extend(offset.to_be_bytes());
        m.extend(len.to_be_bytes());
        m.extend(data);
        self.s.write_all(&m)?;
        let r: [u8; 16] = take(&mut self.s)?;
        ensure!(r[..4] == 0x6744_6698u32.to_be_bytes() && r[8..] == self.next.to_be_bytes(), "unexpected reply");
        match u32::from_be_bytes(r[4..8].try_into()?) {
            0 => Ok(()),
            n => Err(Refused(n).into()),
        }
    }

    pub fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        self.request(0, offset, buf.len() as u32, &[])?;
        Ok(self.s.read_exact(buf)?)
    }

    pub fn write(&mut self, offset: u64, data: &[u8]) -> Result<()> {
        self.request(1, offset, data.len() as u32, data)
    }

    /// Leaves an area empty, without sending what it is filled with.
    pub fn zero(&mut self, offset: u64, len: u32) -> Result<()> {
        self.request(6, offset, len, &[])
    }

    pub fn flush(&mut self) -> Result<()> {
        self.request(3, 0, 0, &[])
    }
}

fn take<const N: usize>(s: &mut dyn Stream) -> Result<[u8; N]> {
    let mut b = [0; N];
    s.read_exact(&mut b)?;
    Ok(b)
}
