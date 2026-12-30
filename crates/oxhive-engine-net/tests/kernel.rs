// Own
//! The kernel serves two queues made here by hand, with a tap at its other side. It needs to be allowed to make one, and `/dev/vhost-net`: `unshare -rn env OXHIVE_TAP=1 cargo test -p oxhive-engine-net --test kernel`. Without them it is not tried, and it says so.
use oxhive_engine_base::{Memory, Part, Shared, Takes};
use oxhive_engine_net::heads::Heads;
use oxhive_engine_net::kernel::{Files, Kernel};
use oxhive_engine_net::sum;
use oxhive_engine_net::tap::Tap;
use rustix::event::{EventfdFlags, eventfd};
use std::fs::File;
use std::io::Write;
use std::net::UdpSocket;
use std::os::fd::AsFd;
use std::process::Command;
use std::time::{Duration, Instant};

const PLACES: u16 = 8;
const VERSION_1: u64 = 1 << 32;
/// What goes before each packet in this version of VirtIO.
const HEAD: usize = 12;

fn ip(args: &str) {
    let done = Command::new("ip").args(args.split(' ')).status().expect("there is no `ip`");
    assert!(done.success(), "ip {args}");
}
/// One at each page: the table, what the guest offers and what is given back.
fn queue(number: u16, at: u64) -> Shared {
    Shared { number, size: PLACES, table: at, driver: at + 0x1000, device: at + 0x2000, next: 0 }
}
struct Queue<'a>(&'a Memory, Shared, [File; 2], u16);
impl Queue<'_> {
    fn offer(&mut self, place: u16, at: u64, len: usize, written: bool) {
        let one = self.1.table + 16 * u64::from(place);
        self.0.write(one, &at.to_le_bytes()).unwrap();
        self.0.write(one + 8, &(len as u32).to_le_bytes()).unwrap();
        self.0.write(one + 12, &[if written { 2 } else { 0 }, 0, 0, 0]).unwrap();
        self.0.write(self.1.driver + 4 + 2 * u64::from(self.3 % PLACES), &place.to_le_bytes()).unwrap();
        self.3 += 1;
        self.0.write(self.1.driver + 2, &self.3.to_le_bytes()).unwrap();
        (&self.2[0]).write_all(&1u64.to_ne_bytes()).unwrap();
    }
    /// Which place was given back so many ones after the first, and with how much.
    fn given(&self, n: u16) -> (u32, usize) {
        let until = Instant::now() + Duration::from_secs(10);
        let mut now = [0; 2];
        while u16::from_le_bytes(now) <= n {
            assert!(Instant::now() < until, "it was not given back");
            std::thread::sleep(Duration::from_millis(1));
            self.0.read(self.1.device + 2, &mut now).unwrap();
        }
        let mut one = [0; 8];
        self.0.read(self.1.device + 4 + 8 * u64::from(n % PLACES), &mut one).unwrap();
        let of = |n: usize| u32::from_le_bytes(one[n..n + 4].try_into().unwrap());
        (of(0), of(4) as usize)
    }
}

#[test]
fn it_goes_both_ways() {
    if std::env::var_os("OXHIVE_TAP").is_none() {
        eprintln!("NOT TRIED: OXHIVE_TAP is not there");
        return;
    }
    let kernel = match Kernel::open() {
        Ok(k) => k,
        Err(e) => return eprintln!("NOT TRIED: /dev/vhost-net: {e}"),
    };
    assert_eq!(kernel.can(VERSION_1 | 1 << 33 | 1 << 5), VERSION_1 | 1 << 5, "what is of an IOMMU is not of here");
    let (mut tap, name) = Tap::open("oxkern", false, None).unwrap();
    let end = tap.for_kernel(HEAD, Takes::default()).unwrap().try_clone_to_owned().unwrap();
    ip(&format!("addr add 10.98.0.1/24 dev {name}"));
    ip(&format!("link set {name} up"));
    ip(&format!("neigh add 10.98.0.2 lladdr 02:00:00:00:00:01 dev {name}"));
    let said = String::from_utf8(Command::new("ip").args(["-o", "link", "show", "dev", &name]).output().unwrap().stdout).unwrap();
    let to: Vec<u8> = said.split_whitespace().skip_while(|w| *w != "link/ether").nth(1).unwrap().split(':').map(|b| u8::from_str_radix(b, 16).unwrap()).collect();
    let socket = UdpSocket::bind("10.98.0.1:5555").unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();

    let ram = |start, read_only| Part { start, len: 0x10_0000, file: None, read_only };
    let memory = Memory::new(vec![ram(0, false), ram(0x100_0000, true)]).unwrap();
    let file = || File::from(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap());
    let mut hears = Queue(&memory, queue(0, 0x1_0000), [file(), file()], 0);
    let mut sends = Queue(&memory, queue(1, 0x2_0000), [file(), file()], 0);
    let files = |q: &Queue<'_>| [q.2[0].try_clone().unwrap(), q.2[1].try_clone().unwrap()];
    let (a, b) = (files(&hears), files(&sends));
    let files = || [Files { rang: a[0].as_fd(), gave: a[1].as_fd() }, Files { rang: b[0].as_fd(), gave: b[1].as_fd() }];

    // A queue where the guest cannot write is refused, and then a good one is served.
    let bad = Shared { device: 0x100_0000, ..sends.1 };
    let (kernel, why) = kernel.serve(&memory, VERSION_1, [&hears.1, &bad], files(), end.as_fd(), 0).err().unwrap();
    assert!(why.to_string().contains("not in the memory"), "{why}");
    let served = kernel.serve(&memory, VERSION_1, [&hears.1, &sends.1], files(), end.as_fd(), 0).map_err(|e| e.1).unwrap();

    let data: Vec<u8> = (0..1000).map(|n| (n * 7) as u8).collect();
    let long = |n: usize| (n as u16).to_be_bytes();
    let mut packet = [&to[..], &[2, 0, 0, 0, 0, 1, 8, 0, 0x45, 0], &long(28 + data.len()), &[0, 7, 0, 0, 64, 17, 0, 0, 10, 98, 0, 2, 10, 98, 0, 1, 27, 88, 0x15, 0xb3], &long(8 + data.len()), &[0, 0], &data].concat();
    let heads = Heads::of(&packet).ip.unwrap();
    sum::put_v4(&mut packet, &heads);
    sum::put_carried(&mut packet, &heads);
    memory.write(0x3_0000, &[0; HEAD]).unwrap();
    memory.write(0x3_0000 + HEAD as u64, &packet).unwrap();
    sends.offer(3, 0x3_0000, HEAD + packet.len(), false);
    let mut got = [0; 2048];
    assert_eq!(socket.recv(&mut got).unwrap(), data.len());
    assert_eq!(got[..data.len()], data[..]);
    assert_eq!(sends.given(0).0, 3);

    for n in 0..PLACES {
        hears.offer(n, 0x4_0000 + 0x1000 * u64::from(n), 2048, true);
    }
    socket.send_to(&data[..300], "10.98.0.2:7000").unwrap();
    // The kernel may say things of its own before.
    let found = (0..PLACES).any(|n| {
        let (place, len) = hears.given(n);
        let mut one = vec![0; len];
        memory.read(0x4_0000 + 0x1000 * u64::from(place), &mut one).unwrap();
        one.ends_with(&data[..300]) && len == HEAD + 42 + 300
    });
    assert!(found);
    let (kernel, next) = served.stop();
    let [heard, sent] = next.unwrap();
    assert!((1..=PLACES.into()).contains(&heard) && sent == 1, "{heard} {sent}");

    // With nobody that serves them nothing moves, and another turn goes on from there.
    sends.offer(4, 0x3_0000, HEAD + packet.len(), false);
    std::thread::sleep(Duration::from_millis(100));
    let mut now = [0; 2];
    memory.read(sends.1.device + 2, &mut now).unwrap();
    assert_eq!(now, [1, 0]);
    let (heard, sent) = (Shared { next: heard, ..hears.1 }, Shared { next: sent, ..sends.1 });
    let _served = kernel.unwrap().serve(&memory, VERSION_1, [&heard, &sent], files(), end.as_fd(), 50).map_err(|e| e.1).unwrap();
    assert_eq!(socket.recv(&mut got).unwrap(), data.len());
    assert_eq!(sends.given(1).0, 4);
}
