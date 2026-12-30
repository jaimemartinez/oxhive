// Own
//! The TLS of whoever does everything in one thread and never waits: over anything that reads and writes, with `WouldBlock` as a socket would say it.

use super::tls::{Engine, Server, cut, later, owner, refused};
use std::io::{self, ErrorKind, IoSlice, Read, Write};

/// What is taken in at once.
const PIECE: usize = 32 << 10;
/// What is encrypted at once, and waits here until it has gone.
const MOST: usize = 64 << 10;

/// A client that has come, on the side of the server. The greeting is done inside of `read` and `write`, which give nothing until it has ended.
pub struct Session<T> {
    inner: T,
    engine: Box<dyn Engine>,
    /// What has come and is not decrypted.
    raw: Box<[u8]>,
    at: usize,
    end: usize,
    /// Encrypted, and how much of it has gone.
    out: Vec<u8>,
    gone: usize,
    holds: bool,
    name: Option<String>,
    /// Why it ended. Nothing works after that.
    why: Option<(ErrorKind, String)>,
}

impl Server {
    pub fn accept<T: Read + Write>(&self, inner: T) -> io::Result<Session<T>> {
        let engine = self.begin().map_err(io::Error::other)?;
        Ok(Session {
            inner,
            engine,
            raw: vec![0; PIECE].into(),
            at: 0,
            end: 0,
            out: Vec::new(),
            gone: 0,
            holds: false,
            name: None,
            why: None,
        })
    }
}

impl<T: Read + Write> Session<T> {
    pub fn get_ref(&self) -> &T {
        &self.inner
    }

    /// The greeting has not ended. How long it may last is for who has the session to say.
    pub fn is_greeting(&self) -> bool {
        self.engine.is_shaking()
    }

    /// There may be something that has come and was not given yet, of which the socket will not tell: `read` has to be called again before waiting for it.
    /// It says no once `read` has said `WouldBlock`.
    pub fn may_have_more(&self) -> bool {
        self.holds
    }

    /// Something waits for the socket to take it: `flush` when it can, and also if somebody only reads.
    pub fn has_to_send(&self) -> bool {
        self.gone < self.out.len() || self.engine.has_out()
    }

    /// The name in the certificate of the other side, as in `CN=a,O=b`, when the greeting has ended. It is only of who was let in with it.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Goes on with the greeting. Whoever reads or writes does not need it.
    pub fn greet(&mut self) -> io::Result<()> {
        self.is_good()?;
        while self.engine.is_shaking() {
            self.step()?;
        }
        Ok(())
    }

    /// Says that nothing more will come. The other side takes it for a cut if it does not hear it.
    pub fn close(&mut self) -> io::Result<()> {
        self.is_good()?;
        self.engine.goodbye();
        self.push()
    }

    fn is_good(&self) -> io::Result<()> {
        self.why.as_ref().map_or(Ok(()), |(kind, why)| Err(io::Error::new(*kind, why.clone())))
    }

    fn end<R>(&mut self, e: io::Error) -> io::Result<R> {
        self.holds = false;
        self.why = Some((e.kind(), e.to_string()));
        Err(e)
    }

    /// All that there is to send, until the socket takes no more.
    fn push(&mut self) -> io::Result<()> {
        loop {
            if self.gone == self.out.len() {
                self.gone = 0;
                self.out.clear();
                // What was much once does not stay with who does nothing.
                self.out.shrink_to(PIECE);
                self.engine.take(&mut self.out);
                if self.out.is_empty() {
                    return Ok(());
                }
            }
            match self.inner.write(&self.out[self.gone..]) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(n) => self.gone += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// Sends what there is and takes in what comes.
    fn step(&mut self) -> io::Result<()> {
        let greeting = self.engine.is_shaking();
        match self.push() {
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                // While it greets each one waits for the other. Later, whoever makes us answer without reading it is not heard any more.
                if greeting || self.engine.is_full() {
                    self.holds = false;
                    return Err(e);
                }
            }
            Err(e) if greeting => return self.end(e),
            // It may have sent something before it went.
            _ => {}
        }
        if self.at == self.end {
            match self.inner.read(&mut self.raw) {
                Ok(0) if greeting => return self.end(io::Error::new(ErrorKind::ConnectionAborted, cut())),
                Ok(n) => (self.at, self.end) = (0, n),
                Err(e) if e.kind() == ErrorKind::Interrupted => return Ok(()),
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    self.holds = false;
                    return Err(e);
                }
                Err(e) => return self.end(e),
            }
        }
        match self.engine.feed(&self.raw[self.at..self.end]) {
            Ok(n) => self.at += n,
            Err(e) => {
                // So that the other side knows why, if it is still there.
                let _ = self.push();
                let e = if greeting { io::Error::new(ErrorKind::ConnectionAborted, refused(&e)) } else { later(e) };
                return self.end(e);
            }
        }
        if greeting && !self.engine.is_shaking() {
            self.name = self.engine.certificate().and_then(|c| owner(&c));
            // The first request may have come together with the end of the greeting.
            self.holds = true;
            if let Err(e) = self.push()
                && e.kind() != ErrorKind::WouldBlock
            {
                return self.end(e);
            }
        }
        Ok(())
    }
}

impl<T: Read + Write> Read for Session<T> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        self.greet()?;
        if into.is_empty() {
            return Ok(0);
        }
        loop {
            match self.engine.read(into) {
                Ok(Some(n)) => {
                    self.holds = n > 0;
                    return Ok(n);
                }
                Ok(None) => self.step()?,
                Err(e) => return self.end(later(e)),
            }
        }
    }
}

impl<T: Read + Write> Write for Session<T> {
    /// What it takes is encrypted and goes when it can. It takes no more until that has gone.
    fn write(&mut self, from: &[u8]) -> io::Result<usize> {
        self.greet()?;
        if from.is_empty() {
            return Ok(0);
        }
        self.flush()?;
        match self.engine.write(&[IoSlice::new(&from[..from.len().min(MOST)])]) {
            Ok(0) => self.end(ErrorKind::WriteZero.into()),
            Err(e) => self.end(later(e)),
            Ok(n) => {
                // It has been taken: if it fails, it is said the next time.
                let _ = self.push();
                Ok(n)
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.is_good()?;
        match self.push() {
            Err(e) if e.kind() != ErrorKind::WouldBlock => self.end(e),
            r => r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::stream::{Secure, Socket};
    use super::super::tls::tests::{authority, object, plain};
    use super::super::tls::{Allow, Client, Credentials, reload};
    use super::*;
    use crate::crypto::{Hidden, secret};
    use crate::options::objects::{Tls, Wanted};
    use std::collections::BTreeMap;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::sync::Arc;

    /// At most so many bytes each time, and every second time nothing. 0: as it is.
    struct Drips(UnixStream, usize, bool);

    impl Drips {
        fn turn(&mut self, len: usize) -> io::Result<usize> {
            self.2 = !self.2;
            match self.1 {
                0 => Ok(len),
                _ if self.2 => Err(ErrorKind::WouldBlock.into()),
                most => Ok(len.min(most)),
            }
        }
    }

    impl Read for Drips {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            let n = self.turn(into.len())?;
            self.0.read(&mut into[..n])
        }
    }

    impl Write for Drips {
        fn write(&mut self, from: &[u8]) -> io::Result<usize> {
            let n = self.turn(from.len())?;
            self.0.write(&from[..n])
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Gives back all that comes, and waits only for the socket. What ended it, and the name.
    fn echo(server: &Server, socket: UnixStream, most: usize) -> (io::Result<()>, Option<String>) {
        socket.set_nonblocking(true).unwrap();
        let fd = socket.as_raw_fd();
        let mut s = server.accept(Drips(socket, most, false)).unwrap();
        let (mut left, mut b) = (Vec::new(), [0; 1000]);
        loop {
            if !left.is_empty() {
                match s.write(&left) {
                    Ok(n) => drop(left.drain(..n)),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                    Err(e) => return (Err(e), None),
                }
            }
            match s.flush() {
                Err(e) if e.kind() != ErrorKind::WouldBlock => return (Err(e), None),
                _ => {}
            }
            let room = left.len() < 100_000;
            if room {
                match s.read(&mut b) {
                    Ok(0) => return (Ok(()), s.name().map(Into::into)),
                    Ok(n) => left.extend(&b[..n]),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => assert!(!s.may_have_more()),
                    Err(e) => {
                        assert_eq!(s.read(&mut b).unwrap_err().to_string(), e.to_string());
                        return (Err(e), None);
                    }
                }
            }
            if !(room && s.may_have_more()) {
                let sends = s.has_to_send() || !left.is_empty();
                let events = if room { libc::POLLIN } else { 0 } | if sends { libc::POLLOUT } else { 0 };
                let mut p = libc::pollfd { fd, events, revents: 0 };
                // SAFETY: one element that lives until the call ends.
                assert_eq!(unsafe { libc::poll(&mut p, 1, 10_000) }, 1, "it waited for something that had come");
            }
        }
    }

    fn talk(server: &Server, client: &Client, most: usize, says_goodbye: bool) -> (io::Result<()>, Option<String>) {
        const LEN: usize = 300_000;
        let (ours, theirs) = UnixStream::pair().unwrap();
        std::thread::scope(|t| {
            let ended = t.spawn(|| echo(server, theirs, most));
            if let Ok(c) = client.wrap(Arc::new(Socket::unix(ours))) {
                let data: Vec<u8> = (0..LEN).map(|i| (i / 7) as u8).collect();
                t.spawn({
                    let (c, data) = (c.clone(), data.clone());
                    move || data.chunks(70_001).for_each(|d| c.send(&mut [IoSlice::new(d)]).unwrap())
                });
                let (mut back, mut at) = (vec![0; LEN], 0);
                while at < LEN {
                    match c.receive(&mut back[at..]) {
                        Ok(n) if n > 0 => at += n,
                        // With TLS 1.3 who has a certificate that is not good hears of it after the greeting.
                        _ => break,
                    }
                }
                assert!(at == 0 || back == data);
                if says_goodbye { c.close() } else { c.hang() }
            }
            ended.join().unwrap()
        })
    }

    #[test]
    fn it_never_waits_and_loses_nothing() {
        let ca = authority();
        let dir = ca.folder("session", "a");
        std::fs::write(dir.join("keys.psk"), "one:00112233445566778899aabbccddeeff\n").unwrap();
        let of = |kind, server| match kind {
            Tls::X509 => object(&dir, server),
            Tls::Psk => plain(kind, Some(&dir), server, (!server).then_some("one")),
            Tls::Anon => plain(kind, None, server, None),
        };
        for kind in [Tls::X509, Tls::Psk, Tls::Anon] {
            let certs = matches!(kind, Tls::X509);
            let server = Server::new(&of(kind, true), Allow::Signed).unwrap();
            let client = Client::new(&of(kind, false), if certs { "disks.test" } else { "" }).unwrap();
            assert_eq!(server.has_certificates(), certs);
            for most in [0, 1000, 77] {
                let (ended, name) = talk(&server, &client, most, true);
                ended.unwrap();
                assert_eq!(name.as_deref(), certs.then_some("CN=a,O=some\\, others"));
            }
            let why = talk(&server, &client, 0, false).0.unwrap_err();
            assert!(why.to_string().contains("non-properly terminated"), "{why}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_not_tls_ends_it() {
        let ca = authority();
        let dir = ca.folder("nonsense", "a");
        let server = Server::new(&object(&dir, true), Allow::Signed).unwrap();
        let mut x = 7u64;
        for round in 0..200 {
            let (mut ours, theirs) = UnixStream::pair().unwrap();
            let bytes: Vec<u8> = (0..500)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x as u8
                })
                .collect();
            // Some seem the beginning of a greeting.
            ours.write_all(if round % 2 == 0 { &[] } else { &[22, 3, 1, 1, 200, 1, 0, 1] }).unwrap();
            ours.write_all(&bytes).unwrap();
            ours.shutdown(std::net::Shutdown::Write).unwrap();
            assert!(echo(&server, theirs, 0).0.is_err());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn contents(dir: &Path) -> BTreeMap<String, Hidden> {
        let read = |n: &str| (n.to_string(), Hidden::of(&std::fs::read(dir.join(n)).unwrap()));
        ["ca-cert.pem", "server-cert.pem", "server-key.pem"].map(read).into()
    }

    #[test]
    fn other_credentials_are_for_who_comes_later_and_only_if_they_are_good() {
        let (one, two) = (authority().folder("again-one", "a"), authority().folder("again-two", "b"));
        let id = "again".to_string();
        secret::add(&Wanted { id: id.clone(), ..object(&one, true) }).unwrap();
        let all = Credentials::new(secret::other(&id).unwrap(), Allow::Signed).unwrap();
        let clients = [&one, &two].map(|dir| Client::new(&object(dir, false), "disks.test").unwrap());
        let let_in = |s: &Server| [0, 1].map(|n| talk(s, &clients[n], 0, true).0.is_ok());
        let before = all.now().unwrap();
        assert_eq!(let_in(&before), [true, false]);
        assert!(Arc::ptr_eq(&before, &all.now().unwrap()));
        let mut bad = contents(&two);
        // The key of another.
        bad.insert("server-key.pem".into(), Hidden::of(&std::fs::read(one.join("server-key.pem")).unwrap()));
        assert!(reload(&id, Some(&bad)).is_err());
        bad.remove("server-key.pem");
        assert!(reload(&id, Some(&bad)).is_err());
        let mut more = contents(&two);
        more.insert("other.pem".into(), Hidden::of(b""));
        assert!(reload(&id, Some(&more)).unwrap_err().to_string().contains("has no file 'other.pem'"));
        assert!(reload("nobody", None).is_err());
        assert!(Arc::ptr_eq(&before, &all.now().unwrap()));
        // It does not look at the files.
        reload(&id, Some(&contents(&two))).unwrap();
        assert_eq!((let_in(&all.now().unwrap()), let_in(&before)), ([false, true], [true, false]));
        reload(&id, None).unwrap();
        assert_eq!(let_in(&all.now().unwrap()), [true, false]);
        // Another with the same name is not this one.
        assert!(secret::remove(&id));
        secret::add(&Wanted { id: id.clone(), ..object(&two, true) }).unwrap();
        assert_eq!(let_in(&all.now().unwrap()), [true, false]);
        assert!(secret::remove(&id));
        for d in [one, two] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }
}
