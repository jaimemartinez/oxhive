// Own
use super::*;
use crate::intel::order;
use oxhive_engine_net::sum;
use oxhive_engine_pci::{Bus, regs as config};
use std::sync::{Arc, Mutex};

const SEAT: Seat = Seat { link: oxhive_engine_pci::Link::Pci, ..Seat::new(Bus::ROOT, 3, 0) };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<E1000>>(&(SEAT, Setup::default()));
    trial::laws::<Pci<E1000>>(&(SEAT, Setup { model: Model::M82544gc, all_registers: false, tag: 0, ..Setup::default() }));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<E1000>>(&(SEAT, Setup::default()), &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Seen {
    asked: Vec<(Token, Request)>,
    pin: bool,
    ups: u32,
}
#[derive(Clone, Default)]
struct End(Arc<Mutex<Seen>>);
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        self.0.lock().unwrap().asked.push((token, what));
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().asked.retain(|(t, _)| *t != token);
    }
}
impl Sink for End {
    fn line(&self, _: u16, high: bool) {
        let mut s = self.0.lock().unwrap();
        s.pin = high;
        s.ups += u32::from(high);
    }
}

struct Bench {
    machine: Arc<Machine>,
    door: Door,
    end: End,
    back: Back,
}
const AT: u64 = 0xe000_0000;
/// Where things are in the memory: the rings, and what they point to.
const SENDS: u64 = 0x1000;
const COMES: u64 = 0x2000;
const DATA: u64 = 0x4000;
const OTHERS: [u8; 6] = [0x52, 0x54, 0, 0x12, 0x34, 0x99];

impl Bench {
    fn new() -> Bench {
        let memory = Memory::new(vec![Part { start: 0, len: 0x40000, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(oxhive_engine_base::Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
        machine.window(0, Some(Window { space: Space::MEMORY, at: 0, len: 1 << 32, rank: -1, shows: (Bus::ROOT.memory(), 0), read_only: false, written: None }));
        let slot = machine.add("e", KIND.make(&Options(vec![("addr".into(), "3".into())])).unwrap()).unwrap();
        let end = End::default();
        machine.join_sink(&slot, oxhive_engine_pci::FunctionLines::of(slot.shape()).unwrap().out, Arc::new(end.clone()), 0);
        let mut back = None;
        machine.set_outside(&slot, |b| {
            back = Some(b);
            Box::new(end.clone())
        });
        machine.reset(&slot, Reset::On);
        let mut b = Bench { door: machine.door(), machine, end, back: back.unwrap() };
        let mut set = |at: usize, v: u32| b.door.write(Bus::ROOT.config(), 3 << 15 | at as u64, &v.to_le_bytes());
        set(config::BARS, AT as u32);
        set(config::COMMAND, 6);
        b
    }
    fn get(&mut self, at: u32) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, AT + u64::from(at), &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u32, value: u32) {
        self.door.write(Space::MEMORY, AT + u64::from(at), &value.to_le_bytes());
    }
    fn put(&self, at: u64, bytes: &[u8]) {
        self.machine.memory().write(at, bytes).unwrap();
    }
    fn take(&self, at: u64, len: usize) -> Vec<u8> {
        let mut b = vec![0; len];
        self.machine.memory().read(at, &mut b).unwrap();
        b
    }
    fn wait(&self, ns: u64) {
        self.machine.step(self.machine.clock.now().after(ns)).unwrap();
    }
    fn pin(&self) -> bool {
        self.end.0.lock().unwrap().pin
    }
    fn answer(&self, which: impl Fn(&Request) -> bool, answer: Answer) -> bool {
        let found = {
            let mut s = self.end.0.lock().unwrap();
            s.asked.iter().position(|(_, r)| which(r)).map(|n| s.asked.remove(n).0)
        };
        found.inspect(|t| self.back.answer(*t, answer)).is_some()
    }
    /// The packet on its way, which then goes.
    fn sent(&self) -> Option<Packet> {
        let p = self.end.0.lock().unwrap().asked.iter().find_map(|(_, r)| match r {
            Request::Transmit { bytes: Frame::Own(b), work } => Some(Packet { bytes: b.clone(), work: *work }),
            _ => None,
        });
        if p.is_some() {
            self.answer(|r| matches!(r, Request::Transmit { .. }), Answer::Done);
        }
        p
    }
    /// Whether it wanted them.
    fn come(&self, all: &[Vec<u8>]) -> bool {
        let all = all.iter().map(|p| Packet { bytes: p[..].into(), work: Work::default() }).collect();
        self.answer(|r| matches!(r, Request::Hear { .. }), Answer::Packets(all))
    }
    /// Eight descriptors that wait for packets, with buffers of 256 bytes, all given but one.
    fn receives(&mut self, rctl: u32) {
        self.set(RCTL, 0);
        for n in 0..8 {
            self.put(COMES + n * 16, &[(DATA + n * 0x100).to_le_bytes(), [0xee; 8]].concat());
        }
        self.set(RDBAL, COMES as u32);
        self.set(RDLEN, 128);
        self.set(RDH, 0);
        self.set(RDT, 7);
        self.set(RCTL, RCTL_EN | RCTL_BAM | 3 << 16 | rctl);
        self.wait(TO_SETTLE);
    }
    /// Its length, state and tag.
    fn came(&self, n: u64) -> (u16, u8, u16) {
        let d = self.take(COMES + n * 16 + 8, 8);
        (u16::from_le_bytes([d[0], d[1]]), d[4], u16::from_le_bytes([d[6], d[7]]))
    }
    fn sends(&mut self, all: &[[u8; 16]]) {
        self.set(TCTL, 0);
        self.put(SENDS, &all.concat());
        self.set(TDBAL, SENDS as u32);
        self.set(TDLEN, 128);
        self.set(TDH, 0);
        self.set(TDT, all.len() as u32);
        self.set(TCTL, TCTL_EN);
    }
}
fn packet(to: [u8; 6], len: usize) -> Vec<u8> {
    let mut p = [&to[..], &OTHERS, &[0x88, 0xb5]].concat();
    p.extend((14..len).map(|n| n as u8 ^ (n >> 8) as u8));
    p
}
fn ours() -> [u8; 6] {
    Setup::default().mac
}
fn old(at: u64, len: u16, how: u32) -> [u8; 16] {
    descriptor(at, u32::from(len) | how)
}
fn descriptor(at: u64, low: u32) -> [u8; 16] {
    [&at.to_le_bytes()[..], &low.to_le_bytes(), &[0; 4]].concat().try_into().unwrap()
}

#[test]
fn its_registers_after_a_reset() {
    let mut b = Bench::new();
    let of = |b: &mut Bench| [CTRL, STATUS, PBA, LEDCTL, VET, RA, RA + 4].map(|r| b.get(r));
    let first = [0x0014_0240, 0x8008_0783, 0x0010_0030, 0x602, 0x8100, 0x1200_5452, 0x8000_5634];
    assert_eq!(of(&mut b), first);
    // Not there, and one that only reads.
    b.set(0x0ff0, 5);
    b.set(STATUS, 0);
    assert_eq!((b.get(0x0ff0), b.get(STATUS)), (0, 0x8008_0783));
    b.set(PBA, 7);
    b.set(TDT, 0x1_0005);
    assert_eq!((b.get(PBA), b.get(TDT)), (7, 5));
    b.set(CTRL, CTRL_RST);
    assert_eq!((of(&mut b), b.get(TDT)), (first, 0));
    // The same ones by the ports.
    let set = |b: &mut Bench, at: usize, v: u32| b.door.write(Bus::ROOT.config(), 3 << 15 | at as u64, &v.to_le_bytes());
    set(&mut b, config::BARS + 4, 0xc000);
    set(&mut b, config::COMMAND, 7);
    b.door.write(Space::PORTS, 0xc000, &VET.to_le_bytes());
    b.door.write(Space::PORTS, 0xc004, &0x88a8u32.to_le_bytes());
    assert_eq!(b.get(VET), 0x88a8);
}

#[test]
fn its_words_and_its_phy() {
    let mut b = Bench::new();
    let mut sum = 0u16;
    for n in 0..64 {
        b.set(EERD, n << 8 | 1);
        let v = b.get(EERD);
        assert_eq!(v & 0xffff, n << 8 | 0x10);
        sum = sum.wrapping_add((v >> 16) as u16);
        if n == 0 {
            assert_eq!(v >> 16, 0x5452);
        }
    }
    assert_eq!(sum, 0xbaba);
    b.set(EERD, 64 << 8 | 1);
    assert_eq!(b.get(EERD), 64 << 8 | 0x10);

    let mut ask = |n: u32, phy: u32| {
        b.set(MDIC, MDIC_READ | phy << 21 | n << 16);
        b.get(MDIC)
    };
    assert_eq!(ask(2, 1) & 0xffff, 0x0141);
    assert_eq!(ask(3, 1), 0x1000_0000 | MDIC_READ | 1 << 21 | 3 << 16 | 0x0c20);
    assert!(ask(2, 2) & MDIC_ERROR != 0 && ask(8, 1) & MDIC_ERROR != 0);
    // It agrees again: half a second without a link, and an interrupt at the end.
    b.set(IMS, LSC);
    b.set(MDIC, MDIC_WRITE | 1 << 21 | 0x1340);
    assert_eq!(b.get(STATUS) & STATUS_LU, 0);
    b.wait(TO_AGREE - 1);
    assert_eq!((b.get(STATUS) & STATUS_LU, b.pin()), (0, false));
    b.wait(1);
    assert_eq!((b.get(STATUS) & STATUS_LU, b.pin()), (STATUS_LU, true));
    assert_eq!((b.get(ICR), b.get(ICR), b.pin()), (LSC, 0, false));
}

#[test]
fn a_packet_that_goes() {
    let mut b = Bench::new();
    let p = packet(OTHERS, 100);
    b.put(DATA, &p);
    b.set(IMS, TXDW);
    // In two pieces, and another one after it.
    b.sends(&[old(DATA, 40, order::TELL), old(DATA + 40, 60, order::LAST), old(DATA, 100, order::LAST | order::TELL)]);
    assert_eq!(b.get(TDH), 2, "the second one waits for the first");
    let first = b.sent().unwrap();
    assert_eq!((&first.bytes[..], first.work), (&p[..], Work::default()));
    assert_eq!(b.get(TDH), 3);
    assert_eq!(b.sent().unwrap().bytes[..], p[..]);
    assert!(b.sent().is_none());
    let done = |n: u64| b.take(SENDS + n * 16 + 12, 1)[0] & 1;
    assert_eq!([done(0), done(1), done(2)], [1, 0, 1]);
    assert!(b.pin());
    assert_eq!(b.get(ICR), TXDW | TXQE);
    assert_eq!((b.get(GPTC), b.get(GPTC), b.get(TOTL), b.get(TOTH), b.get(TOTL)), (2, 0, 208, 0, 0));
}

#[test]
fn a_packet_in_two_times_and_one_that_is_too_long() {
    let mut b = Bench::new();
    let p = packet(OTHERS, 100);
    b.put(DATA, &p);
    b.sends(&[old(DATA, 40, 0)]);
    assert!(b.sent().is_none());
    b.put(SENDS + 16, &old(DATA + 40, 60, order::LAST));
    b.set(TDT, 2);
    assert_eq!(b.sent().unwrap().bytes[..], p[..]);
    // 65,000 bytes twice in one, and then a good one.
    b.sends(&[old(0, 65_000, 0), old(0, 65_000, 0), old(0, 10, order::LAST | order::TELL), old(DATA, 100, order::LAST)]);
    assert_eq!(b.sent().unwrap().bytes[..], p[..]);
    // From where there is no memory, or without leave to be master.
    b.sends(&[old(1 << 40, 100, order::LAST | order::TELL)]);
    assert!(b.sent().is_none());
    assert_eq!((b.get(TDH), b.take(SENDS + 12, 1)[0]), (1, 1));
    // Rings that make no sense end.
    b.set(TDT, 0xffff);
    b.set(TDLEN, 0);
    b.set(TDT, 5);
    assert!(b.sent().is_none());
}

#[test]
fn one_that_is_cut_and_one_with_its_sum() {
    let mut b = Bench::new();
    let mut p = vec![2, 0, 0, 0, 0, 1, 2, 0, 0, 0, 0, 2, 8, 0, 0x45, 0, 0, 0, 0, 1, 0, 0, 64, 6, 0, 0, 10, 0, 0, 1, 10, 0, 0, 2];
    p.extend([0, 1, 0, 2, 0, 0, 0, 9, 0, 0, 0, 0, 0x50, 0x10, 1, 0, 0, 0, 0, 0]);
    p.extend([7; 2500]);
    b.put(DATA, &p);
    let context = |cuts: bool| {
        let low = order::NEW | order::TELL | 1 << 24 | 1 << 25 | if cuts { 1 << 26 } else { 0 } | 2500;
        let mut d = descriptor(0, low);
        d[..8].copy_from_slice(&[14, 24, 33, 0, 34, 50, 0, 0]);
        (d[13], d[14], d[15]) = (54, (1000 & 0xff) as u8, (1000 >> 8) as u8);
        d
    };
    let mut data = descriptor(DATA, order::NEW | 1 << 20 | order::LAST | order::CUT | order::TAG | p.len() as u32);
    (data[13], data[14], data[15]) = (3, 0x23, 0x01);
    b.sends(&[context(true), data]);
    let sent = b.sent().unwrap();
    let cut = sent.work.cut.unwrap();
    assert_eq!((cut.kind, cut.head, cut.size, sent.bytes.len()), (Cutting::Tcp4, 58, 1000, p.len() + 4));
    assert_eq!(sent.bytes[12..18], [0x81, 0, 0x01, 0x23, 8, 0]);
    assert_eq!((b.get(TSCTC), b.get(GPTC), b.get(TOTL)), (1, 3, (3 * (58 + 4) + 2500) as u32));
    let mut n = 0;
    assert!(oxhive_engine_net::cut::done(&sent.bytes, &sent.work, |o| {
        let heads = heads::Heads::of(o);
        assert_eq!(sum::Right::of(o, &heads), sum::Right { ip: Some(true), carried: Some(true) });
        n += 1;
    }));
    assert_eq!(n, 3);

    // Without cutting: the sum of IP is made here, and the other one is left.
    let mut data = descriptor(DATA, order::NEW | 1 << 20 | order::LAST | 200);
    data[13] = 3;
    b.sends(&[context(false), data]);
    let sent = b.sent().unwrap();
    assert_eq!((sent.bytes.len(), sent.work), (200, Work { sum: Some((34, 16)), ..Work::default() }));
    assert_eq!(sum::end(sum::add(0, &sent.bytes[14..34])), 0);
}

#[test]
fn packets_that_come() {
    let mut b = Bench::new();
    b.set(IMS, RXT0);
    let good = packet(ours(), 80);
    assert!(!b.come(std::slice::from_ref(&good)), "it wants none yet");
    b.receives(0);
    // One for another card, one for all, one that takes two buffers.
    let (all, long) = (packet([0xff; 6], 60), packet(ours(), 400));
    assert!(b.come(&[good.clone(), packet(OTHERS, 90), all.clone(), long.clone()]));
    assert_eq!([0, 1, 2, 3, 4].map(|n| b.came(n)), [(84, 7, 0), (64, 7, 0), (256, 1, 0), (148, 7, 0), (0xeeee, 0xee, 0xeeee)]);
    assert_eq!((b.take(DATA, 80), b.take(DATA + 0x100, 60)), (good.clone(), all));
    assert_eq!([b.take(DATA + 0x200, 256), b.take(DATA + 0x300, 144)].concat(), long);
    assert_eq!((b.get(RDH), b.pin(), b.get(GPRC), b.get(BPRC)), (4, true, 3, 1));

    // There is room for 3: the fourth waits, and those after it. Nothing is lost.
    let many: Vec<_> = (0..6).map(|n| packet(ours(), 70 + n)).collect();
    assert!(b.come(&many));
    assert_eq!((b.get(RDH), b.get(RDT)), (7, 7));
    assert!(!b.come(std::slice::from_ref(&good)), "it has no room");
    b.set(RDT, 2);
    assert_eq!(b.get(RDH), 2);
    assert_eq!([4, 5, 6, 7, 0, 1].map(|n| b.came(n).0), [74, 75, 76, 77, 78, 79]);
    b.set(RDT, 1);
    assert!(b.come(&[good]), "and it goes on");
    assert_eq!(b.get(RDH), 3);
}

#[test]
fn which_packets_are_for_it() {
    let mut b = Bench::new();
    let group = [1, 0, 0x5e, 0, 0x12, 0x34];
    let mut tagged = packet(ours(), 80);
    tagged.splice(12..12, [0x81, 0, 0x20, 0x05]);
    let count = |b: &mut Bench, p: &[u8], rctl| {
        b.receives(rctl);
        b.come(&[p.to_vec()]);
        b.get(RDH)
    };
    assert_eq!(count(&mut b, &packet(OTHERS, 80), RCTL_UPE), 1);
    assert_eq!(count(&mut b, &packet(group, 80), 0), 0);
    assert_eq!(count(&mut b, &packet(group, 80), RCTL_MPE), 1);
    // Bits 47 to 36 of the address: 0x341 of 0x3412.
    b.set(MTA + (0x341 >> 5) * 4, 1 << (0x341 & 31));
    assert_eq!(count(&mut b, &packet(group, 80), 0), 1);
    assert_eq!(count(&mut b, &packet(ours(), 1514), 0), 6);
    assert_eq!(count(&mut b, &packet(ours(), 1515), 0), 0);
    assert_eq!(count(&mut b, &packet(ours(), 1515), RCTL_LPE), 6);
    // VLAN 5, that is let through, and whose tag goes apart.
    assert_eq!(count(&mut b, &tagged, RCTL_VFE), 0);
    b.set(VFTA, 1 << 5);
    b.set(CTRL, CTRL_SLU | CTRL_VME);
    assert_eq!(count(&mut b, &tagged, RCTL_VFE | RCTL_SECRC), 1);
    assert_eq!((b.came(0), b.take(DATA, 80)), ((80, 0xf, 0x2005), packet(ours(), 80)));
}

#[test]
fn interrupts_are_not_too_near() {
    let mut b = Bench::new();
    b.set(IMS, TXDW);
    let ups = |b: &Bench| b.end.0.lock().unwrap().ups;
    b.set(ICS, TXDW);
    assert_eq!((ups(&b), b.get(ICR)), (1, TXDW));
    b.set(ICS, TXDW);
    b.wait(127_999);
    assert_eq!((ups(&b), b.pin()), (1, false));
    b.wait(1);
    assert_eq!((ups(&b), b.pin()), (2, true));
    // Twice as far if the guest says so.
    b.set(ITR, 1000);
    b.get(ICR);
    b.wait(128_000);
    b.set(ICS, TXDW);
    b.get(ICR);
    b.set(ICS, TXDW);
    b.wait(255_999);
    assert_eq!(ups(&b), 3);
    b.wait(1);
    assert_eq!(ups(&b), 4);
    // Closed, nobody hears it.
    b.set(IMC, TXDW);
    assert!(!b.pin());
}

#[test]
fn the_cable_and_the_loop() {
    let mut b = Bench::new();
    b.set(IMS, LSC);
    let link = |b: &Bench, up| assert!(b.answer(|r| matches!(r, Request::Link { .. }), Answer::Link(up)));
    link(&b, false);
    assert_eq!((b.get(STATUS) & STATUS_LU, b.get(ICR)), (0, LSC));
    b.put(DATA, &packet(ours(), 100));
    b.sends(&[old(DATA, 100, order::LAST | order::TELL)]);
    assert!(b.sent().is_none());
    assert_eq!(b.get(TDH), 1);
    link(&b, true);
    assert_eq!(b.get(STATUS) & STATUS_LU, 0);
    b.wait(TO_AGREE);
    assert_eq!((b.get(STATUS) & STATUS_LU, b.get(ICR) & LSC), (STATUS_LU, LSC));
    // The loop of the PHY: it comes back and does not go out.
    b.receives(0);
    b.set(MDIC, MDIC_WRITE | 1 << 21 | 0x4140);
    b.sends(&[old(DATA, 100, order::LAST)]);
    assert!(b.sent().is_none());
    assert_eq!((b.get(RDH), b.came(0).0, b.take(DATA, 100)), (1, 104, packet(ours(), 100)));
}
