// Spec: docs/engine-specs/interrupts.md
// Public: Intel 64 and IA-32 Architectures Software Developer's Manual, volume 3A, chapter "Advanced Programmable Interrupt Controller (APIC)"
//! The local APIC of every processor, for when the kernel does not have them: with translation, and for the tests.
//!
//! They are one device, because an interrupt between processors looks at all of them to know whose it is.
//!
//! What a processor does with its own, number N of them, is an access to one of three areas:
//!
//! - `registers`, N * 4096 + the place in the page 0xFEE00000: what a program does with that page.
//! - `special`, N * 4096 + 8 * (the register - 0x800): `RDMSR` and `WRMSR` from 0x800 to 0x8FF. After them, `BASE` is IA32_APIC_BASE, `TASK` is CR8, and `FAULT` is 1 if the last one of these had to be a #GP; reading it
//!   makes it 0.
//! - `acknowledge`, N: the processor takes the interrupt, and what it reads is the vector.
//!
//! By the line N it is told that there is something to take, and by the line `orders` of that processor come messages: `order` in `at`, and the vector of the start in `data`.
//!
//! **The timer does not drift, and wakes only for an interrupt that would be seen**: masked, or with its last one still waiting, it sleeps.
use oxhive_engine_base::*;
use several::Several;

mod several;
#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Apics>();

state! {
    /// What a guest can notice of them.
    pub struct ApicsState: "apic", version 1 {
        apics: Several<ApicState>,
        /// The two lines that go to all: that of the 8259 and that of the NMI.
        lines: [bool; 2],
    }
}
state! {
    pub struct ApicState: "local apic", version 1 {
        /// IA32_APIC_BASE.
        base: u64,
        id: u8,
        arbitration: u8,
        task: u8,
        spurious: u32,
        logical: u8,
        cluster: u8,
        serving: [u32; 8],
        by_level: [u32; 8],
        asking: [u32; 8],
        /// The I/O APIC sent one whose vector the 8259 has.
        external: bool,
        local: [u32; 6],
        /// The errors that were told, and those that will be when the guest writes there.
        errors: u32,
        new_errors: u32,
        command: u64,
        divider: u32,
        initial: u32,
        begun: Ns,
        next: Option<Ns>,
        waits: bool,
        fault: bool,
    }
}

/// Places after those of the special registers.
pub const BASE: u64 = 0x800;
pub const FAULT: u64 = 0x808;
pub const TASK: u64 = 0x810;
/// What each one has of an area.
const EACH: u64 = 0x1000;
const SPECIAL: u16 = 1;
const ACKNOWLEDGE: u16 = 2;

/// Lines that enter: by the first one come the messages (`cx.signal`).
pub const MESSAGES: u16 = 0;
pub const EXTERNAL: u16 = 1;
pub const NMI: u16 = 2;

/// What a processor is told to do.
pub mod order {
    pub const SMI: u64 = 2;
    pub const NMI: u64 = 4;
    pub const INIT: u64 = 5;
    pub const START: u64 = 6;
}
/// How an interrupt is delivered, besides those orders.
mod delivery {
    pub const FIXED: u32 = 0;
    pub const LOWEST: u32 = 1;
    pub const EXTERNAL: u32 = 7;
}
/// Which of the local ones.
mod local {
    pub const TIMER: usize = 0;
    pub const LINT0: usize = 3;
    pub const ERROR: usize = 5;
    /// What can be written of each one.
    pub const KEPT: [u32; 6] = [0x3_00ff, 0x1_07ff, 0x1_07ff, 0x1_a7ff, 0x1_a7ff, 0x1_00ff];
    pub const MASKED: u32 = 1 << 16;
    pub const PERIODIC: u32 = 1 << 17;
}
/// Bits of IA32_APIC_BASE.
mod base {
    pub const FIRST: u64 = 1 << 8;
    pub const X2: u64 = 1 << 10;
    pub const ON: u64 = 1 << 11;
    pub const PLACE: u64 = 0xfee0_0000;
}
/// Numbers of the registers.
mod reg {
    pub const ID: u8 = 0x02;
    pub const VERSION: u8 = 0x03;
    pub const TASK: u8 = 0x08;
    pub const ARBITRATION: u8 = 0x09;
    pub const PRIORITY: u8 = 0x0a;
    pub const END: u8 = 0x0b;
    pub const LOGICAL: u8 = 0x0d;
    pub const CLUSTER: u8 = 0x0e;
    pub const SPURIOUS: u8 = 0x0f;
    pub const ERRORS: u8 = 0x28;
    pub const COMMAND: u8 = 0x30;
    pub const COMMAND_HIGH: u8 = 0x31;
    pub const LOCAL: u8 = 0x32;
    pub const LOCAL_LAST: u8 = 0x37;
    pub const INITIAL: u8 = 0x38;
    pub const CURRENT: u8 = 0x39;
    pub const DIVIDER: u8 = 0x3e;
    pub const SELF: u8 = 0x3f;
}
mod error {
    pub const SENT_BAD: u32 = 1 << 5;
    pub const RECEIVED_BAD: u32 = 1 << 6;
    pub const NO_REGISTER: u32 = 1 << 7;
}
const SOFTWARE_ON: u32 = 1 << 8;
/// The periodic timer does not go off more often than this.
const LEAST: u64 = 10_000;

pub struct Apics {
    setup: Setup,
    s: ApicsState,
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// The number of each processor, from the lowest.
    pub ids: Vec<u32>,
    pub x2: bool,
    /// Bits 11 to 5 of a message are seven more of its destination.
    pub wide: bool,
    /// Where the 8259 gives its vector.
    pub external: (Space, u64),
}

impl Default for Setup {
    fn default() -> Self {
        Setup { ids: vec![0], x2: true, wide: false, external: (Space(0xfffe), 0) }
    }
}

fn highest(bits: &[u32; 8]) -> Option<u8> {
    let n = bits.iter().rposition(|w| *w != 0)?;
    Some(n as u8 * 32 + 31 - bits[n].leading_zeros() as u8)
}
fn has(bits: &[u32; 8], n: u8) -> bool {
    bits[usize::from(n / 32)] & 1 << (n % 32) != 0
}
fn put(bits: &mut [u32; 8], n: u8, on: bool) {
    let w = &mut bits[usize::from(n / 32)];
    *w = *w & !(1 << (n % 32)) | u32::from(on) << (n % 32);
}

impl ApicState {
    fn new(id: u32, base: u64, waits: bool) -> ApicState {
        ApicState {
            base,
            id: id as u8,
            arbitration: 0,
            task: 0,
            spurious: 0xff,
            logical: 0,
            cluster: 15,
            serving: [0; 8],
            by_level: [0; 8],
            asking: [0; 8],
            external: false,
            local: [local::MASKED; 6],
            errors: 0,
            new_errors: 0,
            command: 0,
            divider: 0,
            initial: 0,
            begun: Ns(0),
            next: None,
            waits,
            fault: false,
        }
    }
    fn is_on(&self) -> bool {
        self.base & base::ON != 0
    }
    fn is_x2(&self) -> bool {
        self.base & base::X2 != 0
    }
    fn is_open(&self) -> bool {
        self.is_on() && self.spurious & SOFTWARE_ON != 0
    }
    fn priority(&self) -> u8 {
        let serving = highest(&self.serving).unwrap_or(0) & 0xf0;
        if self.task >= serving { self.task } else { serving }
    }
    /// The vector that it would give.
    fn ready(&self) -> Option<u8> {
        highest(&self.asking).filter(|v| v >> 4 > self.priority() >> 4)
    }
    /// The 8259 gives its vector.
    fn takes_external(&self, line: bool) -> bool {
        let lint = self.local[local::LINT0];
        self.external || line && (!self.is_on() || lint & local::MASKED == 0 && lint >> 8 & 7 == delivery::EXTERNAL)
    }

    /// Nanoseconds for each count of the timer.
    fn divisor(&self) -> u64 {
        let n = self.divider & 3 | self.divider >> 1 & 4;
        if n == 7 { 1 } else { 2 << n }
    }
    fn is_periodic(&self) -> bool {
        self.local[local::TIMER] & local::PERIODIC != 0
    }
    fn count(&self, now: Ns) -> u32 {
        let (all, gone) = (u64::from(self.initial), now.since(self.begun) / self.divisor());
        if all == 0 {
            0
        } else if self.is_periodic() {
            (all - gone % all) as u32
        } else {
            all.saturating_sub(gone) as u32
        }
    }
    /// When the timer will be noticed next.
    fn aim(&mut self, now: Ns) {
        let timer = self.local[local::TIMER];
        let all = u64::from(self.initial) * self.divisor();
        self.next = None;
        if all == 0 || timer & local::MASKED != 0 || !self.is_open() || has(&self.asking, timer as u8) {
            return;
        }
        let gone = now.since(self.begun);
        self.next = if self.is_periodic() {
            let least = if all < LEAST { gone.saturating_add(LEAST) } else { gone };
            Some(self.begun.after((least / all + 1).saturating_mul(all)))
        } else {
            (gone < all).then(|| self.begun.after(all))
        };
    }
}

impl Apics {
    fn count(&self) -> u16 {
        self.setup.ids.len() as u16
    }
    fn orders(&self, n: usize) -> u16 {
        self.count() + n as u16
    }
    fn ends(&self) -> u16 {
        self.count() * 2
    }
    fn x2_id(&self, n: usize) -> u32 {
        self.setup.ids[n]
    }
    fn tell(&self, n: usize, cx: &mut Cx) {
        let a = self.s.apics.get(n);
        cx.set(n as u16, a.takes_external(self.s.lines[0]) || a.ready().is_some());
    }
    fn aim(&mut self, n: usize, cx: &mut Cx) {
        let now = cx.now();
        let a = self.s.apics.change(n);
        a.aim(now);
        cx.wake(n as u16, a.next);
    }
    /// A timer whose time has come, although nobody has called yet.
    fn catch_up(&mut self, n: usize, cx: &mut Cx) {
        if let Some(at) = self.s.apics.get(n).next
            && at <= cx.now()
        {
            self.expire(n, cx);
        }
    }
    fn expire(&mut self, n: usize, cx: &mut Cx) {
        let vector = self.s.apics.get(n).local[local::TIMER] as u8;
        self.deliver(n, delivery::FIXED, vector, false, cx);
        self.aim(n, cx);
    }

    fn fails(&mut self, n: usize, what: u32, cx: &mut Cx) {
        let a = self.s.apics.change(n);
        let new = a.new_errors & what == 0;
        a.new_errors |= what;
        let entry = a.local[local::ERROR];
        // With a bad vector of its own it would never end.
        if new && entry & local::MASKED == 0 && entry as u8 >= 16 {
            self.deliver(n, delivery::FIXED, entry as u8, false, cx);
        }
    }
    /// Something comes to one of them.
    fn deliver(&mut self, n: usize, how: u32, vector: u8, by_level: bool, cx: &mut Cx) {
        let a = self.s.apics.get(n);
        let order = match how {
            delivery::FIXED | delivery::LOWEST => {
                if !a.is_open() {
                    return;
                }
                if vector < 16 {
                    return self.fails(n, error::RECEIVED_BAD, cx);
                }
                let a = self.s.apics.change(n);
                put(&mut a.asking, vector, true);
                put(&mut a.by_level, vector, by_level);
                return self.tell(n, cx);
            }
            delivery::EXTERNAL => {
                self.s.apics.change(n).external = true;
                return self.tell(n, cx);
            }
            2 => order::SMI,
            4 => order::NMI,
            5 => {
                self.begin(n, true, cx);
                order::INIT
            }
            6 if a.waits => {
                self.s.apics.change(n).waits = false;
                order::START
            }
            _ => return,
        };
        cx.send(self.orders(n), order, vector.into());
    }
    /// One begins again. What it has of the machine stays.
    fn begin(&mut self, n: usize, waits: bool, cx: &mut Cx) {
        let id = self.x2_id(n);
        let a = self.s.apics.change(n);
        *a = ApicState { id: a.id, fault: a.fault, ..ApicState::new(id, a.base, waits) };
        cx.wake(n as u16, None);
        self.tell(n, cx);
    }

    fn is_for(&self, n: usize, to: u32, logical: bool) -> bool {
        let a = self.s.apics.get(n);
        if !a.is_on() {
            return false;
        }
        let id = self.x2_id(n);
        let near = to as u8;
        match (logical, a.is_x2()) {
            _ if to == u32::MAX => true,
            (false, false) => near == 0xff || near == a.id,
            (false, true) => to == id,
            (true, false) if a.cluster == 15 => near & a.logical != 0,
            (true, false) => (near >> 4 == a.logical >> 4 || near >> 4 == 15) && near & a.logical & 15 != 0,
            (true, true) => to >> 16 == id >> 4 && to & 1 << (id & 15) != 0,
        }
    }
    fn send(&mut self, to: u32, logical: bool, how: u32, vector: u8, by_level: bool, cx: &mut Cx) {
        for n in 0..self.s.apics.all().len() {
            if self.is_for(n, to, logical) {
                self.deliver(n, how, vector, by_level, cx);
                if how == delivery::LOWEST {
                    return;
                }
            }
        }
    }
    /// What a processor sends to others.
    fn command(&mut self, from: usize, value: u32, to: u32, cx: &mut Cx) {
        let (vector, how, logical) = (value as u8, value >> 8 & 7, value & 1 << 11 != 0);
        if how == 5 && value & 0xc000 == 0x8000 {
            // The end of an INIT only tells them to agree about who goes first.
            for n in 0..self.s.apics.all().len() {
                let a = self.s.apics.change(n);
                a.arbitration = a.id;
            }
            return;
        }
        if how <= delivery::LOWEST && vector < 16 {
            return self.fails(from, error::SENT_BAD, cx);
        }
        match value >> 18 & 3 {
            0 => self.send(to, logical, how, vector, false, cx),
            1 => self.deliver(from, how, vector, false, cx),
            whom => {
                for n in 0..self.s.apics.all().len() {
                    if (whom == 2 || n != from) && self.s.apics.get(n).is_on() {
                        self.deliver(n, how, vector, false, cx);
                    }
                }
            }
        }
    }

    fn acknowledge(&mut self, n: usize, cx: &mut Cx) -> u8 {
        self.catch_up(n, cx);
        let line = self.s.lines[0];
        let a = self.s.apics.change(n);
        if a.takes_external(line) {
            a.external = false;
            self.tell(n, cx);
            cx.pass(self.setup.external.0, self.setup.external.1);
            return 0;
        }
        // The guest may have changed its priority meanwhile.
        let Some(vector) = a.ready() else { return a.spurious as u8 };
        put(&mut a.asking, vector, false);
        put(&mut a.serving, vector, true);
        self.tell(n, cx);
        if self.s.apics.get(n).local[local::TIMER] as u8 == vector {
            self.aim(n, cx);
        }
        vector
    }
    fn end(&mut self, n: usize, cx: &mut Cx) {
        let a = self.s.apics.change(n);
        let Some(vector) = highest(&a.serving) else { return };
        put(&mut a.serving, vector, false);
        if has(&a.by_level, vector) {
            cx.send(self.ends(), vector.into(), 0);
        }
        self.tell(n, cx);
    }

    /// `None` if there is no such register.
    fn get(&mut self, n: usize, register: u8, cx: &mut Cx) -> Option<u32> {
        if register == reg::CURRENT {
            return Some(self.s.apics.get(n).count(cx.now()));
        }
        if matches!(register, 0x20..0x28) {
            self.catch_up(n, cx);
        }
        let id = self.x2_id(n);
        let a = self.s.apics.get(n);
        let part = usize::from(register & 7);
        Some(match register {
            reg::ID if a.is_x2() => id,
            reg::ID => u32::from(a.id) << 24,
            reg::VERSION => 0x5_0014,
            reg::TASK => a.task.into(),
            reg::ARBITRATION => a.arbitration.into(),
            reg::PRIORITY => a.priority().into(),
            reg::END => 0,
            reg::LOGICAL if a.is_x2() => id >> 4 << 16 | 1 << (id & 15),
            reg::LOGICAL => u32::from(a.logical) << 24,
            reg::CLUSTER => u32::from(a.cluster) << 28 | 0x0fff_ffff,
            reg::SPURIOUS => a.spurious,
            0x10..0x18 => a.serving[part],
            0x18..0x20 => a.by_level[part],
            0x20..0x28 => a.asking[part],
            reg::ERRORS => a.errors,
            reg::COMMAND => a.command as u32,
            reg::COMMAND_HIGH => (a.command >> 32) as u32,
            reg::LOCAL..=reg::LOCAL_LAST => a.local[usize::from(register - reg::LOCAL)],
            reg::INITIAL => a.initial,
            reg::DIVIDER => a.divider,
            _ => return None,
        })
    }
    /// False if there is no such register, or it cannot be written.
    fn set(&mut self, n: usize, register: u8, value: u32, cx: &mut Cx) -> bool {
        self.catch_up(n, cx);
        let now = cx.now();
        let a = self.s.apics.change(n);
        match register {
            reg::ID => a.id = (value >> 24) as u8,
            reg::TASK => {
                a.task = value as u8;
                self.tell(n, cx);
            }
            reg::END => self.end(n, cx),
            reg::LOGICAL => a.logical = (value >> 24) as u8,
            reg::CLUSTER => a.cluster = (value >> 28) as u8,
            reg::SPURIOUS => {
                a.spurious = value & 0x1ff;
                if value & SOFTWARE_ON == 0 {
                    a.local.iter_mut().for_each(|l| *l |= local::MASKED);
                }
                self.tell(n, cx);
                self.aim(n, cx);
            }
            reg::ERRORS => a.errors = std::mem::take(&mut a.new_errors),
            reg::COMMAND => {
                a.command = a.command & !0xffff_ffff | u64::from(value & 0xc_cfff);
                let to = (a.command >> 56) as u32;
                // 0xFF is all of them, whatever each one compares.
                let to = if to == 0xff && value & 1 << 11 == 0 { u32::MAX } else { to };
                self.command(n, value, to, cx);
            }
            reg::COMMAND_HIGH => a.command = a.command & 0xffff_ffff | u64::from(value & 0xff00_0000) << 32,
            reg::LOCAL..=reg::LOCAL_LAST => {
                let which = usize::from(register - reg::LOCAL);
                let masked = if a.spurious & SOFTWARE_ON == 0 { local::MASKED } else { 0 };
                a.local[which] = value & local::KEPT[which] | masked;
                match which {
                    local::TIMER => self.aim(n, cx),
                    local::LINT0 => self.tell(n, cx),
                    _ => {}
                }
            }
            reg::INITIAL => {
                (a.initial, a.begun) = (value, now);
                self.aim(n, cx);
            }
            reg::DIVIDER => {
                a.divider = value & 11;
                self.aim(n, cx);
            }
            _ => return false,
        }
        true
    }

    /// The registers of the processor. `None`: a #GP.
    fn get_special(&mut self, n: usize, at: u64, cx: &mut Cx) -> Option<u64> {
        let a = self.s.apics.get(n);
        match at {
            BASE => return Some(a.base),
            TASK => return Some(u64::from(a.task >> 4)),
            _ => {}
        }
        let register = u8::try_from(at / 8).ok().filter(|_| a.is_x2())?;
        match register {
            reg::COMMAND => Some(a.command),
            reg::ARBITRATION | reg::END | reg::CLUSTER | reg::COMMAND_HIGH => None,
            _ => self.get(n, register, cx).map(u64::from),
        }
    }
    fn set_special(&mut self, n: usize, at: u64, value: u64, cx: &mut Cx) -> Option<()> {
        let a = self.s.apics.get(n);
        match at {
            BASE => return self.set_base(n, value, cx),
            TASK => {
                self.set(n, reg::TASK, (value as u32 & 15) << 4, cx);
                return Some(());
            }
            _ => {}
        }
        let register = u8::try_from(at / 8).ok().filter(|_| a.is_x2())?;
        if register == reg::COMMAND {
            self.s.apics.change(n).command = value & 0xffff_ffff_000c_cfff;
            self.command(n, value as u32, (value >> 32) as u32, cx);
            return Some(());
        }
        let small = u32::try_from(value).ok()?;
        match register {
            reg::SELF if small < 0x100 => self.command(n, small | 1 << 18, 0, cx),
            reg::END | reg::ERRORS if small != 0 => return None,
            reg::ID | reg::LOGICAL | reg::CLUSTER | reg::COMMAND_HIGH => return None,
            _ => return self.set(n, register, small, cx).then_some(()),
        }
        Some(())
    }
    fn set_base(&mut self, n: usize, value: u64, cx: &mut Cx) -> Option<()> {
        self.catch_up(n, cx);
        let a = self.s.apics.get(n);
        let (on, x2) = (value & base::ON != 0, value & base::X2 != 0);
        if x2 && (!self.setup.x2 || !on || !a.is_on()) || on && !x2 && a.is_x2() {
            return None;
        }
        let was_on = a.is_on();
        let a = self.s.apics.change(n);
        // The page does not move, and nobody but the machine says who is the first.
        a.base = a.base & base::FIRST | value & (0xf_ffff_ffff_f000 | base::ON | base::X2);
        if was_on && !on {
            let waits = a.waits;
            self.begin(n, waits, cx);
        }
        self.tell(n, cx);
        Some(())
    }
}

impl Device for Apics {
    const NAME: &'static str = "apic";
    type Setup = Setup;
    type State = ApicsState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "processors", kind: "number", about: "how many, with the numbers from 0 on" },
        Opt { name: "x2apic", kind: "yes", about: "whether they can be in the way of x2APIC" },
        Opt { name: "wide", kind: "yes", about: "a message may have seven more bits of destination" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        let many: u16 = options.fitting("processors")?.unwrap_or(1);
        Ok(Setup {
            ids: (0..u32::from(many)).collect(),
            x2: options.yes("x2apic")?.unwrap_or(own.x2),
            wide: options.yes("wide")?.unwrap_or(own.wide),
            external: own.external,
        })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.ids.is_empty() || setup.ids.len() > 4096 || !setup.ids.is_sorted_by(|a, b| a < b) {
            return Err(Refused::new("the numbers of the processors go from the lowest up, and are between 1 and 4096"));
        }
        if let Some(id) = setup.ids.last().filter(|id| **id >= 255 && !setup.x2) {
            return Err(Refused::new(format!("APIC ID {id} requires x2APIC feature in CPU")));
        }
        let new = |(n, id): (usize, &u32)| ApicState::new(*id, base::PLACE | base::ON | if n == 0 { base::FIRST } else { 0 }, n != 0);
        let apics = Several::new(setup.ids.iter().enumerate().map(new).collect());
        Ok(Apics { setup, s: ApicsState { apics, lines: [false; 2] } })
    }
    fn shape(&self) -> Shape {
        let n = self.count();
        let pages = u64::from(n) * EACH;
        Shape {
            areas: vec![
                Area::new("registers", pages),
                Area::new("special", pages).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight),
                Area::new("acknowledge", n.into()).works(Size::One, Size::One),
            ],
            lines_in: vec![Lines { name: "messages", first: MESSAGES, count: 1 }, Lines { name: "external", first: EXTERNAL, count: 1 }, Lines { name: "nmi", first: NMI, count: 1 }],
            lines_out: vec![Lines { name: "interrupt", first: 0, count: n }, Lines { name: "orders", first: n, count: n }, Lines { name: "ends", first: n * 2, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut ApicsState {
        &mut self.s
    }

    fn check(&self, s: &ApicsState) -> Result<(), Refused> {
        if s.apics.all().len() != self.setup.ids.len() {
            return Err(Refused::new(format!("it is of {} processors, and there are {}", s.apics.all().len(), self.setup.ids.len())));
        }
        let good = s.apics.all().iter().all(|a| {
            a.cluster < 16
                && a.spurious < 0x200
                && a.divider & !11 == 0
                && a.local.iter().zip(local::KEPT).all(|(l, kept)| l & !kept == 0)
                && (a.is_on() || !a.is_x2())
                && (self.setup.x2 || !a.is_x2())
        });
        if good { Ok(()) } else { Err(Refused::new("a register has what it cannot have")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        for n in 0..self.setup.ids.len() {
            self.tell(n, cx);
            cx.wake(n as u16, self.s.apics.get(n).next);
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        if let Ok(new) = Apics::new(self.setup.clone()) {
            for (n, a) in new.s.apics.all().iter().enumerate() {
                self.s.apics.change(n).clone_from(a);
            }
            self.s.lines = new.s.lines;
        }
        self.resume(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        if place.area == ACKNOWLEDGE {
            return self.acknowledge(place.at as usize, cx).into();
        }
        let (n, at) = ((place.at / EACH) as usize, place.at % EACH);
        if place.area == SPECIAL {
            if at == FAULT {
                return std::mem::take(&mut self.s.apics.change(n).fault).into();
            }
            let value = self.get_special(n, at, cx);
            self.s.apics.change(n).fault = value.is_none();
            return value.unwrap_or(0);
        }
        let a = self.s.apics.get(n);
        if !a.is_on() || a.is_x2() {
            return size.mask();
        }
        if size != Size::Four || at % 16 != 0 {
            return 0;
        }
        match self.get(n, (at / 16) as u8, cx) {
            Some(value) => value.into(),
            None => {
                self.fails(n, error::NO_REGISTER, cx);
                0
            }
        }
    }

    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if place.area == ACKNOWLEDGE {
            return;
        }
        let (n, at) = ((place.at / EACH) as usize, place.at % EACH);
        if place.area == SPECIAL {
            if at != FAULT {
                let done = self.set_special(n, at, value, cx);
                self.s.apics.change(n).fault = done.is_none();
            }
            return;
        }
        let a = self.s.apics.get(n);
        if !a.is_on() || a.is_x2() || size != Size::Four || at % 16 != 0 {
            return;
        }
        let register = (at / 16) as u8;
        // Those that are only read are there all the same.
        if !self.set(n, register, value as u32, cx) && self.get(n, register, cx).is_none() {
            self.fails(n, error::NO_REGISTER, cx);
        }
    }

    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let Some(which) = line.checked_sub(EXTERNAL).map(usize::from).filter(|n| *n < 2) else { return };
        let rises = high && !self.s.lines[which];
        self.s.lines[which] = high;
        for n in 0..self.setup.ids.len() {
            let a = self.s.apics.get(n);
            let entry = a.local[local::LINT0 + which];
            if rises && a.is_on() && entry & local::MASKED == 0 && entry >> 8 & 7 != delivery::EXTERNAL {
                self.deliver(n, entry >> 8 & 7, entry as u8, false, cx);
            }
            self.tell(n, cx);
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx) {
        if line != MESSAGES || at as u32 & 0xfff0_0000 != 0xfee0_0000 {
            return;
        }
        let mut to = (at >> 12) as u32 & 0xff | (at >> 32 << 8) as u32;
        if self.setup.wide {
            to |= (at >> 5 & 0x7f) as u32 * 0x100;
        }
        self.send(to, at & 4 != 0, data as u32 >> 8 & 7, data as u8, data & 1 << 15 != 0, cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx) {
        self.expire(usize::from(timer), cx);
    }
}
