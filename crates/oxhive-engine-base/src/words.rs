// Own
//! The small words: times, sizes, places, letters.
use std::borrow::Cow;
use std::fmt;

/// Nanoseconds of the clock of the machine, which begins at 0 and stops when the machine does.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Hash)]
pub struct Ns(pub u64);

impl Ns {
    /// Later than anything.
    pub const NEVER: Ns = Ns(u64::MAX);
    pub const SECOND: u64 = 1_000_000_000;

    pub fn after(self, ns: u64) -> Ns {
        Ns(self.0.saturating_add(ns))
    }
    /// How long since `before`; 0 if it is later.
    pub fn since(self, before: Ns) -> u64 {
        self.0.saturating_sub(before.0)
    }
}

/// How wide an access is, in bytes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[repr(u8)]
pub enum Size {
    One = 1,
    Two = 2,
    Four = 4,
    Eight = 8,
}

impl Size {
    pub const fn bytes(self) -> usize {
        self as usize
    }
    /// What a register of this width can hold.
    pub const fn mask(self) -> u64 {
        u64::MAX >> (64 - 8 * self as u32)
    }
    pub const fn of(bytes: usize) -> Option<Size> {
        match bytes {
            1 => Some(Size::One),
            2 => Some(Size::Two),
            4 => Some(Size::Four),
            8 => Some(Size::Eight),
            _ => None,
        }
    }
}

/// A register of a device: which of its areas, and how far from its beginning. It is always inside of the area.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Place {
    pub area: u16,
    pub at: u64,
}

/// Where addresses mean something. A board makes more of them for its buses (the configuration of PCI is one).
///
/// The numbers that are taken, so that two do not use the same one: 0 and 1, below; 2, what is asked of devices by a name, that no guest reaches; 4, the registers of an interrupt controller that only a processor reaches (IMSIC); 5, the port of VMware; 6 and 7, what the two flashes have; 8 to 10, the memory, that of SMM and what is closed (the host of PCI); 11, the firmware;
/// 12 to 15, the interrupts; from 16 on, the buses of PCI, or whatever a test without them wants; from 0x8000 to 0xfffe, the memory that each device brings, by its number in the machine; 0xffff, the laws. Whoever takes one writes it here.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct Space(pub u16);

impl Space {
    pub const MEMORY: Space = Space(0);
    pub const PORTS: Space = Space(1);
}

/// A piece of one space in which a piece of another one is seen, whoever is there: areas, memory and more windows. Where that one has nobody, it is as if there were no window. One that shows a space
/// from which it is seen itself shows nothing.
///
/// So a window closes nothing by itself: through the places of the other space where there is nobody, what is under the window is seen, also if it was to be hidden. Whoever closes something puts under it, and over what is closed, another
/// window to something that has all its places taken, as the ones of `host::CLOSED` in the bridges of PCI. `Cx::close` closes memory to the devices too.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Window {
    pub space: Space,
    pub at: u64,
    pub len: u64,
    /// Over which others it is seen: over all those with less. Give another number to each one that can meet others.
    pub rank: i32,
    /// Where the piece begins that it shows.
    pub shows: (Space, u64),
    /// What is written in it is lost.
    pub read_only: bool,
    /// What is written where this one shows memory goes to this area of its owner instead, as far from the beginning of the area as it was from that of the window: a flash is memory for who reads it and takes orders
    /// from who writes it. The memory has to be `read_only`, or nobody would come out of the guest to say it. One of the board has no owner, and cannot have it.
    pub written: Option<u16>,
}

/// Which byte of a register goes first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Order {
    Little,
    Big,
}

impl Order {
    /// Up to eight bytes as a number.
    pub fn number(self, bytes: &[u8]) -> u64 {
        let add = |n: u64, b: &u8| n << 8 | u64::from(*b);
        match self {
            Order::Little => bytes.iter().rev().fold(0, add),
            Order::Big => bytes.iter().fold(0, add),
        }
    }
    /// The lowest bytes of a number, as many as `out` has.
    pub fn bytes(self, number: u64, out: &mut [u8]) {
        let mut n = number;
        let mut one = |b: &mut u8| {
            *b = n as u8;
            n >>= 8;
        };
        match self {
            Order::Little => out.iter_mut().for_each(&mut one),
            Order::Big => out.iter_mut().rev().for_each(&mut one),
        }
    }
}

/// Why something was not accepted, for a person.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Refused(pub Cow<'static, str>);

impl Refused {
    pub fn new(why: impl Into<Cow<'static, str>>) -> Refused {
        Refused(why.into())
    }
}
impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Refused {}

/// Up to N letters in their order, in place: it never asks for memory.
#[derive(Clone)]
pub struct Fifo<const N: usize> {
    letters: [u8; N],
    len: u16,
}

impl<const N: usize> Fifo<N> {
    pub const fn new() -> Self {
        assert!(N <= u16::MAX as usize);
        Fifo { letters: [0; N], len: 0 }
    }
    /// The first ones of `letters`, as many as there is room for.
    pub fn of(letters: &[u8]) -> Self {
        let mut f = Self::new();
        for l in letters {
            f.push(*l);
        }
        f
    }
    pub fn as_slice(&self) -> &[u8] {
        &self.letters[..self.len()]
    }
    pub fn len(&self) -> usize {
        usize::from(self.len).min(N)
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn is_full(&self) -> bool {
        self.len() == N
    }
    pub fn room(&self) -> usize {
        N - self.len()
    }
    /// False, and nothing changes, if it was full.
    pub fn push(&mut self, letter: u8) -> bool {
        let at = self.len();
        match self.letters.get_mut(at) {
            Some(l) => {
                *l = letter;
                self.len += 1;
                true
            }
            None => false,
        }
    }
    /// The oldest one.
    pub fn pop(&mut self) -> Option<u8> {
        let len = self.len();
        let first = *self.as_slice().first()?;
        self.letters.copy_within(1..len, 0);
        self.len -= 1;
        Some(first)
    }
    pub fn clear(&mut self) {
        self.len = 0;
    }
}
impl<const N: usize> Default for Fifo<N> {
    fn default() -> Self {
        Self::new()
    }
}
impl<const N: usize> PartialEq for Fifo<N> {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}
impl<const N: usize> fmt::Debug for Fifo<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_slice().fmt(f)
    }
}

/// The number of something asked outside. The state of a device has one that counts them, so that it goes on where it was.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct Ask(pub u64);

impl Ask {
    /// The number for a new request; the next one stays here.
    pub fn take(&mut self) -> Ask {
        let now = *self;
        self.0 = self.0.wrapping_add(1);
        now
    }
}
