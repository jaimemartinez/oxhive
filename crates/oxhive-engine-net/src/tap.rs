// From: net/tap.c
// From: net/tap-linux.c
// Public: the documentation of tun/tap of the kernel, and VirtIO 1.3, 5.1.6 (the header before each packet)
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2003-2008 Fabrice Bellard
// Copyright (c) 2009 Red Hat, Inc.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! A net by a tap: an interface of the node whose cable ends here.
//!
//! **The `unsafe` of this crate is here**: the calls to the kernel that say how a tap is. Each one takes a number, or a structure of which the kernel says the size.
#![allow(unsafe_code)]
use crate::MOST;
use crate::far::{Far, Got};
use crate::socket::with_room;
use oxhive_engine_base::{Cut, Cutting, APART, Lent, Packet, Shared, Takes, Work};
use rustix::fs::{Mode, OFlags, open};
use rustix::io::Errno;
use rustix::ioctl::{Getter, IntegerSetter, Setter, Updater, ioctl};
use std::io::{self, IoSlice, IoSliceMut};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::sync::Arc;

/// `struct ifreq`: the name in the first 16 bytes, and here the flags after it.
#[repr(C, align(8))]
struct Request([u8; 40]);

const SET: u32 = 0x4004_54ca;
const FEATURES: u32 = 0x8004_54cf;
const SET_WORK: u32 = 0x4004_54d0;
const GET: u32 = 0x8004_54d2;
const SET_BUFFER: u32 = 0x4004_54d4;
const SET_HEAD: u32 = 0x4004_54d8;
const SET_QUEUE: u32 = 0x4004_54d9;

const TAP: u16 = 0x0002;
const NO_INFORMATION: u16 = 0x1000;
const HAS_HEAD: u16 = 0x4000;
const SEVERAL: u16 = 0x0100;
const ATTACH: u16 = 0x0200;
const DETACH: u16 = 0x0400;

const SUMS: usize = 0x01;
const TCP4: usize = 0x02;
const TCP6: usize = 0x04;
const ECN: usize = 0x08;

/// What goes before each packet if the tap has it: flags, how it is to be cut, headers, size, where the sum begins and where it goes.
pub const HEAD: usize = 10;

/// Where long packets are read. Asking the system for as much memory for each one, and giving it back, costs more than its copy. How many there are at most, and from how many bytes on a packet stays there instead of
/// being copied to a piece of its own.
const ROOMS: usize = 16;
const LONG: usize = 4096;

/// One queue of a tap.
pub struct Tap {
    /// The first one that nobody has is taken, so that there are no more than those that are needed at once.
    rooms: Vec<Arc<[u8]>>,
    fd: OwnedFd,
    said: String,
    has_head: bool,
    takes: Takes,
}

impl Request {
    fn new(name: &str, flags: u16) -> io::Result<Request> {
        let mut r = Request([0; 40]);
        // With a zero at its end.
        if name.len() > 15 || name.bytes().any(|b| b == 0 || b == b'/') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{name}: that is no name of an interface")));
        }
        r.0[..name.len()].copy_from_slice(name.as_bytes());
        r.0[16..18].copy_from_slice(&flags.to_ne_bytes());
        Ok(r)
    }
    fn flags(&self) -> u16 {
        u16::from_ne_bytes([self.0[16], self.0[17]])
    }
    fn name(&self) -> String {
        let name = &self.0[..16];
        String::from_utf8_lossy(&name[..name.iter().position(|b| *b == 0).unwrap_or(16)]).into_owned()
    }
}

/// The same error, with what was being done.
fn said(what: String) -> impl FnOnce(Errno) -> io::Error {
    move |e| {
        let e = io::Error::from(e);
        io::Error::new(e.kind(), format!("{what}: {e}"))
    }
}

impl Tap {
    /// Opens a queue of the one with that name, or makes it. An empty name asks the kernel for one. Gives its name too.
    /// `head`: whether the kernel may be left work to do; `None` for whatever it can.
    pub fn open(name: &str, several: bool, head: Option<bool>) -> io::Result<(Tap, String)> {
        let fd = open("/dev/net/tun", OFlags::RDWR | OFlags::CLOEXEC | OFlags::NONBLOCK, Mode::empty()).map_err(said("could not open /dev/net/tun".into()))?;
        // SAFETY: TUNGETFEATURES writes an `unsigned int`.
        let can = unsafe { ioctl(&fd, Getter::<FEATURES, u32>::new()) }.unwrap_or(0);
        let missing = |what: &str| Err(io::Error::new(io::ErrorKind::Unsupported, what.to_string()));
        let mut flags = TAP | NO_INFORMATION;
        if head != Some(false) && can & u32::from(HAS_HEAD) != 0 {
            flags |= HAS_HEAD;
        } else if head == Some(true) {
            return missing("vnet_hdr=1 requested, but no kernel support for IFF_VNET_HDR available");
        }
        if several {
            if can & u32::from(SEVERAL) == 0 {
                return missing("multiqueue required, but no kernel support for IFF_MULTI_QUEUE available");
            }
            flags |= SEVERAL;
        }
        let mut r = Request::new(if name.is_empty() { "tap%d" } else { name }, flags)?;
        // SAFETY: TUNSETIFF reads and writes a `struct ifreq`, which is what it gets.
        unsafe { ioctl(&fd, Updater::<SET, Request>::new(&mut r)) }.map_err(said(format!("could not configure /dev/net/tun ({name})")))?;
        Ok((Tap::with(fd, flags & HAS_HEAD != 0)?, r.name()))
    }
    /// What `info network` says of it.
    pub fn says(mut self, said: String) -> Tap {
        self.said = said;
        self
    }
    /// One that was opened by somebody else.
    pub fn given(fd: OwnedFd) -> io::Result<Tap> {
        rustix::io::ioctl_fionbio(&fd, true)?;
        let mut r = Request([0; 40]);
        // SAFETY: TUNGETIFF writes a `struct ifreq`.
        unsafe { ioctl(&fd, Updater::<GET, Request>::new(&mut r)) }.map_err(said("Unable to query TUNGETIFF".into()))?;
        Tap::with(fd, r.flags() & HAS_HEAD != 0)
    }
    fn with(fd: OwnedFd, has_head: bool) -> io::Result<Tap> {
        let said = format!("fd={}", fd.as_raw_fd());
        let tap = Tap { rooms: Vec::new(), fd, said, has_head, takes: Takes::default() };
        if has_head {
            // Another one may have left it with another size.
            tap.set_head(HEAD)?;
            tap.set_work(Takes::default())?;
        }
        // One that does not know how to goes on with what it has.
        let _ = tap.set_buffer(i32::MAX);
        Ok(tap)
    }
    /// How much the kernel keeps of what went out and has not arrived. By itself as much as there is: with a limit, a guest that does not read stops those that send to it.
    pub fn set_buffer(&self, bytes: i32) -> io::Result<()> {
        // SAFETY: TUNSETSNDBUF reads an `int`.
        Ok(unsafe { ioctl(&self.fd, Setter::<SET_BUFFER, i32>::new(bytes)) }?)
    }
    /// Whether this queue is used: the kernel gives packets only to those that are.
    pub fn set_used(&self, used: bool) -> io::Result<()> {
        let r = Request::new("", if used { ATTACH } else { DETACH })?;
        // SAFETY: TUNSETQUEUE reads a `struct ifreq`.
        Ok(unsafe { ioctl(&self.fd, Setter::<SET_QUEUE, Request>::new(r)) }?)
    }
    /// The kernel itself is going to serve it (`kernel::Kernel::serve`): how long what a card of VirtIO has before each packet is, and what work it takes. An error if it does not have that before its packets.
    /// Whoever uses it here again calls [`Tap::is_ours`] first.
    pub fn for_kernel(&mut self, head: usize, takes: Takes) -> io::Result<BorrowedFd<'_>> {
        if !self.has_head {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "that tap has nothing before its packets"));
        }
        self.set_head(head)?;
        self.take(takes)?;
        Ok(self.fd.as_fd())
    }
    pub fn is_ours(&self) -> io::Result<()> {
        if self.has_head { self.set_head(HEAD) } else { Ok(()) }
    }
    fn set_head(&self, bytes: usize) -> io::Result<()> {
        // SAFETY: TUNSETVNETHDRSZ reads an `int`.
        Ok(unsafe { ioctl(&self.fd, Setter::<SET_HEAD, i32>::new(bytes as i32)) }?)
    }
    /// The kernel learns what work is taken only when it changes.
    fn take(&mut self, takes: Takes) -> io::Result<()> {
        if self.has_head && takes != self.takes {
            self.set_work(takes)?;
            self.takes = takes;
        }
        Ok(())
    }
    fn set_work(&self, takes: Takes) -> io::Result<()> {
        let bits = match takes {
            Takes { sum: true, cut: true } => SUMS | TCP4 | TCP6 | ECN,
            Takes { sum: true, cut: false } => SUMS,
            _ => 0,
        };
        // SAFETY: TUNSETOFFLOAD takes a number, and refuses what it does not know.
        Ok(unsafe { ioctl(&self.fd, IntegerSetter::<SET_WORK>::new_usize(bits)) }?)
    }
}

pub fn to_head(work: &Work) -> [u8; HEAD] {
    let mut h = [0; HEAD];
    if let Some((from, at)) = work.sum {
        h[0] = 1;
        h[6..8].copy_from_slice(&from.to_ne_bytes());
        h[8..10].copy_from_slice(&at.to_ne_bytes());
    } else if work.good {
        h[0] = 2;
    }
    if let Some(cut) = work.cut {
        let kind = match cut.kind {
            Cutting::Tcp4 => 1,
            Cutting::Fragments => 3,
            Cutting::Tcp6 => 4,
            Cutting::Udp => 5,
        };
        h[1] = kind | if cut.ecn { 0x80 } else { 0 };
        h[2..4].copy_from_slice(&cut.head.to_ne_bytes());
        h[4..6].copy_from_slice(&cut.size.to_ne_bytes());
    }
    h
}
pub fn from_head(h: &[u8; HEAD]) -> Work {
    let word = |at: usize| u16::from_ne_bytes([h[at], h[at + 1]]);
    let kind = match h[1] & 0x7f {
        1 => Some(Cutting::Tcp4),
        3 => Some(Cutting::Fragments),
        4 => Some(Cutting::Tcp6),
        5 => Some(Cutting::Udp),
        _ => None,
    };
    Work {
        sum: (h[0] & 1 != 0).then(|| (word(6), word(8))),
        cut: kind.map(|kind| Cut { kind, ecn: h[1] & 0x80 != 0, head: word(2), size: word(4) }),
        good: h[0] & 2 != 0,
    }
}

impl Far for Tap {
    fn info(&self) -> String {
        self.said.clone()
    }
    fn fd(&self) -> Option<BorrowedFd<'_>> {
        Some(self.fd.as_fd())
    }
    fn takes_work(&self) -> bool {
        self.has_head
    }
    fn send(&mut self, bytes: &[u8], work: &Work) -> io::Result<bool> {
        let head = to_head(work);
        let head = if self.has_head { &head[..] } else { &[] };
        match rustix::io::writev(&self.fd, &[IoSlice::new(head), IoSlice::new(bytes)]) {
            Ok(_) => Ok(true),
            Err(Errno::AGAIN | Errno::INTR) => Ok(false),
            // It is lost: the interface is not up, or the kernel does not take what the guest said of it.
            Err(e) => Err(e.into()),
        }
    }
    fn send_lent(&mut self, bytes: &[Lent], work: &Work) -> Option<io::Result<bool>> {
        // What the kernel takes at once, with the header.
        const MOST: usize = 64;
        if bytes.len() >= MOST {
            return None;
        }
        let mut head = to_head(work);
        let mut all = [libc::iovec { iov_base: std::ptr::null_mut(), iov_len: 0 }; MOST];
        if self.has_head {
            all[0] = libc::iovec { iov_base: head.as_mut_ptr().cast(), iov_len: HEAD };
        }
        for (to, l) in all[1..].iter_mut().zip(bytes) {
            *to = libc::iovec { iov_base: l.address().cast(), iov_len: l.len() };
        }
        // SAFETY: there are as many pieces as it says; each one is of `head` or is lent, and both live until the call ends. The kernel only reads there, and no reference is made of what the guest may be changing.
        let n = unsafe { libc::writev(self.fd.as_raw_fd(), all.as_ptr(), bytes.len() as i32 + 1) };
        if n >= 0 {
            return Some(Ok(true));
        }
        let e = io::Error::last_os_error();
        Some(match e.raw_os_error() {
            Some(libc::EAGAIN | libc::EINTR) => Ok(false),
            _ => Err(e),
        })
    }
    fn receive(&mut self, takes: Takes) -> io::Result<Option<Packet>> {
        self.take(takes)?;
        let free = self.rooms.iter_mut().position(|r| Arc::get_mut(r).is_some());
        if free.is_none() && self.rooms.len() < ROOMS {
            self.rooms.push(vec![0; MOST + 1].into());
        }
        // With all of them taken, the last one is too.
        let at = free.unwrap_or(self.rooms.len() - 1);
        if let Some(room) = self.rooms.get_mut(at)
            && let Some(bytes) = Arc::get_mut(room)
        {
            let mut head = [0; HEAD];
            let own = if self.has_head { HEAD } else { 0 };
            let n = match rustix::io::readv(&self.fd, &mut [IoSliceMut::new(&mut head[..own]), IoSliceMut::new(bytes)]) {
                Ok(n) => n,
                Err(Errno::AGAIN | Errno::INTR) => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            let Some(len) = n.checked_sub(own) else { return Ok(None) };
            let work = if self.has_head { from_head(&head) } else { Work::default() };
            let bytes = if len < LONG { room[..len].into() } else { Shared::first(room.clone(), len) };
            return Ok(Some(Packet { bytes, work }));
        }
        with_room(|room| {
            let n = match rustix::io::read(&self.fd, &mut *room) {
                Ok(n) => n,
                Err(Errno::AGAIN | Errno::INTR) => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            let (work, bytes) = match room[..n].split_first_chunk::<HEAD>() {
                Some((h, rest)) if self.has_head => (from_head(h), rest),
                _ => (Work::default(), &room[..n]),
            };
            Ok(Some(Packet { bytes: bytes.into(), work }))
        })
    }
    fn receive_lent(&mut self, takes: Takes, to: &[Lent], skip: usize, over: &mut [u8]) -> Option<io::Result<Option<Got>>> {
        // With the two that go before and the one behind.
        const PIECES: usize = 128;
        if to.len() > PIECES - 3 {
            return None;
        }
        if let Err(e) = self.take(takes) {
            return Some(Err(e));
        }
        let (mut head, mut first) = ([0; HEAD], [0; APART]);
        let mut all = [libc::iovec { iov_base: std::ptr::null_mut(), iov_len: 0 }; PIECES];
        if self.has_head {
            all[0] = libc::iovec { iov_base: head.as_mut_ptr().cast(), iov_len: HEAD };
        }
        all[1] = libc::iovec { iov_base: first.as_mut_ptr().cast(), iov_len: APART };
        let mut left = skip;
        for (to, l) in all[2..].iter_mut().zip(to) {
            let from = left.min(l.len());
            left -= from;
            *to = libc::iovec { iov_base: l.address().wrapping_add(from).cast(), iov_len: l.len() - from };
        }
        all[2 + to.len()] = libc::iovec { iov_base: over.as_mut_ptr().cast(), iov_len: over.len() };
        // SAFETY: there are as many pieces as it says. Each one is of `head`, `first` or `over`, which are nobody else's, or inside of one that is lent to be written, and all of them live until the call ends. No reference is made
        // of what the guest may be changing.
        let n = unsafe { libc::readv(self.fd.as_raw_fd(), all.as_ptr(), to.len() as i32 + 3) };
        let Ok(n) = usize::try_from(n) else {
            let e = io::Error::last_os_error();
            return Some(match e.raw_os_error() {
                Some(libc::EAGAIN | libc::EINTR) => Ok(None),
                _ => Err(e),
            });
        };
        let Some(len) = n.checked_sub(if self.has_head { HEAD } else { 0 }) else { return Some(Ok(None)) };
        let (mut left, mut skip) = (len.saturating_sub(APART), skip);
        for l in to {
            let from = skip.min(l.len());
            skip -= from;
            let n = left.min(l.len() - from);
            left -= n;
            if n > 0 {
                l.wrote(from, n);
            }
        }
        Some(Ok(Some(Got { first, len, work: if self.has_head { from_head(&head) } else { Work::default() } })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_there_and_back() {
        for work in [
            Work::default(),
            Work { good: true, ..Work::default() },
            Work { sum: Some((34, 16)), cut: Some(Cut { kind: Cutting::Tcp4, ecn: true, head: 54, size: 1448 }), good: false },
            Work { sum: Some((54, 6)), cut: Some(Cut { kind: Cutting::Udp, ecn: false, head: 62, size: 1200 }), good: false },
        ] {
            assert_eq!(from_head(&to_head(&work)), work);
        }
    }
}
