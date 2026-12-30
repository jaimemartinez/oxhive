// Own
//! The devices of the bus as a person sees them.
use crate::gadget::{Both, Gadget};
use crate::wire::Speed;
use crate::{audio, braille, ccid, emulated_key, hid, hub, key, keyboard, mouse, mtp, network, redir, serial, tablet, wacom};
use oxhive_engine_base::{Kind, State};

/// The speed that a controller gave it, and its address.
type Seen = (Option<Speed>, u8);

/// One that can be plugged in a port, and not a controller.
pub struct Known {
    pub kind: &'static Kind,
    /// The name that it says to the guest.
    pub product: &'static str,
    /// Itself holds others.
    pub is_hub: bool,
    seen: fn(&[u8]) -> Option<Seen>,
}

impl Known {
    /// Its speed, if the guest looked at it, and the address that the guest gave it, by its state.
    pub fn seen(&self, state: &[u8]) -> Option<Seen> {
        (self.seen)(state)
    }
}

const fn known<G: Gadget>(kind: &'static Kind, product: &'static str) -> Known {
    Known {
        kind,
        product,
        is_hub: false,
        seen: |state| Both::<G::State>::from_bytes(state).ok().map(|s| s.usb.place()),
    }
}

pub static KNOWN: &[Known] = &[
    known::<hid::Hid<tablet::Is>>(&tablet::KIND, "QEMU USB Tablet"),
    known::<hid::Hid<mouse::Is>>(&mouse::KIND, "QEMU USB Mouse"),
    known::<hid::Hid<keyboard::Is>>(&keyboard::KIND, "QEMU USB Keyboard"),
    known::<wacom::Pen>(&wacom::KIND, "QEMU PenPartner Tablet"),
    known::<network::Card>(&network::KIND, "QEMU USB Network Interface"),
    known::<serial::Serial<false>>(&serial::KIND, "QEMU USB Serial"),
    known::<serial::Serial<true>>(&braille::KIND, "QEMU USB Braille"),
    known::<ccid::Reader>(&ccid::KIND, "QEMU USB CCID"),
    known::<key::Key<false>>(&key::KIND, "QEMU U2F USB key"),
    known::<key::Key<true>>(&emulated_key::KIND, "QEMU U2F USB key"),
    known::<audio::Card>(&audio::KIND, "QEMU USB Audio Interface"),
    known::<redir::Far>(&redir::KIND, "USB Redirection Device"),
    known::<mtp::Mtp>(&mtp::KIND, "QEMU USB MTP"),
    Known { is_hub: true, ..known::<hub::Hub>(&hub::KIND, "QEMU USB Hub") },
];
