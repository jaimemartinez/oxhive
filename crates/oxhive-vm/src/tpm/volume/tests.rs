use super::*;
use std::sync::{Arc, Mutex, MutexGuard};

const SECTOR: usize = 512;

/// A drive that can lose its power: what was flushed is there, and of the rest, any part.
#[derive(Default)]
struct Drive {
    kept: Vec<u8>,
    waiting: Vec<(usize, Vec<u8>)>,
    /// How many writes and flushes still work.
    left: Option<usize>,
    flushes: usize,
}

#[derive(Clone)]
struct Shared(Arc<Mutex<Drive>>);

impl Shared {
    fn with(kept: Vec<u8>) -> Self {
        Self(Arc::new(Mutex::new(Drive { kept, ..Default::default() })))
    }

    fn new() -> Self {
        Self::with(vec![0; SIZE as usize])
    }

    fn step(&self) -> Result<MutexGuard<'_, Drive>> {
        let mut d = self.0.lock().unwrap();
        if let Some(n) = &mut d.left {
            ensure!(*n > 0, "the drive does not answer");
            *n -= 1;
        }
        Ok(d)
    }

    /// The drive after a cut in which each byte of what was not flushed is there if `keeps` says so.
    fn cut(&self, keeps: impl Fn(usize) -> bool) -> Self {
        let d = self.0.lock().unwrap();
        let mut kept = d.kept.clone();
        for (at, data) in &d.waiting {
            for (i, b) in data.iter().enumerate().filter(|(i, _)| keeps(*i)) {
                kept[at + i] = *b;
            }
        }
        Self::with(kept)
    }

    fn damage(&self, place: u64, at: usize) {
        self.0.lock().unwrap().kept[(place * PLACE) as usize + at] ^= 1;
    }
}

impl Medium for Shared {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> Result<()> {
        let (d, at) = (self.0.lock().unwrap(), at as usize);
        buf.copy_from_slice(&d.kept[at..at + buf.len()]);
        Ok(())
    }

    fn write_at(&mut self, at: u64, data: &[u8]) -> Result<()> {
        assert!(at.is_multiple_of(BLOCK as u64) && data.len().is_multiple_of(BLOCK));
        self.step()?.waiting.push((at as usize, data.to_vec()));
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        let mut d = self.step()?;
        d.flushes += 1;
        for (at, data) in std::mem::take(&mut d.waiting) {
            d.kept[at..at + data.len()].copy_from_slice(&data);
        }
        Ok(())
    }
}

fn state(n: u8) -> Vec<u8> {
    (0..5000u32).map(|i| (i as u8).wrapping_mul(7) ^ n).collect()
}

fn see(s: &Shared) -> Vec<u8> {
    look(&mut s.clone(), "a").unwrap().bytes
}

#[test]
fn what_is_saved_is_read_with_a_number_that_goes_up() {
    let s = Shared::new();
    drop(Volume::create(s.clone(), "a", "one", &[]).unwrap());
    assert_eq!(look(&mut s.clone(), "a").unwrap(), State { turn: 1, by: "one".into(), bytes: vec![] });
    for n in 0..5 {
        let (mut v, was) = Volume::open(s.clone(), "a").unwrap();
        assert_eq!(was.turn, u64::from(n) + 1);
        v.save("two", &state(n)).unwrap();
        assert!(see(&s) == state(n));
    }
    let (mut v, _) = Volume::open(s.clone(), "a").unwrap();
    v.save("two", &vec![9; LARGEST as usize]).unwrap();
    v.settle().unwrap();
    let was = see(&s);
    assert!(v.save("two", &vec![8; LARGEST as usize + 1]).is_err());
    assert!(see(&s) == was, "what does not fit changes nothing");
}

/// Of what was being written, any part may be on the drive.
#[test]
fn a_cut_leaves_the_one_of_before_or_the_new_one_whole() {
    let s = Shared::new();
    let mut v = Volume::create(s.clone(), "a", "one", &state(1)).unwrap();
    let whole = packed("a", &State { turn: 2, by: "one".into(), bytes: state(2) }).unwrap().len();
    // The first place, then the second one, each one before its flush.
    for place in 0..2 {
        s.0.lock().unwrap().left = Some(1);
        if place == 0 {
            v.save("one", &state(2)).unwrap_err();
        } else {
            v.settle().unwrap_err();
        }
        let mut seen = [0, 0];
        let mut check = |after: Shared| {
            let has = see(&after);
            let new = has == state(2);
            assert!(new || place == 0 && has == state(1));
            seen[usize::from(new)] += 1;
            // Going on from there, both places are good again.
            let (mut v, was) = Volume::open(after.clone(), "a").unwrap();
            assert!(was.bytes == has);
            let both = both(&mut after.clone(), "a").unwrap();
            assert!(both[0].is_some() && both[0] == both[1]);
            v.save("one", &state(3)).unwrap();
            assert!(see(&after) == state(3));
        };
        // The beginning and the end of the write byte by byte, and all its sectors.
        for n in (0..=whole).filter(|n| *n < 200 || n % SECTOR == 0) {
            check(s.cut(|i| i < n));
            check(s.cut(|i| i >= n));
        }
        // Some sectors and others not.
        for mask in 0..256u32 {
            check(s.cut(|i| mask >> (i / SECTOR % 8) & 1 == 1));
        }
        assert!(seen[1] > 0 && (place == 1 || seen[0] > 0), "{seen:?}");
        // The drive answers again, and what was asked for is done.
        s.0.lock().unwrap().left = None;
        if place == 0 {
            v.save("one", &state(2)).unwrap();
        } else {
            v.settle().unwrap();
        }
    }
}

/// Whatever fails in the middle, the last that was told to be kept is there.
#[test]
fn a_drive_that_fails_never_takes_back_what_was_kept() {
    for steps in 0..14 {
        let s = Shared::new();
        let mut v = Volume::create(s.clone(), "a", "one", &state(0)).unwrap();
        s.0.lock().unwrap().left = Some(steps);
        let mut told = 0;
        for n in 1..6 {
            match v.save("one", &state(n)) {
                Ok(()) => told = n,
                // It answers for a moment, and fails again.
                Err(_) => s.0.lock().unwrap().left = Some(usize::from(n)),
            }
            for after in [s.cut(|_| false), s.cut(|_| true), s.cut(|i| i < 700)] {
                let has = (0..6).find(|k| see(&after) == state(*k)).unwrap();
                assert!(has >= told && has <= n, "{steps}: it was told {told} and there is {has}");
            }
        }
    }
}

#[test]
fn one_damaged_place_loses_nothing_and_two_are_said() {
    for place in 0..2 {
        for at in [0, 10, FRONT - 1, FRONT, FRONT + 20, 4000] {
            let s = Shared::new();
            let mut v = Volume::create(s.clone(), "a", "one", &state(1)).unwrap();
            v.save("one", &state(2)).unwrap();
            v.settle().unwrap();
            s.damage(place, at);
            assert!(see(&s) == state(2));
            drop(Volume::open(s.clone(), "a").unwrap());
            s.damage(1 - place, at);
            assert!(see(&s) == state(2), "it was written again when it was opened");
            s.damage(place, at);
            let e = look(&mut s.clone(), "a").unwrap_err().to_string();
            assert!(e.contains("damaged"), "{e}");
            assert!(Volume::open(s.clone(), "a").is_err());
        }
    }
    assert!(look(&mut Shared::new(), "a").is_err(), "nothing is not an empty TPM");
}

#[test]
fn it_is_not_taken_for_that_of_another_machine_nor_of_a_later_version() {
    let s = Shared::new();
    drop(Volume::create(s.clone(), "a", "one", &state(1)).unwrap());
    let e = look(&mut s.clone(), "b").unwrap_err().to_string();
    assert!(e.contains("another machine"), "{e}");
    // Only in one place, as after a cut while it was updated.
    let head = br#"{"format":2,"more":true}"#;
    let rest = [&(head.len() as u32).to_be_bytes()[..], head].concat();
    let len = (rest.len() as u32).to_be_bytes();
    let mut text = [&MAGIC[..], &sum(&len, &rest), &len, &rest].concat();
    text.resize(BLOCK, 0);
    let mut m = s.clone();
    m.write_at(0, &text).unwrap();
    m.flush().unwrap();
    let was = s.0.lock().unwrap().kept.clone();
    let e = Volume::open(s.clone(), "a").err().unwrap().to_string();
    assert!(e.contains("later version"), "{e}");
    assert!(s.0.lock().unwrap().kept == was, "nothing is written over it");
}

/// Each change waits for the drive once before it is told, and once more later.
#[test]
fn it_waits_for_the_drive_before_it_says_that_it_is_kept() {
    let s = Shared::new();
    let mut v = Volume::create(s.clone(), "a", "one", &state(1)).unwrap();
    let flushes = || s.0.lock().unwrap().flushes;
    let was = flushes();
    v.save("one", &state(2)).unwrap();
    assert_eq!(flushes() - was, 1);
    v.settle().unwrap();
    v.settle().unwrap();
    assert_eq!(flushes() - was, 2);
}
