// Own
use super::*;

fn setup() -> Setup {
    Setup { numbers: vec![Sort::Core.number(0), Sort::Core.number(8), Sort::Bridge.number(1), Sort::Place.number(0x18), Sort::Memory.number(4)] }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<SpaprDrc>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<SpaprDrc>(&setup(), &[include_str!("states/1.hex")]);
}

/// All that is done one after another, and the state after each one, or what the guest is told.
fn done(sort: Sort, mut one: One, acts: &[Act]) -> (One, Vec<i32>) {
    let said = acts.iter().map(|a| match one.after(sort, *a) {
        Ok(after) => {
            one = after;
            one.state.into()
        }
        Err(e) => e,
    });
    let said = said.collect();
    (one, said)
}

#[test]
fn a_core_comes_and_goes() {
    use Act::*;
    let (one, said) = done(Sort::Core, One::empty(Sort::Core), &[Use, Plug, LetGo, Use, LetGo, Isolate, Ready, Isolate, GiveBack, Use, LetGo, Ready]);
    assert_eq!(said, [-3, 1, -3, 2, 3, -3, 4, 2, 1, 2, 3, 4]);
    let (one, said) = done(Sort::Core, one, &[Ask, Isolate, GiveBack]);
    assert_eq!((said, one), (vec![4, 2, 1], One::empty(Sort::Core)));
}

#[test]
fn a_guest_can_say_no() {
    use Act::*;
    let (one, _) = done(Sort::Core, One::empty(Sort::Core), &[Fill, Ask]);
    assert!(one.leaving());
    let (one, said) = done(Sort::Core, one, &[LetGo]);
    assert_eq!((said, one.leaving(), one.has()), (vec![4], false, true));
}

#[test]
fn a_card_leaves_when_it_is_isolated() {
    use Act::*;
    let (one, said) = done(Sort::Place, One::empty(Sort::Place), &[LetGo, Plug, Use, GiveBack, LetGo, Isolate, Ready, Isolate, LetGo, Ready, Ask]);
    assert_eq!(said, [-3, 6, -3, -3, 7, -3, 8, 6, 7, 8, 8]);
    let (one, said) = done(Sort::Place, one, &[Isolate]);
    assert_eq!((said, one.has()), (vec![6], false));
    // One that the guest never had goes at once.
    let (one, _) = done(Sort::Place, one, &[Plug, Ask]);
    assert!(!one.has());
}

#[test]
fn memory_that_nobody_asked_for_stays() {
    use Act::*;
    let (one, said) = done(Sort::Memory, One::empty(Sort::Memory), &[Fill, Isolate, Ask, Isolate]);
    assert_eq!((said, one.has()), (vec![4, -1, 4, 2], true));
}

#[test]
fn by_its_registers() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("drc", Made::of::<SpaprDrc>(setup()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    let mut door = machine.door();
    let mut read = |n: u64| {
        let mut b = [0; 4];
        door.read(Space::MEMORY, n * connector::LEN as u64, &mut b);
        One::read(u32::from_le_bytes(b))
    };
    let mut door = machine.door();
    let mut act = |n: u64, act: Act| door.write(Space::MEMORY, n * connector::LEN as u64 + connector::ACT as u64, &[act as u8]);
    act(1, Act::Fill);
    act(3, Act::Plug);
    act(4, Act::Fill);
    act(4, Act::Ask);
    let of = |state, has, leaving, light| One { state, has, leaving, light };
    assert_eq!([0, 1, 3, 4].map(&mut read), [of(1, false, false, 0), of(4, true, false, 1), of(6, true, false, 0), of(4, true, true, 1)]);
    // After a reset nothing is half done.
    machine.reset_all(Reset::On);
    assert_eq!([0, 1, 3, 4].map(&mut read), [of(1, false, false, 0), of(4, true, false, 1), of(8, true, false, 1), of(1, false, false, 0)]);
    // Only what is in a place has a light that can be changed, up to 3.
    let mut door = machine.door();
    for (n, light) in [(1u64, 2u8), (3, 2), (3, 4)] {
        door.write(Space::MEMORY, n * connector::LEN as u64 + connector::LIGHT as u64, &[light]);
    }
    assert_eq!([1, 3].map(&mut read).map(|o| o.light), [1, 2]);
}

#[test]
fn numbers_that_cannot_be() {
    for numbers in [vec![0x3000_0000], vec![0x1000_0001, 0x1000_0001], vec![0x1000_0002, 0x1000_0001]] {
        assert!(SpaprDrc::new(Setup { numbers }).is_err());
    }
}
