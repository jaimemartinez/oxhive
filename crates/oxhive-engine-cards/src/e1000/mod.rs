// Public: Intel, "PCI/PCI-X Family of Gigabit Ethernet Controllers Software Developer's Manual" (317453); IEEE 802.3, clause 22
// Spec: docs/engine-specs/e1000.md
//! The gigabit card that nearly any guest knows without installing anything: Intel's 82540EM, and its sisters 82544GC and 82545EM.
//!
//! What goes in and out is in descriptors of 16 bytes, in two rings of the memory of the guest. Those that come wait for the guest to give more; those that go are read up to the end of a packet, and are
//! said to be done when it has gone.
use crate::eeprom::Serial;
use crate::intel::regs::*;
use crate::intel::{self, Regs, Ring, SPACE, Sending, bits::*};
use crate::later::Later;
use crate::wire::{News, Wire, address_of};
use oxhive_engine_base::*;
use oxhive_engine_net::heads;
use oxhive_engine_pci::{About, Bar, Cx, Function, Pci, Seat, Wide};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<E1000>>();

state! {
    pub struct E1000State: "e1000", version 1 {
        regs: Regs,
        phy: [u16; 32],
        words: [u16; 64],
        serial: Serial,
        /// The register that the window of ports shows.
        port: u32,
        wire: Wire,
        sending: Sending,
        /// The tail with which there was no room for the first of those that wait: nobody looks again until it moves.
        short: Option<u32>,
        /// When the two ends will have agreed.
        agrees: Option<Ns>,
        /// Nothing comes until then.
        settles: Option<Ns>,
        /// Interrupts that come before this wait for it.
        window: Option<Ns>,
        /// The line is up.
        high: bool,
        /// Something went whose interrupt may wait.
        later: bool,
    }
}

/// Which of the three it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model {
    M82540em,
    M82544gc,
    M82545em,
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub mac: [u8; 6],
    pub model: Model,
    /// The kind of a tag of VLAN before the guest says it: 0 in old machines.
    pub tag: u16,
    /// Those that machines of before 2.5 did not have read 0.
    pub all_registers: bool,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { mac: [0x52, 0x54, 0, 0x12, 0x34, 0x56], model: Model::M82540em, tag: heads::TAG, all_registers: true }
    }
}

pub struct E1000 {
    setup: Setup,
    s: E1000State,
    writes: Later,
}

/// Its timers.
const AGREES: u16 = 0;
const WINDOW: u16 = 1;
const SETTLES: u16 = 2;

/// How long it takes to agree with the other end, and how long nothing comes after the guest wrote how it wants to receive: drivers do it before their rings are ready.
const TO_AGREE: u64 = 500_000_000;
const TO_SETTLE: u64 = Ns::SECOND;
/// The interrupts are never nearer than this, in units of 256 ns.
const NEAREST: u32 = 500;

const REGISTERS: u16 = 0;

/// Of the PHY.
#[rustfmt::skip]
mod phy {
    pub const CONTROL: usize = 0;
    pub const STATUS: usize = 1;
    pub const PARTNER: usize = 5;
    pub const PSSR: usize = 17;

    pub const RESET: u16 = 0x8000;
    pub const LOOP: u16 = 0x4000;
    pub const AGREE: u16 = 0x1000;
    pub const AGAIN: u16 = 0x0200;
    /// In the status.
    pub const LINK: u16 = 0x0004;
    pub const AGREED: u16 = 0x0020;
    /// Which can be read, and which can be written.
    pub const THERE: u32 = 0x003f_067f;
    pub const WRITTEN: u32 = 0x0015_0211;
}

/// The bits that a guest can write in a register, or `None` if it does something more. One that is not there is `Some(0)`.
fn plain(at: u32, all: bool) -> Option<u32> {
    let old = match at {
        CTRL | CTRL_DUP | EECD | EERD | MDIC | ICR | ICS | IMS | IMC | RCTL | TCTL | RDT | TDT => return None,
        STATUS => 0,
        LEDCTL | PBA | VET | WUFC | MANC | TXDCTL | RDBAL | RDBAH | TDBAL | TDBAH => !0,
        RDLEN | TDLEN => 0xf_ff80,
        RDH | TDH => 0xffff,
        MTA..=0x53fc | VFTA..=0x57fc => !0,
        RA..=0x547c => !0,
        _ => return plain_since(at).filter(|_| all).or(Some(0)),
    };
    Some(old)
}
/// Those that were added later.
fn plain_since(at: u32) -> Option<u32> {
    Some(match at {
        ITR | RDTR | RADV | TADV | TIDV | AIT => 0xffff,
        CTRL_EXT | FCAL | FCAH | FCT | FCTTV | FCRTL | FCRTH | TIPG | TXCW | RXDCTL | TSPMT | RXCSUM => !0,
        WUC | WUS | IPAV | WUPL => !0,
        IP4AT..=0x585c | IP6AT..=0x588c | WUPM..=0x5a7c | FFLT..=0x5f18 | FFMT..=0x93fc | FFVT..=0x9bfc => !0,
        RDFH..=RDFPC | TDFH..=TDFPC => 0x1fff,
        PBM..SPACE => !0,
        _ => return None,
    })
}

impl Setup {
    fn begin(&self, wire: Wire) -> E1000State {
        let Setup { mac, model, tag, .. } = self;
        let mut regs = Regs::new();
        regs.set(PBA, 0x0010_0030);
        regs.set(LEDCTL, 0x602);
        regs.set(CTRL, 1 << 20 | 1 << 18 | 2 << 8 | CTRL_SLU);
        // Also the speed that it finds, and that its clock is good.
        regs.set(STATUS, 1 << 31 | 1 << 19 | 7 << 8 | 2 << 6 | STATUS_LU | STATUS_FD);
        regs.set(MANC, 0x0022_2300);
        regs.set(VET, (*tag).into());
        regs.set_address(mac);
        // As a running QEMU 10.0.16 shows them, the same in the three models.
        #[rustfmt::skip]
        let mut words = [
            0, 0, 0, 0, 0xffff, 0, 0, 0, 0x3000, 0x1000, 0x6403, 0, 0, 0, 0, 0x3040,
            0x0008, 0x2000, 0x7e14, 0x0048, 0x1000, 0x00d8, 0, 0x2700, 0x6cc9, 0x3150, 0x0722, 0x040b, 0x0984, 0, 0xc000, 0x0706,
            0x1008, 0, 0x0f04, 0x7fff, 0x4d01, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff,
            0x0100, 0x4000, 0x121c, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0,
        ];
        for (w, b) in words.iter_mut().zip(mac.as_chunks::<2>().0) {
            *w = u16::from_le_bytes(*b);
        }
        let device = model.device();
        (words[11], words[12], words[13], words[14]) = (device, 0x8086, device, 0x8086);
        words[63] = 0xbabau16.wrapping_sub(words[..63].iter().fold(0, |a, w| a.wrapping_add(*w)));
        E1000State {
            regs,
            phy: model.phy(),
            words,
            serial: Serial::default(),
            port: 0,
            wire,
            sending: Sending::default(),
            short: None,
            agrees: None,
            settles: None,
            window: None,
            high: false,
            later: false,
        }
    }
}

impl E1000 {
    /// What the guest does with `CTRL`: all but the cable, and the PHY, that is another chip.
    fn restart(&mut self, cx: &mut Cx<'_, '_>) {
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.forget_sent(cx);
        wire.held.clear();
        let (phy, agrees) = (self.s.phy, self.s.agrees);
        self.s = E1000State { phy, agrees, ..self.setup.begin(wire) };
        if phy[phy::STATUS] & phy::LINK == 0 {
            self.s.regs.turn(STATUS, STATUS_LU, 0);
        }
    }

    fn has_link(&self) -> bool {
        self.s.regs.has(STATUS, STATUS_LU)
    }
    fn set_link(&mut self, up: bool, cx: &mut Cx<'_, '_>) {
        let s = &mut self.s;
        let had = s.regs.has(STATUS, STATUS_LU);
        if up {
            s.regs.turn(STATUS, 0, STATUS_LU);
            s.phy[phy::STATUS] |= phy::LINK;
        } else {
            s.regs.turn(STATUS, STATUS_LU, 0);
            s.phy[phy::STATUS] &= !(phy::LINK | phy::AGREED);
            s.phy[phy::PARTNER] = 0;
        }
        if had != up {
            self.cause(LSC, cx);
        }
    }
    /// Begins to agree with the other end, if the guest wants it and there is one.
    fn agree(&mut self, cx: &mut Cx<'_, '_>) {
        if self.s.wire.is_up() && self.s.phy[phy::CONTROL] & phy::AGREE != 0 {
            // Without an interrupt: it will come with the end.
            self.s.regs.turn(STATUS, STATUS_LU, 0);
            self.s.phy[phy::STATUS] &= !(phy::LINK | phy::AGREED);
            self.s.agrees = Some(cx.now().after(TO_AGREE));
        }
    }

    /// Something happened. The first interrupt goes at once, and those after it wait until its window ends.
    fn cause(&mut self, what: u32, cx: &mut Cx<'_, '_>) {
        let s = &mut self.s;
        s.regs.turn(ICR, 0, what);
        let wanted = s.regs.get(ICR) & s.regs.get(IMS) != 0;
        if wanted && !s.high {
            if s.window.is_some() {
                return;
            }
            let of = |at: u32, times: u32| Some(s.regs.get(at).saturating_mul(times)).filter(|n| *n > 0);
            let all = [of(ITR, 1), of(RADV, 4).filter(|_| s.regs.get(RDTR) != 0), of(TADV, 4).filter(|_| s.later)];
            let units = all.into_iter().flatten().min().unwrap_or(0).max(NEAREST);
            s.window = Some(cx.now().after(u64::from(units) * 256));
            s.later = false;
        }
        s.high = wanted;
    }

    /// Whether packets can come.
    fn listens(&self, cx: &mut Cx<'_, '_>) -> bool {
        self.has_link() && self.s.regs.has(RCTL, RCTL_EN) && self.s.settles.is_none() && Ring::of(&self.s.regs, RDBAL).free() > 0 && cx.memory().is_ok()
    }

    /// Goes on with what goes out until something has to be waited for.
    fn send(&mut self, cx: &mut Cx<'_, '_>) {
        let mut causes = 0;
        while !self.s.wire.is_sending() && self.s.regs.has(TCTL, TCTL_EN) {
            let s = &mut self.s;
            let ring = Ring::of(&s.regs, TDBAL);
            if ring.left() == 0 {
                break;
            }
            let Ok(memory) = cx.memory() else { break };
            let found = s.sending.round(&ring, s.regs.get(VET) as u16, s.regs.has(TCTL, TCTL_PSP), false, memory);
            // The card has read them: they are done, also if it is lost, and the next one is not looked at until this one has gone.
            intel::tell(&ring, &found.tell, &mut self.writes);
            s.later |= found.later;
            causes |= if found.tell.is_empty() { 0 } else { TXDW };
            s.regs.set(TDH, found.next);
            causes |= if found.next == ring.tail { TXQE } else { 0 };
            let Some(ready) = found.packet else { continue };
            s.regs.count_sent(&ready.bytes, ready.pieces, ready.total);
            s.regs.count(TSCTC, u32::from(ready.pieces > 1));
            let packet = Packet { bytes: ready.bytes, work: ready.work };
            if self.s.phy[phy::CONTROL] & phy::LOOP != 0 || self.s.regs.has(RCTL, RCTL_LBM) {
                // It comes back whole: whoever turns this on is trying the card, one packet at a time.
                self.back(&packet, cx);
            } else if self.has_link() {
                self.s.wire.send(packet, cx);
            }
        }
        if causes != 0 {
            self.cause(causes, cx);
        }
    }
    fn back(&mut self, packet: &Packet, cx: &mut Cx<'_, '_>) {
        let mut all = Vec::new();
        oxhive_engine_net::cut::done(&packet.bytes, &packet.work, |p| all.push(Packet { bytes: p.into(), work: Work::default() }));
        for p in all {
            if self.s.regs.has(RCTL, RCTL_EN) && cx.memory().is_ok() {
                // Without room it is lost: there is no cable where it could wait.
                self.receive(&p, cx);
            }
        }
    }

    /// Those that wait, while there is room.
    fn take(&mut self, cx: &mut Cx<'_, '_>) {
        if self.s.wire.held.is_empty() || self.s.short == Some(self.s.regs.get(RDT)) || !self.listens(cx) {
            return;
        }
        self.s.short = None;
        let all = std::mem::take(&mut self.s.wire.held);
        let n = all.iter().position(|p| !self.receive(p, cx)).unwrap_or(all.len());
        self.s.wire.held = all;
        self.s.wire.held.drain(..n);
    }
    /// Gives a packet to the guest. False if there is no room for it: it is not lost.
    fn receive(&mut self, packet: &Packet, cx: &mut Cx<'_, '_>) -> bool {
        let s = &mut self.s;
        let p = &packet.bytes;
        if s.regs.is_too_long(p) {
            s.regs.count(ROC, 1);
            return true;
        }
        if !s.regs.is_for_us(p) {
            return true;
        }
        // The tag goes apart if the guest wants it so.
        let tag = (s.regs.has(CTRL, CTRL_VME) && s.regs.is_tagged(p)).then(|| heads::word(p, 14));
        let bytes = if tag.is_some() { [&p[..12], &p[16..]].concat().into() } else { p.clone() };
        // That the guest does not know what the last 4 are is no matter: it was told that they are there.
        let len = bytes.len() + if s.regs.has(RCTL, RCTL_SECRC) { 0 } else { 4 };
        let ring = Ring::of(&s.regs, RDBAL);
        let size = s.regs.buffer();
        let needs = len.div_ceil(size) as u32;
        if needs > ring.free() {
            // One that no ring will ever have room for is lost, or everything would wait behind it.
            let never = needs >= ring.len;
            s.regs.count(if never { MPC } else { RNBC }, 1);
            s.short = (!never).then_some(ring.tail);
            self.cause(RXO, cx);
            return never;
        }
        let Ok(memory) = cx.memory() else { return false };
        let (mut from, mut head) = (0, ring.head);
        // One more than there are ends it, if none has where to put anything.
        for _ in 0..ring.len {
            let at = ring.at(head);
            let mut to = [0; 8];
            let _ = memory.read(at, &mut to);
            let to = u64::from_le_bytes(to);
            head = ring.after(head);
            if to == 0 {
                // The guest did not want this one.
                self.writes.byte(at.wrapping_add(12), 1);
                continue;
            }
            let now = (len - from).min(size);
            let end = from + now;
            self.writes.part(to, &bytes, from.min(bytes.len()), end.min(bytes.len()));
            let last = end == len;
            // Present, but it has no sum of the card.
            let status = if last { 2 | 4 | if tag.is_some() { 8 } else { 0 } } else { 0 };
            let mut d = [0; 8];
            d[..2].copy_from_slice(&(now as u16).to_le_bytes());
            d[4] = status;
            d[6..].copy_from_slice(&tag.unwrap_or(0).to_le_bytes());
            self.writes.small(at.wrapping_add(8), &d);
            // The guest looks at this bit from another processor, and must not see it before the rest.
            self.writes.byte(at.wrapping_add(12), status | 1);
            from = end;
            if last {
                break;
            }
        }
        s.regs.set(RDH, head);
        s.regs.count_received(p, p.len() + 4);
        let free = Ring::of(&s.regs, RDBAL).free();
        let few = free <= ring.len >> (1 + (s.regs.get(RCTL) >> 8 & 3));
        self.cause(RXT0 | if few { RXDMT0 } else { 0 }, cx);
        true
    }

    fn read_register(&mut self, at: u32, cx: &mut Cx<'_, '_>) -> u32 {
        let all = self.setup.all_registers;
        let s = &mut self.s;
        match at {
            CTRL_DUP => s.regs.get(CTRL),
            EECD => s.regs.get(EECD) & !(1 << 3) | 1 << 8 | 1 << 7 | u32::from(s.serial.high) << 3,
            ICR => {
                let was = s.regs.get(ICR);
                s.regs.set(ICR, 0);
                self.cause(0, cx);
                was
            }
            // VxWorks reads it.
            ICS => s.regs.get(ICR),
            IMC => 0,
            CRCERRS..=TSCTFC => {
                let kept = matches!(at, GPRC | GPTC | TORL | TORH | TOTL | TOTH | TPR | TPT | MPC);
                let was = if kept || all { s.regs.get(at) } else { 0 };
                // The highest half is the one that ends the reading of those with two.
                match at {
                    TORL | TOTL | GORCL | GOTCL => {}
                    TORH | TOTH | GORCH | GOTCH => {
                        s.regs.set(at - 4, 0);
                        s.regs.set(at, 0);
                    }
                    _ if was != 0 => s.regs.set(at, 0),
                    _ => {}
                }
                was
            }
            _ if plain(at, all) == Some(0) && at != STATUS => 0,
            _ => s.regs.get(at),
        }
    }
    fn write_register(&mut self, at: u32, value: u32, cx: &mut Cx<'_, '_>) {
        if let Some(mask) = plain(at, self.setup.all_registers) {
            if mask != 0 {
                self.s.regs.set(at, value & mask);
            }
            return;
        }
        match at {
            CTRL | CTRL_DUP => {
                if value & CTRL_PHY_RST != 0 {
                    self.reset_phy(cx);
                }
                if value & CTRL_RST != 0 {
                    self.restart(cx);
                } else {
                    self.s.regs.set(CTRL, value & !CTRL_PHY_RST);
                }
            }
            EECD => {
                self.s.regs.set(EECD, value & 0x77);
                let words = self.s.words;
                self.s.serial.set(value & 2 != 0, value & 1 != 0, value & 4 != 0, &words);
            }
            EERD => {
                let n = value >> 8 & 0xff;
                let word = self.s.words.get(n as usize);
                let done = if value & 1 != 0 { 1 << 4 } else { 0 };
                self.s.regs.set(EERD, n << 8 | done | word.filter(|_| done != 0).map_or(0, |w| u32::from(*w) << 16));
            }
            MDIC => self.write_phy(value, cx),
            ICR => {
                self.s.regs.turn(ICR, value, 0);
                self.cause(0, cx);
            }
            ICS => self.cause(value, cx),
            IMS | IMC => {
                let (off, on) = if at == IMS { (0, value) } else { (value, 0) };
                self.s.regs.turn(IMS, off, on);
                self.cause(0, cx);
            }
            RCTL => {
                self.s.regs.set(RCTL, value);
                self.s.settles = Some(cx.now().after(TO_SETTLE));
                self.s.short = None;
            }
            TCTL => self.s.regs.set(TCTL, value),
            _ => self.s.regs.set(at, value & 0xffff),
        }
    }
    fn reset_phy(&mut self, cx: &mut Cx<'_, '_>) {
        self.s.phy = self.setup.model.phy();
        if !self.s.wire.is_up() {
            self.s.phy[phy::STATUS] &= !(phy::LINK | phy::AGREED);
        }
        self.agree(cx);
    }
    /// The PHY is another chip, and all is said to it by one register.
    fn write_phy(&mut self, value: u32, cx: &mut Cx<'_, '_>) {
        let n = (value >> 16 & 31) as usize;
        let mut done = value & !MDIC_ERROR | MDIC_READY;
        if value >> 21 & 31 != 1 {
            done |= MDIC_ERROR;
        } else if value & MDIC_READ != 0 {
            if phy::THERE >> n & 1 == 1 {
                done = done & !0xffff | u32::from(self.s.phy[n]);
            } else {
                done |= MDIC_ERROR;
            }
        } else if value & MDIC_WRITE != 0 {
            let data = value as u16;
            if phy::WRITTEN >> n & 1 == 0 {
                done |= MDIC_ERROR;
            } else if n == phy::CONTROL {
                // The lowest 6 are for nobody, and these two go off by themselves.
                self.s.phy[n] = data & !(0x3f | phy::RESET | phy::AGAIN);
                if data & phy::RESET != 0 {
                    self.reset_phy(cx);
                } else if data & phy::AGAIN != 0 {
                    self.agree(cx);
                }
            } else {
                self.s.phy[n] = data;
            }
        }
        self.s.regs.set(MDIC, done);
        if value & MDIC_INT != 0 {
            self.cause(MDAC, cx);
        }
    }

    /// The end of each call: what follows from what is now in the registers.
    fn end(&mut self, cx: &mut Cx<'_, '_>) {
        self.take(cx);
        self.send(cx);
        // What came back to itself, or what the guest read, may have left room.
        let listens = self.listens(cx);
        self.s.wire.listen(listens, Takes::default(), cx);
        // What is said goes out when the call has ended, so after what is written. Nothing may fail after the memory has changed.
        self.say(cx);
        self.writes.end(cx);
    }
    fn say(&self, cx: &mut Cx<'_, '_>) {
        cx.pin(self.s.high);
        cx.wake(AGREES, self.s.agrees);
        cx.wake(WINDOW, self.s.window);
        cx.wake(SETTLES, self.s.settles);
    }
}

impl Model {
    fn device(self) -> u16 {
        match self {
            Model::M82540em => 0x100e,
            Model::M82544gc => 0x100c,
            Model::M82545em => 0x100f,
        }
    }
    /// How the PHY begins: a Marvell 88E1011, already agreed.
    fn phy(self) -> [u16; 32] {
        let mut p = [0; 32];
        p[phy::CONTROL] = 0x1140;
        p[phy::STATUS] = 0x794d | phy::AGREED;
        p[2] = 0x0141;
        p[3] = if self == Model::M82544gc { 0x0c30 } else { 0x0c20 };
        p[4] = 0x0de1;
        p[phy::PARTNER] = 0x01e0;
        p[9] = 0x0e00;
        p[10] = 0x3c00;
        p[16] = 0x0360;
        p[phy::PSSR] = 0xac00;
        p[20] = 0x0d60;
        p
    }
}

impl Function for E1000 {
    const NAME: &'static str = "e1000";
    type Setup = Setup;
    type State = E1000State;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "mac", kind: "text", about: "its address, as 52:54:00:12:34:56" },
        Opt { name: "model", kind: "text", about: "82540em, 82544gc or 82545em" },
        Opt { name: "extra_mac_registers", kind: "yes", about: "it has also the registers that machines of before 2.5 had not" },
        Opt { name: "init-vet", kind: "yes", about: "the kind of the tags of VLAN is there from the beginning" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let mut s = Setup { mac: address_of(options)?, ..Setup::default() };
        s.model = match options.text("model") {
            None | Some("82540em") => Model::M82540em,
            Some("82544gc") => Model::M82544gc,
            Some("82545em") => Model::M82545em,
            Some(other) => return Err(Refused::new(format!("model={other}: it is 82540em, 82544gc or 82545em"))),
        };
        s.all_registers = options.yes("extra_mac_registers")?.unwrap_or(true);
        s.tag = if options.yes("init-vet")?.unwrap_or(true) { heads::TAG } else { 0 };
        Ok(s)
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = setup.begin(Wire::default());
        Ok(E1000 { setup, s, writes: Later::default() })
    }
    fn about(&self, _: &Seat) -> About {
        About {
            vendor: 0x8086,
            device: self.setup.model.device(),
            revision: 3,
            class: 0x02_00_00,
            pin: Some(0),
            bars: vec![
                Bar::new(0, Wide::Memory, Area::new("e1000-mmio", SPACE.into()).works(Size::Four, Size::Four)),
                Bar::new(1, Wide::Ports, Area::new("e1000-io", 64).works(Size::Four, Size::Four)),
            ],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut E1000State {
        &mut self.s
    }
    fn check(&self, s: &E1000State) -> Result<(), Refused> {
        if !s.regs.check() || !s.sending.check() {
            return Err(Refused::new("the registers of the card are not as many as they are"));
        }
        s.wire.check()
    }

    fn resume(&mut self, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        self.s.wire.resume(cx);
        self.say(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.reset(cx);
        self.s = self.setup.begin(wire);
        self.say(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx<'_, '_>) -> u64 {
        self.writes.begin();
        let at = match (place.area, place.at) {
            (REGISTERS, at) => at as u32,
            (_, 0) => return self.s.port.into(),
            (_, 4) => self.s.port,
            _ => return 0,
        };
        let value = self.read_register(at, cx);
        if at == ICR {
            self.say(cx);
        }
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        let at = match (place.area, place.at) {
            (REGISTERS, at) => at as u32,
            (_, 0) => {
                self.s.port = value as u32 & (SPACE - 4);
                return;
            }
            (_, 4) => self.s.port,
            _ => return,
        };
        self.write_register(at, value as u32, cx);
        self.end(cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        match timer {
            AGREES => {
                self.s.agrees = None;
                if self.s.wire.is_up() {
                    self.s.phy[phy::STATUS] |= phy::AGREED;
                    self.s.phy[phy::PARTNER] = self.setup.model.phy()[phy::PARTNER] | 1 << 14;
                    self.set_link(true, cx);
                }
            }
            WINDOW => {
                self.s.window = None;
                self.cause(0, cx);
            }
            _ => self.s.settles = None,
        }
        self.end(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        if let News::Cable(up) = self.s.wire.answered(ask, answer, cx) {
            if !up {
                self.s.agrees = None;
                self.set_link(false, cx);
            } else if self.s.phy[phy::CONTROL] & phy::AGREE != 0 {
                self.agree(cx);
            } else {
                self.set_link(true, cx);
            }
        }
        self.end(cx);
    }
    fn configured(&mut self, at: usize, _: usize, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        // It may be master of the bus now, or not any more.
        if at < 8 {
            self.end(cx);
        }
    }
}
