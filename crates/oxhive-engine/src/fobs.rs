// Public: FIDO U2F HID Protocol Specification, FIDO Alliance, April 2017
// Public: FIDO U2F Raw Message Formats, FIDO Alliance, April 2017
//! Who is at the other end of a key of USB: a real one of the node (`u2f-passthru`), or this program (`u2f-emulated`).
//!
//! What this one keeps is in the handle that it gives, closed with its secret, so that nothing has to be written for each account. Without `dir` nor files its secret ends with the program.
use crate::chars::plain;
use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::encoding::AsBigEndian;
use aws_lc_rs::rand::{self, SystemRandom};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use oxhive_engine_base::{Answer, Back, Frame, Options, Outside, Packet, Request, Token, Work};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

const PACKET: usize = 64;
/// How the description of the reports of such a key begins.
const IS_ONE: [u8; 5] = [0x06, 0xd0, 0xf1, 0x09, 0x01];

/// Who makes the other end, once there is a device for it.
pub type Other = Box<dyn FnOnce(Back) -> Box<dyn Outside>>;

/// Takes what is its own of the options, and gives who is at the other end. `None` if it is not one of these.
pub fn outside(kind: &str, options: &mut Options) -> Result<Option<Other>, String> {
    let mut take = |name: &str| {
        let was = options.text(name).map(String::from);
        options.0.retain(|(n, _)| n != name);
        was
    };
    match kind {
        "u2f-passthru" => {
            let file = real(take("hidraw"))?;
            Ok(Some(Box::new(move |back| Box::new(Real::new(file, back)))))
        }
        "u2f-emulated" => {
            let dir = take("dir");
            let files = ["cert", "privkey", "entropy", "counter"].map(&mut take);
            let secret = Secret::of(dir, files)?;
            Ok(Some(Box::new(move |_| Box::new(Emulated { chip: Chip::new(secret), left: VecDeque::new(), hears: None }))))
        }
        "usb-mtp" => crate::player::outside(options).map(Some),
        _ => Ok(None),
    }
}

fn answer(b: &[u8]) -> Answer {
    Answer::Packets([Packet { bytes: b.into(), work: Work::default() }].into())
}

// A real one.

fn is_one(name: &std::ffi::OsStr) -> bool {
    std::fs::read(Path::new("/sys/class/hidraw").join(name).join("device/report_descriptor")).is_ok_and(|d| d.starts_with(&IS_ONE))
}
fn real(path: Option<String>) -> Result<File, String> {
    let open = |p: &Path| File::options().read(true).write(true).open(p);
    if let Some(p) = path {
        let file = open(Path::new(&p)).map_err(|e| format!("Could not open '{p}': {}", plain(&e)))?;
        // It may have been named by a link.
        let is = std::fs::canonicalize(&p).ok().and_then(|p| p.file_name().map(is_one));
        return if is == Some(true) { Ok(file) } else { Err("u2f-passthru: Passed hidraw does not represent a U2F HID device".into()) };
    }
    let all = std::fs::read_dir("/sys/class/hidraw").into_iter().flatten().flatten().map(|e| e.file_name());
    all.filter(|n| is_one(n)).find_map(|n| open(&Path::new("/dev").join(n)).ok()).ok_or_else(|| "u2f-passthru: Failed to find a U2F USB device".into())
}

#[derive(Default)]
struct Asked {
    hears: Option<Token>,
    /// Came when nobody waited for it any more.
    left: Option<Answer>,
    /// Its device is not in the machine any more.
    over: bool,
}
struct Real {
    file: Arc<File>,
    asked: Arc<(Mutex<Asked>, Condvar)>,
}
fn lock(m: &Mutex<Asked>) -> MutexGuard<'_, Asked> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
impl Real {
    fn new(file: File, back: Back) -> Real {
        let me = Real { file: Arc::new(file), asked: Arc::default() };
        let (file, asked) = (me.file.clone(), me.asked.clone());
        std::thread::spawn(move || {
            loop {
                let mut a = lock(&asked.0);
                // Nobody reads it before the guest asks for something.
                while a.hears.is_none() || a.left.is_some() {
                    if a.over {
                        return;
                    }
                    a = asked.1.wait(a).unwrap_or_else(|e| e.into_inner());
                }
                drop(a);
                let mut b = [0; PACKET];
                let (what, over) = match (&*file).read(&mut b) {
                    Ok(PACKET) => (answer(&b), false),
                    Ok(n) if n != 0 => continue,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    _ => (Answer::Failed, true),
                };
                let mut a = lock(&asked.0);
                match a.hears.take() {
                    Some(token) => {
                        drop(a);
                        back.answer(token, what);
                    }
                    None => a.left = Some(what),
                }
                if over {
                    return;
                }
            }
        });
        me
    }
}
impl Drop for Real {
    fn drop(&mut self) {
        let mut a = lock(&self.asked.0);
        a.over = true;
        a.hears = None;
        drop(a);
        self.asked.1.notify_all();
    }
}
impl Outside for Real {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        match what {
            Request::Hear { .. } => {
                let mut a = lock(&self.asked.0);
                if let Some(left) = a.left.take() {
                    return Some(left);
                }
                a.hears = Some(token);
                drop(a);
                self.asked.1.notify_all();
                None
            }
            Request::Transmit { bytes: Frame::Own(b), .. } => {
                // Its reports have no number: 0 goes first.
                let all = [&[0][..], &b].concat();
                Some(match (&*self.file).write(&all) {
                    Ok(n) if n == all.len() => Answer::Done,
                    _ => Answer::Failed,
                })
            }
            what if !what.is_work() => None,
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        lock(&self.asked.0).hears.take_if(|t| *t == token);
    }
}

// This program.

struct Emulated {
    chip: Chip,
    left: VecDeque<[u8; PACKET]>,
    hears: Option<Token>,
}
/// Nobody takes more than this without reading.
const LEFT: usize = 256;

impl Outside for Emulated {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        match what {
            Request::Hear { .. } => {
                let first = self.left.pop_front();
                self.hears = if first.is_none() { Some(token) } else { None };
                first.map(|b| answer(&b))
            }
            Request::Transmit { bytes: Frame::Own(b), .. } => {
                if let Ok(b) = <&[u8; PACKET]>::try_from(&b[..])
                    && self.left.len() < LEFT
                {
                    self.left.extend(self.chip.takes(b));
                }
                Some(Answer::Done)
            }
            what if !what.is_work() => None,
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        self.hears.take_if(|t| *t == token);
    }
}

/// What makes a key be that one and not another.
struct Secret {
    /// Closes the handles.
    closes: LessSafeKey,
    /// Of its maker: what it signs a new account with, and its certificate.
    maker: EcdsaKeyPair,
    certificate: Vec<u8>,
    /// How many times it has been used, and where that is written.
    counter: u32,
    file: Option<File>,
}

/// The bytes of the first thing of a file of PEM.
fn pem(text: &str) -> Option<Vec<u8>> {
    let inside: String = text.lines().map(str::trim).skip_while(|l| !l.starts_with("-----BEGIN")).skip(1).take_while(|l| !l.starts_with("-----END")).collect();
    STANDARD.decode(inside).ok().filter(|b| !b.is_empty())
}
fn closing(entropy: &[u8]) -> Option<LessSafeKey> {
    let secret = digest(&SHA256, &[&b"oxhive u2f handles\0"[..], entropy].concat());
    UnboundKey::new(&AES_256_GCM, secret.as_ref()).ok().map(LessSafeKey::new)
}

impl Secret {
    fn of(dir: Option<String>, files: [Option<String>; 4]) -> Result<Secret, String> {
        let bad = || "u2f-emulated: Failed to setup the key".to_string();
        let paths: Vec<PathBuf> = files.into_iter().flatten().map(PathBuf::from).collect();
        let paths = match (paths.len(), dir) {
            (4, _) => paths,
            (0, None) => return Secret::for_now().ok_or_else(bad),
            (0, Some(dir)) => ["certificate.pem", "private-key.pem", "entropy", "counter"].map(|n| Path::new(&dir).join(n)).into(),
            _ => return Err("u2f-emulated: cert, priv, entropy and counter parameters must be provided to manually configure the emulated device".into()),
        };
        Secret::read(&paths).ok_or_else(bad)
    }
    fn read(paths: &[PathBuf]) -> Option<Secret> {
        let [certificate, private, entropy, counter] = paths else { return None };
        let certificate = pem(&std::fs::read_to_string(certificate).ok()?)?;
        let maker = EcdsaKeyPair::from_private_key_der(&ECDSA_P256_SHA256_ASN1_SIGNING, &pem(&std::fs::read_to_string(private).ok()?)?).ok()?;
        let entropy = std::fs::read(entropy).ok().filter(|e| e.len() >= 32)?;
        let mut file = File::options().read(true).write(true).open(counter).ok()?;
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        Some(Secret { closes: closing(&entropy)?, maker, certificate, counter: text.trim().parse().ok()?, file: Some(file) })
    }
    fn for_now() -> Option<Secret> {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).ok()?;
        let certificate = rcgen::CertificateParams::new(Vec::<String>::new()).ok()?.self_signed(&key).ok()?.der().to_vec();
        let maker = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &key.serialize_der()).ok()?;
        let mut entropy = [0; 48];
        rand::fill(&mut entropy).ok()?;
        Some(Secret { closes: closing(&entropy)?, maker, certificate, counter: 0, file: None })
    }
    /// One more. Without having written it nothing is signed: a number that comes twice says that the key was copied.
    fn count(&mut self) -> Option<u32> {
        let next = self.counter.checked_add(1)?;
        if let Some(f) = &mut self.file {
            let text = format!("{next}\n");
            f.seek(SeekFrom::Start(0)).and_then(|_| f.write_all(text.as_bytes())).and_then(|()| f.set_len(text.len() as u64)).and_then(|()| f.sync_data()).ok()?;
        }
        self.counter = next;
        Some(next)
    }

    /// A key for that place, and the handle that brings it back.
    fn make(&self, place: &[u8]) -> Option<(EcdsaKeyPair, Vec<u8>)> {
        let key = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).ok()?;
        let private: aws_lc_rs::encoding::EcPrivateKeyBin<'_> = key.private_key().as_be_bytes().ok()?;
        let mut inside = [private.as_ref(), key.public_key().as_ref()].concat();
        let mut handle = vec![0; 12];
        rand::fill(&mut handle).ok()?;
        self.closes.seal_in_place_append_tag(Nonce::try_assume_unique_for_key(&handle).ok()?, Aad::from(place), &mut inside).ok()?;
        handle.extend(&inside);
        Some((key, handle))
    }
    fn open(&self, place: &[u8], handle: &[u8]) -> Option<EcdsaKeyPair> {
        let (nonce, inside) = handle.split_at_checked(12)?;
        let mut inside = inside.to_vec();
        let inside = self.closes.open_in_place(Nonce::try_assume_unique_for_key(nonce).ok()?, Aad::from(place), &mut inside).ok()?;
        let (private, public) = inside.split_at_checked(32)?;
        EcdsaKeyPair::from_private_key_and_public_key(&ECDSA_P256_SHA256_ASN1_SIGNING, private, public).ok()
    }

    /// An order for the key itself, with two bytes at the end that say how it went.
    fn order(&mut self, b: &[u8]) -> Vec<u8> {
        self.does(b).unwrap_or_else(|why| why.to_be_bytes().into())
    }
    fn does(&mut self, b: &[u8]) -> Result<Vec<u8>, u16> {
        const FAILED: u16 = 0x6f00;
        const LENGTH: u16 = 0x6700;
        let [class, what, how, _, rest @ ..] = b else { return Err(LENGTH) };
        if *class != 0 {
            return Err(0x6e00);
        }
        // The length comes in three bytes, the first of them 0, or not at all; after what it counts there may be how much is expected.
        let data = match rest {
            [0, high, low, more @ ..] => {
                let len = usize::from(u16::from_be_bytes([*high, *low]));
                if more.is_empty() { &[][..] } else { more.get(..len).ok_or(LENGTH)? }
            }
            _ => &[],
        };
        let random = SystemRandom::new();
        let mut out = match what {
            1 => {
                let (challenge, place) = data.split_at_checked(32).filter(|d| d.1.len() == 32).ok_or(LENGTH)?;
                let (key, handle) = self.make(place).ok_or(FAILED)?;
                let public = key.public_key().as_ref();
                let signed = self.maker.sign(&random, &[&[0][..], place, challenge, &handle, public].concat()).map_err(|_| FAILED)?;
                [&[5][..], public, &[handle.len() as u8], &handle, &self.certificate, signed.as_ref()].concat()
            }
            2 => {
                let ((challenge, place), len, handle) = data.split_at_checked(64).and_then(|(first, rest)| Some((first.split_at(32), *rest.first()?, &rest[1..]))).ok_or(LENGTH)?;
                if handle.len() != len.into() {
                    return Err(LENGTH);
                }
                let key = self.open(place, handle).ok_or(0x6a80u16)?;
                match how {
                    3 | 8 => {}
                    // It is its own, and only that was asked.
                    7 => return Err(0x6985),
                    _ => return Err(0x6a86),
                }
                let said = [&[1][..], &self.count().ok_or(FAILED)?.to_be_bytes()].concat();
                let signed = key.sign(&random, &[place, &said, challenge].concat()).map_err(|_| FAILED)?;
                [&said[..], signed.as_ref()].concat()
            }
            3 if data.is_empty() => b"U2F_V2".to_vec(),
            3 => return Err(LENGTH),
            _ => return Err(0x6d00),
        };
        out.extend([0x90, 0]);
        Ok(out)
    }
}

/// How packets of 64 bytes are orders, and orders packets.
struct Chip {
    secret: Secret,
    /// The channels that it has given: from 1 to this.
    channels: u32,
    /// The one that is coming: its channel, what it is, how long, which packet comes next, and what came.
    coming: Option<(u32, u8, usize, u8, Vec<u8>)>,
}
const ANYBODY: u32 = 0xffff_ffff;
const MOST: usize = PACKET - 7 + 128 * (PACKET - 5);

impl Chip {
    fn new(secret: Secret) -> Chip {
        Chip { secret, channels: 0, coming: None }
    }
    fn takes(&mut self, b: &[u8; PACKET]) -> Vec<[u8; PACKET]> {
        const ORDER: u8 = 1;
        const LENGTH: u8 = 3;
        const TURN: u8 = 4;
        const BUSY: u8 = 6;
        const CHANNEL: u8 = 11;
        // It is said as it goes in the packet.
        let channel = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        let no = |why| says(channel, 0xbf, &[why]);
        let begins = b[4] & 0x80 != 0;
        let is_known = (1..=self.channels).contains(&channel) || channel == ANYBODY && b[4] == 0x86;
        if begins {
            let len = usize::from(u16::from_be_bytes([b[5], b[6]]));
            if !is_known {
                return no(CHANNEL);
            }
            if self.coming.as_ref().is_some_and(|c| c.0 != channel) {
                return no(BUSY);
            }
            if len > MOST {
                return no(LENGTH);
            }
            // The same one begins again: what it was saying is nothing.
            self.coming = Some((channel, b[4], len, 0, b[7..7 + len.min(PACKET - 7)].to_vec()));
        } else {
            let Some((whose, _, len, turn, had)) = &mut self.coming else { return vec![] };
            if *whose != channel {
                return vec![];
            }
            if *turn != b[4] {
                self.coming = None;
                return no(TURN);
            }
            *turn += 1;
            let more = (*len - had.len()).min(PACKET - 5);
            had.extend(&b[5..5 + more]);
        }
        let Some((_, what, _, _, all)) = self.coming.take_if(|c| c.4.len() == c.2) else { return vec![] };
        match what {
            0x86 if all.len() != 8 => no(LENGTH),
            0x86 => {
                let mut its = channel;
                if channel == ANYBODY {
                    // There are enough for a guest that asks for one each microsecond during an hour.
                    self.channels = if self.channels == ANYBODY - 1 { 1 } else { self.channels + 1 };
                    its = self.channels;
                }
                says(channel, what, &[&all[..], &its.to_be_bytes(), &[2, 0, 0, 1, 1]].concat())
            }
            0x81 => says(channel, what, &all),
            0x83 => says(channel, what, &self.secret.order(&all)),
            0x88 => says(channel, what, &[]),
            _ => no(ORDER),
        }
    }
}

fn says(channel: u32, what: u8, all: &[u8]) -> Vec<[u8; PACKET]> {
    let (first, rest) = all.split_at(all.len().min(PACKET - 7));
    let packet = |head: &[u8], data: &[u8]| {
        let mut b = [0; PACKET];
        let whole = [&channel.to_be_bytes()[..], head, data].concat();
        b[..whole.len()].copy_from_slice(&whole);
        b
    };
    let len = (all.len() as u16).to_be_bytes();
    let more = rest.chunks(PACKET - 5).zip(0..).map(|(some, n)| packet(&[n], some));
    std::iter::once(packet(&[what, len[0], len[1]], first)).chain(more).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};

    fn asks(chip: &mut Chip, channel: u32, what: u8, all: &[u8]) -> (u8, Vec<u8>) {
        let mut back: Vec<[u8; PACKET]> = says(channel, what, all).iter().flat_map(|b| chip.takes(b)).collect();
        let first = back.remove(0);
        let len = usize::from(u16::from_be_bytes([first[5], first[6]]));
        let mut out = first[7..].to_vec();
        out.extend(back.iter().flat_map(|b| b[5..].to_vec()));
        out.truncate(len);
        (first[4], out)
    }
    fn order(what: u8, how: u8, data: &[u8]) -> Vec<u8> {
        [&[0, what, how, 0, 0][..], &(data.len() as u16).to_be_bytes(), data, &[0, 0]].concat()
    }
    fn chip() -> (Chip, u32) {
        let mut chip = Chip::new(Secret::for_now().unwrap());
        let (what, b) = asks(&mut chip, ANYBODY, 0x86, &[7; 8]);
        assert_eq!((what, &b[..8], b.len()), (0x86, &[7; 8][..], 17));
        (chip, u32::from_be_bytes(b[8..12].try_into().unwrap()))
    }

    #[test]
    fn an_account_is_made_and_used() {
        let (mut chip, channel) = chip();
        assert_eq!(asks(&mut chip, channel, 0x83, &order(3, 0, &[])).1, b"U2F_V2\x90\0");
        let (challenge, place) = ([1; 32], [2; 32]);
        let made = asks(&mut chip, channel, 0x83, &order(1, 3, &[challenge, place].concat())).1;
        assert_eq!((made[0], &made[made.len() - 2..]), (5, &[0x90, 0][..]));
        let (public, len) = (&made[1..66], usize::from(made[66]));
        let handle = &made[67..67 + len];
        let use_it = |how, place: [u8; 32]| order(2, how, &[&challenge[..], &place, &[len as u8], handle].concat());
        // Only whether it is its own, of another place, and in earnest twice.
        assert_eq!(asks(&mut chip, channel, 0x83, &use_it(7, place)).1, [0x69, 0x85]);
        assert_eq!(asks(&mut chip, channel, 0x83, &use_it(3, [3; 32])).1, [0x6a, 0x80]);
        for n in 1..3u32 {
            let b = asks(&mut chip, channel, 0x83, &use_it(3, place)).1;
            assert_eq!(b[..5], [&[1][..], &n.to_be_bytes()].concat());
            let said = [&place[..], &b[..5], &challenge].concat();
            UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, public).verify(&said, &b[5..b.len() - 2]).unwrap();
        }
    }

    #[test]
    fn what_is_wrong_has_its_answer() {
        let (mut chip, channel) = chip();
        assert_eq!(asks(&mut chip, channel + 1, 0x81, &[1]), (0xbf, vec![11]));
        assert_eq!(asks(&mut chip, channel, 0x99, &[]), (0xbf, vec![1]));
        assert_eq!(asks(&mut chip, channel, 0x81, &[5; 300]), (0x81, vec![5; 300]));
        for b in [&[][..], &[0, 1, 0, 0], &[0, 2, 3, 0, 0, 0, 70, 1], &[0, 1, 0, 0, 0, 0xff, 0xff, 1]] {
            assert_eq!(asks(&mut chip, channel, 0x83, b).1, [0x67, 0]);
        }
        // One that comes out of its turn.
        let all = says(channel, 0x81, &[5; 300]);
        assert!(chip.takes(&all[0]).is_empty());
        assert_eq!(chip.takes(&all[2])[0][4..8], [0xbf, 0, 1, 4]);
        assert!(chip.takes(&all[1]).is_empty());
    }

    #[test]
    fn it_is_the_same_one_from_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let certificate = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap().self_signed(&key).unwrap();
        let put = |name: &str, b: &[u8]| std::fs::write(dir.path().join(name), b).unwrap();
        put("certificate.pem", certificate.pem().as_bytes());
        put("private-key.pem", key.serialize_pem().as_bytes());
        put("entropy", &[9; 48]);
        put("counter", b"99\n");
        let open = || Secret::of(Some(dir.path().display().to_string()), [None, None, None, None]).unwrap();
        let (_, handle) = open().make(&[1; 32]).unwrap();
        let mut again = open();
        assert!(again.open(&[1; 32], &handle).is_some() && again.open(&[2; 32], &handle).is_none());
        assert_eq!(again.count(), Some(100));
        assert_eq!(std::fs::read(dir.path().join("counter")).unwrap(), b"100\n");
        assert!(Secret::of(None, [Some("x".into()), None, None, None]).err().unwrap().contains("must be provided"));
    }
}
