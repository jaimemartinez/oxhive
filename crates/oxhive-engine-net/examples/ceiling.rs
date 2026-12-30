// Own
//! What a tap and the memory of this computer give without any machine, to know how far a card can go: `ceiling TAP SECONDS`, as root, with a new name.
//! The other side of the tap is the kernel. What goes to it is for another address, so that nobody does anything with it; what comes from it are datagrams that threads of this program send.
use oxhive_engine_base::{Memory, Part, Takes, Work};
use oxhive_engine_net::far::Far;
use oxhive_engine_net::tap::Tap;
use std::net::UdpSocket;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

const ALL: Takes = Takes { sum: true, cut: true };
/// The longest datagram that is sent, and the shortest frame.
const LONG: usize = 65_000;
const SHORT: usize = 18;
const HEADS: usize = 42;
/// So much memory is gone over, that no cache has it.
const FAR: usize = 128 << 20;

fn ip(args: &str) {
    let done = Command::new("ip").args(args.split(' ')).status().expect("there is no `ip`");
    assert!(done.success(), "ip {args}");
}

/// How many times a second it is done, by each of so many threads that begin at once.
fn rate(threads: usize, long: Duration, does: impl Fn(usize, &dyn Fn() -> bool) -> u64 + Sync) -> f64 {
    let end = Instant::now() + long;
    let goes_on = || Instant::now() < end;
    let all: u64 = std::thread::scope(|s| {
        let all: Vec<_> = (0..threads).map(|n| s.spawn({ let (does, goes_on) = (&does, &goes_on); move || does(n, goes_on) })).collect();
        all.into_iter().map(|t| t.join().unwrap()).sum()
    });
    all as f64 / long.as_secs_f64()
}

fn copies(threads: usize, long: Duration) -> f64 {
    let each = rate(threads, long, |_, goes_on| {
        let (from, mut to, mut n) = (vec![1u8; FAR], vec![2u8; FAR], 0);
        while goes_on() {
            for (a, b) in from.chunks_exact(LONG).zip(to.chunks_exact_mut(LONG)) {
                b.copy_from_slice(a);
                n += 1;
            }
            std::hint::black_box(&mut to);
        }
        n
    });
    each * LONG as f64 * 8.0 / 1e9
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(name), Some(seconds)) = (args.next(), args.next().and_then(|s| s.parse().ok())) else { panic!("ceiling TAP SECONDS") };
    let long = Duration::from_secs(seconds);
    for threads in [1, 4] {
        println!("a copy of memory, {threads} at once, Gbit/s: {:.1}", copies(threads, long));
    }

    let (tap, name) = Tap::open(&name, false, None).unwrap();
    for args in ["addr add 198.18.8.1/24 dev", "link set mtu 65521 dev", "link set up dev"] {
        ip(&format!("{args} {name}"));
    }
    ip(&format!("neigh add 198.18.8.2 lladdr 02:00:00:00:00:01 dev {name}"));
    let tap = std::sync::Mutex::new(tap);
    let memory = Memory::new(vec![Part { start: 0, len: FAR as u64, file: None, read_only: false }]).unwrap();
    // Each packet from another place, as the ones of a guest are.
    let places = |len: usize, writes: bool| -> Vec<_> {
        let step = (len + HEADS).next_multiple_of(4096) as u64;
        let of = |n| {
            let mut lent = Vec::new();
            memory.lend_all(n * step, (len + HEADS) as u64, writes, &mut lent).unwrap();
            lent
        };
        (0..FAR as u64 / step).map(of).collect()
    };
    for (what, len) in [("long", LONG), ("small", SHORT)] {
        // For nobody of here, of a kind that nobody knows.
        let head = [2, 0, 0, 0, 0, 9, 2, 0, 0, 0, 0, 1, 0x88, 0xb5];
        let all = places(len, true);
        for n in 0..all.len() {
            memory.write(n as u64 * (len + HEADS).next_multiple_of(4096) as u64, &head).unwrap();
        }
        let sent = rate(1, long, |_, goes_on| {
            let (mut tap, mut n) = (tap.lock().unwrap(), 0);
            while goes_on() {
                for lent in all.iter().take(64) {
                    n += u64::from(tap.send_lent(lent, &Work::default()).unwrap().unwrap());
                }
            }
            n
        });
        println!("{what} packets to the tap, thousands a second: {:.1}, Gbit/s: {:.1}", sent / 1e3, sent * len as f64 * 8.0 / 1e9);
        for senders in [1, 2] {
            let over = AtomicBool::new(false);
            let got = std::thread::scope(|s| {
                for _ in 0..senders {
                    s.spawn(|| {
                        let (socket, data) = (UdpSocket::bind(("198.18.8.1", 0)).unwrap(), vec![7u8; len]);
                        while !over.load(Relaxed) {
                            // With no room it waits, or loses it.
                            let _ = socket.send_to(&data, ("198.18.8.2", 9));
                        }
                    });
                }
                let got = rate(1, long, |_, goes_on| {
                    let (mut tap, mut rest, mut n) = (tap.lock().unwrap(), vec![0; 70_000], 0);
                    while goes_on() {
                        for lent in &all {
                            match tap.receive_lent(ALL, lent, 0, &mut rest).unwrap().unwrap() {
                                Some(_) => n += 1,
                                None => {
                                    std::hint::spin_loop();
                                    break;
                                }
                            }
                        }
                    }
                    n
                });
                over.store(true, Relaxed);
                // Whoever waits for room is let go.
                ip(&format!("link set down dev {name}"));
                got
            });
            ip(&format!("link set up dev {name}"));
            let _ = Command::new("ip").args(["neigh", "replace", "198.18.8.2", "lladdr", "02:00:00:00:00:01", "dev", &name]).status();
            println!("{what} packets from the tap, {senders} senders, thousands a second: {:.1}, Gbit/s: {:.1}", got / 1e3, got * len as f64 * 8.0 / 1e9);
        }
    }
}
