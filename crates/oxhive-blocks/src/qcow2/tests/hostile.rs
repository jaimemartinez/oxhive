// Own
//! Images from somebody hostile: whatever they say, nothing panics, nothing takes more memory than its file justifies, and a repair ends with an image that is
//! right or says that it could not.

use super::*;
use crate::node::Preallocation;
use crate::qcow2::bitmaps::Change;

/// All that is done to an image that nobody trusts. A fuzzer can call it with anything.
pub fn all_of_it(data: &[u8]) {
    let m = Arc::new(Memory::from_vec(data));
    let _ = check(&m, Fix::No);
    if let Ok(i) = open(&m, false, false) {
        let mut b = vec![0; i.len().min(1 << 20) as usize];
        let _ = i.read(0, &mut b);
        let _ = i.bitmaps();
        for s in i.snapshots().iter().take(3) {
            if i.snapshot_open(&s.id).is_ok() {
                let _ = i.read(0, &mut b);
            }
        }
    }
    if let Ok(i) = open(&Arc::new(Memory::from_vec(data)), true, false) {
        let len = i.len();
        let _ = i.write(0, &vec![7; len.min(5000) as usize]);
        let _ = i.snapshot_create("x", 1, 2);
        if let Some(s) = i.snapshots().first() {
            let _ = i.snapshot_apply(&s.id);
            let _ = i.snapshot_delete(&s.id, &s.name);
        }
        let _ = i.bitmap_change("b", &Change::Add { granularity: Some(65536) });
        let _ = i.resize(len / 2 / 512 * 512, Preallocation::Off);
        let _ = i.resize((len / 512 * 512).saturating_add(4096).min(1 << 40), Preallocation::Off);
        let _ = i.close();
    }
    if let (Ok(r), _) = check(&m, Fix::All)
        && r.check_errors + r.corruptions + r.leaks == 0
    {
        let (again, said) = check(&m, Fix::No);
        // What cannot be mended is never said to be right.
        assert!(again.is_ok_and(|r| r.check_errors + r.corruptions + r.leaks == 0), "{said:#?}");
    }
}

#[test]
fn nothing_that_an_image_says_is_believed() {
    let rounds = std::env::var("OXHIVE_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(400);
    for (n, shape) in [SHAPES[0], SHAPES[1], SHAPES[3], SHAPES[4]].into_iter().enumerate() {
        let base = cuts::used(shape);
        let cluster = 1u64 << shape.cluster_bits;
        for round in 0..rounds {
            let mut dice = Dice::new(n as u64 * 1_000_000 + round);
            let mut b = base.clone();
            for _ in 0..1 + dice.n(4) {
                // The tables are at the beginning, and the header is worth more than the rest.
                let end = [112, cluster, 5 * cluster, b.len() as u64][dice.n(4) as usize].min(b.len() as u64);
                let at = dice.n(end) as usize;
                match dice.n(4) {
                    0 => b[at] ^= 1 << dice.n(8),
                    1 => b[at] = dice.n(256) as u8,
                    2 => {
                        let at = at & !7;
                        if let Some(b) = b.get_mut(at..at + 8) {
                            let n = [0, u64::MAX, dice.n(64) * cluster, 1 << dice.n(64), dice.n(1 << 32) << 24][dice.n(5) as usize];
                            b.copy_from_slice(&n.to_be_bytes());
                        }
                    }
                    _ => {
                        let (from, len) = (dice.n(b.len() as u64) as usize & !7, 8 << dice.n(6));
                        if from + len <= b.len() && (at & !7) + len <= b.len() {
                            b.copy_within(from..from + len, at & !7);
                        }
                    }
                }
            }
            let done = std::panic::catch_unwind(|| all_of_it(&b));
            assert!(done.is_ok(), "shape {n}, round {round}");
        }
    }
}
