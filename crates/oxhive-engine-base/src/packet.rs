// Own
//! What goes through a network: a packet, and what somebody still has to do with it before it is on a cable.
//!
//! Whoever is outside takes a packet with any work from a device, and does it if what is beyond cannot. A device says which it takes.
use crate::device::Pieces;
use std::sync::Arc;

crate::choice! {
    /// What is inside of a packet that is still to be cut.
    pub enum Cutting {
        Tcp4 = 1,
        Tcp6 = 2,
        /// Each piece is a datagram of its own.
        Udp = 3,
        /// One datagram, in fragments of IP.
        Fragments = 4,
    }
}

crate::state! {
    /// It goes in several packets: each one with the first `head` bytes, put right, and up to `size` of what is after them.
    #[derive(Copy, Eq)]
    pub struct Cut: "cut", version 1 {
        pub kind: Cutting,
        /// Only the first one says that there was too much traffic (CWR).
        pub ecn: bool,
        pub head: u16,
        pub size: u16,
    }
}

crate::state! {
    /// With nothing in it, a packet that is ready. It may come from the guest: no number of it is to be trusted.
    #[derive(Copy, Eq, Default)]
    pub struct Work: "work of a packet", version 1 {
        /// From the first byte, the sum of all that there is to the end has to be put so many bytes after it. What is there has already the part of the addresses.
        pub sum: Option<(u16, u16)>,
        pub cut: Option<Cut>,
        /// Its sums were looked at, and they are right.
        pub good: bool,
    }
}

crate::state! {
    /// From the first address on, without the sum at the end (CRC). A copy costs nothing: they are the same bytes.
    #[derive(Eq)]
    pub struct Packet: "packet", version 1 {
        pub bytes: Arc<[u8]>,
        pub work: Work,
    }
}

/// Where the bytes of one that goes out are.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Frame {
    /// The device made it.
    Own(Arc<[u8]>),
    /// Still in the memory of the guest, who may change it meanwhile.
    Guest(Pieces),
}

/// How many bytes of a packet come apart in `Arrived`: with them a device knows for whom it is, also behind a tag of VLAN.
pub const FIRST: usize = 18;

/// A packet that is already in buffers of the guest (`Request::Into`), but for its beginning. One that the device leaves out, as it is not for its guest, may stay in those buffers all the same: the guest has not been told of
/// them, but it may read them. Whoever wants that it never sees something stops it before.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Arrived {
    /// Of a shorter one, zeros after its end.
    pub first: [u8; FIRST],
    /// All of it, with those.
    pub len: u32,
    /// How many buffers it has, one at least.
    pub buffers: u16,
    pub work: Work,
}

/// The work that a device accepts to be left in what it hears.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Takes {
    pub sum: bool,
    pub cut: bool,
}
