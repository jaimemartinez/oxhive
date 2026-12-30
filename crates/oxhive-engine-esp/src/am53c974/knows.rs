// Own
//! The laws hardly ever find a whole command by chance. Here is a guest that knows how to write one.
use super::*;
use oxhive_engine_pci::{Bus, regs};

pub const SEAT: Seat = Seat::new(Bus::ROOT, 3, 0);

/// A disk and a CD.
pub fn setup() -> Vec<(scsi::Place, scsi::Setup)> {
    let options = Options(vec![("units".into(), "0.0:hd/2.0:cd/2.1:hd".into())]);
    scsi::setups(&options, 8, 8).expect("they are good")
}

/// The same card, that takes most of what is written as a step of a command.
pub struct Knows(Card<false>);

impl Knows {
    fn give(&mut self, seed: u64, cx: &mut Cx) {
        let bits = |from: u32, len: u32| seed >> from & ((1 << len) - 1);
        let mut set = |at: u64, value: u32| self.0.write(Place { area: 0, at }, Size::Four, value.into(), cx);
        let len = [0, 1, 2, 36, 512, 1024, 4096, 0x18000][bits(3, 3) as usize];
        let target = [0, 2, 2, 5][bits(6, 2) as usize];
        let code = [0x00, 0x03, 0x12, 0x1a, 0x25, 0x28, 0x28, 0x2a, 0x2a, 0x35, 0x41, 0x43, 0x55, 0x5a, 0xa0, 0xff][bits(8, 4) as usize];
        let mut command = [0u8; 11];
        // The message, and then the command.
        command[0] = 0x80 | bits(12, 1) as u8;
        command[1] = code;
        command[6] = bits(13, 3) as u8;
        (command[4], command[5], command[9]) = (0, 36, bits(16, 3) as u8);
        match bits(0, 3) {
            0 | 1 => {
                let n = if code & 0xe0 == 0 { 7 } else { 11 };
                set(0x10, target);
                if bits(0, 3) == 0 {
                    set(0x44, n);
                    set(0x48, 0x1000);
                    set(0, n);
                    set(4, 0);
                    set(0x40, 3);
                    set(0xc, 0xc2);
                } else {
                    for b in &command[..n as usize] {
                        set(8, (*b).into());
                    }
                    set(0xc, 0x42);
                }
            }
            2 | 3 => {
                set(0x44, len);
                set(0x48, 0x2000);
                for (at, up) in [(0, 0), (4, 8), (0x38, 16)] {
                    set(at, len >> up & 0xff);
                }
                set(0x40, if bits(19, 1) == 0 { 3 } else { 0x83 });
                set(0xc, if bits(20, 3) == 0 { 0x98 } else { 0x90 });
            }
            4 => set(0xc, 0x10),
            5 => set(0xc, 0x11),
            6 => set(0xc, 0x12),
            _ => {
                self.0.read(Place { area: 0, at: 0x14 }, Size::One, cx);
            }
        }
        // It is there for whoever reads the memory by itself next time.
        if let Ok(m) = cx.memory() {
            let _ = m.write(0x1000, &command);
        }
    }
}

impl Function for Knows {
    const NAME: &'static str = Card::<false>::NAME;
    const OUTLIVES_RESET: bool = true;
    type Setup = <Card<false> as Function>::Setup;
    type State = CardState;
    fn setup(options: &Options) -> Result<Self::Setup, Refused> {
        Card::<false>::setup(options)
    }
    fn new(setup: Self::Setup) -> Result<Self, Refused> {
        Ok(Knows(Card::new(setup)?))
    }
    fn about(&self, seat: &Seat) -> About {
        // The guest had turned it on, and may turn it off.
        let mut about = self.0.about(seat);
        about.begin.push((regs::COMMAND as u16, vec![7]));
        about
    }
    fn state(&mut self) -> &mut CardState {
        self.0.state()
    }
    fn check(&self, s: &CardState) -> Result<(), Refused> {
        self.0.check(s)
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.0.resume(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        self.0.reset(why, cx);
    }
    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        self.0.read(place, size, cx)
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        // The laws write numbers from any place: most of them are a step of a command, and the rest what they are.
        if value & 7 != 0 {
            let seed = (value | place.at << 32).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            self.give(seed ^ seed >> 29, cx);
        } else {
            self.0.write(place, size, value, cx);
        }
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.0.answered(ask, answer, cx);
    }
}
