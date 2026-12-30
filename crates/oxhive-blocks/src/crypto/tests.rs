// Public: RFC 6070, RFC 7914, IEEE 1619-2007 (the numbers to compare with)
// Own

use super::hash::Hash;
use super::options::Wanted;
use super::slots::{Made, Place, Stop, join, split};
use super::*;
use crate::memory::Memory;
use crate::node::{Node, Preallocation, Zeros};
use crate::options::objects::{Asked, read as asked};
use crate::qcow2::Image;
use crate::qcow2::create::{Options, create as create_qcow2};
use crate::qcow2::image::{Open, Parts};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

fn hex(text: &str) -> Vec<u8> {
    let text: String = text.split_whitespace().collect();
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

/// Numbers that look random, always the same.
struct Dice(u64);

impl Dice {
    fn n(&mut self, most: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % most
    }
}

/// A new secret, and its name.
fn secret(text: &str) -> String {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let id = format!("tests-{}", LAST.fetch_add(1, Relaxed));
    let Asked::Make(w) = asked(&format!("secret,id={id},data={text}")).unwrap() else { panic!() };
    secret::add(&w).unwrap();
    id
}

fn wanted(id: &str, options: &[(&str, &str)]) -> crate::Result<Wanted> {
    Wanted::read("", &|name| match name {
        "key-secret" => Some(id.to_string()),
        "iter-time" => Some("1".into()),
        _ => options.iter().find(|o| o.0 == name).map(|o| o.1.to_string()),
    })
}

fn made(id: &str) -> Made {
    wanted(id, &[]).unwrap().make(false).unwrap()
}

fn luks(m: &Arc<Memory>, id: &str) -> crate::Result<Luks> {
    Luks::open(m.clone(), None, Some(id), true, true)
}

#[test]
fn passwords_to_keys() {
    let d = |hash: Hash, password: &str, salt: &str, rounds, len| hash.derive(password.as_bytes(), salt.as_bytes(), rounds, len, &Stop::default()).unwrap().to_vec();
    assert_eq!(d(Hash::Sha1, "password", "salt", 1, 20), hex("0c60c80f961f0e71f3a9b524af6012062fe037a6"));
    assert_eq!(d(Hash::Sha1, "password", "salt", 4096, 20), hex("4b007901b765489abead49d926f721d065a429c1"));
    assert_eq!(
        d(Hash::Sha1, "passwordPASSWORDpassword", "saltSALTsaltSALTsaltSALTsaltSALTsalt", 4096, 25),
        hex("3d2eec4fe41c849b80c8d83662c0e44a8b291a964cf2f07038")
    );
    assert_eq!(
        d(Hash::Sha256, "passwd", "salt", 1, 64),
        hex("55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc 49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783")
    );
}

#[test]
fn a_long_work_can_be_left() {
    let stop = Stop::default();
    let other = stop.clone();
    let t = std::thread::spawn(move || Hash::Sha256.derive(b"a", b"b", 1 << 30, 32, &other).map(drop));
    std::thread::sleep(std::time::Duration::from_millis(50));
    stop.stop();
    assert!(t.join().unwrap().is_err());
}

fn key(cipher: &str, mode: &str, key: &[u8]) -> Key {
    Key::new(&Spec::of_header(cipher, mode, key.len()).unwrap(), key).unwrap()
}

#[test]
fn sectors_of_the_standard() {
    let begins = |k: &Key, sector, plain: &[u8; 512], with: &str| {
        let (mut out, mut back) = ([0; 512], [0; 512]);
        k.encrypt(sector, plain, &mut out).unwrap();
        let with = hex(with);
        assert_eq!(out[..with.len()], with[..]);
        k.decrypt(sector, &mut out, &mut back).unwrap();
        assert_eq!(&back, plain);
    };
    let steps: [u8; 512] = std::array::from_fn(|i| i as u8);
    let k = key("aes", "xts-plain64", &hex("27182818284590452353602874713526 31415926535897932384626433832795"));
    begins(&k, 0, &steps, "27a7479befa1d476489f308cd4cfa6e2a96e4bbe3208ff25287dd3819616e89c");
    let k = "2718281828459045235360287471352662497757247093699959574966967627 3141592653589793238462643383279502884197169399375105820974944592";
    begins(&key("aes", "xts-plain64", &hex(k)), 0xff, &steps, "1c3b3a102f770386e4836c99e370cf9bea00803f5e482357a4ae12d414a3e63b");
}

/// All that a header may name, there and back, and each sector on its own as with others.
#[test]
fn every_cipher() {
    let mut dice = Dice(7);
    let plain: Vec<u8> = (0..8 * 512).map(|_| dice.n(256) as u8).collect();
    let mut seen = std::collections::BTreeSet::new();
    for (cipher, sizes) in [("aes", &[16, 24, 32][..]), ("serpent", &[16, 24, 32]), ("twofish", &[16, 24, 32]), ("cast5", &[16]), ("sm4", &[16])] {
        for &size in sizes {
            for mode in ["cbc-plain", "cbc-plain64", "cbc-essiv:sha256", "cbc-essiv:md5", "xts-plain", "xts-plain64", "xts-essiv:sha256", "ctr-plain64", "ecb-plain64"] {
                let bytes: Vec<u8> = (0..if mode.starts_with("xts") { size * 2 } else { size }).map(|_| dice.n(256) as u8).collect();
                let spec = match Spec::of_header(cipher, mode, bytes.len()) {
                    Ok(spec) => spec,
                    Err(_) if cipher == "cast5" && mode.starts_with("xts") => continue,
                    Err(_) if ["cast5", "sm4"].contains(&cipher) && mode.ends_with("sha256") => continue,
                    Err(e) => panic!("{cipher} {size} {mode}: {e}"),
                };
                let k = Key::new(&spec, &bytes).unwrap();
                let mut all = vec![0; plain.len()];
                k.encrypt(5, &plain, &mut all).unwrap();
                assert!(seen.insert(all.clone()), "{cipher} {size} {mode} is the same as another");
                for (i, sector) in plain.chunks(512).enumerate() {
                    let mut one = vec![0; 512];
                    k.encrypt(5 + i as u64, sector, &mut one).unwrap();
                    assert_eq!(one, all[i * 512..][..512], "{cipher} {size} {mode}");
                }
                let mut back = vec![0; plain.len()];
                k.decrypt(5, &mut all, &mut back).unwrap();
                assert!(back == plain, "{cipher} {size} {mode}");
            }
        }
    }
}

#[test]
fn split_and_joined() {
    for hash in [Hash::Md5, Hash::Sha1, Hash::Sha256, Hash::Sha512] {
        for len in [16, 32, 64] {
            let k = Hidden::random(len).unwrap();
            let mut parts = split(hash, &k).unwrap();
            assert_eq!(join(hash, &parts, len)[..], k[..]);
            parts[len * 1234] ^= 1;
            assert_ne!(join(hash, &parts, len)[..], k[..]);
        }
    }
}

fn disk(size: u64, id: &str) -> Arc<Memory> {
    let m = Arc::new(Memory::new());
    create(&*m, &made(id), size, Preallocation::Off).unwrap();
    m
}

/// Writes and reads at random, beside a plain copy.
fn exercise(n: &dyn Node, model: &mut [u8], dice: &mut Dice, times: usize) {
    for _ in 0..times {
        let at = dice.n(model.len() as u64) as usize;
        let most = if dice.n(4) == 0 { 100_000 } else { 1500 };
        let len = 1 + dice.n(most) as usize;
        let len = len.min(model.len() - at);
        match dice.n(5) {
            0 | 1 => {
                let b: Vec<u8> = (0..len).map(|_| dice.n(256) as u8).collect();
                n.write(at as u64, &b).unwrap();
                model[at..at + len].copy_from_slice(&b);
            }
            2 => {
                n.zero(at as u64, len as u64, Zeros::default()).unwrap();
                model[at..at + len].fill(0);
            }
            _ => {
                let mut b = vec![0; len];
                n.read(at as u64, &mut b).unwrap();
                assert!(b == model[at..at + len], "{len} bytes at {at}");
            }
        }
    }
}

#[test]
fn a_disk_of_luks() {
    let (id, wrong) = (secret("letmein"), secret("letmeout"));
    let size = 300 * 1024;
    let m = disk(size, &id);
    let d = luks(&m, &id).unwrap();
    assert_eq!((d.len(), d.header().payload_at()), (size, 2068480));
    d.zero(0, size, Zeros::default()).unwrap();
    let (mut model, mut dice) = (vec![0; size as usize], Dice(3));
    exercise(&d, &mut model, &mut dice, 400);
    d.flush().unwrap();
    let mut all = vec![0; size as usize];
    luks(&m, &id).unwrap().read(0, &mut all).unwrap();
    assert!(all == model);
    let e = luks(&m, &wrong).unwrap_err();
    assert_eq!((e.code, e.to_string()), (1, "Invalid password, cannot unlock any keyslot".into()));
    assert_eq!(Luks::open(m.clone(), None, None, true, false).unwrap_err().to_string(), "Parameter 'key-secret' is required for cipher");
    // Only to look at it.
    let look = Luks::open(m.clone(), None, None, false, false).unwrap();
    assert!(look.read(0, &mut [0; 512]).is_err());
    let s = look.status(0, size).unwrap();
    assert!(s.data && !s.zero && s.at.is_none());
}

#[test]
fn with_the_header_apart() {
    let id = secret("letmein");
    let (head, data) = (Arc::new(Memory::new()), Arc::new(Memory::from_vec(&[0; 8192])));
    create_apart(&*head, &wanted(&id, &[]).unwrap().make(true).unwrap()).unwrap();
    let d = Luks::open(data.clone(), Some(head.clone()), Some(&id), true, true).unwrap();
    assert_eq!(d.len(), 8192);
    d.write(700, b"something").unwrap();
    let mut b = [0; 9];
    Luks::open(data, Some(head.clone()), Some(&id), true, true).unwrap().read(700, &mut b).unwrap();
    assert_eq!(&b, b"something");
    assert_eq!(luks(&head, &id).unwrap_err().to_string(), "LUKS payload is overlapping with the header");
}

/// Every option that is not one is told, and nothing is made with less than was asked for.
#[test]
fn what_cannot_be_made() {
    let says = |o: &[(&str, &str)]| wanted("nobody", o).unwrap_err().to_string();
    assert_eq!(says(&[("cipher-alg", "aes-257")]), "Parameter 'cipher-alg' does not accept value 'aes-257'");
    assert_eq!(says(&[("cipher-alg", "3des")]), "Algorithm '3des' not supported");
    assert_eq!(says(&[("cipher-alg", "cast5-128")]), "Unsupported cipher mode xts");
    assert_eq!(says(&[("cipher-mode", "cbc"), ("ivgen-alg", "essiv"), ("ivgen-hash-alg", "sha1")]), "No AES cipher with key size 20 available");
    let much = |n: u64, ms: u64, part: u64| super::slots::scaled(n, ms, part).unwrap_err().to_string();
    assert_eq!(much(4_000_000, 2_000_000, 1), "PBKDF iterations 8000000000 larger than 4294967295: Numerical result out of range");
    assert_eq!(much(8_770_267, i64::MAX as u64, 8), "PBKDF iterations 8770267 too large to scale: Numerical result out of range");
    assert_eq!((super::slots::scaled(9, 0, 1).unwrap(), super::slots::scaled(4_000_000, 10, 8).unwrap()), (1000, 5000));
    let w = wanted("nobody", &[]).unwrap();
    assert_eq!(w.make(false).unwrap_err().to_string(), "No secret with id 'nobody'");
}

/// The power goes at each write of a change of password: one that was in use before and does not go away always opens it.
#[test]
fn no_cut_loses_the_disk() {
    let id = secret("first");
    let base = disk(4096, &id).to_vec();
    let base = &base;
    let opens = |m: &Memory, password: &str| {
        let p = Place { file: m, base: 0, len: u64::MAX };
        let h = p.header(false).expect("the header is always whole");
        h.unlock(&p, password.as_bytes(), &Stop::default()).is_ok()
    };
    // The second password goes in, and then the first one away.
    let change = |m: &Memory| -> crate::Result<()> {
        let p = Place { file: m, base: 0, len: u64::MAX };
        let mut h = p.header(false)?;
        let key = h.unlock(&p, b"first", &Stop::default())?;
        h.add(&p, 1, &key, b"second", 1)?;
        h.erase(&p, 0)
    };
    let m = Memory::from_vec(base);
    let first = m.calls();
    change(&m).unwrap();
    let last = m.calls();
    assert!(!opens(&m, "first") && opens(&m, "second"));
    for n in first..last {
        let m = Memory::from_vec(base);
        m.fail_at(n);
        assert!(change(&m).is_err(), "call {n}");
        for seed in 0..4 {
            let left = m.cut(seed);
            assert!(opens(&left, "first") || opens(&left, "second"), "call {n} of {first}..{last}, cut {seed}");
        }
    }
    let p = Place { file: &m, base: 0, len: u64::MAX };
    let mut h = p.header(false).unwrap();
    let key = h.unlock(&p, b"second", &Stop::default()).unwrap();
    assert_eq!(h.add(&p, 1, &key, b"third", 1).unwrap_err().to_string(), "Refusing to overwrite active keyslot 1 - please erase it first");
}

/// Whatever a header says, it is an error or a disk, and never more memory or time than there is.
#[test]
fn headers_that_lie() {
    let id = secret("x");
    let good = disk(4096, &id).to_vec();
    let mut dice = Dice(11);
    let extremes = [0, 1, 7, 8, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff, 4096, 0x00ac_71f3];
    for turn in 0..20_000 {
        let mut b: [u8; HEADER] = good[..HEADER].try_into().unwrap();
        for _ in 0..1 + dice.n(3) {
            let at = dice.n(HEADER as u64 / 4) as usize * 4;
            if dice.n(2) == 0 {
                let n: u32 = extremes[dice.n(extremes.len() as u64) as usize];
                b[at..at + 4].copy_from_slice(&n.to_be_bytes());
            } else {
                b[at + dice.n(4) as usize] = dice.n(256) as u8;
            }
        }
        for apart in [false, true] {
            if let Ok(h) = Header::parse(&b, apart) {
                assert!(h.spec.key_size() <= 64 && (apart || h.payload_at() >= 4096), "turn {turn}");
                h.info();
            }
        }
    }
    // Shorter than what it says that it has.
    for len in [0, 100, HEADER, 4096, 100_000] {
        assert!(luks(&Arc::new(Memory::from_vec(&good[..len])), &id).is_err());
    }
}

fn qcow2(size: u64, crypt: New, more: Options) -> Arc<Memory> {
    let m = Arc::new(Memory::new());
    create_qcow2(m.clone(), None, &Options { size, crypt: Some(crypt), ..more }).unwrap();
    m
}

fn open_qcow2(m: &Arc<Memory>, id: &str, behind: Option<Arc<dyn Node>>) -> crate::Result<Image> {
    open_qcow2_for(true, m, id, behind)
}

fn open_qcow2_for(write: bool, m: &Arc<Memory>, id: &str, behind: Option<Arc<dyn Node>>) -> crate::Result<Image> {
    let how = Open { write, check: false, cache: 1 << 20, unmap: true };
    Image::open(m.clone(), how, &|h| {
        let crypt = match h.crypto {
            Some((at, len)) => Crypt::luks(&**m, at, len, Some(id))?,
            None => Crypt::old(Some(id))?,
        };
        Ok(Parts { crypt: Some(Arc::new(crypt)), backing: behind.clone(), ..Parts::default() })
    })
}

fn shapes() -> Vec<Options> {
    let o = Options::default;
    vec![
        o(),
        Options { cluster_size: 512, ..o() },
        Options { version: 2, cluster_size: 4096, ..o() },
        Options { extended_l2: true, cluster_size: 16384, ..o() },
        Options { extended_l2: true, ..o() },
    ]
}

#[test]
fn inside_of_qcow2() {
    let id = secret("letmein");
    let luks = New::luks(&wanted(&id, &[]).unwrap()).unwrap();
    let size = 400 * 1024;
    for (n, shape) in shapes().into_iter().enumerate() {
        for crypt in [luks.clone(), New::old(Some(&id)).unwrap()] {
            let m = qcow2(size, crypt, shape.clone());
            let behind: Vec<u8> = (0..200 * 1024).map(|i| (i / 512) as u8 | 1).collect();
            let base: Option<Arc<dyn Node>> =
                (n % 2 == 1).then(|| Arc::new(crate::raw::Raw::new(Arc::new(Memory::from_vec(&behind)), false).unwrap()) as Arc<dyn Node>);
            let mut model = if base.is_some() { behind } else { Vec::new() };
            model.resize(size as usize, 0);
            let mut dice = Dice(20 + n as u64);
            for _ in 0..3 {
                let i = open_qcow2(&m, &id, base.clone()).unwrap();
                exercise(&i, &mut model, &mut dice, 150);
                // Larger, with room set apart that nobody wrote in: it reads as zeros all the same.
                let how = [Preallocation::Off, Preallocation::Metadata, Preallocation::Full][dice.n(3) as usize];
                let new = model.len() + 70 * 1024;
                i.resize(new as u64, how).unwrap();
                model.resize(new, 0);
                exercise(&i, &mut model, &mut dice, 50);
                i.close().unwrap();
            }
            let i = open_qcow2(&m, &id, base).unwrap();
            let mut all = vec![0; model.len()];
            i.read(0, &mut all).unwrap();
            assert!(all == model, "shape {n}");
            drop(i);
            // The clusters of the keys are counted, and nothing else is lost.
            let r = crate::qcow2::tests::check(&m, crate::qcow2::check::Fix::No);
            assert!(r.1.is_empty(), "shape {n}: {:?}", r.1);
        }
    }
}

/// What a machine writes is nowhere in the file.
#[test]
fn nothing_is_there_as_it_was() {
    let id = secret("letmein");
    let m = qcow2(1 << 20, New::luks(&wanted(&id, &[]).unwrap()).unwrap(), Options::default());
    let i = open_qcow2(&m, &id, None).unwrap();
    let mark = b"a mark that is easy to find in a file";
    i.write(100_000, mark).unwrap();
    i.write(65536 * 3, &mark.repeat(200)).unwrap();
    i.close().unwrap();
    let all = m.to_vec();
    assert!(!all.windows(16).any(|w| w == &mark[..16]));
    // Nor how much of a cluster is empty: only what was never set apart is.
    let i = open_qcow2(&m, &id, None).unwrap();
    assert!(i.status(65536, 512).unwrap().data);
}

/// Each thread writes its own bytes, and all of them are in the same sectors.
#[test]
fn many_in_the_same_sector() {
    let id = secret("letmein");
    let size = 64 * 1024;
    let plain = disk(size, &id);
    let inside = qcow2(size, New::luks(&wanted(&id, &[]).unwrap()).unwrap(), Options { cluster_size: 4096, ..Options::default() });
    let nodes: [Arc<dyn Node>; 2] = [Arc::new(luks(&plain, &id).unwrap()), Arc::new(open_qcow2(&inside, &id, None).unwrap())];
    for n in nodes {
        n.zero(0, size, Zeros::default()).unwrap();
        std::thread::scope(|s| {
            for t in 0..8u64 {
                let n = &n;
                s.spawn(move || {
                    let mut dice = Dice(t + 1);
                    for turn in 0..60u8 {
                        for i in 0..size / 800 {
                            n.write(i * 800 + t * 100, &[turn ^ t as u8; 100]).unwrap();
                            if dice.n(9) == 0 {
                                let mut b = [0; 100];
                                n.read(i * 800 + t * 100, &mut b).unwrap();
                                assert_eq!(b, [turn ^ t as u8; 100]);
                            }
                        }
                    }
                });
            }
        });
        let mut all = vec![0; size as usize];
        n.read(0, &mut all).unwrap();
        for (i, b) in all[..size as usize / 800 * 800].iter().enumerate() {
            assert_eq!(*b, 59 ^ (i % 800 / 100) as u8, "byte {i}");
        }
    }
}

#[test]
fn nobody_sees_a_password() {
    let id = secret("letmein");
    let made = made(&id);
    let shown = format!("{made:?} {:?} {:?}", secret::get(&id).unwrap(), wanted(&id, &[]).unwrap());
    assert!(!shown.contains("letmein") && shown.contains("***"), "{}", shown.len());
}

fn change(options: &[(&str, &str)]) -> crate::Result<Change> {
    Change::read(&|name| options.iter().find(|o| o.0 == name).map(|o| o.1.to_string()))
}

#[test]
fn changes_of_password() {
    let (one, two, three) = (secret("one"), secret("two"), secret("three"));
    let m = disk(4096, &one);
    let d = luks(&m, &one).unwrap();
    d.write(0, b"something").unwrap();
    let ask = |o: &[(&str, &str)], force| change(o).and_then(|c| d.change_keys(&c, force));
    let says = |o: &[(&str, &str)]| ask(o, false).unwrap_err().to_string();
    let (on, off) = (("state", "active"), ("state", "inactive"));
    assert_eq!(says(&[off, ("keyslot", "0")]), "Attempt to erase the only active keyslot 0 which will erase all the data in the image irreversibly - refusing operation");
    ask(&[on, ("new-secret", &two), ("iter-time", "1")], false).unwrap();
    ask(&[on, ("new-secret", &two), ("iter-time", "1"), ("keyslot", "7")], false).unwrap();
    assert_eq!(says(&[on, ("new-secret", &two), ("keyslot", "7")]), "Refusing to overwrite active keyslot 7 - please erase it first");
    assert_eq!(says(&[on, ("new-secret", &two), ("keyslot", "8")]), "Invalid keyslot 8 specified, must be between 0 and 7");
    assert_eq!(says(&[off, ("old-secret", &three)]), "No keyslots match given (old) password for erase operation");
    assert_eq!(says(&[off, ("old-secret", &two), ("keyslot", "0")]), "Given keyslot 0 doesn't contain the given old password for erase operation");
    assert_eq!(says(&[off, ("keyslot", "4")]), "Given keyslot 4 is already erased (inactive) ");
    let active = || d.header().slots.iter().map(|s| u8::from(s.active)).collect::<Vec<_>>();
    assert_eq!(active(), [1, 1, 0, 0, 0, 0, 0, 1]);
    ask(&[off, ("old-secret", &two)], false).unwrap();
    assert_eq!(active(), [1, 0, 0, 0, 0, 0, 0, 0]);
    // Over the only one there is.
    let before = m.to_vec();
    ask(&[on, ("new-secret", &three), ("iter-time", "9223372036854775807"), ("keyslot", "0")], true).unwrap_err();
    assert!(m.to_vec() == before);
    ask(&[on, ("new-secret", &three), ("iter-time", "1"), ("keyslot", "0")], true).unwrap();
    assert_eq!(active(), [1, 0, 0, 0, 0, 0, 0, 0]);
    assert!(luks(&m, &one).is_err());
    let mut b = [0; 9];
    luks(&m, &three).unwrap().read(0, &mut b).unwrap();
    assert_eq!(&b, b"something");
    ask(&[off, ("old-secret", &three)], true).unwrap();
    assert!(luks(&m, &three).is_err());
}

/// The same, with the power cut at each write.
#[test]
fn no_cut_loses_the_only_password() {
    let (one, two) = (secret("one"), secret("two"));
    let base = disk(4096, &one).to_vec();
    let change = change(&[("state", "active"), ("new-secret", &two), ("iter-time", "1"), ("keyslot", "0")]).unwrap();
    let go = |m: &Arc<Memory>| luks(m, &one).and_then(|d| d.change_keys(&change, true));
    let m = Arc::new(Memory::from_vec(&base));
    let first = m.calls();
    go(&m).unwrap();
    for n in first..m.calls() {
        let m = Arc::new(Memory::from_vec(&base));
        m.fail_at(n);
        assert!(go(&m).is_err(), "call {n}");
        for seed in 0..3 {
            let left = Arc::new(m.cut(seed));
            assert!(luks(&left, &one).is_ok() || luks(&left, &two).is_ok(), "call {n}, cut {seed}");
        }
    }
}

/// To version 2, which cannot say that a cluster is zeros: they are written encrypted, in the disk and in its snapshots, whenever the power goes.
#[test]
fn to_an_older_version_cut_at_every_write() {
    const CLUSTER: usize = 4096;
    let id = secret("letmein");
    let size = 12 * CLUSTER;
    let below: Vec<u8> = (0..size).map(|i| (i / 512) as u8 | 1).collect();
    let behind: Arc<dyn Node> = Arc::new(crate::raw::Raw::new(Arc::new(Memory::from_vec(&below)), false).unwrap());
    let luks = New::luks(&wanted(&id, &[]).unwrap()).unwrap();
    for crypt in [luks, New::old(Some(&id)).unwrap()] {
        for base in [None, Some(behind.clone())] {
            let m = qcow2(size as u64, crypt.clone(), Options { cluster_size: CLUSTER as u64, ..Options::default() });
            let i = open_qcow2(&m, &id, base.clone()).unwrap();
            let place = |c: usize| (c * CLUSTER) as u64;
            let fill = |c: usize, n: usize, with: u8| i.write(place(c), &vec![with; n * CLUSTER]).unwrap();
            let keep = Zeros { unmap: false, fast: false };
            fill(0, 6, 0xa1);
            i.zero(place(1), CLUSTER as u64, keep).unwrap();
            i.zero(place(7), 2 * CLUSTER as u64, keep).unwrap();
            i.snapshot_create("one", 1, 2).unwrap();
            fill(1, 1, 0xb2);
            i.zero(place(3), 2 * CLUSTER as u64, keep).unwrap();
            i.zero(place(10), CLUSTER as u64, keep).unwrap();
            i.close().unwrap();
            drop(i);
            let image = m.to_vec();
            let all = |m: &Arc<Memory>| {
                let i = open_qcow2_for(false, m, &id, base.clone()).unwrap();
                let (mut now, mut kept) = (vec![0; size], vec![0; size]);
                i.read(0, &mut now).unwrap();
                i.snapshot_open("1").unwrap();
                i.read(0, &mut kept).unwrap();
                (now, kept)
            };
            let was = all(&m);
            assert!(was.0[place(3) as usize..][..2 * CLUSTER].iter().all(|&b| b == 0) && was.1[place(1) as usize..][..CLUSTER].iter().all(|&b| b == 0));
            let older = crate::qcow2::Change { version: Some(2), ..Default::default() };
            for n in 0.. {
                let m = Arc::new(Memory::from_vec(&image));
                let i = open_qcow2(&m, &id, base.clone()).unwrap();
                m.fail_at(m.calls() + n);
                let done = i.amend(&older, &mut |_, _| ()).and_then(|()| i.close()).is_ok();
                for seed in 0..4 {
                    let left = Arc::new(m.cut(seed));
                    assert!(all(&left) == was, "backed {}, call {n}, cut {seed}", base.is_some());
                }
                if done {
                    assert_eq!(i.header().version, 2);
                    let (_, said) = crate::qcow2::tests::check(&m, crate::qcow2::check::Fix::No);
                    assert!(said.is_empty(), "{said:?}");
                    break;
                }
            }
        }
    }
}

/// One table for two parts of a disk: what is zeros in one, written, would be noise in the other.
#[test]
fn a_table_in_two_places_is_not_written() {
    let id = secret("letmein");
    for crypt in [New::luks(&wanted(&id, &[]).unwrap()).unwrap(), New::old(Some(&id)).unwrap()] {
        let m = qcow2(128 << 10, crypt, Options { cluster_size: 512, ..Options::default() });
        let i = open_qcow2(&m, &id, None).unwrap();
        i.write(0, &[7; 1024]).unwrap();
        i.zero(512, 512, Zeros { unmap: false, fast: false }).unwrap();
        i.close().unwrap();
        drop(i);
        let mut b = m.to_vec();
        let l1 = u64::from_be_bytes(b[40..48].try_into().unwrap()) as usize;
        b.copy_within(l1..l1 + 8, l1 + 8);
        let m = Arc::new(Memory::from_vec(&b));
        let i = open_qcow2(&m, &id, None).unwrap();
        let older = crate::qcow2::Change { version: Some(2), ..Default::default() };
        let said = i.amend(&older, &mut |_, _| ()).unwrap_err().to_string();
        assert!(said.contains("is in two places of the disk"), "{said}");
        assert_eq!(i.header().version, 3);
        let mut one = [0; 512];
        i.read(0, &mut one).unwrap();
        assert_eq!(one, [7; 512]);
    }
}
