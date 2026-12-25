//! Hears that a UEFI wrote its variables, without looking at them over and over.

use rustix::fs::inotify::{self, CreateFlags, ReadFlags, Reader, WatchFlags};
use std::collections::{BTreeMap, BTreeSet};
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::Mutex;
use tokio::io::unix::AsyncFd;

pub(in crate::manager) struct Watch {
    fd: AsyncFd<OwnedFd>,
    /// The machine of each file.
    of: Mutex<BTreeMap<i32, u32>>,
}

impl Watch {
    pub(in crate::manager) fn new() -> std::io::Result<Self> {
        Ok(Self { fd: AsyncFd::new(inotify::init(CreateFlags::NONBLOCK | CreateFlags::CLOEXEC)?)?, of: Default::default() })
    }

    /// The same file again changes nothing.
    pub(in crate::manager) fn add(&self, file: &Path, id: u32) -> std::io::Result<()> {
        let mut of = self.of.lock().unwrap();
        of.insert(inotify::add_watch(self.fd.get_ref(), file, WatchFlags::MODIFY)?, id);
        Ok(())
    }

    pub(in crate::manager) fn forget(&self, id: u32) {
        self.of.lock().unwrap().retain(|w, i| {
            if *i == id {
                let _ = inotify::remove_watch(self.fd.get_ref(), *w);
            }
            *i != id
        });
    }

    /// The machines that wrote since the last time. If too much happened to know, all of them.
    pub(in crate::manager) async fn next(&self) -> std::io::Result<BTreeSet<u32>> {
        loop {
            let mut ready = self.fd.readable().await?;
            let mut buf = [MaybeUninit::uninit(); 4096];
            let mut events = Reader::new(self.fd.get_ref(), &mut buf);
            let (mut wrote, mut of) = (BTreeSet::new(), self.of.lock().unwrap());
            loop {
                match events.next() {
                    Ok(e) if e.events().contains(ReadFlags::QUEUE_OVERFLOW) => wrote.extend(of.values()),
                    Ok(e) if e.events().contains(ReadFlags::IGNORED) => drop(of.remove(&e.wd())),
                    Ok(e) => wrote.extend(of.get(&e.wd())),
                    Err(rustix::io::Errno::WOULDBLOCK) => break,
                    Err(rustix::io::Errno::INTR) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            drop(of);
            ready.clear_ready();
            if !wrote.is_empty() {
                return Ok(wrote);
            }
        }
    }
}
