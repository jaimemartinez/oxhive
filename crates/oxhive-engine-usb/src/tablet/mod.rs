// Own
//! A tablet: it says where the pointer is, and so that of the guest goes with that of the person. Every machine of Oxhive has one.
use crate::gadget::Usb;
use crate::hid::{Hid, What, Which};
use oxhive_engine_base::Kind;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Tablet>();

pub struct Is;
impl Which for Is {
    const NAME: &'static str = "usb-tablet";
    const WHAT: What = What::Tablet;
}
pub type Tablet = Usb<Hid<Is>>;
