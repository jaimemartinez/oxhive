// Own
//! The laws hardly ever find a whole command by chance. Here is a guest that knows how to write one.
use super::*;
use oxhive_engine_pci::{Bus, Link, regs};

pub const SEAT: Seat = Seat { multifunction: true, link: Link::Root, ..Seat::new(Bus::ROOT, 0x1f, 2) };

pub fn setup() -> Setup {
    let mut drives = vec![None; PORTS];
    drives[0] = Some(ata::Setup::default());
    drives[2] = Some(ata::Setup { cd: true, ..ata::Setup::default() });
    Setup { drives }
}

/// The same device, that before each write puts a command in the memory of the guest and turns the bus on.
pub struct Knows(Ahci);

impl Knows {
    /// Port 0 or 2 runs, with its list at 0x1000 and its messages at 0x2000, and slot `n` has a command of some kind.
    fn give(&mut self, seed: u64, cx: &mut Cx) {
        let bits = |from: u32, len: u32| seed >> from & ((1 << len) - 1);
        let cd = bits(0, 2) == 0;
        let (port, slot) = (if cd { 2 } else { 0 }, bits(2, 5));
        let code = [0x25, 0x35, 0x60, 0x61, 0x60, 0x61, 0xec, 0x20, 0x30, 0x06, 0xea, 0x2f, 0xb0, 0xf8, 0x99, 0xc8][bits(7, 4) as usize];
        let mut fis = [0; 80];
        fis[..3].copy_from_slice(&[0x27, 0x80, if cd { 0xa0 } else { code }]);
        fis[4] = bits(11, 6) as u8;
        fis[7] = 0x40 | (bits(17, 1) as u8) << 7;
        let count = 1 + bits(18, 3) as u8;
        if matches!(code, 0x60 | 0x61) && !cd { (fis[3], fis[12]) = (count, (slot as u8) << 3) } else { fis[12] = count }
        if code == 0x2f {
            (fis[4], fis[12]) = (0x10, 1);
        }
        if cd {
            fis[3] = bits(21, 1) as u8;
            fis[6] = 8;
            let packet = [0x28, 0xbe, 0x12, 0x03, 0x43, 0x46, 0x4a, 0x1b, 0x00, 0x1e, 0x5a, 0x25, 0x51, 0xad, 0xa8, 0xbd][bits(22, 4) as usize];
            fis[0x40] = packet;
            fis[0x41] = 1;
            fis[0x44] = if packet == 0x12 { 36 } else { bits(26, 2) as u8 };
            (fis[0x48], fis[0x49]) = (count, if packet == 0xbe { 0xf8 } else { 0x40 });
        }
        if seed >> 61 == 7 {
            // A message that resets it.
            (fis[1], fis[15]) = (0, bits(28, 1) as u8 * 4);
        }
        let table = 0x3000 + slot * 0x200;
        let mut head = [0; 16];
        head[..4].copy_from_slice(&[5, 0, 2 + (seed >> 58 & 1) as u8, 0]);
        head[8..12].copy_from_slice(&(table as u32).to_le_bytes());
        // Two pieces, the second one far bigger than what is needed.
        let mut pieces = [0; 48];
        pieces[..4].copy_from_slice(&(0x8000 + (bits(29, 8) as u32) * 2).to_le_bytes());
        pieces[12..16].copy_from_slice(&(bits(37, 9) as u32 | 1).to_le_bytes());
        pieces[16..20].copy_from_slice(&0xa000u32.to_le_bytes());
        pieces[28..32].copy_from_slice(&0x3fffu32.to_le_bytes());
        if let Ok(m) = cx.memory() {
            // There may be registers over them.
            for (at, bytes) in [(0x1000 + slot * 32, &head[..]), (table, &fis), (table + 0x80, &pieces)] {
                let _ = m.write(at, bytes);
            }
        }
        let base = 0x100 + 0x80 * port;
        let mut set = |at: u64, value: u32| self.0.write(Place { area: 1, at }, Size::Four, value.into(), cx);
        set(4, 2);
        set(base, 0x1000);
        set(base + 8, 0x2000);
        set(base + 0x14, u32::MAX);
        set(base + 0x18, 0x11);
        if !cd && matches!(code, 0x60 | 0x61) {
            set(base + 0x34, 1 << slot);
        }
        set(base + 0x38, 1 << slot);
    }
}

impl Function for Knows {
    const NAME: &'static str = Ahci::NAME;
    type Setup = Setup;
    type State = AhciState;
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ahci::setup(options)
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Knows(Ahci::new(setup)?))
    }
    fn about(&self, seat: &Seat) -> About {
        // The guest had turned it on, and may turn it off.
        let mut about = self.0.about(seat);
        about.begin.push((regs::COMMAND as u16, vec![7]));
        about
    }
    fn state(&mut self) -> &mut AhciState {
        self.0.state()
    }
    fn check(&self, s: &AhciState) -> Result<(), Refused> {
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
        // The laws write numbers from any place: most of them are taken for a whole command, and the rest for what they are.
        if place.area == 1 && value & 7 != 0 {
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
