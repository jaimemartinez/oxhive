// Own
use super::*;
use oxhive_engine_base::Reset;
use oxhive_engine_ccw::subchannel::{order, reg};

fn wanted(words: &[(&str, &str)], cpus: u32) -> Wanted {
    Wanted { program: "s390x", cpus, options: options(words), held: true, ..Wanted::default() }
}
fn options(words: &[(&str, &str)]) -> Options {
    Options(words.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect())
}
fn kind(name: &str) -> &'static Kind {
    oxhive_engine_virtio::KINDS.iter().find(|k| k.name == name).unwrap()
}

/// The number that a subchannel says of its device, or `None` if there is none there.
fn number(made: &board::Made, set: u8, at: u16) -> Option<u16> {
    let at = css::at(Id::new(set, at).unwrap());
    let mut door = made.machine.door();
    door.write(SPACE, at + reg::ORDER, &order::STORE.to_be_bytes());
    let mut b = [0; 4];
    door.read(SPACE, at + reg::ORDER, &mut b);
    if b[2] != 1 {
        return None;
    }
    door.read(SPACE, at + 4, &mut b);
    Some(u16::from_be_bytes([b[2], b[3]]))
}

#[test]
fn all_its_versions_are_made() {
    assert_eq!(BOARDS.len(), 25);
    assert_eq!((BOARDS[0].aliases, BOARDS[24].name), (&["s390-ccw-virtio"][..], "s390-ccw-virtio-2.9"));
    for b in &BOARDS {
        let made = b.made(&wanted(&[], 3)).unwrap();
        made.machine.reset_all(Reset::On);
        assert_eq!((made.processors.len(), made.processors[2].lines.len(), made.serials.len()), (3, 10, 1), "{}", b.name);
    }
}

#[test]
fn what_cannot_be_is_refused() {
    let no = |w: &Wanted| BOARDS[0].made(w).err().map(|e| e.to_string()).unwrap_or_default();
    assert_eq!(no(&Wanted { memory: (128 << 20) + 4096, ..wanted(&[], 1) }), "ram size must be multiples of 1 MiB");
    assert_eq!(no(&wanted(&[], 249)), "Invalid SMP CPUs 249. The max CPUs supported by machine 's390-ccw-virtio-10.0' is 248");
    assert!(no(&wanted(&[("loadparm", "123456789")], 1)).starts_with("LOADPARM"));
    assert!(no(&wanted(&[("loadparm", "a-b")], 1)).starts_with("LOADPARM"));
    assert_eq!(no(&wanted(&[("loadparm", "a.b 1")], 1)), "");
    assert_eq!(loadparm("Ab.1"), Ok([0xc1, 0xc2, 0x4b, 0xf1, 0x40, 0x40, 0x40, 0x40]));
}

#[test]
fn the_old_ones_tell_the_memory_in_bigger_pieces() {
    const GIB: u64 = 1 << 30;
    assert_eq!((pieces(4 * GIB, (5, 0)), pieces(GIB - 4 * MIB, (4, 2))), ((1, 4 * GIB), (1, GIB - 4 * MIB)));
    assert_eq!((pieces(GIB, (4, 2)), pieces(GIB + MIB, (4, 2)), pieces(4 * GIB, (2, 9))), ((2, GIB), (2, GIB), (8, 4 * GIB)));
}

#[test]
fn devices_have_the_first_number_that_is_free() {
    let mut made = BOARDS[0].made(&wanted(&[], 1)).unwrap();
    let mut buses = made.buses.take().unwrap();
    let mut add = |name: &str, words: &[(&str, &str)]| buses.add(name, kind("virtio-rng-ccw"), options(words)).map_err(|e| e.to_string());
    add("a", &[("devno", "fe.0.0001")]).unwrap();
    add("b", &[]).unwrap();
    add("c", &[]).unwrap();
    add("d", &[("devno", "fe.3.1234")]).unwrap();
    assert_eq!(add("e", &[("devno", "fe.0.0001")]).err().unwrap(), "Device fe.0.0001 already exists");
    assert_eq!(add("e", &[("devno", "fe.4.0001")]).err().unwrap(), "Invalid cssid or ssid: cssid fe, ssid 4");
    made.machine.reset_all(Reset::On);
    // By their subchannels: the first one has the number that it was given.
    assert_eq!([0, 1, 2, 3].map(|n| number(&made, 0, n)), [Some(1), Some(2), Some(3), None]);
    assert_eq!((number(&made, 3, 0), number(&made, 1, 0)), (Some(0x1234), None));
}

#[test]
fn one_that_goes_leaves_its_number_and_the_guest_is_told_of_one_that_comes() {
    let mut made = BOARDS[0].made(&wanted(&[], 1)).unwrap();
    let mut buses = made.buses.take().unwrap();
    let report = |made: &board::Made| {
        let mut b = [0; 4];
        made.machine.door().read(SPACE, SHARED + css::reg::REPORT, &mut b);
        u32::from_be_bytes(b)
    };
    let slot = buses.add("a", kind("virtio-blk-ccw"), options(&[])).unwrap();
    made.machine.reset_all(Reset::On);
    assert_eq!((number(&made, 0, 0), report(&made)), (Some(0), 0));
    made.machine.remove(&slot);
    drop(slot);
    assert_eq!(number(&made, 0, 0), None);
    let slot = buses.add("a", kind("virtio-net-ccw"), options(&[("devno", "fe.0.0000")])).unwrap();
    made.machine.reset(&slot, Reset::On);
    assert_eq!((number(&made, 0, 0), report(&made), report(&made)), (Some(0), 0x0304_0000, 0));
}

#[test]
fn consoles_and_cards() {
    let mut made = BOARDS[0].made(&Wanted { serials: Some(1), ..wanted(&[], 1) }).unwrap();
    let mut buses = made.buses.take().unwrap();
    let consoles = [&oxhive_engine_chips::sclpconsole::KIND, &oxhive_engine_chips::sclplmconsole::KIND];
    let two = buses.add("x", consoles[0], options(&[])).err().unwrap().to_string();
    assert!(two.starts_with("Multiple VT220 operator consoles are not supported"));
    buses.add("x", consoles[1], options(&[])).unwrap();
    assert!(buses.add("y", consoles[1], options(&[])).err().unwrap().to_string().starts_with("Multiple line-mode operator consoles"));
    buses.add("w", &oxhive_engine_chips::diag288::KIND, options(&[])).unwrap();
    assert!(buses.add("v", &oxhive_engine_chips::diag288::KIND, options(&[])).is_err());
    buses.add("card", kind("virtio-net-pci"), options(&[])).unwrap();
    made.machine.reset_all(Reset::On);
    let made = BOARDS[0].made(&Wanted { serials: Some(5), ..wanted(&[], 1) }).unwrap();
    assert_eq!(made.serials.len(), 2);
}

#[test]
fn the_bus_of_events_has_links_and_the_facility_the_devices() {
    for ports in [0, 1, 2] {
        let made = BOARDS[0].made(&Wanted { serials: Some(ports), ..wanted(&[], 1) }).unwrap();
        let facility = "/machine/sclp/s390-sclp-event-facility";
        let all = ["sclpquiesce", "sclp-cpu-hotplug", "sclpconsole", "sclplmconsole"];
        let bus = made.things.iter().find(|t| t.path == format!("{facility}/s390-sclp-events-bus.0")).unwrap();
        let names: Vec<_> = bus.values.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["child[0]", "child[1]", "child[2]", "child[3]"][..2 + ports]);
        for (n, name) in all.iter().enumerate() {
            assert_eq!(made.things.iter().any(|t| t.path == format!("{facility}/{name}")), n < 2 + ports, "{name}");
        }
    }
}
