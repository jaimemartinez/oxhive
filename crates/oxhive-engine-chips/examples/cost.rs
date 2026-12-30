// Own
//! What an access costs from the exit of a processor to its answer, without the exit itself: `cargo run --release --example cost`.
use oxhive_engine_base::*;
use std::sync::Arc;
use std::time::Instant;

fn machine() -> (Arc<Machine>, Arc<Slot>) {
    let machine = Machine::new(Setup { memory: Memory::default(), held: false, nobody_in_ports: 0xff, nobody: 0xff });
    let kind = oxhive_engine_chips::KINDS.iter().find(|k| k.name == "serial").unwrap();
    // As many as a small machine has, so that there is something to look for.
    let mut first = None;
    for n in 0..24 {
        let s = machine.add(&format!("s{n}"), kind.make(&Options::default()).unwrap()).unwrap();
        machine.place(&s, 0, Some((Space::PORTS, 0x100 + n * 0x10)));
        machine.reset(&s, Reset::On);
        first.get_or_insert(s);
    }
    machine.clock.start();
    (machine, first.unwrap())
}

/// The middle one of 31 rounds, the best and the worst, in ns for each.
fn cost(name: &str, mut one: impl FnMut()) {
    const N: u32 = 200_000;
    let mut all: Vec<f64> = (0..31)
        .map(|_| {
            let begun = Instant::now();
            for _ in 0..N {
                one();
            }
            begun.elapsed().as_nanos() as f64 / f64::from(N)
        })
        .collect();
    all.sort_by(f64::total_cmp);
    println!("{name:<44} {:7.1} ns   ({:.1} to {:.1})", all[15], all[0], all[30]);
}

fn main() {
    let (machine, slot) = machine();
    let mut door = machine.door();
    let mut b = [0];
    cost("a port where nobody is", || door.read(Space::PORTS, 0x80, &mut b));
    cost("read the line status", || door.read(Space::PORTS, 0x105, &mut b));
    cost("write the scratch", || door.write(Space::PORTS, 0x107, &[1]));
    cost("write a letter that is taken at once", || door.write(Space::PORTS, 0x100, &[1]));
    cost("take its state as bytes", || drop(machine.take_one(&slot)));
    cost("the clock of the node, to compare", || {
        std::hint::black_box(Instant::now());
    });
    cost("a lock that nobody has, to compare", {
        let m = std::sync::Mutex::new(0u64);
        move || *std::hint::black_box(&m).lock().unwrap() += 1
    });
    println!("{:?}", slot.spent());
    println!("a serial port: {} bytes of state as bytes", machine.take_one(&slot).len());
}
