// Spec: docs/engine-specs/arm-npcm-io.md
//! The small controller of SPI of the chips of Nuvoton. In no board is there anybody on its bus: what is sent is lost, and what comes is 0.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Spi>();

const ON: u16 = 1;
const OF_DATA: u16 = 1 << 5;
const OF_FREE: u16 = 1 << 6;
/// Of the state.
const CAME: u16 = 2;

state! {
    pub struct SpiState: "npcm-pspi", version 1 {
        data: u16,
        control: u16,
        status: u16,
    }
}
pub struct Spi(SpiState);
const NEW: SpiState = SpiState { data: 0, control: 0, status: 0 };

impl Spi {
    fn hold(&self, cx: &mut Cx) {
        let c = self.0.control;
        cx.set(0, c & ON != 0 && (c & OF_DATA != 0 && self.0.status & CAME != 0 || c & OF_FREE != 0 && self.0.status & 1 == 0));
    }
}

impl Device for Spi {
    const NAME: &'static str = "npcm-pspi";
    type Setup = ();
    type State = SpiState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Spi(NEW))
    }
    fn shape(&self) -> Shape {
        let area = Area::new("mmio", 0x1000).accepts(Size::One, Size::Two).works(Size::One, Size::Two);
        Shape { areas: vec![area], lines_in: vec![], lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut SpiState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.hold(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.0 = NEW;
        self.hold(cx);
    }
    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        let value = match place.at & !1 {
            0 => {
                self.0.status = 0;
                self.hold(cx);
                self.0.data
            }
            2 => self.0.control,
            4 => self.0.status,
            _ => 0,
        };
        u64::from(value) >> (8 * (place.at & 1)) & size.mask()
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        match place.at {
            0 if self.0.control & ON != 0 => {
                (self.0.data, self.0.status) = (0, CAME | 1);
            }
            2 => self.0.control = value as u16,
            _ => {}
        }
        self.hold(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Spi>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Spi>(&(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn what_is_sent_comes_back_as_nothing() {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("spi", Made::of::<Spi>(()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let set = |at, value: u16| machine.door().write(Space::MEMORY, at, &value.to_le_bytes());
        let get = |at| {
            let mut b = [0xee; 2];
            machine.door().read(Space::MEMORY, at, &mut b);
            u16::from_le_bytes(b)
        };
        // Off, nothing goes.
        set(0, 7);
        assert_eq!(get(4), 0);
        set(2, 0x25);
        assert!(!slot.holds().0[0]);
        set(0, 7);
        assert_eq!((get(4), slot.holds().0[0]), (3, true));
        assert_eq!((get(0), get(4), slot.holds().0[0]), (0, 0, false));
        assert_eq!(get(2), 0x25);
    }
}
