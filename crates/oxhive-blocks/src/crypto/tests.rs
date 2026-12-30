// Public: RFC 6070, RFC 7914, IEEE 1619-2007 (the numbers to compare with)
// Own

use super::course::{Course, Stop};
use super::hash::Hash;
use super::options::Wanted;
use super::slots::{Made, Place, join, split};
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
pub(crate) fn secret(text: &str) -> String {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let id = format!("tests-{}", LAST.fetch_add(1, Relaxed));
    let Asked::Make(w) = asked(&format!("secret,id={id},data={text}")).unwrap() else { panic!() };
    secret::add(&w).unwrap();
    id
}

pub(crate) fn wanted(id: &str, options: &[(&str, &str)]) -> crate::Result<Wanted> {
    Wanted::read("", &|name| match name {
        "key-secret" => Some(id.to_string()),
        "iter-time" => Some("1".into()),
        _ => options.iter().find(|o| o.0 == name).map(|o| o.1.to_string()),
    })
}

fn made(id: &str) -> Made {
    wanted(id, &[]).unwrap().make(false, &Stop::default()).unwrap()
}

fn luks(m: &Arc<Memory>, id: &str) -> crate::Result<Luks> {
    Luks::open(m.clone(), None, Some(id), true, true, &Stop::default())
}

#[test]
fn passwords_to_keys() {
    let d = |hash: Hash, password: &str, salt: &str, rounds, len| hash.derive(password.as_bytes(), salt.as_bytes(), rounds, len, &Course::new(&Stop::default(), 0)).unwrap().to_vec();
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
    let t = std::thread::spawn(move || Hash::Sha256.derive(b"a", b"b", 1 << 30, 32, &Course::new(&other, 0)).map(drop));
    std::thread::sleep(std::time::Duration::from_millis(50));
    stop.stop();
    assert!(t.join().unwrap().is_err());
}

/// Opening, making and changing: whoever asked for it can take it back, and is told so in a way that is not that of a fault.
#[test]
fn what_is_stopped() {
    let (one, two) = (secret("one"), secret("two"));
    let stopped = Stop::default();
    stopped.stop();
    let m = disk(4096, &one);
    let was = m.to_vec();
    let all = |what: &str, e: crate::Error| assert_eq!(e.code, ECANCELED, "{what}: {e}");
    all("open", Luks::open(m.clone(), None, Some(&one), true, true, &stopped).unwrap_err());
    all("make", wanted(&one, &[]).unwrap().make(false, &stopped).unwrap_err());
    let d = luks(&m, &one).unwrap();
    for change in [change(&[("state", "active"), ("new-secret", &two)]), change(&[("state", "inactive"), ("old-secret", &one)])] {
        all("change", d.change_keys(&change.unwrap(), true, &stopped).unwrap_err());
    }
    assert!(m.to_vec() == was);
    let inside = qcow2(1 << 20, New::luks(&wanted(&one, &[]).unwrap(), &Stop::default()).unwrap(), Options::default());
    let header = open_qcow2(&inside, &one, None).unwrap().header();
    let (at, len) = header.crypto.unwrap();
    all("inside", Crypt::luks(&*inside, at, len, Some(&one), &stopped).unwrap_err());
    // A header that asks for the most rounds that it can: more than half an hour.
    let mut b = was;
    b[208 + 4..][..4].copy_from_slice(&u32::MAX.to_be_bytes());
    let (stop, m) = (Stop::default(), Arc::new(Memory::from_vec(&b)));
    let begun = std::time::Instant::now();
    std::thread::scope(|s| {
        let opening = s.spawn(|| Luks::open(m.clone(), None, Some(&one), true, true, &stop).unwrap_err());
        std::thread::sleep(std::time::Duration::from_millis(200));
        stop.stop();
        all("long", opening.join().unwrap());
    });
    assert!(begun.elapsed().as_secs() < 10);
}

/// Headers that ask for hours: they are left at once, whoever opens them is told, and a good disk is read, opened and changed meanwhile, however many they are.
#[test]
fn a_header_made_to_do_harm() {
    let one = secret("one");
    let one = one.as_str();
    let good = disk(1 << 20, one);
    let (slot, digest) = (208 + 4, 164);
    let bad = |places: &[usize]| {
        let mut b = good.to_vec();
        places.iter().for_each(|&at| b[at..][..4].copy_from_slice(&u32::MAX.to_be_bytes()));
        Arc::new(Memory::from_vec(&b))
    };
    let of = |f: fn(crate::crypto::Slot) -> u32| Header::parse(good.to_vec()[..HEADER].try_into().unwrap(), false).unwrap().slots.map(f)[0];
    assert_eq!(good.to_vec()[slot..][..4], of(|s| s.rounds).to_be_bytes());
    let told = Arc::new(std::sync::Mutex::new(Vec::new()));
    let hears = || {
        let told = told.clone();
        Stop::hearing(move |t| told.lock().unwrap().push(t))
    };
    let d = luks(&good, one).unwrap();
    // Only in the slot, only in the digest, and in both. The last ones, all at once.
    let files: Vec<_> = [&[slot][..], &[digest]].into_iter().chain([&[slot, digest][..]; 100]).map(bad).collect();
    let stops: Vec<_> = files.iter().map(|_| hears()).collect();
    std::thread::scope(|s| {
        let opening: Vec<_> = files.iter().zip(&stops).map(|(f, stop)| s.spawn(move || Luks::open(f.clone(), None, Some(one), true, true, stop).unwrap_err())).collect();
        let begun = std::time::Instant::now();
        while told.lock().unwrap().is_empty() {
            assert!(begun.elapsed().as_secs() < 60, "nobody is told");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        println!("told after {:?}", begun.elapsed());
        let begun = std::time::Instant::now();
        for i in 0..20 {
            d.write(i * 512, &[7; 512]).unwrap();
            d.read(i * 512, &mut [0; 512]).unwrap();
        }
        assert!(begun.elapsed().as_secs() < 2, "to read: {:?}", begun.elapsed());
        luks(&good, one).unwrap();
        println!("a good disk opened beside {} bad ones in {:?}", files.len(), begun.elapsed());
        assert!(begun.elapsed().as_secs() < 20, "to open: {:?}", begun.elapsed());
        // One that waits, and then all.
        let begun = std::time::Instant::now();
        assert!(opening.iter().all(|o| !o.is_finished()));
        stops[50].stop();
        while !opening[50].is_finished() {
            assert!(begun.elapsed().as_secs() < 10);
            std::thread::yield_now();
        }
        assert_eq!(opening.iter().filter(|o| o.is_finished()).count(), 1);
        stops.iter().for_each(Stop::stop);
        opening.into_iter().for_each(|o| assert_eq!(o.join().unwrap().code, ECANCELED));
        assert!(begun.elapsed().as_secs() < 20, "to leave: {:?}", begun.elapsed());
    });
    let told = told.lock().unwrap();
    assert!(!told.is_empty() && told.len() <= files.len() && told.iter().all(|t| t.as_secs() >= 20), "{told:?}");
}

/// Two passwords added at the same time: none is lost, and the header can be asked for meanwhile.
#[test]
fn two_changes_at_once() {
    let (one, two, three) = (secret("one"), secret("two"), secret("three"));
    let add = |id: &str| change(&[("state", "active"), ("new-secret", id), ("iter-time", "300")]).unwrap();
    let (a, b, never) = (add(&two), add(&three), Stop::default());
    let m = disk(1 << 20, &one);
    let d = luks(&m, &one).unwrap();
    let inside = qcow2(1 << 20, New::luks(&wanted(&one, &[]).unwrap(), &never).unwrap(), Options::default());
    let i = open_qcow2(&inside, &one, None).unwrap();
    std::thread::scope(|s| {
        let (d, i, never) = (&d, &i, &never);
        for c in [&a, &b] {
            s.spawn(move || d.change_keys(c, false, never).unwrap());
            s.spawn(move || i.change_keys(c, false, never).unwrap());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        let begun = std::time::Instant::now();
        d.header();
        assert!(begun.elapsed().as_millis() < 250, "{:?}", begun.elapsed());
    });
    assert_eq!(d.header().slots.iter().filter(|s| s.active).count(), 3);
    for id in [&one, &two, &three] {
        luks(&m, id).unwrap();
        open_qcow2(&inside, id, None).unwrap();
    }
    // The same one taken away twice: the second looks for it in what the first left, and it is not there.
    let away = change(&[("state", "inactive"), ("old-secret", &two)]).unwrap();
    let twice = |go: &(dyn Fn() -> crate::Result<()> + Sync)| {
        let said = std::thread::scope(|s| [s.spawn(go), s.spawn(go)].map(|t| t.join().unwrap()));
        let no: Vec<_> = said.into_iter().filter_map(|r| r.err()).map(|e| e.to_string()).collect();
        assert_eq!(no, ["No keyslots match given (old) password for erase operation"]);
    };
    twice(&|| d.change_keys(&away, false, &never));
    twice(&|| i.change_keys(&away, false, &never));
    assert!(luks(&m, &two).is_err() && open_qcow2(&inside, &two, None).is_err());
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

/// XTS around the ciphers, against a library that does it block by block.
#[test]
fn xts_as_the_library() {
    use ::cipher::KeyInit;
    fn compared<C>(name: &str, size: usize)
    where
        C: KeyInit + ::cipher::BlockCipherEncrypt + ::cipher::BlockCipherDecrypt + ::cipher::BlockSizeUser<BlockSize = ::cipher::consts::U16>,
    {
        for sector in [0, 1, 0xff, u64::from(u32::MAX) + 7, u64::MAX] {
            let k = Hidden::random(size * 2).unwrap();
            let theirs = xts_mode::Xts128::new(C::new_from_slice(&k[..size]).unwrap(), C::new_from_slice(&k[size..]).unwrap());
            let plain = Hidden::random(512).unwrap();
            let (mut a, mut b) = (plain.to_vec(), vec![0; 512]);
            theirs.encrypt_sector(&mut a, u128::from(sector).to_le_bytes().into());
            let ours = key(name, "xts-plain64", &k);
            ours.encrypt(sector, &plain, &mut b).unwrap();
            assert!(a == b, "{name} {size} {sector}");
            ours.decrypt(sector, &mut b, &mut a).unwrap();
            assert!(a == plain[..], "{name} {size} {sector}");
        }
    }
    compared::<::aes::Aes128>("aes", 16);
    compared::<::aes::Aes192>("aes", 24);
    compared::<::aes::Aes256>("aes", 32);
    [16, 24, 32].into_iter().for_each(|n| compared::<::serpent::Serpent>("serpent", n));
    [16, 24, 32].into_iter().for_each(|n| compared::<::twofish::Twofish>("twofish", n));
    compared::<::sm4::Sm4>("sm4", 16);
}

/// SM4, against others: the example of the standard (GB/T 32907, A.1), and what OpenSSL 3.5 and the kernel of Linux, which agree, make of 512 bytes with the
/// numbers 0, 1, 2... `xts` is that of IEEE 1619: with that of GB/T 17964, OpenSSL gives other bytes from the second block on.
#[test]
fn sm4_as_others_do_it() {
    let (one, two) = (hex("0123456789abcdeffedcba9876543210"), hex("00112233445566778899aabbccddeeff"));
    let mut sector = [0; 512];
    let begin: Vec<u8> = one.iter().copied().cycle().take(512).collect();
    key("sm4", "ecb-plain64", &one).encrypt(0, &begin, &mut sector).unwrap();
    assert_eq!(sector[..16], hex("681edf34d206965e86b3e94f536e4246"));
    let steps: [u8; 512] = std::array::from_fn(|i| i as u8);
    for (mode, at, first, last) in [
        ("ecb", 0, "06989c613da668ad2a8df782e1a8f96a4b910651754b5553f10cfa0c8a09e9e5", "5e22e6c782c5b0bdf160158ac77978b7"),
        ("cbc", 0, "06989c613da668ad2a8df782e1a8f96a1dc1afacd5e2d724e1226e42772a63f8", "4cadb5d1b3fa7c7a942294122ead69b8"),
        ("ctr", 0, "2676f6680dc424cb9f5c391b57d9ac255e4849e32b36ab072a82b54d84f586f3", "71c7ce407081271fb75479ed0e1b510b"),
        ("xts", 0, "f6583b6a156aeeeca2429b73bc7eb17c2db9c024c9e25b64f76b4d48db2af660", "aefd8acd8658583e12998090faa80aec"),
        ("cbc", 0xff, "c83748eb72733f36e965c9d3ebfac3e4b3c9aea92883b3cd315d123a8ca5d312", "54a706eb16c2a737c7a34fb6db4d6aff"),
        ("ctr", 0xff, "1e0854d128d4b395051f65c1bfc043b6c43a9c4984c1f35b945ce69f5fc9e02e", "ce16cbf50c481a213da0f152ed12ba1d"),
        ("xts", 0xff, "3850529a6ffe4c0e4e3d391d62a837fcf6e01b695e99270445708f0ed151f189", "2203df4982be9ba0d8d6caa3632d8b31"),
        ("cbc", 0x12_3456_789a, "98df7320d238805ebeed9268eff0845f062cb056507322e8afd46b478b32e8f6", "5f55ef668fb60886f4d96dac27233e3d"),
        ("ctr", 0x12_3456_789a, "6940477776d3ca801a6dca59368d84dbd5c9a1d70ea6402ebada923fd870d684", "22bcf5695b025d78ccaabec0b0eff42f"),
        ("xts", 0x12_3456_789a, "202e60354007195bc92abdb8360ebad435abb11bfe9521bde1761471e5e49771", "08c96805bcec27f8102de08231cbec07"),
    ] {
        let k = if mode == "xts" { [&one[..], &two].concat() } else { one.clone() };
        let k = key("sm4", &format!("{mode}-plain64"), &k);
        let mut back = [0; 512];
        k.encrypt(at, &steps, &mut sector).unwrap();
        assert!(sector[..32] == hex(first) && sector[496..] == hex(last), "{mode} {at}");
        k.decrypt(at, &mut sector, &mut back).unwrap();
        assert_eq!(back, steps, "{mode} {at}");
    }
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
    assert_eq!(Luks::open(m.clone(), None, None, true, false, &Stop::default()).unwrap_err().to_string(), "Parameter 'key-secret' is required for cipher");
    // Only to look at it.
    let look = Luks::open(m.clone(), None, None, false, false, &Stop::default()).unwrap();
    assert!(look.read(0, &mut [0; 512]).is_err());
    let s = look.status(0, size).unwrap();
    assert!(s.data && !s.zero && s.at.is_none());
}

#[test]
fn with_the_header_apart() {
    let id = secret("letmein");
    let (head, data) = (Arc::new(Memory::new()), Arc::new(Memory::from_vec(&[0; 8192])));
    create_apart(&*head, &wanted(&id, &[]).unwrap().make(true, &Stop::default()).unwrap()).unwrap();
    let d = Luks::open(data.clone(), Some(head.clone()), Some(&id), true, true, &Stop::default()).unwrap();
    assert_eq!(d.len(), 8192);
    d.write(700, b"something").unwrap();
    let mut b = [0; 9];
    Luks::open(data, Some(head.clone()), Some(&id), true, true, &Stop::default()).unwrap().read(700, &mut b).unwrap();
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
    assert_eq!(w.make(false, &Stop::default()).unwrap_err().to_string(), "No secret with id 'nobody'");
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
        h.add(&p, 1, &key, b"second", 1, &Stop::default())?;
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
    assert_eq!(h.add(&p, 1, &key, b"third", 1, &Stop::default()).unwrap_err().to_string(), "Refusing to overwrite active keyslot 1 - please erase it first");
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
            Some((at, len)) => Crypt::luks(&**m, at, len, Some(id), &Stop::default())?,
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
    let luks = New::luks(&wanted(&id, &[]).unwrap(), &Stop::default()).unwrap();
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
    let m = qcow2(1 << 20, New::luks(&wanted(&id, &[]).unwrap(), &Stop::default()).unwrap(), Options::default());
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
    let inside = qcow2(size, New::luks(&wanted(&id, &[]).unwrap(), &Stop::default()).unwrap(), Options { cluster_size: 4096, ..Options::default() });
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
    let ask = |o: &[(&str, &str)], force| change(o).and_then(|c| d.change_keys(&c, force, &Stop::default()));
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
    let go = |m: &Arc<Memory>| luks(m, &one).and_then(|d| d.change_keys(&change, true, &Stop::default()));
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

/// The passwords change, the secret goes away, the image is closed and whoever opened it lets it go, all while others read and write: they see their bytes
/// or an error, and the key is there until the last of them ends.
#[test]
fn a_key_is_there_for_whoever_uses_it() {
    const SIZE: u64 = 256 << 10;
    let right = |at: u64, b: &[u8]| b.iter().zip(at..).all(|(&b, at)| u64::from(b) == at / 512 % 251);
    for inside in [false, true] {
        let (one, two) = (secret("one"), secret("two"));
        let (add, erase) = (change(&[("state", "active"), ("new-secret", &two), ("iter-time", "1")]).unwrap(), change(&[("state", "inactive"), ("old-secret", &two)]).unwrap());
        let never = Stop::default();
        let file = if inside { qcow2(SIZE, New::luks(&wanted(&one, &[]).unwrap(), &never).unwrap(), Options { cluster_size: 4096, ..Options::default() }) } else { disk(SIZE, &one) };
        let watched = std::sync::Mutex::new(std::sync::Weak::new());
        let mut disk = None;
        let mut image = None;
        if inside {
            let how = Open { write: true, check: false, cache: 1 << 20, unmap: true };
            let i = Image::open(file.clone(), how, &|h| {
                let (at, len) = h.crypto.unwrap();
                let crypt = Crypt::luks(&*file, at, len, Some(&one), &never)?;
                *watched.lock().unwrap() = crypt.coder_of_test().watched();
                Ok(Parts { crypt: Some(Arc::new(crypt)), ..Parts::default() })
            });
            image = Some(Arc::new(i.unwrap()));
        } else {
            let d = Arc::new(luks(&file, &one).unwrap());
            *watched.lock().unwrap() = d.coder_of_test().watched();
            disk = Some(d);
        }
        let watched = watched.into_inner().unwrap();
        let node = || image.clone().map(|i| i as Arc<dyn Node>).or(disk.clone().map(|d| d as Arc<dyn Node>)).unwrap();
        let all: Vec<u8> = (0..SIZE).map(|at| (at / 512 % 251) as u8).collect();
        node().write(0, &all).unwrap();
        let nodes = [node(), node(), node(), node()];
        let (closed, end) = (std::sync::atomic::AtomicBool::new(false), std::sync::atomic::AtomicBool::new(false));
        let done = AtomicU64::new(0);
        std::thread::scope(|s| {
            for (t, n) in (0..).zip(nodes) {
                let (all, closed, end, done) = (&all, &closed, &end, &done);
                s.spawn(move || {
                    let mut dice = Dice(t + 1);
                    while !end.load(Relaxed) {
                        let (at, len) = (dice.n(SIZE - 9000), 1 + dice.n(9000));
                        let mut b = vec![0; len as usize];
                        // Asked before: it may be closed in between.
                        let went = if dice.n(2) == 0 { n.write(at, &all[at as usize..(at + len) as usize]) } else { n.read(at, &mut b).map(|()| assert!(right(at, &b), "{at} {len}")) };
                        assert!(went.is_ok() || closed.load(Relaxed), "{went:?}");
                        done.fetch_add(1, Relaxed);
                    }
                });
            }
            let more = |n: u64| {
                let until = done.load(Relaxed) + n;
                while done.load(Relaxed) < until {
                    std::thread::yield_now();
                }
            };
            secret::remove(&one);
            for _ in 0..6 {
                for c in [&add, &erase] {
                    more(20);
                    if let Some(i) = &image {
                        i.change_keys(c, false, &never).unwrap();
                    }
                    if let Some(d) = &disk {
                        d.change_keys(c, false, &never).unwrap();
                    }
                }
            }
            closed.store(true, Relaxed);
            if let Some(i) = &image {
                i.close().unwrap();
            }
            drop((image.take(), disk.take()));
            more(20);
            assert!(watched.upgrade().is_some());
            end.store(true, Relaxed);
        });
        assert!(watched.upgrade().is_none(), "somebody still has the key");
    }
}

/// Every number of a header with 0, 1, those around the right one, the largest, and with its highest bit on. What opens all the same has its data where it was, also
/// after another password is added.
#[test]
fn every_number_of_a_header() {
    let (one, two) = (secret("one"), secret("two"));
    let good = {
        let m = disk(4096, &one);
        luks(&m, &one).unwrap().write(0, &[7; 4096]).unwrap();
        m.to_vec()
    };
    let data = good.len() - 4096;
    let add = change(&[("state", "active"), ("new-secret", &two), ("iter-time", "1")]).unwrap();
    let mut places = vec![("payload", 104), ("key", 108), ("digest rounds", 164)];
    places.extend((0..8).flat_map(|i| [("state", 0), ("rounds", 4), ("at", 40), ("stripes", 44)].map(|(name, at)| (name, 208 + 48 * i + at))));
    let mut opened = 0;
    for (name, at) in places {
        let is = u32::from_be_bytes(good[at..at + 4].try_into().unwrap());
        for n in [0, 1, 7, 8, is.wrapping_sub(1), is + 1, is | 1 << 31, is ^ 1 << 31, i32::MAX as u32, i32::MAX as u32 + 1, u32::MAX] {
            let mut b = good.clone();
            b[at..at + 4].copy_from_slice(&n.to_be_bytes());
            for apart in [false, true] {
                if let Ok(h) = Header::parse(b[..HEADER].try_into().unwrap(), apart) {
                    h.info();
                }
            }
            // So many rounds would take until tomorrow.
            let stop = Stop::default();
            if name.ends_with("rounds") && n > 1 << 24 {
                stop.stop();
            }
            let m = Arc::new(Memory::from_vec(&b));
            let Ok(d) = Luks::open(m.clone(), None, Some(&one), true, true, &stop) else { continue };
            opened += 1;
            assert!(n == is || name != "key" && name != "stripes" && name != "digest rounds", "{name} at {at} with {n:#x} opens");
            // Its keys end a little before the data, which may say that it begins there.
            assert!(d.len() < 8192, "{name} {n:#x}: {}", d.len());
            d.read(0, &mut vec![0; d.len() as usize]).unwrap();
            let took = d.change_keys(&add, false, &Stop::default());
            assert!(took.is_ok() || name != "payload", "{name} {n:#x}: {took:?}");
            assert!(m.to_vec()[data..] == good[data..], "{name} at {at} with {n:#x}: the data was written over");
        }
    }
    assert!(opened > 0);
    // The place of the header inside of an image.
    let m = Memory::from_vec(&good);
    let len = good.len() as u64;
    for at in [1, 511, 512, len - 1, len - HEADER as u64, len, i64::MAX as u64, 1 << 63, u64::MAX - 600, u64::MAX] {
        assert!(Crypt::luks(&m, at, len, Some(&one), &Stop::default()).is_err(), "{at:#x}");
    }
    let c = Crypt::luks(&m, 0, len, Some(&one), &Stop::default()).unwrap();
    for room in [0, 1, HEADER as u64 - 1, HEADER as u64, 4096, 8192] {
        assert!(c.change_keys(&m, 0, room, &add, false, &Stop::default()).is_err(), "{room}");
    }
    assert!(m.to_vec() == good);
}

/// However many ask at once, what is kept afterwards has an end.
#[test]
fn what_is_kept_has_an_end() {
    let id = secret("letmein");
    let d = luks(&disk(1 << 20, &id), &id).unwrap();
    std::thread::scope(|s| {
        for t in 0..64 {
            let d = &d;
            s.spawn(move || {
                for i in 0..20 {
                    d.write(t * 4096 + i, &[1; 4096]).unwrap();
                    d.read(t * 4096, &mut [0; 8192]).unwrap();
                }
            });
        }
    });
    // At rest there are none, once the other tests have ended with theirs.
    let end = std::time::Instant::now() + std::time::Duration::from_secs(900);
    while super::buffers::kept() != (0, false) {
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(std::time::Duration::from_millis(5));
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
    let luks = New::luks(&wanted(&id, &[]).unwrap(), &Stop::default()).unwrap();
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
    for crypt in [New::luks(&wanted(&id, &[]).unwrap(), &Stop::default()).unwrap(), New::old(Some(&id)).unwrap()] {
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
