// Spec: docs/engine-specs/arm-npcm.md
//! Memory that is written once, a bit at a time: the fuses of an NPCM7xx, and its keys.
use oxhive_engine_base::*;
use std::sync::Arc;

pub static KIND: Kind = Kind::of::<Fuses>();

pub const BYTES: usize = 1024;

mod status {
    pub const READY: u32 = 1;
    pub const DONE: u32 = 2;
    pub const INTERRUPT: u32 = 4;
}
/// Two orders, one after the other, burn a bit; another one reads a byte.
const PREPARE: u32 = 1;
const READ: u32 = 2;
const BURN: u32 = 0xbf79_e5d0;

state! {
    pub struct FusesState: "npcm7xx-otp", version 1 {
        status: u32,
        address: u32,
        data: u32,
        config: u32,
        /// Kept, and used for nothing.
        key: u32,
        prepared: bool,
        bytes: Buffer,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// The keys, and not the fuses.
    pub keys: bool,
    /// What is burnt when the machine is made: from which byte on, and which ones.
    pub burnt: Arc<[(u16, Arc<[u8]>)]>,
}
pub struct Fuses {
    setup: Setup,
    s: FusesState,
}

/// Each half of a byte in one of its own, with four bits to check it, the low half first: so are the numbers kept there.
pub fn with_checks(bytes: &[u8]) -> Vec<u8> {
    let half = |h: u8| {
        let b = |n: u8| h >> n & 1;
        h | (b(0) ^ b(1)) << 4 | (b(2) ^ b(3)) << 5 | (b(0) ^ b(2)) << 6 | (b(1) ^ b(3)) << 7
    };
    bytes.iter().flat_map(|b| [half(b & 0xf), half(b >> 4)]).collect()
}

impl Fuses {
    fn registers(&mut self) {
        (self.s.status, self.s.address, self.s.data, self.s.config, self.s.key, self.s.prepared) = (status::READY, 0, 0, 0x2000_0000, 0, false);
    }
    /// Three copies of a word, each bit as most of them say.
    fn straps(&self) -> u32 {
        let word = |n: usize| self.s.bytes.as_slice().get(n * 4..n * 4 + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let [a, b, c] = [0, 1, 2].map(word);
        a & b | b & c | a & c
    }
    fn order(&mut self, order: u32) {
        let at = (self.s.address & 0x3ff) as usize;
        let prepared = std::mem::replace(&mut self.s.prepared, order == PREPARE);
        match order {
            READ => self.s.data = self.s.bytes.as_slice().get(at).copied().unwrap_or(0).into(),
            BURN if prepared => {
                if let Some([byte]) = self.s.bytes.piece(at, 1) {
                    *byte |= 1 << (self.s.address >> 10 & 7);
                }
            }
            _ => return,
        }
        self.s.status |= status::DONE;
    }
}

impl Device for Fuses {
    const NAME: &'static str = "npcm7xx-otp";
    type Setup = Setup;
    type State = FusesState;
    /// What is burnt.
    const OUTLIVES_RESET: bool = true;

    const OPTIONS: &'static [Opt] = &[Opt { name: "keys", kind: "yes", about: "the memory of the keys, and not that of the fuses" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { keys: options.yes("keys")?.unwrap_or(false), burnt: Arc::new([]) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let mut bytes = Buffer::new(BYTES);
        for (at, what) in setup.burnt.iter() {
            bytes.piece((*at).into(), what.len()).ok_or_else(|| Refused::new("there are not so many fuses"))?.copy_from_slice(what);
        }
        let mut f = Fuses { setup, s: FusesState { status: 0, address: 0, data: 0, config: 0, key: 0, prepared: false, bytes } };
        f.registers();
        Ok(f)
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("regs", 0x1000).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut FusesState {
        &mut self.s
    }
    fn check(&self, s: &FusesState) -> Result<(), Refused> {
        if s.bytes.as_slice().len() == BYTES { Ok(()) } else { Err(Refused::new("there are not so many fuses")) }
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.registers();
    }

    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        match place.at {
            0x00 => self.s.status,
            0x04 => self.s.address,
            0x08 => self.s.data,
            0x0c => self.s.config,
            0x10 if self.setup.keys => self.s.key,
            0x10 => self.straps(),
            _ => 0,
        }
        .into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, _cx: &mut Cx) {
        let value = value as u32;
        match place.at {
            0x00 => {
                let done = self.s.status & status::DONE & !value;
                self.s.status = status::READY | done | value & status::INTERRUPT;
            }
            0x04 => self.s.address = value & 0x1fff,
            0x08 if value == 1 => self.s.data = 0,
            0x0c => {
                // Some stay once they are set, and each one of eight closes two of the others.
                let old = self.s.config;
                let closes = old >> 16 & 0xff;
                let closed = closes | closes << 8;
                self.s.config = value & !closed | old & closed | old & 0x80ff_0000;
            }
            0x10 if self.setup.keys => self.s.key = value,
            0x14 => self.order(value),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(keys: bool) -> Setup {
        Setup { keys, burnt: Arc::new([(24, with_checks(&256_u16.to_le_bytes()).into())]) }
    }

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Fuses>(&setup(false));
        trial::laws::<Fuses>(&setup(true));
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Fuses>(&setup(false), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn the_halves_have_their_checks() {
        assert_eq!(with_checks(&[0x10, 0xa7]), [0x00, 0x51, 0xa7, 0x3a]);
        // Any single bit that changes is seen.
        let good: Vec<u8> = (0..16).map(|h| with_checks(&[h])[0]).collect();
        assert!(good.iter().all(|g| (0..8).all(|bit| !good.contains(&(g ^ 1 << bit)))));
    }

    #[test]
    fn a_bit_is_burnt_once_and_stays() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("fuses", Made::of::<Fuses>(setup(false)).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let set = |at, value: u32| machine.door().write(Space::MEMORY, at, &value.to_le_bytes());
        let get = |at| {
            let mut b = [0xee; 4];
            machine.door().read(Space::MEMORY, at, &mut b);
            u32::from_le_bytes(b)
        };
        let byte = |at| {
            set(4, at);
            set(0x14, READ);
            assert_eq!(get(0), 3);
            set(0, 2);
            assert_eq!(get(0), 1);
            get(8)
        };
        assert_eq!([24, 25, 26, 27].map(byte), [0, 0, 0x51, 0]);
        // Without the first order nothing is burnt.
        set(4, 5 << 10 | 1);
        set(0x14, BURN);
        assert_eq!(byte(1), 0);
        for copy in 0..2 {
            set(4, 5 << 10 | (4 * copy + 1));
            assert_eq!(get(0x10), 0);
            set(0x14, PREPARE);
            set(0x14, BURN);
        }
        machine.reset_all(Reset::Machine);
        assert_eq!((byte(1), byte(5), get(0x10)), (0x20, 0x20, 0x2000));
        set(8, 7);
        assert_eq!(get(8), 0x20);
        set(8, 1);
        assert_eq!(get(8), 0);
        // What is closed does not change any more.
        set(0x0c, 0x0001_0101);
        set(0x0c, 0x0000_0202);
        assert_eq!(get(0x0c), 0x0001_0303);
    }
}
