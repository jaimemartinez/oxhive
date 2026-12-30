// Public: the manual pages of OpenSSL 3, and RFC 4279 and 8446
// Own
//! TLS with a shared key, and TLS without anybody's word, which rustls does not have. The library is that of the system, and it is only loaded when one of
//! the two is asked for: whoever does not use them carries nothing of it.
//!
//! Without certificates nor key, the other side can be anybody: it hides from who listens, and not from who sits in between.

use super::tls::Engine;
use std::ffi::{CStr, CString, c_char, c_int, c_long, c_uchar, c_uint, c_ulong, c_void};
use std::io::{self, IoSlice};
use std::sync::{Arc, OnceLock};

type Ptr = *mut c_void;
type ServerKey = unsafe extern "C" fn(Ptr, *const c_char, *mut c_uchar, c_uint) -> c_uint;
type ClientKey = unsafe extern "C" fn(Ptr, *const c_char, *mut c_char, c_uint, *mut c_uchar, c_uint) -> c_uint;

macro_rules! library {
    ($($name:ident: fn($($arg:ty),*) $(-> $out:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Library {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $out)?,)*
        }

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
    TLS_server_method: fn() -> *const c_void;
    TLS_client_method: fn() -> *const c_void;
    SSL_CTX_new: fn(*const c_void) -> Ptr;
    SSL_CTX_free: fn(Ptr);
    SSL_CTX_ctrl: fn(Ptr, c_int, c_long, Ptr) -> c_long;
    SSL_CTX_set_options: fn(Ptr, u64) -> u64;
    SSL_CTX_set_cipher_list: fn(Ptr, *const c_char) -> c_int;
    SSL_CTX_set_verify: fn(Ptr, c_int, Ptr);
    SSL_CTX_set_num_tickets: fn(Ptr, usize) -> c_int;
    SSL_CTX_set_psk_server_callback: fn(Ptr, Option<ServerKey>);
    SSL_CTX_set_psk_client_callback: fn(Ptr, Option<ClientKey>);
    SSL_new: fn(Ptr) -> Ptr;
    SSL_free: fn(Ptr);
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
    ERR_get_error: fn() -> c_ulong;
    ERR_clear_error: fn();
    ERR_reason_error_string: fn(c_ulong) -> *const c_char;
}

const SET_DH_AUTO: c_int = 118;
const SET_LEAST_VERSION: c_int = 123;
const SET_LAST_VERSION: c_int = 124;
const TLS_1_2: c_long = 0x0303;
const NO_RENEGOTIATION: u64 = 1 << 30;
const NO_TICKET: u64 = 1 << 14;
const VERIFY_PEER: c_int = 1;
const PENDING: c_int = 10;
const WANT_READ: c_int = 2;
const WANT_WRITE: c_int = 3;
const CLOSED: c_int = 6;

fn library() -> Result<&'static Library, String> {
    static LIBRARY: OnceLock<Result<Library, String>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| {
            let missing = |name: &CStr| format!("this TLS needs OpenSSL 3, and {} is not in this system", name.to_string_lossy());
            // libssl brings libcrypto with it, and `dlsym` looks in both. It is never closed.
            let name = c"libssl.so.3";
            // SAFETY: a name that ends in zero. What the library does when it is loaded is that of any program that is linked to it.
            let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if handle.is_null() {
                return Err(missing(name));
            }
            // SAFETY: the names are of functions of OpenSSL 3, which keeps their types in all of its versions.
            unsafe {
                Library::load(|function| {
                    let at = libc::dlsym(handle, function.as_ptr());
                    if at.is_null() { Err(missing(function)) } else { Ok(at) }
                })
            }
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// Who each side is.
#[derive(Clone)]
pub enum Who {
    /// Names with their keys, of whom may come in.
    Server(Vec<(String, Vec<u8>)>),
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
        let (Some(Who::Server(all)), name) = (who(ssl), CStr::from_ptr(name).to_bytes()) else { return 0 };
        match all.iter().find(|(n, _)| n.as_bytes() == name) {
            Some((_, key)) if key.len() <= most as usize => {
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

impl Context {
    /// `who`: `None` is TLS without anybody's word.
    pub fn new(who: Option<Who>, server: bool) -> Result<Self, String> {
        let l = library()?;
        // SAFETY: each pointer is checked before it is used, and the texts end in zero.
        unsafe {
            let raw = (l.SSL_CTX_new)(if server { (l.TLS_server_method)() } else { (l.TLS_client_method)() });
            if raw.is_null() {
                return Err(reason(l));
            }
            let c = Self { library: l, raw, who: who.map(Arc::new), server };
            (l.SSL_CTX_set_options)(raw, NO_RENEGOTIATION | NO_TICKET);
            let mut good = (l.SSL_CTX_ctrl)(raw, SET_LEAST_VERSION, TLS_1_2, std::ptr::null_mut()) == 1;
            good &= (l.SSL_CTX_ctrl)(raw, SET_DH_AUTO, 1, std::ptr::null_mut()) == 1;
            good &= (l.SSL_CTX_set_num_tickets)(raw, 0) == 1;
            let list = if c.who.is_some() {
                // Those that lose nothing if the key is known one day go first. TLS 1.3 chooses from its own.
                concat!(
                    "ECDHE-PSK-CHACHA20-POLY1305:DHE-PSK-AES256-GCM-SHA384:DHE-PSK-CHACHA20-POLY1305:ECDHE-PSK-AES256-CBC-SHA384:",
                    "ECDHE-PSK-AES128-CBC-SHA256:PSK-AES256-GCM-SHA384:PSK-CHACHA20-POLY1305:PSK-AES128-GCM-SHA256\0"
                )
            } else {
                // TLS 1.3 has none of these. OpenSSL only takes them at its lowest level, and that is why it is lowered here and nowhere else.
                good &= (l.SSL_CTX_ctrl)(raw, SET_LAST_VERSION, TLS_1_2, std::ptr::null_mut()) == 1;
                "ADH-AES256-GCM-SHA384:ADH-AES128-GCM-SHA256:AECDH-AES256-SHA:AECDH-AES128-SHA:@SECLEVEL=0\0"
            };
            good &= (l.SSL_CTX_set_cipher_list)(raw, list.as_ptr().cast()) == 1;
            if !server {
                // In TLS 1.3 a server may leave the key aside and show a certificate. Nobody is trusted here, so any certificate ends it.
                (l.SSL_CTX_set_verify)(raw, VERIFY_PEER, std::ptr::null_mut());
            }
            if !good {
                return Err(reason(l));
            }
            match c.who.as_deref() {
                Some(Who::Server(_)) => (l.SSL_CTX_set_psk_server_callback)(raw, Some(server_key)),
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
            let mut s = Session { library: l, ssl, from, to, who: self.who.clone(), shaking: true, ended: false, cut: false };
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
            _ => Err(io::Error::other(reason(self.library))),
        }
    }

    fn shake(&mut self) -> io::Result<()> {
        // SAFETY: the connection is alive.
        let answer = unsafe {
            (self.library.ERR_clear_error)();
            (self.library.SSL_do_handshake)(self.ssl)
        };
        if answer == 1 {
            self.shaking = false;
            return Ok(());
        }
        self.after(answer)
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
