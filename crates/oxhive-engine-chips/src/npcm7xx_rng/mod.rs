// Spec: docs/engine-specs/arm-npcm.md
//! Bytes of chance, one at a time. They come from whoever is outside, some of them ahead, so that a guest that asks finds one at once.
use oxhive_engine_base::*;
use std::sync::Arc;

pub static KIND: Kind = Kind::of::<Chance>();

const ON: u8 = 1;
const VALID: u8 = 2;
/// The only mode in which it gives anything.
const NORMAL: u8 = 2;
/// How many it asks for each time.
const MANY: u32 = 64;
const ASK: Ask = Ask(1);

state! {
    pub struct ChanceState: "npcm7xx-rng", version 1 {
        control: u8,
        byte: u8,
        mode: u8,
        /// Those that wait, and how many of them have been given.
        ahead: Arc<[u8]>,
        given: u32,
        asked: bool,
    }
}
pub struct Chance(ChanceState);

fn new_state() -> ChanceState {
    ChanceState { control: 0, byte: 0, mode: 0, ahead: Arc::new([]), given: 0, asked: false }
}

impl Chance {
    fn works(&self) -> bool {
        self.0.control & ON != 0 && self.0.mode == NORMAL
    }
    fn next(&mut self) -> Option<u8> {
        let byte = self.0.ahead.get(self.0.given as usize).copied()?;
        self.0.given += 1;
        Some(byte)
    }
    /// Asks for more when there are none left.
    fn ask(&mut self, cx: &mut Cx) {
        if self.works() && !self.0.asked && self.0.given as usize >= self.0.ahead.len() {
            self.0.asked = true;
            cx.ask(ASK, Request::Read { at: 0, len: MANY });
        }
    }
}

impl Device for Chance {
    const NAME: &'static str = "npcm7xx-rng";
    type Setup = ();
    type State = ChanceState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new(_: ()) -> Result<Self, Refused> {
        Ok(Chance(new_state()))
    }
    fn shape(&self) -> Shape {
        // Of one that is wider than the register the rest is 0.
        Shape { areas: vec![Area::new("regs", 0x1000)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut ChanceState {
        &mut self.0
    }
    fn check(&self, s: &ChanceState) -> Result<(), Refused> {
        if s.ahead.len() <= MANY as usize && s.given as usize <= s.ahead.len() { Ok(()) } else { Err(Refused::new("it has more bytes than it can have")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        if self.0.asked {
            cx.ask(ASK, Request::Read { at: 0, len: MANY });
        }
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        if self.0.asked {
            cx.forget(ASK);
        }
        self.0 = new_state();
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let value = match place.at {
            0 => {
                if self.works()
                    && self.0.control & VALID == 0
                    && let Some(byte) = self.next()
                {
                    self.0.byte = byte;
                    self.0.control |= VALID;
                }
                self.0.control
            }
            // Each one is given once.
            4 if self.works() && self.0.control & VALID != 0 => {
                self.0.control &= !VALID;
                std::mem::take(&mut self.0.byte)
            }
            8 => self.0.mode,
            _ => 0,
        };
        self.ask(cx);
        value.into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        match place.at {
            0 => self.0.control = value as u8 & !VALID | self.0.control & VALID,
            8 => self.0.mode = value as u8,
            _ => {}
        }
        self.ask(cx);
    }
    fn answered(&mut self, _ask: Ask, answer: &Answer, _cx: &mut Cx) {
        self.0.asked = false;
        // Without any, it says that there is no byte, and asks again when it is looked at.
        if let Answer::Bytes(b) = answer {
            self.0.ahead = b[..b.len().min(MANY as usize)].into();
            self.0.given = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Chance>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Chance>(&(), &[include_str!("states/1.hex")]);
    }

    struct Counts(u8);
    impl Outside for Counts {
        fn ask(&mut self, _token: Token, what: Request) -> Option<Answer> {
            let Request::Read { len, .. } = what else { return Some(Answer::Failed) };
            let mut next = || {
                self.0 = self.0.wrapping_add(1);
                self.0
            };
            Some(Answer::Bytes((0..len).map(|_| next()).collect()))
        }
        fn forget(&mut self, _token: Token) {}
    }

    fn get(door: &mut Door, at: u64) -> u8 {
        let mut b = [0xee; 4];
        door.read(Space::MEMORY, at, &mut b);
        assert_eq!(b[1..], [0; 3]);
        b[0]
    }

    #[test]
    fn it_gives_each_byte_once_and_only_when_it_is_on() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("rng", KIND.make(&Options::default()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.set_outside(&slot, |_| Box::new(Counts(0)));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        assert_eq!([0, 4, 8].map(|at| get(&mut door, at)), [0; 3]);
        door.write(Space::MEMORY, 0, &[1]);
        assert_eq!([0, 4].map(|at| get(&mut door, at)), [1, 0]);
        door.write(Space::MEMORY, 8, &[2]);
        for n in 1..=200 {
            assert_eq!([0, 0, 4, 4].map(|at| get(&mut door, at)), [3, 3, n, 0], "{n}");
        }
        door.write(Space::MEMORY, 0, &[0]);
        assert_eq!([0, 4].map(|at| get(&mut door, at)), [0; 2]);
    }

    #[test]
    fn without_anybody_outside_there_is_no_byte() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("rng", KIND.make(&Options::default()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        door.write(Space::MEMORY, 8, &[2]);
        door.write(Space::MEMORY, 0, &[1]);
        for _ in 0..10 {
            assert_eq!(get(&mut door, 0), 1);
        }
    }
}
