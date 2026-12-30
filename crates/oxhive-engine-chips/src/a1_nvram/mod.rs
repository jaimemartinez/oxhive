// Spec: docs/engine-specs/ppc-amiga.md
// Public: U-Boot documentation, "Environment Variables"
//! The memory that lasts of an AmigaOne: 4 KiB with the variables of its firmware, a sum of them first.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<A1Nvram>();

pub const LEN: usize = 4096;

state! {
    pub struct A1NvramState: "a1-nvram", version 1 {
        data: Buffer,
    }
}

/// Those of a new one.
const VARIABLES: [&str; 18] = [
    "baudrate=115200",
    "stdout=vga",
    "stdin=ps2kbd",
    "bootcmd=boota; menu; run menuboot_cmd",
    "boot1=ide",
    "boot2=cdrom",
    "boota_timeout=3",
    "ide_doreset=on",
    "pci_irqa=9",
    "pci_irqa_select=level",
    "pci_irqb=10",
    "pci_irqb_select=level",
    "pci_irqc=11",
    "pci_irqc_select=level",
    "pci_irqd=7",
    "pci_irqd_select=level",
    "a1ide_irq=1111",
    "a1ide_xfer=FFFF",
];

/// The CRC of 32 bits of Ethernet and of zip.
fn sum(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |c, b| (0..8).fold(c ^ u32::from(*b), |c, _| (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg())))
}

/// What it has when it is new: the variables, each one with a zero after it, and one more at the end.
fn new() -> Buffer {
    let mut data = Buffer::new(LEN);
    let text = VARIABLES.iter().flat_map(|v| v.bytes().chain([0])).collect::<Vec<u8>>();
    if let Some(to) = data.piece(4, text.len()) {
        to.copy_from_slice(&text);
    }
    let sum = sum(data.as_slice().get(4..).unwrap_or_default()).to_be_bytes();
    if let Some(to) = data.piece(0, 4) {
        to.copy_from_slice(&sum);
    }
    data
}

pub struct A1Nvram(A1NvramState);

impl Device for A1Nvram {
    const NAME: &'static str = "a1-nvram";
    type Setup = ();
    type State = A1NvramState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(A1Nvram(A1NvramState { data: new() }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("a1-nvram", LEN as u64).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut A1NvramState {
        &mut self.0
    }
    fn check(&self, s: &A1NvramState) -> Result<(), Refused> {
        if s.data.as_slice().len() != LEN {
            return Err(Refused::new("it is of a memory of another size"));
        }
        Ok(())
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        self.0.data.as_slice().get(place.at as usize).map_or(0, |b| (*b).into())
    }
    fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
        if let Some([b]) = self.0.data.piece(place.at as usize, 1) {
            *b = value as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_the_laws() {
        trial::laws::<A1Nvram>(&());
    }

    #[test]
    fn states_of_before_are_read() {
        trial::old_states::<A1Nvram>(&(), &[include_str!("states/1.hex")]);
    }

    #[test]
    fn it_begins_and_lasts() {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
        let slot = machine.add("nvram", Made::of::<A1Nvram>(()).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        let mut d = machine.door();
        let mut b = [0; 20];
        d.read(Space::MEMORY, 0, &mut b);
        // The sum that the original has.
        assert_eq!((&b[..4], &b[4..]), (&[0xb5, 0x54, 0x84, 0x81][..], &b"baudrate=115200\0"[..]));
        d.write(Space::MEMORY, 0xffd, b"abc");
        machine.reset_all(Reset::On);
        d.read(Space::MEMORY, 0xffc, &mut b[..4]);
        assert_eq!(&b[..4], b"\0abc");
    }
}
