// Public: Intel, 82374EB EISA System Component data sheet
//! The ports of 82374 for DMA by lists, beside those of the two controllers of a PC. Nothing is done by lists, as in QEMU 10.0.16: a command is only kept, and no channel ever says to have ended.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<I82374>();

/// The ports of its areas: which channel interrupts, and the commands, the states and the lists.
pub const PORTS: [u64; 2] = [0x40a, 0x410];
const LISTS: u64 = 0x10;

state! {
    pub struct I82374State: "i82374", version 1 {
        commands: [u8; 8],
    }
}

pub struct I82374(I82374State);

impl Device for I82374 {
    const NAME: &'static str = "i82374";
    type Setup = ();
    type State = I82374State;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(I82374(I82374State { commands: [0; 8] }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("i82374", 1).works(Size::One, Size::One), Area::new("i82374", 0x30)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut I82374State {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.0.commands = [0; 8];
    }
    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        // The commands and the lists are only written, and a list only whole.
        let written = place.area == 1 && (place.at < 8 || place.at >= LISTS && size == Size::Four);
        if written { u64::MAX } else { 0 }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, _: &mut Cx) {
        if place.area == 1
            && size == Size::One
            && let Some(to) = self.0.commands.get_mut(place.at as usize)
        {
            *to = value as u8;
        }
    }
}

#[cfg(test)]
mod tests;
