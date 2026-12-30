// Public: the manual pages of OpenSSL 3, and RFC 4279 and 8446
// Own
//! TLS with a shared key, and TLS without anybody's word, which rustls does not have. The library is that of the system, and it is only loaded when one of
//! the two is asked for: whoever does not use them carries nothing of it.
//!
//! Without certificates nor key, the other side can be anybody: it hides from who listens, and not from who sits in between.

use super::priority::Priority;
use super::tls::{Broken, Engine};
use crate::crypto::Hidden;
use std::ffi::{CStr, CString, c_char, c_int, c_long, c_uchar, c_uint, c_ulong, c_void};
use std::io::{self, IoSlice};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, OnceLock};

type Ptr = *mut c_void;
type Ask = unsafe extern "C" fn(*mut c_char, c_int, c_int, Ptr) -> c_int;
type ServerKey = unsafe extern "C" fn(Ptr, *const c_char, *mut c_uchar, c_uint) -> c_uint;
type ClientKey = unsafe extern "C" fn(Ptr, *const c_char, *mut c_char, c_uint, *mut c_uchar, c_uint) -> c_uint;

macro_rules! library {
    ($($name:ident: fn($($arg:ty),*) $(-> $out:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Library {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $out)?,)*
        }

        /// What is said here of each one, for the test that compares it with the headers.
        #[cfg(test)]
        const DECLARED: &[(&str, &[&str], &str)] = &[$((stringify!($name), &[$(stringify!($arg)),*], concat!($(stringify!($out))?))),*];

        impl Library {
            /// # Safety
            /// `find` gives the address of that function in OpenSSL 3, whose types are those below.
            unsafe fn load(find: impl Fn(&CStr) -> Result<Ptr, String>) -> Result<Self, String> {
                Ok(Self {
                    $($name: {
                        let name = CString::new(stringify!($name)).map_err(|e| e.to_string())?;
                        // SAFETY: an address that is not null, of a function with this type, says whoever calls.
                        unsafe { std::mem::transmute::<Ptr, unsafe extern "C" fn($($arg),*) $(-> $out)?>(find(&name)?) }
                    },)*
                })
            }
        }
    };
}

library! {
    OPENSSL_version_major: fn() -> c_uint;
    TLS_server_method: fn() -> *const c_void;
    TLS_client_method: fn() -> *const c_void;
    SSL_CTX_new: fn(*const c_void) -> Ptr;
    SSL_CTX_free: fn(Ptr);
    SSL_CTX_ctrl: fn(Ptr, c_int, c_long, Ptr) -> c_long;
    SSL_CTX_set_options: fn(Ptr, u64) -> u64;
    SSL_CTX_set_cipher_list: fn(Ptr, *const c_char) -> c_int;
    SSL_CTX_set_ciphersuites: fn(Ptr, *const c_char) -> c_int;
    SSL_CTX_set0_tmp_dh_pkey: fn(Ptr, Ptr) -> c_int;
    SSL_CTX_set_verify: fn(Ptr, c_int, Ptr);
    SSL_CTX_set_num_tickets: fn(Ptr, usize) -> c_int;
    SSL_CTX_set_psk_server_callback: fn(Ptr, Option<ServerKey>);
    SSL_CTX_set_psk_client_callback: fn(Ptr, Option<ClientKey>);
    SSL_new: fn(Ptr) -> Ptr;
    SSL_free: fn(Ptr);
    SSL_ctrl: fn(Ptr, c_int, c_long, Ptr) -> c_long;
    SSL_set_ex_data: fn(Ptr, c_int, Ptr) -> c_int;
    SSL_get_ex_data: fn(Ptr, c_int) -> Ptr;
    SSL_set_bio: fn(Ptr, Ptr, Ptr);
    SSL_set_accept_state: fn(Ptr);
    SSL_set_connect_state: fn(Ptr);
    SSL_do_handshake: fn(Ptr) -> c_int;
    SSL_get_error: fn(Ptr, c_int) -> c_int;
    SSL_read_ex: fn(Ptr, Ptr, usize, *mut usize) -> c_int;
    SSL_write_ex: fn(Ptr, *const c_void, usize, *mut usize) -> c_int;
    SSL_shutdown: fn(Ptr) -> c_int;
    BIO_s_mem: fn() -> *const c_void;
    BIO_new: fn(*const c_void) -> Ptr;
    BIO_free: fn(Ptr) -> c_int;
    BIO_ctrl: fn(Ptr, c_int, c_long, Ptr) -> c_long;
    BIO_read: fn(Ptr, Ptr, c_int) -> c_int;
    BIO_write: fn(Ptr, *const c_void, c_int) -> c_int;
    PEM_read_bio_PrivateKey: fn(Ptr, *mut Ptr, Option<Ask>, Ptr) -> Ptr;
    EVP_PKEY_free: fn(Ptr);
    EVP_PKEY_get_bits: fn(*const c_void) -> c_int;
    EVP_PKEY_CTX_new_from_name: fn(Ptr, *const c_char, *const c_char) -> Ptr;
    EVP_PKEY_CTX_free: fn(Ptr);
    EVP_PKEY_CTX_set_group_name: fn(Ptr, *const c_char) -> c_int;
    EVP_PKEY_keygen_init: fn(Ptr) -> c_int;
    EVP_PKEY_generate: fn(Ptr, *mut Ptr) -> c_int;
    EVP_PKEY2PKCS8: fn(*const c_void) -> Ptr;
    PKCS8_PRIV_KEY_INFO_free: fn(Ptr);
    i2d_PKCS8_PRIV_KEY_INFO: fn(*const c_void, *mut *mut c_uchar) -> c_int;
    ERR_get_error: fn() -> c_ulong;
    ERR_peek_error: fn() -> c_ulong;
    ERR_clear_error: fn();
    ERR_reason_error_string: fn(c_ulong) -> *const c_char;
}

/// What is not done without the library.
const NEEDS: &str = "TLS with shared keys, without certificates, or with a key that has a password needs OpenSSL 3";

const PEER_KEY: c_int = 109;
const SET_LEAST_VERSION: c_int = 123;
const SET_LAST_VERSION: c_int = 124;
const SET_GROUPS: c_int = 92;
const TLS_1_2: c_long = 0x0303;
const TLS_1_3: c_long = 0x0304;
const NO_RENEGOTIATION: u64 = 1 << 30;
const NO_TICKET: u64 = 1 << 14;
const SERVER_FIRST: u64 = 1 << 22;
const VERIFY_PEER: c_int = 1;
const PENDING: c_int = 10;
const WANT_READ: c_int = 2;
const WANT_WRITE: c_int = 3;
const CLOSED: c_int = 6;
/// Why a greeting did not go well. An alert that came is this much and its number.
const ALERTS: c_ulong = 1000;
const NO_WAY: c_ulong = 118;
const NOT_SIGNED: c_ulong = 134;
const NO_CIPHER: c_ulong = 193;
const NO_NAME: c_ulong = 223;
const WRONG_KEY: c_ulong = 253;
const OTHER_HASH: c_ulong = 219;
const NO_VERSION: [c_ulong; 4] = [191, 258, 266, 396];
const NO_GROUP: [c_ulong; 3] = [101, 295, 410];

static LIBRARY: OnceLock<Result<Library, String>> = OnceLock::new();
static NO_MORE: AtomicBool = AtomicBool::new(false);

/// From now on the library is not loaded if it was not before: for a program that is about to give up opening files. See `tls::load_no_more`.
pub fn load_no_more() {
    NO_MORE.store(true, SeqCst);
}

pub fn no_more() -> bool {
    NO_MORE.load(SeqCst)
}

fn library() -> Result<&'static Library, String> {
    if LIBRARY.get().is_none() && NO_MORE.load(SeqCst) {
        return Err(format!("{NEEDS}, which this program can only load when it starts: the object has to be there from the beginning"));
    }
    LIBRARY
        .get_or_init(|| {
            let missing = |name: &CStr| {
                let name = name.to_string_lossy();
                format!("{NEEDS} (package libssl3t64 in Debian 13), and {name} is not in this system")
            };
            // libssl brings libcrypto with it, and `dlsym` looks in both. It is never closed.
            let name = c"libssl.so.3";
            // SAFETY: a name that ends in zero. What the library does when it is loaded is that of any program that is linked to it.
            let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if handle.is_null() {
                return Err(missing(name));
            }
            // SAFETY: the names are of functions of OpenSSL 3, which keeps their types in all of its versions.
            let library = unsafe {
                Library::load(|function| {
                    let at = libc::dlsym(handle, function.as_ptr());
                    if at.is_null() { Err(missing(function)) } else { Ok(at) }
                })
            }?;
            // SAFETY: it takes nothing and gives a number.
            match unsafe { (library.OPENSSL_version_major)() } {
                3 => Ok(library),
                other => Err(format!("{NEEDS}, and that of this system is {other}")),
            }
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// Gives the password that was put in the last argument. If there were none the library would ask for it in the terminal, and wait.
unsafe extern "C" fn password(into: *mut c_char, most: c_int, _: c_int, given: Ptr) -> c_int {
    // SAFETY: OpenSSL gives room for `most` bytes, and what `private_key` gave it, which is alive.
    unsafe {
        let given: &[u8] = &**given.cast::<&Hidden>();
        if given.len() > most.max(0) as usize {
            return -1;
        }
        std::ptr::copy_nonoverlapping(given.as_ptr().cast(), into, given.len());
        given.len() as c_int
    }
}

/// A key that is kept with a password, in any of the ways that OpenSSL knows: gives it without it, as PKCS #8. `None`: that password does not open it.
pub fn private_key(pem: &[u8], secret: &Hidden) -> Result<Option<Hidden>, String> {
    struct Free(Ptr, unsafe extern "C" fn(Ptr));
    impl Drop for Free {
        fn drop(&mut self) {
            // SAFETY: what is freed came from the function that goes with this one, and nobody else frees it.
            unsafe { (self.1)(self.0) }
        }
    }
    let l = library()?;
    // SAFETY: each pointer is checked before it is used, and the lengths are those of what they go with.
    unsafe {
        (l.ERR_clear_error)();
        let bio = (l.BIO_new)((l.BIO_s_mem)());
        if bio.is_null() {
            return Err(reason(l));
        }
        let len = c_int::try_from(pem.len()).unwrap_or(0);
        let key = if (l.BIO_write)(bio, pem.as_ptr().cast(), len) == len {
            (l.PEM_read_bio_PrivateKey)(bio, std::ptr::null_mut(), Some(password), (&raw const secret).cast_mut().cast())
        } else {
            std::ptr::null_mut()
        };
        (l.BIO_free)(bio);
        if key.is_null() {
            // Of the reasons that there are, which are of the way that it was hidden with, none says more to a person.
            (l.ERR_clear_error)();
            return Ok(None);
        }
        let key = Free(key, l.EVP_PKEY_free);
        let plain = (l.EVP_PKEY2PKCS8)(key.0);
        if plain.is_null() {
            return Err(reason(l));
        }
        let plain = Free(plain, l.PKCS8_PRIV_KEY_INFO_free);
        let len = (l.i2d_PKCS8_PRIV_KEY_INFO)(plain.0, std::ptr::null_mut());
        let mut out = Hidden::new(usize::try_from(len).map_err(|_| reason(l))?);
        let mut at = out.as_mut_ptr();
        if (l.i2d_PKCS8_PRIV_KEY_INFO)(plain.0, &mut at) != len { Err(reason(l)) } else { Ok(Some(out)) }
    }
}

/// Who each side is.
#[derive(Clone)]
pub enum Who {
    /// Names with their keys, of whom may come in, and a key that nobody has.
    Server(Vec<(String, Vec<u8>)>, Arc<Hidden>),
    /// The name and the key to go with.
    Client(String, Vec<u8>),
}

/// How all the connections of one side are made.
pub struct Context {
    library: &'static Library,
    raw: Ptr,
    /// `None`: nobody is asked who they are.
    who: Option<Arc<Who>>,
    server: bool,
    /// The bits of the smallest number that a client takes to agree on a key.
    least: u32,
}

// SAFETY: OpenSSL lets several threads make connections from the same context, and nothing in it changes after `new`.
unsafe impl Send for Context {}
// SAFETY: the same.
unsafe impl Sync for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: it came from `SSL_CTX_new`, and the connections count their own use of it.
        unsafe { (self.library.SSL_CTX_free)(self.raw) }
    }
}

/// What the last error of a connection is, if it is one of those that have a name here.
fn known(code: c_ulong) -> Option<Broken> {
    // Those of the system have the highest bit. Then comes the part of the library, which is 20 for TLS, and the reason.
    if code >> 31 != 0 || code >> 23 & 0xff != 20 {
        return None;
    }
    match code & 0x7f_ffff {
        n @ ALERTS..=1255 => Some(Broken::Alert((n - ALERTS) as u8)),
        WRONG_KEY | NO_NAME => Some(Broken::WrongKey),
        // The other side brought no key, or it showed a certificate to one that has a key. The last is told by who has a key, when a server that asks for
        // another greeting leaves the key aside by choosing a cipher that does not go with it.
        NO_WAY | NOT_SIGNED | OTHER_HASH => Some(Broken::OtherKind),
        n if NO_VERSION.contains(&n) => Some(Broken::NoVersion),
        n if NO_GROUP.contains(&n) => Some(Broken::NoGroup),
        NO_CIPHER => Some(Broken::NoCipher),
        _ => None,
    }
}

/// What OpenSSL says of its last error in this thread.
fn reason(l: &Library) -> String {
    // SAFETY: the text is of the library and lives for ever, and it may be null.
    unsafe {
        let code = (l.ERR_get_error)();
        (l.ERR_clear_error)();
        let text = (l.ERR_reason_error_string)(code);
        if code == 0 || text.is_null() { "it ended without a reason".into() } else { CStr::from_ptr(text).to_string_lossy().into_owned() }
    }
}

/// Which `who` a connection has: the first place that OpenSSL leaves to programs.
const WHO: c_int = 0;

/// # Safety
/// `ssl` is a connection of `Context::begin`, whose `Session` keeps the `Who` alive.
unsafe fn who<'a>(ssl: Ptr) -> Option<&'a Who> {
    let library = library().ok()?;
    // SAFETY: what is there was put by `begin`, and it is null if nothing was.
    unsafe { (library.SSL_get_ex_data)(ssl, WHO).cast::<Who>().as_ref() }
}

unsafe extern "C" fn server_key(ssl: Ptr, name: *const c_char, into: *mut c_uchar, most: c_uint) -> c_uint {
    if name.is_null() {
        return 0;
    }
    // SAFETY: OpenSSL gives a text that ends in zero, and room for `most` bytes.
    unsafe {
        let (Some(Who::Server(all, nobody)), name) = (who(ssl), CStr::from_ptr(name).to_bytes()) else { return 0 };
        // To say that there is no such name would tell a stranger which there are.
        match all.iter().find(|(n, _)| n.as_bytes() == name).map_or(&nobody[..], |(_, key)| key) {
            key if key.len() <= most as usize => {
                std::ptr::copy_nonoverlapping(key.as_ptr(), into, key.len());
                key.len() as c_uint
            }
            _ => 0,
        }
    }
}

unsafe extern "C" fn client_key(ssl: Ptr, _hint: *const c_char, name: *mut c_char, most_name: c_uint, into: *mut c_uchar, most: c_uint) -> c_uint {
    // SAFETY: OpenSSL gives room for `most_name` bytes with the zero, and for `most`.
    unsafe {
        match who(ssl) {
            Some(Who::Client(own, key)) if own.len() < most_name as usize && key.len() <= most as usize => {
                std::ptr::copy_nonoverlapping(own.as_ptr().cast(), name, own.len());
                *name.add(own.len()) = 0;
                std::ptr::copy_nonoverlapping(key.as_ptr(), into, key.len());
                key.len() as c_uint
            }
            _ => 0,
        }
    }
}

/// Which numbers a server of TLS 1.2 agrees on a key with. By itself the library would go down to 1024 bits.
///
/// # Safety
/// `context` is alive.
unsafe fn numbers(l: &Library, context: Ptr, name: &str) -> Result<bool, String> {
    let name = CString::new(name).map_err(|e| e.to_string())?;
    // SAFETY: each pointer is checked before it is used, and the texts end in zero. The context keeps the key if it takes it.
    unsafe {
        let maker = (l.EVP_PKEY_CTX_new_from_name)(std::ptr::null_mut(), c"DH".as_ptr(), std::ptr::null());
        if maker.is_null() {
            return Err(reason(l));
        }
        let mut key: Ptr = std::ptr::null_mut();
        let made = (l.EVP_PKEY_keygen_init)(maker) == 1
            && (l.EVP_PKEY_CTX_set_group_name)(maker, name.as_ptr()) == 1
            && (l.EVP_PKEY_generate)(maker, &mut key) == 1;
        (l.EVP_PKEY_CTX_free)(maker);
        if made && (l.SSL_CTX_set0_tmp_dh_pkey)(context, key) == 1 {
            return Ok(true);
        }
        (l.EVP_PKEY_free)(key);
        Ok(false)
    }
}

impl Context {
    /// `who`: `None` is TLS without anybody's word.
    pub fn new(who: Option<Who>, server: bool, how: &Priority) -> Result<Self, String> {
        let l = library()?;
        // SAFETY: each pointer is checked before it is used, and the texts end in zero.
        unsafe {
            let raw = (l.SSL_CTX_new)(if server { (l.TLS_server_method)() } else { (l.TLS_client_method)() });
            if raw.is_null() {
                return Err(reason(l));
            }
            let least = how.least_number(who.is_some());
            let c = Self { library: l, raw, who: who.map(Arc::new), server, least };
            (l.SSL_CTX_set_options)(raw, NO_RENEGOTIATION | NO_TICKET | if how.server_first { SERVER_FIRST } else { 0 });
            let mut good = (l.SSL_CTX_ctrl)(raw, SET_LEAST_VERSION, if how.tls12 { TLS_1_2 } else { TLS_1_3 }, std::ptr::null_mut()) == 1;
            good &= (l.SSL_CTX_set_num_tickets)(raw, 0) == 1;
            if let Some(groups) = how.groups() {
                let groups = CString::new(groups).map_err(|e| e.to_string())?;
                good &= (l.SSL_CTX_ctrl)(raw, SET_GROUPS, 0, groups.as_ptr().cast_mut().cast()) == 1;
            }
            // TLS 1.3 has nothing without a key nor a certificate.
            let last = c.who.is_some() && how.shares_in_13();
            if !last && !how.tls12 {
                return Err("the priority leaves no cipher for it".into());
            }
            if !last {
                good &= (l.SSL_CTX_ctrl)(raw, SET_LAST_VERSION, TLS_1_2, std::ptr::null_mut()) == 1;
            }
            if how.tls12 {
                let mut list = how.list(c.who.is_some());
                if list.is_empty() {
                    return Err("the priority leaves no cipher for it".into());
                }
                if c.who.is_none() {
                    // OpenSSL only takes them at its lowest level, and that is why it is lowered here and nowhere else.
                    list.push_str(":@SECLEVEL=0");
                }
                let list = CString::new(list).map_err(|e| e.to_string())?;
                good &= (l.SSL_CTX_set_cipher_list)(raw, list.as_ptr()) == 1;
            }
            if let Some(suites) = how.suites().filter(|_| last) {
                let suites = CString::new(suites).map_err(|e| e.to_string())?;
                good &= (l.SSL_CTX_set_ciphersuites)(raw, suites.as_ptr()) == 1;
            }
            if let Some((name, _)) = how.numbers(c.who.is_some()).filter(|_| server && how.tls12) {
                good &= numbers(l, raw, name)?;
            }
            if !server {
                // In TLS 1.3 a server may leave the key aside and show a certificate. Nobody is trusted here, so any certificate ends it.
                (l.SSL_CTX_set_verify)(raw, VERIFY_PEER, std::ptr::null_mut());
            }
            if !good {
                return Err(reason(l));
            }
            match c.who.as_deref() {
                Some(Who::Server(..)) => (l.SSL_CTX_set_psk_server_callback)(raw, Some(server_key)),
                Some(Who::Client(..)) => (l.SSL_CTX_set_psk_client_callback)(raw, Some(client_key)),
                None => {}
            }
            Ok(c)
        }
    }

    pub fn begin(&self) -> Result<Session, String> {
        let l = self.library;
        // SAFETY: each pointer is checked before it is used. `SSL_set_bio` takes both places, which go away with the connection.
        unsafe {
            let ssl = (l.SSL_new)(self.raw);
            if ssl.is_null() {
                return Err(reason(l));
            }
            let (from, to) = (std::ptr::null_mut(), std::ptr::null_mut());
            let least = if self.server { 0 } else { self.least };
            let mut s = Session { library: l, ssl, from, to, who: self.who.clone(), shaking: true, ended: false, cut: false, least };
            let (from, to) = ((l.BIO_new)((l.BIO_s_mem)()), (l.BIO_new)((l.BIO_s_mem)()));
            if from.is_null() || to.is_null() {
                for bio in [from, to].into_iter().filter(|b| !b.is_null()) {
                    (l.BIO_free)(bio);
                }
                return Err(reason(l));
            }
            (l.SSL_set_bio)(ssl, from, to);
            (s.from, s.to) = (from, to);
            if let Some(who) = &s.who
                && (l.SSL_set_ex_data)(ssl, WHO, Arc::as_ptr(who).cast_mut().cast()) != 1
            {
                return Err(reason(l));
            }
            if self.server { (l.SSL_set_accept_state)(ssl) } else { (l.SSL_set_connect_state)(ssl) }
            // Whoever calls speaks first.
            s.shake().map_err(|e| e.to_string())?;
            Ok(s)
        }
    }
}

/// A connection. It does not touch the socket: what comes and what goes passes by the memory.
pub struct Session {
    library: &'static Library,
    ssl: Ptr,
    /// Both are of `ssl`.
    from: Ptr,
    to: Ptr,
    /// `ssl` has its address.
    #[allow(dead_code)]
    who: Option<Arc<Who>>,
    shaking: bool,
    /// The other side has said goodbye.
    ended: bool,
    /// Nothing else can come, said or not.
    cut: bool,
    /// As in `Context`, or 0 if it is not looked at.
    least: u32,
}

// SAFETY: a connection can go from one thread to another if only one at a time uses it, and everything here asks for `&mut`.
unsafe impl Send for Session {}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: it came from `SSL_new`, and nobody uses it after this.
        unsafe { (self.library.SSL_free)(self.ssl) }
    }
}

impl Session {
    /// What a call that did not go well means. `Ok`: more has to come.
    fn after(&mut self, answer: c_int) -> io::Result<()> {
        // SAFETY: the connection is alive, and it is the same thread that made the call.
        match unsafe { (self.library.SSL_get_error)(self.ssl, answer) } {
            WANT_READ | WANT_WRITE => Ok(()),
            CLOSED => {
                self.ended = true;
                Ok(())
            }
            _ => {
                // SAFETY: it only looks at the errors of this thread.
                let code = unsafe { (self.library.ERR_peek_error)() };
                let text = reason(self.library);
                Err(known(code).map_or_else(|| io::Error::other(format!("TLS cannot go on: {text}")), io::Error::other))
            }
        }
    }

    fn shake(&mut self) -> io::Result<()> {
        // SAFETY: the connection is alive.
        let answer = unsafe {
            (self.library.ERR_clear_error)();
            (self.library.SSL_do_handshake)(self.ssl)
        };
        if answer == 1 {
            self.numbers()?;
            self.shaking = false;
            return Ok(());
        }
        self.after(answer)
    }

    /// A server can say any number to agree on a key, and a small one is as good as none.
    fn numbers(&self) -> io::Result<()> {
        let (l, mut key) = (self.library, std::ptr::null_mut::<c_void>());
        // SAFETY: the connection is alive, and the key, if it gives one, is of whoever asked for it.
        let bits = unsafe {
            if self.least == 0 || (l.SSL_ctrl)(self.ssl, PEER_KEY, 0, (&raw mut key).cast()) != 1 || key.is_null() {
                return Ok(());
            }
            let bits = (l.EVP_PKEY_get_bits)(key);
            (l.EVP_PKEY_free)(key);
            bits
        };
        // The curves have 521 at most.
        if bits <= 521 || bits as u32 >= self.least {
            return Ok(());
        }
        Err(io::Error::other(format!("the server agrees on a key with {bits} bits, and {} are the least", self.least)))
    }
}

impl Engine for Session {
    fn is_shaking(&self) -> bool {
        self.shaking
    }

    fn feed(&mut self, came: &[u8]) -> io::Result<usize> {
        if came.is_empty() {
            self.cut = true;
        } else {
            // SAFETY: the length is that of the slice, and a receive never brings 2 GiB.
            let n = unsafe { (self.library.BIO_write)(self.from, came.as_ptr().cast(), came.len() as c_int) };
            if n != came.len() as c_int {
                return Err(io::ErrorKind::OutOfMemory.into());
            }
        }
        if self.shaking {
            self.shake()?;
        }
        Ok(came.len())
    }

    fn read(&mut self, into: &mut [u8]) -> io::Result<Option<usize>> {
        let mut n = 0;
        // SAFETY: the length is that of the slice.
        let answer = unsafe {
            (self.library.ERR_clear_error)();
            (self.library.SSL_read_ex)(self.ssl, into.as_mut_ptr().cast(), into.len(), &mut n)
        };
        if answer == 1 {
            return Ok(Some(n));
        }
        self.after(answer)?;
        match (self.ended, self.cut) {
            (true, _) => Ok(Some(0)),
            // It went away without saying goodbye: somebody may have cut it.
            (_, true) => Err(io::ErrorKind::UnexpectedEof.into()),
            _ => Ok(None),
        }
    }

    fn write(&mut self, parts: &[IoSlice]) -> io::Result<usize> {
        let mut all = 0;
        for p in parts.iter().filter(|p| !p.is_empty()) {
            // What is encrypted waits in the memory: not too much each time.
            let p = &p[..p.len().min((64 << 10) - all)];
            let mut n = 0;
            // SAFETY: the length is that of the slice.
            let answer = unsafe {
                (self.library.ERR_clear_error)();
                (self.library.SSL_write_ex)(self.ssl, p.as_ptr().cast(), p.len(), &mut n)
            };
            if answer != 1 {
                self.after(answer)?;
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            all += n;
            if all >= 64 << 10 {
                break;
            }
        }
        Ok(all)
    }

    fn has_out(&self) -> bool {
        // SAFETY: the place is of the connection, which is alive.
        unsafe { (self.library.BIO_ctrl)(self.to, PENDING, 0, std::ptr::null_mut()) > 0 }
    }

    fn is_full(&self) -> bool {
        // SAFETY: as above.
        unsafe { (self.library.BIO_ctrl)(self.to, PENDING, 0, std::ptr::null_mut()) > 256 << 10 }
    }

    fn take(&mut self, out: &mut Vec<u8>) {
        let mut b = [0; 16 << 10];
        loop {
            // SAFETY: the length is that of the array.
            let n = unsafe { (self.library.BIO_read)(self.to, b.as_mut_ptr().cast(), b.len() as c_int) };
            if n <= 0 {
                return;
            }
            out.extend_from_slice(&b[..n as usize]);
        }
    }

    fn goodbye(&mut self) {
        if !self.shaking {
            // SAFETY: the connection is alive. Whether the other side answers does not matter any more.
            unsafe { (self.library.SSL_shutdown)(self.ssl) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    /// As the headers would write it. Another type has to be added here before it can be used above.
    fn in_c(rust: &str) -> &'static str {
        match rust.replace(' ', "").as_str() {
            "" => "void",
            "Ptr" => "void *",
            "*constc_void" => "const void *",
            "*constc_char" => "const char *",
            "*mutusize" => "size_t *",
            "c_int" => "int",
            "c_uint" => "unsigned",
            "c_long" => "long",
            "c_ulong" => "unsigned long",
            "u64" => "uint64_t",
            "usize" => "size_t",
            "*mutPtr" | "*mut*mutc_uchar" => "void **",
            "Option<Ask>" => "pem_password_cb *",
            "Option<ServerKey>" => "SSL_psk_server_cb_func",
            "Option<ClientKey>" => "SSL_psk_client_cb_func",
            other => panic!("{other} is not known"),
        }
    }

    /// Nobody else checks what is declared here by hand. A pointer has to be a pointer, and a number of the same size and sign.
    #[test]
    #[ignore = "needs g++ and libssl-dev"]
    fn as_in_the_headers() {
        let mut c = String::from(
            "#include <type_traits>\n#include <openssl/ssl.h>\n#include <openssl/err.h>\n#include <openssl/bio.h>\n\
             #include <openssl/pem.h>\n#include <openssl/x509.h>\nusing namespace std;\n\
             template<class A, class B> constexpr bool one = (is_void_v<A> && is_void_v<B>) || (is_pointer_v<A> && is_pointer_v<B>)\n\
             || (is_integral_v<A> && is_integral_v<B> && sizeof(A) == sizeof(B) && is_signed_v<A> == is_signed_v<B>);\n\
             template<class T> struct Is;\n\
             template<class R, class... A> struct Is<R (*)(A...)> {\n\
             template<class Q, class... B> static constexpr bool like(Q (*)(B...)) {\n\
             if constexpr (sizeof...(A) == sizeof...(B)) return one<R, Q> && (one<A, B> && ...); else return false; } };\n\
             static_assert(!Is<int (*)(int)>::like((int (*)(long)) nullptr) && !Is<int (*)()>::like((int (*)(int)) nullptr));\n",
        );
        for (name, args, out) in DECLARED {
            let args: Vec<_> = args.iter().map(|a| in_c(a)).collect();
            writeln!(c, "static_assert(Is<{} (*)({})>::like(&{name}), \"{name}\");", in_c(out), args.join(", ")).unwrap();
        }
        // Those that OpenSSL calls.
        for (name, ours) in [
            ("SSL_psk_server_cb_func", "unsigned (*)(void *, const char *, unsigned char *, unsigned)"),
            ("pem_password_cb *", "int (*)(char *, int, int, void *)"),
            ("SSL_psk_client_cb_func", "unsigned (*)(void *, const char *, char *, unsigned, unsigned char *, unsigned)"),
        ] {
            writeln!(c, "static_assert(Is<{ours}>::like(({name}) nullptr), \"{name}\");").unwrap();
        }
        for (name, ours) in [
            ("OPENSSL_VERSION_MAJOR", 3),
            ("SSL_CTRL_GET_PEER_TMP_KEY", PEER_KEY as u64),
            ("SSL_OP_CIPHER_SERVER_PREFERENCE", SERVER_FIRST),
            ("SSL_R_BAD_PSK", OTHER_HASH),
            ("SSL_R_NO_PROTOCOLS_AVAILABLE", NO_VERSION[0]),
            ("SSL_R_UNSUPPORTED_PROTOCOL", NO_VERSION[1]),
            ("SSL_R_WRONG_SSL_VERSION", NO_VERSION[2]),
            ("SSL_R_VERSION_TOO_LOW", NO_VERSION[3]),
            ("SSL_R_NO_SUITABLE_KEY_SHARE", NO_GROUP[0]),
            ("SSL_R_NO_SUITABLE_GROUPS", NO_GROUP[1]),
            ("SSL_R_NO_SHARED_GROUPS", NO_GROUP[2]),
            ("SSL_CTRL_SET_MIN_PROTO_VERSION", SET_LEAST_VERSION as u64),
            ("SSL_CTRL_SET_MAX_PROTO_VERSION", SET_LAST_VERSION as u64),
            ("SSL_CTRL_SET_GROUPS_LIST", SET_GROUPS as u64),
            ("TLS1_2_VERSION", TLS_1_2 as u64),
            ("TLS1_3_VERSION", TLS_1_3 as u64),
            ("SSL_OP_NO_RENEGOTIATION", NO_RENEGOTIATION),
            ("SSL_OP_NO_TICKET", NO_TICKET),
            ("SSL_VERIFY_PEER", VERIFY_PEER as u64),
            ("BIO_CTRL_PENDING", PENDING as u64),
            ("SSL_ERROR_WANT_READ", WANT_READ as u64),
            ("SSL_ERROR_WANT_WRITE", WANT_WRITE as u64),
            ("SSL_ERROR_ZERO_RETURN", CLOSED as u64),
            ("ERR_LIB_SSL", 20),
            ("ERR_LIB_OFFSET", 23),
            ("ERR_REASON_MASK", 0x7f_ffff),
            ("SSL_AD_REASON_OFFSET", ALERTS),
            ("SSL_R_NO_SUITABLE_SIGNATURE_ALGORITHM", NO_WAY),
            ("SSL_R_CERTIFICATE_VERIFY_FAILED", NOT_SIGNED),
            ("SSL_R_NO_SHARED_CIPHER", NO_CIPHER),
            ("SSL_R_PSK_IDENTITY_NOT_FOUND", NO_NAME),
            ("SSL_R_BINDER_DOES_NOT_VERIFY", WRONG_KEY),
        ] {
            writeln!(c, "static_assert({name} == {ours}, \"{name}\");").unwrap();
        }
        let file = std::env::temp_dir().join(format!("oxhive-openssl-{}.cc", std::process::id()));
        std::fs::write(&file, &c).unwrap();
        let done = std::process::Command::new("g++").args(["-std=c++17", "-fsyntax-only"]).arg(&file).output().unwrap();
        std::fs::remove_file(file).unwrap();
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    }
}
