// Spec: docs/engine-specs/LUKS.md
//! The objects that keep a secret. There is one list for the whole program, as whoever opens a disk only knows the name. What is kept is never given back to
//! whoever asks about the objects, nor is it in any error.

use super::hidden::Hidden;
use crate::error::strerror;
use crate::options::objects::{Coded, Kind, Wanted, duplicate};
use crate::{Error, Result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cipher::{Array, BlockModeDecrypt, KeyIvInit};
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone)]
enum Object {
    Secret(Arc<Hidden>),
    Other(Arc<Wanted>),
}

static ALL: Mutex<BTreeMap<String, Object>> = Mutex::new(BTreeMap::new());
/// More than this is not a password.
const MOST: usize = 1 << 20;

fn all() -> MutexGuard<'static, BTreeMap<String, Object>> {
    ALL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Makes the object. One that is not a secret is kept as it was asked for: see [`other`].
pub fn add(wanted: &Wanted) -> Result<()> {
    if all().contains_key(&wanted.id) {
        return Err(duplicate(&wanted.id));
    }
    let made = match &wanted.kind {
        Kind::Secret { data, file, coded } => {
            let raw = match (data, file) {
                (Some(_), Some(_)) => return Err(Error::invalid("'file' and 'data' are mutually exclusive")),
                (None, None) => return Err(Error::invalid("Either 'file' or 'data' must be provided")),
                (Some(data), None) => Hidden::of(data.0.as_bytes()),
                (None, Some(file)) => read(file)?,
            };
            Object::Secret(Arc::new(decode(raw, coded)?))
        }
        Kind::SecretKeyring { serial, coded } => Object::Secret(Arc::new(decode(keyring(*serial)?, coded)?)),
        Kind::ThrottleGroup(config) => {
            crate::limits::of_program().create(&wanted.id, config)?;
            Object::Other(Arc::new(wanted.clone()))
        }
        _ => {
            // The files of the credentials are looked at now, and not when somebody uses them.
            crate::nbd::tls::check(wanted)?;
            Object::Other(Arc::new(wanted.clone()))
        }
    };
    all().insert(wanted.id.clone(), made);
    Ok(())
}

/// The objects that a program was given. They go away with it.
#[derive(Debug, Default)]
pub struct Held(Vec<String>);

impl Held {
    pub fn add(&mut self, wanted: &Wanted) -> Result<()> {
        add(wanted)?;
        self.0.push(wanted.id.clone());
        Ok(())
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        for id in &self.0 {
            remove(id);
        }
    }
}

/// Whether there was one. A group of limits stays while a disk is in it.
pub fn remove(id: &str) -> bool {
    let mut all = all();
    let group = matches!(all.get(id), Some(Object::Other(w)) if matches!(w.kind, Kind::ThrottleGroup(_)));
    if group && crate::limits::of_program().delete(id).is_err() {
        return false;
    }
    let there = all.remove(id).is_some();
    if there {
        // Those that are connected already have their own part.
        crate::nbd::tls::forget(id);
    }
    there
}

pub fn get(id: &str) -> Result<Arc<Hidden>> {
    match all().get(id) {
        None => Err(Error::invalid(format!("No secret with id '{id}'"))),
        Some(Object::Other(_)) => Err(Error::invalid(format!("Object with id '{id}' is not a secret"))),
        Some(Object::Secret(secret)) => Ok(secret.clone()),
    }
}

/// An object that is not a secret, for whoever uses that kind.
pub fn other(id: &str) -> Option<Arc<Wanted>> {
    match all().get(id) {
        Some(Object::Other(wanted)) => Some(wanted.clone()),
        _ => None,
    }
}

/// The same as a password: text, up to its first zero.
pub fn password(id: &str) -> Result<Hidden> {
    let all = get(id)?;
    if std::str::from_utf8(&all).is_err() {
        return Err(Error::invalid(format!("Data from secret {id} is not valid UTF-8")));
    }
    let end = all.iter().position(|&c| c == 0).unwrap_or(all.len());
    Ok(Hidden::of(&all[..end]))
}

fn read(path: &str) -> Result<Hidden> {
    let failed = |e: std::io::Error, what: &str| {
        let why = e.raw_os_error().map_or_else(|| e.to_string(), strerror);
        Error::invalid(format!("Unable to read {path}: Failed to {what} file “{path}”: {why}"))
    };
    let mut file = std::fs::File::open(path).map_err(|e| failed(e, "open"))?;
    // It may be a pipe, so how long it is is only known at its end.
    let (mut b, mut len) = (Hidden::new(4096), 0);
    loop {
        match file.read(&mut b[len..]) {
            Ok(0) => return Ok(Hidden::of(&b[..len])),
            Ok(n) => len += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(failed(e, "read from")),
        }
        if len == b.len() {
            if len >= MOST {
                return Err(Error::invalid(format!("Unable to read {path}: It is too large for a secret")));
            }
            let mut more = Hidden::new(len * 2);
            more[..len].copy_from_slice(&b);
            b = more;
        }
    }
}

#[cfg(target_os = "linux")]
fn keyring(serial: i32) -> Result<Hidden> {
    const READ: libc::c_long = 11;
    let mut b = Hidden::new(4096);
    loop {
        // SAFETY: the kernel writes at most as many bytes as it is told that there are.
        let n = unsafe { libc::syscall(libc::SYS_keyctl, READ, libc::c_long::from(serial), b.as_mut_ptr(), b.len(), 0) };
        if n < 0 {
            let why = std::io::Error::last_os_error().raw_os_error().map_or_else(String::new, strerror);
            return Err(Error::invalid(format!("Unable to read serial key {serial:08x}: {why}")));
        }
        let n = n as usize;
        if n <= b.len() {
            return Ok(Hidden::of(&b[..n]));
        }
        b = Hidden::new(n);
    }
}

#[cfg(not(target_os = "linux"))]
fn keyring(serial: i32) -> Result<Hidden> {
    Err(Error::invalid(format!("Unable to read serial key {serial:08x}: {}", strerror(crate::error::code::ENOTSUP))))
}

fn from_base64(b: &[u8]) -> Result<Hidden> {
    let end = b.iter().rposition(|c| !c.is_ascii_whitespace()).map_or(0, |n| n + 1);
    let mut out = Hidden::new(end / 4 * 3 + 3);
    let n = STANDARD.decode_slice(&b[..end], &mut out).map_err(|_| Error::invalid("Base64 data contains invalid characters"))?;
    Ok(Hidden::of(&out[..n]))
}

fn decode(raw: Hidden, coded: &Coded) -> Result<Hidden> {
    let mut b = if coded.base64 { from_base64(&raw)? } else { raw };
    let Some(keyid) = &coded.keyid else {
        return Ok(b);
    };
    let key = get(keyid)?;
    if key.len() != 32 {
        return Err(Error::invalid("Key should be 32 bytes in length"));
    }
    let iv = coded.iv.as_ref().ok_or(Error::invalid("IV is required to decrypt secret"))?;
    let iv = from_base64(iv.as_bytes())?;
    if iv.len() != 16 {
        return Err(Error::invalid(format!("IV should be 16 bytes in length not {}", iv.len())));
    }
    if b.is_empty() || !b.len().is_multiple_of(16) {
        return Err(Error::invalid(format!("The length of an encrypted secret has to be a multiple of 16, and it is {}", b.len())));
    }
    let mut c = cbc::Decryptor::<aes::Aes256>::new_from_slices(&key, &iv).map_err(|_| Error::invalid("The key of the secret cannot be used"))?;
    let (blocks, _) = Array::slice_as_chunks_mut(&mut b);
    c.decrypt_blocks(blocks);
    let fill = b[b.len() - 1];
    let n = usize::from(fill);
    if !(1..=16).contains(&n) || b[b.len() - n..].iter().any(|&x| x != fill) {
        return Err(Error::invalid(format!("Incorrect number of padding bytes ({n}) found on decrypted data")));
    }
    Ok(Hidden::of(&b[..b.len() - n]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::objects::{Asked, read as asked};

    fn make(text: &str) -> Result<()> {
        match asked(text)? {
            Asked::Make(w) => add(&w),
            Asked::Help(_) => panic!("nobody asked for help"),
        }
    }

    #[test]
    fn plain_encoded_and_encrypted() {
        make("secret,id=plain-a,data=letmein").unwrap();
        assert_eq!(&password("plain-a").unwrap()[..], b"letmein");
        make("secret,id=plain-b,data=bGV0bWVpbg==,format=base64").unwrap();
        assert_eq!(&password("plain-b").unwrap()[..], b"letmein");
        assert_eq!(make("secret,id=plain-b,data=x").unwrap_err().to_string(), duplicate("plain-b").to_string());
        assert_eq!(password("plain-c").unwrap_err().to_string(), "No secret with id 'plain-c'");
        assert!(remove("plain-b") && !remove("plain-b"));
    }

    #[test]
    fn under_another() {
        use cipher::BlockModeEncrypt;
        make("secret,id=under-key,data=0123456789abcdef0123456789abcdef").unwrap();
        let sealed = |plain: &[u8]| {
            let mut b = plain.to_vec();
            let mut c = cbc::Encryptor::<aes::Aes256>::new_from_slices(b"0123456789abcdef0123456789abcdef", &[7; 16]).unwrap();
            let (blocks, _) = Array::slice_as_chunks_mut(&mut b);
            c.encrypt_blocks(blocks);
            STANDARD.encode(b)
        };
        let iv = STANDARD.encode([7; 16]);
        let with = |id: &str, data: &str| make(&format!("secret,id={id},data={data},format=base64,keyid=under-key,iv={iv}"));
        with("under-a", &sealed(b"password\x08\x08\x08\x08\x08\x08\x08\x08")).unwrap();
        assert_eq!(&password("under-a").unwrap()[..], b"password");
        for (bad, says) in [(&b"password\x08\x08\x08\x08\x08\x08\x07\x08"[..], "(8)"), (b"0123456789abcde\0", "(0)"), (b"0123456789abcde\x11", "(17)")] {
            let e = with("under-b", &sealed(bad)).unwrap_err().to_string();
            assert_eq!(e, format!("Incorrect number of padding bytes {says} found on decrypted data"));
        }
        assert!(with("under-b", "").is_err());
        assert!(with("under-b", &STANDARD.encode([1; 15])).is_err());
        assert_eq!(make("secret,id=under-c,data=x,keyid=under-key").unwrap_err().to_string(), "IV is required to decrypt secret");
    }

    #[test]
    fn what_is_not_a_password() {
        all().insert("bad-a".into(), Object::Secret(Arc::new(Hidden::of(b"\xffx"))));
        assert_eq!(password("bad-a").unwrap_err().to_string(), "Data from secret bad-a is not valid UTF-8");
        assert!(make("secret,id=bad-b").is_err() && make("secret,id=bad-b,data=x,file=y").is_err());
        make("main-loop,id=bad-c").unwrap();
        assert!(other("bad-c").is_some() && other("bad-a").is_none());
        assert_eq!(password("bad-c").unwrap_err().to_string(), "Object with id 'bad-c' is not a secret");
        assert_eq!(format!("{:?}", get("bad-a").unwrap()), "***");
    }
}
