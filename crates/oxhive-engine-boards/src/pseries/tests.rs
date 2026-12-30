// Own
use super::*;
use crate::board::Shape;
use oxhive_engine_base::Reset;
use oxhive_engine_pci::sample;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

fn wanted() -> Wanted {
    Wanted { program: "ppc64", memory: 512 << 20, held: true, ..Wanted::default() }
}
fn with(options: &[(&str, &str)]) -> Wanted {
    Wanted { options: Options(options.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()), ..wanted() }
}
fn made(w: &Wanted) -> board::Made {
    let made = VERSIONS[0].made(w).unwrap();
    made.machine.reset_all(Reset::On);
    made
}
fn why(b: &Board, w: &Wanted) -> String {
    b.made(w).err().map(|e| e.to_string()).unwrap_or_default()
}

/// Calls the firmware as a test does, with its arguments and as many results.
fn rtas(m: &mut board::Made, name: &str, args: &[u32], results: usize) -> Vec<u32> {
    let bytes: Vec<u8> = args.iter().flat_map(|a| a.to_be_bytes()).collect();
    let memory = m.machine.memory();
    memory.write(0x10_0000, &bytes).unwrap();
    memory.write(0x10_1000, &vec![0xee; 4 * results + 4]).unwrap();
    let (count, results_text) = (args.len().to_string(), results.to_string());
    let said = m.orders.as_mut().unwrap()(&["rtas", name, &count, "0x100000", &results_text, "0x101000"]);
    assert_eq!(said.as_deref(), Some("OK 0"));
    let mut out = vec![0; 4 * results + 4];
    memory.read(0x10_1000, &mut out).unwrap();
    // Nothing is written after them.
    assert_eq!(out.split_off(4 * results), [0xee; 4]);
    out.chunks(4).map(|c| u32::from_be_bytes(c.try_into().unwrap())).collect()
}

const FAILED: u32 = u32::MAX;
const WRONG: u32 = -3i32 as u32;
const UNIT: [u32; 2] = [0x800_0000, 0x2000_0000];

#[test]
fn each_version_is_made() {
    for b in &VERSIONS {
        let m = b.made(&Wanted { cpus: 2, ..wanted() }).unwrap_or_else(|e| panic!("{}: {e}", b.name));
        m.machine.reset_all(Reset::On);
        assert_eq!((m.processors.len(), m.serials.len()), (2, 1), "{}", b.name);
    }
    assert!(VERSIONS[0].is("pseries") && VERSIONS[1..].iter().all(|b| !b.is("pseries")));
}

#[test]
fn the_configuration_of_pci_by_calls() {
    let mut m = made(&wanted());
    let seat = |addr: &str| Options(vec![("addr".into(), addr.into())]);
    m.buses.as_mut().unwrap().add("card", &sample::KIND, seat("4")).unwrap();
    m.machine.reset_all(Reset::On);
    let [hi, lo] = UNIT;
    let at = 4 << 11;
    assert_eq!(rtas(&mut m, "ibm,read-pci-config", &[at, hi, lo, 4], 2), [0, 0x10ff_1af4]);
    assert_eq!(rtas(&mut m, "ibm,read-pci-config", &[at + 2, hi, lo, 2], 2), [0, 0x10ff]);
    assert_eq!(rtas(&mut m, "read-pci-config", &[at + 3, 1], 2), [0, 0x10]);
    assert_eq!(rtas(&mut m, "ibm,write-pci-config", &[at + 4, hi, lo, 2, 0xffff_0002], 1), [0]);
    assert_eq!(rtas(&mut m, "read-pci-config", &[at + 4, 2], 2), [0, 2]);
    assert_eq!(rtas(&mut m, "write-pci-config", &[at + 0x10, 4, 0x8001_0000], 1), [0]);
    // It is seen in the window of 32 bits, that begins at 0x80000000 in the bus.
    let mut d = m.machine.door();
    d.write(Space::MEMORY, 0x2000_8001_0000, &[9]);
    let mut b = [0];
    d.read(Space::MEMORY, 0x2000_8001_0000, &mut b);
    assert_eq!(b, [9]);
    // Nobody there, another bridge, a size and a place that are not, a register that it does not have, and other numbers of words.
    for args in [[5 << 11, hi, lo, 4], [at, hi, lo + 1, 4], [at, hi, lo, 3], [at, hi, lo, 0], [at, hi, lo, u32::MAX], [at + 1, hi, lo, 2], [at | 1 << 28, hi, lo, 4], [at | 0xff_0000, hi, lo, 4]] {
        assert_eq!(rtas(&mut m, "ibm,read-pci-config", &args, 2)[0], FAILED, "{args:x?}");
    }
    assert_eq!(rtas(&mut m, "ibm,read-pci-config", &[at, hi, lo], 2)[0], FAILED);
    assert_eq!(rtas(&mut m, "ibm,read-pci-config", &[at, hi, lo, 4], 1), [FAILED]);
    assert_eq!(rtas(&mut m, "ibm,read-pci-config", &[at, hi, lo, 4], 0), []);
    assert_eq!(rtas(&mut m, "ibm,write-pci-config", &[at, hi, lo, 4], 1), [FAILED]);
}

#[test]
fn another_bridge_has_its_own_bus() {
    let mut m = made(&wanted());
    let bridge = |index: &str| Options(vec![("index".into(), index.into())]);
    let buses = m.buses.as_mut().unwrap();
    let slot = buses.add("second", &spapr_phb::KIND, bridge("30")).unwrap();
    let no = |e: Result<Arc<Slot>, Refused>| e.err().unwrap().to_string();
    assert_eq!(no(buses.add("a", &spapr_phb::KIND, bridge("30"))), "PCI host bridges must have unique indexes");
    assert_eq!(no(buses.add("b", &spapr_phb::KIND, bridge("31"))), "\"index\" for PAPR PHB is too large (max 30)");
    assert_eq!(no(buses.add("c", &spapr_phb::KIND, bridge("70000"))), "\"index\" for PAPR PHB is too large (max 30)");
    let bus = OTHERS + 30;
    buses.add("card", &sample::KIND, Options(vec![("bus".into(), bus.to_string()), ("addr".into(), "1".into())])).unwrap();
    m.machine.reset_all(Reset::On);
    let [hi, lo] = UNIT;
    assert_eq!(rtas(&mut m, "ibm,read-pci-config", &[1 << 11, hi, lo + 30, 4], 2), [0, 0x10ff_1af4]);
    assert_eq!(rtas(&mut m, "ibm,read-pci-config", &[1 << 11, hi, lo, 4], 2)[0], FAILED);
    // Its first wire is the interrupt 0x1200 + 4 * 30.
    assert_eq!(rtas(&mut m, "ibm,set-xive", &[0x1278, 0, 5], 1), [0]);
    let ics = m.machine.slot("ics").unwrap();
    m.machine.door().write(CALLS, rtas::PROCESSORS + xics::register::XIRR, &[0xff]);
    m.machine.set_line(&slot, 0, true);
    assert!(ics.holds().0[0]);
}

#[test]
fn the_clock_by_calls() {
    let mut m = made(&wanted());
    let date = [2024, 2, 29, 23, 59, 50];
    let mut args = date.to_vec();
    args.push(0);
    assert_eq!(rtas(&mut m, "set-time-of-day", &args, 1), [0]);
    let now = rtas(&mut m, "get-time-of-day", &[], 8);
    assert_eq!((now[0], &now[1..6]), (0, &[2024, 2, 29, 23, 59][..]));
    assert!(now[7] < 1_000_000_000);
    args[1] = 13;
    assert_eq!(rtas(&mut m, "set-time-of-day", &args, 1), [WRONG]);
    assert_eq!(rtas(&mut m, "set-time-of-day", &date, 1), [WRONG]);
    assert_eq!(rtas(&mut m, "get-time-of-day", &[], 7)[0], WRONG);
    assert_eq!(rtas(&mut m, "get-time-of-day", &[1], 8)[0], WRONG);
    let mut order = |words: &[&str]| m.orders.as_mut().unwrap()(words);
    assert_eq!(order(&["rtas", "nobody", "0", "0", "0", "0"]).as_deref(), Some("OK 18446744073709551612"));
    assert_eq!(order(&["other"]), None);
    assert!(order(&["rtas", "get-time-of-day", "0"]).unwrap().starts_with("ERR"));
    // No number that is given is how much room is taken, and there may be no memory there.
    assert_eq!(order(&["rtas", "get-time-of-day", "4294967295", "0xffffffffffffffff", "4294967295", "0xfffffffffffffffc"]).as_deref(), Some("OK 0"));
    assert!(order(&["rtas", "get-time-of-day", "4294967296", "0", "8", "0"]).unwrap().starts_with("ERR"));
}

#[test]
fn the_nvram_by_calls() {
    let mut m = made(&wanted());
    let len = 700;
    let bytes: Vec<u8> = (0..len).map(|n| n as u8).collect();
    m.machine.memory().write(0x20_0000, &bytes).unwrap();
    assert_eq!(rtas(&mut m, "nvram-store", &[0x101, 0x20_0000, len], 2), [0, len]);
    assert_eq!(rtas(&mut m, "nvram-fetch", &[0x102, 0x30_0000, len], 2), [0, len]);
    let mut back = vec![0; len as usize];
    m.machine.memory().read(0x30_0000, &mut back).unwrap();
    assert_eq!((&back[..len as usize - 1], back[len as usize - 1]), (&bytes[1..], 0));
    // Past its end, a length that goes round, and where there is no memory.
    for args in [[0xffff, 0x20_0000, 2], [0x1_0000, 0x20_0000, 1], [u32::MAX, 0x20_0000, u32::MAX], [0, 0x20_0000, u32::MAX], [0, 512 << 20, 4], [0, (512 << 20) - 2, 4], [0, u32::MAX, 4]] {
        for name in ["nvram-fetch", "nvram-store"] {
            assert_eq!(rtas(&mut m, name, &args, 2)[0], WRONG, "{name} {args:x?}");
        }
    }
    assert_eq!(rtas(&mut m, "nvram-fetch", &[0xffff, 0x20_0000, 1], 2), [0, 1]);
}

#[test]
fn the_interrupts_by_calls() {
    let mut m = made(&Wanted { cpus: 2, ..wanted() });
    assert_eq!(rtas(&mut m, "ibm,set-xive", &[0x1100, 1, 7], 1), [0]);
    assert_eq!(rtas(&mut m, "ibm,get-xive", &[0x1100], 3), [0, 1, 7]);
    assert_eq!(rtas(&mut m, "ibm,int-off", &[0x1100], 1), [0]);
    assert_eq!(rtas(&mut m, "ibm,get-xive", &[0x1100], 3), [0, 1, 0xff]);
    assert_eq!(rtas(&mut m, "ibm,int-on", &[0x1100], 1), [0]);
    assert_eq!(rtas(&mut m, "ibm,get-xive", &[0x1100], 3), [0, 1, 7]);
    for args in [[0xfff, 0, 1], [0x2000, 0, 1], [u32::MAX, 0, 1], [0x1100, 2, 1], [0x1100, 0, 0x100]] {
        assert_eq!(rtas(&mut m, "ibm,set-xive", &args, 1), [WRONG], "{args:x?}");
    }
    assert_eq!(rtas(&mut m, "ibm,get-xive", &[0x2000], 3)[0], WRONG);
    assert_eq!(rtas(&mut m, "ibm,int-on", &[0x1100, 0], 1), [WRONG]);
}

#[test]
fn what_is_refused_before_it_is_made() {
    let newest = &VERSIONS[0];
    let shape = |cores, threads| Some(Shape { sockets: 1, cores, threads, most: cores * threads });
    assert!(why(newest, &Wanted { memory: 300 << 20, ..wanted() }).contains("not aligned to 256 MiB"));
    assert!(why(newest, &Wanted { cpus: 3, shape: shape(1, 3), ..wanted() }).contains("threads/core"));
    assert!(why(newest, &Wanted { cpus: 1, shape: shape(1, 2), ..wanted() }).contains("multiple"));
    assert!(why(newest, &Wanted { cpu: Some("powerpc".into()), ..wanted() }).contains("CPU Core definition"));
    for (options, text) in [
        (("cap-cfpc", "x"), "Invalid capability mode \"x\" for cap-cfpc"),
        (("cap-hpt-max-page-size", "3k"), "power of 2"),
        (("cap-hpt-max-page-size", "2k"), "at least 4kiB"),
        (("vsmt", "16"), "VSMT"),
        (("ic-mode", "none"), "ic-mode"),
    ] {
        assert!(why(newest, &with(&[options])).contains(text), "{options:?}: {}", why(newest, &with(&[options])));
    }
    assert!(why(&VERSIONS[20], &with(&[("cap-dawr1", "on")])).contains("POWER10"));
    for good in [("cap-cfpc", "Fixed"), ("cap-ibs", "fixed-na"), ("cap-hpt-max-page-size", "16M"), ("cap-htm", "off"), ("vsmt", "8")] {
        assert_eq!(why(newest, &with(&[good])), "", "{good:?}");
    }
}

#[test]
fn processors_have_the_numbers_of_their_version() {
    let shape = Some(Shape { sockets: 1, cores: 2, threads: 2, most: 4 });
    let numbers = |b: &Board| b.made(&Wanted { cpus: 4, shape, ..wanted() }).unwrap().processors.iter().map(|p| p.options[0].1).collect::<Vec<_>>();
    assert_eq!((numbers(&VERSIONS[0]), numbers(&VERSIONS[17])), (vec![0, 1, 2, 3], vec![0, 1, 8, 9]));
}

#[test]
fn what_is_plugged_is_taken_by_calls() {
    let mut m = made(&Wanted { cpus: 1, shape: Some(Shape { sockets: 1, cores: 2, threads: 1, most: 2 }), ..wanted() });
    let core = |n| Sort::Core.number(n);
    let place = Sort::Place.number(4 << 3);
    let sensor = |m: &mut board::Made, number| rtas(m, "get-sensor-state", &[9003, number], 2);
    // The core that is there, the one that may come, a place with nothing, the first bridge, and one that is not.
    assert_eq!([core(0), core(1), place, Sort::Bridge.number(0)].map(|n| sensor(&mut m, n)), [[0, 1], [0, 2], [0, 0], [0, 1]]);
    assert_eq!(sensor(&mut m, core(2))[0], WRONG);
    assert_eq!(rtas(&mut m, "get-sensor-state", &[9001, core(0)], 2)[0], WRONG);
    let set = |m: &mut board::Made, which, number, value| rtas(m, "set-indicator", &[which, number, value], 1)[0];
    // Nothing is there to be used, but the core that is there can be let go and taken again.
    assert_eq!(set(&mut m, 9003, core(1), 1), WRONG);
    assert_eq!([(9001, 0), (9003, 0), (9003, 1), (9001, 1), (9001, 0)].map(|(which, value)| set(&mut m, which, core(0), value)), [0, 0, 0, 0, WRONG]);
    // Its light, only in a place, and up to 3.
    assert_eq!([(place, 3), (place, 4), (core(0), 1)].map(|(n, value)| set(&mut m, 9002, n, value)), [0, WRONG, WRONG]);
    assert_eq!([(9001, 2), (9004, 0)].map(|(which, value)| set(&mut m, which, core(0), value)), [WRONG; 2]);
    assert_eq!(rtas(&mut m, "get-power-level", &[u32::MAX], 2), [0, 100]);
    assert_eq!(rtas(&mut m, "set-power-level", &[u32::MAX, 0], 2), [0, 100]);
    assert_eq!(rtas(&mut m, "set-power-level", &[1, 0], 2)[0], WRONG);
}

/// How many times something has gone.
#[derive(Default)]
struct Heard(AtomicU32);
impl Sink for Heard {
    fn line(&self, _: u16, _: bool) {}
    fn message(&self, _: u16, _: u64, _: u64) -> bool {
        self.0.fetch_add(1, SeqCst);
        true
    }
}

#[test]
fn a_piece_of_the_tree_is_told_step_by_step() {
    let machine = made(&wanted()).machine;
    let heard = Arc::new(Heard::default());
    let mut calls = Rtas {
        door: machine.door(),
        bridges: Vec::new(),
        lines: BTreeMap::new(),
        cards: BTreeMap::new(),
        nvram: 0,
        servers: Vec::new(),
        sources: (0, 0),
        connectors: BTreeMap::new(),
        pieces: BTreeMap::new(),
        hears: Some(heard.clone()),
        kept: Vec::new(),
        about: About::default(),
    };
    let number = Sort::Core.number(0);
    connectors(&machine, &mut calls, "more", 40, vec![number]).unwrap();
    let mut node = oxhive_engine_tables::fdt::Node::new("PowerPC@0");
    node.cells("reg", &[7]).bytes("long", vec![5; 6000]).at("inside").mark("empty");
    calls.pieces.insert(number, rtas::Piece::new(&node));
    calls.act(number, Act::Plug).unwrap();
    let memory = machine.memory();
    memory.write(0x20_0000, &number.to_be_bytes()).unwrap();
    memory.write(0x10_0000, &[0x20_0000u32, 0].map(u32::to_be_bytes).concat()).unwrap();
    let mut next = |calls: &mut Rtas| {
        calls.call("ibm,configure-connector", 0x10_0000, 2, 0x10_1000, 1).unwrap();
        let mut said = [0; 4];
        memory.read(0x10_1000, &mut said).unwrap();
        let mut area = vec![0; 4100];
        memory.read(0x20_0000, &mut area).unwrap();
        (u32::from_be_bytes(said) as i32, area)
    };
    // It has to be taken first.
    assert_eq!(next(&mut calls).0, -9003);
    calls.act(number, Act::Use).unwrap();
    calls.act(number, Act::LetGo).unwrap();
    let word = |area: &[u8], n: usize| u32::from_be_bytes(area[n..n + 4].try_into().unwrap()) as usize;
    let name = |area: &[u8]| area[word(area, 8)..].split(|b| *b == 0).next().unwrap().to_vec();
    let mut steps = Vec::new();
    for _ in 0..7 {
        let (said, area) = next(&mut calls);
        // Nothing goes out of its 4096 bytes.
        assert_eq!(area[4096..], [0; 4]);
        steps.push((said, if matches!(said, 2 | 3) { String::from_utf8(name(&area)).unwrap() } else { String::new() }, if said == 3 { word(&area, 12) } else { 0 }));
    }
    let step = |n, name: &str, len| (n, name.to_string(), len);
    assert_eq!(steps, [step(2, "PowerPC@0", 0), step(3, "long", 6000), step(3, "reg", 4), step(2, "inside", 0), step(3, "empty", 0), step(4, "", 0), step(0, "", 0)]);
    // It is ready, and asked again it begins again.
    assert_eq!(calls.connector(number).unwrap().2.state(), spapr_drc::is::READY);
    assert_eq!(next(&mut calls).0, 2);
    calls.act(number, Act::Ask).unwrap();
    calls.act(number, Act::Isolate).unwrap();
    calls.act(number, Act::GiveBack).unwrap();
    assert_eq!((heard.0.load(SeqCst), calls.pieces.len()), (1, 0));
}

#[test]
fn events_and_parameters_by_calls() {
    let mut m = made(&Wanted { uuid: [9; 16], ..wanted() });
    let masks = [spapr::class::POWER, u32::MAX];
    let ask = |m: &mut board::Made, mask, room| rtas(m, "check-exception", &[0x500, 0, mask, 0, 0x20_0000, room], 1)[0];
    assert_eq!(ask(&mut m, masks[1], 2048), 1);
    let slot = m.machine.slot("spapr").unwrap();
    for _ in 0..2 {
        m.machine.set_line(&slot, spapr::line::BUTTON, true);
        m.machine.set_line(&slot, spapr::line::BUTTON, false);
    }
    assert_eq!(ask(&mut m, masks[0], 2048), 0);
    let memory = m.machine.memory();
    let read = |at, len| {
        let mut b = vec![0; len];
        memory.read(at, &mut b).unwrap();
        b
    };
    assert_eq!((read(0x20_0000, 8), read(0x20_0000 + 96, 2)), (vec![6, 0x34, 0, 0x40, 0, 0, 0, 108], b"EP".to_vec()));
    // Only as much as there is room for.
    memory.write(0x20_0000, &[0xee; 200]).unwrap();
    assert_eq!(ask(&mut m, masks[0], 10), 0);
    let memory = m.machine.memory();
    let mut b = [0; 12];
    memory.read(0x20_0000, &mut b).unwrap();
    assert_eq!(b[9..], [0, 0xee, 0xee]);
    assert_eq!(rtas(&mut m, "event-scan", &[0, 0, 0, 0], 1), [1]);
    assert_eq!(rtas(&mut m, "check-exception", &[0], 1), [WRONG]);

    let mut get = |which, room| {
        let said = rtas(&mut m, "ibm,get-system-parameter", &[which, 0x20_0000, room], 1)[0];
        let mut b = [0; 80];
        m.machine.memory().read(0x20_0000, &mut b).unwrap();
        (said, b)
    };
    let (said, b) = get(20, 80);
    let text = b"MaxEntCap=1,DesMem=512,DesProcs=1,MaxPlatProcs=1\0";
    assert_eq!((said, &b[..2], &b[2..2 + text.len()]), (0, &(text.len() as u16).to_be_bytes()[..], &text[..]));
    assert_eq!(get(48, 80).1[..18], [&[0, 16][..], &[9; 16]].concat());
    assert_eq!((get(48, 1).0, get(7, 80).0), (-9999i32 as u32, WRONG));
    assert_eq!((rtas(&mut m, "ibm,set-system-parameter", &[20, 0], 1), rtas(&mut m, "ibm,set-system-parameter", &[21, 0], 1)), (vec![-9002i32 as u32], vec![WRONG]));
}

/// The tree that is in the memory, as nodes with their properties: path, name and bytes.
fn tree(m: &mut board::Made, at: u64) -> Vec<(String, String, Vec<u8>)> {
    let machine = m.machine.clone();
    let chance = m.again.as_mut().unwrap()(&machine).unwrap();
    let mut b = vec![0; tree::ROOM as usize];
    machine.memory().read(at, &mut b).unwrap();
    let word = |n: usize| u32::from_be_bytes(b[n..n + 4].try_into().unwrap()) as usize;
    let text = |n: usize| String::from_utf8(b[n..].split(|c| *c == 0).next().unwrap().to_vec()).unwrap();
    assert_eq!(word(0), 0xd00d_feed);
    let (mut o, names) = (word(8), word(12));
    let (mut path, mut all) = (Vec::new(), Vec::new());
    loop {
        o += 4;
        match word(o - 4) {
            1 => {
                path.push(text(o));
                o += (path.last().unwrap().len() + 4) & !3;
            }
            2 => {
                path.pop();
            }
            3 => {
                let len = word(o);
                let name = text(names + word(o + 4));
                if name == "rng-seed" {
                    assert_eq!(chance, [(at + o as u64 + 8, 32)]);
                }
                all.push((path.join("/"), name, b[o + 8..o + 8 + len].to_vec()));
                o += 8 + ((len + 3) & !3);
            }
            _ => return all,
        }
    }
}
fn of<'a>(all: &'a [(String, String, Vec<u8>)], path: &str, name: &str) -> &'a [u8] {
    &all.iter().find(|(p, n, _)| (p.as_str(), n.as_str()) == (path, name)).unwrap_or_else(|| panic!("there is no {name} in {path}")).2
}
fn cells(all: &[(String, String, Vec<u8>)], path: &str, name: &str) -> Vec<u32> {
    of(all, path, name).chunks(4).map(|c| u32::from_be_bytes(c.try_into().unwrap())).collect()
}

/// What the original program says of itself, version 10.0, with the same machine.
#[test]
fn the_tree_of_the_newest_one() {
    let mut m = made(&Wanted { uuid: [0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff], ..wanted() });
    m.buses.as_mut().unwrap().add("card", &sample::KIND, Options(vec![("addr".into(), "3".into())])).unwrap();
    m.machine.reset_all(Reset::On);
    let t = tree(&mut m, (512 << 20) - tree::ROOM);
    assert_eq!(of(&t, "", "system-id"), b"00112233-4455-6677-8899-aabbccddeeff\0");
    assert_eq!(cells(&t, "", "ibm,drc-indexes").len(), 32);
    assert!(of(&t, "", "ibm,drc-names").starts_with(b"\0\0\0\x1fPHB 0\0PHB 1\0"));
    assert!(of(&t, "/cpus", "ibm,drc-names") == b"\0\0\0\x01CPU 0\0" && of(&t, "/cpus", "ibm,drc-types") == b"\0\0\0\x01CPU\0");
    let cpu = "/cpus/PowerPC,POWER10@0";
    let long = |words: &[u32]| words.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
    let features = [0x4a00_f63f, 0xc7c0_00f0, 0x8000_0000, 0, 0x8000, 0x8000_8000, 0x8000, 0x8000_8000, 0x8000, 0xc000_0000, 0x8000, 0x8000_8000, 0x8000_8000, 0x8000_8000, 0x8000_8000, 0x8000_8000, 0x8000_8000, 0xce00, 0x8000];
    assert_eq!(of(&t, cpu, "ibm,pa-features"), long(&features));
    for (name, value) in [
        ("cpu-version", &[0x80_1200][..]),
        ("ibm,processor-radix-AP-encodings", &[0xc, 0xa000_0010, 0x2000_0015, 0x4000_001e]),
        ("ibm,segment-page-sizes", &[0xc, 0, 1, 0xc, 0, 0x10, 0x110, 1, 0x10, 1]),
        ("ibm,processor-segment-sizes", &[0x1c, 0x28, u32::MAX, u32::MAX]),
        ("ibm,pft-size", &[0, 0x16]),
        ("ibm,my-drc-index", &[0x1000_0000]),
        ("ibm,vmx", &[2]),
        ("ibm,dec-bits", &[0x38]),
    ] {
        assert_eq!(cells(&t, cpu, name), value, "{name}");
    }
    let bridge = "/pci@800000020000000";
    assert_eq!(cells(&t, bridge, "ranges"), [0x100_0000, 0, 0, 0x2000, 0, 0, 0x1_0000, 0x200_0000, 0, 0x8000_0000, 0x2000, 0x8000_0000, 0, 0x8000_0000, 0x300_0000, 0x2100, 0, 0x2100, 0, 0x100, 0]);
    let map = cells(&t, bridge, "interrupt-map");
    assert_eq!((map.len(), &map[..7], &map[7 * 7..56]), (32 * 4 * 7, &[0, 0, 0, 1, 0x1111, 0x1200, 1][..], &[0x800, 0, 0, 4, 0x1111, 0x1200, 1][..]));
    assert_eq!(cells(&t, bridge, "ibm,dma-window"), [0x8000_0000, 0, 0, 0, 0x4000_0000]);
    assert!(of(&t, bridge, "ibm,drc-names").starts_with(b"\0\0\x01\0C0\0C1\0"));
    assert_eq!((cells(&t, "/rtas", "rtas-size"), cells(&t, "/rtas", "ibm,lrdr-capacity")), (vec![0x82c], vec![0, 0x2000_0000, 0, 0x1000_0000, 1]));
    for (name, number) in [("get-time-of-day", 0x2001), ("nvram-fetch", 0x2012), ("ibm,read-pci-config", 0x2016), ("ibm,configure-connector", 0x201e), ("ibm,os-term", 0x201f)] {
        assert_eq!(cells(&t, "/rtas", name), [number], "{name}");
    }
    assert_eq!(cells(&t, "/chosen", "ibm,arch-vec-5-platform-support"), [0x1780_18c0, 0x1900_1a40]);
    assert_eq!(of(&t, "/chosen", "stdout-path"), b"/vdevice/vty@71000000\0");
    assert_eq!((cells(&t, "/vdevice/vty@71000000", "interrupts"), cells(&t, "/vdevice/nvram@71000001", "#bytes")), (vec![0x1100, 0], vec![0x1_0000]));
    assert_eq!((cells(&t, "/memory@0", "reg"), cells(&t, "/event-sources", "interrupt-ranges")), (vec![0, 0, 0, 0x2000_0000], vec![0x1000, 1, 0x1001, 1]));
    // The card, with the sizes that its BARs have, and as it was.
    let (path, _, _) = t.iter().find(|(p, n, v)| p.starts_with(bridge) && n == "ibm,my-drc-index" && v == &long(&[0x4000_0018])).unwrap();
    assert_eq!((cells(&t, path, "vendor-id"), cells(&t, path, "device-id")), (vec![0x1af4], vec![0x10ff]));
    let reg = cells(&t, path, "reg");
    assert!(reg[..5] == [0x1800, 0, 0, 0, 0] && reg.len() > 5 && reg[5..].chunks(5).all(|c| c[0] & 0xff00 == 0x1800 && c[4].is_power_of_two()), "{reg:x?}");
    assert_eq!(tree(&mut m, (512 << 20) - tree::ROOM), t);
}

#[test]
fn the_trees_of_the_older_ones() {
    let mut of_version = |name: &str, w: &Wanted| {
        let b = VERSIONS.iter().find(|b| b.is(name)).unwrap();
        let mut m = b.made(w).unwrap();
        m.machine.reset_all(Reset::On);
        tree(&mut m, w.memory.min(2 << 30) - tree::ROOM)
    };
    let t = of_version("pseries-3.0", &wanted());
    assert_eq!(cells(&t, "/pci@800000020000000", "interrupt-map")[..7], [0, 0, 0, 1, 0x1111, 0x1004, 1]);
    assert_eq!((cells(&t, "/pci@800000020000000", "ibm,pe-total-#msi"), cells(&t, "", "ibm,drc-indexes")), (vec![0x400], vec![0]));
    assert_eq!([0, 1].map(|n| cells(&t, ["/vdevice/vty@71000000", "/vdevice/nvram@71000001"][n], "interrupts")[0]), [0x1002, 0x1003]);
    let features = [0x1800_f63f, 0xc7c0_00f0, 0x8000_0000, 0, 0x8000, 0x8000_8000, 0].map(u32::to_be_bytes).concat();
    // Of this version the transactions are not there, as the original in the same case.
    assert_eq!(of(&t, "/cpus/PowerPC,POWER8@0", "ibm,pa-features")[..24], features[..24]);
    assert!(!t.iter().any(|(p, n, _)| p == "/ibm,persistent-memory" || n == "linux,pci-probe-only" || n == "ibm,dec-bits"));
    assert_eq!(cells(&t, "/interrupt-controller", "ibm,interrupt-server-ranges"), [0, 8]);

    // More than one core, with two threads each, and one that may come.
    let shape = Shape { sockets: 2, cores: 2, threads: 2, most: 8 };
    let t = of_version("pseries-10.0", &Wanted { memory: 3 << 30, cpus: 4, shape: Some(shape), cpu: Some("power9".into()), ..wanted() });
    assert_eq!(cells(&t, "/cpus", "ibm,drc-indexes"), [4, 0x1000_0000, 0x1000_0002, 0x1000_0004, 0x1000_0006]);
    let cpu = "/cpus/PowerPC,POWER9@2";
    assert_eq!((cells(&t, cpu, "ibm,ppc-interrupt-server#s"), cells(&t, cpu, "ibm,ppc-interrupt-gserver#s")), (vec![2, 3], vec![2, 0, 3, 0]));
    assert_eq!(t.iter().filter(|(p, n, _)| p.starts_with("/cpus/") && n == "reg").count(), 2);
    assert_eq!((cells(&t, "/memory@0", "reg"), cells(&t, "/memory@80000000", "reg")), (vec![0, 0, 0, 0x8000_0000], vec![0, 0x8000_0000, 0, 0x4000_0000]));
    assert_eq!((cells(&t, "/rtas", "rtas-size"), cells(&t, "/interrupt-controller", "ibm,interrupt-server-ranges")), (vec![0x89c], vec![0, 8]));
}

fn core(id: &str) -> Options {
    Options(vec![("core-id".into(), id.into())])
}

#[test]
fn cores_come_and_go() {
    let shape = Shape { sockets: 2, cores: 3, threads: 1, most: 6, ..Wanted::default().shape() };
    let mut m = made(&Wanted { cpu: Some("power8_v2.0".into()), cpus: 1, shape: Some(shape), ..wanted() });
    let kind = "power8_v2.0-spapr-cpu-core";
    let cores = m.cores.as_mut().unwrap();
    let all = cores.places();
    assert_eq!(all.iter().map(|p| (p.props[0].1, p.path.is_some())).collect::<Vec<_>>(), [(5, false), (4, false), (3, false), (2, false), (1, false), (0, true)]);
    assert!(all.iter().all(|p| p.kind == kind && p.processors == 1));
    for bad in [("power9_v2.2-spapr-cpu-core", core("1")), (kind, core("0")), (kind, core("6")), (kind, Options::default()), (kind, Options(vec![("core-id".into(), "1".into()), ("nr-threads".into(), "2".into())]))] {
        assert!(cores.plug(bad.0, "/x", &bad.1).is_err(), "{:?}", bad.1);
    }
    for id in ["1", "3"] {
        let (things, processors) = cores.plug(kind, &format!("/machine/peripheral/{id}"), &core(id)).unwrap();
        assert_eq!((things.len(), processors.len(), processors[0].lines[0].1.to_string()), (2, 1, id.to_string()));
    }
    assert!(cores.unplug(&all[5].path.clone().unwrap()).is_err());
    // This one the guest has not taken, so that it has nothing to say.
    assert_eq!((cores.unplug("/machine/peripheral/1"), cores.gone()), (Ok(true), vec!["/machine/peripheral/1".to_string()]));
    // The tree of the next start has the other, and by then it is of the guest.
    let machine = m.machine.clone();
    machine.reset_all(Reset::On);
    m.again.as_mut().unwrap()(&machine).unwrap();
    let cores = m.cores.as_mut().unwrap();
    assert_eq!(cores.gone(), Vec::<String>::new());
    assert_eq!((cores.unplug("/machine/peripheral/3"), cores.gone()), (Ok(false), vec![]));
    assert!(!cores.unplug("/machine/peripheral/3").unwrap());
    // A machine that begins again finishes it.
    machine.reset_all(Reset::On);
    assert_eq!(cores.gone(), ["/machine/peripheral/3"]);
    assert_eq!(cores.places().iter().filter(|p| p.path.is_some()).count(), 1);
    // And there is room for another one.
    cores.plug(kind, "/machine/peripheral/3", &core("3")).unwrap();
}

#[test]
fn a_card_comes_and_goes() {
    let mut m = made(&wanted());
    let machine = m.machine.clone();
    let buses = m.buses.as_mut().unwrap();
    let place = || Options(vec![("addr".into(), "4".into())]);
    let first = buses.add("first", &sample::KIND, place()).unwrap();
    machine.reset_all(Reset::On);
    assert_eq!((buses.unplug(&first), buses.gone().len()), (Ok(false), 0));
    machine.reset_all(Reset::On);
    assert!(Arc::ptr_eq(&buses.gone()[0], &first) && machine.slot("first").is_none());
    let second = buses.plug("second", &sample::KIND, place(), &mut |_| Ok(())).unwrap();
    let heard = Arc::new(Heard::default());
    let to: Arc<dyn Sink> = heard.clone();
    buses.hear(&to).unwrap();
    // The guest has not looked at it.
    assert_eq!((buses.unplug(&second), buses.gone().len()), (Ok(true), 1));
    assert!(buses.unplug(&second).is_err() && machine.slot("second").is_none());
    assert_eq!((heard.0.load(SeqCst), buses.gone().len()), (1, 0));
    // One whose other end cannot be joined leaves nothing, and its place is free.
    assert!(buses.plug("third", &sample::KIND, place(), &mut |_| Err(Refused::new("no"))).is_err());
    assert!(machine.slot("third").is_none() && buses.gone().is_empty());
    buses.plug("third", &sample::KIND, place(), &mut |_| Ok(())).unwrap();
}
