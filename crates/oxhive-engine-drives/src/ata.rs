// From: hw/ide/core.c
// Public: ATA/ATAPI Command Set - 3 (ACS-3), T13/2161-D
//
// Release 10.0.16 of QEMU.
//
// QEMU IDE disk and CD/DVD-ROM Emulator
//
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2006 Openedhand Ltd.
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
//! An ATA disk and an ATAPI CD: their registers and what each command does. It knows nothing of how its bytes travel: [`Drive::command`] says what is to be done ([`Act`]), and the controller, by ports or by AHCI, does it and
//! says when it has ended.
use oxhive_engine_base::{Answer, Opt, Options, Refused, state};

pub mod packet;
mod tables;
#[cfg(test)]
mod tests;

pub const SECTOR: u64 = 512;
pub const CD_SECTOR: u64 = 2048;
/// One of a CD with all that there is around its data.
pub const RAW_SECTOR: u64 = 2352;
/// The most sectors that one command moves.
pub const MOST: u32 = 65536;
/// The most sectors in each block of the commands of several.
pub const MOST_MULTIPLE: u8 = 16;

pub mod status {
    pub const ERROR: u8 = 0x01;
    pub const DATA: u8 = 0x08;
    pub const SEEK: u8 = 0x10;
    pub const READY: u8 = 0x40;
    pub const BUSY: u8 = 0x80;
}
pub const ABORTED: u8 = 0x04;
const GOOD: u8 = status::READY | status::SEEK;
/// What the register of the count says of a packet: it is a command and not data, and it goes to the guest.
pub const IS_COMMAND: u32 = 1;
pub const TO_GUEST: u32 = 2;

const ALWAYS: u8 = 0xa0;
const BY_ADDRESS: u8 = 0x40;
const HEAD: u8 = 0x0f;

/// What a drive is. It never changes.
#[derive(Clone, Debug)]
pub struct Setup {
    pub cd: bool,
    /// Its number, 20 letters at most. The controller gives it one if it has none.
    pub serial: Option<String>,
    pub model: Option<String>,
    pub version: String,
    /// Its name for the whole world, or 0.
    pub wwn: u64,
    /// Cylinders, heads and sectors. Worked out from its size if it is not said.
    pub shape: Option<(u16, u8, u8)>,
    /// 1 for one that does not turn, 0 if it is not told.
    pub rotation: u16,
    /// The guest may give back room.
    pub gives_back: bool,
    /// Its blocks are of 512 << this.
    pub block: u8,
    /// What is written is safe at once, and the guest is told that nothing is kept for later.
    pub writes_through: bool,
    /// How many commands it takes at once; 0 where there is no queue.
    pub queue: u8,
}

/// The shape for which somebody made the partitions of a disk of so many sectors, from its first one: an old system asks for the same one again.
pub fn shape_of(first: &[u8; 512], sectors: u64) -> Option<(u16, u8, u8)> {
    if first[510..] != [0x55, 0xaa] {
        return None;
    }
    // The first one that says something that can be, and only then whether an ATA disk can have so many heads.
    let (cylinders, heads, track) = first[446..510].chunks(16).filter(|p| p[12..] != [0; 4] && p[5] != 0).find_map(|p| {
        let (heads, track) = (u64::from(p[5]) + 1, u64::from(p[6] & 0x3f));
        let cylinders = sectors.checked_div(heads * track).filter(|c| (1..=16383).contains(c))?;
        Some((cylinders as u16, heads, track as u8))
    })?;
    (heads <= 16).then_some((cylinders, heads as u8, track))
}

impl Default for Setup {
    fn default() -> Self {
        Setup { cd: false, serial: None, model: None, version: "2.5+".into(), wwn: 0, shape: None, rotation: 0, gives_back: true, block: 0, writes_through: false, queue: 0 }
    }
}

const fn opt(name: &'static str, kind: &'static str, about: &'static str) -> Opt {
    Opt { name, kind, about }
}
/// What a person can say of `ide-hd`, and of `ide-cd` but for the last four.
pub const OF_A_DRIVE: &[Opt] = &[
    opt("serial", "text", "its number, of which the guest sees 20 letters"),
    opt("model", "text", "its name, of which the guest sees 40 letters"),
    opt("ver", "text", "its version, of which the guest sees 8 letters"),
    opt("wwn", "number", "its number for the whole world"),
    opt("logical_block_size", "number", "only 512"),
    opt("physical_block_size", "number", "what its drive writes at once"),
    opt("min_io_size", "number", "a multiple of 512, that the guest has no way to know of"),
    opt("opt_io_size", "number", "the same"),
    opt("discard_granularity", "number", "512, or 0 if the guest gives no room back"),
    opt("write-cache", "yes", "off if what is written is safe before it is said to be done"),
    opt("cyls", "number", "its cylinders, up to 65535"),
    opt("heads", "number", "its heads, up to 16"),
    opt("secs", "number", "the sectors of each track, up to 255"),
    opt("rotation_rate", "number", "1 if it does not turn"),
];
const NOT_OF_A_CD: usize = 4;
/// Those of one of the two.
pub fn options_of(cd: bool) -> &'static [Opt] {
    if cd { &OF_A_DRIVE[..OF_A_DRIVE.len() - NOT_OF_A_CD] } else { OF_A_DRIVE }
}

/// The option that says the drives of a controller.
pub const OPTIONS: &[Opt] = &[Opt { name: "drives", kind: "text", about: "what there is in each place, as 0:hd/2:cd, and after each one what it is, as 0:hd:serial=A1:wwn=0x5000c50015ea71aa; in a value, %3a, %2f and %25 are : / and %" }];

/// How the marks of [`OPTIONS`] go inside a value. That of the others is the last one to be read, and the first one to be written.
const MARKS: [(&str, &str); 3] = [(":", "%3a"), ("/", "%2f"), ("%", "%25")];

/// The drives that [`OPTIONS`] says, for a controller with so many places.
pub fn setups(options: &Options, places: usize) -> Result<Vec<Option<Setup>>, Refused> {
    let mut all = vec![None; places];
    for one in options.text("drives").unwrap_or("").split('/').filter(|o| !o.is_empty()) {
        let bad = |why: &str| Refused::new(format!("drives={one}: {why}"));
        let mut words = one.split(':');
        let place = words.next().and_then(|n| n.parse::<usize>().ok()).and_then(|n| all.get_mut(n)).ok_or_else(|| bad("it begins with its place, and this controller has not that one"))?;
        if place.is_some() {
            return Err(bad("there is already one there"));
        }
        let cd = match words.next() {
            Some("hd") => false,
            Some("cd") => true,
            _ => return Err(bad("it is hd or cd")),
        };
        let own = Options(words.map(|w| w.split_once('=').map(|(n, v)| (n.into(), MARKS.iter().fold(v.to_string(), |v, (c, code)| v.replace(code, c))))).collect::<Option<_>>().ok_or_else(|| bad("what it is goes as name=value"))?);
        *place = Some(Setup::of(cd, &own)?);
    }
    Ok(all)
}

impl Setup {
    /// From the words of `ide-hd` and `ide-cd`.
    pub fn of(cd: bool, options: &Options) -> Result<Setup, Refused> {
        fn refused<T>(text: String) -> Result<T, Refused> {
            Err(Refused::new(text))
        }
        if let Some((other, _)) = options.0.iter().find(|(n, _)| !options_of(cd).iter().any(|o| o.name == n)) {
            return refused(format!("Property '{}.{other}' not found", if cd { "ide-cd" } else { "ide-hd" }));
        }
        // What does not fit is not seen by the guest.
        let text = |name: &str, most: usize| match options.text(name) {
            Some(t) if !t.is_ascii() => refused(format!("{name}={t}: it has only plain letters")),
            t => Ok(t.map(|t| t[..t.len().min(most)].to_string())),
        };
        let number = |name: &str| match options.number(name) {
            Err(_) => refused(format!("Parameter '{name}' expects integer")),
            n => n,
        };
        let new = Setup::default();
        let says = [("cyls", 65535), ("heads", 16), ("secs", 255)];
        let mut shape = [0; 3];
        if says.iter().any(|(n, _)| options.text(n).is_some()) {
            for ((name, most), here) in says.iter().zip(&mut shape) {
                *here = number(name)?.unwrap_or(0);
                if !(1..=*most).contains(here) {
                    return refused(format!("{name} must be between 1 and {most}"));
                }
            }
        }
        let logical = number("logical_block_size")?.unwrap_or(SECTOR);
        let block = number("physical_block_size")?.unwrap_or(SECTOR);
        for (name, n) in [("logical_block_size", logical), ("physical_block_size", block)] {
            if !n.is_power_of_two() || !(SECTOR..=1 << 21).contains(&n) {
                return refused(format!("parameter {name} must be a power of 2 between 512 and 2097152"));
            }
        }
        if logical > block {
            return refused("logical_block_size > physical_block_size not supported".into());
        }
        if logical != SECTOR {
            // The first thing that the original looks at is what is given back, which is of 512 if nobody says it.
            let room = number("discard_granularity")?.unwrap_or(SECTOR);
            let what = if room.is_multiple_of(logical) { "logical_block_size must be 512 for IDE" } else { "discard_granularity must be a multiple of logical_block_size" };
            return refused(what.into());
        }
        for name in ["min_io_size", "opt_io_size"] {
            if number(name)?.is_some_and(|n| !n.is_multiple_of(SECTOR)) {
                return refused(format!("{name} must be a multiple of logical_block_size"));
            }
        }
        let room = number("discard_granularity")?;
        if !matches!(room, None | Some(0 | SECTOR | 0xffff_ffff)) {
            return refused("discard_granularity must be 512 for ide".into());
        }
        let rotation = match options.fitting("rotation_rate") {
            Err(_) => return refused("Parameter 'rotation_rate' expects uint16_t".into()),
            Ok(n) => n.unwrap_or(0),
        };
        Ok(Setup {
            cd,
            serial: text("serial", 20)?,
            model: text("model", 40)?,
            version: text("ver", 8)?.unwrap_or(new.version),
            wwn: number("wwn")?.unwrap_or(0),
            shape: (shape[0] != 0).then_some((shape[0] as u16, shape[1] as u8, shape[2] as u8)),
            rotation,
            gives_back: room != Some(0),
            block: (block / SECTOR).trailing_zeros() as u8,
            writes_through: options.yes("write-cache")? == Some(false),
            queue: 0,
        })
    }
    /// This one as [`OPTIONS`] says it, with the options that it came from. What was found out later goes with them.
    pub fn said(&self, place: u8, options: &Options) -> String {
        let mut all = options.0.clone();
        let mut add = |name: &str, value: String| {
            if options.text(name).is_none() {
                all.push((name.into(), value));
            }
        };
        if let Some(serial) = &self.serial {
            add("serial", serial.clone());
        }
        if let Some((cylinders, heads, track)) = self.shape {
            add("cyls", cylinders.to_string());
            add("heads", heads.to_string());
            add("secs", track.to_string());
        }
        let mut out = format!("{place}:{}", if self.cd { "cd" } else { "hd" });
        for (name, value) in all {
            let value = MARKS.iter().rev().fold(value, |v, (c, code)| v.replace(c, code));
            out.push_str(&format!(":{name}={value}"));
        }
        out
    }
    fn model(&self) -> &str {
        self.model.as_deref().unwrap_or(if self.cd { "QEMU DVD-ROM" } else { "QEMU HARDDISK" })
    }
    fn serial(&self) -> &str {
        self.serial.as_deref().unwrap_or("QM00001")
    }
}

state! {
    /// What there is in the drive.
    pub struct Medium: "medium", version 1 {
        pub change: u64,
        /// In sectors of 512; 0 if there is none.
        pub sectors: u64,
        pub there: bool,
        pub read_only: bool,
    }
}
state! {
    /// The command of a queue that failed, which the guest may ask for.
    pub struct Failure: "ata-failure", version 1 {
        pub tag: u8,
        pub at: u64,
        pub count: u32,
    }
}
state! {
    /// All that a guest can notice of a drive but the bytes on their way. A register that is written twice has what was written before in the second place.
    pub struct AtaState: "ata", version 1 {
        pub feature: [u8; 2],
        pub error: u8,
        /// Up to 65536 while a command is under way.
        pub count: u32,
        pub count_before: u8,
        pub sector: [u8; 2],
        pub low: [u8; 2],
        pub high: [u8; 2],
        pub select: u8,
        pub status: u8,
        /// The command under way has addresses of 48 bits.
        wide: bool,
        pub multiple: u8,
        /// Those that the guest chose, for addresses by cylinder. 0 until the size is known.
        heads: u8,
        sectors: u8,
        reverts: bool,
        /// Cylinders, heads and sectors, if they are not worked out from the size. It goes with the machine: where it arrives, the table of partitions may be another one than when it began.
        /// Cylinders, and heads and sectors.
        shape: Option<(u16, (u8, u8))>,
        /// Not known until whoever serves it has said it.
        pub medium: Option<Medium>,
        pub keeps_writes: bool,
        /// The way to move data that it was told, as the guest wrote it.
        way: Option<u8>,
        health: bool,
        saves_health: bool,
        /// The kind of each test, the last one at the end.
        tests: Vec<u8>,
        pub failure: Option<Failure>,
        /// Of a CD.
        sense: (u8, u8),
        /// 1: the guest is to see that there was none; 2: that there is another one.
        changed: u8,
        pub open: bool,
        pub locked: bool,
        news: bool,
        wants_out: bool,
    }
}

/// Bytes between the guest and the drive.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Move {
    pub write: bool,
    /// In bytes of the drive.
    pub at: u64,
    /// How many the guest gives or takes. If `raw`, 2352 for each 2048 of the drive.
    pub len: u64,
    /// They are safe before the command ends.
    pub safe: bool,
    /// Not by program.
    pub dma: bool,
    pub raw: bool,
}

/// What is to be done for a command.
#[derive(PartialEq, Debug)]
pub enum Act {
    /// It is over, and the registers say how. If not `tells`, without an interrupt.
    End { tells: bool },
    /// These bytes for the guest, and then `Drive::given`.
    Give(Vec<u8>),
    /// The guest gives 12 bytes, for `Drive::packet`.
    Packet,
    /// And then `Drive::moved`.
    Move(Move),
    /// All that was written before is made safe, and then `Drive::flushed`.
    Flush,
    /// So many sectors come from the guest with what it gives back (`ranges`), and then `Drive::flushed`.
    GiveBack(u32),
}
const END: Act = Act::End { tells: true };

impl AtaState {
    pub fn new(setup: &Setup) -> AtaState {
        let mut s = AtaState {
            feature: [0; 2],
            error: 0,
            count: 0,
            count_before: 0,
            sector: [0; 2],
            low: [0; 2],
            high: [0; 2],
            select: 0,
            status: 0,
            wide: false,
            multiple: 0,
            heads: 0,
            sectors: 0,
            reverts: false,
            shape: setup.shape.map(|(c, h, s)| (c, (h, s))),
            medium: None,
            keeps_writes: !setup.writes_through,
            way: None,
            health: true,
            saves_health: true,
            tests: Vec::new(),
            failure: None,
            sense: (0, 0),
            changed: 0,
            open: false,
            locked: false,
            news: false,
            wants_out: false,
        };
        Drive { setup, s: &mut s }.reset();
        s
    }
    /// 0 without a medium.
    pub fn sectors(&self) -> u64 {
        self.medium.as_ref().map_or(0, |m| m.sectors)
    }
    pub fn check(&self) -> Result<(), Refused> {
        // More than 2^48 has no address in any command.
        let good = self.count <= MOST && self.tests.len() <= 21 && self.sectors() <= 1 << 55 && self.changed <= 2 && self.shape.is_none_or(|(c, (h, s))| c > 0 && h > 0 && s > 0);
        if good { Ok(()) } else { Err(Refused::new("the registers of a drive have what no drive has")) }
    }
    /// The guest writes one of the registers from 1 to 6. Both drives of a cable take it.
    pub fn set(&mut self, register: u8, value: u8) {
        let push = |r: &mut [u8; 2]| *r = [value, r[0]];
        match register {
            1 => push(&mut self.feature),
            2 => {
                self.count_before = self.count as u8;
                self.count = value.into();
            }
            3 => push(&mut self.sector),
            4 => push(&mut self.low),
            5 => push(&mut self.high),
            6 => self.select = value | ALWAYS,
            _ => {}
        }
    }
}

/// A drive while something is asked of it.
pub struct Drive<'a> {
    pub setup: &'a Setup,
    pub s: &'a mut AtaState,
}

impl Drive<'_> {
    /// Its own shape, or one worked out from its size.
    fn shape(&self) -> (u16, u8, u8) {
        self.s.shape.map_or_else(|| ((self.s.sectors() / (16 * 63)).clamp(2, 16383) as u16, 16, 63), |(c, (h, s))| (c, h, s))
    }
    /// The heads and sectors that count now.
    fn now(&self) -> (u8, u8) {
        let (_, h, s) = self.shape();
        (if self.s.heads == 0 { h } else { self.s.heads }, if self.s.sectors == 0 { s } else { self.s.sectors })
    }

    /// Its registers begin again. What there is in it and what it was told of its cache stay.
    pub fn reset(&mut self) {
        let s = &mut *self.s;
        if s.reverts {
            (s.reverts, s.heads, s.sectors) = (false, 0, 0);
        }
        s.multiple = MOST_MULTIPLE;
        (s.feature, s.sector, s.low, s.high) = ([0; 2], [0; 2], [0; 2], [0; 2]);
        (s.error, s.count, s.count_before, s.wide) = (0, 0, 0, false);
        s.select = ALWAYS;
        s.status = GOOD;
        (s.sense, s.changed, s.open, s.locked) = ((0, 0), 0, false, false);
        s.failure = None;
        self.sign();
    }
    /// What it says of itself after a reset by the guest, as if it had been told to look at itself.
    pub fn diagnosed(&mut self) {
        self.s.select = ALWAYS;
        self.sign();
        self.s.error = 1;
        self.s.status = if self.setup.cd { 0 } else { GOOD };
    }
    /// The registers that say which kind it is.
    fn sign(&mut self) {
        let s = &mut *self.s;
        s.select &= !HEAD;
        s.count = 1;
        s.sector[0] = 1;
        (s.low[0], s.high[0]) = if self.setup.cd { (0x14, 0xeb) } else { (0, 0) };
    }
    pub fn signature(&self) -> u32 {
        if self.setup.cd { 0xeb14_0101 } else { 0x0000_0101 }
    }

    /// The answer to what there is in it. True if the guest is to look at once.
    pub fn found(&mut self, answer: &Answer) -> bool {
        let new = match answer {
            Answer::Medium { change, bytes, read_only } => {
                Medium { change: *change, sectors: bytes.unwrap_or(0) / SECTOR, there: bytes.is_some(), read_only: *read_only }
            }
            Answer::OpenPlease { force } => {
                if !self.setup.cd {
                    return false;
                }
                self.s.wants_out = true;
                self.s.locked &= !force;
                return true;
            }
            // Nobody serves it: it is as if there were nothing.
            _ => Medium { change: 0, sectors: 0, there: false, read_only: true },
        };
        let new = Medium { sectors: new.sectors.min(1 << 55), ..new };
        let there = new.there;
        let first = self.s.medium.replace(new).is_none();
        if first || !self.setup.cd {
            return false;
        }
        // The guest is told first that there is none, and then that there is another one: some look only at that.
        (self.s.open, self.s.changed) = (!there, 1);
        (self.s.news, self.s.wants_out) = (true, false);
        true
    }

    pub fn abort(&mut self) {
        self.s.status = status::READY | status::ERROR;
        self.s.error = ABORTED;
    }
    fn aborted(&mut self) -> Act {
        self.abort();
        END
    }

    /// The first sector that the registers say. What makes no sense is beyond the end of any drive.
    fn address(&self) -> u64 {
        let s = &*self.s;
        let low = u64::from(s.high[0]) << 16 | u64::from(s.low[0]) << 8 | u64::from(s.sector[0]);
        if s.select & BY_ADDRESS == 0 {
            let (heads, sectors) = self.now();
            let track = (low >> 8) * u64::from(heads) + u64::from(s.select & HEAD);
            return (track * u64::from(sectors) + u64::from(s.sector[0])).wrapping_sub(1);
        }
        if s.wide {
            low | u64::from(s.sector[1]) << 24 | u64::from(s.low[1]) << 32 | u64::from(s.high[1]) << 40
        } else {
            low | u64::from(s.select & HEAD) << 24
        }
    }
    fn set_address(&mut self, at: u64) {
        let (heads, sectors) = self.now();
        let s = &mut *self.s;
        if s.select & BY_ADDRESS == 0 {
            let (heads, sectors) = (u64::from(heads), u64::from(sectors));
            let cylinder = at / (heads * sectors);
            let rest = at % (heads * sectors);
            (s.low[0], s.high[0]) = (cylinder as u8, (cylinder >> 8) as u8);
            s.select = s.select & !HEAD | (rest / sectors) as u8 & HEAD;
            s.sector[0] = (rest % sectors + 1) as u8;
            return;
        }
        (s.sector[0], s.low[0], s.high[0]) = (at as u8, (at >> 8) as u8, (at >> 16) as u8);
        if s.wide {
            (s.sector[1], s.low[1], s.high[1]) = ((at >> 24) as u8, (at >> 32) as u8, (at >> 40) as u8);
        } else {
            s.select = s.select & !HEAD | (at >> 24) as u8 & HEAD;
        }
    }
    /// How many sectors: none written is the most that there can be.
    fn counted(&mut self, wide: bool) {
        let s = &mut *self.s;
        s.wide = wide;
        let n = s.count & 0xff;
        s.count = match (wide, n | if wide { u32::from(s.count_before) << 8 } else { 0 }) {
            (true, 0) => MOST,
            (false, 0) => 256,
            (_, n) => n,
        };
    }
    /// Whether all of them are in the drive.
    pub fn inside(&self, at: u64, count: u64) -> bool {
        at.checked_add(count).is_some_and(|end| end <= self.s.sectors())
    }

    /// The guest wrote a command and there is none under way. `Act::Move` is of what is in the drive; the guest was already told of the rest.
    pub fn command(&mut self, code: u8) -> Act {
        self.s.status = GOOD;
        self.s.error = 0;
        if self.setup.cd {
            return match code {
                0x08 => {
                    self.reset();
                    self.s.status = 0;
                    Act::End { tells: false }
                }
                // It says which kind it is.
                0x20 | 0xec => {
                    self.sign();
                    self.aborted()
                }
                0x90 => {
                    self.diagnosed();
                    Act::End { tells: false }
                }
                // Those that overlap others it has not.
                0xa0 if self.s.feature[0] & 2 == 0 => {
                    self.s.count = 1;
                    Act::Packet
                }
                0xa1 => Act::Give(self.identify_packet()),
                0xe7 => Act::Flush,
                0xef => self.set_features(),
                _ => self.aborted(),
            };
        }
        match code {
            0x06 if self.s.feature[0] == 1 && self.setup.gives_back => {
                // The guest is told that one sector is the most.
                self.counted(true);
                if self.s.count > 8 { self.aborted() } else { Act::GiveBack(self.s.count) }
            }
            0x10 | 0x70 | 0x94..=0x97 | 0x99 | 0xe0..=0xe3 | 0xe6 => END,
            0x20 | 0x21 | 0x30 | 0x31 | 0x3c => self.sectors(false, code >= 0x30, false),
            0x24 | 0x34 => self.sectors(true, code == 0x34, false),
            0xc8..=0xcb => self.sectors(false, code >= 0xca, true),
            0x25 | 0x35 => self.sectors(true, code == 0x35, true),
            // To be safe before it ends.
            0x3d => {
                let act = self.sectors(true, true, true);
                if let Act::Move(m) = act { Act::Move(Move { safe: true, ..m }) } else { act }
            }
            0x29 | 0x39 | 0xc4 | 0xc5 if self.s.multiple == 0 => self.aborted(),
            0x29 | 0x39 => self.sectors(true, code == 0x39, false),
            0xc4 | 0xc5 => self.sectors(false, code == 0xc5, false),
            0xc6 => {
                let n = self.s.count & 0xff;
                if n > MOST_MULTIPLE.into() || n & n.wrapping_sub(1) != 0 {
                    return self.aborted();
                }
                self.s.multiple = n as u8;
                END
            }
            0x27 | 0xf8 => {
                let Some(last) = self.s.sectors().checked_sub(1) else { return self.aborted() };
                self.counted(code == 0x27);
                let own = (self.s.heads, self.s.sectors);
                (self.s.heads, self.s.sectors) = (0, 0);
                // Those that do not fit in 28 bits are said with the most that does.
                self.set_address(if code == 0x27 || self.s.select & BY_ADDRESS == 0 { last } else { last.min((1 << 28) - 1) });
                (self.s.heads, self.s.sectors) = own;
                END
            }
            0x2f | 0x47 if self.setup.queue > 0 => self.read_log(),
            0x40..=0x42 => {
                self.counted(code == 0x42);
                if !self.inside(self.address(), self.s.count.into()) {
                    return self.aborted();
                }
                END
            }
            0x90 => {
                self.diagnosed();
                END
            }
            0x91 => {
                let n = self.s.count & 0xff;
                if n == 0 {
                    return self.aborted();
                }
                (self.s.heads, self.s.sectors) = ((self.s.select & HEAD) + 1, n as u8);
                END
            }
            0x98 | 0xe5 => {
                self.s.count = 0xff;
                END
            }
            0xb0 => self.health(),
            0xe7 | 0xea => Act::Flush,
            0xec => Act::Give(self.identify()),
            0xef => self.set_features(),
            // Windows 8 does not go on without it.
            0xf5 => {
                self.s.count = 0;
                END
            }
            _ => self.aborted(),
        }
    }
    fn sectors(&mut self, wide: bool, write: bool, dma: bool) -> Act {
        self.counted(wide);
        let (at, count) = (self.address(), u64::from(self.s.count));
        if !self.inside(at, count) || write && self.s.medium.as_ref().is_none_or(|m| m.read_only) {
            return self.aborted();
        }
        Act::Move(Move { write, at: at * SECTOR, len: count * SECTOR, safe: write && !self.s.keeps_writes, dma, raw: false })
    }
    fn set_features(&mut self) -> Act {
        let s = &mut *self.s;
        match s.feature[0] {
            0x02 => s.keeps_writes = true,
            0x82 => {
                s.keeps_writes = false;
                return Act::Flush;
            }
            0xcc => s.reverts = true,
            0x66 => s.reverts = false,
            0xaa | 0x55 | 0x05 | 0x85 | 0x69 | 0x67 | 0x96 | 0x9a | 0x42 | 0xc2 => {}
            0x03 if matches!(s.count as u8 >> 3, 0 | 1 | 2 | 4 | 8) => s.way = Some(s.count as u8),
            _ => return self.aborted(),
        }
        END
    }

    /// So many sectors were moved by the command that is under way. The registers say the next one.
    pub fn moved(&mut self, count: u32) {
        let at = self.address().wrapping_add(count.into());
        self.set_address(at);
        self.s.count = self.s.count.saturating_sub(count);
        self.s.status = GOOD;
    }
    pub fn flushed(&mut self) {
        self.s.status = GOOD;
    }
    /// What the drive had to say was all taken.
    pub fn given(&mut self) {
        self.s.status = GOOD;
    }
    /// The drive below failed.
    pub fn failed(&mut self, _why: &Answer) {
        self.abort();
    }

    /// What the guest gives back, first sector and how many, from the list that it wrote. Those that follow each other are one. `None` if one of them is not in the drive.
    pub fn ranges(&self, list: &[u8]) -> Option<Vec<(u64, u64)>> {
        let mut all: Vec<(u64, u64)> = Vec::new();
        for e in list.as_chunks::<8>().0 {
            let e = u64::from_le_bytes(*e);
            let (at, count) = (e & 0xffff_ffff_ffff, e >> 48);
            if count == 0 {
                continue;
            }
            if !self.inside(at, count) {
                return None;
            }
            match all.last_mut() {
                Some(last) if last.0 + last.1 == at => last.1 += count,
                _ => all.push((at, count)),
            }
        }
        Some(all)
    }
}
