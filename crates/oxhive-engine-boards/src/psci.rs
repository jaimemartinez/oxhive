// Spec: docs/engine-specs/arm-choices.md
// Public: ARM DEN 0022, Power State Coordination Interface, version 1.1
//! How the processors of ARM ask for each other to be turned on and off, and the machine with them, when no firmware of the guest does it. It keeps nothing: whoever has the processors says how they are.

/// How a processor is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Power {
    On,
    Off,
    /// It has been turned on and has not begun.
    Coming,
}

/// The processors of the machine, by their affinity: the bits of `MPIDR_EL1` without its marks.
pub trait Processors {
    fn power(&self, affinity: u64) -> Option<Power>;
    /// Turns it on, if it is off, at the lower of its levels that asks for this, with the context in its first register. Says how it was: of several that ask at the same time, only one hears that it was off.
    fn start(&self, affinity: u64, at: u64, context: u64) -> Option<Power>;
}

/// What the processor that asked does now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Then {
    /// It goes on, with this in its first register.
    Answer(u64),
    /// It sleeps as with `WFI`, and then goes on with a 0.
    Sleep,
    /// It turns itself off.
    Off,
    /// The whole machine is turned off, or begins again.
    MachineOff,
    Restart,
}

const DONE: i32 = 0;
const NOT_SUPPORTED: i32 = -1;
const INVALID: i32 = -2;
const ALREADY_ON: i32 = -4;
const ON_ITS_WAY: i32 = -5;

/// The version of this, 1.1.
const VERSION: i32 = 1 << 16 | 1;
/// Nobody has to be moved to another processor.
const NOBODY_TO_MOVE: i32 = 2;
/// Its arguments are of 64 bits.
const WIDE: u32 = 1 << 30;
/// The four parts of an affinity.
const AFFINITY: u64 = 0xff_00ff_ffff;

/// The functions, without `WIDE`; and whether they have a form of 64 bits.
mod function {
    pub const VERSION: u32 = 0x8400_0000;
    pub const SUSPEND: u32 = 0x8400_0001;
    pub const OFF: u32 = 0x8400_0002;
    pub const ON: u32 = 0x8400_0003;
    pub const AFFINITY_INFO: u32 = 0x8400_0004;
    pub const MIGRATE_INFO_TYPE: u32 = 0x8400_0006;
    pub const SYSTEM_OFF: u32 = 0x8400_0008;
    pub const SYSTEM_RESET: u32 = 0x8400_0009;
    pub const FEATURES: u32 = 0x8400_000a;
    pub const ALL: [(u32, bool); 9] = [(VERSION, false), (SUSPEND, true), (OFF, false), (ON, true), (AFFINITY_INFO, true), (MIGRATE_INFO_TYPE, false), (SYSTEM_OFF, false), (SYSTEM_RESET, false), (FEATURES, false)];
}

/// One of those that are here, as it is without `WIDE`.
fn known(number: u32, wide: bool) -> Option<u32> {
    let plain = number & !WIDE;
    function::ALL.iter().find(|(f, both)| *f == plain && (number & WIDE == 0 || *both && wide)).map(|f| f.0)
}

/// `registers` are the first four of the one that asks, and `wide` says that it runs instructions of 64 bits.
pub fn call(registers: [u64; 4], wide: bool, all: &dyn Processors) -> Then {
    let number = registers[0] as u32;
    let kept = if wide && number & WIDE != 0 { u64::MAX } else { u32::MAX.into() };
    let [_, one, two, three] = registers.map(|r| r & kept);
    let answer = |n: i32| Then::Answer(if wide { i64::from(n) as u64 } else { u64::from(n as u32) });
    let Some(function) = known(number, wide) else { return answer(NOT_SUPPORTED) };
    match function {
        function::VERSION => answer(VERSION),
        // Only the processor itself, and no group of them, can sleep.
        function::SUSPEND if one >> 24 & 3 != 0 => answer(INVALID),
        function::SUSPEND => Then::Sleep,
        function::OFF => Then::Off,
        // In 32 bits the lowest bit of the address chooses the short instructions.
        function::ON if one & !AFFINITY != 0 || wide && two & 3 != 0 => answer(INVALID),
        function::ON => answer(match all.start(one, two, three) {
            Some(Power::Off) => DONE,
            Some(Power::On) => ALREADY_ON,
            Some(Power::Coming) => ON_ITS_WAY,
            None => INVALID,
        }),
        // A group of them is always on: the one that asks could be in it.
        function::AFFINITY_INFO if two != 0 => answer(DONE),
        function::AFFINITY_INFO => answer(match all.power(one) {
            Some(Power::On) => 0,
            Some(Power::Off) => 1,
            Some(Power::Coming) => 2,
            None => INVALID,
        }),
        function::MIGRATE_INFO_TYPE => answer(NOBODY_TO_MOVE),
        function::SYSTEM_OFF => Then::MachineOff,
        function::SYSTEM_RESET => Then::Restart,
        _ => answer(if known(one as u32, wide).is_some() { DONE } else { NOT_SUPPORTED }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Some3 {
        how: RefCell<BTreeMap<u64, Power>>,
        started: RefCell<Vec<(u64, u64, u64)>>,
    }
    impl Processors for Some3 {
        fn power(&self, affinity: u64) -> Option<Power> {
            self.how.borrow().get(&affinity).copied()
        }
        fn start(&self, affinity: u64, at: u64, context: u64) -> Option<Power> {
            let was = self.power(affinity)?;
            if was == Power::Off {
                self.how.borrow_mut().insert(affinity, Power::Coming);
                self.started.borrow_mut().push((affinity, at, context));
            }
            Some(was)
        }
    }
    fn some() -> Some3 {
        Some3 { how: RefCell::new([(0, Power::On), (1, Power::Off), (0x100, Power::Off)].into()), ..Some3::default() }
    }
    const fn no(n: i64) -> Then {
        Then::Answer(n as u64)
    }

    #[test]
    fn what_a_kernel_asks() {
        let all = some();
        let ask = |a, b, c, d| call([a, b, c, d], true, &all);
        assert_eq!(ask(0x8400_0000, 0, 0, 0), no(0x10001));
        assert_eq!(ask(0x8400_0006, 0, 0, 0), no(2));
        assert_eq!(ask(0xc400_0003, 0x100, 0x4020_0000, u64::MAX), no(0));
        assert_eq!(ask(0xc400_0003, 0x100, 0x4020_0000, 7), no(-5));
        assert_eq!(ask(0xc400_0003, 0, 0x4020_0000, 7), no(-4));
        assert_eq!(*all.started.borrow(), [(0x100, 0x4020_0000, u64::MAX)]);
        assert_eq!([0, 1, 0x100, 2].map(|n| ask(0xc400_0004, n, 0, 0)), [no(0), no(1), no(2), no(-2)]);
        assert_eq!(ask(0xc400_0004, 2, 1, 0), no(0));
        assert_eq!([ask(0xc400_0001, 1 << 16, 0, 0), ask(0x8400_0001, 1 << 24, 0, 0)], [Then::Sleep, no(-2)]);
        assert_eq!([0x8400_0002, 0x8400_0008, 0x8400_0009].map(|f| ask(f, 0, 0, 0)), [Then::Off, Then::MachineOff, Then::Restart]);
        // What is here, and what is not: to move, and another call of 64 bits that does not exist.
        assert_eq!([0xc400_0003, 0x8400_0003, 0x8400_000a, 0x8400_0005, 0xc400_0008, 0x8000_0000].map(|f| ask(0x8400_000a, f, 0, 0)), [no(0), no(0), no(0), no(-1), no(-1), no(-1)]);
        assert_eq!([0x8400_0005, 0xc400_0002, 0, u64::MAX].map(|f| ask(f, 0, 0, 0)), [no(-1); 4]);
    }

    #[test]
    fn what_makes_no_sense_starts_nobody() {
        let all = some();
        for (affinity, at) in [(1, 0x4020_0002), (1 | 1 << 24, 0), (1 | 1 << 40, 0), (1 | 1 << 31, 0), (3, 0)] {
            assert_eq!(call([0xc400_0003, affinity, at, 0], true, &all), no(-2), "{affinity:#x}");
        }
        assert!(all.started.borrow().is_empty());
    }

    #[test]
    fn one_of_32_bits_sees_no_more_than_that() {
        let all = some();
        let high = 0xffff_ffff_0000_0000;
        assert_eq!(call([high | 0x8400_0003, high | 1, high | 0x4020_0001, high | 5], false, &all), Then::Answer(0));
        assert_eq!(*all.started.borrow(), [(1, 0x4020_0001, 5)]);
        assert_eq!(call([0xc400_0003, 1, 0, 0], false, &all), Then::Answer(0xffff_ffff));
        // The number of 32 bits from 64 bits.
        assert_eq!(call([0x8400_0003, 0x100, high | 0x4020_0000, high], true, &all), Then::Answer(0));
        assert_eq!(all.started.borrow()[1], (0x100, 0x4020_0000, 0));
    }
}
