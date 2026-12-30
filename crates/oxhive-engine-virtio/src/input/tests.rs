// Own
use super::*;
use crate::Mmio;
use crate::pci::VirtioPci;
use crate::testing::{Busy, Drive, Guest, Way, made, made_pci};
use oxhive_engine_base::trial;
use oxhive_engine_pci::Pci;

/// It has only the new interface.
const NEW: [Way; 4] = [Way::New, Way::Packed, Way::NewPci, Way::PackedPci];
const STATE: &str = include_str!("../keyboard/states/1.hex");

fn laws<const KIND: u8>() {
    let setup = Setup { serial: "7\0".into(), wheel: KIND != MOUSE };
    trial::laws::<Pci<VirtioPci<Person<KIND>, 1>>>(&made_pci(Way::NewPci, setup.clone()));
    for way in [Way::New, Way::Packed] {
        trial::laws::<Mmio<Person<KIND>>>(&made::<Person<KIND>>(way, setup.clone()));
        trial::laws::<Busy<Person<KIND>>>(&(way, setup.clone()));
    }
}
#[test]
fn the_keyboard_keeps_the_laws() {
    laws::<KEYBOARD>();
}
#[test]
fn the_mouse_keeps_the_laws() {
    laws::<MOUSE>();
}
#[test]
fn the_tablet_keeps_the_laws() {
    laws::<TABLET>();
}
#[test]
fn the_touch_screen_keeps_the_laws() {
    laws::<TOUCH>();
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Person<KEYBOARD>>>(&made::<Person<KEYBOARD>>(Way::New, Setup::default()), &[STATE]);
}

fn guest<const KIND: u8>(way: Way, setup: Setup) -> Guest {
    let mut g = Guest::new::<Person<KIND>>(way, setup, Drive::default());
    assert!(g.end.drive.lock().unwrap().inputs.is_empty(), "nothing is asked before the guest works");
    g.start(0);
    g
}
/// Gives `n` buffers for events, and says where they are.
fn room(g: &mut Guest, n: usize) -> Vec<u64> {
    let all: Vec<u64> = (0..n).map(|_| g.room(8)).collect();
    for at in &all {
        g.put(0, &[(*at, 8, true)], false);
    }
    g.ring(0);
    all
}
/// What a person does, if somebody waits for it.
fn does(g: &mut Guest, with: u8, all: &[Input]) -> bool {
    let Some((token, asked)) = g.end.drive.lock().unwrap().inputs.pop() else { return false };
    assert_eq!(asked, with);
    g.tell(token, Answer::Input(all.into()));
    true
}
/// The events that came, in those buffers.
fn came(g: &mut Guest, at: &mut Vec<u64>) -> Vec<(u16, u16, i32)> {
    let n = g.back(0).iter().map(|(_, len)| assert_eq!(*len, 8)).count();
    let read = |at: u64| {
        let mut b = [0; 8];
        g.memory.read(at, &mut b).unwrap();
        (u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]]), i32::from_le_bytes([b[4], b[5], b[6], b[7]]))
    };
    at.drain(..n).map(read).collect()
}
fn key(place: u32, down: bool) -> Input {
    Input::Key { usage: 7 << 16 | place, down }
}
/// What the guest reads after choosing.
fn looks(g: &mut Guest, select: u8, under: u8) -> Vec<u8> {
    g.set_config(0, &[select]);
    g.set_config(1, &[under]);
    let head = g.config(0, 8);
    let len = usize::from(head[2]);
    assert_eq!(head, if len == 0 { vec![0; 8] } else { vec![select, under, len as u8, 0, 0, 0, 0, 0] });
    let all = g.config(8, 128);
    assert!(all[len..].iter().all(|b| *b == 0));
    all[..len].to_vec()
}

#[test]
fn what_it_says_that_it_is() {
    for way in NEW {
        let mut g = guest::<KEYBOARD>(way, Setup { serial: "abc\0".into(), ..Setup::default() });
        assert_eq!(looks(&mut g, 1, 0), b"QEMU Virtio Keyboard\0");
        assert_eq!(looks(&mut g, 2, 0), b"abc\0");
        assert_eq!(looks(&mut g, 3, 0), [6, 0, 0x27, 6, 1, 0, 1, 0]);
        let keys = looks(&mut g, 0x11, 1);
        // Escape, A, the right control, and none with the number 0.
        assert!([1, 30, 97].iter().all(|k| keys[k / 8] >> (k % 8) & 1 == 1) && keys[0] & 1 == 0);
        assert_eq!((looks(&mut g, 0x11, 0x11), looks(&mut g, 0x11, 0x14)), (vec![7], vec![3]));
        for (select, under) in [(0, 0), (1, 1), (0x10, 0), (0x11, 2), (0x11, 3), (0x12, 0), (0xff, 0xff)] {
            assert!(looks(&mut g, select, under).is_empty(), "{select} {under}");
        }
    }
    let mut g = guest::<TABLET>(Way::New, Setup::default());
    assert_eq!(looks(&mut g, 3, 0), [6, 0, 0x27, 6, 3, 0, 2, 0]);
    assert_eq!((looks(&mut g, 0x11, 3), looks(&mut g, 0x11, 2)), (vec![3], vec![0, 1]));
    assert_eq!(looks(&mut g, 0x12, 1)[..8], [0, 0, 0, 0, 0xff, 0x7f, 0, 0]);
    let mut g = guest::<MOUSE>(Way::New, Setup { wheel: false, ..Setup::default() });
    assert_eq!((looks(&mut g, 3, 0)[6], looks(&mut g, 0x11, 2)), (1, vec![3]));
    let mut g = guest::<TOUCH>(Way::New, Setup::default());
    assert_eq!((looks(&mut g, 0x10, 0), looks(&mut g, 0x12, 0x2f)[4]), (vec![2], 10));
}

#[test]
fn a_person_types_and_points() {
    for way in NEW {
        let mut g = guest::<KEYBOARD>(way, Setup::default());
        let mut at = room(&mut g, 40);
        // A is held: it is said once. One that does not exist is not said.
        assert!(does(&mut g, inputs::KEYS, &[key(4, true), key(4, true), key(0xffff, true), key(4, false), key(4, false)]));
        assert_eq!(came(&mut g, &mut at), [(1, 30, 1), (0, 0, 0), (1, 30, 0), (0, 0, 0)], "{way:?}");
        // The guest turns on the capitals.
        let light = g.room(8);
        for (value, lights) in [(1u64, 2), (0, 0)] {
            g.memory.write(light, &(0x11 | 1 << 16 | value << 32).to_le_bytes()).unwrap();
            g.told();
            g.put(1, &[(light, 8, false)], false);
            g.ring(1);
            assert_eq!((g.told(), g.back(1).len()), (vec![Tell::Lights(lights)], 1));
        }

        let mut g = guest::<MOUSE>(way, Setup::default());
        let mut at = room(&mut g, 40);
        assert!(does(&mut g, inputs::MOVES, &[Input::Move { right: -3, down: 4 }, Input::Move { right: 0, down: 1 }, Input::Move { right: 0, down: 0 }, Input::Wheel { away: -2, right: 1 }]));
        assert_eq!(came(&mut g, &mut at), [(2, 0, -3), (2, 1, 4), (0, 0, 0), (2, 1, 1), (0, 0, 0), (2, 8, -2), (0, 0, 0)]);
        assert!(does(&mut g, inputs::MOVES, &[Input::Button { button: 2, down: true }, Input::Button { button: 9, down: true }, Input::At { x: 1, y: 1 }]));
        assert_eq!(came(&mut g, &mut at), [(1, 0x112, 1), (0, 0, 0)]);

        let mut g = guest::<TABLET>(way, Setup { wheel: false, ..Setup::default() });
        let mut at = room(&mut g, 40);
        assert!(does(&mut g, inputs::PLACES, &[Input::At { x: 0xffff, y: 7 }, Input::Wheel { away: 1, right: 0 }]));
        assert_eq!(came(&mut g, &mut at), [(3, 0, 0x7fff), (3, 1, 7), (0, 0, 0), (1, 0x151, 1), (0, 0, 0), (1, 0x151, 0), (0, 0, 0)]);

        // A finger is there only while the button is down.
        let mut g = guest::<TOUCH>(way, Setup::default());
        let mut at = room(&mut g, 40);
        let button = |down| Input::Button { button: 0, down };
        assert!(does(&mut g, inputs::PLACES, &[Input::At { x: 5, y: 6 }, button(true), Input::At { x: 7, y: 8 }, button(false), Input::At { x: 9, y: 9 }]));
        let wanted = [(3, 0x2f, 0), (3, 0x39, 0), (3, 0x35, 5), (3, 0x36, 6), (1, 0x14a, 1), (0, 0, 0), (3, 0x2f, 0), (3, 0x35, 7), (3, 0x36, 8), (0, 0, 0), (3, 0x2f, 0), (3, 0x39, -1), (1, 0x14a, 0), (0, 0, 0)];
        assert_eq!(came(&mut g, &mut at), wanted);
    }
}

/// A group goes whole or waits, what waits has an end, and no key stays down.
#[test]
fn a_guest_that_does_not_read() {
    for way in NEW {
        let mut g = guest::<KEYBOARD>(way, Setup::default());
        let mut at = room(&mut g, 1);
        assert!(does(&mut g, inputs::KEYS, &[key(4, true)]));
        assert!(came(&mut g, &mut at).is_empty(), "{way:?}: there is no room for all of it");
        assert!(!does(&mut g, inputs::KEYS, &[]), "nothing more is asked meanwhile");
        at.extend(room(&mut g, 1));
        assert_eq!(came(&mut g, &mut at), [(1, 30, 1), (0, 0, 0)]);

        // All the keys at once, many times, in one answer. The 200 that end are said, and they are not one more than there is room for.
        let taps: Vec<Input> = (0..100).flat_map(|_| (4..60).flat_map(|k| [key(k, true), key(k, false)])).chain((4..60).map(|k| key(k, true))).chain((4..60).map(|k| key(k, false))).collect();
        assert!(does(&mut g, inputs::KEYS, &taps));
        assert!(g.machine.take().iter().map(|(_, s)| s.len()).sum::<usize>() < 1 << 16, "what waits has an end");
        // Moved with all that waits.
        let mut g = g.moved::<Person<KEYBOARD>>(Setup::default());
        let (mut down, mut n) = (vec![30], 0);
        loop {
            let mut at = room(&mut g, 32);
            let all = came(&mut g, &mut at);
            for (kind, code, value) in &all {
                match (kind, value) {
                    (1, 1) => down.push(*code),
                    (1, 0) => down.retain(|c| c != code),
                    _ => {}
                }
            }
            n += all.len();
            if !at.is_empty() {
                break;
            }
        }
        assert!(down.is_empty() && (100..=2 * MOST).contains(&n), "{way:?}: {down:?} of {n}");
        assert!(does(&mut g, inputs::KEYS, &[key(5, true)]), "and it asks again");
    }
}

/// Who held the keys goes away; and a guest that begins again knows of none.
#[test]
fn keys_are_let_go() {
    let mut g = guest::<KEYBOARD>(Way::New, Setup::default());
    let mut at = room(&mut g, 40);
    assert!(does(&mut g, inputs::KEYS, &[key(4, true), key(0xe0, true)]));
    assert_eq!(came(&mut g, &mut at).len(), 4);
    let line = g.queues() as u16 + LET_GO;
    g.say(line, 0);
    assert_eq!(came(&mut g, &mut at), [(1, 30, 0), (0, 0, 0), (1, 29, 0), (0, 0, 0)]);
    g.say(line, 0);
    assert!(came(&mut g, &mut at).is_empty());

    assert!(does(&mut g, inputs::KEYS, &[key(4, true)]));
    g.write(0x70, 0);
    assert!(g.end.drive.lock().unwrap().inputs.is_empty(), "it is of nobody now");
    g.start(0);
    let mut at = room(&mut g, 8);
    assert!(does(&mut g, inputs::KEYS, &[key(4, true)]));
    assert_eq!(came(&mut g, &mut at), [(1, 30, 1), (0, 0, 0)]);
}
