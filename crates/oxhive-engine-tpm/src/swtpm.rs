// Spec: docs/engine-specs/tpm.md
// Public: swtpm 0.10.1, include/swtpm/tpm_ioctl.h (BSD-3-Clause, (c) Copyright IBM Corporation 2014, 2015) and its manual page swtpm_ioctls(3); TCG Trusted Platform Module Library 2.0, part 3, and TCG TPM Main 1.2, part 3
//! A TPM that is a program apart, `swtpm`: one socket to control it, and another one that we make and give to it for the orders and their answers.
//!
//! All that comes from it is looked at: it is another process, that may be of an older version, end at any moment, or be taken over by what its guest sends. A length that makes no sense closes the way to it.
use crate::work::{AFTER_HURRY, Far, Wait, Woken};
use crate::words::{self, HEADER, Version};
use oxhive_engine_base::Secret;
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
use std::io::{self, IoSlice, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// The orders of the channel of control.
mod order {
    pub const CAN: u32 = 1;
    pub const INIT: u32 = 2;
    pub const SHUTDOWN: u32 = 3;
    pub const MEASURED: u32 = 4;
    pub const PLACE: u32 = 5;
    pub const CANCEL: u32 = 9;
    pub const NOT_MEASURED: u32 = 0x0b;
    pub const TAKE: u32 = 0x0c;
    pub const PUT: u32 = 0x0d;
    pub const STOP: u32 = 0x0e;
    pub const DATA: u32 = 0x10;
    pub const ROOM: u32 = 0x11;
    pub const LOCK: u32 = 0x13;
}
/// What it says that it can do.
mod can {
    pub const INIT: u32 = 1;
    pub const SHUTDOWN: u32 = 1 << 1;
    pub const MEASURED: u32 = 1 << 2;
    pub const PLACE: u32 = 1 << 3;
    pub const CANCEL: u32 = 1 << 5;
    pub const NOT_MEASURED: u32 = 1 << 7;
    pub const TAKE: u32 = 1 << 8;
    pub const PUT: u32 = 1 << 9;
    pub const STOP: u32 = 1 << 10;
    pub const DATA: u32 = 1 << 12;
    pub const ROOM: u32 = 1 << 13;
    pub const LOCK: u32 = 1 << 16;
    /// Without these there is nothing to do.
    pub const LEAST: u32 = INIT | SHUTDOWN | MEASURED | PLACE | STOP | DATA | ROOM;
}
/// To begin with what was put, and take it away from its files: they have the older one.
const ONLY_THIS: u32 = 1;
/// The three things that it holds, in the order in which they are taken and put: what is written, what is not, and what was kept for a sleep.
const HOLDS: [u32; 3] = [1, 2, SLEPT];
/// What it kept when the guest put it to sleep.
const SLEPT: u32 = 3;
/// What a TPM of swtpm says of something that it does not have.
const NOTHING: u32 = 0x800;
/// More than this is not of a TPM. Those of libtpms are under 200 KiB in all.
const MOST: usize = 1 << 20;
const FORM: u8 = 1;
/// A first start may have to make its keys.
const LIMIT: Duration = Duration::from_secs(60);
const PROBE: Duration = Duration::from_secs(1);

/// Another channel of control, when whoever was there has gone.
pub type Again = Box<dyn FnMut() -> io::Result<UnixStream> + Send>;

pub(crate) struct Swtpm {
    control: UnixStream,
    data: UnixStream,
    can: u32,
    /// The place of the last order.
    place: Option<u8>,
    /// Answers to CANCEL that have not been read.
    owed: u8,
    /// It was closed because something made no sense, or because there was nobody.
    lost: bool,
    again: Option<Again>,
    /// Its state is about to come: until then it is not started, or it would write in files that are still of the other node.
    waits: Option<u32>,
    pub(crate) version: Version,
}

fn plain(e: io::Error) -> String {
    match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => "swtpm does not answer".into(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset => "swtpm has gone".into(),
        _ => format!("swtpm: {e}"),
    }
}

impl Swtpm {
    /// With `incoming`, the state of another one is about to be put.
    pub(crate) fn open(control: UnixStream, again: Option<Again>, incoming: bool) -> Result<Swtpm, String> {
        let (control, data, can) = join(control)?;
        let mut it = Swtpm { control, data, can, place: None, owed: 0, lost: false, again, waits: incoming.then_some(0), version: Version::Two };
        it.version = it.find_version()?;
        if it.version == Version::Two && can & can::NOT_MEASURED == 0 {
            return Err(lacks(can));
        }
        Ok(it)
    }

    /// By asking for the time, as each version does: whatever it answers, also that it has not been started, has the mark of its version.
    fn find_version(&mut self) -> Result<Version, String> {
        const TWO: [u8; HEADER] = [0x80, 0x01, 0, 0, 0, 10, 0, 0, 1, 0x81];
        const OLD: [u8; HEADER] = [0, 0xc1, 0, 0, 0, 10, 0, 0, 0, 0xf1];
        self.data.set_read_timeout(Some(PROBE)).map_err(plain)?;
        for (version, order, mark) in [(Version::Two, TWO, [0x80, 0x01]), (Version::Old, OLD, [0, 0xc4])] {
            self.data.write_all(&order).map_err(plain)?;
            match read_answer(&mut self.data, 4096) {
                Ok(Some(answer)) if answer.as_slice().starts_with(&mark) => {
                    self.data.set_read_timeout(Some(LIMIT)).map_err(plain)?;
                    return Ok(version);
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(plain(e)),
            }
        }
        Err("it does not say which version it is".into())
    }

    /// One order with what goes in it, and `N` bytes of answer after its result.
    fn control<const N: usize>(&mut self, order: u32, parts: &[&[u8]]) -> Result<[u8; N], String> {
        if self.lost {
            return Err("swtpm has gone".into());
        }
        let done = self.control_io(order, parts);
        match done {
            Ok((0, out)) => Ok(out),
            Ok((result, _)) => Err(format!("swtpm refuses its order {order:#x}: {result:#x}")),
            Err(e) => {
                self.lose();
                Err(plain(e))
            }
        }
    }
    fn control_io<const N: usize>(&mut self, order: u32, parts: &[&[u8]]) -> io::Result<(u32, [u8; N])> {
        while self.owed > 0 {
            number(&mut self.control)?;
            self.owed -= 1;
        }
        say(&mut self.control, order, parts)?;
        let mut out = [0; N];
        let result = number(&mut self.control)?;
        // With an error the others say no more.
        if result == 0 {
            self.control.read_exact(&mut out)?;
        } else if order == order::TAKE {
            // This one may say the rest too, that came with the result.
            self.control.set_nonblocking(true)?;
            let _ = self.control.read(&mut [0; 12]);
            self.control.set_nonblocking(false)?;
        }
        Ok((result, out))
    }
    fn plain_control(&mut self, order: u32, parts: &[&[u8]]) -> Result<(), String> {
        self.control::<0>(order, parts).map(|_| ())
    }

    /// Nothing that comes later on these is to be believed.
    fn lose(&mut self) {
        self.lost = true;
        let _ = self.control.shutdown(std::net::Shutdown::Both);
        let _ = self.data.shutdown(std::net::Shutdown::Both);
    }
    fn stop(&mut self) -> Result<(), String> {
        self.place = None;
        self.plain_control(order::STOP, &[])
    }
    fn start(&mut self, most: u32, flags: u32) -> Result<(), String> {
        // It answers with what it took and what it could take.
        self.control::<12>(order::ROOM, &[&most.to_be_bytes()])?;
        self.plain_control(order::INIT, &[&flags.to_be_bytes()])
    }

    fn take_one(&mut self, kind: u32, out: &mut Vec<Secret>) -> Result<(), String> {
        let head = |offset: u32| [0u32, kind, offset].map(u32::to_be_bytes).concat();
        let mut whole: Option<Secret> = None;
        let (mut at, mut flags) = (0usize, 0);
        loop {
            let offset = u32::try_from(at).map_err(|_| "swtpm gives too much")?;
            // One that was never put to sleep has nothing of that, and says it so. Of the others there is always something.
            if self.lost {
                return Err("swtpm has gone".into());
            }
            let [flag, left, len] = match self.control_io::<12>(order::TAKE, &[&head(offset)]) {
                Ok((0, out)) => numbers(out),
                Ok((NOTHING, _)) if kind == SLEPT && at == 0 => [0; 3],
                Ok((result, _)) => return Err(format!("swtpm does not give its state ({kind}): {result:#x}")),
                Err(e) => {
                    self.lose();
                    return Err(plain(e));
                }
            };
            // `left` is what there is from there on, and `len` how much of it comes now.
            let (left, len) = (left as usize, len as usize);
            let to = whole.get_or_insert_with(|| Secret::new(left.min(MOST)));
            flags = if at == 0 { flag } else { flags };
            let to = if at.checked_add(left) == Some(to.len()) { to.piece(at, len) } else { None };
            let Some(to) = to.filter(|_| len > 0 || left == 0) else {
                self.lose();
                return Err(format!("swtpm gives {len} bytes of {left}, that do not fit"));
            };
            if let Err(e) = self.control.read_exact(to) {
                self.lose();
                return Err(plain(e));
            }
            at += len;
            if len == left {
                break;
            }
        }
        let bytes = whole.unwrap_or_else(|| Secret::new(0));
        out.push(Secret::of(&[flags.to_be_bytes(), (bytes.len() as u32).to_be_bytes()].concat()));
        out.push(bytes);
        Ok(())
    }
}

fn lacks(can: u32) -> String {
    format!("tpm-emulator: TPM does not implement minimum set of required capabilities for TPM 2 ({can:#x})")
}

/// Asks what it can do, and gives it its end of the channel of orders.
fn join(mut control: UnixStream) -> Result<(UnixStream, UnixStream, u32), String> {
    let not_one = |e: io::Error| format!("it is not emulating TPM device. Error: {}", plain(e));
    control.set_read_timeout(Some(LIMIT)).map_err(plain)?;
    control.set_write_timeout(Some(LIMIT)).map_err(plain)?;
    say(&mut control, order::CAN, &[]).map_err(not_one)?;
    let result = number(&mut control).map_err(not_one)?;
    let can = number(&mut control).map_err(not_one)?;
    if result != 0 {
        return Err(format!("it does not say what it can do: {result:#x}"));
    }
    if can & can::LEAST != can::LEAST {
        return Err(lacks(can));
    }
    let (ours, its) = UnixStream::pair().map_err(plain)?;
    ours.set_read_timeout(Some(LIMIT)).map_err(plain)?;
    ours.set_write_timeout(Some(LIMIT)).map_err(plain)?;
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut beside = SendAncillaryBuffer::new(&mut space);
    let fds = [its.as_fd()];
    beside.push(SendAncillaryMessage::ScmRights(&fds));
    let word = order::DATA.to_be_bytes();
    let sent = rustix::net::sendmsg(&control, &[IoSlice::new(&word)], &mut beside, SendFlags::NOSIGNAL).map_err(|e| plain(e.into()))?;
    if sent != word.len() {
        return Err("swtpm did not take the channel of orders".into());
    }
    match number(&mut control).map_err(plain)? {
        0 => Ok((control, ours, can)),
        e => Err(format!("swtpm refuses the channel of orders: {e:#x}")),
    }
}

fn say(to: &mut UnixStream, order: u32, parts: &[&[u8]]) -> io::Result<()> {
    // The first part at once: swtpm takes what comes with the order as all of its numbers.
    let (first, rest) = parts.split_at(parts.len().min(1));
    let mut all = order.to_be_bytes().to_vec();
    first.iter().for_each(|p| all.extend(*p));
    to.write_all(&all)?;
    rest.iter().try_for_each(|p| to.write_all(p))
}
fn number(from: &mut UnixStream) -> io::Result<u32> {
    let mut four = [0; 4];
    from.read_exact(&mut four)?;
    Ok(u32::from_be_bytes(four))
}
fn numbers(bytes: [u8; 12]) -> [u32; 3] {
    let [a, b, c, d, e, f, g, h, i, j, k, l] = bytes;
    [[a, b, c, d], [e, f, g, h], [i, j, k, l]].map(u32::from_be_bytes)
}

/// `None` if it does not fit, and then nothing that comes later can be read either.
fn read_answer(from: &mut UnixStream, most: usize) -> io::Result<Option<Secret>> {
    let mut head = [0; HEADER];
    from.read_exact(&mut head)?;
    let len = words::length(&head).and_then(|l| usize::try_from(l).ok()).filter(|l| (HEADER..=most).contains(l));
    let Some(len) = len else { return Ok(None) };
    let mut all = Secret::new(len);
    if let Some(first) = all.piece(0, HEADER) {
        first.copy_from_slice(&head);
    }
    if let Some(rest) = all.piece(HEADER, len - HEADER) {
        from.read_exact(rest)?;
    }
    Ok(Some(all))
}

impl Far for Swtpm {
    fn begin(&mut self, most: u32) -> Result<bool, String> {
        if let Some(wanted) = &mut self.waits {
            *wanted = most;
            return Ok(false);
        }
        if self.lost {
            // The machine starts again: so may the TPM, if somebody has started it.
            let again = self.again.as_mut().ok_or("swtpm has gone")?;
            let (control, data, can) = join(again().map_err(plain)?)?;
            (self.control, self.data, self.can, self.owed, self.lost) = (control, data, can, 0, false);
        }
        self.stop()?;
        self.start(most, 0)?;
        // One byte, and three that say nothing.
        Ok(self.control::<4>(order::MEASURED, &[])?[0] != 0)
    }

    fn order(&mut self, place: u8, most: u32, bytes: &Secret, wait: &mut Wait) -> Option<Secret> {
        if self.lost || self.waits.is_some() {
            return None;
        }
        if self.place != Some(place) {
            self.plain_control(order::PLACE, &[&[place]]).ok()?;
            self.place = Some(place);
        }
        let mut ask = || -> io::Result<Option<Secret>> {
            self.data.write_all(bytes.as_slice())?;
            // It may take what it needs, until nobody waits for it.
            let mut limit = None;
            loop {
                match wait.wait(self.data.as_fd(), limit)? {
                    Woken::Answer => return read_answer(&mut self.data, most as usize),
                    Woken::Hurry => {
                        limit = Some(AFTER_HURRY);
                        if self.can & can::CANCEL == 0 {
                            continue;
                        }
                        // It may say that it heard only when the order has ended.
                        say(&mut self.control, order::CANCEL, &[])?;
                        self.owed += 1;
                    }
                }
            }
        };
        let answer = ask().ok().flatten();
        if answer.is_none() {
            eprintln!("the TPM: swtpm has gone, or its answer makes no sense");
            self.lose();
        }
        answer
    }

    fn not_measured(&mut self, place: u8) -> bool {
        self.waits.is_none() && self.plain_control(order::NOT_MEASURED, &[&[place]]).is_ok()
    }

    /// The form, and for each one of the three its flags, how long it is, and its bytes.
    fn take(&mut self) -> Result<Secret, String> {
        if self.can & can::TAKE == 0 || self.can & can::PUT == 0 {
            return Err("Migration disabled: TPM emulator does not support migration".into());
        }
        if self.waits.is_some() {
            return Err("the state of the TPM has not come yet".into());
        }
        let mut parts = vec![Secret::of(&[FORM])];
        for kind in HOLDS {
            self.take_one(kind, &mut parts)?;
        }
        let mut all = Secret::new(parts.iter().map(Secret::len).sum());
        let mut at = 0;
        for p in &parts {
            if let Some(to) = all.piece(at, p.len()) {
                to.copy_from_slice(p.as_slice());
            }
            at += p.len();
        }
        Ok(all)
    }

    fn put(&mut self, state: &[u8]) -> Result<(), String> {
        // All of it is looked at before anything is changed.
        let held = parts_of(state).ok_or("that is not the state of a TPM")?;
        if self.can & can::PUT == 0 {
            return Err("Migration disabled: TPM emulator does not support migration".into());
        }
        self.stop()?;
        for (kind, flags, bytes) in held {
            if !bytes.is_empty() {
                let len = u32::try_from(bytes.len()).map_err(|_| "that is too much for a TPM")?;
                let head = [flags, kind, len].map(u32::to_be_bytes).concat();
                self.plain_control(order::PUT, &[&head, bytes]).map_err(|e| format!("tpm-emulator: Setting the stateblob (type {kind}) failed: {e}"))?;
            }
        }
        let most = self.waits.filter(|m| *m != 0);
        let begun = match most {
            Some(most) => self.start(most, ONLY_THIS),
            // The room is what it was.
            None => self.plain_control(order::INIT, &[&ONLY_THIS.to_be_bytes()]),
        };
        begun?;
        self.waits = None;
        Ok(())
    }

    fn goes_on(&mut self) -> Result<(), String> {
        if self.can & can::LOCK == 0 {
            return Ok(());
        }
        // Up to 3 seconds, looking every hundredth.
        self.plain_control(order::LOCK, &[&300u32.to_be_bytes()])
    }

    fn close(&mut self) {
        if !self.lost {
            let _ = self.control.set_read_timeout(Some(Duration::from_secs(3)));
            let _ = self.plain_control(order::SHUTDOWN, &[]);
            self.lose();
        }
    }
}

/// Of each one of the three: which, its flags and its bytes. `None` if it is something else, or goes on after its end.
fn parts_of(state: &[u8]) -> Option<Vec<(u32, u32, &[u8])>> {
    let (form, mut rest) = state.split_first()?;
    if *form != FORM {
        return None;
    }
    let mut all = Vec::new();
    for kind in HOLDS {
        let (flags, after) = rest.split_first_chunk::<4>()?;
        let (len, after) = after.split_first_chunk::<4>()?;
        let len = usize::try_from(u32::from_be_bytes(*len)).ok().filter(|l| *l <= MOST)?;
        let (bytes, after) = after.split_at_checked(len)?;
        all.push((kind, u32::from_be_bytes(*flags), bytes));
        rest = after;
    }
    rest.is_empty().then_some(all)
}

/// For the fuzzer: everything is asked of a swtpm that says these bytes, whatever is asked, and then goes. The first three say how much of them is of the channel of orders, and what it can do.
#[cfg(any(test, feature = "trials"))]
pub fn answers(bytes: &[u8]) {
    let Some((&[low, high, how], rest)) = bytes.split_first_chunk() else { return };
    let (data, control) = rest.split_at(usize::from(u16::from_le_bytes([low, high])).min(rest.len()));
    let far = |says: &[u8]| {
        let (ours, mut its) = UnixStream::pair().unwrap();
        its.write_all(says).unwrap();
        its.shutdown(std::net::Shutdown::Write).unwrap();
        (ours, its)
    };
    let ((control, _a), (data, _b)) = (far(control), far(data));
    let can = if how & 1 != 0 { u32::MAX } else { can::LEAST | can::TAKE | can::PUT };
    let mut it = Swtpm { control, data, can, place: None, owed: 0, lost: false, again: None, waits: (how & 2 != 0).then_some(4096), version: Version::Two };
    if how & 4 != 0 {
        let _ = it.find_version();
    }
    let mut wait = Wait::alone().unwrap();
    for n in 0..4 {
        let _ = it.begin(4096);
        if let Some(answer) = it.order(n, 4096, &Secret::of(&[0x80, 1, 0, 0, 0, 10, 0, 0, 1, 0x44]), &mut wait) {
            assert!((HEADER..=4096).contains(&answer.len()));
        }
        it.not_measured(n);
        // What it gives is good for another one.
        if let Ok(state) = it.take() {
            assert!(parts_of(state.as_slice()).is_some());
            let _ = it.put(state.as_slice());
        }
        let _ = it.put(rest);
        let _ = it.goes_on();
    }
    it.close();
}

#[cfg(test)]
mod tests;
