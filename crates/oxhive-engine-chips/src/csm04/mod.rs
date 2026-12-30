// Spec: docs/engine-specs/powernv-spi.md
// Public: Microchip 25CSM04, "4-Mbit SPI Serial EEPROM"
//! A memory of 512 KiB in a serial bus. It is spoken to byte by byte, by whoever has it: [`Memory`] is what it is, and a controller has it in its own state. The device here is only its name for `-device`: the board gives it to its controller.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Csm04>();

pub const LEN: usize = 512 << 10;
/// So many are written in one order: after the last of its page comes the first one.
const PAGE: u32 = 256;
/// What changed goes to its file in pieces of this.
pub const SECTOR: usize = 512;
const WORDS: usize = LEN / SECTOR / 64;

mod order {
    pub const WRITE: u8 = 2;
    pub const READ: u8 = 3;
    pub const LOCK: u8 = 4;
    pub const STATE: u8 = 5;
    pub const UNLOCK: u8 = 6;
}

state! {
    pub struct Memory: "25csm04-memory", version 1 {
        bytes: Buffer,
        selected: bool,
        /// Until it is let go of.
        order: Option<u8>,
        /// How many bytes of the address came.
        got: u8,
        at: u32,
        writable: bool,
        /// The order that is going wrote something.
        wrote: bool,
        /// A bit for each sector that its file does not have yet.
        changed: [u64; WORDS],
    }
}

impl Default for Memory {
    fn default() -> Memory {
        let mut bytes = Buffer::new(LEN);
        if let Some(all) = bytes.piece(0, LEN) {
            all.fill(0xff);
        }
        Memory { bytes, selected: false, order: None, got: 0, at: 0, writable: false, wrote: false, changed: [0; WORDS] }
    }
}

impl Memory {
    pub fn select(&mut self) {
        self.let_go();
        self.selected = true;
    }
    pub fn let_go(&mut self) {
        if self.wrote {
            self.writable = false;
        }
        (self.selected, self.order, self.got, self.at, self.wrote) = (false, None, 0, 0, false);
    }
    /// A byte goes in and another one comes out.
    pub fn exchange(&mut self, byte: u8) -> u8 {
        if !self.selected {
            return 0xff;
        }
        let Some(order) = self.order else {
            self.order = Some(byte);
            match byte {
                order::UNLOCK => self.writable = true,
                order::LOCK => self.writable = false,
                _ => {}
            }
            return 0xff;
        };
        match order {
            order::STATE => u8::from(self.writable) << 1,
            order::READ | order::WRITE if self.got < 3 => {
                self.got += 1;
                self.at = (self.at << 8 | u32::from(byte)) % LEN as u32;
                0xff
            }
            order::READ => {
                let out = self.bytes.as_slice().get(self.at as usize).copied().unwrap_or(0xff);
                self.at = (self.at + 1) % LEN as u32;
                out
            }
            order::WRITE if self.writable => {
                if let Some([to]) = self.bytes.piece(self.at as usize, 1) {
                    *to = byte;
                    self.wrote = true;
                    self.changes(self.at as usize / SECTOR);
                }
                self.at = self.at / PAGE * PAGE + (self.at + 1) % PAGE;
                0xff
            }
            _ => 0xff,
        }
    }

    /// Its file does not have this sector.
    pub fn changes(&mut self, sector: usize) {
        if let Some(word) = self.changed.get_mut(sector / 64) {
            *word |= 1 << (sector % 64);
        }
    }
    /// The next sector for its file, that has it from now on: where, and its bytes.
    pub fn next_change(&mut self) -> Option<(usize, Box<[u8]>)> {
        let n = self.changed.iter().position(|w| *w != 0)?;
        let bit = self.changed[n].trailing_zeros() as usize;
        self.changed[n] &= !(1 << bit);
        let sector = n * 64 + bit;
        Some((sector, self.sector(sector)?))
    }
    pub fn sector(&self, n: usize) -> Option<Box<[u8]>> {
        self.bytes.as_slice().get(n * SECTOR..(n + 1) * SECTOR).map(Into::into)
    }
    /// What its file had there.
    pub fn load(&mut self, at: usize, bytes: &[u8]) {
        if let Some(to) = self.bytes.piece(at, bytes.len()) {
            to.copy_from_slice(bytes);
        }
    }
    pub fn check(&self) -> Result<(), Refused> {
        if self.bytes.as_slice().len() == LEN && self.got <= 3 && self.at < LEN as u32 { Ok(()) } else { Err(Refused::new("that is no state of a memory of 512 KiB")) }
    }
}

state! {
    pub struct Csm04State: "25csm04", version 1 {}
}
pub struct Csm04(Csm04State);

impl Device for Csm04 {
    const NAME: &'static str = "25csm04";
    type Setup = ();
    type State = Csm04State;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "bus", kind: "text", about: "the serial bus where it is, as chip0.spi.2" },
        Opt { name: "cs", kind: "number", about: "by which wire it is selected: only 0" },
        Opt { name: "drive", kind: "text", about: "the drive with what it keeps" },
    ];
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Csm04(Csm04State {}))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut Csm04State {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {}
}
