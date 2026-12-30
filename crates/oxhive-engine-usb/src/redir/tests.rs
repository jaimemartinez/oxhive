// Own
use super::*;
use crate::hid::testing::Hand;
use crate::wire::Status;
use oxhive_engine_base::{Made, Packet, Token, Work, trial};

fn setup(of: &[(&str, &str)]) -> Setup {
    Far::setup(&Options(of.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())).unwrap()
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Redirected>(&setup(&[]));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Redirected>(&setup(&[]), &[include_str!("states/1.hex")]);
}

const ALL: u32 = 0xff;

/// The other end, that a trial writes byte by byte.
struct There {
    h: Hand,
    hears: Option<Token>,
    looks: Option<Token>,
    /// What came to it and was not looked at.
    came: Vec<u8>,
    long: bool,
}
type Came = (u32, u64, Vec<u8>);

impl There {
    /// With the first word of both said.
    fn new(options: &[(&str, &str)], knows: u32) -> There {
        let h = Hand::of(Made::of::<Redirected>(setup(options)).unwrap(), Speed::High);
        let mut t = There { h, hears: None, looks: None, came: vec![], long: false };
        t.serve();
        let look = t.looks.take().unwrap();
        t.h.tells(look, Answer::Link(true));
        let (what, _, b) = t.next().unwrap();
        assert_eq!((what, b.len(), b[67], &b[..6]), (0, 68, 0, &b"oxhive"[..]));
        let mut hello = vec![0; 64];
        hello.extend(knows.to_le_bytes());
        t.says(kind::HELLO, 0, &hello);
        t.long = knows & knows::LONG_IDS != 0;
        t
    }
    fn serve(&mut self) {
        loop {
            let all = self.h.asked();
            if all.is_empty() {
                return;
            }
            for (token, what) in all {
                match what {
                    oxhive_engine_base::Request::Link { .. } => self.looks = Some(token),
                    oxhive_engine_base::Request::Hear { .. } => self.hears = Some(token),
                    oxhive_engine_base::Request::Write { bytes, .. } => {
                        self.came.extend(&bytes[..]);
                        self.h.tells(token, Answer::Done);
                    }
                    _ => panic!("it asks for something else"),
                }
            }
        }
    }
    fn next(&mut self) -> Option<Came> {
        self.serve();
        if self.came.is_empty() {
            return None;
        }
        let head = if self.long { 16 } else { 12 };
        let (what, size) = (word(&self.came, 0), word(&self.came, 4) as usize);
        let id = u64::from(word(&self.came, 8)) | if self.long { u64::from(word(&self.came, 12)) << 32 } else { 0 };
        let all: Vec<u8> = self.came.drain(..head + size).collect();
        Some((what, id, all[head..].to_vec()))
    }
    fn raw(&mut self, b: &[u8]) {
        self.serve();
        let token = self.hears.take().expect("it hears");
        self.h.tells(token, Answer::Packets([Packet { bytes: b.into(), work: Work::default() }].into()));
        self.serve();
    }
    fn bytes(&self, what: u32, id: u64, b: &[u8]) -> Vec<u8> {
        let mut all = [what, b.len() as u32].map(u32::to_le_bytes).concat();
        all.extend(&id.to_le_bytes()[..if self.long { 8 } else { 4 }]);
        all.extend(b);
        all
    }
    fn says(&mut self, what: u32, id: u64, b: &[u8]) {
        let all = self.bytes(what, id, b);
        self.raw(&all);
    }
    /// A device of one interface, with these ends: address, sort, interval and packet.
    fn ends(&mut self, ends: &[(u8, u8, u8, u16)]) {
        let mut b = vec![255; 32];
        b.resize(if self.long { 288 } else { 96 }, 0);
        for (end, sort, interval, packet) in [(0, 0, 0, 64), (0x80, 0, 0, 64)].iter().chain(ends) {
            let n = place(*end);
            (b[n], b[32 + n]) = (*sort, *interval);
            if self.long {
                b[96 + 2 * n..][..2].copy_from_slice(&packet.to_le_bytes());
                b[160 + 4 * n] = if *sort == sort::BULK { 16 } else { 0 };
            }
        }
        self.says(kind::ENDS, 0, &b);
    }
    fn plug(&mut self, speed: u8, vendor: u16, class: [u8; 3], ends: &[(u8, u8, u8, u16)]) {
        self.ends(ends);
        let mut b = vec![0; 132];
        b[0] = 1;
        for t in 0..3 {
            b[4 + 32 * (t + 1)] = class[t];
        }
        self.says(kind::FACES, 0, &b);
        let mut b = vec![speed, 0, 0, 0];
        b.extend([vendor, 1, 0x100].iter().flat_map(|w| w.to_le_bytes()));
        b.truncate(if self.long { 10 } else { 8 });
        self.says(kind::COMES, 0, &b);
        self.h.step(0);
        if self.h.is_plugged() {
            self.h.reset_at(Speed::ALL[usize::from(speed)]);
            assert_eq!(self.next().unwrap().0, kind::RESET);
        }
    }
}
fn stick(knows: u32) -> There {
    let mut t = There::new(&[], knows);
    t.plug(2, 0x781, [8, 6, 80], &[(0x81, sort::BULK, 0, 512), (2, sort::BULK, 0, 512)]);
    t
}

#[test]
fn a_stick_with_all_and_with_nothing_of_what_can_be_known() {
    for knows in [ALL, 0, ALL & !knows::LONG_BULK] {
        let mut t = stick(knows);
        assert!(t.h.is_plugged() && t.h.sleeps());
        // Its answers come cut anywhere, and in another order than that of the questions.
        let one = t.h.send(Way::In, 1, 0x1000, 512);
        let two = t.h.send(Way::In, 1, 0x2000, 512);
        let (a, b) = (t.next().unwrap(), t.next().unwrap());
        let own = if knows & knows::LONG_BULK != 0 { 10 } else { 8 };
        assert_eq!((a.0, a.2.len(), &a.2[..4]), (kind::BULK, own, &[0x81, 0, 0, 2][..]));
        let mut all = vec![];
        for (id, n) in [(b.1, 200), (a.1, 512)] {
            let mut own_bytes = vec![0; own];
            (own_bytes[0], own_bytes[2], own_bytes[3]) = (0x81, n as u8, (n >> 8) as u8);
            own_bytes.extend(vec![n as u8 | 1; n]);
            all.extend(t.bytes(kind::BULK, id, &own_bytes));
        }
        for some in all.chunks(77) {
            t.raw(some);
        }
        assert_eq!((t.h.over(one), t.h.over(two)), (Some((Status::Good, 512)), Some((Status::Good, 200))));
        let mut seen = [0; 201];
        t.h.memory().read(0x2000, &mut seen).unwrap();
        assert_eq!((seen[199], seen[200]), (201, 0));
        // It writes, and it goes with its bytes.
        t.h.memory().write(0x3000, &[7; 600]).unwrap();
        let out = t.h.send(Way::Out, 2, 0x3000, 600);
        let (what, id, bytes) = t.next().unwrap();
        assert_eq!((what, &bytes[own..]), (kind::BULK, &[7; 600][..]));
        let mut done = bytes[..own].to_vec();
        done[1] = status::STALL;
        t.says(kind::BULK, id, &done);
        assert_eq!(t.h.over(out), Some((Status::Stall, 0)));
        // More than what fits when only half of its length can be said.
        let big = t.h.send(Way::Out, 2, 0, 0x1_0000);
        assert_eq!(t.h.over(big).is_some(), knows & knows::LONG_BULK == 0);
    }
}

#[test]
fn its_requests() {
    let mut t = stick(ALL);
    let ask = |t: &mut There, what, value, index, len| t.h.begin(Request { what, value, index, len }, &[9; 8]);
    let n = ask(&mut t, 0x8006, 0x200, 0, 9);
    let (what, id, b) = t.next().unwrap();
    assert_eq!((what, &b[..]), (kind::CONTROL, &[0x80, 6, 0x80, 0, 0, 2, 0, 0, 9, 0][..]));
    let mut b = b;
    b.extend([9, 2, 9, 0, 1, 1, 0, 0xe0, 50]);
    t.says(kind::CONTROL, id, &b);
    assert_eq!(t.h.over(n), Some((Status::Good, 9)));
    // It may not awaken its port.
    let mut seen = [0; 9];
    t.h.memory().read(0, &mut seen).unwrap();
    assert_eq!(seen[7], 0xc0);
    // Those that have a packet of their own.
    for (what, value, index, len, sent, own, answer, said) in [
        (0x0009, 1, 0, 0, kind::SET_CONFIG, vec![1], kind::CONFIG, vec![0, 1]),
        (0x8008, 0, 0, 1, kind::GET_CONFIG, vec![], kind::CONFIG, vec![0, 1]),
        (0x010b, 2, 0, 0, kind::SET_ALTERNATE, vec![0, 2], kind::ALTERNATE, vec![0, 0, 2]),
        (0x810a, 0, 0, 1, kind::GET_ALTERNATE, vec![0], kind::ALTERNATE, vec![0, 0, 2]),
        (0x0000, 0, 0, 0, kind::CONTROL, vec![0; 10], kind::CONTROL, vec![0; 10]),
    ] {
        let n = ask(&mut t, what, value, index, len);
        let (k, id, b) = t.next().unwrap();
        assert_eq!((k, b), (sent, own));
        // One for another is not heard.
        t.says(answer, id + 1, &said);
        assert_eq!(t.h.over(n), None);
        t.says(answer, id, &said);
        assert_eq!(t.h.over(n), Some((Status::Good, len.into())), "{what:x}");
    }
    // Its address is of the port, and it does not go there.
    let n = ask(&mut t, 5, 3, 0, 0);
    assert!(t.h.over(n).is_some() && t.next().is_none());
    // One that is taken back, and whose answer comes late.
    let n = ask(&mut t, 0x8006, 0x100, 0, 18);
    let (_, id, b) = t.next().unwrap();
    t.h.cancel(n);
    assert!(t.h.over(n).is_some());
    assert_eq!(t.next().unwrap(), (kind::CANCEL, id, vec![]));
    t.says(kind::CONTROL, id, &b);
    assert_eq!(t.h.over(n), None);
}

#[test]
fn what_it_says_by_itself_waits_for_the_guest() {
    let mut t = There::new(&[], ALL);
    t.plug(1, 0x46d, [3, 1, 1], &[(0x81, sort::INTERRUPT, 10, 8), (2, sort::INTERRUPT, 10, 8)]);
    assert_eq!(t.h.get(1, 16), Err(Status::Nothing));
    assert_eq!(t.next().unwrap(), (kind::START_INTERRUPT, 0, vec![0x81]));
    let says = |t: &mut There, b: &[u8]| t.says(kind::INTERRUPT, 0, &[&[0x81, 0, b.len() as u8, 0], b].concat());
    says(&mut t, &[1; 8]);
    // It is not whole: a packet that is full says that there is more.
    assert_eq!(t.h.get(1, 16), Err(Status::Nothing));
    says(&mut t, &[2; 3]);
    says(&mut t, &[3; 1]);
    assert_eq!(t.h.get(1, 16).unwrap(), [1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2]);
    assert_eq!(t.h.get(1, 16).unwrap(), [3]);
    // It stopped by itself: the guest knows it once, and it begins again.
    t.says(kind::INTERRUPT_STATUS, 0, &[status::STALL, 0x81]);
    assert_eq!((t.h.get(1, 16), t.next()), (Err(Status::Stall), None));
    assert_eq!((t.h.get(1, 16), t.next().unwrap().0), (Err(Status::Nothing), kind::START_INTERRUPT));
    assert_eq!(t.h.put(2, &[5; 3]), Status::Good);
    assert_eq!(t.next().unwrap().2, [2, 0, 3, 0, 5, 5, 5]);
    // And nobody can fill the memory of the node with it.
    for _ in 0..3000 {
        says(&mut t, &[4; 1]);
    }
    assert!((0..5000).take_while(|_| t.h.get(1, 16).is_ok()).count() <= 2001);
}

#[test]
fn an_adapter_of_serial_ports_is_read_ahead() {
    for (vendor, first, second) in [(0x10c4, vec![1, 2, 3], vec![1, 2, 4]), (0x403, vec![1, 2, 3], vec![4])] {
        let mut t = There::new(&[], ALL);
        t.plug(1, vendor, [0xff; 3], &[(0x81, sort::BULK, 0, 64)]);
        let n = t.h.send(Way::In, 1, 0, 64);
        assert_eq!(t.next().unwrap(), (kind::START_BULK, 0, vec![0, 0, 0, 0, 0, 2, 0, 0, 0x81, 5]));
        let mut own = vec![0, 0, 0, 0, 3, 0, 0, 0, 0x81, 0];
        own.extend([1, 2, 3]);
        t.says(kind::AHEAD, 0, &own);
        assert_eq!(t.h.over(n), Some((Status::Good, 3)));
        for last in [3, 4] {
            own[12] = last;
            t.says(kind::AHEAD, 0, &own);
        }
        // What waited goes joined, and of one that marks its packets only once with the mark.
        let all = t.h.get(1, 64).unwrap();
        let mut wanted = first;
        wanted.extend(second);
        assert_eq!((all, t.next()), (wanted, None));
        // A size that is not one of those that it can join: it goes there from now on.
        t.h.send(Way::In, 1, 0, 10);
        assert_eq!((t.next().unwrap().0, t.next().unwrap().0), (kind::STOP_BULK, kind::BULK));
    }
}

#[test]
fn what_goes_by_the_clock() {
    let mut t = There::new(&[], ALL);
    t.plug(1, 1, [1, 2, 0], &[(0x81, sort::ISO, 1, 192), (2, sort::ISO, 1, 192)]);
    assert_eq!(t.h.get_timed(1, 192).unwrap(), []);
    assert_eq!(t.next().unwrap(), (kind::START_ISO, 0, vec![0x81, 10, 6]));
    for n in 0..60 {
        assert_eq!(t.h.get_timed(1, 192).unwrap(), []);
        t.says(kind::ISO, n, &[0x81, 0, 1, 0, n as u8]);
    }
    for n in 0..60 {
        assert_eq!(t.h.get_timed(1, 192).unwrap(), [n]);
    }
    assert_eq!(t.h.get_timed(1, 192).unwrap(), []);
    assert_eq!(t.h.put_timed(2, &[6; 4]), Status::Good);
    assert_eq!(t.next().unwrap(), (kind::START_ISO, 0, vec![2, 10, 12]));
    assert_eq!(t.next().unwrap(), (kind::ISO, 0, vec![2, 0, 4, 0, 6, 6, 6, 6]));
    // And one that does not is not taken for one that does.
    assert_eq!(t.h.get(1, 192), Err(Status::Nothing));
}

#[test]
fn it_comes_and_goes() {
    let mut t = stick(ALL);
    // Its port is reset with something under way: it is taken back there too.
    let n = t.h.send(Way::In, 1, 0, 512);
    let (_, id, _) = t.next().unwrap();
    let reset = t.h.port_reset();
    assert!(t.h.over(n).is_some() && t.h.over(reset).is_some());
    assert_eq!((t.next().unwrap(), t.next().unwrap().0), ((kind::CANCEL, id, vec![]), kind::RESET));
    let n = t.h.send(Way::In, 1, 0, 512);
    t.next().unwrap();
    t.says(kind::GOES, 0, &[]);
    assert!(!t.h.is_plugged() && t.h.over(n).is_none());
    assert_eq!(t.next().unwrap().0, kind::GONE);
    // Another one is seen a little later, so that the guest sees that the first one went.
    t.plug(2, 1, [8, 6, 80], &[]);
    assert!(!t.h.is_plugged());
    t.h.step(200_000_000);
    assert!(t.h.is_plugged());
    // The connection closes.
    let token = t.hears.take().unwrap();
    t.h.tells(token, Answer::Failed);
    t.serve();
    assert!(!t.h.is_plugged() && t.looks.is_some() && t.hears.is_none());
}

#[test]
fn only_what_the_filter_says() {
    let mut t = There::new(&[("filter", "8:-1:-1:-1:0|-1:-1:-1:-1:1")], ALL);
    assert_eq!(t.next().unwrap(), (kind::FILTER, 0, b"0x08,-1,-1,-1,0|-1,-1,-1,-1,1\0".to_vec()));
    t.plug(2, 1, [8, 6, 80], &[]);
    assert_eq!((t.h.is_plugged(), t.next().unwrap().0), (false, kind::REFUSED));
    t.plug(2, 1, [3, 1, 1], &[]);
    assert!(t.h.is_plugged());
    // It becomes something else later.
    let mut b = vec![0; 132];
    (b[0], b[36]) = (1, 8);
    t.says(kind::FACES, 0, &b);
    assert_eq!((t.h.is_plugged(), t.next().unwrap().0), (false, kind::REFUSED));
    // One that does not say its version cannot be judged.
    let mut t = There::new(&[("filter", "-1:-1:-1:-1:1")], 0);
    t.plug(2, 1, [3, 1, 1], &[]);
    assert!(!t.h.is_plugged());
    assert!(Far::setup(&Options(vec![("filter".into(), "1:2".into())])).is_err());
}

/// Rule 13 of docs/engine-specs/must-not.md, and what the wire says that is dropped: the good one that comes after is heard.
#[test]
fn what_does_not_belong_is_passed_over() {
    let mut t = stick(ALL);
    let of_end = |end| [&[end, 0, 1, 0][..], &[1]].concat();
    for (what, b) in [
        (77, vec![1; 5000]),
        (kind::HELLO, vec![0; 68]),
        (kind::RESET, vec![]),
        (kind::CONFIG, vec![1]),
        (kind::CONFIG, vec![0; 3]),
        (kind::FACES, [&33u32.to_le_bytes()[..], &[0; 128]].concat()),
        (kind::ISO, of_end(0x83)),
        (kind::INTERRUPT, of_end(0x7f)),
        (kind::AHEAD, [&[0; 8][..], &[2, 0, 1, 1]].concat()),
        (kind::ISO_STATUS, vec![4, 0xff]),
        (kind::BULK_STATUS, vec![0, 0, 0, 0, 0xff, 4]),
    ] {
        t.says(what, 9, &b);
    }
    // One of many bytes takes no room.
    let mut head = t.bytes(kind::BULK, 9, &[]);
    head[4..8].copy_from_slice(&0x0800_0000u32.to_le_bytes());
    t.raw(&head);
    for _ in 0..0x80 {
        t.raw(&vec![0; 1 << 20]);
    }
    assert!(t.h.is_plugged() && t.next().is_none());
    t.says(kind::GOES, 0, &[]);
    assert!(!t.h.is_plugged());
    // An end that there cannot be, and one that speaks before its first word.
    let mut t = stick(ALL);
    t.ends(&[(0x81, 9, 0, 0)]);
    assert!(!t.h.is_plugged());
}
