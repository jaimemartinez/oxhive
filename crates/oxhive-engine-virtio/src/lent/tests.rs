// Spec: docs/engine-specs/vhost-user-front.md
//! The other process is here the test: it reads what it was lent, and says how far it got.
use super::*;
use crate::pci::VirtioPci;
use crate::testing::{Busy, Drive, Guest, WAYS, Way, made, made_pci};
use crate::Mmio;
use oxhive_engine_base::{Reset, Token, trial};
use oxhive_engine_pci::Pci;

/// All that another process may offer.
const ALL: u64 = OF_BLK | SHARED | 1 << 30 | 1 << 26;

fn disk() -> Setup {
    let mut config = vec![0; 60];
    config[0] = 100;
    config[BLK_CACHE] = 1;
    Setup { queues: 2, places: 16, offers: ALL, config, ..Setup::default() }
}
fn lines() -> Setup {
    Setup { queues: 2, places: 64, offers: ALL | 1, config: vec![8, 0, 0, 0, 0, 0, 0, 0], ..Setup::default() }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<VirtioPci<Lent<BLK>, 1>>>(&made_pci(Way::OldPci, disk()));
    trial::laws::<Pci<VirtioPci<Lent<GPIO>, 0>>>(&made_pci(Way::NewPci, lines()));
    for way in [Way::Old, Way::New, Way::Packed] {
        trial::laws::<Mmio<Lent<BLK>>>(&made::<Lent<BLK>>(way, disk()));
        trial::laws::<Busy<Lent<BLK>>>(&(way, disk()));
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Lent<BLK>>>(&made::<Lent<BLK>>(Way::New, disk()), &[include_str!("../vhost_blk/states/1.hex")]);
}

fn of<const KIND: u8>(text: &str) -> Result<Setup, String> {
    let all = text.split(';').filter_map(|o| o.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
    Lent::<KIND>::setup(&Options(all)).map_err(|e| e.0.into_owned())
}
#[test]
fn what_it_is_made_with() {
    for (text, why) in [
        ("num-queues=0", "invalid number of IO queues"),
        ("queue-size=0", "queue size must be non-zero"),
        ("queue-size=2048", "queue size must not exceed 1024"),
        ("backend-config=0", "backend-config: that is not a configuration"),
        ("backend-config=+1", "backend-config: that is not a configuration"),
    ] {
        assert_eq!(of::<BLK>(text).unwrap_err(), why);
    }
    for (text, why) in [
        ("queue-size=64", "missing tag property"),
        ("tag=", "tag property cannot be empty"),
        ("tag=1234567890123456789012345678901234567", "tag property must be 36 bytes or less"),
        ("tag=a;num-request-queues=0", "num-request-queues property must be larger than 0"),
        ("tag=a;queue-size=3", "queue-size property must be a power of 2"),
        ("tag=a;queue-size=2048", "queue-size property must be 1024 or smaller"),
    ] {
        assert_eq!(of::<FS>(text).unwrap_err(), why);
    }
    let s = of::<BLK>("num-queues=3;queue-size=64;discard=off;backend-features=0x2200;backend-config=01ff").unwrap();
    assert_eq!((s.queues, s.places, s.config.as_slice()), (3, 64, &[1, 0xff][..]));
    assert_eq!(Lent::<BLK>::new(s).unwrap().offers(true), 0x200);
}

struct Pair(Guest);
impl Pair {
    fn new<const KIND: u8>(way: Way, setup: Setup) -> Pair {
        Pair(Guest::new::<Lent<KIND>>(way, setup, Drive { slow: true, ..Drive::default() }))
    }
    /// What waits: how many queues each one has.
    fn asked(&self) -> Vec<usize> {
        self.0.end.drive.lock().unwrap().waiting.iter().map(|(_, what)| if let Request::Lend { queues, .. } = what { queues.len() } else { 99 }).collect()
    }
    fn lent(&self) -> (u64, Vec<Shared>) {
        let d = self.0.end.drive.lock().unwrap();
        let Some((_, Request::Lend { features, queues })) = d.waiting.front() else { panic!("nothing is lent") };
        (*features, queues.to_vec())
    }
    fn answers(&mut self, answer: Answer) {
        let (token, _): (Token, _) = self.0.end.drive.lock().unwrap().waiting.pop_front().unwrap();
        self.0.tell(token, answer);
    }
    /// The next places, that are of the same queues further on.
    fn places(&mut self, all: &[u32]) {
        self.answers(Answer::Places(all.into()));
    }
}

#[test]
fn its_queues_go_and_come_back() {
    for way in WAYS {
        let mut p = Pair::new::<BLK>(way, disk());
        assert!(p.asked().is_empty(), "{way:?}");
        let agreed = p.0.start(0);
        assert!(!agreed.has(1 << 30) && !agreed.has(features::QUEUE_RESET) && agreed.has(CACHE), "{way:?}: what is of the two processes is not of the guest");
        // Those of the old interface are lent one after another, as the guest gives them.
        while p.asked() != [2] {
            let n = p.lent().1.len();
            assert_eq!(p.asked(), [n, 0], "{way:?}: it wants them back to lend one more");
            let same: Vec<u32> = p.lent().1.iter().map(|q| q.next).collect();
            p.places(&same);
            p.answers(Answer::Done);
        }
        let (features, all) = p.lent();
        let first = if way.packed() { 0x8000_8000 } else { 0 };
        assert_eq!(features, agreed.0);
        for (n, q) in all.iter().enumerate() {
            assert_eq!((usize::from(q.number), q.size, [q.table, q.driver, q.device], q.next), (n, 16, p.0.rings(n), first), "{way:?}");
        }
        // The bell, if it comes here, and what is given back.
        p.0.told();
        p.0.ring(1);
        assert_eq!(p.0.told(), [Tell::Rang(1)], "{way:?}");
        p.0.interrupted();
        let lines = p.0.queues() as u16;
        p.0.machine.message(&p.0.slot, lines + GIVES, 1, 0);
        assert_eq!(p.0.interrupted(), 1, "{way:?}");
        p.0.machine.message(&p.0.slot, lines + GIVES, 77, 0);
        assert_eq!(p.0.interrupted(), 0);

        // They come back by themselves, because the machine stops, and are lent again from there.
        let further = if way.packed() { [0x8003_8003, 0x0002_0002] } else { [3, 0xffff] };
        p.places(&further);
        assert_eq!((p.asked(), p.lent().1.iter().map(|q| q.next).collect::<Vec<_>>()), (vec![2], further.to_vec()), "{way:?}");
        // Another engine lends them as they were.
        let before = p.lent();
        let mut p = Pair(p.0.moved::<Lent<BLK>>(disk()));
        assert_eq!((p.asked(), p.lent()), (vec![2], before), "{way:?}");

        // The guest begins again: it is told so when nobody writes any more.
        p.0.write(0x70, 0);
        assert_eq!((p.asked(), p.0.read(0x70)), (vec![2, 0], 0x40), "{way:?}");
        p.0.ring(0);
        p.places(&further);
        assert_eq!(p.0.read(0x70), 0x40, "{way:?}");
        p.answers(Answer::Done);
        assert_eq!((p.asked(), p.0.read(0x70)), (vec![], 0), "{way:?}");
        p.0.start(0);
        assert_eq!(p.lent().1[0].next, first, "{way:?}: from the beginning");
        // With the whole machine, whoever does it has seen to it.
        p.0.machine.reset(&p.0.slot, Reset::Machine);
        assert!(p.asked().is_empty());
    }
}

#[test]
fn what_the_other_one_says_is_not_believed() {
    for way in WAYS.into_iter().filter(|w| !w.old()) {
        let bad = if way.packed() { vec![vec![0x8010_8010, 0x8000_8000], vec![0x8001_8000, 0x8000_8000]] } else { vec![vec![1 << 16, 0]] };
        for places in bad.into_iter().map(|p| Answer::Places(p.into())).chain([Answer::Places([0].into()), Answer::Failed, Answer::Done, Answer::Unknown]) {
            let mut p = Pair::new::<BLK>(way, disk());
            p.0.start(0);
            p.answers(places.clone());
            assert_eq!((p.0.read(0x70), p.asked()), (0x4f, vec![]), "{way:?} {places:?}: it asks to begin again");
            p.0.start(0);
            assert_eq!(p.asked(), [2], "{way:?}: and then it goes on");
        }
        // One that does not give them back when it is asked to: it may still write, so the guest never hears that it has finished.
        let mut p = Pair::new::<BLK>(way, disk());
        p.0.start(0);
        p.0.write(0x70, 0);
        p.answers(Answer::Failed);
        p.answers(Answer::Failed);
        assert_eq!(p.0.read(0x70), 0x40, "{way:?}");
        p.0.start(0);
        assert!(p.asked().is_empty(), "{way:?}");
        p.0.machine.reset(&p.0.slot, Reset::Machine);
        p.0.place();
        p.0.start(0);
        assert_eq!(p.asked(), [2], "{way:?}");
    }
}

#[test]
fn its_configuration_is_of_both() {
    for way in WAYS {
        let mut p = Pair::new::<BLK>(way, disk());
        assert_eq!((p.0.config(0, 2), p.0.config(32, 4)), (vec![100, 0], vec![1, 0, 2, 0]), "{way:?}");
        p.0.start(0);
        let lines = p.0.queues() as u16;
        let before = p.asked().len();
        p.0.set_config(32, &[0]);
        p.0.set_config(0, &[7]);
        assert_eq!((p.0.config(0, 1), p.0.config(32, 1), p.asked().len()), (vec![100], vec![0], before + 1), "{way:?}");
        let last = p.0.end.drive.lock().unwrap().waiting.pop_back().unwrap();
        assert_eq!(last.1, Request::Write { at: 32, bytes: [0].into() });
        p.0.tell(last.0, Answer::Done);
        p.0.interrupted();
        p.0.machine.message(&p.0.slot, lines + CHANGES, 0, 200);
        assert_eq!(p.0.interrupted(), 0);
        p.0.machine.message(&p.0.slot, lines + CHANGED, 0, 0);
        assert_eq!((p.0.interrupted(), p.0.config(0, 1)), (2, vec![200]), "{way:?}");
        // Beyond its end there is nothing.
        p.0.machine.message(&p.0.slot, lines + CHANGES, 58, u64::MAX);
        p.0.machine.message(&p.0.slot, lines + CHANGES, u64::MAX, u64::MAX);
        assert_eq!(p.0.config(58, 2), [0xff, 0xff]);
    }
    let mut p = Pair::new::<FS>(Way::NewPci, of::<FS>("tag=home;num-request-queues=2").unwrap());
    assert_eq!((p.0.config(0, 6), p.0.config(36, 4)), (b"home\0\0".to_vec(), vec![2, 0, 0, 0]));
}

#[test]
fn without_the_bus_nobody_has_them() {
    let mut p = Pair::new::<BLK>(Way::NewPci, disk());
    p.0.start(0);
    p.0.set_seen(4, 3);
    assert_eq!(p.asked(), [2, 0]);
    p.places(&[5, 6]);
    p.answers(Answer::Done);
    assert!(p.asked().is_empty());
    p.0.set_seen(4, 7);
    assert_eq!(p.lent().1.iter().map(|q| q.next).collect::<Vec<_>>(), [5, 6]);
    // They were not yet back when it is given again.
    p.0.set_seen(4, 3);
    p.0.set_seen(4, 7);
    assert_eq!(p.asked(), [2, 0]);
    p.places(&[7, 8]);
    p.answers(Answer::Done);
    assert_eq!((p.asked(), p.lent().1[1].next), (vec![2], 8));
}
