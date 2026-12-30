// Spec: docs/engine-specs/arm-mpcore.md
// Public: ARM DDI 0246, CoreLink Level 2 Cache Controller L2C-310 Technical Reference Manual, chapter 3
//! The controller of a cache that is not there: what is asked of it is done at once.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Cache>();

const IDENTITY: u32 = 0x4100_00c8;
const NEW: [u32; 6] = [0, 0x0202_0000, 0, 0, 0, 0];

state! {
    pub struct CacheState: "l2x0", version 1 {
        /// On, how it is, how long it takes for each of its two parts, and from where to where it filters.
        words: [u32; 6],
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// What it says that it is, but for its size and its ways.
    pub kind: u32,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { kind: 0x1c10_0100 }
    }
}
pub struct Cache {
    setup: Setup,
    s: CacheState,
}

impl Cache {
    /// The size and the ways that the guest chose are said twice, for data and for what is run.
    fn kind(&self) -> u32 {
        let how = self.s.words[1];
        let (size, ways) = (how >> 17 & 7, how >> 16 & 1);
        self.setup.kind & !(7 << 20 | 1 << 18 | 7 << 8 | 1 << 6) | size << 20 | ways << 18 | size << 8 | ways << 6
    }
    fn word(&mut self, at: u64) -> Option<&mut u32> {
        let n = match at {
            0x100..=0x10c => (at - 0x100) / 4,
            0xc00 | 0xc04 => (at - 0xc00) / 4 + 4,
            _ => return None,
        };
        self.s.words.get_mut(n as usize)
    }
}

impl Device for Cache {
    const NAME: &'static str = "l2x0";
    type Setup = Setup;
    type State = CacheState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "cache-type", kind: "number", about: "what it says that it is" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { kind: options.fitting("cache-type")?.unwrap_or(Setup::default().kind) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Cache { setup, s: CacheState { words: NEW } })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("l2x0_cc", 0x1000).works(Size::Four, Size::Four)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut CacheState {
        &mut self.s
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.s.words = NEW;
    }
    fn read(&mut self, place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        match place.at {
            0 => IDENTITY,
            4 => self.kind(),
            at => self.word(at).map_or(0, |w| *w),
        }
        .into()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, _cx: &mut Cx) {
        let value = if place.at == 0x100 { value & 1 } else { value };
        if let Some(word) = self.word(place.at) {
            *word = value as u32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Cache>(&Setup::default());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Cache>(&Setup::default(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn its_kind_follows_how_it_is() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("l2", Made::of::<Cache>(Setup::default()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let set = |at, value: u32| machine.door().write(Space::MEMORY, at, &value.to_le_bytes());
        let get = |at| {
            let mut b = [0xee; 4];
            machine.door().read(Space::MEMORY, at, &mut b);
            u32::from_le_bytes(b)
        };
        assert_eq!([0, 4, 0x100, 0x104, 0x77c].map(get), [IDENTITY, 0x1c10_0100, 0, 0x0202_0000, 0]);
        set(0x104, 0x0207_0000);
        set(0x77c, 0xffff);
        set(0x100, 0xffff_ffff);
        set(0xc04, 0x4000_0000);
        assert_eq!([4, 0x77c, 0x100, 0xc04, 0xc00].map(get), [0x1c34_0340, 0, 1, 0x4000_0000, 0]);
    }
}
