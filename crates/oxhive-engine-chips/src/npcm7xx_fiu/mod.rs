// Spec: docs/engine-specs/arm-npcm-io.md
//! What reads and writes the serial flashes of an NPCM7xx: as if they were memory, each access a whole order, or with the bytes that the guest says.
use crate::serial_flash::{Drive, Flash, FlashState, Setup as Chip};
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Interface>();

/// The most that is seen of each one, and how many there may be.
pub const SEEN: u64 = 128 << 20;
pub const MOST: u8 = 4;
/// The area of the first flash. The others follow, and then what is asked of them by a name: whether writing is open, 8 bytes for each.
pub const FLASHES: u16 = 1;

const REGISTERS: usize = 0x7c / 4;
const READS: usize = 0;
const WRITES: usize = 1;
const TRANSFER: usize = 2;
const STATE: usize = 3;
const ORDER: usize = 4;
const ADDRESS: usize = 5;
const PROTECTED: usize = 6;
const GIVEN: usize = 8;
const TAKEN: usize = 12;
const NEW: [(usize, u32); 9] = [(READS, 0x0300_100b), (WRITES, 0x0300_0002), (TRANSFER, 0x400), (STATE, 1 << 16), (ORDER, 0xb), (PROTECTED, 0x400), (0x40 / 4, 0), (0x44 / 4, 0), (0x78 / 4, 0xb)];

/// It cannot be written any more until the reset.
const CLOSED: u32 = 1 << 31;
/// The same, of what is an order in a transfer.
const CLOSED_ORDER: u32 = 1 << 30;
const OF_ORDER: u32 = 0x403;
const DONE: u32 = 1 << 24;
/// The select is as the transfer says, and not held.
const FREE: u32 = 1 << 16;
const GO: u32 = 1;
/// How many bytes each way have a place in the registers.
const PLACES: usize = 16;

state! {
    pub struct InterfaceState: "npcm7xx-fiu", version 1 {
        words: Vec<u32>,
        /// The one that the guest holds.
        held: Option<u8>,
        chips: Vec<FlashState>,
        drives: Vec<Drive>,
        next: Ask,
    }
}

#[derive(Clone, Default)]
pub struct Setup {
    /// By their select. `None`: nobody is there.
    pub flashes: Vec<Option<Chip>>,
}
pub struct Interface {
    flashes: Vec<Option<Flash>>,
    /// Which one that is, among those that there are.
    which: Vec<Option<u8>>,
    s: InterfaceState,
}

fn new_words() -> Vec<u32> {
    let mut words = vec![0; REGISTERS];
    NEW.iter().for_each(|(n, value)| words[*n] = *value);
    words
}
/// The number of a register, if there is one.
fn number(at: u64) -> Option<usize> {
    Some((at / 4) as usize).filter(|n| *n < REGISTERS)
}

impl Interface {
    fn choose(&mut self, n: u8, on: bool) {
        if let Some(Some(which)) = self.which.get(usize::from(n)).copied()
            && let Some(Some(flash)) = self.flashes.get(usize::from(n))
        {
            flash.choose(&mut self.s.chips[usize::from(which)], on);
        }
    }
    /// What the one that is there answers. With nobody the line is low.
    fn byte(&mut self, n: u8, byte: u8) -> u8 {
        let (Some(Some(flash)), Some(Some(which))) = (self.flashes.get(usize::from(n)), self.which.get(usize::from(n))) else { return 0 };
        let which = usize::from(*which);
        flash.transfer(&mut self.s.chips[which], byte, &mut self.s.drives[which])
    }
    fn hold(&mut self, n: Option<u8>) {
        if self.s.held != n {
            if let Some(old) = std::mem::replace(&mut self.s.held, n) {
                self.choose(old, false);
            }
            if let Some(new) = n {
                self.choose(new, true);
            }
        }
    }
    /// How many steps so many bytes with nothing are, by that many wires.
    fn steps(bytes: u32, wires: u32) -> u32 {
        (8 * bytes) >> wires.min(2)
    }

    /// An access to the flash as if it were memory: its order, the address and what goes by before the data.
    fn begin(&mut self, n: u8, how: u32, at: u64) {
        self.hold(None);
        self.choose(n, true);
        self.byte(n, how as u8);
        let address = (at as u32).to_be_bytes();
        for b in &address[if how >> 16 & 3 == 0 { 1 } else { 0 }..] {
            self.byte(n, *b);
        }
    }
    fn transfer(&mut self, n: u8) {
        let how = self.s.words[TRANSFER];
        let order = self.s.words[ORDER].to_le_bytes();
        let field = |shift: u32, mask: u32| how >> shift & mask;
        if how & 1 << 10 != 0 {
            self.byte(n, order[0]);
        }
        let address = self.s.words[ADDRESS].to_be_bytes();
        for b in &address[4 - field(11, 7).min(4) as usize..] {
            self.byte(n, *b);
        }
        for k in 0..field(16, 0x1f) as usize {
            // Beyond those that there are, the last word again.
            let k = if k < PLACES { k } else { PLACES - 4 + k % 4 };
            let b = self.s.words[GIVEN + k / 4].to_le_bytes()[k % 4];
            self.byte(n, b);
        }
        for k in 0..Interface::steps(field(21, 7), field(6, 3)) as usize {
            self.byte(n, order[(k + 1).min(3)]);
        }
        let mut taken = [0; PLACES];
        for k in 0..field(24, 0x1f) as usize {
            let b = self.byte(n, 0);
            if let Some(t) = taken.get_mut(k) {
                *t = b;
            }
        }
        for (word, b) in self.s.words[TAKEN..].iter_mut().zip(taken.as_chunks::<4>().0) {
            *word = u32::from_le_bytes(*b);
        }
    }
    fn set_state(&mut self, value: u32) {
        let n = (value >> 8 & 3) as u8;
        self.s.words[STATE] = value & !(DONE | GO) | self.s.words[STATE] & DONE & !value;
        let there = usize::from(n) < self.flashes.len();
        self.hold((value & FREE == 0 && there).then_some(n));
        if value & GO == 0 {
            return;
        }
        if value & FREE != 0 {
            self.choose(n, true);
        }
        self.transfer(n);
        if value & FREE != 0 {
            self.choose(n, false);
        }
        self.s.words[STATE] |= DONE;
    }

    /// What the drives have to have, once nobody is in the middle of an order.
    fn send(&mut self, cx: &mut Cx) {
        for (flash, which) in self.flashes.iter().zip(&self.which) {
            let (Some(flash), Some(which)) = (flash, which) else { continue };
            let n = usize::from(*which);
            if !Flash::is_chosen(&self.s.chips[n]) {
                self.s.drives[n].send(&flash.setup, Some(*which), &mut self.s.next, cx);
            }
        }
    }
    fn there(&self) -> impl Iterator<Item = (&Flash, u8)> {
        self.flashes.iter().zip(&self.which).filter_map(|(f, w)| f.as_ref().zip(*w))
    }
}

impl Device for Interface {
    const NAME: &'static str = "npcm7xx-fiu";
    type Setup = Setup;
    type State = InterfaceState;
    /// What is on its way to a drive.
    const OUTLIVES_RESET: bool = true;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup { flashes: vec![None] })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if !(1..=usize::from(MOST)).contains(&setup.flashes.len()) {
            return Err(Refused::new(format!("{} chip selects specified, need from 1 to {MOST}", setup.flashes.len())));
        }
        let flashes = setup.flashes.into_iter().map(|f| f.map(Flash::new).transpose()).collect::<Result<Vec<_>, _>>()?;
        let chips: Vec<FlashState> = flashes.iter().flatten().map(Flash::new_state).collect();
        let mut n = 0..MOST;
        let which = flashes.iter().map(|f| f.as_ref().and_then(|_| n.next())).collect();
        let drives = chips.iter().map(|_| Drive::new()).collect();
        Ok(Interface { which, s: InterfaceState { words: new_words(), held: None, chips, drives, next: Ask(0) }, flashes })
    }
    fn shape(&self) -> Shape {
        let mut areas = vec![Area::new("ctrl", 0x1000).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)];
        areas.extend(self.flashes.iter().map(|_| Area::new("flash", SEEN).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).unaligned()));
        areas.push(Area::new("by-name", 8 * u64::from(MOST)).accepts(Size::Eight, Size::Eight).works(Size::Eight, Size::Eight));
        Shape { areas, lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut InterfaceState {
        &mut self.s
    }
    fn check(&self, s: &InterfaceState) -> Result<(), Refused> {
        let many = self.there().count();
        let good = s.words.len() == REGISTERS
            && s.held.is_none_or(|n| usize::from(n) < self.flashes.len())
            && (s.chips.len(), s.drives.len()) == (many, many)
            && self.there().zip(s.chips.iter().zip(&s.drives)).all(|((f, _), (c, d))| f.check(c) && d.check(&f.setup));
        if good { Ok(()) } else { Err(Refused::new("npcm7xx-fiu: that is not a state of these flashes")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        for ((flash, n), drive) in self.there().zip(&self.s.drives) {
            drive.resume(&flash.setup, Some(n), cx);
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        (self.s.words, self.s.held) = (new_words(), None);
        self.s.chips = self.there().map(|(f, _)| f.new_state()).collect();
        let mut next = self.s.next;
        let mut drives = std::mem::take(&mut self.s.drives);
        for ((flash, n), drive) in self.there().zip(&mut drives) {
            drive.reset(&flash.setup, Some(n), &mut next, cx);
        }
        (self.s.drives, self.s.next) = (drives, next);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        if self.s.drives.iter_mut().any(|d| d.answered(ask, answer)) {
            self.send(cx);
        }
    }

    fn read(&mut self, place: Place, size: Size, _cx: &mut Cx) -> u64 {
        if place.area == 0 {
            return number(place.at).map_or(0, |n| self.s.words[n]).into();
        }
        let n = (place.area - FLASHES) as u8;
        if usize::from(n) >= self.flashes.len() {
            return self.s.chips.get((place.at / 8) as usize).is_some_and(Flash::is_writing).into();
        }
        let how = self.s.words[READS];
        self.begin(n, how, place.at);
        for _ in 0..Interface::steps(how >> 12 & 3, how >> 8 & 3) {
            self.byte(n, 0);
        }
        let value = (0..size.bytes()).fold(0, |all, k| all | u64::from(self.byte(n, 0)) << (8 * k));
        self.choose(n, false);
        value
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let n = (place.area.saturating_sub(FLASHES)) as u8;
        if place.area == 0 {
            let (Some(n), value) = (number(place.at), value as u32) else { return };
            let old = self.s.words[n];
            match n {
                READS | WRITES | TRANSFER if old & CLOSED != 0 => {}
                TRANSFER if old & CLOSED_ORDER != 0 => self.s.words[n] = value & !OF_ORDER | old & OF_ORDER | CLOSED_ORDER,
                STATE => self.set_state(value),
                TAKEN..16 => {}
                _ => self.s.words[n] = value,
            }
        } else if usize::from(n) < self.flashes.len() {
            self.begin(n, self.s.words[WRITES], place.at);
            for b in &value.to_le_bytes()[..size.bytes()] {
                self.byte(n, *b);
            }
            self.choose(n, false);
        } else if let Some(chip) = self.s.chips.get_mut((place.at / 8) as usize) {
            Flash::set_writing(chip, value != 0);
        }
        self.send(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serial_flash::Model;
    use std::sync::{Arc, Mutex};

    /// Two of them, with a select without anybody between them.
    fn setup() -> Setup {
        let chip = |name| Some(Chip { lasts: true, ..Chip::empty(Model::called(name).unwrap()).unwrap() });
        Setup { flashes: vec![chip("w25x10"), None, chip("sst25wf512")] }
    }

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Interface>(&setup());
        assert!(Interface::new(Setup::default()).is_err());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Interface>(&setup(), &[include_str!("states/1.hex")]);
    }

    /// What each drive has been given.
    #[derive(Clone, Default)]
    struct Drives(Arc<Mutex<Vec<(u8, u64, usize)>>>);
    impl Outside for Drives {
        fn ask(&mut self, _: Token, what: Request) -> Option<Answer> {
            let Request::Of { drive, what } = what else { panic!("of nobody") };
            let Request::Write { at, bytes } = *what else { panic!("it is no write") };
            self.0.lock().unwrap().push((drive, at, bytes.len()));
            Some(Answer::Done)
        }
    }

    #[test]
    fn it_is_read_as_memory_and_ordered_by_hand() {
        let drives = Drives::default();
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let setup = setup();
        let first = setup.flashes[0].clone().unwrap();
        let slot = machine.add("fiu", Made::of::<Interface>(setup).unwrap()).unwrap();
        machine.set_outside(&slot, |_| Box::new(drives.clone()));
        (0..4).for_each(|n| machine.place(&slot, n, Some((Space::MEMORY, 0x1000_0000 * u64::from(n)))));
        machine.reset_all(Reset::On);
        let set = |at, value: u32| machine.door().write(Space::MEMORY, at, &value.to_le_bytes());
        let get = |at| {
            let mut b = [0xee; 4];
            machine.door().read(Space::MEMORY, at, &mut b);
            u32::from_le_bytes(b)
        };
        let all: Vec<(u64, u32)> = (0..0x80).step_by(4).map(|at| (at, get(at))).filter(|(_, v)| *v != 0).collect();
        assert_eq!(all, [(0, 0x0300_100b), (4, 0x0300_0002), (8, 0x400), (0xc, 0x10000), (0x10, 0xb), (0x18, 0x400), (0x78, 0xb)]);

        first.contents.write(0x100, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        assert_eq!((get(0x1000_0100), get(0x1000_0103), get(0x2000_0100)), (0x0403_0201, 0x0706_0504, 0));
        // Who it is, by a transfer.
        set(0x10, 0x9f);
        set(8, 3 << 24 | 1 << 10);
        set(0xc, FREE | GO);
        assert_eq!((get(0xc), get(0x30)), (FREE | DONE, 0x11_30ef));
        set(0xc, FREE | DONE);
        assert_eq!(get(0xc), FREE);
        // Held: the first one opens it, the second one writes, in two transfers.
        set(0x10, 6);
        set(8, 1 << 10);
        set(0xc, FREE | GO);
        set(0x10, 2);
        set(0x14, 0x200);
        set(8, 1 << 10 | 3 << 11);
        set(0xc, GO);
        set(0x20, 0x0403_0201);
        set(8, 6 << 16);
        set(0xc, GO);
        assert!(drives.0.lock().unwrap().is_empty());
        set(0xc, FREE);
        machine.step(machine.clock.now()).unwrap();
        assert_eq!((get(0x1000_0200), get(0x1000_0204)), (0x0403_0201, 0xffff_0000));
        // As memory, in the second one, that is the drive of number 1. One byte for each access.
        set(0xc, 2 << 8 | FREE | GO);
        set(8, 1 << 10);
        set(0x10, 6);
        set(0xc, 2 << 8 | FREE | GO);
        set(0x3000_0010, 0x1122_3344);
        machine.step(machine.clock.now()).unwrap();
        let seen = drives.0.lock().unwrap().clone();
        assert!(seen.iter().filter(|s| s.0 == 0).map(|s| s.2).sum::<usize>() == 6 && seen.iter().any(|s| *s == (1, 0x10, 4)), "{seen:?}");
        assert_eq!(get(0x3000_0010), 0x1122_3344);
        // What is closed stays, and what was taken is not written.
        set(0, CLOSED | 3);
        set(0, 0);
        set(0x30, 5);
        assert_eq!((get(0), get(0x30)), (CLOSED | 3, 0));
    }
}
