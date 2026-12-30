// From: hw/nvram/fw_cfg.c
// From: include/standard-headers/linux/qemu_fw_cfg.h
//
// Copyright (c) 2008 Gleb Natapov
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
//
// The numbers and the shape of the directory and of the orders of DMA are those of qemu_fw_cfg.h, whose notice is `SPDX-License-Identifier: BSD-3-Clause`.
//! What the firmware reads of its machine: a list of items, some with a name, that it chooses by number and reads letter by letter or all at once by DMA.
//!
//! What the items hold does not change while the machine lives, but for those that the guest may write and those that are made when it asks for them ([`Later`]): only these are in the state. **An engine that goes on with a machine gives it the same items.**
use crate::linux::Source;
use oxhive_engine_base::*;
use std::collections::BTreeMap;
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<FwCfg>();

state! {
    /// What was chosen, how much of it was read, and what the guest wrote.
    pub struct FwCfgState: "fw_cfg", version 2 {
        key: u16,
        offset: u32,
        /// The half of an address that came, while the other one does not.
        order: u64,
        /// The items that can be written, by their numbers.
        written: Vec<Vec<u8>>,
        /// The files that are made when they are first chosen after a reset, without the zeros at their end; empty until then.
        made: Vec<Vec<u8>> => since 2 else Vec::new(),
    }
}

/// The numbers of the items that every machine has, and of those of a kernel.
pub mod key {
    pub const SIGNATURE: u16 = 0;
    pub const ID: u16 = 1;
    pub const UUID: u16 = 2;
    pub const RAM_SIZE: u16 = 3;
    pub const NOGRAPHIC: u16 = 4;
    pub const NB_CPUS: u16 = 5;
    pub const MACHINE_ID: u16 = 6;
    pub const KERNEL_ADDR: u16 = 7;
    pub const KERNEL_SIZE: u16 = 8;
    pub const KERNEL_CMDLINE: u16 = 9;
    pub const INITRD_ADDR: u16 = 0xa;
    pub const INITRD_SIZE: u16 = 0xb;
    pub const BOOT_DEVICE: u16 = 0xc;
    pub const NUMA: u16 = 0xd;
    pub const BOOT_MENU: u16 = 0xe;
    pub const MAX_CPUS: u16 = 0xf;
    pub const KERNEL_ENTRY: u16 = 0x10;
    pub const KERNEL_DATA: u16 = 0x11;
    pub const INITRD_DATA: u16 = 0x12;
    pub const CMDLINE_ADDR: u16 = 0x13;
    pub const CMDLINE_SIZE: u16 = 0x14;
    pub const CMDLINE_DATA: u16 = 0x15;
    pub const SETUP_ADDR: u16 = 0x16;
    pub const SETUP_SIZE: u16 = 0x17;
    pub const SETUP_DATA: u16 = 0x18;
    pub const DIRECTORY: u16 = 0x19;
    pub const FIRST_FILE: u16 = 0x20;
    /// Of this kind of processor: the same number means another thing.
    pub const LOCAL: u16 = 0x8000;
}
/// It chose something that cannot be.
const NOTHING: u16 = 0xffff;
/// Without the two highest bits: of this processor, and one that was for writing and means nothing now.
const NUMBER: u16 = 0x3fff;
const SIGNATURE_OF_DMA: u64 = 0x5145_4d55_2043_4647;
const LETTERS_OF_A_NAME: usize = 56;
/// What an item that can be written may hold: its copy goes in the state.
const MOST_WRITTEN: usize = 4096;

/// The orders of DMA.
mod order {
    pub const FAILED: u32 = 1;
    pub const READ: u32 = 2;
    pub const SKIP: u32 = 4;
    pub const SELECT: u32 = 8;
    pub const WRITE: u32 = 0x10;
}

/// What an item holds.
#[derive(Clone)]
pub enum Item {
    /// Bytes, or a file of which pieces are read when they are asked for.
    Fixed(Arc<dyn Source + Send + Sync>),
    /// The guest can write it. It begins like this, and also when the machine is reset.
    Writable(Vec<u8>),
}

impl Item {
    pub fn bytes(b: impl Into<Vec<u8>>) -> Item {
        Item::Fixed(Arc::new(b.into()))
    }
    fn len(&self) -> Result<u32, Refused> {
        let len = match self {
            Item::Fixed(s) => s.len().map_err(|e| Refused::new(format!("something for the firmware cannot be read: {e}")))?,
            Item::Writable(b) => b.len() as u64,
        };
        u32::try_from(len).ok().filter(|l| *l < u32::MAX).ok_or_else(|| Refused::new("something for the firmware has 4 GiB or more"))
    }
}

/// Files that say how the machine is once its firmware has begun to put it in order. `make` is called with the lock of this device held, and gives one for each name, in that order.
#[derive(Clone)]
pub struct Later {
    /// With the size that each one is said to have: the rest is zeros, and what is over is not given.
    pub files: Vec<(String, u32)>,
    pub make: Arc<dyn Fn() -> Vec<Vec<u8>> + Send + Sync>,
}

#[derive(Clone)]
pub struct Setup {
    /// Without DMA all is read letter by letter.
    pub dma: bool,
    /// In memory and not in ports: eight bytes of what is read, then the number that is chosen, with its highest byte first, and at 16 that of DMA.
    pub in_memory: bool,
    /// How many bytes can be read at once in memory: a single one in the Macs, that have the number that is chosen elsewhere.
    pub width: Size,
    /// How many files there may be. The directory has room for all of them, so the guest sees it.
    pub slots: u16,
    /// By number, those that are not files.
    pub items: BTreeMap<u16, Item>,
    /// By name. That is also their order.
    pub files: BTreeMap<String, Item>,
    pub later: Option<Later>,
}

impl Default for Setup {
    /// What a machine without anything special has. The board adds the rest.
    fn default() -> Self {
        let mut s = Setup { dma: true, in_memory: false, width: Size::Eight, slots: 0x20, items: BTreeMap::new(), files: BTreeMap::new(), later: None };
        s.items.insert(key::UUID, Item::bytes([0; 16]));
        s.number(key::NOGRAPHIC, 0u16.to_le_bytes());
        s.number(key::BOOT_MENU, 0u16.to_le_bytes());
        // It does not try again to start.
        s.files.insert("etc/boot-fail-wait".into(), Item::bytes(u32::MAX.to_le_bytes()));
        s
    }
}

impl Setup {
    pub fn number(&mut self, key: u16, bytes: impl Into<Vec<u8>>) {
        self.items.insert(key, Item::bytes(bytes));
    }
}

struct Held {
    item: Item,
    len: u32,
    /// Which one of `written` it is.
    written: Option<usize>,
    /// Which one of `made` it is.
    made: Option<usize>,
}

pub struct FwCfg {
    dma: bool,
    in_memory: bool,
    width: Size,
    /// By their numbers, with the bit of this processor.
    held: BTreeMap<u16, Held>,
    end: u16,
    later: Option<Later>,
    s: FwCfgState,
}

impl FwCfg {
    fn as_it_began(&self) -> Vec<Vec<u8>> {
        self.held
            .values()
            .filter_map(|h| match &h.item {
                Item::Writable(b) => Some(b.clone()),
                Item::Fixed(_) => None,
            })
            .collect()
    }
    fn chosen(&self) -> Option<&Held> {
        // What it chose may have the bit that means nothing.
        (self.s.key != NOTHING).then(|| self.held.get(&(self.s.key & !0x4000))).flatten()
    }
    fn choose(&mut self, key: u16) {
        self.s.offset = 0;
        self.s.key = if key & NUMBER < self.end { key } else { NOTHING };
        if self.s.made.is_empty()
            && self.chosen().is_some_and(|h| h.made.is_some())
            && let Some(l) = &self.later
        {
            self.s.made = (l.make)();
            self.s.made.resize(l.files.len(), Vec::new());
            for (bytes, (_, len)) in self.s.made.iter_mut().zip(&l.files) {
                let used = bytes.iter().rposition(|b| *b != 0).map_or(0, |n| n + 1);
                bytes.truncate(used.min(*len as usize));
                bytes.shrink_to_fit();
            }
        }
    }
    /// The area where it is chosen, if it is another one.
    fn choice(&self) -> u16 {
        if self.in_memory { 1 + u16::from(self.dma) } else { u16::MAX }
    }
    /// How much is left of what was chosen.
    fn left(&self) -> u32 {
        self.chosen().map_or(0, |h| h.len.saturating_sub(self.s.offset))
    }
    /// The next bytes of what was chosen; `out` is no longer than what is left.
    fn next(&mut self, out: &mut [u8]) -> bool {
        let at = self.s.offset as usize;
        let good = match self.chosen() {
            Some(Held { written: Some(n), .. }) => self.s.written.get(*n).and_then(|w| w.get(at..at + out.len())).map(|from| out.copy_from_slice(from)).is_some(),
            Some(Held { made: Some(n), .. }) => {
                let from = self.s.made.get(*n).and_then(|m| m.get(at..)).unwrap_or_default();
                let n = from.len().min(out.len());
                out[..n].copy_from_slice(&from[..n]);
                out[n..].fill(0);
                true
            }
            Some(Held { item: Item::Fixed(from), .. }) => from.read(at as u64, out).is_ok(),
            _ => false,
        };
        self.s.offset += out.len() as u32;
        good
    }

    /// An order by DMA: how it went, for the guest.
    fn carry_out(&mut self, control: u32, mut len: u64, mut at: u64, memory: &Memory) -> u32 {
        if control & order::SELECT != 0 {
            self.choose((control >> 16) as u16);
        }
        let there = len.min(self.left().into());
        if control & order::READ != 0 {
            let mut piece = vec![0; len.min(64 << 10) as usize];
            while len > 0 {
                let left = u64::from(self.left());
                // After its end there are zeros, for ever.
                let n = len.min(piece.len() as u64).min(if left > 0 { left } else { u64::MAX }) as usize;
                let good = if left > 0 {
                    self.next(&mut piece[..n])
                } else {
                    piece[..n].fill(0);
                    true
                };
                if !good || memory.write(at, &piece[..n]).is_err() {
                    return order::FAILED;
                }
                // An address that goes round ends out of the memory.
                (at, len) = (at.saturating_add(n as u64), len - n as u64);
            }
        } else if control & order::WRITE != 0 {
            if len == 0 {
                return 0;
            }
            let from = self.s.offset as usize;
            let which = self.chosen().and_then(|h| h.written);
            // With any fault it moves on all the same, as far as the end.
            self.s.offset += there as u32;
            let place = which.and_then(|n| self.s.written.get_mut(n)).filter(|_| there == len).and_then(|w| w.get_mut(from..from + len as usize));
            let Some(place) = place else { return order::FAILED };
            let mut bytes = vec![0; place.len()];
            if memory.read(at, &mut bytes).is_err() {
                return order::FAILED;
            }
            place.copy_from_slice(&bytes);
        } else if control & order::SKIP != 0 {
            self.s.offset += there as u32;
        }
        0
    }

    fn by_dma(&mut self, cx: &mut Cx) {
        let at = std::mem::take(&mut self.s.order);
        let memory = cx.memory();
        let mut order = [0; 16];
        let answer = match memory.read(at, &mut order) {
            Ok(()) => {
                let part = |from: usize| u32::from_be_bytes([order[from], order[from + 1], order[from + 2], order[from + 3]]);
                self.carry_out(part(0), part(4).into(), u64::from(part(8)) << 32 | u64::from(part(12)), memory)
            }
            Err(Beyond) => order::FAILED,
        };
        // The guest waits for this number to change. If there is no memory there nobody can tell it.
        let _ = memory.write(at, &answer.to_be_bytes());
    }
}

impl Device for FwCfg {
    const NAME: &'static str = "fw_cfg";
    type Setup = Setup;
    type State = FwCfgState;
    const OPTIONS: &'static [Opt] =
        &[Opt { name: "dma_enabled", kind: "yes", about: "The guest can have it all copied at once" }, Opt { name: "x-file-slots", kind: "number", about: "How many files there may be" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let usual = Setup::default();
        Ok(Setup { dma: options.yes("dma_enabled")?.unwrap_or(usual.dma), slots: options.fitting("x-file-slots")?.unwrap_or(usual.slots), ..usual })
    }

    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.slots < 0x10 {
            return Err(Refused::new("\"file_slots\" must be at least 0x10"));
        }
        let most = NUMBER - key::FIRST_FILE + 1;
        if setup.slots > most {
            return Err(Refused::new(format!("\"file_slots\" must not exceed {most:#x}")));
        }
        let later = setup.later.as_ref().map_or(&[][..], |l| &l.files);
        // In the order of their names, all of them.
        let mut files: BTreeMap<String, (Item, u32, Option<usize>)> = BTreeMap::new();
        for (name, item) in setup.files {
            let len = item.len()?;
            files.insert(name, (item, len, None));
        }
        for (n, (name, len)) in later.iter().enumerate() {
            if files.insert(name.clone(), (Item::bytes(Vec::new()), *len, Some(n))).is_some() {
                return Err(Refused::new(format!("there are two files {name:?} for the firmware")));
            }
        }
        if files.len() > setup.slots.into() {
            return Err(Refused::new(format!("there are {} files for the firmware, and room for {}", files.len(), setup.slots)));
        }
        let end = key::FIRST_FILE + setup.slots;
        let mut all = setup.items;
        all.insert(key::SIGNATURE, Item::bytes(*b"QEMU"));
        all.insert(key::ID, Item::bytes((1 | u32::from(setup.dma) << 1).to_le_bytes()));
        let mut directory = vec![0; 4 + 64 * usize::from(setup.slots)];
        directory[..4].copy_from_slice(&(files.len() as u32).to_be_bytes());
        let mut made = BTreeMap::new();
        for (n, (name, (item, len, which))) in files.into_iter().enumerate() {
            if name.is_empty() || name.len() >= LETTERS_OF_A_NAME || name.contains('\0') {
                return Err(Refused::new(format!("{name:?}: the name of a file for the firmware has from 1 to {} letters", LETTERS_OF_A_NAME - 1)));
            }
            let (to, key) = (4 + 64 * n, key::FIRST_FILE + n as u16);
            directory[to..to + 4].copy_from_slice(&len.to_be_bytes());
            if let Some(which) = which {
                made.insert(key, (len, which));
            }
            directory[to + 4..to + 6].copy_from_slice(&key.to_be_bytes());
            directory[to + 8..to + 8 + name.len()].copy_from_slice(name.as_bytes());
            if all.insert(key, item).is_some() {
                return Err(Refused::new(format!("the item {key:#x} is for files")));
            }
        }
        all.insert(key::DIRECTORY, Item::bytes(directory));
        let (mut held, mut writable) = (BTreeMap::new(), 0);
        for (key, item) in all {
            if key & 0x4000 != 0 || key & NUMBER >= end {
                return Err(Refused::new(format!("there is no item {key:#x} for the firmware")));
            }
            let written = match &item {
                Item::Writable(b) if b.len() > MOST_WRITTEN => return Err(Refused::new(format!("the item {key:#x} is too big to be written"))),
                Item::Writable(_) => {
                    writable += 1;
                    Some(writable - 1)
                }
                Item::Fixed(_) => None,
            };
            let (len, made) = match made.get(&key) {
                Some((len, which)) => (*len, Some(*which)),
                None => (item.len()?, None),
            };
            held.insert(key, Held { len, item, written, made });
        }
        let mut made = FwCfg { dma: setup.dma, in_memory: setup.in_memory, width: setup.width, held, end, later: setup.later, s: FwCfgState { key: 0, offset: 0, order: 0, written: Vec::new(), made: Vec::new() } };
        made.s.written = made.as_it_began();
        Ok(made)
    }
    fn shape(&self) -> Shape {
        // The number is written with two letters, and the item read with one, in any of the two ports.
        let mut areas = vec![if self.in_memory {
            Area::new("fwcfg.data", self.width as u64).accepts(Size::One, self.width).works(Size::One, self.width)
        } else {
            Area::new("fwcfg", 2).accepts(Size::One, Size::Two).works(Size::One, Size::Two)
        }];
        if self.dma {
            areas.push(Area::new("fwcfg.dma", 8).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).order(Order::Big));
        }
        if self.in_memory {
            areas.push(Area::new("fwcfg.ctl", 2).accepts(Size::Two, Size::Two).works(Size::Two, Size::Two).order(Order::Big));
        }
        Shape { areas, ..Shape::default() }
    }
    fn state(&mut self) -> &mut FwCfgState {
        &mut self.s
    }
    fn check(&self, s: &FwCfgState) -> Result<(), Refused> {
        let sizes = self.held.values().filter(|h| h.written.is_some()).map(|h| h.len as usize);
        if !sizes.eq(s.written.iter().map(Vec::len)) {
            return Err(Refused::new("what the guest wrote for the firmware is not of this machine"));
        }
        let later = self.later.as_ref().map_or(&[][..], |l| &l.files);
        if !s.made.is_empty() && (s.made.len() != later.len() || s.made.iter().zip(later).any(|(m, (_, len))| m.len() > *len as usize)) {
            return Err(Refused::new("the files for the firmware are not of this machine"));
        }
        // It never goes past the end of what was chosen.
        let len = self.held.get(&(s.key & !0x4000)).filter(|_| s.key != NOTHING).map_or(0, |h| h.len);
        if (s.key != NOTHING && s.key & NUMBER >= self.end) || s.offset > len {
            return Err(Refused::new("the firmware chose something that is not there"));
        }
        Ok(())
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.choose(key::SIGNATURE);
        self.s.order = 0;
        self.s.written = self.as_it_began();
        self.s.made = Vec::new();
    }

    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        if place.area == self.choice() {
            return 0;
        }
        if place.area == 1 {
            // Its signature, so that it is known that it is there.
            return SIGNATURE_OF_DMA >> (8 * (8 - place.at - size as u64)) & size.mask();
        }
        if self.in_memory {
            // The first letter goes in the lowest byte. After the end there are zeros.
            let mut letters = [0; 8];
            let n = size.bytes().min(self.left() as usize);
            if !self.next(&mut letters[..n]) {
                letters = [0; 8];
            }
            return u64::from_le_bytes(letters);
        }
        let mut letter = [0];
        if size == Size::One && self.left() > 0 && !self.next(&mut letter) {
            letter = [0];
        }
        letter[0].into()
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        match (place.area, place.at, size) {
            (0, 0, Size::Two) if !self.in_memory => self.choose(value as u16),
            (n, _, _) if n == self.choice() => self.choose(value as u16),
            (1, 0, Size::Four) => self.s.order = value << 32,
            (1, 4, Size::Four) => {
                self.s.order |= value;
                self.by_dma(cx);
            }
            (1, 0, Size::Eight) => {
                self.s.order = value;
                self.by_dma(cx);
            }
            // An item was once written letter by letter. No more.
            _ => {}
        }
    }
}
