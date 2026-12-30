// Own
use super::*;
use crate::pci::VirtioPci;
use crate::testing::{Busy, Drive, Guest, MMIO, WAYS, Way, made, made_pci};
use oxhive_engine_base::trial;
use oxhive_engine_pci::Pci;

fn setup(ports: &str) -> Result<Setup, String> {
    Serial::setup(&Options(vec![("ports".into(), ports.into())])).map_err(|e| e.0.into_owned())
}
fn agent() -> Setup {
    // As many queues as the guest of the tests has room for.
    Setup { most: 5, ..setup("console;org.oxhive.agent").unwrap() }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<VirtioPci<Serial, 1>>>(&made_pci(Way::NewPci, agent()));
    for way in MMIO {
        trial::laws::<Mmio<Serial>>(&made::<Serial>(way, agent()));
        trial::laws::<Busy<Serial>>(&(way, agent()));
        trial::laws::<Busy<Serial>>(&(way, Setup { most: 1, ..Setup::default() }));
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Serial>>(&made::<Serial>(Way::New, agent()), &[include_str!("states/1.hex")]);
}

fn read(g: &Guest, at: u64, len: usize) -> Vec<u8> {
    let mut b = vec![0; len];
    g.memory.read(at, &mut b).unwrap();
    b
}
/// Somebody comes to a port, or leaves it.
fn link(g: &mut Guest, port: u8, on: bool) {
    let token = g.end.drive.lock().unwrap().links.remove(&port).expect("it looks at its cable");
    g.tell(token, Answer::Link(on));
}
/// Letters come to a port that waits for them.
fn letters(g: &mut Guest, port: u8, bytes: &[u8]) {
    let (token, to) = {
        let mut d = g.end.drive.lock().unwrap();
        let n = d.receives.iter().position(|r| r.1 == port).expect("it waits for letters");
        let (token, _, to) = d.receives.remove(n);
        (token, to)
    };
    g.memory.write(to[0].0, bytes).unwrap();
    g.tell(token, Answer::Filled(bytes.len() as u32));
}
fn tell(g: &mut Guest, port: u32, what: u16, value: u16) {
    let at = g.room(8);
    g.memory.write(at, &(u64::from(port) | u64::from(what) << 32 | u64::from(value) << 48).to_le_bytes()).unwrap();
    let id = g.put(3, &[(at, 8, false)], false);
    g.ring(3);
    assert_eq!(g.back(3), [(id, 0)]);
}
/// Gives so many buffers for what the guest is told.
fn give(g: &mut Guest, n: usize) -> Vec<u64> {
    let all: Vec<u64> = (0..n).map(|_| g.room(64)).collect();
    for at in &all {
        g.put(2, &[(*at, 64, true)], false);
    }
    g.ring(2);
    all
}
fn told(g: &mut Guest, all: &[u64]) -> Vec<(u32, u16, u16, Vec<u8>)> {
    let back = g.back(2);
    let one = |(at, (_, len)): (&u64, (u16, u32))| {
        let b = read(g, *at, len as usize);
        (u32::from_le_bytes(b[..4].try_into().unwrap()), u16::from_le_bytes([b[4], b[5]]), u16::from_le_bytes([b[6], b[7]]), b[8..].to_vec())
    };
    all.iter().zip(back).map(one).collect()
}

#[test]
fn the_guest_is_told_of_its_ports() {
    for way in WAYS {
        let mut g = Guest::new::<Serial>(way, agent(), Drive::default());
        g.start(0);
        assert_eq!(g.config(4, 4), [5, 0, 0, 0]);
        // Without buffers, and somebody comes and leaves meanwhile: nothing is lost.
        tell(&mut g, 0, order::DEVICE_READY, 1);
        link(&mut g, 1, true);
        let at = give(&mut g, 3);
        assert_eq!(told(&mut g, &at), [(0, order::ADD, 1, vec![]), (1, order::ADD, 1, vec![]), (1, order::OPEN, 1, vec![])], "{way:?}");
        let at = give(&mut g, 8);
        tell(&mut g, 0, order::PORT_READY, 1);
        tell(&mut g, 1, order::PORT_READY, 1);
        tell(&mut g, 9, order::PORT_READY, 1);
        assert_eq!(
            told(&mut g, &at),
            [(0, order::CONSOLE, 1, vec![]), (0, order::OPEN, 1, vec![]), (1, order::NAME, 1, b"org.oxhive.agent".to_vec()), (1, order::OPEN, 1, vec![])]
        );
        link(&mut g, 1, false);
        assert_eq!(told(&mut g, &at[4..]), [(1, order::OPEN, 0, vec![])]);
        assert_eq!(g.interrupted() & 1, 1);
    }
}

#[test]
fn letters_go_and_come() {
    for way in WAYS {
        let mut g = Guest::new::<Serial>(way, agent(), Drive { slow: true, ..Drive::default() });
        g.start(0);
        let at = g.room(512);
        g.memory.write(at, b"hello").unwrap();
        // Nobody is there: it is thrown away.
        let id = g.put(5, &[(at, 5, false)], false);
        g.ring(5);
        assert_eq!((g.waiting(), g.back(5)), (0, vec![(id, 0)]), "{way:?}");
        link(&mut g, 1, true);
        let id = g.put(5, &[(at, 5, false)], false);
        g.ring(5);
        assert!(g.back(5).is_empty(), "it waits for the other end");
        let what = g.end.drive.lock().unwrap().waiting[0].1.clone();
        assert_eq!(what, of(1, Request::Drain { at: 0, from: vec![(at, 5)].into(), safe: false }));
        g.answer(0);
        assert_eq!(g.back(5), [(id, 0)]);

        // It does not hear until the guest opens it.
        let first = g.put(4, &[(at + 64, 16, true)], false);
        let second = g.put(4, &[(at + 128, 16, true)], false);
        g.ring(4);
        assert!(g.end.drive.lock().unwrap().receives.is_empty());
        tell(&mut g, 1, order::OPEN, 1);
        letters(&mut g, 1, b"ping");
        assert_eq!((g.back(4), read(&g, at + 64, 4)), (vec![(first, 4)], b"ping".to_vec()));
        // Closed and open again, the same buffer still serves.
        tell(&mut g, 1, order::OPEN, 0);
        assert!(g.end.drive.lock().unwrap().receives.is_empty());
        tell(&mut g, 1, order::OPEN, 1);
        letters(&mut g, 1, b"pong!");
        assert_eq!((g.back(4), read(&g, at + 128, 5)), (vec![(second, 5)], b"pong!".to_vec()), "{way:?}");
    }
}

#[test]
fn it_goes_on_in_another_engine() {
    for way in WAYS {
        let mut g = Guest::new::<Serial>(way, agent(), Drive { slow: true, ..Drive::default() });
        g.start(0);
        link(&mut g, 1, true);
        tell(&mut g, 1, order::OPEN, 1);
        let at = g.room(512);
        let out = g.put(5, &[(at, 5, false)], false);
        g.ring(5);
        let into = g.put(4, &[(at + 64, 16, true)], false);
        g.ring(4);
        let mut g = g.moved::<Serial>(agent());
        assert_eq!((g.waiting(), g.back(5)), (0, vec![(out, 0)]), "{way:?}: letters are not sent twice");
        letters(&mut g, 1, b"after");
        assert_eq!(g.back(4), [(into, 5)]);
        // Whoever was there is not any more. That somebody was, it had still to be told.
        let at = give(&mut g, 2);
        link(&mut g, 1, false);
        assert_eq!(told(&mut g, &at), [(1, order::OPEN, 1, vec![]), (1, order::OPEN, 0, vec![])]);
    }
}

#[test]
fn a_console_alone() {
    for way in WAYS {
        let mut g = Guest::new::<Serial>(way, Setup { most: 1, ..Setup::default() }, Drive { slow: true, ..Drive::default() });
        // Before anything else, by its register.
        g.set_config(8, &[b'!', 0, 0, 0]);
        let what = g.end.drive.lock().unwrap().waiting[0].1.clone();
        assert_eq!(what, of(0, Request::Send(Letters::of(b"!"))), "{way:?}");
        g.answer(0);
        assert_eq!(g.start(0).0 & feature::SEVERAL, 0);
        link(&mut g, 0, true);
        let at = g.room(64);
        let id = g.put(0, &[(at, 64, true)], false);
        g.ring(0);
        letters(&mut g, 0, b"root\n");
        assert_eq!(g.back(0), [(id, 5)]);
    }
}

#[test]
fn it_begins_again() {
    let mut g = Guest::new::<Serial>(Way::New, agent(), Drive::default());
    g.start(0);
    link(&mut g, 1, true);
    tell(&mut g, 1, order::OPEN, 1);
    let at = g.room(64);
    g.put(4, &[(at, 64, true)], false);
    g.ring(4);
    g.write(0x70, 0);
    assert!(g.end.drive.lock().unwrap().receives.is_empty(), "nothing more is written in that buffer");
    g.start(0);
    g.put(4, &[(at, 64, true)], false);
    g.ring(4);
    assert!(g.end.drive.lock().unwrap().receives.is_empty(), "it has to open it again");
}

#[test]
fn what_it_is_told_to_be() {
    let s = setup("agent;console;7=other;console;last").unwrap();
    let all: Vec<_> = s.ports.iter().map(|p| (p.number, p.console, p.name.as_str())).collect();
    assert_eq!(all, [(1, false, "agent"), (0, true, ""), (7, false, "other"), (2, true, ""), (3, false, "last")]);
    for (text, says) in [
        ("0=agent", "Port number 0 on virtio-serial devices reserved for virtconsole devices for backward compatibility."),
        ("agent;1=other", "virtio-serial-bus: A port already exists at id 1"),
        ("agent;agent", "virtio-serial-bus: A port already exists by name agent"),
        ("31=agent", "virtio-serial-bus: Out-of-range port id specified, max. allowed: 30"),
        ("x=agent", "ports=x=agent: x is not the number of a port"),
    ] {
        assert_eq!(setup(text).unwrap_err(), says);
    }
    let most = |n: &str| Serial::setup(&Options(vec![("max_ports".into(), n.into())])).map(|s| s.most).map_err(|e| e.0.into_owned());
    assert_eq!(most("511"), Ok(511));
    assert_eq!(most("512"), Err("maximum ports supported: 511".into()));
    assert_eq!(most("0"), Err("Maximum number of serial ports not specified".into()));
}
