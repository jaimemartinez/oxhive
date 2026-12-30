// Own
//! `u2f-emulated`: the key of [`crate::key`], with a program at the other end.
use crate::gadget::Usb;
use crate::key::Key;
use oxhive_engine_base::Kind;

pub static KIND: Kind = Kind::of::<Usb<Key<true>>>();
