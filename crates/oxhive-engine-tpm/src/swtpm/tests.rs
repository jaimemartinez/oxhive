// Own
//! With a program of ours at the other end, that answers well or badly. `tests/swtpm.rs` has the real one.
use super::*;
use crate::work::Worker;
use oxhive_engine_base::{Answer, Ask, Back, Device, Machine, Made, Memory, Options, Outside, Request, Reset, Setup, Shape, Space, Tell, Token, Tpm};
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};
use std::io::IoSliceMut;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// What the other end does besides answering well.
#[derive(Clone, Default)]
struct Odd {
    can: Option<u32>,
    /// What it answers to one order of control, instead.
    instead: Option<(u32, Vec<u8>)>,
    /// And to an order for the TPM. Nothing in it is no answer until it is cancelled.
    answer: Option<Vec<u8>>,
}

/// Which orders of control came, with what was in them.
type Heard = Arc<Mutex<Vec<(u32, Vec<u8>)>>>;

fn words_of(all: &[u32]) -> Vec<u8> {
    all.iter().flat_map(|n| n.to_be_bytes()).collect()
}

fn tpm(odd: Odd) -> (UnixStream, Heard) {
    let (ours, its) = UnixStream::pair().unwrap();
    let heard = Heard::default();
    let its_heard = heard.clone();
    std::thread::spawn(move || serve(its, &odd, &its_heard));
    (ours, heard)
}
fn serve(mut control: UnixStream, odd: &Odd, heard: &Heard) {
    let mut held: Vec<Vec<u8>> = vec![vec![1; 5000], vec![2; 700], vec![]];
    let mut late: Option<UnixStream> = None;
    loop {
        let mut bytes = [0; 4096];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut beside = RecvAncillaryBuffer::new(&mut space);
        let got = match rustix::net::recvmsg(&control, &mut [IoSliceMut::new(&mut bytes)], &mut beside, RecvFlags::empty()) {
            Ok(m) if m.bytes >= 4 => m.bytes,
            _ => return,
        };
        let order = u32::from_be_bytes(bytes[..4].try_into().unwrap());
        let rest = bytes[4..got].to_vec();
        heard.lock().unwrap().push((order, rest.clone()));
        for b in beside.drain() {
            if let RecvAncillaryMessage::ScmRights(fds) = b {
                for fd in fds {
                    let mut data = UnixStream::from(fd);
                    late = Some(data.try_clone().unwrap());
                    let answer = odd.answer.clone();
                    std::thread::spawn(move || {
                        while let Ok(Some(order)) = read_answer(&mut data, 4096) {
                            let first = order.as_slice()[8..10] == [1, 0x81];
                            match &answer {
                                Some(a) if !first && a.is_empty() => {}
                                Some(a) if !first => data.write_all(a).unwrap(),
                                _ => data.write_all(&[0x80, 1, 0, 0, 0, 10, 0, 0, 1, 1]).unwrap(),
                            }
                        }
                    });
                }
            }
        }
        if let Some((o, answer)) = &odd.instead
            && *o == order
        {
            control.write_all(answer).unwrap();
            continue;
        }
        let answer = match order {
            order::CAN => words_of(&[0, odd.can.unwrap_or(0x1_ffff)]),
            order::MEASURED => vec![0, 0, 0, 0, 1, 0, 0, 0],
            order::ROOM => [vec![0; 4], rest, words_of(&[1024, 4096])].concat(),
            order::CANCEL => {
                late.as_mut().unwrap().write_all(&[0x80, 1, 0, 0, 0, 10, 0, 0, 9, 9]).unwrap();
                vec![0; 4]
            }
            order::TAKE => {
                let all = &held[rest[7] as usize - 1];
                let from = &all[u32::from_be_bytes(rest[8..12].try_into().unwrap()) as usize..];
                // In pieces.
                let now = &from[..from.len().min(3000)];
                [words_of(&[0, 2, from.len() as u32, now.len() as u32]), now.to_vec()].concat()
            }
            order::PUT => {
                let len = u32::from_be_bytes(rest[8..12].try_into().unwrap()) as usize;
                let mut all = rest[12..].to_vec();
                let have = all.len();
                all.resize(len, 0);
                control.read_exact(&mut all[have..]).unwrap();
                held[rest[7] as usize - 1] = all;
                vec![0; 4]
            }
            _ => vec![0; 4],
        };
        control.write_all(&answer).unwrap();
    }
}

oxhive_engine_base::state! { struct AsksState: "asks", version 1 { next: Ask } }
/// Asks what a test wants, and tells it the answer.
struct Asks(AsksState, Arc<Mutex<Vec<Tpm>>>, Sender<Answer>);
impl Device for Asks {
    const NAME: &'static str = "asks";
    type Setup = (Arc<Mutex<Vec<Tpm>>>, Sender<Answer>);
    type State = AsksState;
    fn setup(_: &Options) -> Result<Self::Setup, oxhive_engine_base::Refused> {
        unreachable!()
    }
    fn new((all, to): Self::Setup) -> Result<Self, oxhive_engine_base::Refused> {
        Ok(Asks(AsksState { next: Ask(1) }, all, to))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![oxhive_engine_base::Area::new("all", 4)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut AsksState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut oxhive_engine_base::Cx) {}
    fn reset(&mut self, _: Reset, _: &mut oxhive_engine_base::Cx) {}
    /// A read hurries the last one.
    fn read(&mut self, _: oxhive_engine_base::Place, _: oxhive_engine_base::Size, cx: &mut oxhive_engine_base::Cx) -> u64 {
        cx.tell(Tell::Hurry(Ask(self.0.next.0 - 1)));
        0
    }
    fn write(&mut self, _: oxhive_engine_base::Place, _: oxhive_engine_base::Size, _: u64, cx: &mut oxhive_engine_base::Cx) {
        let all = std::mem::take(&mut *self.1.lock().unwrap());
        for what in all {
            cx.ask(self.0.next.take(), Request::Tpm(what));
        }
    }
    fn answered(&mut self, _: Ask, answer: &Answer, _: &mut oxhive_engine_base::Cx) {
        let _ = self.2.send(answer.clone());
    }
}

struct Side {
    machine: Arc<Machine>,
    worker: Worker,
    all: Arc<Mutex<Vec<Tpm>>>,
    said: Receiver<Answer>,
}
impl Side {
    fn new(worker: Worker) -> Side {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
        let (all, (to, said)) = (Arc::new(Mutex::new(Vec::new())), channel());
        let slot = machine.add("asks", Made::of::<Asks>((all.clone(), to)).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.set_outside(&slot, |back: Back| worker.outside(back));
        Side { machine, worker, all, said }
    }
    fn ask(&self, what: Tpm) {
        self.all.lock().unwrap().push(what);
        self.machine.door().write(Space::MEMORY, 0, &[0; 4]);
    }
    fn hurry(&self) {
        self.machine.door().read(Space::MEMORY, 0, &mut [0; 4]);
    }
    fn hear(&self) -> Answer {
        self.said.recv_timeout(Duration::from_secs(20)).unwrap()
    }
}
fn side(odd: Odd) -> (Side, Heard) {
    let (control, heard) = tpm(odd);
    (Side::new(crate::emulator(control, None, false).unwrap().0), heard)
}
fn order(place: u8) -> Tpm {
    Tpm::Order { place, most: 4096, bytes: Secret::of(&[0x80, 1, 0, 0, 0, 12, 0, 0, 1, 0x44, 0, 0]) }
}
const GOOD: [u8; 10] = [0x80, 1, 0, 0, 0, 10, 0, 0, 1, 1];

#[test]
fn it_begins_and_takes_orders() {
    let (s, heard) = side(Odd::default());
    s.ask(Tpm::Begin { most: 3968 });
    assert_eq!(s.hear(), Answer::Began { measured: true });
    for place in [0, 0, 3] {
        s.ask(order(place));
        assert_eq!(s.hear(), Answer::Secret(Secret::of(&GOOD)));
    }
    s.ask(Tpm::NotMeasured { place: 3 });
    assert_eq!(s.hear(), Answer::Done);
    drop(s);
    let heard: Vec<_> = heard.lock().unwrap().iter().map(|(o, _)| *o).collect();
    use super::order as o;
    assert_eq!(heard, [o::CAN, o::DATA, o::STOP, o::ROOM, o::INIT, o::MEASURED, o::PLACE, o::PLACE, o::NOT_MEASURED, o::SHUTDOWN]);
}

#[test]
fn an_order_that_nobody_wants_ends_sooner() {
    let (s, _) = side(Odd { answer: Some(vec![]), ..Odd::default() });
    s.ask(Tpm::Begin { most: 4096 });
    s.hear();
    for _ in 0..3 {
        s.ask(order(0));
        assert!(s.said.recv_timeout(Duration::from_millis(100)).is_err());
        s.hurry();
        s.hurry();
        assert_eq!(s.hear(), Answer::Secret(Secret::of(&[0x80, 1, 0, 0, 0, 10, 0, 0, 9, 9])));
        // What it still owes is read before the next one.
        s.ask(Tpm::NotMeasured { place: 0 });
        assert_eq!(s.hear(), Answer::Done);
    }
}

/// Rule 12, and 8: what is wrong is an answer that failed, and never a wait without an end.
#[test]
fn answers_that_make_no_sense() {
    let of = |len: u32| [&[0x80, 1][..], &len.to_be_bytes(), &[0; 4]].concat();
    for answer in [of(0), of(9), of(4097), of(u32::MAX)] {
        let (s, _) = side(Odd { answer: Some(answer), ..Odd::default() });
        s.ask(Tpm::Begin { most: 4096 });
        s.hear();
        for _ in 0..2 {
            s.ask(order(0));
            assert_eq!(s.hear(), Answer::Failed);
        }
        s.ask(Tpm::Begin { most: 4096 });
        assert_eq!(s.hear(), Answer::Failed);
        assert!(s.worker.take().is_err());
    }
    for (o, answer) in [(super::order::INIT, words_of(&[9])), (super::order::ROOM, words_of(&[1])), (super::order::MEASURED, words_of(&[3]))] {
        let (s, _) = side(Odd { instead: Some((o, answer)), ..Odd::default() });
        s.ask(Tpm::Begin { most: 4096 });
        assert_eq!(s.hear(), Answer::Failed);
    }
    for (flag, left, len) in [(0, 10, 11), (0, 10, 0), (0, u32::MAX, u32::MAX), (0, 0, 1), (0, 2 << 20, 1)] {
        let (s, _) = side(Odd { instead: Some((super::order::TAKE, words_of(&[0, flag, left, len, 0, 0, 0]))), ..Odd::default() });
        assert!(s.worker.take().is_err());
    }
    let err = |odd| crate::emulator(tpm(odd).0, None, false).err().unwrap();
    assert!(err(Odd { can: Some(3), ..Odd::default() }).contains("minimum set of required capabilities"));
    assert!(err(Odd { can: Some(0x1_ffff & !can::NOT_MEASURED), ..Odd::default() }).contains("minimum set"));
    let (ours, its) = UnixStream::pair().unwrap();
    drop(its);
    assert!(crate::emulator(ours, None, false).err().unwrap().contains("not emulating TPM device"));
}

#[test]
fn what_it_holds_goes_to_another_one() {
    let (a, heard) = side(Odd::default());
    a.ask(Tpm::Begin { most: 3968 });
    a.hear();
    let state = a.worker.take().unwrap();
    assert_eq!(state.len(), 1 + 3 * 8 + 5700);
    a.worker.goes_on().unwrap();
    assert_eq!(heard.lock().unwrap().last().unwrap(), &(super::order::LOCK, words_of(&[300])));

    let (control, heard) = tpm(Odd::default());
    let b = Side::new(crate::emulator(control, None, true).unwrap().0);
    b.ask(Tpm::Begin { most: 3968 });
    b.hear();
    // It has not been started, nor touched its files.
    assert!(!heard.lock().unwrap().iter().any(|(o, _)| *o == super::order::INIT));
    b.ask(order(0));
    assert_eq!(b.hear(), Answer::Failed);
    for wrong in [&state.as_slice()[..100], &[], &[2; 25], &[state.as_slice(), &[0]].concat()] {
        assert!(b.worker.put(wrong).is_err());
    }
    b.worker.put(state.as_slice()).unwrap();
    assert!(heard.lock().unwrap().contains(&(super::order::INIT, words_of(&[1]))));
    b.ask(order(0));
    assert_eq!(b.hear(), Answer::Secret(Secret::of(&GOOD)));
    assert!(b.worker.take().unwrap() == state);
}

#[test]
fn one_that_ends_and_comes_again() {
    let (control, _) = tpm(Odd::default());
    let kept = control.try_clone().unwrap();
    let again: Again = Box::new(|| Ok(tpm(Odd::default()).0));
    let s = Side::new(crate::emulator(control, Some(again), false).unwrap().0);
    s.ask(Tpm::Begin { most: 4096 });
    s.hear();
    kept.shutdown(std::net::Shutdown::Both).unwrap();
    s.ask(order(1));
    assert_eq!(s.hear(), Answer::Failed);
    s.ask(Tpm::Begin { most: 4096 });
    assert_eq!(s.hear(), Answer::Began { measured: true });
    s.ask(order(1));
    assert_eq!(s.hear(), Answer::Secret(Secret::of(&GOOD)));
}

/// Rule 13, and 3: a guest that restarts without rest while nobody answers.
#[test]
fn what_is_forgotten_does_not_wait_in_the_row() {
    let (s, _) = side(Odd { answer: Some(vec![]), ..Odd::default() });
    let mut end = s.worker.outside(back(&s));
    let token = |n| Token { epoch: 0, ask: Ask(n) };
    end.ask(token(0), Request::Tpm(order(0)));
    let began = Instant::now();
    for n in 1..100_000 {
        end.ask(token(n), Request::Tpm(Tpm::Begin { most: 4096 }));
        end.forget(token(n));
    }
    assert!(s.worker.waiting() < 3);
    end.forget(token(0));
    // The one that ran was hurried, and nothing else is in the way.
    s.worker.goes_on().unwrap();
    assert!(began.elapsed() < Duration::from_secs(20));
}
fn back(s: &Side) -> Back {
    let slot = s.machine.slot("asks").unwrap();
    let mut out = None;
    struct Nobody;
    impl Outside for Nobody {
        fn ask(&mut self, _: Token, _: Request) -> Option<Answer> {
            None
        }
    }
    s.machine.set_outside(&slot, |b| {
        out = Some(b);
        Box::new(Nobody)
    });
    out.unwrap()
}

#[test]
fn a_state_is_written_and_read() {
    // The laws look at the devices; this is what goes beside them.
    let all = [&[FORM][..], &words_of(&[0, 1]), &[7], &words_of(&[2, 0]), &words_of(&[0, 2]), &[8, 9]].concat();
    assert_eq!(parts_of(&all).unwrap(), [(1, 0, &[7][..]), (2, 2, &[]), (3, 0, &[8, 9])]);
    for n in 0..all.len() {
        assert!(parts_of(&all[..n]).is_none());
    }
    assert!(parts_of(&[&[FORM][..], &words_of(&[0, u32::MAX])].concat()).is_none());
}

#[test]
fn whatever_it_answers() {
    // Good results, and then some of everything. The fuzzer looks further.
    let mut seed = 0x9e37_79b9_u32;
    for round in 0..500 {
        let mut bytes = vec![40, 0, round as u8];
        for _ in 0..200 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            bytes.extend([0, 0, 0, if seed >> 30 == 0 { (seed >> 24) as u8 & 31 } else { 0 }]);
        }
        answers(&bytes);
    }
}
