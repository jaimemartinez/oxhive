// Own
//! For the tests: a machine is asked what the original was asked, and has to answer the same.
use crate::board::{Board, Wanted};
use oxhive_engine_base::{Reset, Space};

/// What QEMU 10.0 answered in `said`, order by order: `w4 address value`, or `r4 address answer`. A number is as a processor of these sees it, with its highest byte first.
pub fn says(board: &Board, wanted: &Wanted, said: &str) {
    let mut made = board.made(wanted).unwrap();
    made.machine.reset_all(Reset::On);
    if let Some(again) = &mut made.again {
        again(&made.machine).unwrap();
    }
    let mut door = made.machine.door();
    let mut wrong = Vec::new();
    for line in said.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        let hex = |n: usize| u64::from_str_radix(words[n], 16).unwrap();
        let len: usize = words[0][1..].parse().unwrap();
        let mut b = hex(2).to_be_bytes();
        if words[0].starts_with('w') {
            door.write(Space::MEMORY, hex(1), &b[8 - len..]);
        } else {
            door.read(Space::MEMORY, hex(1), &mut b[8 - len..]);
            if u64::from_be_bytes(b) != hex(2) {
                wrong.push(format!("{line}: {:x}", u64::from_be_bytes(b)));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
