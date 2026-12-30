// Own
//! What a controller and the devices of its ports say to each other. Each one is a device of the engine, and none calls another: they are joined by lines, and all of this goes in the two numbers of a message.
//!
//! **Lines of a device.** `usb-speeds` says at which speeds it can go, one line for each; `usb-there` is high while it is plugged, and is the last one to go up. By `usb-there` it also answers. `usb` enters it.
//! **Lines of whoever has ports**, a controller or a hub: `usb-port-there` has the five of each port, and by `usb-port` it speaks, one for each. [`plug`] joins them.
//!
//! **A packet** is said by its pieces, one after another, and then by the packet itself. They are pieces of the memory of the guest: the device takes from them and puts in them, and no byte is copied on the way. For each
//! packet there is one [`Said::Done`], with its number, unless its device is reset or taken out. One that is [`Order::Cancel`]led is answered with [`Said::Done`] or with [`Said::Over`]: until then it may be writing in that memory,
//! and the controller does not tell its guest that it has ended.
//!
//! **The way** says through which hubs it goes: 4 bits for the port of each one, the nearest in the lowest ones, as in the route of xHCI. 0 is the device of the port itself.
use oxhive_engine_base::state::{Bytes, Value};
use oxhive_engine_base::{Lines, Machine, Refused, Shape, Slot, choice};
use std::sync::Arc;

choice! {
    /// How fast a port goes.
    pub enum Speed { Low = 0, Full = 1, High = 2, Super = 3 }
}

impl Speed {
    pub const ALL: [Speed; 4] = [Speed::Low, Speed::Full, Speed::High, Speed::Super];
    pub const fn bit(self) -> u8 {
        1 << self as u8
    }
    /// The highest one that both have.
    pub fn best(one: u8, other: u8) -> Option<Speed> {
        Speed::ALL.into_iter().rev().find(|s| one & other & s.bit() != 0)
    }
    pub fn name(self) -> &'static str {
        ["low", "full", "high", "super"][self as usize]
    }
    /// In millions of bits in each second.
    pub fn megabits(self) -> &'static str {
        ["1.5", "12", "480", "5000"][self as usize]
    }
}

choice! {
    /// What a packet does.
    pub enum Way { Out = 0, In = 1, Setup = 2 }
}

/// A piece of the memory of the guest, or up to 8 bytes that came in the order itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Piece {
    Memory { at: u64, len: u32 },
    Bytes { bytes: [u8; 8], len: u8 },
    /// Alone in its packet, that goes in. Its bytes do not go to the memory of the guest: they come with the answer ([`Said::Bytes`]), and the controller puts them there if the guest still wants them. It is for
    /// those controllers that cannot know when the guest takes something back.
    Back { len: u32 },
}
impl Piece {
    pub fn len(&self) -> u32 {
        match self {
            Piece::Memory { len, .. } | Piece::Back { len } => *len,
            Piece::Bytes { len, .. } => (*len).into(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
impl Value for Piece {
    fn kind(out: &mut String) {
        out.push_str("piece");
    }
    fn put(&self, out: &mut Vec<u8>) {
        match self {
            Piece::Memory { at, len } => (0u8, (*at, *len)).put(out),
            Piece::Back { len } => (2u8, (0u64, *len)).put(out),
            Piece::Bytes { bytes, len } => (1u8, (u64::from_le_bytes(*bytes), u32::from(*len))).put(out),
        }
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        match <(u8, (u64, u32))>::get(from)? {
            (0, (at, len)) => Ok(Piece::Memory { at, len }),
            (1, (bytes, len @ 0..=8)) => Ok(Piece::Bytes { bytes: bytes.to_le_bytes(), len: len as u8 }),
            (2, (0, len)) => Ok(Piece::Back { len }),
            _ => Err(Refused::new("that is no piece of a packet")),
        }
    }
}

/// So many pieces may a packet have. A controller sends no more, and a device forgets those that are over.
pub const PIECES: usize = 1024;
/// So many packets may a device have under way. More are answered with [`Status::Failed`].
pub const PACKETS: usize = 512;

/// What a packet is, besides its pieces.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Packet {
    pub way: Way,
    /// 0 to 15.
    pub end: u8,
    /// 0 if the end has no streams.
    pub stream: u16,
    /// Of the end 0: it is the whole request, from its setup (said before with [`Order::Setup`]) to its end, and its pieces are its data.
    pub whole: bool,
    /// The guest takes the end for one of those that go by the clock. If it is not, or the other way round, the packet does not reach the device.
    pub timed: bool,
    /// Each controller counts its own.
    pub number: u32,
}

/// From whoever has the port.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Order {
    Piece(Piece),
    /// The 8 bytes of the setup of the request that comes.
    Setup([u8; 8]),
    Packet(Packet),
    Cancel(u32),
    /// The port is reset, and goes at that speed. All that the device had under way is forgotten, and [`Said::Over`] says so of each. The reset has its answer: [`Said::Done`] with this number.
    Reset(Speed, u32),
}

choice! {
    /// How a packet ended.
    pub enum Status {
        Good = 0,
        /// It has nothing now, or takes nothing now. If it is asked again after [`Said::Ready`] nothing is lost.
        Nothing = 1,
        Stall = 2,
        /// It had more than was asked for.
        Babble = 3,
        /// There is nobody there.
        Nobody = 4,
        Failed = 5,
    }
}

/// From a device.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Said {
    /// So many bytes went.
    Done { number: u32, status: Status, len: u32 },
    /// Up to 8 bytes of a packet whose piece is [`Piece::Back`], in their order. After them comes [`Said::Done`].
    Bytes { number: u32, bytes: [u8; 8], len: u8 },
    /// A packet that was cancelled is over, and does nothing more.
    Over(u32),
    /// The end has something now, after having had nothing. `wakes`: and the guest wants a port that sleeps to be awakened by it.
    Ready { way: Way, end: u8, stream: u16, wakes: bool },
    /// It took this address.
    Address(u8),
    /// What was at the end of this way is there no more. Only hubs say it.
    Gone,
}

fn number(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b))
}
fn pack(kind: u64, route: u32, rest: u64) -> u64 {
    kind << 60 | u64::from(route & 0xf_ffff) << 40 | rest & 0xff_ffff_ffff
}
/// The way of a message, which is in the same place in all of them.
pub fn route(at: u64) -> u32 {
    (at >> 40) as u32 & 0xf_ffff
}
/// The same message with another way.
pub fn with_route(at: u64, route: u32) -> u64 {
    at & !(0xf_ffff << 40) | u64::from(route & 0xf_ffff) << 40
}
fn way(n: u64) -> Option<Way> {
    [Way::Out, Way::In, Way::Setup].get(n as usize & 3).copied()
}

impl Order {
    pub fn pack(self, route: u32) -> (u64, u64) {
        match self {
            Order::Piece(Piece::Memory { at, len }) => (pack(1, route, len.into()), at),
            Order::Piece(Piece::Bytes { bytes, len }) => (pack(2, route, len.into()), u64::from_le_bytes(bytes)),
            Order::Piece(Piece::Back { len }) => (pack(7, route, len.into()), 0),
            Order::Setup(bytes) => (pack(3, route, 0), u64::from_le_bytes(bytes)),
            Order::Packet(p) => (pack(4, route, p.way as u64 | u64::from(p.end & 15) << 2 | u64::from(p.whole) << 6 | u64::from(p.timed) << 7 | u64::from(p.stream) << 8), p.number.into()),
            Order::Cancel(number) => (pack(5, route, 0), number.into()),
            Order::Reset(speed, number) => (pack(6, route, speed as u64), number.into()),
        }
    }
    /// `None` if it is none of them.
    pub fn read(at: u64, data: u64) -> Option<Order> {
        let len = at as u32;
        Some(match at >> 60 {
            1 => Order::Piece(Piece::Memory { at: data, len }),
            2 => Order::Piece(Piece::Bytes { bytes: data.to_le_bytes(), len: len.min(8) as u8 }),
            3 => Order::Setup(data.to_le_bytes()),
            4 => Order::Packet(Packet { way: way(at)?, end: (at >> 2) as u8 & 15, whole: at >> 6 & 1 != 0, timed: at >> 7 & 1 != 0, stream: (at >> 8) as u16, number: data as u32 }),
            5 => Order::Cancel(data as u32),
            7 => Order::Piece(Piece::Back { len }),
            6 => Order::Reset(Speed::ALL[at as usize & 3], data as u32),
            _ => return None,
        })
    }
}

impl Said {
    pub fn pack(self, route: u32) -> (u64, u64) {
        match self {
            Said::Done { number, status, len } => (pack(1, route, status as u64), u64::from(number) << 32 | u64::from(len)),
            Said::Bytes { number, bytes, len } => (pack(6, route, u64::from(len & 15) << 32 | u64::from(number)), u64::from_le_bytes(bytes)),
            Said::Over(number) => (pack(2, route, 0), number.into()),
            Said::Ready { way, end, stream, wakes } => (pack(3, route, way as u64 | u64::from(end & 15) << 2 | u64::from(wakes) << 6 | u64::from(stream) << 8), 0),
            Said::Address(n) => (pack(4, route, 0), n.into()),
            Said::Gone => (pack(5, route, 0), 0),
        }
    }
    pub fn read(at: u64, data: u64) -> Option<Said> {
        const STATUS: [Status; 6] = [Status::Good, Status::Nothing, Status::Stall, Status::Babble, Status::Nobody, Status::Failed];
        Some(match at >> 60 {
            1 => Said::Done { number: (data >> 32) as u32, status: *STATUS.get(at as usize & 0xff)?, len: data as u32 },
            2 => Said::Over(data as u32),
            3 => Said::Ready { way: way(at)?, end: (at >> 2) as u8 & 15, wakes: at >> 6 & 1 != 0, stream: (at >> 8) as u16 },
            4 => Said::Address(data as u8 & 0x7f),
            5 => Said::Gone,
            6 => Said::Bytes { number: at as u32, bytes: data.to_le_bytes(), len: ((at >> 32) as u8 & 15).min(8) },
            _ => return None,
        })
    }
}

/// What the lines of one port say: which speeds in the lowest 4 bits, and that somebody is there in the fifth one.
pub const THERE: u8 = 1 << 4;
pub const LINES: u16 = 5;

/// The lines of whoever has so many ports, after those that it has: those that enter, and those that leave.
pub fn ports(count: u16, first_in: u16, first_out: u16) -> [Lines; 2] {
    [Lines { name: "usb-port-there", first: first_in, count: count * LINES }, Lines { name: "usb-port", first: first_out, count }]
}

fn first(lines: &[Lines], name: &str) -> Option<(u16, u16)> {
    lines.iter().find(|l| l.name == name).map(|l| (l.first, l.count))
}

/// How many ports it has.
pub fn count(shape: &Shape) -> u16 {
    first(&shape.lines_out, "usb-port").map_or(0, |l| l.1)
}

/// Joins a device to a port, counted from 0, of a controller or of a hub. The device is reset after this, and then it is seen.
pub fn plug(machine: &Machine, host: &Arc<Slot>, port: u16, device: &Arc<Slot>) -> Result<(), Refused> {
    let no = || Refused::new("that is no port and no device of USB");
    let (enters, _) = first(&host.shape().lines_in, "usb-port-there").ok_or_else(no)?;
    let (leaves, count) = first(&host.shape().lines_out, "usb-port").ok_or_else(no)?;
    let (orders, _) = first(&device.shape().lines_in, "usb").ok_or_else(no)?;
    let (speeds, _) = first(&device.shape().lines_out, "usb-speeds").ok_or_else(no)?;
    if port >= count {
        return Err(no());
    }
    machine.join(host, leaves + port, device, orders);
    for n in 0..LINES {
        machine.join(device, speeds + n, host, enters + port * LINES + n);
    }
    Ok(())
}

/// The speeds that a device has, once it was reset: a bit for each.
pub fn speeds(device: &Slot) -> u8 {
    let Some((first, _)) = first(&device.shape().lines_out, "usb-speeds") else { return 0 };
    let high = device.holds().0;
    (0..4).filter(|n| high.get(usize::from(first + n)) == Some(&true)).fold(0, |all, n| all | 1 << n)
}

/// The line, always high, by which a controller of USB 1 says that it can be a companion.
pub fn companion(first: u16) -> Lines {
    Lines { name: "usb-is-companion", first, count: 1 }
}
/// Gives a port of a controller of high speed to a companion too: what is plugged there is seen by the one that the guest wants.
pub fn accompany(machine: &Machine, host: &Arc<Slot>, port: u16, companion: &Arc<Slot>, its_port: u16) -> Result<(), Refused> {
    let no = || Refused::new("those are no controllers that can share a port");
    let (is, _) = first(&companion.shape().lines_out, "usb-is-companion").ok_or_else(no)?;
    let (its_orders, count) = first(&companion.shape().lines_out, "usb-port").ok_or_else(no)?;
    let (its_there, _) = first(&companion.shape().lines_in, "usb-port-there").ok_or_else(no)?;
    let (there, ports) = first(&host.shape().lines_in, "usb-companion-there").ok_or_else(no)?;
    let (orders, _) = first(&host.shape().lines_in, "usb-companion-orders").ok_or_else(no)?;
    let (shown, _) = first(&host.shape().lines_out, "usb-companion").ok_or_else(no)?;
    if port >= ports || its_port >= count {
        return Err(no());
    }
    machine.join(companion, is, host, there + port);
    machine.join(companion, its_orders + its_port, host, orders + port);
    for n in 0..LINES {
        machine.join(host, shown + port * LINES + n, companion, its_there + its_port * LINES + n);
    }
    Ok(())
}
/// Whether it can have companions.
pub fn has_companions(shape: &Shape) -> bool {
    first(&shape.lines_in, "usb-companion-there").is_some()
}
/// The speeds of the ports of a controller or of a hub.
pub fn admits(shape: &Shape) -> u8 {
    if has_companions(shape) {
        Speed::High.bit()
    } else if first(&shape.lines_out, "usb-is-companion").is_some() || first(&shape.lines_in, "usb").is_some() {
        Speed::Low.bit() | Speed::Full.bit()
    } else {
        15
    }
}

/// The 8 bytes of a request.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Request {
    /// The kind of request in the high byte, and which one in the low one.
    pub what: u16,
    pub value: u16,
    pub index: u16,
    pub len: u16,
}
impl Request {
    pub fn read(b: [u8; 8]) -> Request {
        let word = |at: usize| number(&b[at..at + 2]) as u16;
        Request { what: u16::from(b[0]) << 8 | u16::from(b[1]), value: word(2), index: word(4), len: word(6) }
    }
    pub fn bytes(self) -> [u8; 8] {
        let ([v, w], [i, j], [l, m]) = (self.value.to_le_bytes(), self.index.to_le_bytes(), self.len.to_le_bytes());
        [(self.what >> 8) as u8, self.what as u8, v, w, i, j, l, m]
    }
    /// Its data come from the device.
    pub fn is_in(self) -> bool {
        self.what & 0x8000 != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let packet = Packet { way: Way::In, end: 15, stream: 0xabcd, whole: true, timed: true, number: u32::MAX };
        for o in [
            Order::Piece(Piece::Memory { at: u64::MAX, len: u32::MAX }),
            Order::Piece(Piece::Bytes { bytes: [1, 2, 3, 4, 5, 6, 7, 8], len: 8 }),
            Order::Piece(Piece::Back { len: 1280 }),
            Order::Setup([9; 8]),
            Order::Packet(packet),
            Order::Cancel(7),
            Order::Reset(Speed::Super, 8),
        ] {
            let (at, data) = o.pack(0xf_4321);
            assert_eq!((Order::read(at, data), route(at)), (Some(o), 0xf_4321));
            assert_eq!(route(with_route(at, 5)), 5);
            assert_eq!(Order::read(with_route(at, 5), data), Some(o));
        }
        for s in [
            Said::Done { number: 0xffff_fffe, status: Status::Failed, len: 0xffff_ffff },
            Said::Bytes { number: 0xffff_fffe, bytes: [8; 8], len: 7 },
            Said::Over(3),
            Said::Ready { way: Way::In, end: 1, stream: 9, wakes: true },
            Said::Address(127),
            Said::Gone,
        ] {
            let (at, data) = s.pack(0x12);
            assert_eq!((Said::read(at, data), route(at)), (Some(s), 0x12));
        }
        assert!(Order::read(0, 0).is_none() && Order::read(4 << 60 | 3, 0).is_none() && Said::read(1 << 60 | 6, 0).is_none() && Said::read(7 << 60, 0).is_none());
        let r = Request { what: 0x8006, value: 0x0302, index: 0x409, len: 255 };
        assert_eq!(Request::read(r.bytes()), r);
    }

    #[test]
    fn the_speed_is_the_best_that_both_have() {
        assert_eq!(Speed::best(0b0110, 0b1110), Some(Speed::High));
        assert_eq!(Speed::best(0b0001, 0b1000), None);
    }
}
