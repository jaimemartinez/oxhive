//! The disks as QEMU sees them: the NBD protocol over a local connection. Every write is on
//! disk in the replicas before it is answered, so a flush has nothing to do and QEMU can send
//! again, to a new process, whatever was not answered.

use crate::BLOCK;
use crate::export::{Outcome, Served};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

const MAX_REQUEST: u32 = 32 << 20;
/// Bytes of requests being done at once in a connection.
const MAX_FLYING: usize = 64 << 20;
const MAX_OPTION: u32 = 64 << 10;

const OPTION: u64 = 0x4948_4156_454f_5054;
const REPLY: u64 = 0x0003_e889_0455_65a9;
const REQUEST: u32 = 0x2560_9513;
const ANSWER: u32 = 0x6744_6698;
const ACK: u32 = 1;
const INFO: u32 = 3;
const UNSUPPORTED: u32 = 1 << 31 | 1;
const REFUSED: u32 = 1 << 31 | 2;
const INVALID: u32 = 1 << 31 | 3;
/// Has flags, flush, FUA, trim, write zeroes and several connections.
const FLAGS: u16 = 1 | 4 | 8 | 32 | 64 | 256;

const EIO: u32 = 5;
const ENOSPC: u32 = 28;
/// What the readers of backups and of other platforms answer when what they read from does not (`oxhive-backup/src/serve.rs`).
pub(crate) const ESHUTDOWN: u32 = 108;

fn u16_(r: &mut impl Read) -> io::Result<u16> {
    let mut b = [0; 2];
    r.read_exact(&mut b)?;
    Ok(u16::from_be_bytes(b))
}

fn u32_(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_be_bytes(b))
}

fn u64_(r: &mut impl Read) -> io::Result<u64> {
    let mut b = [0; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_be_bytes(b))
}

fn reply(w: &mut impl Write, option: u32, kind: u32, data: &[u8]) -> io::Result<()> {
    let mut out = REPLY.to_be_bytes().to_vec();
    out.extend(option.to_be_bytes());
    out.extend(kind.to_be_bytes());
    out.extend((data.len() as u32).to_be_bytes());
    out.extend(data);
    w.write_all(&out)
}

/// Agrees on an export, which `open` finds by its name. `None` if the other side leaves.
fn greet(r: &mut impl Read, w: &mut impl Write, open: impl Fn(&str) -> Result<Arc<dyn Served>, String>) -> io::Result<Option<Arc<dyn Served>>> {
    w.write_all(b"NBDMAGICIHAVEOPT\0\x03")?;
    w.flush()?;
    let brief = u32_(r)? & 2 != 0;
    loop {
        if u64_(r)? != OPTION {
            return Err(io::Error::other("this is not an NBD client"));
        }
        let (option, len) = (u32_(r)?, u32_(r)?);
        if len > MAX_OPTION {
            return Err(io::Error::other("option too long"));
        }
        let mut data = vec![0; len as usize];
        r.read_exact(&mut data)?;
        match option {
            // The old way: there is no answer if it cannot be.
            1 => {
                let e = open(&String::from_utf8_lossy(&data)).map_err(io::Error::other)?;
                w.write_all(&(e.blocks() * BLOCK as u64).to_be_bytes())?;
                w.write_all(&FLAGS.to_be_bytes())?;
                if !brief {
                    w.write_all(&[0; 124])?;
                }
                w.flush()?;
                return Ok(Some(e));
            }
            2 => {
                let _ = reply(w, option, ACK, &[]).and_then(|()| w.flush());
                return Ok(None);
            }
            6 | 7 => {
                let name = data.get(..4).map(|l| u32::from_be_bytes(l.try_into().expect("4 bytes")) as usize).and_then(|l| data.get(4..4 + l));
                match name.map(|n| open(&String::from_utf8_lossy(n))) {
                    None => reply(w, option, INVALID, b"malformed request")?,
                    Some(Err(why)) => reply(w, option, REFUSED, why.as_bytes())?,
                    Some(Ok(e)) => {
                        let mut info = vec![0, 0];
                        info.extend((e.blocks() * BLOCK as u64).to_be_bytes());
                        info.extend(FLAGS.to_be_bytes());
                        reply(w, option, INFO, &info)?;
                        let mut info = vec![0, 3];
                        [BLOCK as u32, BLOCK as u32, MAX_REQUEST].iter().for_each(|n| info.extend(n.to_be_bytes()));
                        reply(w, option, INFO, &info)?;
                        reply(w, option, ACK, &[])?;
                        if option == 7 {
                            w.flush()?;
                            return Ok(Some(e));
                        }
                    }
                }
            }
            _ => reply(w, option, UNSUPPORTED, &[])?,
        }
        w.flush()?;
    }
}

/// Room for the requests that are being done.
#[derive(Default)]
struct Flying(Mutex<usize>, Condvar);

impl Flying {
    fn enter(&self, n: usize) {
        let mut now = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        while *now > 0 && *now + n > MAX_FLYING {
            now = self.1.wait(now).unwrap_or_else(PoisonError::into_inner);
        }
        *now += n;
    }

    fn leave(&self, n: usize) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) -= n;
        self.1.notify_all();
    }
}

/// Attends a connection until it ends. `hang` has to end it from another thread.
pub fn serve<W: Write + Send + 'static>(mut r: impl Read, mut w: W, open: impl Fn(&str) -> Result<Arc<dyn Served>, String>, hang: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    let Some(disk) = greet(&mut r, &mut w, open)? else { return Ok(()) };
    let over = Arc::new(AtomicBool::new(false));
    let hang = Arc::new({
        let over = over.clone();
        move || {
            over.store(true, Ordering::Release);
            hang();
        }
    });
    let (w, flying) = (Arc::new(Mutex::new(w)), Arc::new(Flying::default()));
    loop {
        if u32_(&mut r)? != REQUEST {
            return Err(io::Error::other("lost in the conversation"));
        }
        let (_, kind, handle, offset, len) = (u16_(&mut r)?, u16_(&mut r)?, u64_(&mut r)?, u64_(&mut r)?, u32_(&mut r)?);
        if kind == 2 {
            return Ok(());
        }
        let moves = matches!(kind, 0 | 1);
        if moves && len > MAX_REQUEST {
            return Err(io::Error::other("request too long"));
        }
        let mut data = Vec::new();
        if kind == 1 {
            data.resize(len as usize, 0);
            r.read_exact(&mut data)?;
        }
        let weight = if moves { len as usize } else { 0 };
        flying.enter(weight);
        // Whoever asked is already asking again elsewhere, and what was still on its way here is old.
        if over.load(Ordering::Acquire) {
            return Ok(());
        }
        let (w, hang, flying) = (w.clone(), hang.clone(), flying.clone());
        let done = Box::new(move |outcome, data: Vec<u8>| {
            let error = match outcome {
                Outcome::Done => 0,
                Outcome::NoSpace => ENOSPC,
                Outcome::Lost => EIO,
                Outcome::Away => ESHUTDOWN,
                // Without an answer QEMU waits and asks again to whoever is there then.
                Outcome::Gone => {
                    flying.leave(weight);
                    return hang();
                }
            };
            answer(&w, handle, error, &data, &*hang);
            flying.leave(weight);
        });
        let (block, count) = (offset / BLOCK as u64, len as u64 / BLOCK as u64);
        let fits = offset.is_multiple_of(BLOCK as u64) && (len as usize).is_multiple_of(BLOCK) && block.checked_add(count).is_some_and(|end| end <= disk.blocks());
        match kind {
            3 => done(Outcome::Done, Vec::new()),
            // QEMU knows the size and the alignment.
            0 | 1 | 4 | 6 if !fits || len == 0 => return Err(io::Error::other("request out of the disk")),
            0 => disk.read(block, count as usize, done),
            1 => disk.write(block, &data, done),
            4 | 6 => disk.zero(block, count, done),
            _ => return Err(io::Error::other("unknown request")),
        }
    }
}

fn answer(w: &Mutex<impl Write>, handle: u64, error: u32, data: &[u8], hang: &dyn Fn()) {
    // Long ones are not copied only to be next to their header.
    let (data, apart) = if error != 0 { (&[][..], &[][..]) } else if data.len() > 64 << 10 { (&[][..], data) } else { (data, &[][..]) };
    let mut out = Vec::with_capacity(16 + data.len());
    out.extend(ANSWER.to_be_bytes());
    out.extend(error.to_be_bytes());
    out.extend(handle.to_be_bytes());
    out.extend(data);
    let mut w = w.lock().unwrap_or_else(PoisonError::into_inner);
    if w.write_all(&out).and_then(|()| w.write_all(apart)).and_then(|()| w.flush()).is_err() {
        hang();
    }
}
