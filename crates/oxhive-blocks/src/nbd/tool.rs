// Spec: docs/engine-specs/NBD.md
//! What `qemu-nbd` does, with the same words.

use super::client::{self, Info};
use super::export::{Dirty, Export, Setup};
use super::kernel;
use super::proto::{self, Mode, PORT, can};
use super::server::{Limits, Listener, Server};
use super::stream::{Address, Secure};
use super::tls::{self, Allow};
use crate::above::Detect;
use crate::crypto::secret::Held;
use crate::error::strerror;
use crate::file::Cache;
use crate::io::command::Opening;
use crate::io::files::Files;
use crate::io::getopt::{Long, Options};
use crate::io::session::Drives;
use crate::node::Node;
use crate::options::number;
use crate::options::objects;
use crate::qcow2::Image;
use crate::{Error, Result};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{TcpListener, ToSocketAddrs};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const SHORT: &str = "hVb:o:p:rsnc:dvk:e:f:tl:x:T:D:AB:L";
/// Those that have no short one are here by a character that nobody writes as an option.
const LONG: &[Long] = &[
    Long { name: "help", value: false, letter: 'h' },
    Long { name: "version", value: false, letter: 'V' },
    Long { name: "port", value: true, letter: 'p' },
    Long { name: "bind", value: true, letter: 'b' },
    Long { name: "socket", value: true, letter: 'k' },
    Long { name: "shared", value: true, letter: 'e' },
    Long { name: "persistent", value: false, letter: 't' },
    Long { name: "verbose", value: false, letter: 'v' },
    Long { name: "export-name", value: true, letter: 'x' },
    Long { name: "handshake-limit", value: true, letter: '1' },
    Long { name: "offset", value: true, letter: 'o' },
    Long { name: "allocation-depth", value: false, letter: 'A' },
    Long { name: "bitmap", value: true, letter: 'B' },
    Long { name: "list", value: false, letter: 'L' },
    Long { name: "object", value: true, letter: '2' },
    Long { name: "tls-creds", value: true, letter: '3' },
    Long { name: "tls-authz", value: true, letter: '4' },
    Long { name: "tls-hostname", value: true, letter: '5' },
    Long { name: "trace", value: true, letter: 'T' },
    Long { name: "fork", value: false, letter: '6' },
    Long { name: "pid-file", value: true, letter: '7' },
    Long { name: "selinux-label", value: true, letter: '8' },
    Long { name: "connect", value: true, letter: 'c' },
    Long { name: "disconnect", value: false, letter: 'd' },
    Long { name: "format", value: true, letter: 'f' },
    Long { name: "read-only", value: false, letter: 'r' },
    Long { name: "snapshot", value: false, letter: 's' },
    Long { name: "load-snapshot", value: true, letter: 'l' },
    Long { name: "nocache", value: false, letter: 'n' },
    Long { name: "cache", value: true, letter: '9' },
    Long { name: "aio", value: true, letter: '!' },
    Long { name: "discard", value: true, letter: '@' },
    Long { name: "detect-zeroes", value: true, letter: '%' },
    Long { name: "description", value: true, letter: 'D' },
    Long { name: "image-opts", value: false, letter: '&' },
];

const HELP: &str = "Usage: NAME [OPTIONS] FILE     serve a disk with the NBD protocol
       NAME -L [OPTIONS]       list what another server exports
       NAME -d DEV             let a device of the kernel go

  -h, --help                   this text
  -V, --version                the version

Where:
  -p, --port=PORT              TCP port (10809)
  -b, --bind=ADDRESS           address to listen on (0.0.0.0: all of them, and anybody who gets there can use the disk)
  -k, --socket=PATH            a Unix socket in place of TCP
  -e, --shared=NUMBER          clients at once (1; 0 is any)
  -t, --persistent             go on when the last client leaves
      --handshake-limit=N      seconds that a client has to agree on what it wants (10; 0 is any)
      --fork                   come back once it serves, and go on in the background
      --pid-file=PATH          write there the number of the process
      --selinux-label=LABEL    label of the Unix socket
  -v, --verbose                say more

What:
  -x, --export-name=NAME       name of the export (empty)
  -D, --description=TEXT       a text for people
  -o, --offset=BYTES           leave out what is before it
  -A, --allocation-depth       tell in which layer each part is
  -B, --bitmap=NAME            tell what that bitmap says has changed; it can be repeated
  -f, --format=FORMAT          format of the image
      --image-opts             FILE is a list of image options
  -r, --read-only              nobody writes
  -s, --snapshot               what is written goes to a temporary layer
  -l, --load-snapshot=WHICH    serve an internal snapshot: snapshot.id=ID,snapshot.name=NAME, or one of the two
  -n, --nocache                the same as --cache=none
      --cache=MODE             writeback, writethrough, none, directsync or unsafe
      --aio=MODE               threads, native or io_uring
      --discard=MODE           ignore or unmap
      --detect-zeroes=MODE     off, on or unmap
  -L, --list                   list the exports of the server that -k, or -b and -p, say

Who:
      --object TYPE,id=ID,...  certificates, permissions, or a password as secret,id=ID,file=FILE
                               or secret_keyring,id=ID,serial=KEY. With data=PASSWORD everybody
                               who uses this computer sees it in the list of processes
      --tls-creds=ID           encrypt with those certificates (tls-creds-x509) or shared
                               key (tls-creds-psk). With tls-creds-anon nobody shows who
                               they are: it does not protect from who sits in between
      --tls-authz=ID           who is let in
      --tls-hostname=NAME      name that the certificate of the server has to have, with -L

  -c, --connect=DEV            give the disk to a device of the kernel
  -d, --disconnect             take it from it
";

/// What ends the program: what has been told already, with its status.
type Run<T> = std::result::Result<T, i32>;

struct Tool {
    name: String,
}

impl Tool {
    fn error(&self, what: impl std::fmt::Display) {
        eprintln!("{}: {what}", self.name);
    }
    fn stop<T>(&self, what: impl std::fmt::Display) -> Run<T> {
        self.error(what);
        Err(1)
    }
    fn fault<T>(&self, before: &str, e: &Error) -> Run<T> {
        self.error(format_args!("{before}{e}"));
        eprint!("{}", e.hint);
        Err(1)
    }
}

struct Asked {
    opening: Opening,
    image_opts: bool,
    port: Option<String>,
    bind: Option<String>,
    socket: Option<String>,
    device: Option<String>,
    disconnect: bool,
    list: bool,
    /// Something was said of the disk.
    disk: bool,
    limits: Limits,
    persistent: bool,
    verbose: bool,
    name: String,
    description: String,
    offset: u64,
    depth: bool,
    bitmaps: Vec<String>,
    snapshot: Option<String>,
    detect: Option<bool>,
    objects: Vec<objects::Wanted>,
    held: Held,
    creds: Option<String>,
    authz: Option<String>,
    hostname: Option<String>,
    fork: bool,
    pid_file: Option<String>,
    label: Option<String>,
}

pub fn main(args: &[OsString]) -> i32 {
    let name = args.first().and_then(|a| Path::new(a).file_name()).map_or("oxhive-nbd".into(), |n| n.to_string_lossy().into_owned());
    let tool = Tool { name };
    let mut words = Vec::new();
    for a in args.iter().skip(1) {
        match a.to_str() {
            Some(w) => words.push(w),
            None => {
                tool.error(format_args!("'{}' is not written in UTF-8", a.to_string_lossy()));
                return 1;
            }
        }
    }
    run(&tool, &words).err().unwrap_or(0)
}

fn run(tool: &Tool, words: &[&str]) -> Run<()> {
    let mut asked = read(tool, words)?;
    let given = sockets(tool)?;
    check(tool, &asked, given.is_some())?;
    if asked.disconnect {
        return disconnect(tool, asked.opening.name.as_deref().unwrap_or_default());
    }
    if asked.list {
        return list(tool, &asked);
    }
    if let Some(device) = &asked.device {
        // Whoever cannot use the device knows it before anything is opened.
        kernel::open(device).or_else(|e| tool.fault("", &e))?;
        if asked.socket.is_none() {
            asked.socket = Some(format!("/var/lock/qemu-nbd-{}", device.rsplit('/').next().unwrap_or_default()));
        }
        asked.fork |= !asked.verbose;
    }
    // The folder changes later, and the socket has to be found to delete it.
    for path in [&mut asked.pid_file, &mut asked.socket].into_iter().flatten() {
        if let Ok(p) = std::path::absolute(&*path) {
            *path = p.to_string_lossy().into_owned();
        }
    }
    let object = creds(&asked).or_else(|e| tool.fault("Failed to get TLS creds: ", &e))?;
    let secure = tls_server(&asked, object).or_else(|e| tool.fault("", &e))?;
    let signals = signals().or_else(|e| tool.stop(format_args!("Failed to wait for signals: {}", Error::from(e))))?;
    let ready = if asked.fork { fork(tool)? } else { None };
    serve(tool, &asked, given, secure, &signals, ready)
}

fn read(tool: &Tool, words: &[&str]) -> Run<Asked> {
    let mut a = Asked {
        opening: Opening { cache: Cache::Writeback, unmap: false, ..Opening::default() },
        image_opts: false,
        port: None,
        bind: None,
        socket: None,
        device: None,
        disconnect: false,
        list: false,
        disk: false,
        limits: Limits { clients: 1, ..Limits::default() },
        persistent: false,
        verbose: false,
        name: String::new(),
        description: String::new(),
        offset: 0,
        depth: false,
        bitmaps: Vec::new(),
        snapshot: None,
        detect: None,
        objects: Vec::new(),
        held: Held::default(),
        creds: None,
        authz: None,
        hostname: None,
        fork: false,
        pid_file: None,
        label: None,
    };
    let (mut cache, mut aio, mut discard) = (false, false, false);
    let try_help = || eprintln!("Try `{} --help' for more information.", tool.name);
    let mut options = Options::new(words, SHORT, LONG);
    while let Some(got) = options.next() {
        let (letter, value) = match got {
            Ok(got) => got,
            Err(wrong) => {
                tool.error(wrong);
                return tool.stop(format_args!("Try `{} --help' for more information.", tool.name));
            }
        };
        let text = || Some(value.to_string());
        a.disk |= "xDocdflBA!@9n".contains(letter);
        match letter {
            'h' => return say(tool, &HELP.replace("NAME", &tool.name)).and(Err(0)),
            'V' => return say(tool, &format!("{} version {} (Oxhive)\n", tool.name, env!("CARGO_PKG_VERSION"))).and(Err(0)),
            'b' => a.bind = text(),
            'p' => a.port = text(),
            'k' if value.starts_with('/') => a.socket = text(),
            'k' => return tool.stop("socket path must be absolute"),
            'o' => a.offset = bytes(value).ok_or(()).or_else(|()| tool.stop(format_args!("Invalid offset '{value}'")))?,
            'e' => match value.parse::<i32>() {
                Ok(n) if n >= 0 => a.limits.clients = n as usize,
                _ => return tool.stop(format_args!("Invalid shared device number '{value}'")),
            },
            '1' => match value.parse::<u32>() {
                Ok(n) => a.limits.greeting = (n > 0).then(|| Duration::from_secs(n.into())),
                Err(_) => return tool.stop(format_args!("Invalid handshake limit '{value}'")),
            },
            't' => a.persistent = true,
            'v' => a.verbose = true,
            'x' | 'D' if value.len() > proto::MAX_TEXT => {
                return tool.stop(format_args!("export {} '{value}' too long", if letter == 'x' { "name" } else { "description" }));
            }
            'x' => a.name = value.into(),
            'D' => a.description = value.into(),
            'A' => a.depth = true,
            'B' => a.bitmaps.push(value.into()),
            'L' => a.list = true,
            'r' => a.opening.read_only = true,
            's' => a.opening.snapshot = true,
            'l' => (a.snapshot, a.opening.read_only) = (text(), true),
            'f' => a.opening.format = text(),
            '&' => a.image_opts = true,
            'n' | '9' => {
                if std::mem::replace(&mut cache, true) {
                    return tool.stop("-n and --cache can only be specified once");
                }
                match if letter == 'n' { Some(Cache::None) } else { Cache::parse(value) } {
                    Some(c) => a.opening.cache = c,
                    None => return tool.stop(format_args!("Invalid cache mode `{value}'")),
                }
            }
            '!' => {
                if std::mem::replace(&mut aio, true) {
                    return tool.stop("--aio can only be specified once");
                }
                if !matches!(value, "threads" | "native" | "io_uring") {
                    return tool.stop(format_args!("Invalid aio mode '{value}'"));
                }
                a.opening.native = value == "native";
            }
            '@' => {
                if std::mem::replace(&mut discard, true) {
                    return tool.stop("--discard can only be specified once");
                }
                a.opening.unmap = match value {
                    "ignore" | "off" => false,
                    "unmap" | "on" => true,
                    _ => return tool.stop(format_args!("Invalid discard mode `{value}'")),
                };
            }
            '%' => {
                a.detect = match value {
                    "off" => None,
                    "on" => Some(false),
                    "unmap" => Some(true),
                    _ => return tool.stop(format_args!("Failed to parse detect_zeroes mode: invalid parameter value: {value}")),
                }
            }
            '2' => match objects::read(value) {
                Ok(objects::Asked::Make(o)) if a.objects.iter().any(|old| old.id == o.id) => return tool.fault("", &objects::duplicate(&o.id)),
                Ok(objects::Asked::Make(o)) => {
                    // Those of the disk are found there: the key of an encrypted one, and what is needed to go to another server.
                    a.held.add(&o).or_else(|e| tool.fault("", &e))?;
                    a.objects.push(*o);
                }
                Ok(objects::Asked::Help(text)) => return say(tool, &text).and(Err(0)),
                Err(e) => return tool.fault("", &e),
            },
            '3' => a.creds = text(),
            '4' => a.authz = text(),
            '5' => a.hostname = text(),
            '6' => a.fork = true,
            '7' => a.pid_file = text(),
            '8' => a.label = text(),
            'c' => a.device = text(),
            'd' => a.disconnect = true,
            // There is nothing to trace.
            _ => tool.error(format_args!("warning: trace event '{value}' does not exist")),
        }
    }
    match options.others()[..] {
        [] if a.list => {}
        _ if a.list => return tool.stop("List mode is incompatible with a file name"),
        [name] => a.opening.name = Some(name.into()),
        _ => {
            tool.error("Invalid number of arguments");
            try_help();
            return Err(1);
        }
    }
    Ok(a)
}

/// Decimal, `0x` or octal, and no suffix. One with a sign counts back from 2^64, and it will not be inside of any disk.
fn bytes(text: &str) -> Option<u64> {
    let (minus, digits) = text.strip_prefix('-').map_or((false, text), |t| (true, t));
    if digits.is_empty() || !digits.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let n = match digits.strip_prefix("0x").or(digits.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok()?,
        None if digits.len() > 1 && digits.starts_with('0') => u64::from_str_radix(&digits[1..], 8).ok()?,
        None => digits.parse().ok()?,
    };
    Some(if minus { n.wrapping_neg() } else { n })
}

/// What does not go together.
fn check(tool: &Tool, a: &Asked, given: bool) -> Run<()> {
    if a.image_opts && a.opening.format.is_some() {
        return tool.stop("--image-opts and -f are mutually exclusive");
    }
    if a.detect == Some(true) && !a.opening.unmap {
        return tool.stop("setting detect-zeroes to unmap is not allowed without setting discard operation to unmap");
    }
    if a.list && a.disk {
        return tool.stop("List mode is incompatible with per-device settings");
    }
    if a.list && a.fork {
        return tool.stop("List mode is incompatible with forking");
    }
    if a.creds.is_some() {
        if a.device.is_some() {
            return tool.stop("TLS is not supported with a host device");
        }
        if a.authz.is_some() && a.list {
            return tool.stop("TLS authorization is incompatible with export list");
        }
        if a.hostname.is_some() && !a.list {
            return tool.stop("TLS hostname is only supported with export list");
        }
    }
    for (what, there) in [("--tls-authz", a.authz.is_some()), ("--tls-hostname", a.hostname.is_some())] {
        if there && a.creds.is_none() {
            return tool.stop(format_args!("{what} is not permitted without --tls-creds"));
        }
    }
    if given {
        if a.list {
            return tool.stop("List mode is incompatible with socket activation");
        }
        let all = [
            ("NBD device", a.device.is_some()),
            ("Unix socket", a.socket.is_some()),
            ("The interface", a.bind.is_some()),
            ("TCP port number", a.port.is_some()),
            ("SELinux label", a.label.is_some()),
        ];
        if let Some((what, _)) = all.iter().find(|(_, there)| *there) {
            return tool.stop(format_args!("{what} can't be set when using socket activation"));
        }
    } else if a.label.is_some() && a.socket.is_none() {
        return tool.stop("--selinux-label is not permitted without --socket");
    }
    Ok(())
}

fn say(tool: &Tool, text: &str) -> Run<()> {
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes()).and_then(|()| out.flush()).or_else(|e| tool.stop(format_args!("the output could not be written: {}", Error::from(e))))
}

/// The socket that whoever started this one has opened for it.
fn sockets(tool: &Tool) -> Run<Option<Listener>> {
    let number = |name| std::env::var(name).ok().and_then(|v: String| v.parse::<u32>().ok());
    if number("LISTEN_PID") != Some(std::process::id()) {
        return Ok(None);
    }
    match number("LISTEN_FDS") {
        None | Some(0) => return Ok(None),
        Some(1) => {}
        Some(_) => return tool.stop("qemu-nbd does not support socket activation with LISTEN_FDS > 1"),
    }
    const FIRST: i32 = 3;
    // SAFETY: a structure of numbers, where all zeros is a valid value.
    let mut name: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    // SAFETY: the pointers are of variables that live until the call ends, and the length is that of the first.
    let known = unsafe { libc::getsockname(FIRST, (&raw mut name).cast(), &mut len) } == 0;
    if !known {
        return tool.stop(format_args!("The socket that was given cannot be used: {}", Error::from(io::Error::last_os_error())));
    }
    // SAFETY: the agreement of `LISTEN_FDS` is that this descriptor is open and is for this process, and nobody else here takes it. The next one that
    // this process starts must not have it.
    let fd = unsafe {
        libc::fcntl(FIRST, libc::F_SETFD, libc::FD_CLOEXEC);
        OwnedFd::from_raw_fd(FIRST)
    };
    Ok(Some(if name.ss_family == libc::AF_UNIX as libc::sa_family_t { Listener::Unix(fd.into()) } else { Listener::Tcp(fd.into()) }))
}

/// A descriptor that can be read when somebody asks for the end. From now on those signals do nothing else, in any thread.
fn signals() -> io::Result<OwnedFd> {
    // SAFETY: the set is made by `sigemptyset` before anybody reads it, and the pointers live until each call ends.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        if libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) < 0 {
            return Err(io::Error::last_os_error());
        }
        match libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK) {
            fd if fd < 0 => Err(io::Error::last_os_error()),
            fd => Ok(OwnedFd::from_raw_fd(fd)),
        }
    }
}

/// Tells the first process that this one serves.
struct Ready {
    tell: File,
    /// Where the errors went before.
    errors: OwnedFd,
}

fn no_fork<T>(tool: &Tool, e: io::Error) -> Run<T> {
    tool.stop(format_args!("Failed to fork: {}", Error::from(e)))
}

/// Comes back only in the new process. The first one shows what that one says until it serves or ends.
fn fork(tool: &Tool) -> Run<Option<Ready>> {
    let (said, tell_said) = io::pipe().or_else(|e| no_fork(tool, e))?;
    let (mut ready, tell) = io::pipe().or_else(|e| no_fork(tool, e))?;
    let errors = io::stderr();
    let errors = std::os::fd::AsFd::as_fd(&errors).try_clone_to_owned().or_else(|e| no_fork(tool, e))?;
    // SAFETY: there is only one thread yet, so the new process has all that it needs in order.
    match unsafe { libc::fork() } {
        -1 => no_fork(tool, io::Error::last_os_error()),
        0 => {
            drop((said, ready));
            // SAFETY: two descriptors that are open, and a call without arguments.
            unsafe {
                libc::setsid();
                if libc::dup2(tell_said.as_raw_fd(), libc::STDERR_FILENO) < 0 {
                    return no_fork(tool, io::Error::last_os_error());
                }
            }
            Ok(Some(Ready { tell: File::from(OwnedFd::from(tell)), errors }))
        }
        child => {
            drop((tell_said, tell));
            let mut said = said;
            let _ = io::copy(&mut said, &mut io::stderr());
            let mut word = Vec::new();
            let _ = ready.read_to_end(&mut word);
            if word == b"ready" {
                return Err(0);
            }
            let mut status = 0;
            // SAFETY: the number of a child of this process, and a variable that lives until the call ends.
            unsafe { libc::waitpid(child, &mut status, 0) };
            Err(1)
        }
    }
}

impl Ready {
    /// Lets the terminal go.
    fn tell(mut self, verbose: bool) -> io::Result<()> {
        let nothing = File::options().read(true).write(true).open("/dev/null")?;
        let errors = if verbose { self.errors.as_raw_fd() } else { nothing.as_raw_fd() };
        // Before the errors: whoever waits reads those until their end.
        self.tell.write_all(b"ready")?;
        for (from, to) in [(nothing.as_raw_fd(), libc::STDIN_FILENO), (nothing.as_raw_fd(), libc::STDOUT_FILENO), (errors, libc::STDERR_FILENO)] {
            // SAFETY: both are open.
            if unsafe { libc::dup2(from, to) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

fn listen(tool: &Tool, a: &Asked) -> Run<Listener> {
    if let Some(path) = &a.socket {
        let failed = |e: io::Error| tool.stop(format_args!("Failed to bind socket to {path}: {}", Error::from(e)));
        if let Some(label) = &a.label {
            labelled(label).or_else(|e| tool.stop(format_args!("Cannot set SELinux socket create context to {label}: {}", Error::from(e))))?;
        }
        let made = match UnixListener::bind(path) {
            // One that a server left behind. If somebody still listens there it is not taken away.
            Err(e) if e.kind() == io::ErrorKind::AddrInUse && left_behind(path) => std::fs::remove_file(path).and_then(|()| UnixListener::bind(path)),
            made => made,
        };
        if a.label.is_some() {
            labelled("").or_else(|e| tool.stop(format_args!("Cannot clear SELinux socket create context: {}", Error::from(e))))?;
        }
        return made.map(Listener::Unix).or_else(failed);
    }
    let port = a.port.clone().unwrap_or_else(|| PORT.to_string());
    let host = a.bind.as_deref().unwrap_or("0.0.0.0");
    let Ok(number) = port.parse::<u16>() else {
        return tool.stop(format_args!("address resolution failed for {host}:{port}: Servname not supported for ai_socktype"));
    };
    let all = (host, number).to_socket_addrs();
    let all = all.or_else(|e| {
        let why = e.to_string();
        let why = why.strip_prefix("failed to lookup address information: ").unwrap_or(&why);
        tool.stop(format_args!("address resolution failed for {host}:{port}: {why}"))
    })?;
    let mut last = io::ErrorKind::AddrNotAvailable.into();
    for to in all {
        match TcpListener::bind(to) {
            Ok(l) => return Ok(Listener::Tcp(l)),
            Err(e) => last = e,
        }
    }
    tool.stop(format_args!("Failed to bind socket: {}", Error::from(last)))
}

fn left_behind(path: &str) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket())
        && UnixStream::connect(path).is_err_and(|e| e.kind() == io::ErrorKind::ConnectionRefused)
}

/// The label of the sockets that this thread makes from now on. None: that of the policy.
fn labelled(label: &str) -> io::Result<()> {
    std::fs::write("/proc/thread-self/attr/sockcreate", label)
}

/// What a bitmap says, as it was when it was opened: the places where it changes from clean to dirty or back.
struct Changed {
    turns: Vec<u64>,
}

impl Changed {
    fn read(image: &Image, name: &str, granularity: u64, size: u64) -> Result<Self> {
        let (mut turns, mut dirty) = (Vec::new(), false);
        let mut at = 0;
        // Some at a time: a large disk has many.
        while at < size {
            let places: Vec<u64> = (at..size).step_by(granularity as usize).take(1 << 20).collect();
            for (place, now) in places.iter().zip(image.bitmap_read(name, &places)?) {
                if now != dirty {
                    turns.push(*place);
                    dirty = now;
                }
            }
            at = at.saturating_add(places.len() as u64 * granularity);
        }
        Ok(Self { turns })
    }
}

impl Dirty for Changed {
    fn stretch(&self, at: u64, len: u64) -> Result<(bool, u64)> {
        let i = self.turns.partition_point(|t| *t <= at);
        Ok((i % 2 == 1, self.turns.get(i).map_or(len, |t| len.min(t - at))))
    }
}

fn load(node: &dyn Node, which: &str) -> Result<()> {
    let Some(image) = node.qcow2() else {
        return Err(Error::invalid(format!("Block format '{}' used by device '' does not support temporarily loading internal snapshots", node.format())));
    };
    let all = image.snapshots();
    let found = if which.starts_with("snapshot.") {
        let read = crate::options::Opts::parse(which, None)?;
        let (id, name) = (read.get("snapshot.id"), read.get("snapshot.name"));
        all.iter().find(|s| (id.is_some() || name.is_some()) && id.is_none_or(|i| i == s.id) && name.is_none_or(|n| n == s.name))
    } else {
        all.iter().find(|s| s.id == which).or_else(|| all.iter().find(|s| s.name == which))
    };
    image.snapshot_open(&found.ok_or_else(|| Error::new(crate::error::code::ENOENT, "Can't find snapshot"))?.id)
}

/// The words that a snapshot is asked with, before anything is opened.
fn check_snapshot(tool: &Tool, which: &str) -> Run<()> {
    if !which.starts_with("snapshot.") {
        return Ok(());
    }
    let bad = |e: &Error| tool.fault("", e).or_else(|_: i32| tool.stop(format_args!("Failed in parsing snapshot param `{which}'")));
    match crate::options::Opts::parse(which, None) {
        Err(e) => bad(&e),
        Ok(read) => match read.all.iter().find(|(k, _)| k != "snapshot.id" && k != "snapshot.name") {
            Some((key, _)) => bad(&Error::invalid(format!("Invalid parameter '{key}'"))),
            None => Ok(()),
        },
    }
}

fn open(tool: &Tool, a: &Asked) -> Run<(Arc<dyn Node>, Export)> {
    let file = a.opening.name.as_deref().unwrap_or_default();
    let mut warn = |line: &str| tool.error(format_args!("warning: {line}"));
    let disk = Files.open(&a.opening, a.image_opts, &mut warn).or_else(|e| tool.fault(&format!("Failed to blk_new_open '{file}': "), &e))?;
    let node = disk.node().clone();
    if let Some(which) = &a.snapshot {
        load(&*node, which).or_else(|e| tool.fault("Failed to load snapshot: ", &e))?;
    }
    let mut bitmaps: Vec<(String, Arc<dyn Dirty>)> = Vec::new();
    for name in &a.bitmaps {
        if bitmaps.iter().any(|(n, _)| n == name) {
            continue;
        }
        let mut layer = Some(node.clone());
        let found = loop {
            let Some(n) = layer else { break None };
            if let Some(image) = n.qcow2()
                && let Some(b) = image.bitmaps().or_else(|e| tool.fault("", &e))?.into_iter().find(|b| b.name == *name)
            {
                if b.in_use {
                    return tool.stop(format_args!("Bitmap '{name}' is inconsistent and cannot be used"));
                }
                break Some(Changed::read(image, name, b.granularity, node.len()).or_else(|e| tool.fault("", &e))?);
            }
            layer = n.backing();
        };
        match found {
            Some(b) => bitmaps.push((name.clone(), Arc::new(b))),
            None => return tool.stop(format_args!("Bitmap '{name}' is not found")),
        }
    }
    let served: Arc<dyn Node> = if let Some(unmap) = a.detect { Arc::new(Detect::new(node.clone(), unmap)) } else { node.clone() };
    let setup = Setup {
        description: a.description.clone(),
        writable: !a.opening.read_only && node.writable(),
        offset: a.offset,
        discard: a.opening.unmap,
        through: a.opening.cache.through(),
        depth: a.depth,
        bitmaps,
        ..Setup::new(a.name.clone(), served)
    };
    let export = Export::new(setup).or_else(|e| tool.fault("", &e))?;
    Ok((node, export))
}

/// It has the number of this process while it runs.
fn pid_file(tool: &Tool, path: &str) -> Run<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .or_else(|e| tool.stop(format_args!("Could not create '{path}': {}", Error::from(e))))?;
    // SAFETY: a structure of numbers, where all zeros is a valid value.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    // SAFETY: the descriptor is open and the structure lives until the call ends.
    if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETLK, &lock) } < 0 {
        return tool.stop(format_args!("Cannot lock pid file: {}", Error::from(io::Error::last_os_error())));
    }
    let done = f.set_len(0).and_then(|()| writeln!(f, "{}", std::process::id()));
    done.or_else(|e| tool.stop(format_args!("Failed to write pid file: {}", Error::from(e))))?;
    Ok(f)
}

/// The credentials that were named, and who they let in.
fn creds(a: &Asked) -> Result<Option<&objects::Wanted>> {
    let Some(id) = &a.creds else { return Ok(None) };
    match a.objects.iter().find(|o| o.id == *id) {
        None => Err(Error::invalid(format!("No TLS credentials with id '{id}'"))),
        Some(o) if matches!(o.kind, objects::Kind::Tls { .. }) => Ok(Some(o)),
        Some(_) => Err(Error::invalid(format!("Object with id '{id}' is not TLS credentials"))),
    }
}

fn tls_server(a: &Asked, object: Option<&objects::Wanted>) -> Result<Option<Box<dyn Secure>>> {
    let Some(object) = object else { return Ok(None) };
    let allow = match &a.authz {
        None => Allow::Signed,
        Some(id) => {
            let o = a.objects.iter().find(|o| o.id == *id).ok_or_else(|| objects::not_found(id))?;
            Allow::from_object(&o.kind).ok_or_else(|| Error::invalid(format!("Object with id '{id}' does not say here who is let in")))?
        }
    };
    Ok(Some(Box::new(tls::Server::new(object, allow)?)))
}

fn serve(tool: &Tool, a: &Asked, given: Option<Listener>, secure: Option<Box<dyn Secure>>, signals: &OwnedFd, ready: Option<Ready>) -> Run<()> {
    if let Some(which) = &a.snapshot {
        check_snapshot(tool, which)?;
    }
    // Before the disk: whoever comes early waits.
    let listener = match given {
        Some(l) => l,
        None => listen(tool, a)?,
    };
    let (node, export) = open(tool, a)?;
    let name = tool.name.clone();
    let server = Server::new(a.limits, secure, move |text| eprintln!("{name}: {text}")).or_else(|e| tool.fault("", &e))?;
    server.add(export).or_else(|e| tool.fault("", &e))?;
    let given = a.device.as_deref().map(|device| to_kernel(tool, a, &server, device)).transpose()?;
    let pid = a.pid_file.as_deref().map(|path| pid_file(tool, path)).transpose()?;
    std::env::set_current_dir("/").or_else(|e| tool.stop(format_args!("Could not chdir to root directory: {}", Error::from(e))))?;
    if let Some(ready) = ready {
        ready.tell(a.verbose).or_else(|e| tool.stop(format_args!("Failed to go to the background: {}", Error::from(e))))?;
    }
    let ran = server.run(&[listener], Some(signals.as_raw_fd()), !a.persistent);
    if let Some(given) = given {
        given.end();
    }
    server.stop();
    // Whoever wrote was told that it was well: if it is not, it has to be known.
    let closed = node.close();
    if let Some(path) = &a.socket {
        let _ = std::fs::remove_file(PathBuf::from(path));
    }
    let closed = closed.map_err(|e| (e.code, node.file().name().to_string()));
    drop((server, node));
    // Its lock says that there is a server, so it goes with the process: whoever waits for it finds the image free.
    std::mem::forget(pid);
    ran.or_else(|e| tool.fault("Failed to wait for connections: ", &e))?;
    closed.or_else(|(code, name)| tool.stop(format_args!("Failed flush for '{name}' during close: {}", strerror(code))))
}

fn to_kernel(tool: &Tool, a: &Asked, server: &Arc<Server>, device: &str) -> Run<kernel::Given> {
    let (given, left) = kernel::give(server, &a.name, device).or_else(|e| {
        server.stop();
        if let Some(path) = &a.socket {
            let _ = std::fs::remove_file(path);
        }
        tool.fault("", &e)
    })?;
    if left != 0 {
        tool.error(format_args!("warning: the last {left} bytes are not a whole block, and {device} does not have them"));
    }
    if a.verbose {
        eprintln!("NBD device {device} is now connected to {}", a.opening.name.as_deref().unwrap_or_default());
    }
    Ok(given)
}

fn disconnect(tool: &Tool, device: &str) -> Run<()> {
    let f = kernel::open(device).or_else(|e| tool.fault("", &e))?;
    if let Err(e) = kernel::settle(&f) {
        tool.error(format_args!("warning: what was written in {device} last may not be in the disk: {e}"));
    }
    kernel::let_go(&f);
    say(tool, &format!("{device} disconnected\n"))
}

fn list(tool: &Tool, a: &Asked) -> Run<()> {
    let to = match &a.socket {
        Some(path) => Address::Unix(path.into()),
        None => {
            let (host, port) = (a.bind.as_deref().unwrap_or("0.0.0.0"), a.port.as_deref().unwrap_or("10809"));
            match number::number("port", port).ok().and_then(|p| u16::try_from(p).ok()) {
                Some(port) => Address::Tcp(host.into(), port),
                None => return tool.stop(format_args!("address resolution failed for {host}:{port}: Servname not supported for ai_socktype")),
            }
        }
    };
    let secure = match creds(a).or_else(|e| tool.fault("Failed to get TLS creds: ", &e))? {
        None => None,
        Some(object) => {
            let host = if let Address::Tcp(host, _) = &to { Some(host) } else { None };
            let name = a.hostname.as_ref().or(host).map_or("", String::as_str);
            Some(tls::Client::new(object, name).or_else(|e| tool.fault("", &e))?)
        }
    };
    let secure = secure.as_ref().map(|s| s as &dyn Secure);
    let (all, mode) = client::connect(&to).and_then(|s| client::list(s, secure)).or_else(|e| tool.fault("", &e))?;
    say(tool, &shown(&all, mode))
}

/// What comes from the other side goes to a terminal: nothing in it is an order to it.
fn plain(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

fn shown(all: &[Info], mode: Mode) -> String {
    let mut t = format!("exports available: {}\n", all.len());
    for i in all {
        t += &format!(" export: '{}'\n", plain(&i.name));
        if !i.description.is_empty() {
            t += &format!("  description: {}\n", plain(&i.description));
        }
        if let Some(size) = i.size {
            t += &format!("  size:  {size}\n  flags: {:#x} (", i.flags);
            can::NAMES.iter().filter(|(bit, _)| i.flags & bit != 0).for_each(|(_, name)| t += &format!(" {name}"));
            t += " )\n";
        }
        if let Some([least, preferred, largest]) = i.blocks {
            t += &format!("  min block: {least}\n  opt block: {preferred}\n  max block: {largest}\n");
        }
        t += &format!("  transaction size: {}-bit\n", if mode == Mode::Extended { 64 } else { 32 });
        if !i.contexts.is_empty() {
            t += &format!("  available meta contexts: {}\n", i.contexts.len());
            i.contexts.iter().for_each(|c| t += &format!("   {}\n", plain(c)));
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets() {
        for (text, n) in [("12", 12), ("0x1F", 31), ("010", 8), ("0", 0), ("-1", u64::MAX)] {
            assert_eq!(bytes(text), Some(n), "{text}");
        }
        for text in ["1k", "", "+-1", "0x"] {
            assert_eq!(bytes(text), None, "{text}");
        }
    }

    #[test]
    fn a_bitmap_by_its_turns() {
        let c = Changed { turns: vec![0, 10, 30] };
        assert_eq!([c.stretch(0, 100), c.stretch(9, 100), c.stretch(10, 5), c.stretch(10, 100), c.stretch(40, 7)].map(|r| r.unwrap()), [
            (true, 10),
            (true, 1),
            (false, 5),
            (false, 20),
            (true, 7)
        ]);
    }

    #[test]
    fn the_list_as_it_is_printed() {
        let i = Info {
            name: "n\x1b".into(),
            description: "some text".into(),
            size: Some(4194304),
            flags: 0x158f,
            blocks: Some([1, 4096, 33554432]),
            contexts: vec!["base:allocation".into()],
        };
        assert_eq!(
            shown(&[i], Mode::Extended),
            "exports available: 1\n export: 'n?'\n  description: some text\n  size:  4194304\n  \
             flags: 0x158f ( readonly flush fua df multi cache block-status-payload )\n  \
             min block: 1\n  opt block: 4096\n  max block: 33554432\n  transaction size: 64-bit\n  available meta contexts: 1\n   base:allocation\n"
        );
    }
}
