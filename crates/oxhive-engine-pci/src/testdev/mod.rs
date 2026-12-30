// Spec: docs/engine-specs/testing-devices.md
// Public: pci-testdev, in the specifications of QEMU
//! A card for the programs that measure an engine: it says at which place to write, and counts the writes.
//!
//! Three trials for memory and three for ports. The second and the third ones are for a kernel that takes the write without waking the engine: here nobody does, and their count stays at 0, as it has to.
use crate::{About, Bar, Cx, Function, Pci, Seat, Wide};
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Pci<Testdev>>();

state! {
    pub struct TestdevState: "pci-testdev", version 1 {
        /// Which of the six trials there is, if any.
        trial: Option<u8>,
        count: u32,
    }
}

/// Of each of its two halves.
const EACH: u8 = 3;
/// Where the program writes: from here on in the memory, and in the ports.
const MEMORY: u32 = 0x800;
const PORTS: u32 = 0x80;
const NAMES: [&str; 6] = ["mmio-no-eventfd", "mmio-wildcard-eventfd", "mmio-datamatch-eventfd", "portio-no-eventfd", "portio-wildcard-eventfd", "portio-datamatch-eventfd"];
const COUNT: usize = 12;
const NAME: usize = 16;

/// Where the program writes in that trial, and what.
fn target(trial: u8) -> (u32, u8) {
    let from = if trial < EACH { MEMORY } else { PORTS };
    (from + u32::from(trial), if trial % EACH == 1 { 0xce } else { 0xfa })
}

pub struct Testdev {
    membar: u64,
    s: TestdevState,
}

const NEW: TestdevState = TestdevState { trial: None, count: 0 };

impl Testdev {
    fn head(&self, trial: u8) -> Vec<u8> {
        let (place, value) = target(trial);
        let mut out = vec![0; NAME];
        // The width of each write is 1.
        (out[0], out[1], out[8]) = (trial, 1, value);
        out[4..8].copy_from_slice(&place.to_le_bytes());
        out[COUNT..NAME].copy_from_slice(&self.s.count.to_le_bytes());
        out.extend(NAMES[usize::from(trial)].bytes());
        out
    }
}

impl Function for Testdev {
    const NAME: &'static str = "pci-testdev";
    /// How much memory it has besides, with nothing behind.
    type Setup = u64;
    type State = TestdevState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "membar", kind: "size", about: "a third region, with nothing behind, of so many bytes" }];
    fn setup(options: &Options) -> Result<u64, Refused> {
        Ok(options.number("membar")?.unwrap_or(0))
    }
    fn new(membar: u64) -> Result<Self, Refused> {
        if membar != 0 && (!membar.is_power_of_two() || membar < 16) {
            return Err(Refused::new(format!("membar={membar}: the size of a region is a power of 2, and 16 bytes at least")));
        }
        Ok(Testdev { membar, s: NEW })
    }
    fn about(&self, _: &Seat) -> About {
        let area = |name, size| Area::new(name, size).works(Size::One, Size::One);
        let mut bars = vec![Bar::new(0, Wide::Memory, area("pci-testdev-mmio", 4096)), Bar::new(1, Wide::Ports, area("pci-testdev-portio", 256))];
        if self.membar != 0 {
            bars.push(Bar { number: 2, wide: Wide::Prefetch64, size: self.membar, parts: Vec::new() });
        }
        About { vendor: 0x1b36, device: 0x0005, class: 0x00_ff_00, bars, ..About::default() }
    }
    fn state(&mut self) -> &mut TestdevState {
        &mut self.s
    }
    fn check(&self, s: &TestdevState) -> Result<(), Refused> {
        if s.trial.is_some_and(|t| t >= 2 * EACH) || s.count != 0 && s.trial.is_none_or(|t| t % EACH != 0) {
            return Err(Refused::new("pci-testdev: there is no such trial"));
        }
        Ok(())
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.s = NEW;
    }

    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let Some(trial) = self.s.trial else { return 0 };
        usize::try_from(place.at).ok().and_then(|at| self.head(trial).get(at).copied()).unwrap_or(0).into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
        let (half, value) = (place.area as u8 * EACH, value as u8);
        if place.at == 0 {
            self.s = TestdevState { trial: (value < EACH).then_some(half + value), count: 0 };
        } else if self.s.trial == Some(half) && (place.at, value) == (target(half).0.into(), target(half).1) {
            self.s.count = self.s.count.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bus, regs, sample::SEAT};

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Pci<Testdev>>(&(SEAT, 0));
        trial::laws::<Pci<Testdev>>(&(SEAT, 1 << 20));
        assert!(Testdev::new(3 << 20).is_err() && Testdev::new(8).is_err());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Pci<Testdev>>(&(SEAT, 0), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn each_trial_says_where_to_write_and_the_first_ones_count() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        machine.window(0, Some(Window { space: Space::MEMORY, at: 0, len: 1 << 32, rank: -1, shows: (Bus::ROOT.memory(), 0), read_only: false, written: None }));
        machine.add("t", KIND.make(&Options(vec![("addr".into(), "3".into())])).unwrap()).unwrap();
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        for (at, value) in [(regs::BARS, 0xe000_0000_u32), (regs::BARS + 4, 0xc000), (regs::COMMAND, 3)] {
            door.write(Bus::ROOT.config(), 3 << 15 | at as u64, &value.to_le_bytes());
        }
        for (half, space, base) in [(0, Space::MEMORY, 0xe000_0000), (3, Space::PORTS, 0xc000)] {
            let head = |door: &mut Door| {
                let mut h = [0; 48];
                h.iter_mut().zip(base..).for_each(|(b, at)| door.read(space, at, std::slice::from_mut(b)));
                h
            };
            assert_eq!(head(&mut door), [0; 48]);
            for n in 0..3_u8 {
                door.write(space, base, &[n]);
                let h = head(&mut door);
                let (place, value) = (u32::from_le_bytes([h[4], h[5], h[6], h[7]]), h[8]);
                assert_eq!((h[0], h[1], place, value), (half + n, 1, if half == 0 { 0x800 } else { 0x80 } + u32::from(half + n), if n == 1 { 0xce } else { 0xfa }));
                let name: Vec<u8> = h[16..].iter().copied().take_while(|b| *b != 0).collect();
                assert_eq!(name, NAMES[usize::from(half + n)].as_bytes());
                for wrote in [value, value ^ 1, value] {
                    door.write(space, base + u64::from(place), &[wrote]);
                }
                // The place of another trial counts for nobody.
                door.write(space, base + u64::from(place) + 1, &[value]);
                assert_eq!(head(&mut door)[12..16], [if n == 0 { 2 } else { 0 }, 0, 0, 0], "trial {}", half + n);
            }
            door.write(space, base, &[3]);
            assert_eq!(head(&mut door), [0; 48]);
        }
    }
}
