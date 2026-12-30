// Spec: docs/engine-specs/virtio-9p.md
use super::*;
use crate::pci::VirtioPci;
use crate::testing::{Busy, Drive, Guest, MMIO, WAYS, Way, made, made_pci};
use oxhive_engine_base::{Reset, trial};
use oxhive_engine_pci::Pci;
use oxhive_engine_share::{end, server::Limits, synth::Synth};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ROOM: u32 = 4096;

fn setup() -> Setup {
    Setup { tag: "folder".into() }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<VirtioPci<Share, 1>>>(&made_pci(Way::NewPci, setup()));
    for way in MMIO {
        trial::laws::<Mmio<Share>>(&made::<Share>(way, setup()));
        trial::laws::<Busy<Share>>(&(way, setup()));
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Share>>(&made::<Share>(Way::New, setup()), &[include_str!("states/1.hex")]);
}

/// The head of a message and what comes after it.
fn message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut all = (body.len() as u32 + 7).to_le_bytes().to_vec();
    all.extend([kind, 5, 0]);
    all.extend(body);
    all
}
/// Puts it in two pieces, the first one in the middle of the head, and the room for its answer in two too.
fn send(g: &mut Guest, message: &[u8]) -> (u16, u64) {
    let (from, to) = (g.room(message.len()), g.room(ROOM as usize));
    g.memory.write(from, message).unwrap();
    let place = g.put(0, &[(from, 3, false), (from + 3, message.len() as u32 - 3, false), (to, 2, true), (to + 2, ROOM - 2, true)], false);
    g.ring(0);
    (place, to)
}
fn is_broken(g: &mut Guest) -> bool {
    g.read(0x70) & 0x40 != 0
}

#[test]
fn it_has_a_name_that_fits() {
    let named = |tag: &str| Share::setup(&Options(vec![("mount_tag".into(), tag.into())])).map_err(|e| e.0.into_owned());
    assert_eq!(named(&"x".repeat(31)).unwrap().tag.len(), 31);
    assert_eq!(named(&"x".repeat(32)).unwrap_err(), format!("mount tag '{}' (32 bytes) is longer than maximum (31 bytes)", "x".repeat(32)));
    for way in WAYS {
        let mut g = Guest::new::<Share>(way, setup(), Drive::default());
        assert_eq!(g.config(0, 8), *b"\x06\0folder", "{way:?}");
        assert!(g.offers() & 1 == 1 && g.queues() == 0);
    }
}

#[test]
fn a_message_goes_whole_and_its_answer_comes_back() {
    for way in WAYS {
        let mut g = Guest::new::<Share>(way, setup(), Drive { slow: true, ..Drive::default() });
        g.start(0);
        let (first, _) = send(&mut g, &message(100, b"one"));
        let (second, _) = send(&mut g, &message(100, b"another"));
        let asked: Vec<_> = g.end.drive.lock().unwrap().waiting.drain(..).collect();
        let lens: Vec<_> = asked.iter().map(|(_, r)| if let Request::Serve { from, to } = r { (from.len_all(), to.len_all()) } else { panic!("{r:?}") }).collect();
        assert_eq!(lens, [(10, ROOM.into()), (14, ROOM.into())], "{way:?}");
        assert!(g.back(0).is_empty());
        // In any order, and one that was cancelled comes back empty.
        g.tell(asked[1].0, Answer::Filled(9));
        g.tell(asked[0].0, Answer::Filled(0));
        assert_eq!(g.back(0), [(second, 9), (first, 0)], "{way:?}");
        assert!(!is_broken(&mut g));
    }
}

#[test]
fn what_cannot_be_a_message_stops_only_this_one() {
    for way in WAYS {
        for (from, to) in [(6, ROOM), (0, ROOM), (32, 6), (32, 0)] {
            let mut g = Guest::new::<Share>(way, setup(), Drive { slow: true, ..Drive::default() });
            g.start(0);
            let at = g.room(8192);
            let pieces: Vec<_> = [(at, from, false), (at + 4096, to, true)].into_iter().filter(|p| p.1 > 0).collect();
            g.put(0, &pieces, false);
            g.ring(0);
            assert!(g.waiting() == 0 && (way.old() || is_broken(&mut g)), "{way:?}: {from} and {to}");
            g.write(0x70, 0);
            g.start(0);
            send(&mut g, &message(100, b"one"));
            assert_eq!(g.waiting(), 1, "{way:?}: it begins again");
            // More than there was room for, or not understood.
            let (token, _) = g.end.drive.lock().unwrap().waiting.pop_front().unwrap();
            g.tell(token, if from == 0 { Answer::Failed } else { Answer::Filled(ROOM + 1) });
            assert!(g.back(0).is_empty() && (way.old() || is_broken(&mut g)), "{way:?}");
        }
    }
}

/// With the server of a share behind it, and its threads.
struct Whole {
    g: Guest,
    share: end::Share,
}
impl Whole {
    fn new(way: Way) -> Whole {
        let g = Guest::new::<Share>(way, setup(), Drive::default());
        let share = end::Share::new(Arc::new(Synth::new(Arc::default(), true)), Limits::default(), Arc::default(), Arc::new(|_| ())).unwrap();
        share.join(&g.machine, &g.slot);
        g.machine.reset(&g.slot, Reset::On);
        let mut w = Whole { g, share };
        w.g.place();
        w.g.start(0);
        w
    }
    /// The kind of its answer.
    fn does(&mut self, kind: u8, body: &[u8]) -> u8 {
        let (place, to) = send(&mut self.g, &message(kind, body));
        let begun = Instant::now();
        let back = loop {
            let back = self.g.back(0);
            if !back.is_empty() {
                break back;
            }
            assert!(begun.elapsed() < Duration::from_secs(20), "there is no answer");
            std::thread::sleep(Duration::from_millis(1));
        };
        let mut head = [0; 7];
        self.g.memory.read(to, &mut head).unwrap();
        assert_eq!(back, [(place, u32::from_le_bytes([head[0], head[1], head[2], head[3]]))]);
        assert_eq!(head[5..], [5, 0]);
        head[4]
    }
    fn begin(&mut self) -> u8 {
        assert_eq!(self.does(100, b"\x00\x10\x00\x00\x08\x009P2000.L"), 101);
        // The number 1, of nobody, with two names that are empty and no user.
        self.does(104, &[1, 0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0, 255, 255, 255, 255])
    }
}

#[test]
fn a_guest_that_begins_again_has_nothing_of_before() {
    for way in WAYS {
        let mut w = Whole::new(way);
        let stays = |w: &Whole| w.g.machine.stays().into_iter().map(|s| s.1.into_owned()).collect::<Vec<_>>();
        assert!(stays(&w).is_empty(), "{way:?}");
        assert_eq!(w.begin(), 105, "{way:?}");
        assert!(w.share.is_used());
        assert_eq!(stays(&w), ["the guest has the folder 'folder' of the host mounted, and it has to unmount it first"], "{way:?}");
        // It lets go of it.
        assert_eq!(w.does(120, &[1, 0, 0, 0]), 121);
        assert!(!w.share.is_used() && stays(&w).is_empty(), "{way:?}");
        assert_eq!(w.begin(), 105, "{way:?}");
        // The driver begins again: the same number is free.
        w.g.write(0x70, 0);
        assert!(!w.share.is_used() && stays(&w).is_empty(), "{way:?}");
        w.g.start(0);
        assert_eq!(w.does(120, &[1, 0, 0, 0]), 7, "{way:?}: it is of nobody now");
        assert_eq!(w.begin(), 105, "{way:?}");
        assert!(w.share.is_used());
    }
}
