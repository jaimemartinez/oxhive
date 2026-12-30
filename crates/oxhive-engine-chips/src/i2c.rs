// Spec: docs/engine-specs/i2c-small.md
//! A bus of I2C with its chips. **It is no device: the controller that has it keeps it in its state**, since who asks for a byte needs it at once.
//!
//! The chips of a bus never change once the machine is made. They are in one list, also those that are behind a multiplexer, each with who is before it: so a state that comes from outside has no depth.
use oxhive_engine_base::state::{Bytes, Value};
use oxhive_engine_base::{Area, Ns, Refused, Size, state};

pub mod ds1338;
pub mod eeprom;
pub mod m41t80;
pub mod mux;
pub mod pca9552;
pub mod pca9554;
pub mod spd;
pub mod tmp105;
pub mod wires;

/// What a chip does. The bus tells apart whom it is for.
pub trait Chip {
    /// It is called, to be read or written, also when it already was: the next bytes are of another round.
    fn called(&mut self, reads: bool);
    /// A byte for it, and whether it takes it.
    fn write(&mut self, byte: u8) -> bool;
    fn read(&mut self) -> u8;
    /// Nobody speaks to it any more.
    fn stop(&mut self) {}
    /// The date, in seconds since 1970. It is said before anything else is.
    fn date(&mut self, _now: i64) {}
    fn reset(&mut self);
    /// Whether this can be, in one that was made as `made`.
    fn check(&self, made: &Self) -> bool;
    /// What is asked for by name from outside, by its number.
    fn get(&self, _n: usize) -> i64 {
        0
    }
    fn set(&mut self, _n: usize, _value: i64) {}
}

macro_rules! chips {
    ($($(#[$m:meta])* $C:ident($t:ty) = $n:literal),* $(,)?) => {
        /// One of the chips that there are. The numbers are those of its bytes in a state, and never change.
        #[derive(Clone, PartialEq, Debug)]
        pub enum Any { $($(#[$m])* $C($t)),* }

        impl Any {
            fn chip(&mut self) -> &mut dyn AnyChip {
                match self { $(Any::$C(c) => c),* }
            }
            fn check(&self, made: &Any) -> bool {
                match (self, made) {
                    $((Any::$C(a), Any::$C(b)) => a.check(b),)*
                    #[allow(unreachable_patterns, reason = "with a single one there would be no other")]
                    _ => false,
                }
            }
            fn get(&self, n: usize) -> i64 {
                match self { $(Any::$C(c) => c.get(n)),* }
            }
        }
        $(impl From<$t> for Any {
            fn from(chip: $t) -> Any {
                Any::$C(chip)
            }
        })*
        impl Value for Any {
            fn kind(out: &mut String) {
                out.push_str("chip of i2c");
            }
            fn put(&self, out: &mut Vec<u8>) {
                match self { $(Any::$C(c) => { out.push($n); c.put(out) }),* }
            }
            fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
                match <u8 as Value>::get(from)? {
                    $($n => Ok(Any::$C(Value::get(from)?)),)*
                    n => Err(Refused::new(format!("there is no chip of I2C with the number {n}"))),
                }
            }
            fn keep(&mut self, kept: &mut Self) {
                match (self, kept) {
                    $((Any::$C(a), Any::$C(b)) => a.keep(b),)*
                    #[allow(unreachable_patterns, reason = "with a single one there would be no other")]
                    (a, b) => b.clone_from(a),
                }
            }
        }
    };
}
/// `Chip` without what needs to know which one it is.
trait AnyChip {
    fn called(&mut self, reads: bool);
    fn write(&mut self, byte: u8) -> bool;
    fn read(&mut self) -> u8;
    fn stop(&mut self);
    fn date(&mut self, now: i64);
    fn reset(&mut self);
    fn set(&mut self, n: usize, value: i64);
}
impl<C: Chip> AnyChip for C {
    fn called(&mut self, reads: bool) {
        Chip::called(self, reads);
    }
    fn write(&mut self, byte: u8) -> bool {
        Chip::write(self, byte)
    }
    fn read(&mut self) -> u8 {
        Chip::read(self)
    }
    fn stop(&mut self) {
        Chip::stop(self);
    }
    fn reset(&mut self) {
        Chip::reset(self);
    }
    fn date(&mut self, now: i64) {
        Chip::date(self, now);
    }
    fn set(&mut self, n: usize, value: i64) {
        Chip::set(self, n, value);
    }
}

chips! {
    Tmp105(tmp105::Tmp105) = 1,
    Eeprom(eeprom::Eeprom) = 2,
    Mux(mux::Mux) = 3,
    Pca9552(pca9552::Pca9552) = 40,
    Pca9554(pca9554::Pca9554) = 41,
    Ds1338(ds1338::Ds1338) = 42,
    M41t80(m41t80::M41t80) = 43,
}

state! {
    /// A chip where it is.
    pub struct On: "i2c-on", version 1 {
        /// Of 7 bits.
        address: u8,
        /// Which one of the list is the multiplexer before it, and by which of its ways it is reached.
        behind: Option<(u16, u8)>,
        chip: Any,
    }
}
state! {
    pub struct Bus: "i2c-bus", version 1 {
        chips: Vec<On>,
        /// Those that are spoken to: one, or all of them.
        called: Vec<u16>,
    }
}

/// How many chips there can be in a bus.
const MOST: usize = 256;
/// The address of all of them.
const ALL: u8 = 0;

impl Default for Bus {
    fn default() -> Self {
        Bus::new()
    }
}

impl Bus {
    pub const fn new() -> Bus {
        Bus { chips: Vec::new(), called: Vec::new() }
    }
    /// Puts a chip, in the bus itself or behind a multiplexer that was put before, and gives its number.
    pub fn chip(&mut self, address: u8, behind: Option<(u16, u8)>, chip: impl Into<Any>) -> Result<u16, Refused> {
        let ways = |n: u16| match self.chips.get(usize::from(n)).map(|c| &c.chip) {
            Some(Any::Mux(m)) => m.ways(),
            _ => 0,
        };
        if behind.is_some_and(|(n, way)| way >= ways(n)) {
            return Err(Refused::new("there is no such way of a multiplexer in this bus"));
        }
        if address == ALL || address > 0x7f || self.chips.len() >= MOST {
            return Err(Refused::new(format!("a chip of I2C cannot be at {address:#x}")));
        }
        if self.chips.iter().any(|c| c.address == address && c.behind == behind) {
            return Err(Refused::new(format!("there are two chips of I2C at {address:#x}")));
        }
        self.chips.push(On { address, behind, chip: chip.into() });
        Ok(self.chips.len() as u16 - 1)
    }
    /// Whether this is the same bus as when it was made, in another moment.
    pub fn check(&self, made: &Bus) -> Result<(), Refused> {
        let same = |(a, b): (&On, &On)| a.address == b.address && a.behind == b.behind && a.chip.check(&b.chip);
        let called = self.called.len() <= self.chips.len() && self.called.iter().all(|n| usize::from(*n) < self.chips.len());
        if self.chips.len() == made.chips.len() && called && self.chips.iter().zip(&made.chips).all(same) { Ok(()) } else { Err(Refused::new("the chips of its bus of I2C are not those of this machine")) }
    }

    /// Whether the multiplexers before it let it be reached.
    fn reached(&self, n: usize) -> bool {
        let mut at = n;
        // Each one is behind another that was put before it, so this ends.
        while let Some((before, way)) = self.chips.get(at).and_then(|c| c.behind) {
            let before = usize::from(before);
            let lets = before < at && matches!(&self.chips[before].chip, Any::Mux(m) if m.lets(way));
            if !lets {
                return false;
            }
            at = before;
        }
        true
    }
    /// A round begins, after another one or not. Whether anybody answers there.
    pub fn start(&mut self, address: u8, reads: bool) -> bool {
        let is = |n: &usize| (address == ALL || self.chips[*n].address == address) && self.reached(*n);
        let now: Vec<u16> = (0..self.chips.len()).filter(is).take(if address == ALL { MOST } else { 1 }).map(|n| n as u16).collect();
        for n in std::mem::replace(&mut self.called, now.clone()) {
            if !now.contains(&n) {
                self.chips[usize::from(n)].chip.chip().stop();
            }
        }
        for n in &now {
            self.chips[usize::from(*n)].chip.chip().called(reads);
        }
        !now.is_empty()
    }
    /// Whether somebody takes it.
    pub fn write(&mut self, byte: u8) -> bool {
        let mut taken = false;
        for n in &self.called {
            taken |= self.chips[usize::from(*n)].chip.chip().write(byte);
        }
        taken
    }
    /// With nobody there, or with all of them, the lines are high.
    pub fn read(&mut self) -> u8 {
        match self.called[..] {
            [n] => self.chips[usize::from(n)].chip.chip().read(),
            _ => 0xff,
        }
    }
    /// Whether somebody is spoken to.
    pub fn busy(&self) -> bool {
        !self.called.is_empty()
    }
    pub fn stop(&mut self) {
        for n in std::mem::take(&mut self.called) {
            self.chips[usize::from(n)].chip.chip().stop();
        }
    }
    /// For the clocks that there are in it: the date, before each access.
    pub fn date(&mut self, now: Ns) {
        self.chips.iter_mut().for_each(|c| c.chip.chip().date((now.0 / Ns::SECOND) as i64));
    }
    pub fn reset(&mut self) {
        self.called.clear();
        self.chips.iter_mut().for_each(|c| c.chip.chip().reset());
    }

    /// The area where what is asked for by name is, for the controller: 256 bytes for each chip, by its number, and in them 8 for each thing.
    pub fn by_name() -> Area {
        Area::new("by-name", (MOST as u64) << 8).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight)
    }
    pub fn get(&self, at: u64) -> u64 {
        self.chips.get((at >> 8) as usize).map_or(0, |c| c.chip.get((at & 0xff) as usize / 8)) as u64
    }
    pub fn set(&mut self, at: u64, value: u64) {
        if let Some(c) = self.chips.get_mut((at >> 8) as usize) {
            c.chip.chip().set((at & 0xff) as usize / 8, value as i64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::state::State;

    fn write(bus: &mut Bus, address: u8, bytes: &[u8]) -> bool {
        let there = bus.start(address, false) && bytes.iter().all(|b| bus.write(*b));
        bus.stop();
        there
    }
    fn read(bus: &mut Bus, address: u8) -> Option<u8> {
        let there = bus.start(address, true).then(|| bus.read());
        bus.stop();
        there
    }

    #[test]
    fn a_multiplexer_opens_its_ways() {
        let mut bus = Bus::new();
        let outer = bus.chip(0x75, None, mux::Mux::new(8)).unwrap();
        for way in [0, 7] {
            let mut memory = eeprom::Eeprom::new(256, 1, true, &[]).unwrap();
            memory.burn(0, &[0xa0 | way]);
            bus.chip(0x50, Some((outer, way)), memory).unwrap();
        }
        let inner = bus.chip(0x77, Some((outer, 7)), mux::Mux::new(4)).unwrap();
        bus.chip(0x48, Some((inner, 3)), tmp105::Tmp105::new()).unwrap();
        assert_eq!((read(&mut bus, 0x50), read(&mut bus, 0x77), read(&mut bus, 0x75)), (None, None, Some(0)));
        for (ways, first) in [(1, Some(0xa0)), (0x80, Some(0xa7)), (0x81, Some(0xa0)), (2, None)] {
            assert!(write(&mut bus, 0x75, &[ways]));
            write(&mut bus, 0x50, &[0]);
            assert_eq!((read(&mut bus, 0x50), read(&mut bus, 0x75)), (first, Some(ways)));
        }
        // More than one byte is nothing.
        write(&mut bus, 0x75, &[0x80, 1]);
        assert_eq!(read(&mut bus, 0x75), Some(2));
        write(&mut bus, 0x75, &[0x80]);
        assert_eq!(read(&mut bus, 0x48), None);
        write(&mut bus, 0x77, &[8]);
        assert_eq!(read(&mut bus, 0x48), Some(0));
        bus.reset();
        assert_eq!((read(&mut bus, 0x75), read(&mut bus, 0x48)), (Some(0), None));
    }

    #[test]
    fn all_are_called_at_once_and_nobody_is_read() {
        let mut bus = Bus::new();
        for address in [0x48, 0x49] {
            bus.chip(address, None, tmp105::Tmp105::new()).unwrap();
        }
        // The configuration of both.
        assert!(write(&mut bus, 0, &[1, 0x60]));
        assert_eq!([0x48, 0x49].map(|a| read(&mut bus, a)), [Some(0x60); 2]);
        assert_eq!(read(&mut bus, 0), Some(0xff));
        assert!(!bus.start(0x4a, true));
        assert_eq!((bus.read(), bus.write(1)), (0xff, false));
    }

    #[test]
    fn what_cannot_be_is_refused() {
        let mut bus = Bus::new();
        bus.chip(0x48, None, tmp105::Tmp105::new()).unwrap();
        for (address, behind) in [(0x48, None), (0, None), (0x80, None), (0x49, Some((0, 0))), (0x49, Some((9, 0)))] {
            assert!(bus.chip(address, behind, tmp105::Tmp105::new()).is_err());
        }
        // A state with others, or in another order.
        let mut other = Bus::new();
        other.chip(0x48, None, mux::Mux::new(8)).unwrap();
        assert!(other.check(&bus).is_err() && Bus::new().check(&bus).is_err() && bus.check(&bus).is_ok());
        let mut lost = bus.clone();
        lost.called.push(1);
        assert!(lost.check(&bus).is_err());
        assert_eq!(Bus::from_bytes(&bus.to_bytes()).unwrap(), bus);
    }
}
