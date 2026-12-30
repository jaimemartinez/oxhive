// Own
//! A machine that only remembers, and a debugger of our own bytes.

use super::*;
use crate::packet::Came;
use crate::xml::Description;

struct Fake {
    all: Vec<(u32, bool)>,
    description: Description,
    registers: Vec<Vec<u8>>,
    memory: Vec<u8>,
    breaks: Vec<(Kind, u64, u64)>,
    running: bool,
    /// What was asked of it.
    asked: Vec<String>,
    back: bool,
}

impl Fake {
    fn new(processes: &[u32]) -> Self {
        let description = Description::of("i386:x86-64", &["i386-64bit.xml", "i386-64bit-linux.xml"]).unwrap();
        let registers = description.registers().iter().map(|r| vec![r.number as u8; r.bytes]).collect();
        let all = processes.iter().enumerate().map(|(n, p)| (*p, n == 1)).collect();
        Self { all, description, registers, memory: (0..=255).cycle().take(8192).collect(), breaks: Vec::new(), running: false, asked: Vec::new(),
            back: false }
    }
}

impl Machine for Fake {
    fn processors(&self) -> Vec<Processor> {
        let one = |(n, (process, halted)): (usize, &(u32, bool))| Processor { process: *process, model: "m".into(), name: format!("cpu{n}"),
            halted: *halted };
        self.all.iter().enumerate().map(one).collect()
    }
    fn description(&self, _: usize) -> &Description {
        &self.description
    }
    fn register(&mut self, _: usize, n: usize, into: &mut [u8]) -> bool {
        into.copy_from_slice(&self.registers[n]);
        n != 5
    }
    fn set_register(&mut self, _: usize, n: usize, from: &[u8]) -> bool {
        self.registers[n].copy_from_slice(from);
        true
    }
    fn go_from(&mut self, n: usize, at: u64) {
        self.asked.push(format!("from {n} {at:x}"));
    }
    fn read(&mut self, _: usize, physical: bool, at: u64, into: &mut [u8]) -> bool {
        let at = at as usize + usize::from(physical);
        self.memory.get(at..at.saturating_add(into.len())).map(|b| into.copy_from_slice(b)).is_some()
    }
    fn write(&mut self, _: usize, _: bool, at: u64, from: &[u8]) -> bool {
        let at = at as usize;
        self.memory.get_mut(at..at.saturating_add(from.len())).map(|b| b.copy_from_slice(from)).is_some()
    }
    fn set_break(&mut self, _: usize, kind: Kind, at: u64, len: u64) -> Result<(), Refused> {
        match kind {
            Kind::Read => Err(Refused::Unknown),
            _ if at == 0xbad => Err(Refused::Failed),
            _ => {
                self.breaks.push((kind, at, len));
                Ok(())
            }
        }
    }
    fn clear_break(&mut self, kind: Kind, at: u64, len: u64) -> Result<(), Refused> {
        self.breaks.retain(|b| *b != (kind, at, len));
        Ok(())
    }
    fn clear_breaks(&mut self) {
        self.breaks.clear();
    }
    fn step_bits(&self) -> u8 {
        STEP | NO_INTERRUPTS
    }
    fn is_running(&self) -> bool {
        self.running
    }
    fn stop(&mut self) {
        self.running = false;
        self.asked.push("stop".into());
    }
    fn go(&mut self, moves: &[Move], how: u8) {
        self.running = true;
        self.asked.push(format!("{moves:?} {how}"));
    }
    fn goes_back(&self) -> bool {
        self.back
    }
    fn back(&mut self, far: bool) -> bool {
        self.asked.push(format!("back {far}"));
        !far
    }
    fn order(&mut self, text: &str) -> String {
        text.repeat(1000)
    }
    fn end(&mut self) {
        self.asked.push("end".into());
    }
    fn file_done(&mut self, result: i64, error: Option<u32>) {
        self.asked.push(format!("file {result} {error:?}"));
    }
}

/// The packets that there are in it, without the hidden bytes.
fn read(bytes: &[u8]) -> Vec<String> {
    let mut r = Reader::default();
    let one = |c| if let Came::Packet(p) = c { Some(String::from_utf8(p).unwrap()) } else { None };
    bytes.iter().filter_map(|b| r.take(*b)).filter_map(one).collect()
}

/// Asks, takes the answer, and gives it.
fn ask(d: &mut Door, m: &mut Fake, what: &str) -> String {
    d.take(&wrap(what.as_bytes()), m);
    let out = d.out();
    assert_eq!(out.first(), Some(&b'+'), "{what}");
    let all = read(&out);
    assert!(all.len() < 2, "{what}: {all:?}");
    if !all.is_empty() {
        d.take(b"+", m);
    }
    all.into_iter().next().unwrap_or("nothing".into())
}

fn begin(processes: &[u32]) -> (Fake, Door) {
    let mut m = Fake::new(processes);
    m.running = true;
    let d = Door::new(&mut m);
    assert_eq!(std::mem::take(&mut m.asked), ["stop"]);
    (m, d)
}

#[test]
fn who_is_there() {
    let (mut m, mut d) = begin(&[1, 1, 2]);
    let mut a = |q: &str| ask(&mut d, &mut m, q);
    assert_eq!((a("qC"), a("?")), ("QC01".into(), "T05thread:01;".into()));
    assert_eq!(a("qSupported:xmlRegisters=i386;multiprocess+"), "PacketSize=1000;qXfer:features:read+;vContSupported+;multiprocess+");
    let list = |a: &mut dyn FnMut(&str) -> String| [a("qfThreadInfo"), a("qsThreadInfo"), a("qsThreadInfo"), a("qsThreadInfo")];
    assert_eq!(list(&mut a), ["mp01.01", "mp01.02", "l", "l"]);
    // The one of a process that is not joined is not there.
    for (q, said) in [("Tp1.2", "OK"), ("Tp2.3", "E22"), ("Hgp2.3", "E22"), ("Hgp0.0", "OK"), ("Hc-1", "OK"), ("Hgp1.3", "E22"), ("Hg", "E22"),
        ("Hx1", "E22")] {
        assert_eq!(a(q), said, "{q}");
    }
    assert_eq!((a("vAttach;2"), a("vAttach;3"), a("qC")), ("T05thread:p02.03;".into(), "E22".into(), "QCp02.03".into()));
    assert_eq!(list(&mut a), ["mp01.01", "mp01.02", "mp02.03", "l"]);
    assert_eq!(a("qThreadExtraInfo,p1.2"), hex(b"m cpu1 [halted ]"));
    assert_eq!((a("qAttached"), a("qAttached:1"), a("qSymbol::"), a("vMustReplyEmpty"), a("X1")), ("1".into(), "1".into(), "".into(), "".into(), "".into()));
    // One leaves and the other stays; with none, the machine goes on.
    assert_eq!((a("D;2"), a("qC"), a("D;2")), ("OK".into(), "QCp01.01".into(), "E22".into()));
    assert_eq!(a("D;1"), "OK");
    assert_eq!(m.asked, ["[Go, Go, Go] 3"]);
    let (mut m, mut d) = begin(&[1, 1]);
    assert_eq!(ask(&mut d, &mut m, "qThreadExtraInfo,1"), hex(b"CPU#0 [running]"));
}

#[test]
fn registers_and_memory() {
    let (mut m, mut d) = begin(&[1]);
    let main: usize = m.description.main().iter().map(|r| r.bytes).sum();
    let mut a = |q: &str| ask(&mut d, &mut m, q);
    let g = a("g");
    assert_eq!((g.len(), &g[..18], &g[80..96]), (main * 2, "000000000000000001", "0000000000000000"));
    assert_eq!((a("p1"), a("p5"), a("pffff"), a("pffffffffffffffffff")), ("01".repeat(8), "E14".into(), "E14".into(), "E14".into()));
    assert_eq!((a("P1=0102030405060708"), a("p1")), ("OK".into(), "0102030405060708".into()));
    assert_eq!((a("P1=01"), a("Pffff=01"), a("P1"), a("P1=0")), ("E22".into(), "OK".into(), "E22".into(), "E22".into()));
    // Less than all of them, and one cut: then none.
    assert_eq!((a(&format!("G{}", "aa".repeat(16))), a("p1"), a("p2")), ("OK".into(), "aa".repeat(8), "02".repeat(8)));
    assert_eq!((a(&format!("G{}", "bb".repeat(9))), a("p0")), ("E22".into(), "aa".repeat(8)));
    assert_eq!((a("m10,4"), a("m1fff,1"), a("m1fff,2"), a("m0,0")), ("10111213".into(), "ff".into(), "E14".into(), "".into()));
    assert_eq!((a("mffffffffffffffff,2"), a("m0,801"), a("m0"), a("m,1"), a("m0,800").len()), ("E14".into(), "E22".into(), "E22".into(), "E22".into(), 4096));
    assert_eq!((a("M10,2:abcd"), a("m10,2"), a("M10,2:ab"), a("M10,1:abcd"), a("M1fff,2:abcd")), ("OK".into(), "abcd".into(), "E22".into(),
        "E22".into(), "E14".into()));
    assert_eq!((a("qqemu.PhyMemMode"), a("Qqemu.PhyMemMode:1"), a("m20,1"), a("qqemu.PhyMemMode")), ("0".into(), "OK".into(), "21".into(), "1".into()));
}

#[test]
fn breakpoints_go_with_who_put_them() {
    let (mut m, mut d) = begin(&[1]);
    for (q, said) in [("Z0,10,1", "OK"), ("Z0,10,1", "OK"), ("Z2,20,8", "OK"), ("Z3,20,8", ""), ("Z1,bad,1", "E22"), ("Z9,1,1", ""), ("Z0,1", "E22"),
        ("z1,7,1", "OK"),
        ("Z2,ffffffffffffffff,2", "E22"), ("z2,20,8", "OK")] {
        assert_eq!(ask(&mut d, &mut m, q), said, "{q}");
    }
    assert_eq!(m.breaks, [(Kind::Program, 0x10, 1)]);
    assert_eq!(ask(&mut d, &mut m, "?"), "T05thread:01;");
    assert!(m.breaks.is_empty());
    for n in 0..MOST_BREAKS {
        assert_eq!(ask(&mut d, &mut m, &format!("Z0,{:x},1", n + 0x10000)), "OK");
    }
    assert_eq!(ask(&mut d, &mut m, "Z0,1,1"), "E22");
    d.left(&mut m);
    assert!(m.breaks.is_empty());
}

#[test]
fn it_goes_on_when_the_debugger_leaves() {
    let (mut m, mut d) = begin(&[1]);
    d.take(&wrap(b"D"), &mut m);
    let said = d.out();
    assert_eq!(read(&said), ["OK"]);
    // It did not come well, and then it did.
    d.take(b"-", &mut m);
    assert_eq!(read(&d.out()), ["OK"]);
    d.take(b"+", &mut m);
    assert!(m.running && m.asked == ["[Go] 3"], "{:?}", m.asked);
    d.take(b"+", &mut m);
    assert!(!m.running);
}

#[test]
fn a_stop_is_told_once_and_to_who_waits_for_it() {
    let (mut m, mut d) = begin(&[1, 1]);
    d.stopped(Stop::Asked, &mut m);
    assert!(d.out().is_empty());
    assert_eq!(ask(&mut d, &mut m, "vCont;s:2;c"), "nothing");
    assert_eq!(std::mem::take(&mut m.asked), ["[Go, Step] 3"]);
    m.running = false;
    d.stopped(Stop::Watch(1, Watched::Access, 0x20), &mut m);
    d.stopped(Stop::Watch(1, Watched::Access, 0x20), &mut m);
    assert_eq!(read(&d.out()), ["T05thread:02;awatch:20;"]);
    d.take(b"+", &mut m);
    // It is the chosen one now.
    assert_eq!(ask(&mut d, &mut m, "s1000"), "nothing");
    assert_eq!(std::mem::take(&mut m.asked), ["from 1 1000", "[Stay, Step] 3"]);
    // A packet that comes while it runs stops it, and nobody answers.
    d.take(&wrap(b"g"), &mut m);
    m.running = false;
    d.waits = false;
    d.stopped(Stop::Asked, &mut m);
    assert!(read(&d.out()).is_empty());
    assert_eq!(ask(&mut d, &mut m, "c"), "nothing");
    d.take(&[3], &mut m);
    assert!(!m.running);
    d.stopped(Stop::Asked, &mut m);
    assert_eq!(read(&d.out()), ["T02"]);
    for (q, said) in [("vCont?", "vCont;c;C;s;S"), ("vCont;x", "E22"), ("vCont;C", "E22"), ("vCont;c:9", "E22"), ("vCont;", "E22"), ("bs", "E22"),
        ("Cz", "E22"), ("czz", "E22")] {
        assert_eq!(ask(&mut d, &mut m, q), said, "{q}");
    }
    m.back = true;
    m.asked.clear();
    assert_eq!((ask(&mut d, &mut m, "bs"), ask(&mut d, &mut m, "bc")), ("nothing".into(), "E22".into()));
    assert_eq!(m.asked, ["back false", "back true"]);
    d.waits = true;
    d.stopped(Stop::Saving, &mut m);
    assert!(d.out().is_empty());
    d.stopped(Stop::PoweredOff, &mut m);
    d.ended(3);
    // The second waits until the first is taken, and the first goes again if it did not come well.
    assert_eq!(read(&d.out()), ["T03"]);
    d.take(b"-", &mut m);
    assert_eq!(read(&d.out()), ["T03"]);
    d.take(b"+", &mut m);
    assert_eq!(read(&d.out()), ["W03"]);
}

#[test]
fn how_a_step_is_made() {
    let (mut m, mut d) = begin(&[1]);
    for (q, said) in [("qqemu.sstepbits", "ENABLE=1,NOIRQ=2"), ("qqemu.sstep", "0x3"), ("Qqemu.sstep=0x1", "OK"), ("qqemu.sstep", "0x1"),
        ("Qqemu.sstep=4", "E22"),
        ("Qqemu.sstep=", "E22"), ("Qqemu.sstep", "E22"), ("qqemu.Supported", "sstepbits;sstep;PhyMemMode"), ("Qqemu.other", "")] {
        assert_eq!(ask(&mut d, &mut m, q), said, "{q}");
    }
    ask(&mut d, &mut m, "vCont;s");
    assert_eq!(m.asked, ["[Step] 1"]);
}

#[test]
fn long_answers_go_in_pieces() {
    let (mut m, mut d) = begin(&[1]);
    let mut whole = String::new();
    loop {
        let a = ask(&mut d, &mut m, &format!("qXfer:features:read:i386-64bit.xml:{:x},ffb", whole.len()));
        whole += &a[1..];
        if a.starts_with('l') {
            break;
        }
    }
    assert_eq!(Some(whole.as_str()), m.description.text("i386-64bit.xml"));
    let end = whole.len();
    for (q, said) in [(format!("i386-64bit.xml:{end:x},10"), "l"), (format!("i386-64bit.xml:{:x},10", end + 1), "E22"), ("x.xml:0,10".into(), "E00"),
        ("target.xml:ffffffffffffffff,ffffffffffffffff".into(), "E22"), ("target.xml:0".into(), "E22"), ("target.xml:0,5".into(), "m<?xml")] {
        assert_eq!(ask(&mut d, &mut m, &format!("qXfer:features:read:{q}")), said, "{q}");
    }
    // What the monitor says, one after another.
    d.take(&wrap(format!("qRcmd,{}", hex(b"hello")).as_bytes()), &mut m);
    let mut all = Vec::new();
    loop {
        let out = d.out();
        assert!(out.len() <= MOST + 1);
        let now = read(&out);
        assert_eq!(now.len(), 1);
        all.extend(now);
        if all.last().unwrap() == "OK" {
            break;
        }
        d.take(b"+", &mut m);
    }
    let said: Vec<u8> = all[..all.len() - 1].iter().flat_map(|o| unhex(&o.as_bytes()[1..]).unwrap()).collect();
    assert_eq!(said, b"hello".repeat(1000));
}

#[test]
fn a_file_of_who_debugs() {
    let (mut m, mut d) = begin(&[1]);
    assert_eq!(ask(&mut d, &mut m, "F0"), "E22");
    for (came, said, asked) in [("F5", "nothing", "file 5 None"), ("F-1,2", "nothing", "file -1 Some(2)"), ("F-1,4,C", "T02", "file -1 Some(4)")] {
        ask(&mut d, &mut m, "c");
        assert!(d.file("Fopen,10/4,0,0".into(), &mut m) && !d.file("Fclose,3".into(), &mut m));
        assert!(d.out().is_empty());
        d.stopped(Stop::Asked, &mut m);
        assert_eq!(read(&d.out()), ["Fopen,10/4,0,0"]);
        m.asked.clear();
        assert_eq!(ask(&mut d, &mut m, came), said);
        assert_eq!((m.asked[0].as_str(), m.running), (asked, said == "nothing"));
        m.running = false;
    }
}

/// Nothing that comes ends us, nor makes us keep more and more.
#[test]
fn any_bytes_at_all() {
    let (mut m, mut d) = begin(&[1, 1, 2]);
    m.back = true;
    let mut x = 88_172_645_463_325_252u64;
    let mut next = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    let words = ["qSupported:", "multiprocess+", "g", "G", "p", "P", "m", "M", "Z", "z", "0,", "2,", "ffffffffffffffff", ",", ":", ";", "=", "-1",
        "p1.", "p2.1", "Hg", "Hc", "T", "D",
        "vCont", "vCont;", "c", "C05", "s", "vAttach;", "bs", "bc", "F", "-", "qXfer:features:read:", "target.xml", "qRcmd,", "00", "7f",
            "Qqemu.sstep=", "Qqemu.PhyMemMode:", "qC",
        "qfThreadInfo", "qsThreadInfo", "qThreadExtraInfo,", "?", "k", "\u{1}", "é", "}", "*", "#", "$"];
    for n in 0..200_000 {
        let packet: String = (0..next(5)).map(|_| words[next(words.len())]).collect();
        let mut bytes = if next(8) == 0 { packet.into_bytes() } else { wrap(packet.as_bytes()) };
        if next(16) == 0 && !bytes.is_empty() {
            let at = next(bytes.len());
            bytes[at] = next(256) as u8;
        }
        d.take(&bytes, &mut m);
        if m.running && next(3) > 0 {
            m.running = false;
            let n = next(4);
            d.stopped([Stop::Break(n), Stop::Watch(n, Watched::Read, u64::MAX), Stop::Asked, Stop::Saving][next(4)], &mut m);
        }
        let sent = d.sent.as_ref().map_or(0, Vec::len);
        assert!(sent <= 2 * MOST && d.queue.len() < 600, "{n}");
        d.out();
        m.asked.clear();
    }
}

/// With the real one at the other end.
#[test]
#[ignore = "needs gdb"]
fn a_real_gdb() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let served = std::thread::spawn(move || {
        let (mut m, mut d) = begin(&[1, 1]);
        let (mut one, _) = listener.accept().unwrap();
        let mut b = [0; 4096];
        while let Ok(n) = one.read(&mut b)
            && n > 0
        {
            d.take(&b[..n], &mut m);
            if m.running && d.waits {
                m.running = false;
                let first = m.breaks.first().map_or(0, |b| b.1);
                m.registers[16] = first.to_le_bytes().to_vec();
                d.stopped(Stop::Break(1), &mut m);
            }
            one.write_all(&d.out()).unwrap();
        }
        m.asked
    });
    let target = format!("target remote {at}");
    let orders = [
        target.as_str(),
        "info threads",
        "p $rbx",
        "x/4xb 0x10",
        "set $rcx=7",
        "p $rcx",
        "break *0x40",
        "continue",
        "info registers rip",
        "monitor hi",
        "maintenance packet qqemu.sstepbits",
        "detach",
    ];
    let gdb = std::process::Command::new("gdb").args(["-nx", "-batch"]).args(orders.iter().flat_map(|o| ["-ex", o])).output().unwrap();
    let said = String::from_utf8_lossy(&gdb.stdout).into_owned() + &String::from_utf8_lossy(&gdb.stderr);
    for want in ["CPU#0 [running]", "CPU#1 [halted ]", "0x10:", "= 7", "Breakpoint 1, 0x0000000000000040", "hihihi", "ENABLE=1,NOIRQ=2", "detached"] {
        assert!(said.contains(want), "{want}: {said}");
    }
    let asked = served.join().unwrap();
    assert_eq!(asked.last().map(String::as_str), Some("[Go, Go] 3"), "{said}");
}
