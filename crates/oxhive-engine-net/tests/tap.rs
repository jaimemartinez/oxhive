// Own
//! A tap with the net of the kernel at its other side. It needs to be allowed to make one: `unshare -rn env OXHIVE_TAP=1 cargo test -p oxhive-engine-net --test tap`. Without that word it is not tried, and it says so.
use oxhive_engine_base::{Cutting, Memory, Packet, Part, Takes, Work};
use oxhive_engine_net::far::Far;
use oxhive_engine_net::heads::{Carried, Heads};
use oxhive_engine_net::tap::Tap;
use oxhive_engine_net::{cut, sum};
use std::net::UdpSocket;
use std::process::Command;
use std::time::{Duration, Instant};

const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];
const PORT: u16 = 5555;

fn ip(args: &str) {
    let done = Command::new("ip").args(args.split(' ')).status().expect("there is no `ip`");
    assert!(done.success(), "ip {args}");
}
/// What the kernel says of it: the files of /sys are those of the net where they were mounted.
fn address_of(name: &str) -> String {
    let said = Command::new("ip").args(["-o", "link", "show", "dev", name]).output().unwrap();
    let said = String::from_utf8(said.stdout).unwrap();
    said.split_whitespace().skip_while(|w| *w != "link/ether").nth(1).unwrap().to_string()
}
/// The next one of UDP for that port.
fn next(tap: &mut Tap, takes: Takes, port: u16) -> Packet {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        match tap.receive(takes).unwrap() {
            Some(p) if p.bytes.len() > 38 && p.bytes[12..14] == [8, 0] && p.bytes[23] == 17 && p.bytes[36..38] == port.to_be_bytes() => return p,
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    }
    panic!("nothing came");
}
/// One of UDP from the guest to the kernel, whose sums are nothing yet.
fn udp(kernel: [u8; 6], data: &[u8]) -> Vec<u8> {
    let long = |n: usize| (n as u16).to_be_bytes();
    let mut p = [&kernel[..], &MAC, &[8, 0, 0x45, 0], &long(28 + data.len()), &[0, 7, 0, 0, 64, 17, 0, 0, 10, 99, 0, 2, 10, 99, 0, 1]].concat();
    p.extend(PORT.to_be_bytes());
    p.extend(PORT.to_be_bytes());
    p.extend(long(8 + data.len()));
    p.extend([0, 0]);
    p.extend(data);
    p
}

#[test]
fn with_the_kernel() {
    if std::env::var_os("OXHIVE_TAP").is_none() {
        eprintln!("NOT TRIED: OXHIVE_TAP is not there");
        return;
    }
    for (name, head) in [("oxhead", None), ("oxbare", Some(false))] {
        let (mut tap, said) = Tap::open(name, false, head).unwrap();
        assert_eq!(said, name);
        ip(&format!("addr add 10.99.0.1/24 dev {name}"));
        ip(&format!("link set {name} up"));
        ip(&format!("neigh add 10.99.0.2 lladdr 02:00:00:00:00:01 dev {name}"));
        let kernel: Vec<u8> = address_of(name).split(':').map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
        let socket = UdpSocket::bind(("10.99.0.1", PORT)).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let data: Vec<u8> = (0..1400).map(|n| (n * 7) as u8).collect();

        // From the kernel, with its sum done or still to be done.
        for sums in [false, true] {
            // The kernel learns what is wanted of it when it is read, and what it had sent before is as it was.
            while tap.receive(Takes { sum: sums, cut: false }).unwrap().is_some() {}
            socket.send_to(&data, ("10.99.0.2", 7000)).unwrap();
            let p = next(&mut tap, Takes { sum: sums, cut: false }, 7000);
            assert_eq!((&p.bytes[..6], &p.bytes[42..]), (&MAC[..], &data[..]));
            assert_eq!(p.work.sum.is_some(), sums && tap.takes_work(), "{name}: {:?}", p.work);
            let mut bytes = p.bytes.to_vec();
            if let Some((start, at)) = p.work.sum {
                sum::finish(&mut bytes, start, at);
            }
            let heads = Heads::of(&bytes);
            assert_eq!(heads.ip.unwrap().carried, Carried::Udp);
            assert_eq!(sum::Right::of(&bytes, &heads), sum::Right { ip: Some(true), carried: Some(true) });
        }

        // To the kernel: with its sum done, and then a long one that somebody has to cut.
        let mut got = [0; 2048];
        let mut p = udp(kernel[..].try_into().unwrap(), &data);
        let heads = Heads::of(&p).ip.unwrap();
        sum::put_v4(&mut p, &heads);
        sum::put_carried(&mut p, &heads);
        assert!(tap.send(&p, &Work::default()).unwrap());
        assert_eq!(socket.recv(&mut got).unwrap(), 1400);
        assert_eq!(got[..1400], data[..]);
        // The same from where it is in the memory of a guest, in pieces.
        let memory = Memory::new(vec![Part { start: 0, len: 0x10000, file: None, read_only: false }]).unwrap();
        let mut lent = Vec::new();
        for (n, piece) in p.chunks(500).enumerate() {
            memory.write(n as u64 * 0x1000 + 7, piece).unwrap();
            memory.lend_all(n as u64 * 0x1000 + 7, piece.len() as u64, false, &mut lent).unwrap();
        }
        got.fill(0);
        assert!(tap.send_lent(&lent, &Work::default()).unwrap().unwrap());
        assert_eq!(socket.recv(&mut got).unwrap(), 1400);
        assert_eq!(got[..1400], data[..]);
        let long: Vec<u8> = (0..4500).map(|n| (n * 13) as u8).collect();
        let mut p = udp(kernel[..].try_into().unwrap(), &long);
        let work = cut::prepare(&mut p, Cutting::Udp, 1000).unwrap();
        // In its first form the kernel may not know how to cut UDP: then it is done here, and it is said.
        let whole = tap.takes_work() && tap.send(&p, &work).is_ok_and(|went| went);
        println!("{name}: the kernel cuts UDP by itself: {whole}");
        if !whole {
            assert!(cut::done(&p, &work, |p| assert!(tap.send(p, &Work::default()).unwrap())));
        }
        let mut all = Vec::new();
        while all.len() < long.len() {
            let n = socket.recv(&mut got).unwrap();
            all.extend_from_slice(&got[..n]);
        }
        assert!(all == long);
        ip(&format!("addr del 10.99.0.1/24 dev {name}"));
    }
}
