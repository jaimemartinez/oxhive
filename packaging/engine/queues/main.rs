// Own
//! How long a request takes in the queues: ours and those of `virtio-queue`, of rust-vmm, by turns in the same program. The guest gives chains of three pieces, as a disk has them; the device takes all that
//! there are, looks whether each piece is in the memory and in which order they come, gives them back and asks if the guest has to be told.
//!
//!     cargo run --release --manifest-path packaging/engine/queues/Cargo.toml
#[allow(dead_code)]
#[path = "../../../crates/oxhive-engine-virtio/src/queue.rs"]
mod queue;

use oxhive_engine_base::{Memory, Part};
use queue::{Chain, QueueState, Rules};
use std::hint::black_box;
use std::time::{Duration, Instant};
use virtio_queue::{Queue, QueueT};
use vm_memory::{Bytes, GuestAddress, GuestMemory, GuestMemoryMmap, Permissions};

const LEN: u64 = 4 << 20;
const SIZE: u16 = 256;
const TABLE: u64 = 0x1000;
const DRIVER: u64 = 0x3000;
const DEVICE: u64 = 0x4000;
const APART: u64 = 0x10000;
const DATA: u64 = 0x100000;
const ROUNDS: usize = 20_000;

/// What both have in their memory: `chains` requests, in the table of the queue or each one in its own.
fn fill(chains: u16, apart: bool, mut write: impl FnMut(u64, &[u8])) {
    let one = |to: u64, len: u32, flags: u16, next: u16| (u128::from(to) | u128::from(len) << 64 | u128::from(flags) << 96 | u128::from(next) << 112).to_le_bytes();
    for c in 0..chains {
        let data = DATA + u64::from(c) * 0x2000;
        let (table, first, head) = if apart { (APART + u64::from(c) * 64, 0, c) } else { (TABLE, c * 3, c * 3) };
        for (n, (to, len, flags)) in [(data, 16, 1), (data + 0x1000, 4096, 3), (data + 16, 1, 2)].into_iter().enumerate() {
            let place = first + n as u16;
            write(table + 16 * u64::from(place), &one(to, len, flags, place + 1));
        }
        if apart {
            write(TABLE + 16 * u64::from(c), &one(table, 48, 4, 0));
        }
        // The same ones each time.
        for turn in (c..SIZE).step_by(chains.into()) {
            write(DRIVER + 4 + 2 * u64::from(turn), &head.to_le_bytes());
        }
    }
}

struct Ours {
    memory: Memory,
    q: QueueState,
    rules: Rules,
    chain: Chain,
    given: Vec<(queue::Tag, u32)>,
}
impl Ours {
    fn new(chains: u16, apart: bool, event: bool) -> Ours {
        let memory = Memory::new(vec![Part { start: 0, len: LEN, file: None, read_only: false }]).unwrap();
        fill(chains, apart, |at, b| memory.write(at, b).unwrap());
        let mut q = QueueState::new(SIZE);
        (q.ready, q.table, q.driver, q.device) = (true, TABLE, DRIVER, DEVICE);
        Ours { memory, q, rules: Rules { packed: false, indirect: true, event, empty: false }, chain: Chain::default(), given: Vec::new() }
    }
    fn round(&mut self, given: u16) -> u64 {
        self.memory.store_u16(DRIVER + 2, given).unwrap();
        let mut sum = 0;
        self.given.clear();
        while self.q.take(&self.memory, self.rules, &mut self.chain).unwrap() {
            for p in self.chain.out.iter().chain(&self.chain.into) {
                sum += p.0 + u64::from(p.1);
            }
            self.given.push((self.chain.tag, 4097));
        }
        assert!(!self.q.listen(&self.memory, self.rules).unwrap());
        let before = self.q;
        self.q.give(&self.memory, self.rules, &self.given).unwrap();
        sum + u64::from(before.wants(&self.memory, self.rules, &self.q).unwrap())
    }
}

struct Theirs {
    memory: GuestMemoryMmap,
    q: Queue,
    given: Vec<u16>,
}
impl Theirs {
    fn new(chains: u16, apart: bool, event: bool) -> Theirs {
        let memory = GuestMemoryMmap::from_ranges(&[(GuestAddress(0), LEN as usize)]).unwrap();
        fill(chains, apart, |at, b| memory.write_slice(b, GuestAddress(at)).unwrap());
        let mut q = Queue::new(SIZE).unwrap();
        q.set_size(SIZE);
        q.set_desc_table_address(Some(TABLE as u32), Some(0));
        q.set_avail_ring_address(Some(DRIVER as u32), Some(0));
        q.set_used_ring_address(Some(DEVICE as u32), Some(0));
        q.set_event_idx(event);
        q.set_ready(true);
        assert!(q.is_valid(&memory));
        Theirs { memory, q, given: Vec::new() }
    }
    fn round(&mut self, given: u16) -> u64 {
        self.memory.store(given, GuestAddress(DRIVER + 2), std::sync::atomic::Ordering::Release).unwrap();
        let mut sum = 0;
        self.given.clear();
        while let Some(chain) = self.q.pop_descriptor_chain(&self.memory) {
            self.given.push(chain.head_index());
            let (mut written, mut n) = (false, 0);
            for d in chain {
                // What each device has to look at by itself.
                assert!(d.is_write_only() || !written, "the order");
                assert!(d.len() > 0 && self.memory.check_range(d.addr(), d.len() as usize, if d.is_write_only() { Permissions::Write } else { Permissions::Read }), "the memory");
                written |= d.is_write_only();
                sum += d.addr().0 + u64::from(d.len());
                n += 1;
            }
            assert_eq!(n, 3);
        }
        assert!(!self.q.enable_notification(&self.memory).unwrap());
        for head in &self.given {
            self.q.add_used(&self.memory, *head, 4097).unwrap();
        }
        sum + u64::from(self.q.needs_notification(&self.memory).unwrap())
    }
}

fn main() {
    println!("| ns for each request, the median of 9 turns (least to most) | ours | virtio-queue 0.18 |\n|---|---|---|");
    for (chains, apart, event) in [(1, false, true), (1, true, true), (32, false, true), (32, true, true), (32, true, false), (64, true, true)] {
        let mut times = [Vec::new(), Vec::new()];
        for turn in 0..9 {
            let (mut ours, mut theirs) = (Ours::new(chains, apart, event), Theirs::new(chains, apart, event));
            // By turns in which one goes first.
            for which in if turn % 2 == 0 { [0, 1] } else { [1, 0] } {
                let (mut idx, mut sum, began) = (0u16, 0u64, Instant::now());
                for _ in 0..ROUNDS {
                    idx = idx.wrapping_add(chains);
                    sum = sum.wrapping_add(if which == 0 { ours.round(idx) } else { theirs.round(idx) });
                }
                let took: Duration = began.elapsed();
                black_box(sum);
                times[which].push(took.as_nanos() as f64 / ROUNDS as f64 / f64::from(chains));
            }
        }
        let show = |t: &mut Vec<f64>| {
            t.sort_by(f64::total_cmp);
            format!("{:.1} ({:.1} to {:.1})", t[t.len() / 2], t[0], t[t.len() - 1])
        };
        let [a, b] = &mut times;
        println!("| {chains} at once, {}, {} | {} | {} |", if apart { "a table for each one" } else { "in the table of the queue" }, if event { "event index" } else { "without event index" }, show(a), show(b));
    }
}
