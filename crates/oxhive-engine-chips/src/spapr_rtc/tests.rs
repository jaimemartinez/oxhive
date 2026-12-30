// Own
use super::*;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<SpaprRtc>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<SpaprRtc>(&(), &[include_str!("states/1.hex")]);
}

#[test]
fn dates_come_and_go() {
    assert_eq!((date(0), date(951_782_400), date(1_709_251_199)), ([1970, 1, 1, 0, 0, 0], [2000, 2, 29, 0, 0, 0], [2024, 2, 29, 23, 59, 59]));
    for days in (0..190_000).step_by(17) {
        let at = days * 86400 + 12_345;
        assert_eq!(seconds(date(at)), Some(at));
    }
    for bad in [[2023, 2, 29, 0, 0, 0], [1969, 12, 31, 0, 0, 0], [2023, 13, 1, 0, 0, 0], [2023, 0, 1, 0, 0, 0], [2023, 4, 31, 0, 0, 0], [2023, 4, 0, 0, 0, 0], [2023, 4, 1, 24, 0, 0], [2023, 4, 1, 0, 60, 0], [2023, 4, 1, 0, 0, 60], [u32::MAX; 6]] {
        assert_eq!(seconds(bad), None, "{bad:?}");
    }
}

#[test]
fn it_goes_on_from_where_it_is_put() {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("rtc", Made::of::<SpaprRtc>(()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space(4), 0)));
    machine.reset_all(Reset::On);
    let mut d = machine.door();
    let new = 1_000_000_000_000_000_000u64;
    d.write(Space(4), DATE, &new.to_be_bytes());
    machine.reset_all(Reset::On);
    let mut b = [0; 8];
    d.read(Space(4), DATE, &mut b);
    // The date may be that of the node, which goes on.
    let since = u64::from_be_bytes(b) - new;
    assert!(since < 60_000_000_000, "{since}");
}
