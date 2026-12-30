// From: hw/nvram/mac_nvram.c
//
// Release 10.0.16 of QEMU.
//
// PowerMac NVRAM emulation
//
// Copyright (c) 2005-2007 Fabrice Bellard
// Copyright (c) 2007 Jocelyn Mayer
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
//! The memory of the Macs that stays when they are turned off: the variables of the firmware, and those of Mac OS X.
use crate::spapr_nvram::{self, Contents};
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<MacioNvram>();

const MOST: usize = 1 << 20;
const MOST_SHIFT: u8 = 16;
/// What the first partition has at least.
const VARIABLES: usize = 0xc10;

state! {
    pub struct MacioNvramState: "macio_nvram", version 1 {
        data: Buffer,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// Each byte is at so many bytes of the one before, as a power of two.
    pub shift: u8,
    pub contents: Contents,
}

/// What a new one has: half of it for the firmware, with these variables, and half for Mac OS X, that has nothing there yet.
pub fn partitions(len: usize, variables: &[String]) -> Result<Contents, Refused> {
    let half = len / 2;
    if !len.is_multiple_of(32) || half <= VARIABLES + 16 || half / 16 > 0xffff {
        return Err(Refused::new(format!("there is no nvram of {len} bytes for a Mac")));
    }
    let mut all = spapr_nvram::partitions(half, VARIABLES, variables)?;
    let mut other = vec![0; half];
    other[..16].copy_from_slice(&spapr_nvram::head(0x5a, half, "wwwwwwwwwww"));
    // Which one of the two copies that Mac OS X has is the newest.
    other[20..24].copy_from_slice(&2u32.to_be_bytes());
    let sum = adler(&other[20..]);
    other[16..20].copy_from_slice(&sum.to_be_bytes());
    all.extend(other);
    Ok(Contents(all))
}
/// The sum Adler-32, that begins here with 0 and not with 1.
fn adler(bytes: &[u8]) -> u32 {
    let (a, b) = bytes.iter().fold((0, 0), |(a, b), x| {
        let a = (a + u32::from(*x)) % 65521;
        (a, (a + b) % 65521)
    });
    b << 16 | a
}

pub struct MacioNvram {
    shift: u8,
    s: MacioNvramState,
}

impl Device for MacioNvram {
    const NAME: &'static str = "macio-nvram";
    type Setup = Setup;
    type State = MacioNvramState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "size", kind: "number", about: "how many bytes it has" },
        Opt { name: "it_shift", kind: "number", about: "each byte is at 1 << it_shift bytes of the one before" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let size: usize = options.fitting("size")?.unwrap_or(0);
        if size > MOST {
            return Err(Refused::new(format!("size={size}: it is {MOST} at most")));
        }
        Ok(Setup { shift: options.fitting("it_shift")?.unwrap_or(0), contents: Contents(vec![0; size]) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let Contents(bytes) = setup.contents;
        if !bytes.len().is_power_of_two() || bytes.len() > MOST {
            return Err(Refused::new(format!("size={}: it is a power of two, and {MOST} at most", bytes.len())));
        }
        if setup.shift > MOST_SHIFT {
            return Err(Refused::new(format!("it_shift={}: it is {MOST_SHIFT} at most", setup.shift)));
        }
        let mut data = Buffer::new(bytes.len());
        if let Some(b) = data.piece(0, bytes.len()) {
            b.copy_from_slice(&bytes);
        }
        Ok(MacioNvram { shift: setup.shift, s: MacioNvramState { data } })
    }
    fn shape(&self) -> Shape {
        let area = Area::new("macio-nvram", (self.s.data.as_slice().len() as u64) << self.shift).accepts(Size::One, Size::Four).works(Size::One, Size::One).order(Order::Big);
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut MacioNvramState {
        &mut self.s
    }
    fn check(&self, s: &MacioNvramState) -> Result<(), Refused> {
        if s.data.as_slice().len() != self.s.data.as_slice().len() {
            return Err(Refused::new("it is of an NVRAM of another size"));
        }
        Ok(())
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        self.s.data.as_slice().get((place.at >> self.shift) as usize).map_or(0, |b| (*b).into())
    }
    fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
        if let Some([b]) = self.s.data.piece((place.at >> self.shift) as usize, 1) {
            *b = value as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> super::Setup {
        super::Setup { shift: 1, contents: partitions(0x2000, &["boot-args=-v".to_string()]).unwrap() }
    }

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<MacioNvram>(&setup());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<MacioNvram>(&setup(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_is_not_of_any_size() {
        let make = |o: &[(&str, &str)]| KIND.make(&Options(o.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect()));
        assert!(make(&[("size", "8192"), ("it_shift", "4")]).is_ok());
        for bad in [&[][..], &[("size", "8191")], &[("size", "2097152")], &[("size", "8192"), ("it_shift", "17")]] {
            assert!(make(bad).is_err(), "{bad:?}");
        }
        assert!(partitions(0x1800, &[]).is_err() && partitions(0x2000, &["x".repeat(0x1000)]).is_err());
    }

    #[test]
    fn its_partitions() {
        let Contents(b) = partitions(0x2000, &[]).unwrap();
        // As the original begins.
        assert_eq!(b[..11], *b"\x70\xd9\0\xc1system\0");
        assert_eq!((b[0xc10], &b[0xc12..0xc18]), (0x7f, &b"\0\x3ffree"[..]));
        assert_eq!((b[0x1000], &b[0x1002..0x1010], &b[0x1014..0x1018]), (0x5a, &b"\x01\0wwwwwwwwwww\0"[..], &[0, 0, 0, 2][..]));
        // The 2 is the fourth one, and all that come after it add it once more.
        assert_eq!(b[0x1010..0x1014], (((0x1000 - 23) * 2u32) << 16 | 2).to_be_bytes());
    }

    #[test]
    fn it_stays_after_a_reset() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
        let slot = machine.add("nvram", Made::of::<MacioNvram>(setup()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let mut d = machine.door();
        let mut b = [0; 4];
        d.read(Space::MEMORY, 0x20, &mut b);
        assert_eq!(&b, b"bboo");
        d.write(Space::MEMORY, 0x3ffe, &[0x5a]);
        machine.reset_all(Reset::On);
        d.read(Space::MEMORY, 0x3ffc, &mut b);
        assert_eq!(b, [0, 0, 0x5a, 0x5a]);
    }
}
