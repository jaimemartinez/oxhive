// From: hw/ipmi/ipmi_bmc_sim.c
//
// Copyright (c) 2015 Corey Minyard, MontaVista Software, LLC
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
//! The serial port of a PC where it is seen in memory, as many boards that are no PC have it: the same registers, each one at `1 << regshift` bytes of the one before, and in the order of bytes of its board.
// Public: Intelligent Platform Management Interface Specification, second generation, version 2.0
//! A controller that looks after a machine, made up here: its log of events, its records of sensors, its list of parts, and a watchdog.
//!
//! **Not done**, and it says so to the guest as a chip that has it not: to interrupt without being refused (NMI) and to ask for the ordinary shutdown.
//!
//! What it holds is not lost when the machine starts again, only when it is turned off.
use super::bmc::{Does, MOST};
use oxhive_engine_base::*;
use std::sync::Arc;

/// Why something was not done.
mod wrong {
    pub const COMMAND: u8 = 0xc1;
    pub const LUN: u8 = 0xc2;
    pub const FULL: u8 = 0xc4;
    pub const RESERVATION: u8 = 0xc5;
    pub const TRUNCATED: u8 = 0xc6;
    pub const LENGTH: u8 = 0xc7;
    pub const RANGE: u8 = 0xc9;
    pub const TOO_MANY: u8 = 0xca;
    pub const ABSENT: u8 = 0xcb;
    pub const FIELD: u8 = 0xcc;
    pub const NOT_HERE: u8 = 0xd5;
    /// Of each command: here, there is nothing to give, or nothing was set.
    pub const NONE: u8 = 0x80;
    /// Nobody takes what is sent to that address.
    pub const NOBODY: u8 = 0x83;
}
/// What it has to say, as `msg_flags`.
mod flag {
    pub const RECEIVED: u8 = 1;
    pub const EVENT: u8 = 2;
    pub const WATCHDOG: u8 = 8;
}
/// What the guest has turned on.
mod enable {
    pub const RECEIVED: u8 = 1;
    pub const EVENT: u8 = 2;
    pub const KEEP_EVENT: u8 = 4;
    pub const LOG: u8 = 8;
}
/// In `status` of a sensor.
mod sensor {
    pub const PRESENT: u8 = 1;
    pub const SCANS: u8 = 0x40;
    pub const EVENTS: u8 = 0x80;
}

const SENSORS: usize = 20;
const WATCHDOG: usize = 0;
const EVENT: usize = 16;
/// The most that the log has, and the records of sensors: bytes.
const LOG: usize = 128 * EVENT;
const RECORDS: usize = 16384;
/// The head of a record; its last byte is how much comes after it.
const HEAD: usize = 5;
/// The most that is kept of what another controller says and the guest has not asked for.
const LETTERS: usize = 16;
const TENTH: u64 = Ns::SECOND / 10;

/// The only sensor there is if a person gives no others.
const RECORD: [u8; 40] = [
    0x00, 0x00, 0x51, 0x02, 35, 0x20, 0x00, 0x00, 0x23, 0x01, 0x63, 0x00, 0x23, 0x6f, 0x0f, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xc8, b'W', b'a', b't', b'c', b'h', b'd', b'o', b'g',
];

#[derive(Clone, Debug)]
pub struct Setup {
    /// Its address in the bus between controllers.
    pub address: u8,
    pub device: u8,
    pub revision: u8,
    pub firmware: [u8; 2],
    pub version: u8,
    pub maker: u32,
    pub product: u16,
    pub uuid: Option<[u8; 16]>,
    /// The list of parts: `part` bytes for each one.
    pub parts: Arc<[u8]>,
    pub part: u16,
    /// The records of its sensors, one after another.
    pub records: Arc<[u8]>,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { address: 0x20, device: 0x20, revision: 0, firmware: [0; 2], version: 2, maker: 0, product: 0, uuid: None, parts: vec![0; 1024].into(), part: 1024, records: RECORD.into() }
    }
}

pub const OPTIONS: &[Opt] = &[
    Opt { name: "slave_addr", kind: "number", about: "its address in the bus between controllers" },
    Opt { name: "device_id", kind: "number", about: "the number that it says of itself" },
    Opt { name: "device_rev", kind: "number", about: "its revision" },
    Opt { name: "fwrev1", kind: "number", about: "the version of its program, before the point" },
    Opt { name: "fwrev2", kind: "number", about: "and after it" },
    Opt { name: "ipmi_version", kind: "number", about: "the version of IPMI: 2 is 2.0" },
    Opt { name: "mfg_id", kind: "number", about: "who made it" },
    Opt { name: "product_id", kind: "number", about: "which one of theirs it is" },
    Opt { name: "guid", kind: "text", about: "its UUID" },
    Opt { name: "frudatafile", kind: "file", about: "the list of the parts of the machine" },
    Opt { name: "fruareasize", kind: "number", about: "how many bytes each part has in it" },
    Opt { name: "sdrfile", kind: "file", about: "the records of its sensors" },
];

impl Setup {
    pub fn read(o: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        let file = |name: &str, most: usize| match o.text(name) {
            None => Ok(None),
            Some(path) => match std::fs::read(path) {
                Err(e) => Err(Refused::new(format!("{name}={path}: {e}"))),
                Ok(bytes) if bytes.len() > most => Err(Refused::new(format!("{name}={path}: it has {} bytes, and there is room for {most}", bytes.len()))),
                Ok(bytes) => Ok(Some(bytes)),
            },
        };
        let part = o.fitting("fruareasize")?.unwrap_or(own.part);
        let mut parts = file("frudatafile", usize::from(part) * 256)?.unwrap_or_default();
        if part > 0 {
            parts.resize(parts.len().next_multiple_of(part.into()).max(part.into()), 0);
        }
        Ok(Setup {
            address: o.fitting("slave_addr")?.unwrap_or(own.address),
            device: o.fitting("device_id")?.unwrap_or(own.device),
            revision: o.fitting("device_rev")?.unwrap_or(own.revision),
            firmware: [o.fitting("fwrev1")?.unwrap_or(0), o.fitting("fwrev2")?.unwrap_or(0)],
            version: o.fitting("ipmi_version")?.unwrap_or(own.version),
            maker: o.fitting("mfg_id")?.unwrap_or(own.maker),
            product: o.fitting("product_id")?.unwrap_or(own.product),
            uuid: o.text("guid").map(|t| uuid(t).ok_or_else(|| Refused::new(format!("guid={t}: it is not a UUID")))).transpose()?,
            parts: parts.into(),
            part,
            records: file("sdrfile", RECORDS)?.map_or(own.records, Arc::from),
        })
    }
    /// Whether it can be made with it.
    pub fn look(&self) -> Result<(), Refused> {
        if self.part == 0 || self.parts.is_empty() || !self.parts.len().is_multiple_of(usize::from(self.part)) {
            return Err(Refused::new("fruareasize: each part of the list has some bytes"));
        }
        if self.records.len() > RECORDS || !whole(&self.records) {
            return Err(Refused::new("sdrfile: its records are cut short, or there are too many"));
        }
        Ok(())
    }
}
fn uuid(text: &str) -> Option<[u8; 16]> {
    let dashes = [8, 13, 18, 23];
    let good = text.len() == 36 && text.bytes().enumerate().all(|(n, b)| if dashes.contains(&n) { b == b'-' } else { b.is_ascii_hexdigit() });
    let digits = text.replace('-', "");
    let mut out = [0; 16];
    for (n, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(digits.get(2 * n..2 * n + 2).filter(|_| good)?, 16).ok()?;
    }
    // One of zeros is the same as none.
    Some(out)
}

state! {
    pub struct SimState: "ipmi-bmc-sim", version 1 {
        enables: u8,
        flags: u8,
        watchdog: WatchdogState,
        power: [u8; 2],
        /// The one event that waits to be read.
        event: [u8; 16],
        log: Arc<[u8]>,
        log_is: AreaState,
        /// Seconds that the guest has put the clock of the log ahead of the date of the node.
        ahead: i64,
        records: Arc<[u8]>,
        records_is: AreaState,
        next_record: u16,
        parts: Arc<[u8]>,
        sensors: [SensorState; SENSORS],
        /// What another controller answered to the guest.
        received: Vec<Vec<u8>>,
    }
}
state! {
    pub struct WatchdogState: "ipmi watchdog", version 1 {
        set: bool,
        usage: u8,
        action: u8,
        before: u8,
        expired: u8,
        tenths: u16,
        /// It has said that the end comes.
        warned: bool,
        ends: Option<Ns>,
    }
}
state! {
    /// What is said of the log and of the records.
    pub struct AreaState: "ipmi area", version 1 {
        reservation: u16,
        added: [u8; 4],
        cleared: [u8; 4],
        lost: bool,
    }
}
state! {
    pub struct SensorState: "ipmi sensor", version 1 {
        status: u8,
        reading: u8,
        kind: u8,
        reads: u8,
        has: u16,
        states: u16,
        can: [u16; 2],
        on: [u16; 2],
        /// Those that began, and those that ended.
        happened: [u16; 2],
    }
}
const QUIET: SensorState = SensorState { status: 0, reading: 0, kind: 0, reads: 0, has: 0, states: 0, can: [0; 2], on: [0; 2], happened: [0; 2] };
const AREA: AreaState = AreaState { reservation: 0, added: [0xff; 4], cleared: [0xff; 4], lost: false };

impl AreaState {
    /// Whoever had reserved it has to begin again.
    fn changed(&mut self) {
        self.reservation = self.reservation.checked_add(1).unwrap_or(1);
    }
}

/// How long the first record is, with its head.
fn length(records: &[u8]) -> Option<usize> {
    records.get(HEAD - 1).map(|n| HEAD + usize::from(*n)).filter(|n| *n <= records.len())
}
/// Every one of them ends inside.
fn whole(mut records: &[u8]) -> bool {
    while !records.is_empty() {
        let Some(n) = length(records) else { return false };
        records = &records[n..];
    }
    true
}
/// Where that record is, and the number of the next one.
fn find(records: &[u8], number: u16) -> Option<(&[u8], u16)> {
    let id = |r: &[u8]| r.first_chunk().map(|b| u16::from_le_bytes(*b));
    let mut left = records;
    while let Some(n) = length(left) {
        let (one, rest) = left.split_at(n);
        if id(one) == Some(number) {
            return Some((one, id(rest).unwrap_or(0xffff)));
        }
        left = rest;
    }
    None
}
fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |s: u8, b| s.wrapping_add(*b)).wrapping_neg()
}
fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from(bytes.get(at).copied().unwrap_or(0)) | u16::from(bytes.get(at + 1).copied().unwrap_or(0)) << 8
}

pub fn new_state(setup: &Setup) -> SimState {
    let watchdog = WatchdogState { set: false, usage: 0, action: 0, before: 0, expired: 0, tenths: 0, warned: false, ends: None };
    let mut s = SimState {
        enables: enable::LOG,
        flags: 0,
        watchdog,
        power: [0; 2],
        event: [0; 16],
        log: Vec::new().into(),
        log_is: AREA,
        ahead: 0,
        records: Vec::new().into(),
        records_is: AREA,
        next_record: 0,
        parts: setup.parts.clone(),
        sensors: [QUIET; SENSORS],
        received: Vec::new(),
    };
    // Each one gets its number, in their order.
    let mut left = &setup.records[..];
    let mut all = setup.records.to_vec();
    let mut at = 0;
    while let Some(n) = length(left) {
        numbered(&mut all[at..at + n], s.next_record);
        s.sense(&setup.records[at..at + n]);
        s.next_record = s.next_record.wrapping_add(1);
        s.records_is.changed();
        (left, at) = (&left[n..], at + n);
    }
    s.records = all.into();
    s
}
fn numbered(record: &mut [u8], number: u16) {
    if let Some(head) = record.first_chunk_mut::<3>() {
        let [low, high] = number.to_le_bytes();
        // It is as those of IPMI 1.5.
        *head = [low, high, 0x51];
    }
}

impl SimState {
    /// If the record is of a sensor, there it is.
    fn sense(&mut self, r: &[u8]) {
        const COMPACT: u8 = 2;
        let least = HEAD + 20;
        if r.len() < least || r[3] != COMPACT {
            return;
        }
        let Some(s) = self.sensors.get_mut(usize::from(r[7])) else { return };
        let on = |bit: u8, what: u8| if r[10] & bit != 0 { what } else { 0 };
        let can = [word(r, 14), word(r, 16)];
        *s = SensorState { status: sensor::PRESENT | on(0x40, sensor::SCANS) | on(0x20, sensor::EVENTS), reading: 0, kind: r[12], reads: r[13] & 0x7f, has: word(r, 18), states: 0, can, on: can, happened: [0; 2] };
    }
    fn says(&self) -> Does {
        let (received, event) = (self.flags & (flag::RECEIVED | flag::WATCHDOG) != 0, self.flags & flag::EVENT != 0);
        Does::Attention { on: received || event, line: received && self.enables & enable::RECEIVED != 0 || event && self.enables & enable::EVENT != 0 }
    }
    pub fn check(&self) -> Result<(), Refused> {
        let good = self.log.len() <= LOG && self.log.len().is_multiple_of(EVENT) && self.records.len() <= RECORDS && whole(&self.records) && self.received.len() <= LETTERS && self.received.iter().all(|m| m.len() <= 32);
        if good { Ok(()) } else { Err(Refused::new("ipmi-bmc-sim: its log or its records are not whole")) }
    }
    /// Its list of parts is as long as the one that it was made with.
    pub fn has_parts(&self, setup: &Setup) -> bool {
        self.parts.len() == setup.parts.len()
    }
    pub fn ends(&self) -> Option<Ns> {
        self.watchdog.ends
    }
}

/// One while it does something.
pub struct Sim<'a, 'c> {
    pub setup: &'a Setup,
    pub s: &'a mut SimState,
    pub cx: &'a mut Cx<'c>,
    pub does: Vec<Does>,
}

type Done = Result<(), u8>;

impl Sim<'_, '_> {
    /// The answer to a command. `cut` if there was more of it than there is room for.
    pub fn command(&mut self, cmd: &[u8], cut: bool) -> Vec<u8> {
        let at = |n: usize| cmd.get(n).copied().unwrap_or(0);
        let mut out = vec![at(0) | 4, at(1), 0];
        let done = if cmd.len() < 2 {
            Err(wrong::LENGTH)
        } else if cut {
            Err(wrong::TRUNCATED)
        } else if at(0) & 3 != 0 {
            Err(wrong::LUN)
        } else {
            self.run(cmd, &mut out)
        };
        if let Err(why) = done {
            out[2] = why;
        }
        if out.len() > MOST {
            out.truncate(3);
            out[2] = wrong::TOO_MANY;
        }
        out
    }

    fn run(&mut self, cmd: &[u8], out: &mut Vec<u8>) -> Done {
        const CHASSIS: u8 = 0;
        const SENSOR: u8 = 4;
        const APP: u8 = 6;
        const STORAGE: u8 = 0x0a;
        // How long each one is at least.
        let least = match (cmd[0] >> 2, cmd[1]) {
            (CHASSIS, 0 | 1 | 9) => 2,
            (CHASSIS, 2) => 3,
            (SENSOR, 2) => 10,
            (SENSOR, 0x28 | 0x2a) => 4,
            (SENSOR, 0x29 | 0x2b | 0x2d | 0x2f) => 3,
            (SENSOR, 0x2e | 0x30) => 5,
            (APP, 1 | 2 | 3 | 7 | 8 | 0x22 | 0x25 | 0x2f | 0x31 | 0x33 | 0x35) => 2,
            (APP, 6) => 4,
            (APP, 0x24) => 8,
            (APP, 0x2e | 0x30 | 0x34) => 3,
            (STORAGE, 0x20 | 0x22 | 0x40 | 0x42 | 0x48) => 2,
            (STORAGE, 0x10) => 3,
            (STORAGE, 0x11) => 6,
            (STORAGE, 0x12) => 5,
            (STORAGE, 0x23 | 0x27 | 0x43 | 0x47) => 8,
            (STORAGE, 0x24) => 2 + HEAD,
            (STORAGE, 0x44) => 18,
            (STORAGE, 0x49) => 6,
            _ => return Err(wrong::COMMAND),
        };
        if cmd.len() < least {
            return Err(wrong::LENGTH);
        }
        match (cmd[0] >> 2, cmd[1]) {
            (CHASSIS, 0) => out.extend([0, self.setup.address, self.setup.address, self.setup.address, self.setup.address]),
            // Nobody knows what it does when the power comes back, and it is on.
            (CHASSIS, 1) => out.extend([0x61, 0, 0, 0]),
            (CHASSIS, 2) => return self.chassis(cmd[2] & 0xf),
            // Why it started: it is not known.
            (CHASSIS, _) => out.extend([0, 0]),
            (SENSOR, 2) => return self.platform_event(cmd),
            (SENSOR, order) => return self.sensor(order, cmd, out),
            (APP, 1) => {
                let s = self.setup;
                // It has sensors, their records and a log.
                out.extend([s.device, s.revision & 0xf, s.firmware[0] & 0x7f, s.firmware[1], s.version, 7]);
                out.extend(&s.maker.to_le_bytes()[..3]);
                out.extend(s.product.to_le_bytes());
            }
            (APP, 2) => {
                self.enables(enable::LOG);
                self.does.push(Does::Cold);
            }
            (APP, 3) => {}
            (APP, 6) => self.s.power = [cmd[2], cmd[3]],
            (APP, 7) => out.extend(self.s.power),
            (APP, 8) => out.extend(self.setup.uuid.filter(|u| *u != [0; 16]).ok_or(wrong::COMMAND)?),
            (APP, 0x22) => {
                if !self.s.watchdog.set {
                    return Err(wrong::NONE);
                }
                self.watch();
            }
            (APP, 0x24) => return self.set_watchdog(cmd),
            (APP, 0x25) => self.get_watchdog(out),
            (APP, 0x2e) => self.enables(cmd[2]),
            (APP, 0x2f) => out.push(self.s.enables),
            (APP, 0x30) => {
                self.s.flags &= !cmd[2];
                self.say();
            }
            (APP, 0x31) => out.push(self.s.flags),
            (APP, 0x33) => {
                if self.s.received.is_empty() {
                    return Err(wrong::NONE);
                }
                // Of channel 0.
                out.push(0);
                out.extend(self.s.received.remove(0));
                if self.s.received.is_empty() {
                    self.s.flags &= !flag::RECEIVED;
                    self.say();
                }
            }
            (APP, 0x34) => return self.send(cmd),
            (APP, _) => {
                if self.s.flags & flag::EVENT == 0 {
                    return Err(wrong::NONE);
                }
                out.extend(self.s.event);
                self.s.flags &= !flag::EVENT;
                self.say();
            }
            (_, 0x10..=0x12) => return self.parts(cmd, out),
            (_, 0x20) => {
                out.push(0x51);
                out.extend(self.s.next_record.to_le_bytes());
                out.extend(((RECORDS - self.s.records.len()) as u16).to_le_bytes());
                self.area(true, out, 0x22);
            }
            (_, 0x40) => {
                out.push(0x51);
                out.extend(((self.s.log.len() / EVENT) as u16).to_le_bytes());
                out.extend(((LOG - self.s.log.len()) as u16).to_le_bytes());
                self.area(false, out, 2);
            }
            (_, 0x22) => out.extend(self.s.records_is.reservation.to_le_bytes()),
            (_, 0x42) => out.extend(self.s.log_is.reservation.to_le_bytes()),
            (_, 0x23) => return self.record(cmd, out),
            (_, 0x24) => return self.add_record(&cmd[2..], out),
            (_, 0x27) => return self.clear(true, cmd, out),
            (_, 0x47) => return self.clear(false, cmd, out),
            (_, 0x43) => return self.entry(cmd, out),
            (_, 0x44) => {
                let mut event = [0; EVENT];
                event.copy_from_slice(&cmd[2..2 + EVENT]);
                out.extend(self.log(event)?);
            }
            (_, 0x48) => out.extend(self.time()),
            (_, _) => {
                let wanted = u32::from_le_bytes([cmd[2], cmd[3], cmd[4], cmd[5]]);
                self.s.ahead = i64::from(wanted) - self.date();
            }
        }
        Ok(())
    }

    fn say(&mut self) {
        self.does.push(self.s.says());
    }
    fn enables(&mut self, value: u8) {
        self.s.enables = value;
        self.does.push(Does::Interrupts(value & (enable::RECEIVED | enable::EVENT) != 0));
    }
    fn date(&mut self) -> i64 {
        (self.cx.date().0 / Ns::SECOND) as i64
    }
    /// What the clock of the log says.
    fn time(&mut self) -> [u8; 4] {
        (self.date().wrapping_add(self.s.ahead) as u32).to_le_bytes()
    }

    /// Whether the machine can do that, and it is done.
    fn chassis(&mut self, order: u8) -> Done {
        match order {
            0 => self.cx.tell(Tell::PowerOff),
            3 => self.cx.tell(Tell::Restart),
            1 | 2 | 4 | 5 => return Err(wrong::NOT_HERE),
            _ => return Err(wrong::FIELD),
        }
        Ok(())
    }

    /// Of the log and of the records: when something was added and when they were emptied, whether something did not fit, and what can be done with them.
    fn area(&self, records: bool, out: &mut Vec<u8>, can: u8) {
        let a = if records { &self.s.records_is } else { &self.s.log_is };
        out.extend(a.added);
        out.extend(a.cleared);
        out.push(u8::from(a.lost) << 7 | can);
    }
    fn clear(&mut self, records: bool, cmd: &[u8], out: &mut Vec<u8>) -> Done {
        let now = self.time();
        let s = &mut *self.s;
        let (a, bytes) = if records { (&mut s.records_is, &mut s.records) } else { (&mut s.log_is, &mut s.log) };
        if word(cmd, 2) != a.reservation {
            return Err(wrong::RESERVATION);
        }
        if &cmd[4..7] != b"CLR" {
            return Err(wrong::FIELD);
        }
        match cmd[7] {
            0xaa => {
                *bytes = Vec::new().into();
                (a.lost, a.cleared) = (false, now);
                a.changed();
            }
            // Only whether it has ended.
            0 => {}
            _ => return Err(wrong::FIELD),
        }
        out.push(1);
        Ok(())
    }

    fn record(&self, cmd: &[u8], out: &mut Vec<u8>) -> Done {
        let from = usize::from(cmd[6]);
        if from != 0 && word(cmd, 2) != self.s.records_is.reservation {
            return Err(wrong::RESERVATION);
        }
        let (one, next) = find(&self.s.records, word(cmd, 4)).ok_or(wrong::ABSENT)?;
        let left = one.get(from..).ok_or(wrong::RANGE)?;
        out.extend(next.to_le_bytes());
        let many = if cmd[7] == 0xff { left.len() } else { cmd[7].into() };
        if many + out.len() > MOST {
            return Err(wrong::TOO_MANY);
        }
        out.extend(left.get(..many).ok_or(wrong::RANGE)?);
        Ok(())
    }
    fn add_record(&mut self, record: &[u8], out: &mut Vec<u8>) -> Done {
        if record.len() > 255 || length(record) != Some(record.len()) {
            return Err(wrong::FIELD);
        }
        if self.s.records.len() + record.len() > RECORDS {
            self.s.records_is.lost = true;
            return Err(wrong::FIELD);
        }
        let number = self.s.next_record;
        let mut all = self.s.records.to_vec();
        let at = all.len();
        all.extend(record);
        numbered(&mut all[at..], number);
        self.s.records = all.into();
        self.s.next_record = number.wrapping_add(1);
        self.s.records_is.added = self.time();
        self.s.records_is.changed();
        out.extend(number.to_le_bytes());
        Ok(())
    }

    /// Writes one in the log, and gives its number.
    fn log(&mut self, mut event: [u8; EVENT]) -> Result<[u8; 2], u8> {
        let now = self.time();
        // From this kind on they have no date.
        if event[2] < 0xe0 {
            event[3..7].copy_from_slice(&now);
        }
        let s = &mut *self.s;
        if s.log.len() + EVENT > LOG {
            s.log_is.lost = true;
            return Err(wrong::FULL);
        }
        let number = ((s.log.len() / EVENT) as u16).to_le_bytes();
        event[..2].copy_from_slice(&number);
        s.log = [&s.log[..], &event].concat().into();
        s.log_is.added = now;
        s.log_is.changed();
        Ok(number)
    }
    fn entry(&self, cmd: &[u8], out: &mut Vec<u8>) -> Done {
        if cmd[6] != 0 && word(cmd, 2) != self.s.log_is.reservation {
            return Err(wrong::RESERVATION);
        }
        let many = self.s.log.len() / EVENT;
        if many == 0 {
            return Err(wrong::ABSENT);
        }
        let from = usize::from(cmd[6]);
        let to = if cmd[7] == 0xff { EVENT } else { from + usize::from(cmd[7]) };
        let number = match word(cmd, 4) {
            0xffff => many - 1,
            n => n.into(),
        };
        if from >= EVENT || to > EVENT {
            return Err(wrong::FIELD);
        }
        let one = self.s.log.as_chunks::<EVENT>().0.get(number).ok_or(wrong::ABSENT)?;
        let next = if number + 1 == many { 0xffff } else { number as u16 + 1 };
        out.extend(next.to_le_bytes());
        out.extend(one.get(from..to).unwrap_or_default());
        Ok(())
    }

    fn parts(&mut self, cmd: &[u8], out: &mut Vec<u8>) -> Done {
        let part = usize::from(self.setup.part);
        let from = usize::from(cmd[2]) * part;
        if from >= self.s.parts.len() {
            return Err(wrong::FIELD);
        }
        if cmd[1] == 0x10 {
            // It is read by bytes.
            out.extend(self.setup.part.to_le_bytes());
            out.push(0);
            return Ok(());
        }
        let at = usize::from(word(cmd, 3));
        if at + 1 >= part {
            return Err(wrong::FIELD);
        }
        let room = part - at;
        if cmd[1] == 0x11 {
            let many = usize::from(cmd[5]).min(room);
            out.push(many as u8);
            out.extend(self.s.parts.get(from + at..from + at + many).ok_or(wrong::FIELD)?);
            return Ok(());
        }
        let bytes = &cmd[5..];
        let many = bytes.len().min(room);
        let mut all = self.s.parts.to_vec();
        all.get_mut(from + at..from + at + many).ok_or(wrong::FIELD)?.copy_from_slice(&bytes[..many]);
        self.s.parts = all.into();
        out.push(many as u8);
        Ok(())
    }

    /// Something happened to a sensor: it goes to the log, and the guest can read it if it has read the last one.
    fn event(&mut self, number: usize, ended: bool, data: [u8; 3]) {
        let Some(s) = self.s.sensors.get(number) else { return };
        if self.s.enables & enable::KEEP_EVENT == 0 || s.status & sensor::EVENTS == 0 {
            return;
        }
        // An event of the system, in the format of these.
        let event = [0xff, 0xff, 2, 0, 0, 0, 0, self.setup.address, 0, 4, s.kind, number as u8, s.reads | u8::from(ended) << 7, data[0], data[1], data[2]];
        if self.s.enables & enable::LOG != 0 {
            // If it does not fit, that is noted.
            let _ = self.log(event);
        }
        if self.s.flags & flag::EVENT == 0 {
            self.s.event = event;
            self.s.flags |= flag::EVENT;
            self.say();
        }
    }
    fn platform_event(&mut self, cmd: &[u8]) -> Done {
        let mut event = [0; EVENT];
        (event[2], event[7]) = (2, cmd[2]);
        event[9..].copy_from_slice(&cmd[3..10]);
        self.log(event).map(|_| ())
    }
    /// One of the states of the watchdog, that is a sensor, begins.
    fn watchdog_is(&mut self, bit: u8, data: [u8; 3]) {
        let mask = 1 << bit;
        let s = &mut self.s.sensors[WATCHDOG];
        s.states |= mask & s.has;
        if s.happened[0] & mask != 0 {
            return;
        }
        s.happened[0] |= mask & s.can[0];
        if s.on[0] & mask & s.happened[0] != 0 {
            self.event(WATCHDOG, false, data);
        }
    }

    fn sensor(&mut self, order: u8, cmd: &[u8], out: &mut Vec<u8>) -> Done {
        let number = usize::from(cmd[2]);
        let s = self.s.sensors.get_mut(number).filter(|s| s.status & sensor::PRESENT != 0).ok_or(wrong::ABSENT)?;
        let shown = s.status & (sensor::SCANS | sensor::EVENTS);
        // Two numbers of 16 bits, of which the end may be missing.
        let given = |from: usize| [word(cmd, from), word(cmd, from + 2)];
        match order {
            0x28 => {
                match cmd[3] >> 4 & 3 {
                    0 => {}
                    1 => s.on.iter_mut().zip(given(4)).for_each(|(on, v)| *on |= v),
                    2 => s.on.iter_mut().zip(given(4)).for_each(|(on, v)| *on &= !v),
                    _ => return Err(wrong::FIELD),
                }
                s.status = s.status & sensor::PRESENT | cmd[3] & (sensor::SCANS | sensor::EVENTS);
            }
            0x29 => {
                out.push(shown);
                s.on.iter().for_each(|v| out.extend(v.to_le_bytes()));
            }
            0x2a => {
                if cmd[3] & 0x80 == 0 {
                    s.states = 0;
                }
            }
            0x2b => {
                out.extend([s.reading, shown]);
                s.happened.iter().for_each(|v| out.extend(v.to_le_bytes()));
            }
            0x2d => {
                out.extend([s.reading, shown, s.states as u8]);
                if s.reads != 1 {
                    out.push((s.states >> 8) as u8);
                }
            }
            0x2e => (s.kind, s.reads) = (cmd[3], cmd[4] & 0x7f),
            0x2f => out.extend([s.kind, s.reads]),
            _ => return self.set_reading(number, cmd),
        }
        Ok(())
    }
    /// By this the guest itself plays the part of a sensor.
    fn set_reading(&mut self, number: usize, cmd: &[u8]) -> Done {
        let Some(s) = self.s.sensors.get_mut(number) else { return Err(wrong::ABSENT) };
        let mut new = s.clone();
        match cmd[3] & 3 {
            0 => {}
            1 => new.reading = cmd[4],
            _ => return Err(wrong::FIELD),
        }
        // Those that began are at 5, those that ended at 7, and each has two bits of the order. Only the bytes that came count.
        for (n, shift, from) in [(0, 4, 5), (1, 2, 7)] {
            let (value, came) = (word(cmd, from), if cmd.len() > from + 1 { 0xffff } else { 0xff });
            if cmd.len() <= from {
                continue;
            }
            let had = new.happened[n];
            new.happened[n] = match cmd[3] >> shift & 3 {
                0 => had,
                1 => value,
                2 => had | value,
                _ => had & value & came,
            };
        }
        let mut data = [9, 10, 11].map(|n| cmd.get(n).copied().unwrap_or(0));
        let from_here = match cmd[3] >> 6 {
            // The controller would work out what it says of it, and nothing here does.
            0 => false,
            1 => true,
            2 => {
                data[0] &= 0xf0;
                true
            }
            _ => return Err(wrong::FIELD),
        };
        if from_here && cmd.len() < 10 {
            return Err(wrong::FIELD);
        }
        *s = new.clone();
        if from_here && new.reads != 1 {
            let mask = 1 << (data[0] & 0xf);
            for (n, ended) in [(0, false), (1, true)] {
                if new.happened[n] & mask & new.on[n] != 0 {
                    self.event(number, ended, data);
                }
            }
        }
        Ok(())
    }

    /// For another controller: there is only one more, at 0x40, and all that it knows is who it is.
    fn send(&mut self, cmd: &[u8]) -> Done {
        const ME: u8 = 0x20;
        const OTHER: u8 = 0x40;
        if cmd[2] != 0 {
            return Err(wrong::FIELD);
        }
        if cmd.len() < 10 {
            return Err(wrong::LENGTH);
        }
        let m = &cmd[3..];
        if m[0] != OTHER {
            return Err(wrong::NOBODY);
        }
        // It was sent, whatever comes of it: a bad one has no answer.
        let (function, back) = (m[1] >> 2, m[4] & 3);
        if sum(m) != 0 || m[3] != ME || back != 2 {
            return Ok(());
        }
        if self.s.received.len() >= LETTERS {
            return Err(wrong::FULL);
        }
        let head = (function | 1) << 2 | back;
        let mut answer = vec![head, sum(&[head]), m[0], m[4] & !3 | m[1] & 3, m[5], 0];
        if (function, m[5]) == (6, 1) {
            answer.extend([0, 0, 0, 0, 0x51, 0, 0, 0, 0, 0, 0]);
        } else {
            answer[5] = wrong::COMMAND;
        }
        answer.push(sum(&answer));
        self.s.received.push(answer);
        self.s.flags |= flag::RECEIVED;
        self.say();
        Ok(())
    }

    fn set_watchdog(&mut self, cmd: &[u8]) -> Done {
        // Whose it is, what it does at the end, and what before it: nothing, or to say it.
        if !matches!(cmd[2] & 7, 1..=5) || cmd[3] & 7 > 2 || !matches!(cmd[3] >> 4 & 7, 0 | 3) {
            return Err(wrong::FIELD);
        }
        let w = &mut self.s.watchdog;
        w.set = true;
        (w.usage, w.action, w.before) = (cmd[2] & 0xc7, cmd[3] & 0x77, cmd[4]);
        w.expired &= !cmd[5];
        w.tenths = word(cmd, 6);
        const GOES_ON: u8 = 0x40;
        if w.ends.is_some() && w.usage & GOES_ON != 0 {
            self.watch();
        } else {
            w.ends = None;
        }
        Ok(())
    }
    /// It counts from now on.
    fn watch(&mut self) {
        let now = self.cx.now();
        let w = &mut self.s.watchdog;
        if w.action & 7 == 0 {
            w.ends = None;
            return;
        }
        let before = if w.action >> 4 != 0 { u64::from(w.before) * Ns::SECOND } else { 0 };
        w.warned = false;
        w.ends = Some(now.after((u64::from(w.tenths) * TENTH).saturating_sub(before)));
    }
    fn get_watchdog(&mut self, out: &mut Vec<u8>) {
        let now = self.cx.now();
        let w = &self.s.watchdog;
        out.extend([w.usage, w.action, w.before, w.expired]);
        out.extend(w.tenths.to_le_bytes());
        out.extend(w.ends.map_or(0, |at| (at.since(now) + TENTH / 2) / TENTH).to_le_bytes().into_iter().take(2));
    }
    /// Its time has come.
    pub fn due(&mut self) {
        let now = self.cx.now();
        let w = &mut self.s.watchdog;
        let Some(at) = w.ends.filter(|at| *at <= now) else { return };
        if !w.warned && w.action >> 4 == 3 {
            w.warned = true;
            w.ends = Some(at.after(u64::from(w.before) * Ns::SECOND));
            self.s.flags |= flag::WATCHDOG;
            self.say();
            return self.watchdog_is(8, [0xc8, 3 << 4 | 0xf, 0xff]);
        }
        w.ends = None;
        w.expired |= 1 << (w.usage & 7);
        let (action, usage) = (w.action & 7, w.usage & 0xf);
        self.watchdog_is(action, [0xc0 | action, usage, 0xff]);
        match action {
            1 => self.cx.tell(Tell::Restart),
            2 => self.cx.tell(Tell::PowerOff),
            _ => {}
        }
    }
}
