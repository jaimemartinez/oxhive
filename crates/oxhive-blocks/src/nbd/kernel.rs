// Public: the calls of /dev/nbdN, in nbd.h of the kernel for programs, and nbd-client(8)
// Spec: docs/engine-specs/NBD.md
//! A disk given to a device of the kernel, which speaks the protocol by itself once it has a connection.

use super::client::{Client, Wish};
use super::proto::{Mode, can};
use super::server::Server;
use super::stream::pair;
use crate::{Error, Result};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const SET_SOCKET: u32 = 0xab00;
const SET_BLOCK: u32 = 0xab01;
const DO_IT: u32 = 0xab03;
const CLEAR_SOCKET: u32 = 0xab04;
const CLEAR_QUEUE: u32 = 0xab05;
const SET_BLOCKS: u32 = 0xab07;
const DISCONNECT: u32 = 0xab08;
const SET_FLAGS: u32 = 0xab0a;
/// The kernel takes no blocks larger than a page.
const PAGE: u32 = 4096;

fn order(device: &File, order: u32, number: u64) -> io::Result<()> {
    // SAFETY: the orders above take a number, or nothing, and never an address.
    if unsafe { libc::ioctl(device.as_raw_fd(), order as _, number as libc::c_ulong) } < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

pub fn open(device: &str) -> Result<File> {
    File::options().read(true).write(true).open(device).map_err(|e| Error::from(e).before(format!("Cannot open {device}: ")))
}

/// What was written in it, and is only in the memory of the kernel, goes to the disk. If the server does not answer it is not waited for ever.
pub fn settle(device: &File) -> Result<()> {
    let own = device.try_clone()?;
    let (tell, told) = channel();
    std::thread::spawn(move || {
        let _ = tell.send(own.sync_all());
    });
    match told.recv_timeout(Duration::from_secs(10)) {
        Ok(done) => done.map_err(Error::from),
        Err(_) => Err(Error::code(libc::ETIMEDOUT)),
    }
}

/// Whoever has it finds that it has ended. If nobody has it there is nothing to do.
pub fn let_go(device: &File) {
    let _ = order(device, DISCONNECT, 0);
    let _ = order(device, CLEAR_SOCKET, 0);
}

/// A device that has the disk.
pub struct Given {
    device: File,
    thread: JoinHandle<()>,
}

impl Given {
    /// What was written in the device and has not been sent goes to the disk, and then it is left alone. The server has to be there still.
    pub fn end(self) {
        if !self.thread.is_finished() {
            let _ = settle(&self.device);
            let _ = order(&self.device, DISCONNECT, 0);
        }
        let _ = self.thread.join();
    }
}

/// Gives `export` to `device`, and comes back when it can be used. When the device ends, so does the server. Also: what is left out of the end.
pub fn give(server: &Arc<Server>, export: &str, device: &str) -> Result<(Given, u64)> {
    let file = open(device)?;
    let (ours, theirs) = pair()?;
    server.attend(theirs);
    // It knows neither the parts nor the long headers.
    let wish = Wish { export, most: Mode::Simple, time: Some(Duration::from_secs(20)), ..Wish::default() };
    let (info, socket) = Client::enter(ours, &wish)?;
    let block = info.blocks.map_or(512, |b| b[0].max(512));
    if block > PAGE {
        return Err(Error::invalid(format!("The kernel takes no blocks of more than {PAGE} bytes, and this disk asks for {block}")));
    }
    let size = info.size.unwrap_or(0);
    let (tell, told) = channel();
    let (own, server) = (file.try_clone()?, server.clone());
    // Whoever gives the connection has to be the one that waits: the kernel looks at the thread.
    let thread = std::thread::Builder::new().name("nbd-device".into()).stack_size(128 << 10).spawn(move || {
        let done = hold(&own, socket, block, size / block as u64, info.flags | can::HAS_FLAGS, &tell);
        let _ = tell.send(done.map(|()| Step::Over));
        server.stop();
    })?;
    if let Err(e) = appears(device, size / block as u64 * block as u64, &told) {
        let_go(&file);
        let _ = thread.join();
        return Err(e.before(format!("Failed to set NBD socket of {device}: ")));
    }
    Ok((Given { device: file, thread }, size % block as u64))
}

enum Step {
    /// It is of this process, and it begins.
    Taken,
    Over,
}

/// Until the device ends.
fn hold(device: &File, socket: OwnedFd, block: u32, blocks: u64, flags: u16, tell: &Sender<io::Result<Step>>) -> io::Result<()> {
    // One that is of somebody else says no here, and nothing of it is touched.
    order(device, SET_SOCKET, socket.as_raw_fd() as u64)?;
    let done = order(device, SET_BLOCK, block.into())
        .and_then(|()| order(device, SET_BLOCKS, blocks))
        .and_then(|()| order(device, SET_FLAGS, flags.into()))
        .and_then(|()| {
            let _ = tell.send(Ok(Step::Taken));
            order(device, DO_IT, 0)
        });
    let _ = order(device, CLEAR_QUEUE, 0);
    let _ = order(device, CLEAR_SOCKET, 0);
    done
}

/// Waits until the kernel says who has the device, and shows its size: that comes a moment later.
fn appears(device: &str, size: u64, told: &Receiver<io::Result<Step>>) -> Result<()> {
    let place = std::fs::canonicalize(device)?;
    let sign = Path::new("/sys/block").join(place.file_name().unwrap_or_default());
    // In sectors, whatever the block is.
    let ready = || sign.join("pid").exists() && std::fs::read_to_string(sign.join("size")).is_ok_and(|n| n.trim() == (size / 512).to_string());
    let end = Instant::now() + Duration::from_secs(20);
    let mut taken = false;
    loop {
        match told.recv_timeout(Duration::from_millis(5)) {
            Ok(Err(e)) => return Err(e.into()),
            // Somebody has let it go already.
            Ok(Ok(Step::Over)) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Ok(Ok(Step::Taken)) => taken = true,
            Err(RecvTimeoutError::Timeout) => {}
        }
        // Before, the sign may be of somebody else.
        if taken && ready() {
            return Ok(());
        }
        if Instant::now() > end {
            return Err(Error::code(libc::EBUSY));
        }
    }
}
