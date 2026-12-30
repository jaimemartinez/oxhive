// Own
use super::*;

fn small(variables: &[&str]) -> Contents {
    Contents::with(LEAST, &variables.iter().map(|v| v.to_string()).collect::<Vec<_>>()).unwrap()
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<SpaprNvram>(&small(&[]));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<SpaprNvram>(&small(&[]), &[include_str!("states/1.hex")]);
}

#[test]
fn it_is_not_of_any_size() {
    for (len, good) in [(0, false), (LEAST - 1, false), (LEAST, true), (MOST, true), (MOST + 1, false)] {
        assert_eq!(SpaprNvram::new(Contents(vec![0; len])).is_ok(), good, "{len}");
    }
}

#[test]
fn its_variables() {
    let Contents(b) = small(&["a=1", "boot=x"]);
    assert_eq!((&b[4..11], &b[16..28]), (&b"system\0"[..], &b"a=1\0boot=x\0\0"[..]));
    assert_eq!((b[0], b[2], b[3]), (0x70, 0, 128));
    assert_eq!((b[2048], &b[2050..2057]), (0x7f, &b"\x01\x80free\0"[..]));
    // The sum of a head: 0x70, its length and its name, with what goes over the byte added.
    let sum = [0x70u16, 128].into_iter().chain(b"system".iter().map(|b| u16::from(*b))).sum::<u16>();
    assert_eq!(u16::from(b[1]), sum % 256 + sum / 256);
    assert_eq!(small(&[]).0, vec![0; LEAST]);
    let long = "x".repeat(3000);
    let Contents(b) = Contents::with(LEAST, std::slice::from_ref(&long)).unwrap();
    assert_eq!(usize::from(b[3]) * 16 + usize::from(b[2]) * 4096, 3024);
    assert!(Contents::with(LEAST, &[long.repeat(3)]).is_err());
}

#[test]
fn it_stays_after_a_reset() {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("nvram", Made::of::<SpaprNvram>(small(&[])).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space(4), 0)));
    machine.reset_all(Reset::On);
    let mut d = machine.door();
    d.write(Space(4), 0x101, b"twelve bytes");
    machine.reset_all(Reset::On);
    let mut b = [0; 12];
    d.read(Space(4), 0x101, &mut b);
    assert_eq!(&b, b"twelve bytes");
}
