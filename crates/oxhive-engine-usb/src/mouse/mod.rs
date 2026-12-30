// Own
//! A mouse.
use crate::gadget::Usb;
use crate::hid::{Hid, What, Which};
use oxhive_engine_base::Kind;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Mouse>();

pub struct Is;
impl Which for Is {
    const NAME: &'static str = "usb-mouse";
    const WHAT: What = What::Mouse;
}
pub type Mouse = Usb<Hid<Is>>;
