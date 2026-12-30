// Spec: docs/engine-specs/virtio-crypto.md
use super::*;
use crate::pci::VirtioPci;
use crate::testing::{Busy, Drive, Guest, MMIO, WAYS, Way, made, made_pci};
use oxhive_engine_base::{Reset, trial};
use oxhive_engine_crypto::{Crypto as Server, LONGEST as MOST_OF_SERVER, cipher, keeper};
use oxhive_engine_pci::Pci;
use std::time::{Duration, Instant};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<VirtioPci<Crypto, 0>>>(&made_pci(Way::NewPci, Setup::default()));
    for way in MMIO.into_iter().filter(|w| !w.old()) {
        trial::laws::<Mmio<Crypto>>(&made::<Crypto>(way, Setup::default()));
        trial::laws::<Busy<Crypto>>(&(way, Setup::default()));
    }
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Mmio<Crypto>>(&made::<Crypto>(Way::New, Setup::default()), &[include_str!("states/1.hex")]);
}

/// With who does the work behind it, and its thread.
struct Whole {
    g: Guest,
    server: Server,
}
impl Whole {
    fn new(way: Way) -> Whole {
        let g = Guest::new::<Crypto>(way, Setup::default(), Drive::default());
        let server = Server::new(Default::default(), Default::default()).unwrap();
        server.join(&g.machine, &g.slot);
        g.machine.reset(&g.slot, Reset::On);
        let mut w = Whole { g, server };
        w.g.place();
        w.g.start(0);
        w
    }
    /// What comes back, and how much of it counts.
    fn does(&mut self, queue: usize, from: &[u8], room: usize) -> (Vec<u8>, u32) {
        let (at, to) = (self.g.room(from.len()), self.g.room(room));
        self.g.memory.write(at, from).unwrap();
        // The key and the head are cut anywhere.
        let cut = from.len() as u32 - 5;
        let place = self.g.put(queue, &[(at, 7, false), (at + 7, cut - 7, false), (at + u64::from(cut), 5, false), (to, room as u32, true)], false);
        self.g.ring(queue);
        let begun = Instant::now();
        loop {
            if let [(p, len)] = self.g.back(queue)[..] {
                assert_eq!(p, place);
                let mut b = vec![0; room];
                self.g.memory.read(to, &mut b).unwrap();
                return (b, len);
            }
            assert!(begun.elapsed() < Duration::from_secs(20), "there is no answer");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn session(&mut self, key: &[u8], way: u32) -> u64 {
        let mut b = words(&[2, 3, 0, 0, 3, key.len() as u32, way]);
        b.resize(64, 0);
        b.extend(words(&[1, 0]));
        b.extend(key);
        let (answer, len) = self.does(1, &b, 16);
        assert_eq!((len, &answer[8..]), (16, &[0; 8][..]));
        u64::from_le_bytes(answer[..8].try_into().unwrap())
    }
    fn data(&mut self, order: u32, session: u64, vector: &[u8], from: &[u8]) -> (Vec<u8>, u32) {
        let len = from.len() as u32;
        let mut b = words(&[order, 3, session as u32, (session >> 32) as u32, 1, 0, vector.len() as u32, len, len]);
        b.resize(64, 0);
        b.extend(words(&[1, 0]));
        b.extend(vector);
        b.extend(from);
        self.does(0, &b, from.len() + 1)
    }
    fn stays(&self) -> usize {
        self.g.machine.stays().len()
    }
}
fn words(all: &[u32]) -> Vec<u8> {
    all.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// NIST SP 800-38A, F.2.1: the first two blocks.
const KEY: u128 = 0x2b7e151628aed2a6abf7158809cf4f3c;
const VECTOR: u128 = 0x000102030405060708090a0b0c0d0e0f;
const CLEAR: [u128; 2] = [0x6bc1bee22e409f96e93d7e117393172a, 0xae2d8a571e03ac9c9eb76fac45af8e51];
const CIPHERED: [u128; 2] = [0x7649abac8119b246cee98e9b12e9197d, 0x5086cb9b507219ee95db113a917678b2];

#[test]
fn a_guest_ciphers_with_its_keys() {
    let bytes = |all: [u128; 2]| all.iter().flat_map(|b| b.to_be_bytes()).collect::<Vec<u8>>();
    for way in WAYS.into_iter().filter(|w| !w.old()) {
        let mut w = Whole::new(way);
        assert_eq!(w.stays(), 0, "{way:?}");
        let (there, back) = (w.session(&KEY.to_be_bytes(), 1), w.session(&KEY.to_be_bytes(), 2));
        assert_eq!(w.stays(), 1, "{way:?}: its keys do not go with it");
        let (clear, hidden) = (bytes(CLEAR), bytes(CIPHERED));
        let with = |b: &[u8], how: u8| [b, &[how]].concat();
        assert_eq!(w.data(0, there, &VECTOR.to_be_bytes(), &clear), (with(&hidden, 0), 33), "{way:?}");
        assert_eq!(w.data(1, back, &VECTOR.to_be_bytes(), &hidden), (with(&clear, 0), 33), "{way:?}");
        // One of the other way, and one that is not whole.
        assert_eq!(w.data(1, there, &VECTOR.to_be_bytes(), &hidden), (with(&[0; 32], 1), 1), "{way:?}");
        assert_eq!(w.data(0, there, &VECTOR.to_be_bytes(), &clear[..31]), (with(&[0; 31], 1), 1), "{way:?}");
        assert_eq!(w.server.counts().sym[0].1.load(std::sync::atomic::Ordering::Relaxed), 32);
        // It begins again: nobody has its keys.
        w.g.write(0x70, 0);
        assert_eq!(w.stays(), 0, "{way:?}");
        w.g.start(0);
        assert_eq!(w.data(0, there, &VECTOR.to_be_bytes(), &clear), (with(&[0; 32], 4), 1), "{way:?}");
    }
}

#[test]
fn what_cannot_be_a_request_stops_only_this_one() {
    for way in WAYS.into_iter().filter(|w| !w.old()) {
        for (queue, from, to) in [(0, 71, 1), (1, 71, 16), (1, 15, 16), (0, 72, 0), (1, 0, 16), (0, 72, MOST as u32 + 1), (0, MOST as u32 + 1, 1)] {
            let mut g = Guest::new::<Crypto>(way, Setup::default(), Drive { slow: true, ..Drive::default() });
            g.start(0);
            let pieces: Vec<_> = [(0x100000, from, false), (0x210000, to, true)].into_iter().filter(|p| p.1 > 0).collect();
            g.put(queue, &pieces, false);
            g.ring(queue);
            assert!(g.waiting() == 0 && g.read(0x70) & 0x40 != 0, "{way:?}: {queue}, {from} and {to}");
        }
    }
}

/// What the configuration says is what who does the work has.
#[test]
fn it_says_only_what_there_is() {
    let mut g = Guest::new::<Crypto>(Way::New, Setup::default(), Drive::default());
    let c = g.config(0, 56);
    let word = |n: usize| u32::from_le_bytes(c[4 * n..4 * n + 4].try_into().unwrap());
    assert_eq!(word(3), cipher::ALL.iter().fold(0, |all, a| all | 1 << *a as u32));
    assert_eq!((word(0), word(1), word(2), word(9), word(10), word(11)), (1, 1, 0x11, cipher::LONGEST_KEY as u32, 0, 2));
    assert_eq!((c[48..56].to_vec(), MOST as usize), ((MOST_OF_SERVER as u64).to_le_bytes().to_vec(), keeper::MOST));
}

#[test]
fn queues_that_cannot_be() {
    for (queues, good) in [(0, false), (1, true), (1023, true), (1024, false)] {
        assert_eq!(Crypto::new(Setup { queues }).is_ok(), good, "{queues}");
    }
}
