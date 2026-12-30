// Own
//! Writes, zeros, discards and flushes at random, beside a plain disk in memory, and the same with the power cut in the middle.

use super::*;
use crate::bytes::Bytes;
use crate::crypto::{Crypt, New, Stop};
use crate::error::code::ENOTSUP;
use crate::node::{Preallocation, Zeros};
use crate::qcow2::create::{Options, create};
use crate::raw::Raw;

const SIZE: usize = 300 * 1024;

/// What each sector may be after a cut: what it was at the last flush, and all that was asked for since.
struct Model {
    now: Vec<u8>,
    may: Vec<Vec<[u8; 512]>>,
}

impl Model {
    fn new(now: Vec<u8>) -> Self {
        let mut m = Self { may: vec![Vec::new(); now.len() / 512], now };
        m.flushed();
        m
    }

    fn sector(&self, s: usize) -> [u8; 512] {
        self.now[s * 512..][..512].try_into().unwrap()
    }

    fn flushed(&mut self) {
        for s in 0..self.may.len() {
            self.may[s] = vec![self.sector(s)];
        }
    }

    fn put(&mut self, at: usize, bytes: &[u8]) {
        self.now[at..at + bytes.len()].copy_from_slice(bytes);
        for s in at / 512..(at + bytes.len()).div_ceil(512) {
            let new = self.sector(s);
            self.may[s].push(new);
        }
    }

    fn after_cut(&self, disk: &[u8], what: &str) {
        for (s, may) in self.may.iter().enumerate() {
            let is: [u8; 512] = disk[s * 512..][..512].try_into().unwrap();
            // A write of less than a sector may be on top of any of those that were there before.
            assert!(may.contains(&is), "{what}: sector {s} has {:02x}, and could have {:02x?}", is[0], may.iter().map(|b| b[0]).collect::<Vec<_>>());
        }
    }
}

fn behind(dice: &mut Dice) -> (Arc<dyn Node>, Vec<u8>) {
    // Shorter than what is in front, and with holes.
    let mut b = vec![0; SIZE / 2];
    for s in 0..b.len() / 512 {
        if dice.n(3) != 0 {
            b[s * 512..][..512].fill(1 + dice.n(200) as u8);
        }
    }
    let raw: Arc<dyn Node> = Arc::new(Raw::new(Arc::new(Memory::from_vec(&b)), false).unwrap());
    b.resize(SIZE, 0);
    (raw, b)
}

fn open_over(m: &Arc<Memory>, write: bool, base: &Option<Arc<dyn Node>>) -> Result<Image> {
    let how = Open { write, check: false, cache: 1 << 20, unmap: true };
    Image::open(m.clone(), how, &|_| Ok(Parts { backing: base.clone(), ..Parts::default() }))
}

fn image(s: Shape, crypt: &Option<New>) -> Arc<Memory> {
    if crypt.is_none() {
        return Arc::new(Memory::from_vec(&blank(s)));
    }
    let m = Arc::new(Memory::new());
    let o = Options {
        size: s.size,
        version: s.version,
        cluster_size: 1 << s.cluster_bits,
        refcount_bits: 1 << s.order,
        lazy_refcounts: s.lazy,
        extended_l2: s.extended,
        crypt: crypt.clone(),
        ..Options::default()
    };
    create(m.clone(), None, &o).unwrap();
    m
}

/// `id`: of the secret, if it is encrypted.
fn encrypted(m: &Arc<Memory>, write: bool, base: &Option<Arc<dyn Node>>, id: Option<&str>) -> Result<Image> {
    let how = Open { write, check: false, cache: 1 << 20, unmap: true };
    Image::open(m.clone(), how, &|h| {
        let crypt = match (id, h.crypto) {
            (None, _) => None,
            (_, None) => Some(Arc::new(Crypt::old(id)?)),
            (_, Some((at, len))) => Some(Arc::new(Crypt::luks(&**m, at, len, id, &Stop::default())?)),
        };
        Ok(Parts { backing: base.clone(), crypt, ..Parts::default() })
    })
}

/// One thing at random. An error is given back only if the file failed.
fn step(i: &Image, m: &mut Model, dice: &mut Dice, whole: bool) -> Result<()> {
    let cluster = i.cluster_size().unwrap() as usize;
    let unit = if whole { 512 } else { 1 };
    let at = dice.n((SIZE / unit) as u64) as usize * unit;
    let most = if dice.n(4) == 0 { SIZE / 4 } else { 3 * cluster.min(16384) };
    let len = ((1 + dice.n((most / unit) as u64) as usize) * unit).min(SIZE - at);
    match dice.n(20) {
        0..10 => {
            let mut b = vec![dice.n(256) as u8; len];
            b[0] = dice.n(256) as u8;
            m.put(at, &b);
            i.write(at as u64, &b)
        }
        10..13 => {
            m.put(at, &vec![0; len]);
            i.zero(at as u64, len as u64, Zeros { unmap: dice.n(2) == 0, fast: false })
        }
        13 | 14 => {
            let (at, len) = (at & !511, (len & !511).max(512));
            let mut before = vec![0; len];
            i.read(at as u64, &mut before)?;
            assert_eq!(before, m.now[at..at + len], "before a discard at {at:#x}");
            i.discard(at as u64, len as u64)?;
            // Each part is as it was, or zeros.
            let mut after = vec![0; len];
            i.read(at as u64, &mut after)?;
            for (a, b) in after.chunks(512).zip(before.chunks(512)) {
                assert!(a == b || a.iter().all(|&x| x == 0), "a discard shows something else");
            }
            m.put(at, &after);
            Ok(())
        }
        15 => {
            let at = at / cluster * cluster;
            let len = cluster.min(SIZE - at);
            let b = vec![dice.n(256) as u8; len];
            match i.write_compressed(at as u64, &b) {
                Ok(()) => {
                    m.put(at, &b);
                    Ok(())
                }
                // It is only for what is not allocated.
                Err(_) if (at..at + len).step_by(512).any(|a| i.status(a as u64, 1).is_ok_and(|s| s.allocated)) => Ok(()),
                Err(e) => {
                    m.put(at, &b);
                    Err(e)
                }
            }
        }
        16 | 17 => {
            i.flush()?;
            m.flushed();
            Ok(())
        }
        _ => {
            let mut b = vec![0; len];
            i.read(at as u64, &mut b)?;
            assert_eq!(b, m.now[at..at + len], "at {at:#x}");
            Ok(())
        }
    }
}

fn shapes() -> impl Iterator<Item = Shape> {
    SHAPES.into_iter().map(|s| Shape { size: SIZE as u64, ..s })
}

#[test]
fn as_a_plain_disk() {
    for (n, shape) in shapes().enumerate() {
        for seed in 0..12 {
            let mut dice = Dice::new(seed * 100 + n as u64);
            let (base, bytes) = if seed % 2 == 0 { (None, vec![0; SIZE]) } else { Some(behind(&mut dice)).map(|(b, v)| (Some(b), v)).unwrap() };
            let file = Arc::new(Memory::from_vec(&blank(shape)));
            let mut model = Model::new(bytes);
            for _ in 0..4 {
                let i = open_over(&file, true, &base).unwrap();
                for _ in 0..60 {
                    step(&i, &mut model, &mut dice, false).unwrap_or_else(|e| panic!("{shape:?} {seed}: {e}"));
                }
                assert!(read(&i) == model.now, "{shape:?} {seed}: it reads as something else");
                i.close().unwrap();
                clean(&file, &format!("{shape:?} {seed}"));
                assert!(read(&open_over(&file, false, &base).unwrap()) == model.now, "{shape:?} {seed}: it opens as something else");
            }
        }
    }
}

#[test]
fn after_a_power_cut() {
    for (n, shape) in shapes().enumerate() {
        for seed in 0..60 {
            let mut dice = Dice::new(seed * 1000 + n as u64);
            let (base, bytes) = if seed % 2 == 0 { (None, vec![0; SIZE]) } else { Some(behind(&mut dice)).map(|(b, v)| (Some(b), v)).unwrap() };
            let file = Arc::new(Memory::from_vec(&blank(shape)));
            let mut model = Model::new(bytes);
            let i = open_over(&file, true, &base).unwrap();
            file.fail_at(file.calls() + dice.n(150));
            for _ in 0..400 {
                if step(&i, &mut model, &mut dice, true).is_err() {
                    break;
                }
            }
            drop(i);
            for cut in 0..4 {
                let left = Arc::new(file.cut(seed * 7 + cut));
                let what = format!("{shape:?} {seed} {cut}");
                if !shape.lazy {
                    let (r, said) = check(&left, Fix::No);
                    let r = r.unwrap_or_else(|e| panic!("{what}: {e}"));
                    assert!(r.corruptions + r.check_errors == 0, "{what}: {r:?} {said:#?}");
                }
                let i = open_over(&left, true, &base).unwrap_or_else(|e| panic!("{what}: {e}"));
                model.after_cut(&read(&i), &what);
                i.write(0, &[7; 512]).unwrap();
                i.close().unwrap();
                let (r, said) = check(&left, Fix::No);
                let r = r.unwrap();
                assert!(r.corruptions + r.check_errors == 0, "{what}, written again: {r:?} {said:#?}");
            }
        }
    }
}

#[test]
fn new_ones_are_right() {
    let modes = [Preallocation::Off, Preallocation::Metadata, Preallocation::Falloc, Preallocation::Full];
    for (n, preallocation) in modes.into_iter().enumerate() {
        for cluster_size in [512, 4096, 65536, 2 << 20] {
            for refcount_bits in [1, 16, 64] {
                for extended_l2 in [false, true] {
                    if extended_l2 && cluster_size < 16384 {
                        continue;
                    }
                    for size in [0, 512, 1 << 20, (5 << 20) + 512] {
                        let o = Options { size, cluster_size, refcount_bits, extended_l2, preallocation, ..Options::default() };
                        let what = format!("{n} {o:?}");
                        let file = Arc::new(Memory::new());
                        create(file.clone(), None, &o).unwrap_or_else(|e| panic!("{what}: {e}"));
                        clean(&file, &what);
                        let i = open(&file, true, false).unwrap();
                        assert_eq!(i.len(), size);
                        assert!(read(&i).iter().all(|&b| b == 0), "{what}: it is not empty");
                        if size > 0 {
                            i.write(size - 512, &[9; 512]).unwrap();
                        }
                        i.close().unwrap();
                        clean(&file, &what);
                    }
                }
            }
        }
    }
}

#[test]
fn many_at_once() {
    for shape in shapes() {
        let file = Arc::new(Memory::from_vec(&blank(shape)));
        let i = open(&file, true, false).unwrap();
        let (i, parts) = (&i, 8);
        // Each one has every eighth sector, so they meet in every cluster.
        std::thread::scope(|s| {
            for t in 0..parts {
                s.spawn(move || {
                    let mut dice = Dice::new(t as u64);
                    for round in 0..3u8 {
                        for n in 0..SIZE / 512 / parts {
                            let at = ((n * parts + t) * 512) as u64;
                            // Some put zeros beside what the others write.
                            if (t + n) % 3 == 0 {
                                i.zero(at, 512, Zeros { unmap: round == 1, fast: false }).unwrap();
                            } else {
                                i.write(at, &[t as u8 * 10 + round; 512]).unwrap();
                            }
                            if dice.n(50) == 0 {
                                i.flush().unwrap();
                            }
                        }
                    }
                });
            }
        });
        let all = read(i);
        for s in 0..SIZE / 512 / parts * parts {
            let (t, n) = (s % parts, s / parts);
            let right = if (t + n) % 3 == 0 { 0 } else { t as u8 * 10 + 2 };
            assert_eq!(all[s * 512], right, "sector {s}");
        }
        i.close().unwrap();
        clean(&file, "many at once");
        assert_eq!(i.zero(512, 1, Zeros { unmap: false, fast: true }).unwrap_err().code, ENOTSUP);
    }
}

/// Each thread has a stretch of its own, and the stretches meet in the middle of a sector, so of a cluster too. What one does must not be seen in another.
#[test]
fn many_at_random() {
    const THREADS: usize = 8;
    let id = crate::crypto::tests::secret("letmein");
    let kinds = [None, Some(New::old(Some(&id)).unwrap()), Some(New::luks(&crate::crypto::tests::wanted(&id, &[]).unwrap(), &Stop::default()).unwrap())];
    for ((n, shape), kind) in shapes().enumerate().flat_map(|s| kinds.iter().map(move |k| (s, k))) {
        for seed in 0..6 * times() {
            let mut dice = Dice::new(seed * 77 + n as u64);
            let (base, bytes) = if seed % 2 == 0 { (None, vec![0; SIZE]) } else { Some(behind(&mut dice)).map(|(b, v)| (Some(b), v)).unwrap() };
            let file = image(shape, kind);
            let open = |write| encrypted(&file, write, &base, kind.as_ref().map(|_| &id[..])).unwrap();
            let i = open(true);
            let mut plain = bytes;
            let each = SIZE / THREADS;
            let mut edges: Vec<usize> = (0..=THREADS).map(|t| (t * each + dice.n(2000) as usize).min(SIZE)).collect();
            (edges[0], edges[THREADS]) = (0, SIZE);
            std::thread::scope(|s| {
                let (mut rest, i) = (&mut plain[..], &i);
                for t in 0..THREADS {
                    let (mine, others) = rest.split_at_mut(edges[t + 1] - edges[t]);
                    rest = others;
                    let from = edges[t];
                    s.spawn(move || {
                        let mut dice = Dice::new(seed * 1000 + t as u64);
                        for _ in 0..80 {
                            let at = dice.n(mine.len() as u64) as usize;
                            let most = if dice.n(3) == 0 { mine.len() } else { 3000 };
                            let len = (1 + dice.n(most as u64) as usize).min(mine.len() - at);
                            let place = (from + at) as u64;
                            let part = &mut mine[at..at + len];
                            match dice.n(8) {
                                0..3 => {
                                    part.fill(dice.n(256) as u8);
                                    i.write(place, part).unwrap();
                                }
                                3..5 => {
                                    part.fill(0);
                                    i.zero(place, len as u64, Zeros { unmap: dice.n(2) == 0, fast: false }).unwrap();
                                }
                                5 => {
                                    // It may do nothing, or a part of it.
                                    i.discard(place, len as u64).unwrap();
                                    let mut now = vec![0; len];
                                    i.read(place, &mut now).unwrap();
                                    assert!(now.iter().zip(&*part).all(|(a, b)| a == b || *a == 0), "{shape:?} {kind:?} {seed}: a discard shows something else");
                                    part.copy_from_slice(&now);
                                }
                                6 => i.flush().unwrap(),
                                _ => {
                                    let mut now = vec![0; len];
                                    i.read(place, &mut now).unwrap();
                                    assert!(now == *part, "{shape:?} {kind:?} {seed}: thread {t} reads something else at {place:#x}");
                                }
                            }
                        }
                    });
                }
            });
            assert!(read(&i) == plain, "{shape:?} {kind:?} {seed}: it reads as something else");
            i.close().unwrap();
            clean(&file, &format!("{shape:?} {kind:?} {seed}"));
            assert!(read(&open(false)) == plain, "{shape:?} {kind:?} {seed}: it opens as something else");
        }
    }
}

#[test]
fn another_way_of_keeping_it() {
    use crate::qcow2::Change;
    let mut dice = Dice::new(5);
    let file = Arc::new(Memory::from_vec(&blank(Shape { version: 3, cluster_bits: 12, order: 4, extended: false, lazy: false, size: SIZE as u64 })));
    let mut model = Model::new(vec![0; SIZE]);
    let i = open(&file, true, false).unwrap();
    let changes = [
        Change { refcount_bits: Some(64), ..Change::default() },
        Change { refcount_bits: Some(1), ..Change::default() },
        Change { lazy_refcounts: Some(true), ..Change::default() },
        Change { refcount_bits: Some(16), version: Some(2), ..Change::default() },
        Change { version: Some(3), size: Some(SIZE as u64), ..Change::default() },
    ];
    for c in changes {
        for _ in 0..40 {
            step(&i, &mut model, &mut dice, false).unwrap();
        }
        i.amend(&c, &mut |done, all| assert!(done <= all)).unwrap_or_else(|e| panic!("{c:?}: {e}"));
        assert!(read(&i) == model.now, "{c:?}: it reads as something else");
        i.flush().unwrap();
        clean(&file, &format!("{c:?}"));
    }
    assert!(i.amend(&Change { refcount_bits: Some(3), ..Change::default() }, &mut |_, _| {}).is_err());
}

#[test]
fn the_state_of_a_machine() {
    for shape in shapes() {
        let file = Arc::new(Memory::from_vec(&blank(shape)));
        let i = open(&file, true, false).unwrap();
        i.write(0, &[1; SIZE]).unwrap();
        for n in 0..40u64 {
            i.write_state(n * 5000, &[n as u8 + 1; 5000]).unwrap();
        }
        let mut b = vec![0; 41 * 5000];
        i.read_state(0, &mut b).unwrap();
        for (n, part) in b.chunks(5000).enumerate() {
            assert!(part.iter().all(|&x| x == if n < 40 { n as u8 + 1 } else { 0 }), "{shape:?} {n}");
        }
        assert!(read(&i).iter().all(|&x| x == 1));
        // Whoever asks for the disk does not get there by any way, not even with the last byte of a request.
        let (size, state) = (i.len(), i.state_at().unwrap());
        let node: &dyn Node = &i;
        for (at, len) in [(size, 512), (size - 512, 1024), (state, 512), (state + 5000, 65536), (0, size as usize + 512), (1 << 40, 512), (u64::MAX - 100, 512), (u64::MAX - 511, 512)] {
            let mut into = vec![7; len];
            let none = Zeros::default();
            assert!(node.read(at, &mut into).is_err() && into.iter().all(|&x| x == 7), "{shape:?} {at}");
            assert!(node.write(at, &into).is_err() && node.write_through(at, &into).is_err(), "{shape:?} {at}");
            assert!(node.zero(at, len as u64, none).is_err() && node.zero(at, len as u64, Zeros { unmap: true, ..none }).is_err(), "{shape:?} {at}");
            assert!(node.discard(at, len as u64).is_err() && node.status(at, len as u64).is_err(), "{shape:?} {at}");
            #[cfg(target_os = "linux")]
            assert!([false, true].iter().all(|&w| matches!(node.straight(at, len as u64, w), crate::node::Way::Usual)), "{shape:?} {at}");
        }
        for at in [state, state + 65536, 1 << 40] {
            assert!(node.write_compressed(at, &[7; 512]).is_err() && i.write_packed(at, &[7; 100]).is_err(), "{shape:?} {at}");
        }
        assert!(read(&i).iter().all(|&x| x == 1));
        let before = b;
        let mut b = vec![0; before.len()];
        i.read_state(0, &mut b).unwrap();
        assert!(b == before, "{shape:?}: the state is another one");
        i.close().unwrap();
        clean(&file, "with a state");
    }
}

#[test]
fn clusters_of_zstd() {
    use crate::qcow2::{Options, create};
    let file = Arc::new(Memory::new());
    create(file.clone(), None, &Options { size: SIZE as u64, compression: 1, ..Options::default() }).unwrap();
    let mut dice = Dice::new(9);
    let cluster = 65536;
    // Text that repeats, one that does not take less room, and the short one at the end.
    let plain: Vec<u8> = (0..SIZE).map(|i| if i / cluster == 2 { dice.n(256) as u8 } else { (i / 100 % 7) as u8 }).collect();
    let i = open(&file, true, false).unwrap();
    for (n, b) in plain.chunks(cluster).enumerate() {
        i.write_compressed((n * cluster) as u64, b).unwrap();
    }
    assert!(i.status(0, 1).unwrap().compressed && !i.status(2 * cluster as u64, 1).unwrap().compressed);
    i.write(70000, &[9; 10]).unwrap();
    i.close().unwrap();
    clean(&file, "zstd");
    let mut right = plain;
    right[70000..70010].fill(9);
    let i = open(&file, false, false).unwrap();
    assert!(read(&i) == right);
    let mut some = [0; 700];
    i.read(1234, &mut some).unwrap();
    assert!(some == right[1234..1934]);
}

/// How many times more seeds than usual, for the long rounds.
fn times() -> u64 {
    std::env::var("OXHIVE_SEEDS").ok().and_then(|n| n.parse().ok()).unwrap_or(1)
}

/// The power goes while many write. What a flush kept is there, each other byte is one that somebody wrote after it, and the image is right.
#[test]
fn a_power_cut_among_many() {
    const THREADS: usize = 6;
    for (n, shape) in shapes().enumerate() {
        for seed in 0..12 * times() {
            let mut dice = Dice::new(seed * 131 + n as u64);
            let file = Arc::new(Memory::from_vec(&blank(shape)));
            let i = open(&file, true, false).unwrap();
            let mut plain = vec![0; SIZE];
            for _ in 0..30 {
                scribble(&i, &mut plain, &mut dice);
            }
            i.flush().unwrap();
            file.fail_at(file.calls() + dice.n(300));
            let each = SIZE / THREADS + 1;
            // Of each thread, what was written after its last flush.
            let after: Vec<Vec<(usize, usize, u8)>> = std::thread::scope(|s| {
                let mut threads = Vec::new();
                for (t, mine) in plain.chunks_mut(each).enumerate() {
                    let i = &i;
                    threads.push(s.spawn(move || {
                        let mut dice = Dice::new(seed * 1000 + t as u64);
                        let (mut now, mut after) = (mine.to_vec(), Vec::new());
                        for _ in 0..60 {
                            let at = dice.n(mine.len() as u64) as usize;
                            let most = if dice.n(3) == 0 { mine.len() } else { 3000 };
                            let len = (1 + dice.n(most as u64) as usize).min(mine.len() - at);
                            let place = (t * each + at) as u64;
                            let what = dice.n(6);
                            if what == 5 {
                                if i.flush().is_ok() {
                                    mine.copy_from_slice(&now);
                                    after.clear();
                                }
                                continue;
                            }
                            let fill = if what < 3 { 1 + dice.n(255) as u8 } else { 0 };
                            after.push((t * each + at, len, fill));
                            let part = &mut now[at..at + len];
                            let done = match what {
                                0..3 => i.write(place, &vec![fill; len]),
                                3 => i.zero(place, len as u64, Zeros { unmap: dice.n(2) == 0, fast: false }),
                                // It may do nothing, or a part of it.
                                _ => i.discard(place, len as u64).and_then(|()| i.read(place, part)),
                            };
                            if done.is_ok() && what < 4 {
                                part.fill(fill);
                            }
                        }
                        after
                    }));
                }
                threads.into_iter().map(|t| t.join().unwrap()).collect()
            });
            drop(i);
            for cut in 0..4 {
                let place = format!("{shape:?}, seed {seed}, cut {cut}");
                let left = Arc::new(file.cut(cut));
                if shape.lazy {
                    // The refcounts are made again by who opens it to write.
                    open(&left, true, false).unwrap().close().unwrap();
                }
                let (r, said) = check(&left, Fix::No);
                r.unwrap();
                let bad: Vec<_> = said.iter().filter(|s| !s.starts_with("Leaked ") && !s.starts_with("ERROR OFLAG_COPIED ")).collect();
                assert!(bad.is_empty(), "{place}: {bad:#?}");
                let is = read(&open(&left, false, false).unwrap());
                let mut right: Vec<bool> = is.iter().zip(&plain).map(|(a, b)| a == b).collect();
                for &(at, len, fill) in after.iter().flatten() {
                    for k in at..at + len {
                        right[k] |= is[k] == fill;
                    }
                }
                assert!(right.iter().all(|&r| r), "{place}: at {:?} there is what nobody wrote", right.iter().position(|&r| !r));
            }
        }
    }
}

/// What is let go is used again at once, and not only the end of the file.
#[test]
fn a_freed_cluster_is_used_again() {
    for shape in shapes().filter(|s| s.version == 3 && s.cluster_bits < 15) {
        let file = Arc::new(Memory::from_vec(&blank(shape)));
        let i = open(&file, true, false).unwrap();
        let cluster = 1usize << shape.cluster_bits;
        i.write(0, &vec![1; 8 * cluster]).unwrap();
        i.flush().unwrap();
        i.close().unwrap();
        drop(i);
        // Whoever opens it does not know yet where the free ones begin.
        let i = open(&file, true, false).unwrap();
        let len = file.len().unwrap();
        for n in 0..40 {
            i.discard((n % 8 * cluster) as u64, cluster as u64).unwrap();
            i.write((n % 8 * cluster) as u64, &vec![n as u8 + 2; cluster]).unwrap();
        }
        i.close().unwrap();
        assert!(file.len().unwrap() <= len + 2 * cluster as u64, "{shape:?}: {len} and then {}", file.len().unwrap());
        clean(&file, &format!("{shape:?}"));
    }
}

/// The same if there was another free one before it when it was let go.
#[test]
fn a_freed_cluster_waits_for_its_turn() {
    let shape = Shape { version: 3, cluster_bits: 12, order: 4, extended: false, lazy: false, size: 1 << 20 };
    let file = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&file, true, false).unwrap();
    i.write(0, &vec![1; 8 << 12]).unwrap();
    i.discard(1 << 12, 1 << 12).unwrap();
    i.close().unwrap();
    let i = open(&file, true, false).unwrap();
    let len = file.len().unwrap();
    i.discard(5 << 12, 1 << 12).unwrap();
    for c in [10, 11] {
        i.write(c << 12, &[c as u8; 4096]).unwrap();
    }
    i.close().unwrap();
    assert_eq!(file.len().unwrap(), len);
    clean(&file, "two of them");
    // Two together, that have no place before the one that was let go.
    let i = open(&file, true, false).unwrap();
    i.discard(3 << 12, 1 << 12).unwrap();
    i.close().unwrap();
    let i = open(&file, true, false).unwrap();
    i.discard(6 << 12, 2 << 12).unwrap();
    i.write(20 << 12, &[7; 8192]).unwrap();
    i.close().unwrap();
    assert_eq!(file.len().unwrap(), len);
    clean(&file, "two together");
}

/// Compressed clusters begin at any byte, also with subclusters, and snapshots count the clusters that they are in.
#[test]
fn compressed_with_subclusters_and_snapshots() {
    let shape = Shape { version: 3, cluster_bits: 14, order: 4, extended: true, lazy: false, size: SIZE as u64 };
    let mut dice = Dice::new(77);
    let file = Arc::new(Memory::from_vec(&blank(shape)));
    let i = open(&file, true, false).unwrap();
    let mut now = vec![0; SIZE];
    let mut kept = Vec::new();
    for round in 0..12 {
        for c in 0..SIZE >> 14 {
            if dice.n(3) == 0 {
                let part = &mut now[c << 14..(c + 1) << 14];
                // From very little to almost a whole cluster.
                let random = dice.n(15000) as usize;
                part.fill(c as u8);
                part[..random].iter_mut().for_each(|b| *b = dice.n(256) as u8);
                // Nothing that is there can be written again this way.
                i.discard((c << 14) as u64, 1 << 14).unwrap();
                i.write_compressed((c << 14) as u64, part).unwrap();
            }
        }
        scribble(&i, &mut now, &mut dice);
        same(&read(&i), &now, &format!("round {round}"));
        if round % 3 == 0 {
            i.snapshot_create(&format!("s{round}"), 0, 0).unwrap();
            kept.push((format!("s{round}"), now.clone()));
        } else if round % 5 == 0 {
            let s = i.snapshots().remove(0);
            i.snapshot_delete(&s.id, &s.name).unwrap();
            kept.remove(0);
        }
    }
    i.close().unwrap();
    drop(i);
    clean(&file, "compressed");
    for (name, was) in kept {
        let i = open(&file, false, false).unwrap();
        i.snapshot_open(&name).unwrap();
        same(&read(&i), &was, &name);
    }
}

/// Version 2 cannot say that something is zeros: they are written out in the disk and in every snapshot, and nobody's data is touched.
#[test]
fn an_older_version_keeps_the_snapshots() {
    use crate::qcow2::Change;
    for (backed, lazy) in [(false, false), (true, false), (true, true)] {
        let shape = Shape { version: 3, cluster_bits: 9, order: 4, extended: false, lazy, size: SIZE as u64 };
        let behind: Vec<u8> = (0..SIZE).map(|n| (n % 251) as u8 | 1).collect();
        let below = Arc::new(Memory::from_vec(&behind));
        let with = |m: &Arc<Memory>, write: bool| {
            let backing = backed.then(|| Arc::new(Raw::new(below.clone(), false).unwrap()) as Arc<dyn Node>);
            let how = Open { write, check: false, cache: 1 << 20, unmap: true };
            Image::open(m.clone(), how, &|_| Ok(Parts { backing: backing.clone(), ..Parts::default() })).unwrap()
        };
        for seed in 0..6 {
            let mut dice = Dice::new(900 + seed);
            let file = Arc::new(Memory::from_vec(&blank(shape)));
            let i = with(&file, true);
            let mut now = if backed { behind.clone() } else { vec![0; SIZE] };
            let mut kept = Vec::new();
            for round in 0..4 {
                for _ in 0..12 {
                    let at = dice.n(SIZE as u64 / 512) as usize * 512;
                    let len = ((1 + dice.n(40) as usize) * 512).min(SIZE - at);
                    let fill = 1 + dice.n(250) as u8;
                    if dice.n(2) == 0 {
                        i.write(at as u64, &vec![fill; len]).unwrap();
                        now[at..at + len].fill(fill);
                    } else {
                        // Without `unmap` the cluster stays, and a snapshot may have its data in it.
                        i.zero(at as u64, len as u64, Zeros { unmap: dice.n(2) == 0, fast: false }).unwrap();
                        now[at..at + len].fill(0);
                    }
                }
                if round < 3 {
                    i.snapshot_create(&format!("s{round}"), 0, 0).unwrap();
                    kept.push((format!("s{round}"), now.clone()));
                }
            }
            i.amend(&Change { version: Some(2), ..Change::default() }, &mut |done, all| assert!(done <= all)).unwrap();
            same(&read(&i), &now, "at once");
            i.close().unwrap();
            drop(i);
            let what = format!("backed {backed}, lazy {lazy}, seed {seed}");
            clean(&file, &what);
            let i = with(&file, false);
            assert_eq!((i.header().version, i.header().incompatible), (2, 0));
            same(&read(&i), &now, &what);
            for (name, was) in &kept {
                let i = with(&file, false);
                i.snapshot_open(name).unwrap();
                same(&read(&i), was, &format!("{what}, {name}"));
            }
        }
    }
}
