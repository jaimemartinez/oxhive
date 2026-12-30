// Spec: docs/engine-specs/virtio-net.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Network Device"
//! A network card. What it sends goes from the memory of the guest to whoever is outside.
//!
//! **What it hears.** With a guest that takes packets in several buffers, some of its buffers are lent to the outside and packets come straight to them, but for their beginning: with it the card sees whose each one is, and only
//! then it writes it and gives the buffers back. Those of one that is not for the guest stay for the next one. With any other guest, or with no buffers yet, packets come here first.
//!
//! What was heard and has no buffer yet waits in its state, never more than was asked for. Nothing else is asked for until it is given.
use crate::agree::{Agreed, Config, Cx, Virtio};
use crate::bytes::{front, scatter, skip};
use crate::queue::{Chain, Fault, MOST_PIECES, Tag, bytes_of};
use crate::{Look, Mmio, Work, pci};
use oxhive_engine_base::packet::{Arrived, Cut, Cutting, Frame, Packet, Takes, Work as Rest};
use oxhive_engine_base::{Answer, Ask, Buffer, Kind, Opt, Options, APART, Pieces, Refused, Request, state};
use std::ops::Range;

mod loans;
#[cfg(test)]
mod tests;
use loans::Loans;

pub static KIND: Kind = Kind::of::<Mmio<Net>>();
pub static PCI: [Kind; 3] = pci::kinds::<Net>();

mod feature {
    pub const SUM: u64 = 1 << 0;
    pub const GUEST_SUM: u64 = 1 << 1;
    pub const OFFLOADS: u64 = 1 << 2;
    pub const MTU: u64 = 1 << 3;
    pub const MAC: u64 = 1 << 5;
    pub const GUEST_TSO4: u64 = 1 << 7;
    pub const GUEST_TSO6: u64 = 1 << 8;
    pub const GUEST_ECN: u64 = 1 << 9;
    pub const TSO4: u64 = 1 << 11;
    pub const TSO6: u64 = 1 << 12;
    pub const ECN: u64 = 1 << 13;
    pub const UFO: u64 = 1 << 14;
    pub const MERGES: u64 = 1 << 15;
    pub const STATUS: u64 = 1 << 16;
    pub const CONTROL: u64 = 1 << 17;
    pub const FILTER: u64 = 1 << 18;
    pub const VLAN: u64 = 1 << 19;
    pub const FILTER_MORE: u64 = 1 << 20;
    pub const ANNOUNCE: u64 = 1 << 21;
    pub const PAIRS: u64 = 1 << 22;
    pub const SET_MAC: u64 = 1 << 23;
    pub const GUEST_USO4: u64 = 1 << 54;
    pub const GUEST_USO6: u64 = 1 << 55;
    pub const USO: u64 = 1 << 56;
    pub const SPEED: u64 = 1 << 63;
}
/// What the guest can turn on and off while it runs.
const OFFLOADS: u64 = feature::GUEST_SUM | feature::GUEST_TSO4 | feature::GUEST_TSO6 | feature::GUEST_ECN | feature::GUEST_USO4 | feature::GUEST_USO6;
/// All the kinds of packets that are still to be cut. The outside is only told whether they may come, so either all of them may or none.
const CUTS: u64 = OFFLOADS & !feature::GUEST_SUM;

/// Before each packet: 12 bytes, or 10 in the old interface without `MERGES`.
const HEAD: usize = 12;
const LINK_UP: u16 = 1;
const ANNOUNCE: u16 = 2;
/// How many packets are heard at once, and what the longest one has.
const HEARD: u16 = 64;
const LONGEST: usize = 1 << 17;
/// How much of the memory of the guest is lent at once, if it gives so much: a few of the longest packets. And how many buffers.
const LENT: u64 = 4 * (LONGEST as u64 / 2 + 64);
const MOST_LENT: usize = 512;
/// How many packets go in one call.
const AT_ONCE: usize = 256;
const ADDRESSES: usize = 64;
const CONTROL_PLACES: u16 = 64;
const MOST_PAIRS: u16 = 255;

type Mac = (u32, u16);
fn mac(b: [u8; 6]) -> Mac {
    (u32::from_be_bytes([b[0], b[1], b[2], b[3]]), u16::from_be_bytes([b[4], b[5]]))
}
fn bytes(m: Mac) -> [u8; 6] {
    let ([a, b, c, d], [e, f]) = (m.0.to_be_bytes(), m.1.to_be_bytes());
    [a, b, c, d, e, f]
}

state! {
    pub struct NetState: "virtio-net-device", version 2 {
        /// Packets that the outside has.
        work: Work<Sending>,
        /// Of each pair of queues: what was asked for, and what came and has no buffer yet, the first one at the end.
        hearing: Vec<Option<Ask>>,
        waiting: Vec<Vec<Packet>>,
        /// And the buffers that are lent. If there are any, what was asked for comes straight to them.
        lent: loans::All => since 2 else loans::All(Vec::new()),
        /// How many pairs the guest uses.
        pairs: u16,
        mac: Mac,
        /// What it lets pass.
        all: bool,
        all_groups: bool,
        all_own: bool,
        no_groups: bool,
        no_own: bool,
        no_broadcast: bool,
        own: Vec<Mac>,
        groups: Vec<Mac>,
        own_over: bool,
        groups_over: bool,
        vlans: Buffer,
        /// Those of `OFFLOADS` that are on.
        offloads: u64,
        link: bool,
        watching: Option<Ask>,
        announces: bool,
        /// It said its address by itself, and has no answer yet.
        said: Option<Ask>,
    }
}
state! {
    pub struct Sending: "virtio-net-packet", version 1 {
        pair: u8,
        bytes: Pieces,
        rest: Rest,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub mac: [u8; 6],
    pub pairs: u16,
    /// The features of its kind that are offered, but for those that something else decides.
    pub features: u64,
    pub receive: u16,
    pub send: u16,
    pub mtu: Option<u16>,
    pub speed: Option<u32>,
    pub full_duplex: Option<bool>,
}
impl Default for Setup {
    fn default() -> Self {
        let features = SWITCHES.iter().fold(0, |all, (_, bit)| all | bit);
        Setup { mac: [0x52, 0x54, 0, 0x12, 0x34, 0x56], pairs: 1, features, receive: 256, send: 256, mtu: None, speed: None, full_duplex: None }
    }
}

const SWITCHES: &[(&str, u64)] = &[
    ("csum", feature::SUM),
    ("guest_csum", feature::GUEST_SUM),
    ("guest_tso4", feature::GUEST_TSO4),
    ("guest_tso6", feature::GUEST_TSO6),
    ("guest_ecn", feature::GUEST_ECN),
    ("guest_uso4", feature::GUEST_USO4),
    ("guest_uso6", feature::GUEST_USO6),
    ("host_tso4", feature::TSO4),
    ("host_tso6", feature::TSO6),
    ("host_ecn", feature::ECN),
    ("host_ufo", feature::UFO),
    ("host_uso", feature::USO),
    ("mrg_rxbuf", feature::MERGES),
    ("status", feature::STATUS),
    ("ctrl_vq", feature::CONTROL),
    ("ctrl_rx", feature::FILTER),
    ("ctrl_vlan", feature::VLAN),
    ("ctrl_rx_extra", feature::FILTER_MORE),
    ("ctrl_mac_addr", feature::SET_MAC),
    ("ctrl_guest_offloads", feature::OFFLOADS),
    ("guest_announce", feature::ANNOUNCE),
];
const OWN: usize = 9;
const OPTIONS: [Opt; OWN + SWITCHES.len()] = {
    let mut all = [Opt { name: "", kind: "yes", about: "a feature of the card" }; OWN + SWITCHES.len()];
    let own = [
        Opt { name: "mac", kind: "text", about: "its address" },
        Opt { name: "mq", kind: "yes", about: "the guest may use several pairs of queues" },
        Opt { name: "queues", kind: "number", about: "how many pairs there are" },
        Opt { name: "rx_queue_size", kind: "number", about: "the places to receive: a power of 2 from 256 to 1024" },
        Opt { name: "tx_queue_size", kind: "number", about: "the places to send: the same" },
        Opt { name: "host_mtu", kind: "number", about: "the longest packet without its header; 0 says nothing" },
        Opt { name: "speed", kind: "number", about: "what is said of its speed, in Mb/s" },
        Opt { name: "duplex", kind: "text", about: "what is said of it: half or full" },
        Opt { name: "gso", kind: "yes", about: "the four host_ of cutting at once" },
    ];
    let mut n = 0;
    while n < OWN {
        all[n] = own[n];
        n += 1;
    }
    let mut n = 0;
    while n < SWITCHES.len() {
        all[OWN + n].name = SWITCHES[n].0;
        n += 1;
    }
    all
};

pub struct Net {
    setup: Setup,
    s: NetState,
    /// The buffers of one packet, to ask for no memory.
    given: Vec<(Tag, u32)>,
    /// Where its header is, whose last number is known at the end.
    first: Vec<(u64, u32)>,
    /// The buffers of packets that were not for the guest.
    left: Vec<Range<usize>>,
    /// The packet that is looked at after an answer.
    next: Chain,
}

/// What a queue is for.
enum Role {
    Hears(usize),
    Sends,
    Orders,
    Nothing,
}

fn fresh(setup: &Setup) -> NetState {
    let pairs = usize::from(setup.pairs);
    NetState {
        work: Work::default(),
        hearing: vec![None; pairs],
        waiting: vec![Vec::new(); pairs],
        lent: loans::All(vec![Loans::default(); pairs]),
        pairs: 1,
        mac: mac(setup.mac),
        all: true,
        all_groups: false,
        all_own: false,
        no_groups: false,
        no_own: false,
        no_broadcast: false,
        own: Vec::new(),
        groups: Vec::new(),
        own_over: false,
        groups_over: false,
        vlans: Buffer::new(512),
        offloads: 0,
        link: true,
        watching: None,
        announces: false,
        said: None,
    }
}

fn request(s: &Sending) -> Request {
    Request::Of { drive: s.pair, what: Box::new(Request::Transmit { bytes: Frame::Guest(s.bytes.clone()), work: s.rest }) }
}

fn header_len(agreed: Agreed) -> usize {
    if agreed.modern() || agreed.has(feature::MERGES) { HEAD } else { HEAD - 2 }
}

impl Net {
    fn role(&self, queue: u16, agreed: Agreed) -> Role {
        let several = agreed.has(feature::PAIRS);
        let control = if several { 2 * self.setup.pairs } else { 2 };
        match queue {
            n if n == control => Role::Orders,
            n if n > control => Role::Nothing,
            n if n % 2 == 1 => Role::Sends,
            n => Role::Hears(usize::from(n / 2)),
        }
    }
    fn takes(&self) -> Takes {
        let on = self.s.offloads;
        Takes { sum: on & feature::GUEST_SUM != 0, cut: on & (CUTS | feature::GUEST_SUM) == CUTS | feature::GUEST_SUM }
    }
    fn hear(&self, pair: usize, agreed: Agreed) -> Request {
        let (lent, takes) = (&self.s.lent.0[pair], self.takes());
        let what = if !lent.is_empty() {
            Request::Into { pieces: lent.pieces().into(), counts: lent.counts().collect(), head: HEAD as u16, takes }
        } else {
            // One that has no buffers yet, and will: the rest are to come straight to them.
            Request::Hear { most: if agreed.has(feature::MERGES) { 1 } else { HEARD }, takes }
        };
        Request::Of { drive: pair as u8, what: Box::new(what) }
    }
    fn watch(&mut self, cx: &mut Cx<'_>) {
        let ask = cx.alone();
        self.s.watching = Some(ask);
        cx.ask(ask, Request::Link { seen: self.s.link });
    }

    // ---------------------------------------------------------------- what comes

    /// Gives what waits for this pair, and asks for more when nothing does.
    fn give(&mut self, pair: usize, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let queue = 2 * pair as u16;
        if pair >= usize::from(self.s.pairs) || !cx.is_open(queue) {
            return Ok(());
        }
        let merges = cx.agreed().has(feature::MERGES);
        while let Some(packet) = self.s.waiting[pair].last().cloned() {
            let there = if merges { self.put_lent(pair, &packet, chain, cx)? } else { self.put(queue, &packet, chain, cx)? };
            if !there {
                return Ok(());
            }
            self.s.waiting[pair].pop();
        }
        // What is asked for is not taken back only because there are more buffers: a packet may be on its way.
        if self.s.hearing[pair].is_none() {
            while merges && self.s.lent.0[pair].bytes() < LENT && self.s.lent.0[pair].len() < MOST_LENT && self.borrow(pair, chain, cx)? {}
            let ask = cx.alone();
            self.s.hearing[pair] = Some(ask);
            cx.ask(ask, self.hear(pair, cx.agreed()));
        }
        Ok(())
    }

    /// One more buffer out of the queue. False if there are no more.
    fn borrow(&mut self, pair: usize, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<bool, Fault> {
        if !cx.take(2 * pair as u16, chain)? {
            return Ok(false);
        }
        if chain.into.is_empty() {
            return Err(NO_ROOM);
        }
        self.s.lent.0[pair].add(chain.tag, &chain.into);
        Ok(true)
    }
    /// Puts a packet that came here in the buffers that are out of the queue, and in more. False if there are not enough yet.
    fn put_lent(&mut self, pair: usize, packet: &Packet, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<bool, Fault> {
        let need = HEAD as u64 + packet.bytes.len() as u64;
        while self.s.lent.0[pair].bytes() < need {
            if !self.borrow(pair, chain, cx)? {
                return Ok(false);
            }
        }
        let lent = &self.s.lent.0[pair];
        let Some((n, to)) = fits(lent, 0, 0, need)? else { return Ok(false) };
        self.first.clear();
        self.first.extend(&lent.pieces()[..to]);
        skip(&mut self.first, HEAD as u64);
        scatter(cx.memory()?, &self.first, &packet.bytes)?;
        back(lent, (0, 0), n, need, &header(&packet.work, self.takes().sum, n as u16), cx);
        self.s.lent.0[pair].used(n, &[]);
        Ok(true)
    }
    /// Packets that are already in the buffers that were lent. What is said of them comes from outside, and from the first one that cannot be on nothing is believed.
    fn went(&mut self, pair: usize, packets: &[Arrived], cx: &mut Cx<'_>) -> Result<(), Fault> {
        let (agreed, sums) = (cx.agreed(), self.takes().sum);
        let lent = &self.s.lent.0[pair];
        let (mut n, mut at) = (0, 0);
        self.left.clear();
        for p in packets {
            let need = HEAD as u64 + u64::from(p.len);
            let Some((buffers, to)) = fits(lent, n, at, need)? else { break };
            if p.len == 0 || buffers != usize::from(p.buffers) {
                break;
            }
            if self.passes(&p.first[..p.first.len().min(p.len as usize)], p.len as usize, &p.work, agreed) {
                let mut b = [0; HEAD + APART];
                b[..HEAD].copy_from_slice(&header(&p.work, sums, p.buffers));
                b[HEAD..].copy_from_slice(&p.first);
                back(lent, (n, at), buffers, need, &b[..b.len().min(need as usize)], cx);
            } else {
                self.left.push(n..n + buffers);
            }
            (n, at) = (n + buffers, to);
        }
        self.s.lent.0[pair].used(n, &self.left);
        Ok(())
    }

    /// Puts a packet in the buffers of the guest. False if there are not enough yet.
    fn put(&mut self, queue: u16, packet: &Packet, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<bool, Fault> {
        let agreed = cx.agreed();
        let (head, merges) = (header_len(agreed), agreed.has(feature::MERGES));
        let mark = cx.mark(queue);
        self.given.clear();
        let mut rest = &packet.bytes[..];
        loop {
            if !cx.take(queue, chain)? {
                cx.rewind(queue, mark);
                return Ok(false);
            }
            let mut room = bytes_of(&chain.into);
            let mut written = 0;
            if self.given.is_empty() {
                if room < head as u64 {
                    return Err(NO_ROOM);
                }
                self.first.clone_from(&chain.into);
                skip(&mut chain.into, head as u64);
                (room, written) = (room - head as u64, head as u32);
            } else if room == 0 {
                return Err(NO_ROOM);
            }
            if !merges && room < rest.len() as u64 {
                // It is lost, and the buffer is for the next one.
                cx.rewind(queue, mark);
                return Ok(true);
            }
            let n = scatter(cx.memory()?, &chain.into, rest)?;
            rest = &rest[n as usize..];
            self.given.push((chain.tag, written + n));
            if rest.is_empty() {
                break;
            }
        }
        let header = header(&packet.work, self.takes().sum, self.given.len() as u16);
        cx.write(&self.first, &header[..head]);
        for (tag, written) in &self.given {
            cx.give(*tag, *written);
        }
        Ok(true)
    }

    /// Whether it is for this guest.
    /// `b` is at least as much of it as there is in `APART`, or all.
    fn passes(&self, b: &[u8], len: usize, work: &Rest, agreed: Agreed) -> bool {
        let s = &self.s;
        if len == 0 || len > LONGEST {
            return false;
        }
        // What it said that it would not take. The bits of a cut that is asked for go with the sum.
        let takes = self.takes();
        if work.sum.is_some() && !takes.sum || work.cut.is_some_and(|c| !takes.cut || c.kind == Cutting::Fragments || work.sum.is_none()) {
            return false;
        }
        if s.all {
            return true;
        }
        // One without all of its first header is for nobody.
        let Some(to) = b.first_chunk::<6>().filter(|_| b.len() >= 14) else { return false };
        if agreed.has(feature::VLAN) && b[12..14] == [0x81, 0] {
            let id = usize::from(b.get(14).copied().unwrap_or(0) & 15) << 8 | usize::from(b.get(15).copied().unwrap_or(0));
            if s.vlans.as_slice()[id / 8] >> (id % 8) & 1 == 0 {
                return false;
            }
        }
        if *to == [0xff; 6] {
            return !s.no_broadcast;
        }
        let to = mac(*to);
        if b[0] & 1 == 1 { !s.no_groups && (s.all_groups || s.groups_over || s.groups.contains(&to)) } else { !s.no_own && (s.all_own || s.own_over || to == s.mac || s.own.contains(&to)) }
    }

    // ---------------------------------------------------------------- what goes

    /// All that there is in a queue. While something of it is under way the guest does not ring: with each answer it is looked at again.
    fn sends(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        for _ in 0..AT_ONCE {
            if !cx.take_on(queue, chain)? {
                return Ok(());
            }
            self.send(chain, cx)?;
        }
        // Nobody waits for a guest that does not stop.
        cx.again();
        Ok(())
    }
    fn send(&mut self, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let mut head = [0; HEAD];
        let head = &mut head[..header_len(cx.agreed())];
        if chain.out.is_empty() {
            return Err(Fault::Device("virtio-net header not in first element"));
        }
        if !front(cx.memory()?, &mut chain.out, head)? {
            return Err(Fault::Device("virtio-net header incorrect"));
        }
        if chain.out.is_empty() {
            return Err(Fault::Device("virtio-net nothing to send"));
        }
        let word = |n: usize| u16::from_le_bytes([head[n], head[n + 1]]);
        let kind = match head[1] & 0x7f {
            0 => None,
            1 => Some(Cutting::Tcp4),
            3 => Some(Cutting::Fragments),
            4 => Some(Cutting::Tcp6),
            5 => Some(Cutting::Udp),
            _ => {
                cx.give(chain.tag, 0);
                return Ok(());
            }
        };
        let rest = Rest {
            sum: (head[0] & 1 != 0).then(|| (word(6), word(8))),
            cut: kind.map(|kind| Cut { kind, ecn: head[1] & 0x80 != 0, head: word(2), size: word(4) }),
            good: false,
        };
        self.s.work.next(chain.tag, Sending { pair: (chain.tag.queue / 2) as u8, bytes: chain.out.clone().into(), rest }, cx, request);
        Ok(())
    }

    // ---------------------------------------------------------------- orders

    fn order(&mut self, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let mut head = [0; 2];
        if chain.into.is_empty() || !front(cx.memory()?, &mut chain.out, &mut head)? {
            return Err(Fault::Device("virtio-net ctrl missing headers"));
        }
        let done = self.does(head, &mut chain.out, cx)?;
        cx.write(&chain.into, &[u8::from(done.is_none())]);
        cx.give(chain.tag, 1);
        Ok(())
    }

    fn does(&mut self, [class, order]: [u8; 2], data: &mut Vec<(u64, u32)>, cx: &mut Cx<'_>) -> Result<Option<()>, Fault> {
        let agreed = cx.agreed();
        let len = bytes_of(data);
        let mut exactly = |to: &mut [u8]| -> Result<bool, Fault> { Ok(len == to.len() as u64 && front(cx.memory()?, data, to)?) };
        let done = match (class, order) {
            (0, _) if agreed.has(if order < 2 { feature::FILTER } else { feature::FILTER_MORE }) => {
                let mut on = [0];
                if !exactly(&mut on)? {
                    return Ok(None);
                }
                let s = &mut self.s;
                let to = match order {
                    0 => &mut s.all,
                    1 => &mut s.all_groups,
                    2 => &mut s.all_own,
                    3 => &mut s.no_groups,
                    4 => &mut s.no_own,
                    5 => &mut s.no_broadcast,
                    _ => return Ok(None),
                };
                *to = on[0] != 0;
                true
            }
            (1, 0) if agreed.has(feature::FILTER) => {
                let Some((own, own_over)) = addresses(data, ADDRESSES, cx)? else { return Ok(None) };
                let Some((groups, groups_over)) = addresses(data, ADDRESSES - own.len(), cx)? else { return Ok(None) };
                let s = &mut self.s;
                (s.own, s.own_over, s.groups, s.groups_over) = (own, own_over, groups, groups_over);
                data.is_empty()
            }
            (1, 1) if agreed.has(feature::SET_MAC) => {
                let mut b = [0; 6];
                let good = exactly(&mut b)?;
                if good {
                    self.s.mac = mac(b);
                }
                good
            }
            (2, 0 | 1) if agreed.has(feature::VLAN) => {
                let mut b = [0; 2];
                let good = exactly(&mut b)?;
                let id = usize::from(u16::from_le_bytes(b));
                match self.s.vlans.piece(id / 8, 1) {
                    Some([byte]) if good => {
                        let bit = 1 << (id % 8);
                        *byte = if order == 0 { *byte | bit } else { *byte & !bit };
                        true
                    }
                    _ => false,
                }
            }
            (3, 0) if agreed.has(feature::ANNOUNCE) => std::mem::take(&mut self.s.announces),
            (4, 0) if agreed.has(feature::PAIRS) => {
                let mut b = [0; 2];
                let good = exactly(&mut b)?;
                let pairs = u16::from_le_bytes(b);
                if !good || pairs == 0 || pairs > self.setup.pairs {
                    return Ok(None);
                }
                self.s.pairs = pairs;
                for pair in usize::from(pairs)..self.s.hearing.len() {
                    self.quiet(pair, cx);
                }
                // The new ones begin to hear.
                cx.again();
                true
            }
            (5, 0) if agreed.has(feature::OFFLOADS) => {
                let mut b = [0; 8];
                let good = exactly(&mut b)?;
                let on = u64::from_le_bytes(b);
                if !good || on & !(agreed.0 & OFFLOADS) != 0 {
                    return Ok(None);
                }
                self.s.offloads = on;
                for pair in 0..self.s.hearing.len() {
                    // What is asked for says what it takes.
                    if let Some(ask) = self.s.hearing[pair].take() {
                        cx.forget(ask);
                    }
                    // And what waits may not be what it takes now.
                    self.s.waiting[pair].retain(|p| p.work.sum.is_none() && p.work.cut.is_none());
                }
                cx.again();
                true
            }
            _ => false,
        };
        Ok(done.then_some(()))
    }

    /// Nothing more comes by this pair.
    fn quiet(&mut self, pair: usize, cx: &mut Cx<'_>) {
        if let Some(ask) = self.s.hearing[pair].take() {
            cx.forget(ask);
        }
        self.s.waiting[pair].clear();
    }
}

const NO_ROOM: Fault = Fault::Device("virtio-net receive queue contains no in buffers");

/// How many buffers, from the one `n` on, whose first piece is `at`, are needed for so many bytes, and the first piece after them. `None` if there are not enough.
fn fits(lent: &Loans, n: usize, at: usize, need: u64) -> Result<Option<(usize, usize)>, Fault> {
    let mut sum = 0;
    for (k, (_, pieces, bytes)) in lent.from(n, at).enumerate() {
        if k == 0 && bytes < HEAD as u64 {
            return Err(NO_ROOM);
        }
        sum += bytes;
        if sum >= need {
            return Ok(Some((k + 1, pieces.end)));
        }
    }
    Ok(None)
}
/// Gives back so many buffers from that one on, with `need` bytes written in them; the first ones are these.
fn back(lent: &Loans, (n, at): (usize, usize), buffers: usize, need: u64, first: &[u8], cx: &mut Cx<'_>) {
    cx.write(&lent.pieces()[at..], first);
    let mut rest = need;
    for (tag, _, bytes) in lent.from(n, at).take(buffers) {
        let written = rest.min(bytes);
        rest -= written;
        cx.give(tag, written as u32);
    }
}

/// A list of them: how many, and then each one. With more than `most` none is kept, and it is said.
fn addresses(data: &mut Vec<(u64, u32)>, most: usize, cx: &mut Cx<'_>) -> Result<Option<(Vec<Mac>, bool)>, Fault> {
    let mut n = [0; 4];
    if !front(cx.memory()?, data, &mut n)? {
        return Ok(None);
    }
    let n = u32::from_le_bytes(n) as usize;
    if n > most {
        return Ok(skip(data, 6 * n as u64).then_some((Vec::new(), true)));
    }
    let mut all = vec![0; 6 * n];
    if !front(cx.memory()?, data, &mut all)? {
        return Ok(None);
    }
    Ok(Some((all.as_chunks::<6>().0.iter().map(|b| mac(*b)).collect(), false)))
}

fn header(work: &Rest, sums: bool, buffers: u16) -> [u8; HEAD] {
    let mut h = [0; HEAD];
    if let Some((from, at)) = work.sum {
        h[0] = 1;
        h[6..8].copy_from_slice(&from.to_le_bytes());
        h[8..10].copy_from_slice(&at.to_le_bytes());
    } else if work.good && sums {
        h[0] = 2;
    }
    if let Some(cut) = work.cut {
        h[1] = match cut.kind {
            Cutting::Tcp4 => 1,
            Cutting::Tcp6 => 4,
            Cutting::Udp => 5,
            Cutting::Fragments => 3,
        } | if cut.ecn { 0x80 } else { 0 };
        h[2..4].copy_from_slice(&cut.head.to_le_bytes());
        h[4..6].copy_from_slice(&cut.size.to_le_bytes());
    }
    h[10..].copy_from_slice(&buffers.to_le_bytes());
    h
}

/// So that switches learn where it is now: a question of RARP to all, about its own address.
fn here(own: [u8; 6]) -> [u8; 60] {
    let mut b = [0; 60];
    b[..6].fill(0xff);
    b[6..12].copy_from_slice(&own);
    b[12..22].copy_from_slice(&[0x80, 0x35, 0, 1, 8, 0, 6, 4, 0, 3]);
    b[22..28].copy_from_slice(&own);
    b[32..38].copy_from_slice(&own);
    b
}

impl Virtio for Net {
    const NAME: &'static str = "virtio-net-device";
    const ID: u32 = 1;
    const PCI: Look = Look { names: ["virtio-net-pci", "virtio-net-pci-transitional", "virtio-net-pci-non-transitional"], old: Some(0x1000), class: 0x02_00_00 };
    /// With `data` not 0 it says to the network where it is, and asks the guest to say it too: after a move.
    const LINES: u16 = 1;
    type Setup = Setup;
    type State = NetState;

    const OPTIONS: &'static [Opt] = &OPTIONS;
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let mut setup = Setup::default();
        if let Some(text) = o.text("mac") {
            let parts: Option<Vec<u8>> = text.split([':', '-']).map(|p| u8::from_str_radix(p, 16).ok().filter(|_| p.len() == 2 && !p.starts_with('+'))).collect();
            setup.mac = parts.and_then(|p| p.try_into().ok()).ok_or_else(|| Refused::new(format!("mac={text}: it is six numbers as 52:54:00:12:34:56")))?;
        }
        for (name, bit) in SWITCHES {
            if o.yes(name)? == Some(false) {
                setup.features &= !bit;
            }
        }
        if o.yes("gso")? == Some(false) {
            setup.features &= !(feature::TSO4 | feature::TSO6 | feature::ECN | feature::UFO | feature::USO);
        }
        setup.pairs = o.fitting("queues")?.unwrap_or(1);
        if setup.pairs == 0 || setup.pairs > MOST_PAIRS {
            return Err(Refused::new(format!("Invalid number of queue pairs (= {}), must be a positive integer less than {}.", setup.pairs, MOST_PAIRS + 1)));
        }
        if o.yes("mq")?.unwrap_or(false) && setup.features & feature::CONTROL != 0 {
            setup.features |= feature::PAIRS;
        } else {
            setup.pairs = 1;
        }
        for (name, to) in [("rx_queue_size", &mut setup.receive), ("tx_queue_size", &mut setup.send)] {
            if let Some(n) = o.number(name)? {
                *to = u16::try_from(n).ok().filter(|n| n.is_power_of_two() && (256..=1024).contains(n)).ok_or_else(|| Refused::new(format!("Invalid {name} (= {n}), must be a power of 2 between 256 and 1024.")))?;
            }
        }
        setup.mtu = o.fitting("host_mtu")?.filter(|n| *n != 0);
        setup.speed = o.fitting::<u32>("speed")?;
        if setup.speed.is_some_and(|n| n > i32::MAX as u32) {
            return Err(Refused::new("'speed' must be between 0 and INT_MAX"));
        }
        setup.full_duplex = match o.text("duplex") {
            None => None,
            Some("half") => Some(false),
            Some("full") => Some(true),
            Some(_) => return Err(Refused::new("'duplex' must be 'half' or 'full'")),
        };
        Ok(setup)
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Net { s: fresh(&setup), setup, given: Vec::new(), first: Vec::new(), left: Vec::new(), next: Chain::default() })
    }
    fn queues(&self) -> Vec<u16> {
        let s = &self.setup;
        let mut all: Vec<u16> = (0..s.pairs).flat_map(|_| [s.receive, s.send]).collect();
        all.push(CONTROL_PLACES);
        all
    }
    fn offers(&self, _modern: bool) -> u64 {
        let s = &self.setup;
        let mut all = s.features | feature::MAC;
        for (on, bit) in [(s.mtu.is_some(), feature::MTU), (s.speed.is_some() || s.full_duplex.is_some(), feature::SPEED)] {
            all |= if on { bit } else { 0 };
        }
        // Some mean nothing without others.
        for (bit, without) in [
            (feature::CONTROL, feature::FILTER | feature::VLAN | feature::FILTER_MORE | feature::SET_MAC | feature::OFFLOADS | feature::ANNOUNCE | feature::PAIRS),
            (feature::STATUS, feature::ANNOUNCE),
            (feature::SUM, feature::TSO4 | feature::TSO6 | feature::ECN | feature::UFO | feature::USO),
            (feature::GUEST_SUM, CUTS),
        ] {
            all &= if all & bit == 0 { !without } else { u64::MAX };
        }
        all
    }
    fn state(&mut self) -> &mut NetState {
        &mut self.s
    }
    fn check(&self, s: &NetState, next: u64) -> Result<(), Refused> {
        let pairs = usize::from(self.setup.pairs);
        let ask = |a: &Option<Ask>| a.is_none_or(|a| a.0 >> 63 == 1 && a.0 & !(1 << 63) < next);
        let good = s.hearing.len() == pairs
            && s.waiting.len() == pairs
            && s.lent.0.len() == pairs
            && s.lent.0.iter().enumerate().all(|(n, l)| l.good(2 * n as u16))
            && s.waiting.iter().all(|w| w.len() <= HEARD.into() && w.iter().all(|p| (1..=LONGEST).contains(&p.bytes.len())))
            && (1..=self.setup.pairs).contains(&s.pairs)
            && s.own.len() + s.groups.len() <= ADDRESSES
            && s.vlans.as_slice().len() == 512
            && s.offloads & !OFFLOADS == 0
            && s.hearing.iter().chain([&s.watching, &s.said]).all(ask)
            && s.work.good(2 * pairs + 1, next, |p| p.bytes.len() <= MOST_PIECES);
        if good { Ok(()) } else { Err(Refused::new("what it hears and sends cannot be")) }
    }

    fn config(&self, _agreed: Agreed) -> Config {
        let (offers, s) = (self.offers(true), &self.setup);
        let has = |bit: u64| offers & bit != 0;
        let lens = [(feature::STATUS, 8), (feature::PAIRS, 10), (feature::MTU, 12), (feature::SPEED, 17)];
        let len = lens.iter().filter(|(bit, _)| has(*bit)).map(|(_, len)| *len).max().unwrap_or(6);
        let status = if self.s.link { LINK_UP } else { 0 } | if self.s.announces { ANNOUNCE } else { 0 };
        let duplex = s.full_duplex.map_or(0xff, u8::from);
        Config::new(len)
            .with(0, &bytes(self.s.mac))
            .with(6, &status.to_le_bytes())
            .with(8, &s.pairs.to_le_bytes())
            .with(10, &s.mtu.unwrap_or(0).to_le_bytes())
            .with(12, &s.speed.unwrap_or(u32::MAX).to_le_bytes())
            .with(16, &[duplex])
    }
    fn write_config(&mut self, at: usize, written: &[u8], cx: &mut Cx<'_>) {
        let agreed = cx.agreed();
        if agreed.modern() || agreed.has(feature::SET_MAC) {
            return;
        }
        let mut own = bytes(self.s.mac);
        for (to, b) in own.iter_mut().skip(at).zip(written) {
            *to = *b;
        }
        self.s.mac = mac(own);
    }

    fn started(&mut self, cx: &mut Cx<'_>) -> Result<(), Fault> {
        self.s.offloads = cx.agreed().0 & OFFLOADS;
        Ok(())
    }
    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        match self.role(queue, cx.agreed()) {
            Role::Hears(pair) => self.give(pair, chain, cx)?,
            Role::Sends => self.sends(queue, chain, cx)?,
            Role::Orders => {
                while cx.take(queue, chain)? {
                    self.order(chain, cx)?;
                }
            }
            Role::Nothing => {}
        }
        Ok(())
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if self.s.watching == Some(ask) {
            self.s.watching = None;
            if let Answer::Link(up) = answer {
                if *up != self.s.link {
                    self.s.link = *up;
                    if cx.agreed().has(feature::STATUS) {
                        cx.config_changed();
                    }
                }
                self.watch(cx);
            }
            return Ok(());
        }
        if self.s.said == Some(ask) {
            self.s.said = None;
            return Ok(());
        }
        if let Some(pair) = self.s.hearing.iter().position(|h| *h == Some(ask)) {
            self.s.hearing[pair] = None;
            let packets = match answer {
                Answer::Packets(packets) => packets,
                Answer::Went(packets) => {
                    self.went(pair, packets, cx)?;
                    return self.give(pair, &mut Chain::default(), cx);
                }
                _ => return Ok(()),
            };
            let agreed = cx.agreed();
            let good: Vec<Packet> = packets.iter().take(HEARD.into()).rev().filter(|p| self.passes(&p.bytes, p.bytes.len(), &p.work, agreed)).cloned().collect();
            self.s.waiting[pair] = good;
            return self.give(pair, &mut Chain::default(), cx);
        }
        // Lost or not, the guest has its buffer back.
        if let Some((tag, _)) = self.s.work.end(ask, cx) {
            cx.give(tag, 0);
            // What the guest gave meanwhile, without having had to ring.
            let mut chain = std::mem::take(&mut self.next);
            let done = self.sends(tag.queue, &mut chain, cx);
            self.next = chain;
            return done;
        }
        Ok(())
    }
    fn message(&mut self, _line: u16, _at: u64, data: u64, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if data == 0 {
            return Ok(());
        }
        if self.s.said.is_none() {
            let ask = cx.alone();
            self.s.said = Some(ask);
            let what = Request::Transmit { bytes: Frame::Own(here(bytes(self.s.mac))[..].into()), work: Rest::default() };
            cx.ask(ask, Request::Of { drive: 0, what: Box::new(what) });
        }
        if cx.agreed().has(feature::ANNOUNCE) && !self.s.announces {
            self.s.announces = true;
            cx.config_changed();
        }
        Ok(())
    }

    fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        self.s.work.stop(queue, wait, cx);
        for pair in 0..self.s.hearing.len() {
            if queue.is_none_or(|q| usize::from(q) == 2 * pair) {
                self.quiet(pair, cx);
                self.s.lent.0[pair].clear();
            }
        }
    }
    /// Nothing is written while the bus is not its own. Its buffers are still out of the queue, for when it is.
    fn halted(&mut self, cx: &mut Cx<'_>) {
        for ask in self.s.hearing.iter_mut().filter_map(Option::take) {
            cx.forget(ask);
        }
    }
    fn reset(&mut self, whole: bool, cx: &mut Cx<'_>) {
        let new = fresh(&self.setup);
        if whole {
            for ask in [self.s.watching, self.s.said].into_iter().flatten() {
                cx.forget(ask);
            }
            self.s = new;
            self.watch(cx);
        } else {
            let old = std::mem::replace(&mut self.s, new);
            let s = &mut self.s;
            (s.work, s.link, s.watching, s.said) = (old.work, old.link, old.watching, old.said);
        }
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        // A network may lose a packet, and does not expect it twice.
        self.s.work.unsure(cx);
        if let Some(ask) = self.s.said {
            cx.unsure(ask);
        }
        for pair in 0..self.s.hearing.len() {
            if let Some(ask) = self.s.hearing[pair] {
                cx.ask(ask, self.hear(pair, cx.agreed()));
            }
        }
        if let Some(ask) = self.s.watching {
            cx.ask(ask, Request::Link { seen: self.s.link });
        }
    }
}
