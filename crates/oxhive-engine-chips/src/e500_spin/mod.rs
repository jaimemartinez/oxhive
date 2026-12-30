// Spec: docs/engine-specs/e500.md
// Public: Power.org Standard for Embedded Power Architecture Platform Requirements (ePAPR) 1.1, chapter 5.5
//! The room where the other processors of an e500 board wait: 32 bytes for each one, where another one writes from where it has to begin.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Spin>();

/// How many there can be, and the numbers of four bytes that each one has.
pub const MOST: usize = 32;
const EACH: usize = 8;
/// In those: the high part of the address and the low one, that of what it finds in R3, one free, and its number.
const LOW: usize = 1;
const NUMBER_IN: usize = 3;
const NUMBER: usize = 5;

state! {
    pub struct SpinState: "e500-spin", version 1 {
        words: [[u32; 8]; 32],
    }
}

/// It has a line for each processor. By that of one that has to begin a message comes: `at` is the address and `data` what it finds in R3.
pub struct Spin(SpinState);

impl Spin {
    fn fresh() -> SpinState {
        let mut words = [[0; EACH]; MOST];
        for (n, w) in (0..).zip(&mut words) {
            (w[LOW], w[NUMBER_IN], w[NUMBER]) = (1, n, n);
        }
        SpinState { words }
    }
    fn byte(&self, at: u64) -> u8 {
        let at = at as usize;
        self.0.words.as_flattened().get(at / 4).map_or(0, |w| w.to_be_bytes()[at % 4])
    }
}

impl Device for Spin {
    const NAME: &'static str = "e500-spin";
    type Setup = ();
    type State = SpinState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Spin(Spin::fresh()))
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("e500 spin pv device", (MOST * EACH * 4) as u64).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).order(Order::Big)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "starts", first: 0, count: MOST as u16 }],
        }
    }
    fn state(&mut self) -> &mut SpinState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.0 = Spin::fresh();
    }
    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        (0..size.bytes() as u64).fold(0, |all, n| all << 8 | u64::from(self.byte(place.at + n)))
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        for n in 0..size.bytes() as u64 {
            let at = (place.at + n) as usize;
            let byte = (value >> (8 * (size.bytes() as u64 - 1 - n))) as u8;
            if let Some(w) = self.0.words.as_flattened_mut().get_mut(at / 4) {
                let mut b = w.to_be_bytes();
                b[at % 4] = byte;
                *w = u32::from_be_bytes(b);
            }
        }
        let n = place.at as usize / (EACH * 4);
        let Some(w) = self.0.words.get(n) else { return };
        // The low part of the address is what lets it go. The first one never waits here.
        let touches = place.at % 32 < 8 && place.at % 32 + size.bytes() as u64 > 4;
        if n > 0 && touches && w[LOW] & 1 == 0 {
            let long = |n: usize| u64::from(w[n]) << 32 | u64::from(w[n + 1]);
            cx.send(n as u16, long(0), long(2));
        }
    }
}
