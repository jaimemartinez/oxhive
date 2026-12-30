// Spec: docs/engine-specs/arm-ltd-boards.md
// Public: ARM DUI 0447 (Versatile Express), DUI 0417 (PB-A8), DUI 0440 (PBX-A9), DUI 0225 (PB926)
//! What the boards of ARM Ltd say of themselves, and by where they are turned off: their system registers.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Registers>();

/// Its two lines in: there is a card, and it is locked.
pub const CARD: u16 = 0;
pub const LOCKED: u16 = 1;

/// What opens the lock.
const KEY: u32 = 0xa05f;

mod order {
    pub const GO: u32 = 1 << 31;
    pub const WRITES: u32 = 1 << 30;
    /// Those that have to be 0.
    pub const NONE: u32 = 0x3c00_f000;
    pub const CLOCK: u32 = 1;
    pub const VOLTAGE: u32 = 2;
    pub const SCREENS: [u32; 2] = [7, 11];
    pub const TURN_OFF: u32 = 8;
    pub const RESTART: u32 = 9;
}
/// The end of an order.
const DONE: u32 = 1;
const WRONG: u32 = 3;

/// Of the mother board of Express: Hz and microvolts.
const CLOCKS: [u32; 6] = [50_000_000, 23_750_000, 24_000_000, 24_000_000, 24_000_000, 24_000_000];
const VOLTAGES: [u32; 1] = [3_300_000];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Family {
    /// With the clocks and voltages of the card of its processors.
    Express(&'static [u32], &'static [u32]),
    /// PB-A8 and PBX-A9.
    Platform,
    Emulation,
    Versatile,
}
#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub family: Family,
    pub board: u32,
    pub processor: u32,
}

state! {
    pub struct RegistersState: "realview_sysctl", version 1 {
        lights: u32,
        lock: u16,
        /// Two words of marks.
        marks: [u32; 2],
        screen: u32,
        /// What an order of Express works with, and its end.
        data: u32,
        order: u32,
        ended: u32,
        clocks: [Vec<u32>; 2],
        /// A card, and that it is locked.
        card: [bool; 2],
    }
}
pub struct Registers {
    setup: Setup,
    s: RegistersState,
}

impl Setup {
    fn clocks(&self) -> [Vec<u32>; 2] {
        match self.family {
            Family::Express(clocks, _) => [CLOCKS.to_vec(), clocks.to_vec()],
            _ => [vec![], vec![]],
        }
    }
    fn voltages(&self, card: usize) -> &'static [u32] {
        match (self.family, card) {
            (Family::Express(..), 0) => &VOLTAGES,
            (Family::Express(_, voltages), 1) => voltages,
            _ => &[],
        }
    }
    fn new_state(&self, card: [bool; 2]) -> RegistersState {
        let screen = if matches!(self.family, Family::Express(..)) { 0 } else { 0x1f00 };
        RegistersState { lights: 0, lock: 0, marks: [0; 2], screen, data: 0, order: 0, ended: 0, clocks: self.clocks(), card }
    }
}

impl Registers {
    /// Whether there is such a thing.
    fn order(&mut self, value: u32, cx: &mut Cx) -> bool {
        let (writes, what) = (value & order::WRITES != 0, value >> 20 & 0x3f);
        let (card, which) = ((value >> 16 & 3) as usize, (value & 0xfff) as usize);
        if value & order::NONE != 0 {
            return false;
        }
        match what {
            order::CLOCK => {
                let Some(clock) = self.s.clocks.get_mut(card).and_then(|c| c.get_mut(which)) else { return false };
                if writes {
                    *clock = self.s.data;
                } else {
                    self.s.data = *clock;
                }
            }
            order::VOLTAGE if !writes => {
                let Some(v) = self.setup.voltages(card).get(which) else { return false };
                self.s.data = *v;
            }
            order::TURN_OFF if writes => cx.tell(Tell::PowerOff),
            order::RESTART if writes => cx.tell(Tell::Restart),
            _ => return writes && order::SCREENS.contains(&what),
        }
        true
    }
}

impl Device for Registers {
    const NAME: &'static str = "realview_sysctl";
    type Setup = Setup;
    type State = RegistersState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup { family: Family::Express(&[45_000_000], &[1_000_000]), board: 0x1190_f500, processor: 0x0c00_0191 })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Registers { s: setup.new_state([false; 2]), setup })
    }
    fn shape(&self) -> Shape {
        let area = Area::new("arm-sysctl", 0x1000).works(Size::Four, Size::Four);
        Shape { areas: vec![area], lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: 2 }], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut RegistersState {
        &mut self.s
    }
    fn check(&self, s: &RegistersState) -> Result<(), Refused> {
        if s.clocks.each_ref().map(Vec::len) == self.setup.clocks().each_ref().map(Vec::len) { Ok(()) } else { Err(Refused::new("realview_sysctl: it has other clocks")) }
    }
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.s = self.setup.new_state(self.s.card);
    }
    fn line(&mut self, line: u16, high: bool, _cx: &mut Cx) {
        self.s.card[usize::from(line)] = high;
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let (family, s) = (self.setup.family, &self.s);
        let express = matches!(family, Family::Express(..));
        let value = match place.at {
            0 => self.setup.board,
            8 => s.lights,
            0x20 => u32::from(s.lock) | u32::from(u32::from(s.lock) != KEY) << 16,
            0x30 | 0x34 => s.marks[0],
            0x38 | 0x3c => s.marks[1],
            0x44 => 1,
            0x48 => {
                let locked = if matches!(family, Family::Emulation | Family::Versatile) { 2 } else { 1 };
                u32::from(s.card[0]) | u32::from(s.card[1]) << locked
            }
            0x50 => s.screen,
            // 24 MHz: as many as fit, and round.
            0x5c => (u128::from(cx.now().0) * 3 / 125) as u32,
            0x84 => self.setup.processor,
            0x88 => 0xff00_0000,
            0xa0 if express => s.data,
            0xa4 if express => s.order,
            0xa8 if express => s.ended,
            _ => 0,
        };
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let (family, value) = (self.setup.family, value as u32);
        let express = matches!(family, Family::Express(..));
        match place.at {
            8 => self.s.lights = value,
            0x20 => self.s.lock = value as u16,
            0x30 => self.s.marks[0] |= value,
            0x34 => self.s.marks[0] &= !value,
            0x38 => self.s.marks[1] |= value,
            0x3c => self.s.marks[1] &= !value,
            0x40 if u32::from(self.s.lock) == KEY => {
                // Those of the emulation boards do it too, as their manual says.
                let bit = match family {
                    Family::Versatile | Family::Emulation => 1 << 8,
                    Family::Platform => 1 << 2,
                    Family::Express(..) => 0,
                };
                if value & bit != 0 {
                    cx.tell(Tell::Restart);
                }
            }
            0x50 if family == Family::Versatile => self.s.screen = self.s.screen & !3 | value & 3,
            0xa0 if express => self.s.data = value,
            0xa4 if express => {
                self.s.order = value & !order::GO;
                if value & order::GO != 0 {
                    self.s.ended = if self.order(value & !order::GO, cx) { DONE } else { WRONG };
                }
            }
            0xa8 if express => self.s.ended = value & 3,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn express() -> Setup {
        Registers::setup(&Options::default()).unwrap()
    }

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Registers>(&express());
        trial::laws::<Registers>(&Setup { family: Family::Versatile, board: 0x4100_7004, processor: 0x0200_0000 });
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Registers>(&express(), &[include_str!("states/1.hex")]);
    }

    fn made(setup: Setup) -> (Arc<Machine>, Arc<Slot>, Arc<Mutex<Vec<String>>>) {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("s", Made::of::<Registers>(setup).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let told = Arc::<Mutex<Vec<String>>>::default();
        let to = told.clone();
        machine.listen(Box::new(move |_, tell| to.lock().unwrap().push(format!("{tell:?}"))));
        (machine, slot, told)
    }
    fn set(m: &Machine, at: u64, value: u32) {
        m.door().write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn get(m: &Machine, at: u64) -> u32 {
        let mut b = [0; 4];
        m.door().read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    }

    #[test]
    fn express_takes_orders() {
        let (m, slot, told) = made(express());
        assert_eq!((get(&m, 0), get(&m, 0x84), get(&m, 0x44), get(&m, 0x48)), (0x1190_f500, 0x0c00_0191, 1, 0));
        m.set_line(&slot, CARD, true);
        assert_eq!(get(&m, 0x48), 1);
        set(&m, 0x30, 5);
        set(&m, 0x34, 1);
        assert_eq!((get(&m, 0x30), get(&m, 0x38)), (4, 0));
        let order = |value: u32| {
            set(&m, 0xa4, value);
            (get(&m, 0xa8), get(&m, 0xa0))
        };
        // Clocks of each side, a voltage, and what there is not.
        assert_eq!(order(0x8010_0001), (1, 23_750_000));
        assert_eq!(order(0x8011_0000), (1, 45_000_000));
        set(&m, 0xa0, 7);
        assert_eq!(order(0xc010_0001), (1, 7));
        assert_eq!(order(0x8021_0000), (1, 1_000_000));
        for wrong in [0x8010_0006, 0x8012_0000, 0x8013_0fff, 0xc020_0000, 0x8010_1000, 0x8080_0000, 0x83f0_0000] {
            assert_eq!(order(wrong).0, 3, "{wrong:#x}");
        }
        assert!(told.lock().unwrap().is_empty());
        assert_eq!((order(0xc080_0000).0, order(0xc090_0000).0), (1, 1));
        assert_eq!(told.lock().unwrap()[..], ["PowerOff", "Restart"]);
        m.reset_all(Reset::Machine);
        assert_eq!(order(0x8010_0001), (1, 23_750_000));
        assert_eq!(get(&m, 0x48), 1);
    }

    #[test]
    fn the_others_restart_with_the_lock_open() {
        for (family, bit) in [(Family::Versatile, 0x100), (Family::Platform, 4), (Family::Emulation, 0x100)] {
            let (m, _, told) = made(Setup { family, board: 0, processor: 0 });
            set(&m, 0x40, bit);
            assert!(told.lock().unwrap().is_empty() && get(&m, 0x20) >> 16 == 1);
            set(&m, 0x20, KEY);
            set(&m, 0x40, !bit);
            assert!(told.lock().unwrap().is_empty() && get(&m, 0x20) == KEY);
            set(&m, 0x40, bit);
            assert_eq!(told.lock().unwrap()[..], ["Restart"]);
            assert_eq!(get(&m, 0xa8), 0);
        }
    }
}
