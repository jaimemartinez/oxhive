// Own
//! A keyboard.
use crate::gadget::Usb;
use crate::hid::{Hid, What, Which};
use oxhive_engine_base::Kind;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Keyboard>();

pub struct Is;
impl Which for Is {
    const NAME: &'static str = "usb-kbd";
    const WHAT: What = What::Keyboard;
}
pub type Keyboard = Usb<Hid<Is>>;
