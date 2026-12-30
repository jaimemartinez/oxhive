// Spec: docs/engine-specs/riscv-virt.md
//! The word with which a guest ends the machine or starts it again: `sifive,test0`. In its low half 0x5555 ends it well, 0x3333 as a fault, both with the high half as the code with which the program ends; 0x7777 starts it again.
//!
//! Of the code, the program can only give its lowest eight bits.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<SifiveTest>();

state! {
    /// It keeps nothing.
    pub struct SifiveTestState: "riscv.sifive.test", version 1 {
        nothing: bool,
    }
}

const FAIL: u16 = 0x3333;
const PASS: u16 = 0x5555;
const RESET: u16 = 0x7777;

pub struct SifiveTest {
    order: Order,
    s: SifiveTestState,
}

impl Device for SifiveTest {
    const NAME: &'static str = "riscv.sifive.test";
    type Setup = Order;
    type State = SifiveTestState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "endianness", kind: "number", about: "1, its highest byte goes first; 2, the lowest" }];
    fn setup(options: &Options) -> Result<Order, Refused> {
        order(options)
    }
    fn new(order: Order) -> Result<Self, Refused> {
        Ok(SifiveTest { order, s: SifiveTestState { nothing: false } })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("riscv.sifive.test", 0x1000).accepts(Size::Two, Size::Four).works(Size::Two, Size::Four).order(self.order)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut SifiveTestState {
        &mut self.s
    }
    fn resume(&mut self, _cx: &mut Cx) {}
    fn reset(&mut self, _why: Reset, _cx: &mut Cx) {
        self.s.nothing = false;
    }
    fn read(&mut self, _place: Place, _size: Size, _cx: &mut Cx) -> u64 {
        0
    }
    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        if place.at != 0 {
            return;
        }
        match value as u16 {
            PASS | FAIL => cx.tell(Tell::End((value >> 16) as u8)),
            RESET => cx.tell(Tell::Restart),
            _ => {}
        }
    }
}

/// The option `endianness` of the parts that boards of both kinds have.
pub fn order(options: &Options) -> Result<Order, Refused> {
    match options.number("endianness")? {
        Some(1) => Ok(Order::Big),
        None | Some(2) => Ok(Order::Little),
        Some(n) => Err(Refused::new(format!("endianness={n}: it is 1 or 2"))),
    }
}
