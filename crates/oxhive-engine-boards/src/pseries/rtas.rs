// From: hw/ppc/spapr_rtas.c
// From: hw/ppc/spapr_rtc.c
// From: hw/intc/xics_spapr.c
// Spec: docs/engine-specs/pseries-calls.md, docs/engine-specs/ppc64-first.md, docs/engine-specs/pseries-vio.md
// Public: Linux on Power Architecture Reference, "Run-Time Abstraction Services"
//
// Release 10.0.16 of QEMU.
//
// QEMU PowerPC pSeries Logical Partition (aka sPAPR) hardware System Emulator
//
// Hypercall based emulated RTAS; RTAS Real Time Clock
//
// Copyright (c) 2010-2011 David Gibson, IBM Corporation.
// Copyright 2014 David Gibson, Red Hat.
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
//! The firmware that stays while the guest runs (RTAS), that the machine does by itself. A call has its arguments in the memory of the guest and leaves there its results, all of them words of 32 bits, big end first.
//!
//! **What the guest gives is not believed**: how many words there are is compared with those that the call takes before any of them is looked at, and each place and length with the size of what they are of.
use oxhive_engine_base::{Door, Order, Refused, Sink, Space};
use oxhive_engine_chips::spapr_drc::{self, Act, One, Sort, connector, is};
use oxhive_engine_chips::{spapr, spapr_nvram, spapr_rtc, spapr_tce, spapr_vty, xics};
use oxhive_engine_pci::Bus;
use oxhive_engine_tables::fdt::Node;
use super::calls::{self, TABLE_REGISTERS, Table};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Where the devices that are only reached by calls are, for whoever does the calls.
pub const SPACE: Space = Space(4);
pub const CLOCK: u64 = 0;
pub const NVRAM: u64 = 0x100_0000;
/// The terminals and the rest of the virtual bus, one after another.
pub const VIRTUAL: u64 = 0x200_0000;
/// What the partition has of its own.
pub const PARTITION: u64 = 0x300_0000;
pub const PROCESSORS: u64 = 0x1_0000_0000;
pub const SOURCES: u64 = 0x2_0000_0000;
/// The connectors of the machine, and then those of each bridge, by its index.
pub const CONNECTORS: u64 = 0x3_0000_0000;
pub const CONNECTORS_LEN: u64 = 0x100_0000;
/// The tables of translation of the bridges, by their index.
pub const TABLES: u64 = 0x4_0000_0000;

const WELL: u32 = 0;
const HARDWARE: u32 = -1i32 as u32;
const WRONG: u32 = -3i32 as u32;
const NO_ERRORS: u32 = 1;
const NOT_ALLOWED: u32 = -9002i32 as u32;
const NOT_USABLE: u32 = -9003i32 as u32;
/// Of the parameters of the system.
const WRONG_PARAMETER: u32 = -9999i32 as u32;

const _: () = assert!(NVRAM + spapr_nvram::MOST as u64 <= VIRTUAL);

type Call = fn(&mut Rtas, &Words);

/// All those that there are, in the order of their numbers for the guest, from [`FIRST`] on, and who does each one. The guest is not told of those that nobody does.
const CALLS: &[(&str, Option<Call>)] = &[
    ("display-character", Some(display)),
    ("get-time-of-day", Some(get_time)),
    ("set-time-of-day", Some(set_time)),
    ("power-off", Some(|r, w| power(r, w, 2, spapr::power::OFF))),
    ("system-reboot", Some(|r, w| power(r, w, 0, spapr::power::RESTART))),
    ("query-cpu-stopped-state", None),
    ("start-cpu", None),
    ("stop-self", None),
    ("ibm,get-system-parameter", Some(get_parameter)),
    ("ibm,set-system-parameter", Some(set_parameter)),
    ("ibm,set-xive", Some(set_xive)),
    ("ibm,get-xive", Some(get_xive)),
    ("ibm,int-off", Some(|r, w| turn(r, w, false))),
    ("ibm,int-on", Some(|r, w| turn(r, w, true))),
    ("check-exception", Some(check_exception)),
    ("event-scan", Some(event_scan)),
    ("ibm,set-tce-bypass", Some(bypass)),
    ("quiesce", None),
    ("nvram-fetch", Some(|r, w| nvram(r, w, true))),
    ("nvram-store", Some(|r, w| nvram(r, w, false))),
    ("read-pci-config", Some(|r, w| read_config(r, w, false))),
    ("write-pci-config", Some(|r, w| write_config(r, w, false))),
    ("ibm,read-pci-config", Some(|r, w| read_config(r, w, true))),
    ("ibm,write-pci-config", Some(|r, w| write_config(r, w, true))),
    ("ibm,query-interrupt-source-number", None),
    ("ibm,change-msi", None),
    ("set-indicator", Some(set_indicator)),
    ("set-power-level", Some(|r, w| power_level(r, w, 2))),
    ("get-power-level", Some(|r, w| power_level(r, w, 1))),
    ("get-sensor-state", Some(get_sensor)),
    ("ibm,configure-connector", Some(configure)),
    ("ibm,os-term", Some(os_term)),
    ("ibm,set-eeh-option", None),
    ("ibm,get-config-addr-info2", None),
    ("ibm,read-slot-reset-state2", None),
    ("ibm,set-slot-reset", None),
    ("ibm,configure-pe", None),
    ("ibm,slot-error-detail", None),
    ("ibm,query-pe-dma-window", None),
    ("ibm,create-pe-dma-window", None),
    ("ibm,remove-pe-dma-window", None),
    ("ibm,reset-pe-dma-window", None),
    ("ibm,suspend-me", None),
    ("ibm,nmi-register", None),
    ("ibm,nmi-interlock", None),
];
pub const FIRST: u32 = 0x2000;

/// A bridge of PCI.
#[derive(Clone, Copy, Debug)]
pub struct Bridge {
    /// Its number for the guest.
    pub unit: u64,
    pub bus: Bus,
    pub index: u32,
}

pub struct Rtas {
    pub door: Door,
    pub bridges: Vec<Bridge>,
    /// The first interrupt of each bridge, by its index.
    pub lines: BTreeMap<u32, u32>,
    /// The type of each card, by the number of its connector.
    pub cards: BTreeMap<u32, String>,
    /// Each terminal by its unit, and where it is.
    pub terminals: Vec<(u32, u64)>,
    /// The tables of translation, by the number that the guest gives. Those of the virtual bus have the unit of their device.
    pub tables: BTreeMap<u64, Table>,
    /// In bytes.
    pub nvram: u64,
    /// The numbers of its processors.
    pub servers: Vec<u32>,
    /// The first interrupt, and how many.
    pub sources: (u32, u32),
    /// The number of each connector, in order, and where it is.
    pub connectors: BTreeMap<u32, u64>,
    /// What the guest is told of what is plugged, by its connector.
    pub pieces: BTreeMap<u32, Piece>,
    /// Who is told that something has gone from a connector, for the machine to take it away.
    pub hears: Option<Arc<dyn Sink>>,
    /// And what it has said that it keeps.
    pub kept: Vec<u32>,
    pub about: About,
}

/// What a guest may ask of the whole machine.
#[derive(Clone, Debug, Default)]
pub struct About {
    pub processors: u32,
    pub most: u32,
    /// In bytes.
    pub memory: u64,
    /// Empty if nobody gave it one.
    pub uuid: Vec<u8>,
}

/// A piece of the tree, that a guest asks for step by step.
pub struct Piece {
    steps: Vec<Step>,
    next: usize,
}
enum Step {
    /// Into a node with this name.
    Node(String),
    Property(&'static str, Vec<u8>),
    Back,
}
impl Piece {
    pub fn new(node: &Node) -> Piece {
        fn walk(node: &Node, steps: &mut Vec<Step>) {
            steps.push(Step::Node(node.name().into()));
            steps.extend(node.properties().map(|(name, value)| Step::Property(name, value.to_vec())));
            node.nodes().for_each(|n| walk(n, steps));
            steps.push(Step::Back);
        }
        let mut steps = Vec::new();
        walk(node, &mut steps);
        // The guest is not told of the end of the first node: that is the end of all.
        steps.pop();
        Piece { steps, next: 0 }
    }
}

/// Where the arguments and the results are, and how many.
struct Words {
    args: u64,
    count: u32,
    rets: u64,
    results: u32,
}

impl Rtas {
    /// The names of those that it does, with their numbers.
    pub fn names() -> impl Iterator<Item = (&'static str, u32)> {
        CALLS.iter().zip(FIRST..).filter(|((_, call), _)| call.is_some()).map(|((name, _), n)| (*name, n))
    }
    /// `None` if nobody does it.
    pub fn call(&mut self, name: &str, args: u64, count: u32, rets: u64, results: u32) -> Option<()> {
        let call = CALLS.iter().find(|(n, _)| *n == name)?.1?;
        call(self, &Words { args, count, rets, results });
        Some(())
    }

    fn word(&mut self, w: &Words, n: u32) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, w.args.wrapping_add(4 * u64::from(n)), &mut b);
        u32::from_be_bytes(b)
    }
    fn answer(&mut self, w: &Words, first: u32, value: u32) {
        self.put(w, 0, first);
        self.put(w, 1, value);
    }
    /// A result that the guest left no room for is not written.
    fn put(&mut self, w: &Words, n: u32, value: u32) {
        if n < w.results {
            self.door.write(Space::MEMORY, w.rets.wrapping_add(4 * u64::from(n)), &value.to_be_bytes());
        }
    }
    fn get_wide(&mut self, at: u64) -> u64 {
        let mut b = [0; 8];
        self.door.read(SPACE, at, &mut b);
        u64::from_be_bytes(b)
    }
}

fn display(r: &mut Rtas, w: &Words) {
    let Some(at) = calls::terminal(r, 0) else { return r.put(w, 0, HARDWARE) };
    let letter = r.word(w, 0) as u8;
    r.door.write(SPACE, at + spapr_vty::LETTERS, &[letter]);
    r.put(w, 0, WELL);
}
/// Of a device of the virtual bus, never of a bridge.
fn bypass(r: &mut Rtas, w: &Words) {
    if (w.count, w.results) != (2, 1) {
        return r.put(w, 0, WRONG);
    }
    let [unit, on] = [0, 1].map(|n| r.word(w, n));
    let Some(table) = r.tables.get(&u64::from(unit)).filter(|_| unit >> 31 == 0).copied() else { return r.put(w, 0, WRONG) };
    r.door.write(SPACE, table.at + TABLE_REGISTERS + spapr_tce::register::BYPASS, &on.to_be_bytes());
    r.put(w, 0, WELL);
}

fn get_time(r: &mut Rtas, w: &Words) {
    if (w.count, w.results) != (0, 8) {
        return r.put(w, 0, WRONG);
    }
    let now = r.get_wide(CLOCK + spapr_rtc::DATE);
    r.put(w, 0, WELL);
    for (n, part) in (1..).zip(spapr_rtc::date(now / 1_000_000_000)) {
        r.put(w, n, part);
    }
    r.put(w, 7, (now % 1_000_000_000) as u32);
}
fn set_time(r: &mut Rtas, w: &Words) {
    if (w.count, w.results) != (7, 1) {
        return r.put(w, 0, WRONG);
    }
    let parts = [0, 1, 2, 3, 4, 5].map(|n| r.word(w, n));
    let Some(seconds) = spapr_rtc::seconds(parts) else { return r.put(w, 0, WRONG) };
    r.door.write(SPACE, CLOCK + spapr_rtc::DATE, &(seconds * 1_000_000_000).to_be_bytes());
    let ahead = r.get_wide(CLOCK + spapr_rtc::AHEAD);
    r.door.write(SPACE, PARTITION + spapr::register::AHEAD, &ahead.to_be_bytes());
    r.put(w, 0, WELL);
}

fn nvram(r: &mut Rtas, w: &Words, fetch: bool) {
    if (w.count, w.results) != (3, 2) {
        return r.put(w, 0, WRONG);
    }
    let [from, at, len] = [0, 1, 2].map(|n| u64::from(r.word(w, n)));
    let to_write = fetch;
    if from + len > r.nvram || !r.door.machine().memory().inside(at, len, to_write) {
        return r.put(w, 0, WRONG);
    }
    let mut piece = [0; 256];
    let mut done = 0;
    while done < len {
        let part = &mut piece[..(len - done).min(256) as usize];
        let (guest, own) = ((Space::MEMORY, at + done), (SPACE, NVRAM + from + done));
        let (source, to) = if fetch { (own, guest) } else { (guest, own) };
        r.door.read(source.0, source.1, part);
        r.door.write(to.0, to.1, part);
        done += part.len() as u64;
    }
    r.answer(w, WELL, len as u32);
}

/// Where a register of the configuration of a device is, from the words of a call that begin with its address. `None` if there is nobody, or no such register.
fn config(r: &mut Rtas, w: &Words, by_unit: bool) -> Option<(Space, u64, usize)> {
    let address = r.word(w, 0);
    let bridge = if by_unit {
        let unit = u64::from(r.word(w, 1)) << 32 | u64::from(r.word(w, 2));
        *r.bridges.iter().find(|b| b.unit == unit)?
    } else {
        *r.bridges.first()?
    };
    let len = match r.word(w, if by_unit { 3 } else { 1 }) {
        n @ (1 | 2 | 4) => n,
        _ => return None,
    };
    let register = address & 0xff | address >> 20 & 0xf00;
    if !register.is_multiple_of(len) {
        return None;
    }
    let function = u64::from(address >> 8 & 0xffff) << 12;
    let space = bridge.bus.config();
    let mut get = |at: u64, len: usize| {
        let mut b = [0; 4];
        r.door.read(space, function + at, &mut b[..len]);
        Order::Little.number(&b[..len])
    };
    if matches!(get(0, 2), 0 | 0xffff) {
        return None;
    }
    if register >= 0x100 {
        // Only one of PCI Express has more than 256 bytes: it says so in its list of capabilities, that is no longer than what fits in them.
        let mut at = if get(6, 2) & 0x10 != 0 { get(0x34, 1) & 0xfc } else { 0 };
        let express = (0..48).any(|_| {
            let one = if at < 0x40 { 0 } else { get(at, 2) };
            at = one >> 8 & 0xfc;
            one & 0xff == 0x10
        });
        if !express {
            return None;
        }
    }
    Some((space, function + u64::from(register), len as usize))
}
fn read_config(r: &mut Rtas, w: &Words, by_unit: bool) {
    let count = if by_unit { 4 } else { 2 };
    let place = if (w.count, w.results) == (count, 2) { config(r, w, by_unit) } else { None };
    let Some((space, at, len)) = place else { return r.put(w, 0, HARDWARE) };
    let mut b = [0; 4];
    r.door.read(space, at, &mut b[..len]);
    r.answer(w, WELL, u32::from_le_bytes(b));
}
fn write_config(r: &mut Rtas, w: &Words, by_unit: bool) {
    let count = if by_unit { 5 } else { 3 };
    let place = if (w.count, w.results) == (count, 1) { config(r, w, by_unit) } else { None };
    let Some((space, at, len)) = place else { return r.put(w, 0, HARDWARE) };
    let value = r.word(w, count - 1).to_le_bytes();
    r.door.write(space, at, &value[..len]);
    r.put(w, 0, WELL);
}

/// Where the source of interrupts is whose number is the first argument, if there is one.
fn source(r: &mut Rtas, w: &Words) -> Option<u64> {
    let n = r.word(w, 0).checked_sub(r.sources.0).filter(|n| *n < r.sources.1)?;
    Some(SOURCES + u64::from(n) * xics::source::LEN as u64)
}
/// Who gets a source and how urgent it is, now and when it is open again.
fn route(r: &mut Rtas, at: u64, server: u32, priority: u8, saved: u8) {
    let value = u64::from(server) << 32 | u64::from(priority) << 24 | u64::from(saved) << 16;
    r.door.write(SPACE, at + xics::source::ROUTE, &value.to_be_bytes());
}
fn set_xive(r: &mut Rtas, w: &Words) {
    if (w.count, w.results) != (3, 1) {
        return r.put(w, 0, WRONG);
    }
    let [server, priority] = [1, 2].map(|n| r.word(w, n));
    match (source(r, w), u8::try_from(priority)) {
        (Some(at), Ok(priority)) if r.servers.contains(&server) => {
            route(r, at, server, priority, priority);
            r.put(w, 0, WELL);
        }
        _ => r.put(w, 0, WRONG),
    }
}
fn get_xive(r: &mut Rtas, w: &Words) {
    let at = if (w.count, w.results) == (1, 3) { source(r, w) } else { None };
    let Some(at) = at else { return r.put(w, 0, WRONG) };
    let one = r.get_wide(at);
    r.answer(w, WELL, (one >> 32) as u32);
    r.put(w, 2, (one >> 24) as u32 & 0xff);
}
fn turn(r: &mut Rtas, w: &Words, on: bool) {
    let at = if (w.count, w.results) == (1, 1) { source(r, w) } else { None };
    let Some(at) = at else { return r.put(w, 0, WRONG) };
    let one = r.get_wide(at);
    let (server, priority, saved) = ((one >> 32) as u32, (one >> 24) as u8, (one >> 16) as u8);
    if on {
        route(r, at, server, saved, saved);
    } else {
        route(r, at, server, xics::LEAST, priority);
    }
    r.put(w, 0, WELL);
}

/// Something that the partition does, of its registers.
fn does(r: &mut Rtas, register: u64, value: u32) {
    r.door.write(SPACE, PARTITION + register, &value.to_be_bytes());
}
fn power(r: &mut Rtas, w: &Words, count: u32, what: u32) {
    if (w.count, w.results) != (count, 1) {
        return r.put(w, 0, WRONG);
    }
    does(r, spapr::register::POWER, what);
    r.put(w, 0, WELL);
}
fn os_term(r: &mut Rtas, w: &Words) {
    does(r, spapr::register::POWER, spapr::power::CRASHED);
    r.put(w, 0, WELL);
}

fn check_exception(r: &mut Rtas, w: &Words) {
    if !matches!(w.count, 6 | 7) || w.results != 1 {
        return r.put(w, 0, WRONG);
    }
    let [mask, to, room] = [2, 4, 5].map(|n| r.word(w, n));
    does(r, spapr::register::TAKE, mask);
    let mut log = [0; (spapr::register::END - spapr::register::TAKEN) as usize];
    let mut len = [0; 4];
    r.door.read(SPACE, PARTITION + spapr::register::LEN, &mut len);
    // No more than the guest has room for. In QEMU it is all written.
    let len = (u32::from_be_bytes(len) as usize).min(log.len());
    if len == 0 {
        return r.put(w, 0, NO_ERRORS);
    }
    let log = &mut log[..len.min(room as usize)];
    r.door.read(SPACE, PARTITION + spapr::register::TAKEN, log);
    r.door.write(Space::MEMORY, to.into(), log);
    r.put(w, 0, WELL);
    // If there are more the guest is told again.
    does(r, spapr::register::SCAN, 0);
}
fn event_scan(r: &mut Rtas, w: &Words) {
    if (w.count, w.results) != (4, 1) {
        return r.put(w, 0, WRONG);
    }
    does(r, spapr::register::SCAN, 0);
    r.put(w, 0, NO_ERRORS);
}

/// Of what is plugged, and what it can be told.
mod indicator {
    pub const ISOLATE: u32 = 9001;
    pub const LIGHT: u32 = 9002;
    pub const ALLOCATE: u32 = 9003;
}
impl Rtas {
    pub fn connector(&mut self, number: u32) -> Option<(Sort, u64, One)> {
        let at = *self.connectors.get(&number)?;
        let mut b = [0; 4];
        self.door.read(SPACE, at + connector::HOW as u64, &mut b);
        Some((Sort::of(number)?, at, One::read(u32::from_le_bytes(b))))
    }
    pub fn is_there(&mut self, number: u32) -> bool {
        self.connector(number).is_some_and(|(_, _, one)| one.has())
    }
    /// The guest is told that something was plugged there.
    pub fn plugged(&mut self, number: u32) {
        does(self, spapr::register::PLUGGED, number);
    }
    /// The guest is asked to let it go, once more if it had been. True if it never had it, and it has gone already.
    pub fn ask(&mut self, number: u32) -> Result<bool, Refused> {
        let after = self.act(number, Act::Ask).map_err(|_| Refused::new(format!("there is nothing in the connector {number:#x}")))?;
        if after.has() {
            does(self, spapr::register::ASKED, number);
        }
        Ok(!after.has())
    }
    /// Does it if it can be done. If with that the thing has gone, it is written down.
    pub fn act(&mut self, number: u32, act: Act) -> Result<One, u32> {
        let (sort, at, one) = self.connector(number).ok_or(WRONG)?;
        let after = one.after(sort, act).map_err(i32::cast_unsigned)?;
        self.door.write(SPACE, at + connector::ACT as u64, &[act as u8]);
        if one.has() && !after.has() {
            self.pieces.remove(&number);
            // Whoever hears it looks by itself at what is not there any more.
            if let Some(to) = &self.hears {
                to.message(0, 0, 0);
            }
        } else if one.leaving() && !after.leaving() {
            self.kept.push(number);
        }
        // It begins from the first step for the next one that asks.
        if after.state() != one.state()
            && let Some(p) = self.pieces.get_mut(&number)
        {
            p.next = 0;
        }
        Ok(after)
    }
}
fn set_indicator(r: &mut Rtas, w: &Words) {
    if (w.count, w.results) != (3, 1) {
        return r.put(w, 0, WRONG);
    }
    let [which, number, value] = [0, 1, 2].map(|n| r.word(w, n));
    let act = match (which, value) {
        (indicator::ISOLATE, 0) => Act::Isolate,
        (indicator::ISOLATE, 1) => Act::LetGo,
        (indicator::ALLOCATE, 0) => Act::GiveBack,
        (indicator::ALLOCATE, 1) => Act::Use,
        (indicator::LIGHT, _) => {
            let place = r.connector(number).filter(|(sort, ..)| *sort == Sort::Place && value <= spapr_drc::MOST_LIGHT.into());
            let Some((_, at, _)) = place else { return r.put(w, 0, WRONG) };
            r.door.write(SPACE, at + connector::LIGHT as u64, &[value as u8]);
            return r.put(w, 0, WELL);
        }
        _ => return r.put(w, 0, WRONG),
    };
    let said = r.act(number, act).err().unwrap_or(WELL);
    r.put(w, 0, said);
}
fn get_sensor(r: &mut Rtas, w: &Words) {
    if (w.count, w.results) != (2, 2) {
        return r.put(w, 0, WRONG);
    }
    let [which, number] = [0, 1].map(|n| r.word(w, n));
    match r.connector(number) {
        Some((sort, _, one)) if which == indicator::ALLOCATE => {
            let there = match one.state() {
                is::UNUSABLE if sort != Sort::Place => 2,
                _ => one.has().into(),
            };
            r.answer(w, WELL, there);
        }
        _ => r.put(w, 0, WRONG),
    }
}
/// There is only one domain, that is always on.
fn power_level(r: &mut Rtas, w: &Words, count: u32) {
    if (w.count, w.results) != (count, 2) || r.word(w, 0) != u32::MAX {
        return r.put(w, 0, WRONG);
    }
    r.answer(w, WELL, 100);
}

/// What the area of `ibm,configure-connector` has, in bytes.
mod area {
    pub const LEN: usize = 4096;
    /// The words with the place of the name, the length of a value and its place.
    pub const NAME: u64 = 8;
    pub const VALUE_LEN: u64 = 12;
    pub const VALUE: u64 = 16;
    pub const DATA: usize = 20;
}
fn configure(r: &mut Rtas, w: &Words) {
    if (w.count, w.results) != (2, 1) {
        return r.put(w, 0, WRONG);
    }
    let at = u64::from(r.word(w, 1)) << 32 | u64::from(r.word(w, 0));
    if !r.door.machine().memory().inside(at, area::LEN as u64, true) {
        return r.put(w, 0, WRONG);
    }
    let mut number = [0; 4];
    r.door.read(Space::MEMORY, at, &mut number);
    let number = u32::from_be_bytes(number);
    let Some((_, _, one)) = r.connector(number) else { return r.put(w, 0, WRONG) };
    if matches!(one.state(), is::UNUSABLE | is::USABLE | is::PLACE_ON) {
        return r.put(w, 0, NOT_USABLE);
    }
    let Some(piece) = r.pieces.get_mut(&number) else { return r.put(w, 0, HARDWARE) };
    let step = piece.steps.get(piece.next);
    piece.next = if step.is_some() { piece.next + 1 } else { 0 };
    let words = |all: &[(u64, u32)]| all.iter().map(|(n, v)| (at + n, v.to_be_bytes().to_vec())).collect::<Vec<_>>();
    let text = |name: &str| {
        let mut b: Vec<u8> = name.bytes().take(area::LEN - area::DATA - 1).collect();
        b.push(0);
        b
    };
    let first = area::DATA as u32;
    let (said, writes) = match step {
        Some(Step::Node(name)) => {
            let mut all = words(&[(area::NAME, first)]);
            all.push((at + u64::from(first), text(name)));
            (2, all)
        }
        Some(Step::Property(name, value)) => {
            let mut data = text(name);
            let from = first + data.len() as u32;
            // What there is no room for is left out.
            data.extend(value.iter().take(area::LEN - from as usize));
            let mut all = words(&[(area::NAME, first), (area::VALUE_LEN, value.len() as u32), (area::VALUE, from)]);
            all.push((at + u64::from(first), data));
            (3, all)
        }
        Some(Step::Back) => (4, Vec::new()),
        None => (r.act(number, Act::Ready).err().unwrap_or(WELL), Vec::new()),
    };
    for (to, bytes) in writes {
        r.door.write(Space::MEMORY, to, &bytes);
    }
    r.put(w, 0, said);
}

/// The parameters of the system that there are, by their numbers.
mod parameter {
    pub const PARTITION: u32 = 20;
    pub const DIAGNOSTICS: u32 = 42;
    pub const UUID: u32 = 48;
}
fn get_parameter(r: &mut Rtas, w: &Words) {
    if (w.count, w.results) != (3, 1) {
        return r.put(w, 0, WRONG);
    }
    let [which, to, room] = [0, 1, 2].map(|n| r.word(w, n));
    let value = match which {
        parameter::PARTITION => {
            let a = &r.about;
            format!("MaxEntCap={},DesMem={},DesProcs={},MaxPlatProcs={}\0", a.most, a.memory >> 20, a.processors, a.most).into_bytes()
        }
        // They are off.
        parameter::DIAGNOSTICS => vec![0],
        parameter::UUID => r.about.uuid.clone(),
        _ => return r.put(w, 0, WRONG),
    };
    if room < 2 {
        return r.put(w, 0, WRONG_PARAMETER);
    }
    let mut all = (value.len() as u16).to_be_bytes().to_vec();
    all.extend(value);
    all.truncate(room as usize);
    r.door.write(Space::MEMORY, to.into(), &all);
    r.put(w, 0, WELL);
}
fn set_parameter(r: &mut Rtas, w: &Words) {
    if (w.count, w.results) != (2, 1) {
        return r.put(w, 0, WRONG);
    }
    let known = matches!(r.word(w, 0), parameter::PARTITION | parameter::DIAGNOSTICS | parameter::UUID);
    r.put(w, 0, if known { NOT_ALLOWED } else { WRONG });
}

/// `rtas NAME NARGS ARGS NRET RETS` of qtest.
pub fn order(r: &mut Rtas, words: &[&str]) -> Option<String> {
    let [first, rest @ ..] = words else { return None };
    if *first != "rtas" {
        return None;
    }
    let number = |t: &str| t.strip_prefix("0x").map_or_else(|| t.parse().ok(), |h| u64::from_str_radix(h, 16).ok());
    let wrong = Some("ERR rtas takes a name, how many arguments and where they are, and how many results and where they go".to_string());
    let [name, count, args, results, rets] = rest else { return wrong };
    let (Some(count), Some(args), Some(results), Some(rets)) = (number(count), number(args), number(results), number(rets)) else { return wrong };
    let (Ok(count), Ok(results)) = (u32::try_from(count), u32::try_from(results)) else { return wrong };
    // As the call of the hypervisor would answer.
    let done = if r.call(name, args, count, rets, results).is_some() { 0 } else { -4i64 };
    Some(format!("OK {}", done.cast_unsigned()))
}
