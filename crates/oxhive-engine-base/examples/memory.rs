// Own
//! How long an access to the memory of the guest takes, in nanoseconds: the best of some rounds.
use oxhive_engine_base::{Memory, Part};
use std::hint::black_box;
use std::time::Instant;

const TIMES: u64 = 2_000_000;

fn best(name: &str, mut one: impl FnMut(u64)) {
    let ns = (0..15).map(|_| {
        let begun = Instant::now();
        (0..TIMES).for_each(&mut one);
        begun.elapsed().as_nanos() as f64 / TIMES as f64
    });
    print!(" {name}={:.3}", ns.fold(f64::MAX, f64::min));
}

fn main() {
    let part = |start, len| Part { start, len, file: None, read_only: false };
    let m = Memory::new(vec![part(0, 0xa_0000), part(0x10_0000, 0x800_0000), part(1 << 32, 0x100_0000)]).unwrap();
    m.write(0x10_0000, &[1; 0x10000]).unwrap();
    let (mut small, mut page) = ([0; 16], [0; 4096]);
    best("load", |n| _ = black_box(m.load_u32(black_box(0x10_0000 + n % 0x1000 * 8))));
    best("store", |n| _ = black_box(m.store_u32(black_box(0x10_0000 + n % 0x1000 * 8), n as u32)));
    best("read16", |n| _ = black_box(m.read(black_box(0x10_0000 + n % 0x1000 * 8), &mut small)));
    best("write16", |n| _ = black_box(m.write(black_box(0x10_0000 + n % 0x1000 * 8), &small)));
    best("read4096", |n| _ = black_box(m.read(black_box(0x10_0000 + n % 8 * 4096), &mut page)));
    println!();
}
