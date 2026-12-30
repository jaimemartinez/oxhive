// Spec: docs/engine-specs/tpm.md
// Public: TCG PC Client Physical Presence Interface 1.30; TCG PC Client Platform Reset Attack Mitigation 1.10
//! The memory by which the guest leaves orders about the TPM for its firmware, that does them at the next start. So it stays when the machine is reset.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Ppi>();

pub const AT: u64 = 0xfed4_5000;
const LEN: usize = 0x400;
/// The guest asks here, with the lowest bit, that its memory be cleared at the next start, so that nobody finds its keys there.
const CLEAR: usize = 0x15a;

state! {
    pub struct PpiState: "tpm-ppi", version 1 {
        memory: Buffer,
    }
}

pub struct Ppi(PpiState);

/// Whether the guest asked for its memory to be cleared before it starts again. To be looked at before the reset, with the machine stopped.
pub fn wants_memory_cleared(machine: &std::sync::Arc<Machine>) -> bool {
    let mut byte = [0];
    if machine.slot(Ppi::NAME).is_some() {
        machine.door().read(Space::MEMORY, AT + CLEAR as u64, &mut byte);
    }
    byte[0] & 1 != 0
}

/// What the firmware reads in `etc/tpm/config`: where this memory is, which TPM there is, and which version of the interface.
pub fn config(version: crate::Version) -> [u8; 6] {
    let [a, b, c, d] = (AT as u32).to_le_bytes();
    [a, b, c, d, if version == crate::Version::Two { 2 } else { 1 }, 1]
}

impl Device for Ppi {
    const NAME: &'static str = "tpm-ppi";
    const OUTLIVES_RESET: bool = true;
    type Setup = ();
    type State = PpiState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Ppi(PpiState { memory: Buffer::new(LEN) }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("tpm-ppi", LEN as u64).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).unaligned()], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut PpiState {
        &mut self.0
    }
    fn check(&self, s: &PpiState) -> Result<(), Refused> {
        if s.memory.as_slice().len() == LEN { Ok(()) } else { Err(Refused::new("tpm-ppi: that is not as much as it has")) }
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, why: Reset, _: &mut Cx) {
        if why == Reset::On {
            self.0.memory = Buffer::new(LEN);
        }
    }
    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        let bytes = usize::try_from(place.at).ok().and_then(|at| self.0.memory.as_slice().get(at..)?.get(..size.bytes()));
        bytes.map_or(0, |b| Order::Little.number(b))
    }
    fn write(&mut self, place: Place, size: Size, value: u64, _: &mut Cx) {
        if let Some(to) = usize::try_from(place.at).ok().and_then(|at| self.0.memory.piece(at, size.bytes())) {
            Order::Little.bytes(value, to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<Ppi>(&());
    }
    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<Ppi>(&(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_stays_over_a_reset_and_says_what_was_asked() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        assert!(!wants_memory_cleared(&machine));
        let slot = machine.add(Ppi::NAME, Made::of::<Ppi>(()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, AT)));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        door.write(Space::MEMORY, AT + 0x105, &[23, 0, 0, 0]);
        assert!(!wants_memory_cleared(&machine));
        door.write(Space::MEMORY, AT + 0x15a, &[1]);
        machine.reset_all(Reset::Machine);
        let mut all = [0; 16];
        door.read(Space::MEMORY, AT + 0x100, &mut all);
        assert_eq!(all[5], 23);
        assert!(wants_memory_cleared(&machine));
        machine.reset_all(Reset::On);
        assert!(!wants_memory_cleared(&machine));
        assert_eq!(config(crate::Version::Two), [0, 0x50, 0xd4, 0xfe, 2, 1]);
    }
}
