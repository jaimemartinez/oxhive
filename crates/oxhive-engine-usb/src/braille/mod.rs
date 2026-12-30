// Own
//! `usb-braille`: a display that is read with the fingers, of Baum. It is the port of [`crate::serial`] with another number, and at the other end somebody who speaks as the display.
use crate::gadget::Usb;
use crate::serial::Serial;
use oxhive_engine_base::Kind;

pub static KIND: Kind = Kind::of::<Usb<Serial<true>>>();
