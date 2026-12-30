// Own
use super::*;
use crate::Css;
use crate::css::SHARED;
use oxhive_engine_base::{Made, Machine, Part, Setup, trial};
use std::cell::Cell;
use std::sync::Arc;

state! {
    pub struct EchoState: "echo", version 1 {
        said: Vec<u8>,
    }
}
/// It keeps what it is told (up to 8 bytes) and says it again.
struct Echo(EchoState);
impl Unit for Echo {
    const NAME: &'static str = "echo";
    type Setup = ();
    type State = EchoState;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new(_: ()) -> Result<Self, Refused> {
        Ok(Echo(EchoState { said: Vec::new() }))
    }
    fn identity(&self) -> Identity {
        Identity { control: 0x3832, control_model: 7, device: 0, device_model: 0 }
    }
    fn state(&mut self) -> &mut EchoState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx<'_, '_>) {}
    fn reset(&mut self, _: Reset, _: &mut Cx<'_, '_>) {
        self.0.said.clear();
    }
    fn off(&mut self, _: &mut Cx<'_, '_>) {
        self.0.said = b"off".to_vec();
    }
    fn order(&mut self, code: u8, data: &mut Data, cx: &mut Cx<'_, '_>) -> Result<(), Bad> {
        match code {
            1 => {
                let mut b = vec![0; data.up_to(8)? as usize];
                data.take(cx.memory(), &mut b)?;
                self.0.said = b;
                Ok(())
            }
            2 => {
                data.needs(self.0.said.len() as u32)?;
                data.give(cx.memory(), &self.0.said)
            }
            _ => Err(UNKNOWN),
        }
    }
    fn rung(&mut self, _: u64, cx: &mut Cx<'_, '_>) {
        cx.attention(device::ATTENTION);
        cx.adapter(5);
    }
}

fn seat() -> Seat {
    Seat { id: Id::new(1, 3).unwrap(), number: 0x1234 }
}
#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ccw<Echo>>(&(seat(), ()));
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ccw<Echo>>(&(seat(), ()), &[include_str!("../states/ccw-1.hex")]);
}

struct Bench {
    machine: Arc<Machine>,
    memory: Memory,
    now: Cell<u64>,
}
const PARAMETER: u32 = 0xabcd_0123;
const PROGRAM: u32 = 0x1000;

impl Bench {
    /// With its subchannel on, in class 3, and the sense in the answers.
    fn new() -> Bench {
        let memory = Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let css = machine.add("css", Made::of::<Css>(()).unwrap()).unwrap();
        machine.place(&css, 0, Some((SPACE, SHARED)));
        let slot = machine.add("echo", Made::of::<Ccw<Echo>>((seat(), ())).unwrap()).unwrap();
        machine.join(&slot, 0, &css, 0);
        machine.reset_all(Reset::On);
        let b = Bench { machine, memory, now: Cell::new(0) };
        b.modify(pmcw::ENABLED | 3 << pmcw::CLASS_AT, pmcw::SENSE);
        b
    }
    fn put(&self, at: u64, bytes: &[u8]) {
        for (n, b) in (0..).zip(bytes) {
            self.machine.door().write(SPACE, css::at(seat().id) + at + n, &[*b]);
        }
    }
    fn page<const N: usize>(&self) -> [u8; N] {
        let mut out = [0; N];
        for (n, b) in (0..).zip(&mut out) {
            self.machine.door().read(SPACE, css::at(seat().id) + n, std::slice::from_mut(b));
        }
        out
    }
    fn order(&self, what: u32) -> u32 {
        let at = css::at(seat().id) + reg::ORDER;
        self.machine.door().write(SPACE, at, &what.to_be_bytes());
        let mut b = [0; 4];
        self.machine.door().read(SPACE, at, &mut b);
        u32::from_be_bytes(b) - 0x100
    }
    fn modify(&self, flags: u32, last: u32) {
        assert_eq!(self.order(order::STORE), 0);
        let mut b = self.page::<52>();
        b[4..8].copy_from_slice(&flags.to_be_bytes());
        b[24..28].copy_from_slice(&last.to_be_bytes());
        self.put(0, &b);
        assert_eq!(self.order(order::MODIFY), 0);
    }
    fn program(&self, words: &[(u8, u8, u16, u32)]) {
        let all: Vec<u8> = words.iter().flat_map(|(code, marks, count, at)| [&[*code, *marks][..], &count.to_be_bytes(), &at.to_be_bytes()].concat()).collect();
        self.memory.write(PROGRAM.into(), &all).unwrap();
    }
    fn start(&self, flags: u32) -> u32 {
        self.put(0, &[PARAMETER, 0xff00 | orb::FORM_1 | flags, PROGRAM].map(u32::to_be_bytes).concat());
        self.order(order::START)
    }
    /// Control, address, device, channel and what was left; none if nothing waits.
    fn test(&self) -> Option<(u32, u32, u8, u8, u16)> {
        let done = self.order(order::TEST) == 0;
        let b = self.page::<12>();
        let word = |n: usize| u32::from_be_bytes([b[n], b[n + 1], b[n + 2], b[n + 3]]);
        done.then(|| (word(0) & 0xffff, word(4), b[8], b[9], word(8) as u16))
    }
    fn interrupt(&self, class: u64) -> u64 {
        let mut b = [0; 8];
        self.machine.door().read(SPACE, SHARED + class * 8, &mut b);
        u64::from_be_bytes(b)
    }
    /// Some time goes by.
    fn waits(&self) {
        self.now.set(self.now.get() + 1_000_000);
        assert!(self.machine.step(Ns(self.now.get())).unwrap());
    }
    /// How a program ends.
    fn runs(&self, words: &[(u8, u8, u16, u32)]) -> (u8, u8, u16) {
        self.program(words);
        assert_eq!(self.start(0), 0);
        let (_, _, device, channel, left) = self.test().unwrap();
        (device, channel, left)
    }
}
const GOOD: u8 = device::CHANNEL_END | device::END;
const WRONG: (u8, u8) = (0, channel::PROGRAM);

#[test]
fn a_program_with_its_interrupt() {
    let b = Bench::new();
    b.memory.write(0x2000, b"hello").unwrap();
    b.program(&[(1, ccw::CHAIN, 5, 0x2000), (3, ccw::CHAIN | ccw::ANY_LENGTH, 1, 0), (2, 0, 5, 0x3000)]);
    assert_eq!(b.start(0), 0);
    // Until it is seen there is no other.
    assert_eq!((b.start(0), b.order(order::MODIFY), b.order(order::CANCEL)), (1, 1, 1));
    assert_eq!([b.interrupt(3), b.interrupt(3)], [0x3_0003_abcd_0123, 0]);
    let ended = scsw::START | scsw::PRIMARY | scsw::SECONDARY | scsw::PENDING;
    assert_eq!(b.test(), Some((ended, PROGRAM + 24, GOOD, 0, 0)));
    assert_eq!((b.test(), b.interrupt(3)), (None, 0));
    let mut out = [0; 5];
    b.memory.read(0x3000, &mut out).unwrap();
    assert_eq!(&out, b"hello");
    // Seen before its interrupt, there is none.
    assert_eq!(b.start(0), 0);
    assert!(b.test().is_some());
    assert_eq!(b.interrupt(3), 0);
}

#[test]
fn what_it_is_and_its_sense() {
    let b = Bench::new();
    assert_eq!(b.runs(&[(0xe4, ccw::ANY_LENGTH, 7, 0x2000)]), (GOOD, 0, 0));
    assert_eq!(b.memory.load_u64(0x2000).unwrap().to_le_bytes(), [0xff, 0x38, 0x32, 7, 0, 0, 0, 0]);
    // An order that it does not have. The sense comes with the answer, and is not there after it.
    b.program(&[(0x55, 0, 1, 0)]);
    assert_eq!(b.start(0), 0);
    assert_eq!(b.order(order::TEST), 0);
    let irb = b.page::<96>();
    assert_eq!((irb[8], irb[9], irb[16], irb[17], irb[32]), (device::CHECK, 0, 1, 32, sense::REJECT));
    assert_eq!(b.runs(&[(4, ccw::ANY_LENGTH, 40, 0x2000)]), (GOOD, 0, 8));
    assert_eq!(b.memory.load_u8(0x2000), Ok(0));
}

/// "No operation" takes any length, and "sense ID" only one piece.
#[test]
fn lengths_of_what_every_device_has() {
    let b = Bench::new();
    for len in [0, 1, u16::MAX] {
        let (device, channel, _) = b.runs(&[(3, 0, len, 0x2000)]);
        assert_eq!((device, channel), (GOOD, 0), "{len}");
    }
    let (device, channel, _) = b.runs(&[(0xe4, ccw::CHAIN_DATA | ccw::ANY_LENGTH, 4, 0x2000), (0, ccw::ANY_LENGTH, 3, 0x2004)]);
    assert_eq!((device, channel), WRONG);
}

#[test]
fn data_in_a_chain_is_one() {
    let b = Bench::new();
    b.memory.write(0x2000, b"abcdefgh").unwrap();
    assert_eq!(b.runs(&[(1, ccw::CHAIN_DATA, 2, 0x2000), (8, 0, 0, PROGRAM + 24), (0, 0, 0, 0), (0xff, 0, 3, 0x2005)]), (GOOD, 0, 0));
    assert_eq!(b.runs(&[(2, 0, 5, 0x3000)]), (GOOD, 0, 0));
    let mut out = [0; 5];
    b.memory.read(0x3000, &mut out).unwrap();
    assert_eq!(&out, b"abfgh");
}

#[test]
fn a_program_that_is_wrong_ends_and_says_so() {
    let b = Bench::new();
    let here = PROGRAM;
    for (n, words) in [
        // The length of an order, one that is not there, and an address beyond the memory.
        &[(1, 0, 9, 0x2000)][..],
        &[(1, 0, 1, 1 << 20)],
        &[(1, 0, 2, (1 << 20) - 1)],
        &[(1, 0, 1, 0x8000_0000)],
        &[(0, 0, 1, 0)],
        // Two jumps together, and a program without an end.
        &[(8, 0, 0, here + 8), (8, 0, 0, here)],
        &[(3, ccw::CHAIN, 1, 0), (8, 0, 0, here)],
        // It wants to be suspended and may not.
        &[(3, ccw::SUSPEND, 1, 0)],
        &[(1, ccw::PIECES, 1, 0)],
        &[(1, ccw::CHAIN_DATA, 1, 0), (1, 0, 0, 0)],
    ]
    .iter()
    .enumerate()
    {
        b.program(words);
        assert_eq!(b.start(0), 0);
        // One that is long goes on after the instruction.
        b.waits();
        let (control, _, device, channel, _) = b.test().unwrap_or_else(|| panic!("{n}: it did not end"));
        assert_eq!((device, channel, control & scsw::ALERT), (WRONG.0, WRONG.1, scsw::ALERT), "{n}");
    }
    for flags in [orb::TRANSPORT, orb::PIECES] {
        b.program(&[(3, 0, 1, 0)]);
        assert_eq!(b.start(flags), 0);
        assert_eq!(b.test().unwrap().3, channel::PROGRAM);
    }
    assert_eq!(b.runs(&[(1, 0, 8, 0x2000)]), (GOOD, 0, 0));
}

#[test]
fn a_long_program_does_not_stop_the_machine_and_can_be_stopped() {
    let b = Bench::new();
    // Each order moves something, and it has fewer jumps than the limit: it is long, but not wrong.
    let mut words = vec![(1, ccw::CHAIN, 1, 0x2000); 1000];
    words[999].1 = 0;
    b.program(&words);
    assert_eq!(b.start(0), 0);
    assert_eq!((b.test(), b.start(0), b.order(order::CANCEL)), (None, 2, 2));
    assert_eq!(b.order(order::HALT), 0);
    let (control, _, device, _, _) = b.test().unwrap();
    assert_eq!((control, device), (scsw::START | scsw::HALT | scsw::PRIMARY | scsw::SECONDARY | scsw::PENDING, GOOD));
    b.waits();
    assert_eq!(b.test(), None);
    assert_eq!(b.start(0), 0);
    assert_eq!(b.order(order::CLEAR), 0);
    assert_eq!(b.test().unwrap().0, scsw::CLEAR | scsw::PENDING);
    assert_eq!(b.start(0), 0);
    b.waits();
    assert_eq!(b.test().unwrap().2, GOOD);
}

#[test]
fn suspended_and_resumed() {
    let b = Bench::new();
    b.memory.write(0x2000, b"xy").unwrap();
    b.program(&[(1, ccw::CHAIN, 1, 0x2000), (1, ccw::SUSPEND, 2, 0x2000)]);
    assert_eq!(b.start(orb::SUSPENDS), 0);
    assert_eq!((b.order(order::RESUME), b.order(order::HALT)), (1, 1));
    assert_eq!(b.test().unwrap().0, scsw::START | scsw::SUSPENDED | scsw::INTERMEDIATE | scsw::PENDING);
    assert_eq!((b.start(0), b.order(order::RESUME)), (2, 0));
    let (control, _, device, _, left) = b.test().unwrap();
    assert_eq!((control & scsw::STATUS, device, left), (scsw::PRIMARY | scsw::SECONDARY | scsw::PENDING, GOOD, 0));
    assert_eq!(b.order(order::RESUME), 2);
}

#[test]
fn one_that_is_off_and_what_can_be_changed() {
    let b = Bench::new();
    b.put(0, &[0xff; 52]);
    assert_eq!(b.order(order::MODIFY), 0);
    assert_eq!(b.order(order::STORE), 0);
    let s = b.page::<52>();
    // Its number, its paths, and the bits of nothing stay.
    assert_eq!(s[4..12], [0x38, 0xfd, 0x12, 0x34, 0xff, 0, 0, 0x80]);
    assert_eq!((s[15], &s[16..27], s[27]), (0x80, &[0; 11][..], 7));
    b.modify(0, 0);
    assert_eq!([order::TEST, order::HALT, order::CLEAR, order::RESUME, order::CANCEL].map(|o| b.order(o)), [3; 5]);
    assert_eq!((b.start(0), b.order(99)), (3, 3));
    // Nobody hears it.
    b.put(reg::BELL, &[0]);
    b.machine.door().write(SPACE, css::at(seat().id) + reg::BELL, &[0; 8]);
    assert_eq!(b.interrupt(3), 0);
    b.modify(pmcw::ENABLED, 0);
    assert_eq!(b.runs(&[(2, 0, 3, 0x3000)]), (GOOD, 0, 0));
}

#[test]
fn what_the_guest_did_not_ask_for() {
    let b = Bench::new();
    let ring = || b.machine.door().write(SPACE, css::at(seat().id) + reg::BELL, &[0; 8]);
    ring();
    ring();
    assert_eq!([b.interrupt(3), b.interrupt(3), b.interrupt(5), b.interrupt(5)], [0x3_0003_0000_0000, 0, 0x8000_0000_0000_0000, 0]);
    let (control, _, device, ..) = b.test().unwrap();
    assert_eq!((control, device), (scsw::ALERT | scsw::PENDING, device::ATTENTION));
}

#[test]
fn the_starts_are_counted() {
    let b = Bench::new();
    b.memory.write(0x4000, &[0, 0, 0, 0xff, 0xff]).unwrap();
    b.modify(pmcw::ENABLED | pmcw::COUNTED, 0);
    b.put(0, &0x4000u64.to_be_bytes());
    assert_eq!(b.order(order::COUNT), 0);
    // The block is that of its index, 0.
    assert_eq!(b.memory.load_u16(0x4000), Ok(0x0100));
    b.modify(pmcw::ENABLED, 0);
    b.put(0, &0x4000u64.to_be_bytes());
    b.order(order::COUNT);
    b.put(0, &[0xff; 8]);
    b.order(order::COUNT);
    assert_eq!(b.memory.load_u16(0x4000), Ok(0x0100));
}

#[test]
fn a_reset_leaves_nothing_waiting() {
    let b = Bench::new();
    b.program(&[(3, 0, 1, 0)]);
    assert_eq!(b.start(0), 0);
    b.machine.reset_all(Reset::Machine);
    assert_eq!((b.interrupt(3), b.order(order::TEST)), (0, 3));
}

#[test]
fn numbers_that_are_written() {
    assert_eq!(number_of("fe.3.00aF"), Ok((0xfe, 3, 0xaf)));
    assert_eq!(number_of("fe.0.1"), Ok((0xfe, 0, 1)));
    for bad in ["", "fe", "fe.0", "fe.0.1.2", "fe.0.12345", "fe.0.+1", "fe..1", "0xfe.0.1", "fe.00.1", "fe.g.1", " fe.0.1"] {
        assert!(number_of(bad).is_err(), "{bad:?}");
    }
    assert_eq!(number_of("fe.4.0001").unwrap_err().to_string(), "Invalid cssid or ssid: cssid fe, ssid 4");
    let options = |all: &[(&str, &str)]| Seat::of(&Options(all.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()));
    assert_eq!(options(&[("devno", "fe.1.1234"), ("subchannel", "fe.1.0003")]).unwrap(), seat());
    assert!(options(&[("devno", "fe.1.1234"), ("subchannel", "fe.2.0003")]).is_err());
}
