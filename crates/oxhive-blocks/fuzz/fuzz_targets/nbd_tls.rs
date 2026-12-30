// Own
//! What a stranger says to TLS, before it, in the middle of its greeting and inside of it: the server and the client answer or leave, and never wait when
//! nothing else can come. It needs the program `openssl`, for certificates that it makes at the beginning.
//!
//!     cargo +nightly fuzz run nbd_tls -- -max_total_time=300 -max_len=2048

#![no_main]

use libfuzzer_sys::fuzz_target;
use oxhive_blocks::memory::Memory;
use oxhive_blocks::nbd::export::{Export, Setup};
use oxhive_blocks::nbd::proto::{OPTION, opt};
use oxhive_blocks::nbd::server::{Limits, Server};
use oxhive_blocks::nbd::stream::{Secure, Socket};
use oxhive_blocks::nbd::tls::{self, Allow};
use oxhive_blocks::options::objects::{Kind, Tls, Wanted};
use oxhive_blocks::raw::Raw;
use std::io::{ErrorKind, IoSlice, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(20);
const KINDS: [Tls; 3] = [Tls::X509, Tls::Psk, Tls::Anon];

fn object(kind: Tls, server: bool, dir: &Path) -> Wanted {
    let dir = Some(dir.to_str().unwrap().into());
    let kind = Kind::Tls { kind, server, dir, verify_peer: true, priority: None, sanity_check: true, passwordid: None, username: None };
    Wanted { id: "t".into(), kind }
}

/// An authority and one certificate, which serves both sides, and a shared key.
fn folder() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("oxhive-fuzz-tls-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let run = |words: &str| {
        let done = Command::new("openssl").args(words.split(' ')).current_dir(&dir).output().expect("the program openssl is needed");
        assert!(done.status.success(), "{words}: {}", String::from_utf8_lossy(&done.stderr));
    };
    std::fs::write(dir.join("ext"), "subjectAltName=DNS:disks.test\nbasicConstraints=CA:FALSE\n").unwrap();
    run("req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 3650 -subj /CN=authority -keyout ca-key.pem -out ca-cert.pem");
    run("req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj /CN=one -keyout server-key.pem -out one.csr");
    run("x509 -req -in one.csr -CA ca-cert.pem -CAkey ca-key.pem -CAcreateserial -days 3650 -extfile ext -out server-cert.pem");
    std::fs::copy(dir.join("server-key.pem"), dir.join("client-key.pem")).unwrap();
    std::fs::copy(dir.join("server-cert.pem"), dir.join("client-cert.pem")).unwrap();
    std::fs::write(dir.join("keys.psk"), "qemu:00112233445566778899aabbccddeeff\n").unwrap();
    dir
}

struct Side {
    server: Arc<Server>,
    client: tls::Client,
}

fn sides() -> &'static [Side] {
    static SIDES: OnceLock<Vec<Side>> = OnceLock::new();
    SIDES.get_or_init(|| {
        let dir = folder();
        let disk = Memory::new();
        oxhive_blocks::bytes::Bytes::set_len(&disk, 1 << 20).unwrap();
        let disk = Arc::new(Raw::new(Arc::new(disk), true).unwrap());
        let make = |kind| {
            let secure = tls::Server::new(&object(kind, true, &dir), Allow::Signed).unwrap();
            let server = Server::new(Limits { greeting: Some(PATIENCE), ..Limits::default() }, Some(Box::new(secure)), |_| ()).unwrap();
            server.add(Export::new(Setup::new("n", disk.clone())).unwrap()).unwrap();
            Side { server, client: tls::Client::new(&object(kind, false, &dir), "disks.test").unwrap() }
        };
        let all: Vec<_> = KINDS.into_iter().map(make).collect();
        // If the way in is not right, nothing of what follows would reach TLS.
        for s in &all {
            let mut ours = reach(&s.server);
            asks(&mut ours).unwrap();
            assert!(s.client.wrap(Arc::new(Socket::unix(ours))).is_ok(), "the two sides do not understand each other");
        }
        all
    })
}

fn reach(server: &Arc<Server>) -> UnixStream {
    let (ours, theirs) = UnixStream::pair().unwrap();
    ours.set_read_timeout(Some(PATIENCE)).unwrap();
    server.attend(Socket::unix(theirs));
    ours
}

/// The greeting until TLS begins.
fn asks(s: &mut UnixStream) -> std::io::Result<()> {
    s.read_exact(&mut [0; 18])?;
    s.write_all(&[&3u32.to_be_bytes()[..], &OPTION.to_be_bytes(), &opt::STARTTLS.to_be_bytes(), &0u32.to_be_bytes()].concat())?;
    s.read_exact(&mut [0; 20])
}

fn until_it_leaves(mut receive: impl FnMut(&mut [u8]) -> std::io::Result<usize>) {
    let mut b = [0; 32 << 10];
    loop {
        match receive(&mut b) {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => {
                assert!(!matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut), "it neither answers nor leaves");
                return;
            }
        }
    }
}

/// Takes what comes to the other side, with some bytes changed: each change is a place, counted from the last one, and what is put on it.
fn pass(mut from: UnixStream, mut to: UnixStream, changes: &[u8]) {
    let mut changes = changes.chunks_exact(3);
    let mut next = |at: usize| changes.next().map(|c| (at + (c[0] as usize) + ((c[1] as usize & 7) << 8), c[2] | 1));
    // A length that was changed has both sides waiting for each other. That is for their clocks, and here it would only take time.
    from.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    let (mut at, mut change) = (0, next(0));
    let mut b = [0; 16 << 10];
    loop {
        let n = match from.read(&mut b) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        while let Some((place, what)) = change.filter(|c| c.0 < at + n) {
            b[place - at] ^= what;
            change = next(place + 1);
        }
        at += n;
        if to.write_all(&b[..n]).is_err() {
            break;
        }
    }
    let _ = to.shutdown(Shutdown::Write);
    let _ = from.shutdown(Shutdown::Read);
}

fuzz_target!(|said: &[u8]| {
    let Some((how, said)) = said.split_first() else { return };
    let side = &sides()[(how >> 2) as usize % KINDS.len()];
    let own = |s: UnixStream| {
        let s = Socket::unix(s);
        s.limit(Some(PATIENCE)).unwrap();
        Arc::new(s)
    };
    match how & 3 {
        // Instead of the greeting of TLS.
        0 => {
            let mut s = reach(&side.server);
            asks(&mut s).unwrap();
            let _ = s.write_all(said);
            let _ = s.shutdown(Shutdown::Write);
            until_it_leaves(|b| s.read(b));
        }
        // Inside of it: options, and anything else.
        1 => {
            let mut s = reach(&side.server);
            asks(&mut s).unwrap();
            let end = s.try_clone().unwrap();
            let Ok(s) = side.client.wrap(own(s)) else { panic!("a good greeting did not go well") };
            if s.send(&mut [IoSlice::new(said)]).is_ok() {
                let _ = end.shutdown(Shutdown::Write);
                until_it_leaves(|b| s.receive(b));
            }
        }
        // Somebody in between, who changes something in each way.
        2 => {
            let mut s = reach(&side.server);
            asks(&mut s).unwrap();
            let (ours, middle) = UnixStream::pair().unwrap();
            let (there, back) = said.split_at(said.len() / 2);
            std::thread::scope(|t| {
                let (s2, m2) = (s.try_clone().unwrap(), middle.try_clone().unwrap());
                t.spawn(move || pass(middle, s, there));
                t.spawn(move || pass(s2, m2, back));
                if let Ok(s) = side.client.wrap(own(ours)) {
                    s.close();
                }
            });
        }
        // A server that says anything to the client.
        _ => {
            let (ours, mut theirs) = UnixStream::pair().unwrap();
            theirs.write_all(said).unwrap();
            theirs.shutdown(Shutdown::Write).unwrap();
            if let Err(why) = side.client.wrap(own(ours)) {
                assert!(!why.contains("timed out"), "it waited for what cannot come");
            }
        }
    }
});
