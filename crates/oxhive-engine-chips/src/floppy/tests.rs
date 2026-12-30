// Own
use super::*;
use crate::dma;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Floppy>(&Setup::default());
    trial::laws::<Floppy>(&Setup { drives: [Some(Takes::F144), Some(Takes::F120)], fallback: Takes::F144 });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Floppy>(&Setup::default(), &[include_str!("states/1.hex")]);
}

/// The disk of the first drive.
struct Disk {
    bytes: Vec<u8>,
    read_only: bool,
    change: u64,
    /// Whoever waits for another one.
    waits: Option<Token>,
}
struct Drives(Arc<Mutex<Disk>>);
impl Outside for Drives {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        let Request::Of { drive: 0, what } = what else { panic!("{what:?}") };
        let mut disk = self.0.lock().unwrap();
        Some(match *what {
            Request::Read { at, len } => Answer::Bytes(disk.bytes[at as usize..][..len as usize].into()),
            Request::Write { at, bytes } => {
                disk.bytes[at as usize..][..bytes.len()].copy_from_slice(&bytes);
                Answer::Done
            }
            Request::Medium { seen } if seen != disk.change => {
                Answer::Medium { change: disk.change, bytes: (!disk.bytes.is_empty()).then_some(disk.bytes.len() as u64), read_only: disk.read_only }
            }
            _ => {
                disk.waits = Some(token);
                return None;
            }
        })
    }
    fn forget(&mut self, _: Token) {}
    fn tell(&mut self, _: Tell) {}
}

struct Pc {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    disk: Arc<Mutex<Disk>>,
    back: Back,
}

const CHANNEL: u16 = 2;
const BUFFER: u64 = 0x2000;

fn pc(kb: usize, read_only: bool) -> Pc {
    let memory = Memory::new(vec![Part { start: 0, len: 0x1_0000, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(oxhive_engine_base::Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("fdc", Made::of::<Floppy>(Setup::default()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, 0x3f1)));
    machine.place(&slot, 1, Some((Space::PORTS, 0x3f7)));
    let dma = machine.add("dma", Made::of::<dma::Dma>(dma::Setup::default()).unwrap()).unwrap();
    for (area, at) in [(0, 0), (1, 8), (2, 0x81)] {
        machine.place(&dma, area, Some((Space::PORTS, at)));
    }
    machine.join(&slot, DMA, &dma, CHANNEL);
    machine.join(&dma, CHANNEL, &slot, 0);
    // Each sector is full of its number.
    let bytes = (0..kb * 1024).map(|n| (n / SECTOR) as u8).collect();
    let disk = Arc::new(Mutex::new(Disk { bytes, read_only, change: 1, waits: None }));
    let mut back = None;
    machine.set_outside(&slot, |b| {
        back = Some(b);
        Box::new(Drives(disk.clone()))
    });
    machine.reset_all(Reset::On);
    Pc { door: machine.door(), machine, slot, disk, back: back.unwrap() }
}

impl Pc {
    fn out(&mut self, port: u64, value: u8) {
        self.door.write(Space::PORTS, port, &[value]);
    }
    fn get(&mut self, port: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::PORTS, port, &mut b);
        b[0]
    }
    fn irq(&self) -> bool {
        self.slot.holds().0[usize::from(IRQ)]
    }
    fn say(&mut self, bytes: &[u8]) {
        for b in bytes {
            assert_eq!(self.get(0x3f4) & 0xc0, 0x80, "it does not wait for a command");
            self.out(0x3f5, *b);
        }
    }
    fn results(&mut self) -> Vec<u8> {
        let mut all = Vec::new();
        while self.get(0x3f4) & 0x50 == 0x50 {
            all.push(self.get(0x3f5));
        }
        all
    }
    fn does(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.say(bytes);
        self.results()
    }
    fn set_dma(&mut self, mode: u8, bytes: u16) {
        let [low, high] = (bytes - 1).to_le_bytes();
        for (port, value) in [(0xa, 6), (0xc, 0), (0xb, mode), (4, 0), (4, 0x20), (5, low), (5, high), (0x81, 0), (0xa, 2)] {
            self.out(port, value);
        }
    }
    fn put(&mut self, bytes: Vec<u8>) {
        let (token, answer) = {
            let mut d = self.disk.lock().unwrap();
            d.change += 1;
            d.bytes = bytes;
            let bytes = (!d.bytes.is_empty()).then_some(d.bytes.len() as u64);
            (d.waits.take().unwrap(), Answer::Medium { change: d.change, bytes, read_only: d.read_only })
        };
        self.back.answer(token, answer);
    }
}

#[test]
fn it_begins() {
    let mut p = pc(1440, false);
    p.out(0x3f2, 0);
    p.out(0x3f2, 0x1c);
    assert!(p.irq());
    for n in 0..4 {
        assert_eq!(p.does(&[8]), [0xc0 + n, 0]);
        assert!(!p.irq());
    }
    assert_eq!((p.does(&[8]), p.does(&[0x10]), p.does(&[0x18]), p.does(&[0x1f])), (vec![0x80], vec![0x90], vec![0x41], vec![0x80]));
    assert_eq!((p.does(&[0x94]), p.does(&[0x14])), (vec![0x10], vec![0]));
    assert_eq!((p.does(&[4, 0]), p.get(0x3f7)), (vec![0x38], 0x80));
    // The head moves, and the disk is no longer a new one.
    assert!(p.does(&[0xf, 0, 7]).is_empty());
    assert!(p.irq());
    assert_eq!((p.does(&[8]), p.irq(), p.get(0x3f7)), (vec![0x20, 7], false, 0));
    p.does(&[3, 0xdf, 2]);
    assert_eq!(p.does(&[0xe]), [7, 0, 0, 0, 0xd, 3, 18, 0, 0x60, 0]);
    // As it says it with 0x2e it is given back with 0x4e.
    let kept = p.does(&[0x2e]);
    p.does(&[7, 0]);
    p.does(&[8]);
    p.does(&[&[0x4e, 0], &kept[1..], &[0; 2][..]].concat());
    assert_eq!(p.does(&[0x2e]), kept);
}

#[test]
fn it_reads_and_writes_by_dma() {
    let mut p = pc(1440, false);
    // From the last sector of a side to the other side: both of them have 18.
    p.set_dma(0x46, 1024);
    let results = p.does(&[0xe6, 0, 1, 0, 18, 2, 18, 0x1b, 0xff]);
    assert_eq!(results, [0x24, 0, 0, 1, 1, 2, 2]);
    let mut b = [0; 1025];
    p.machine.memory().read(BUFFER, &mut b).unwrap();
    assert_eq!((b[0], b[511], b[512], b[1023], b[1024], p.get(8) & 4), (53, 53, 54, 54, 0, 4));
    // Half a sector leaves the other half as it was.
    p.machine.memory().write(BUFFER, &[0xee; 1024]).unwrap();
    p.set_dma(0x4a, 768);
    assert_eq!(p.does(&[0xc5, 0, 0, 0, 1, 2, 18, 0x1b, 0xff]), [0x20, 0, 0, 0, 0, 2, 2]);
    let d = p.disk.lock().unwrap();
    assert_eq!((d.bytes[0], d.bytes[767], d.bytes[768], d.bytes[1023], d.bytes[1024]), (0xee, 0xee, 1, 1, 2));
}

#[test]
fn it_waits_for_the_dma() {
    let mut p = pc(1440, false);
    assert!(p.does(&[0xe6, 0, 0, 0, 1, 2, 18, 0x1b, 0xff]).is_empty());
    assert_eq!((p.get(0x3f4), p.irq(), p.machine.next_due()), (0x10, false, None));
    p.set_dma(0x46, 512);
    assert_eq!((p.irq(), p.results()), (true, vec![0, 0, 0, 0, 0, 2, 2]));
    // One that is left halfway.
    p.set_dma(0x46, 512);
    p.out(0xa, 6);
    p.say(&[0xe6, 0, 0, 0, 1, 2, 18, 0x1b, 0xff]);
    p.out(0x3f2, 0);
    p.out(0x3f2, 0xc);
    assert_eq!((p.does(&[8]), p.slot.holds().0), (vec![0xc0, 0], vec![false, false]));
}

#[test]
fn it_reads_and_writes_by_the_port() {
    let mut p = pc(1440, false);
    p.does(&[3, 0xdf, 3]);
    p.say(&[0x46, 0, 0, 1, 2, 2, 3, 0x1b, 0xff]);
    assert_eq!((p.get(0x3f4), p.irq()), (0xf0, true));
    let bytes: Vec<u8> = (0..1024).map(|_| p.get(0x3f5)).collect();
    assert_eq!((bytes[0], bytes[511], bytes[512], bytes[1023]), (19, 19, 20, 20));
    assert_eq!(p.results(), [4, 0, 0, 0, 1, 3, 2]);
    p.say(&[0x45, 0, 0, 0, 4, 2, 5, 0x1b, 0xff]);
    for n in 0..1024u32 {
        assert_eq!(p.get(0x3f4), 0xb0);
        p.out(0x3f5, (n / 512) as u8 + 0x80);
    }
    assert_eq!(p.results()[..3], [0x20, 0, 0]);
    let d = p.disk.lock().unwrap();
    assert_eq!([1536, 2047, 2048, 2559, 2560].map(|n: usize| d.bytes[n]), [0x80, 0x80, 0x81, 0x81, 5]);
}

#[test]
fn what_goes_wrong() {
    let mut p = pc(1440, true);
    let ask = |command: u8, track: u8, sector: u8| [command, 0, track, 0, sector, 2, 18, 0x1b, 0xff];
    assert_eq!(p.does(&ask(0xe6, 90, 1)), [0x40, 0, 0, 90, 0, 1, 2]);
    assert_eq!(p.does(&ask(0xe6, 0, 19)), [0x40, 0x80, 0, 0, 0, 19, 2]);
    assert_eq!(p.does(&ask(0xc5, 0, 1))[..3], [0x60, 2, 0]);
    assert_eq!(p.does(&[4, 0]), [0x78]);
    p.out(0x3f7, 2);
    assert_eq!(p.does(&ask(0xe6, 0, 1))[..3], [0x40, 1, 0]);
    // Which sector passes: the next one, a while later.
    p.out(0x3f7, 0);
    p.say(&[0x4a, 0]);
    assert_eq!((p.irq(), p.machine.next_due()), (false, Some(Ns(20_000_000))));
    p.machine.step(Ns(20_000_000)).unwrap();
    assert_eq!(p.results(), [0, 0, 0, 0, 0, 2, 2]);
    // Nothing in the other drive.
    assert_eq!(p.does(&[0xe6, 1, 0, 0, 1, 2, 18, 0x1b, 0xff])[0] & 0xc0, 0x40);
}

#[test]
fn another_disk() {
    let mut p = pc(1440, false);
    p.does(&[0xf, 0, 1]);
    p.does(&[8]);
    assert_eq!(p.get(0x3f7), 0);
    p.put(Vec::new());
    assert_eq!(p.get(0x3f7), 0x80);
    p.does(&[0xf, 0, 2]);
    p.does(&[8]);
    assert_eq!(p.get(0x3f7), 0x80, "there is none");
    p.put(vec![7; 720 * 1024]);
    p.does(&[0xf, 0, 1]);
    p.does(&[8]);
    assert_eq!(p.get(0x3f7), 0);
    p.out(0x3f7, 2);
    p.set_dma(0x46, 512);
    assert_eq!(p.does(&[0xe6, 0, 0, 0, 9, 2, 9, 0x1b, 0xff])[..3], [0x24, 0, 0]);
}
