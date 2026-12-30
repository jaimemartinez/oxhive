// From: ui/vnc.c
// From: ui/vnc.h
//
// Release 10.0.16 of QEMU.
//
// QEMU VNC display driver
//
// Copyright (C) 2006 Anthony Liguori
// Copyright (C) 2006 Fabrice Bellard
// Copyright (C) 2009 Red Hat, Inc
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! The server of VNC of a screen: one thread, that sleeps until somebody speaks. While no client waits for a picture nothing looks at the screen, and there is no clock; while one does, it looks about 30 times a second if
//! there are changes, and less and less when there are none.
use super::session::{Act, Auth, Closed, Cursor, Lets, Session};
use super::websocket::{self, WebSocket};
use crate::input::{Inputs, Person};
use crate::keys::{self, Key};
use crate::surface::Surface;
use crate::view::View;
use oxhive_engine_base::Refused;
use rustix::event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll};
use rustix::io::Errno;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// Between a look at the screen and the next one, when it changes and when it has not for a while.
const SOON: Duration = Duration::from_millis(30);
const LATER: Duration = Duration::from_millis(250);
/// A browser has so long to ask, and one that is told to go, to read why.
const TO_ASK: Duration = Duration::from_secs(10);
const TO_GO: Duration = Duration::from_secs(2);
/// So much is read of one before it is the turn of the others.
const READS: usize = 64 << 10;
/// With more than this for one that does not read, nothing more is heard from it.
const FULL: usize = 1 << 20;

/// What the bytes of a client come by. None of them waits: they say `WouldBlock`.
pub trait Stream: Send {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize>;
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize>;
    fn fd(&self) -> BorrowedFd<'_>;
    /// It has something that was read already, that no descriptor will tell of.
    fn has_more(&self) -> bool {
        false
    }
    /// It cannot go on until something can be written.
    fn has_to_write(&self) -> bool {
        false
    }
}

struct Plain<T>(T);

impl<T: Read + Write + AsFd + Send> Stream for Plain<T> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        self.0.read(to)
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

/// Where clients come to.
pub enum Listener {
    Tcp(TcpListener),
    Unix(UnixListener),
}

impl Listener {
    fn fd(&self) -> BorrowedFd<'_> {
        match self {
            Listener::Tcp(l) => l.as_fd(),
            Listener::Unix(l) => l.as_fd(),
        }
    }
    fn quiet(&self) -> io::Result<()> {
        match self {
            Listener::Tcp(l) => l.set_nonblocking(true),
            Listener::Unix(l) => l.set_nonblocking(true),
        }
    }
    fn accept(&self) -> io::Result<(Box<dyn Stream>, String, String)> {
        match self {
            Listener::Tcp(l) => {
                let (s, peer) = l.accept()?;
                tcp(s).map(|(s, here)| (s, here, peer.to_string()))
            }
            Listener::Unix(l) => {
                let (s, _) = l.accept()?;
                s.set_nonblocking(true)?;
                let here = l.local_addr().ok().and_then(|a| Some(a.as_pathname()?.display().to_string())).unwrap_or_default();
                Ok((Box::new(Plain(s)), here, String::new()))
            }
        }
    }
}

fn tcp(s: TcpStream) -> io::Result<(Box<dyn Stream>, String)> {
    s.set_nonblocking(true)?;
    // A key that is pressed goes at once.
    s.set_nodelay(true)?;
    let here = s.local_addr()?.to_string();
    Ok((Box::new(Plain(s)), here))
}

/// What is looked at.
pub trait Screen: Send {
    /// Brings the surface up to date.
    fn look(&mut self);
    fn surface(&mut self) -> &mut Surface;
    /// The picture of the pointer, if it is another one since the last time.
    fn cursor(&mut self) -> Option<Cursor> {
        None
    }
}

impl Screen for View {
    fn look(&mut self) {
        View::look(self);
    }
    fn surface(&mut self) -> &mut Surface {
        &mut self.surface
    }
}

/// Who may be with whom.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Share {
    /// All, whatever they say.
    Ignore,
    /// Whoever wants to be alone is.
    #[default]
    AllowExclusive,
    /// Only those that let others in.
    ForceShared,
}

/// What a client asks of the machine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wish {
    TurnOff,
    Reset,
    Size { width: u16, height: u16 },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Client {
    pub number: u64,
    /// Its address and the one that it came to: `HOST:PORT`, or a path, or nothing.
    pub from: String,
    pub to: String,
    pub websocket: bool,
    /// It has come in.
    pub is_in: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    Connected,
    Initialized,
    Disconnected,
}

type Secure = Box<dyn Fn(Box<dyn Stream>) -> io::Result<Box<dyn Stream>> + Send>;

/// How a server is.
pub struct Settings {
    /// Each one, and whether browsers come to it.
    pub listeners: Vec<(Listener, bool)>,
    /// What clients see as the name of the screen.
    pub name: String,
    pub auth: Auth,
    pub lets: Lets,
    pub share: Share,
    /// So many may be saying who they are. With one more, the one that has been at it the longest goes.
    pub most: usize,
    /// The locks of the keyboard are put as those of the client.
    pub locks: bool,
    pub inputs: Arc<Inputs>,
    pub screen: Box<dyn Screen>,
    /// Puts TLS over what comes. It is needed if `auth` has it.
    pub secure: Option<Secure>,
    /// False if it is not done. It is called by the thread of the server, that waits for it.
    pub wish: Box<dyn Fn(Wish) -> bool + Send>,
    pub tell: Box<dyn Fn(Event, &Client) + Send>,
}

/// What may change while it works.
#[derive(Default)]
struct Common {
    password: Option<Vec<u8>>,
    ends: Option<SystemTime>,
    clients: Vec<Client>,
    drop_all: bool,
    over: bool,
}

struct Shared {
    common: Mutex<Common>,
    bell: OwnedFd,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Common> {
        self.common.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn ring(&self) {
        // If it is full, it is already going to wake up.
        let _ = rustix::io::write(&self.bell, &1u64.to_ne_bytes());
    }
}

/// A server that works until it is dropped.
pub struct Server {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    pub fn new(settings: Settings) -> Result<Server, Refused> {
        let bad = |what: &str, e: io::Error| Refused::new(format!("{what}: {e}"));
        if matches!(settings.auth, Auth::Tls { .. }) && settings.secure.is_none() {
            return Err(Refused::new("VNC with TLS needs its credentials"));
        }
        for (l, _) in &settings.listeners {
            l.quiet().map_err(|e| bad("the address of VNC", e))?;
        }
        let bell = eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).map_err(|e| bad("the bell of VNC", e.into()))?;
        let shared = Arc::new(Shared { common: Mutex::default(), bell });
        let rings = Arc::downgrade(&shared);
        settings.inputs.watch(Box::new(move || {
            if let Some(shared) = rings.upgrade() {
                shared.ring();
            }
        }));
        let its = shared.clone();
        let work = move || Work { place: settings.inputs.has_place(), settings, shared: its, clients: Vec::new(), next: 1, looked: None, every: SOON, text: None, deaf: None }.run();
        let thread = std::thread::Builder::new().name("vnc".into()).spawn(work).map_err(|e| bad("the thread of VNC", e))?;
        Ok(Server { shared, thread: Some(thread) })
    }
    /// Without one nobody comes in, if it is asked for.
    pub fn set_password(&self, password: Option<&[u8]>) {
        self.shared.lock().password = password.filter(|p| !p.is_empty()).map(<[u8]>::to_vec);
    }
    /// From then on the password is not right. `None` is never.
    pub fn set_end(&self, at: Option<SystemTime>) {
        self.shared.lock().ends = at;
    }
    pub fn clients(&self) -> Vec<Client> {
        self.shared.lock().clients.clone()
    }
    pub fn drop_clients(&self) {
        self.shared.lock().drop_all = true;
        self.shared.ring();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.lock().over = true;
        self.shared.ring();
        if let Some(t) = self.thread.take() {
            // It says by itself what happened to it.
            let _ = t.join();
        }
    }
}

struct Peer {
    is: Client,
    stream: Option<Box<dyn Stream>>,
    session: Session,
    browser: Option<WebSocket>,
    /// What goes to it now, and how much of it went.
    wire: Vec<u8>,
    sent: usize,
    person: Person,
    /// Whether it is alone here.
    alone: bool,
    came: Instant,
    /// TLS begins when the last word in the clear has gone.
    secures: bool,
    /// When it goes at the latest, once it was told to.
    goes: Option<Instant>,
    gone: bool,
    /// The locks of the keyboard, as they are after what it pressed.
    locks: u8,
}

impl Peer {
    fn go(&mut self, now: Instant) {
        self.goes.get_or_insert(now + TO_GO);
        self.person.let_all_go();
    }
    fn waiting(&self) -> usize {
        self.wire.len() - self.sent + self.session.out.len()
    }
    fn asks_still(&self) -> bool {
        self.browser.as_ref().is_some_and(|b| !b.is_open()) && self.goes.is_none()
    }
    fn wants_picture(&self) -> bool {
        self.goes.is_none() && self.wire.is_empty() && self.session.wants_picture()
    }
    /// Sends what it can.
    fn flush(&mut self) -> io::Result<()> {
        let Some(stream) = &mut self.stream else { return Ok(()) };
        loop {
            if self.sent == self.wire.len() {
                self.sent = 0;
                self.wire.clear();
                match &mut self.browser {
                    None => std::mem::swap(&mut self.wire, &mut self.session.out),
                    Some(b) if b.is_open() => {
                        b.pong(&mut self.wire);
                        if !self.session.out.is_empty() {
                            websocket::wrap(&self.session.out, &mut self.wire);
                            self.session.out.clear();
                        }
                    }
                    Some(_) => {}
                }
                // A large picture does not keep its room for ever.
                self.session.out.shrink_to(READS);
                if self.wire.is_empty() {
                    self.wire.shrink_to(READS);
                    return Ok(());
                }
            }
            match stream.write(&self.wire[self.sent..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => self.sent += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }
    /// What it said, up to a limit. False if it went away.
    fn hear(&mut self, buffer: &mut [u8]) -> bool {
        let Some(stream) = &mut self.stream else { return false };
        match stream.read(buffer) {
            Ok(0) => false,
            Ok(n) => {
                let Some(b) = &mut self.browser else {
                    self.session.give(&buffer[..n]);
                    return true;
                };
                let mut inner = Vec::new();
                let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                // What it answers goes between two frames: after all that is waiting, that is of whole ones.
                if b.give(&buffer[..n], &mut inner, &mut self.wire, now).is_err() {
                    self.session.out.clear();
                    self.go(Instant::now());
                }
                self.session.give(&inner);
                true
            }
            Err(e) => matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted),
        }
    }
    fn press(&mut self, key: Key, down: bool) {
        self.person.key(key, down);
        if down {
            self.locks ^= match key.name {
                "caps_lock" => CAPITALS,
                "num_lock" => NUMBERS,
                _ => 0,
            };
        }
    }
    /// For one that does not know our lamps: they are put as its key says that they are there.
    fn put_locks(&mut self, sym: u32) {
        let wanted = match sym {
            // The keypad, with its numbers and without them.
            0xffb0..=0xffb9 | 0xffac | 0xffae => (NUMBERS, true),
            0xff95..=0xff9f => (NUMBERS, false),
            0x41..=0x5a | 0x61..=0x7a => {
                let shift = self.person.holds(7 << 16 | 0xe1) || self.person.holds(7 << 16 | 0xe5);
                (CAPITALS, (sym < 0x60) != shift)
            }
            _ => return,
        };
        if (self.locks & wanted.0 != 0) != wanted.1 {
            let name = if wanted.0 == NUMBERS { "num_lock" } else { "caps_lock" };
            if let Some(key) = keys::by_name(name) {
                self.press(key, true);
                self.press(key, false);
            }
        }
    }
    fn key(&mut self, sym: u32, code: Option<u32>, down: bool, locks: bool) {
        let Some(key) = code.and_then(keys::by_number).or_else(|| keys::by_symbol(sym)) else { return };
        if down && locks && !self.session.knows_leds() {
            self.put_locks(sym);
        }
        self.press(key, down);
    }
}

const NUMBERS: u8 = 2;
const CAPITALS: u8 = 4;

struct Work {
    settings: Settings,
    shared: Arc<Shared>,
    clients: Vec<Peer>,
    next: u64,
    looked: Option<Instant>,
    every: Duration,
    place: bool,
    /// Whose clipboard it is, and its text.
    text: Option<(u64, Vec<u8>)>,
    /// Nobody can come in until then: there is no room for one more.
    deaf: Option<Instant>,
}

impl Work {
    fn run(mut self) {
        let mut buffer = vec![0; READS];
        loop {
            let (rings, comes, peers) = match self.wait() {
                Ok(all) => all,
                Err(e) => {
                    eprintln!("VNC ends: {e}");
                    break;
                }
            };
            if rings && self.rung() {
                break;
            }
            let now = Instant::now();
            for n in comes {
                self.accept(n, now);
            }
            for (at, flags) in peers {
                // A fault of ours that one finds closes that one, and no other.
                if catch_unwind(AssertUnwindSafe(|| self.serve(at, flags, &mut buffer, now))).is_err()
                    && let Some(c) = self.clients.get_mut(at)
                {
                    c.gone = true;
                }
            }
            self.look(now);
            for c in &mut self.clients {
                c.gone |= c.flush().is_err();
                let all_went = c.wire.is_empty() && c.session.out.is_empty();
                if c.secures && all_went {
                    c.secures = false;
                    let made = c.stream.take().zip(self.settings.secure.as_ref()).and_then(|(s, secure)| secure(s).ok());
                    c.gone |= made.is_none();
                    c.stream = made;
                    c.session.secured();
                    c.gone |= c.flush().is_err();
                }
                if c.asks_still() && now >= c.came + TO_ASK {
                    c.gone = true;
                }
                c.gone |= c.goes.is_some_and(|at| all_went || now >= at);
            }
            self.sweep();
        }
        self.clients.iter_mut().for_each(|c| c.gone = true);
        self.sweep();
    }

    /// Those that are gone: what they held is let go, and it is told.
    fn sweep(&mut self) {
        if !self.clients.iter().any(|c| c.gone) {
            return;
        }
        let (gone, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut self.clients).into_iter().partition(|c| c.gone);
        self.clients = stay;
        self.shared.lock().clients = self.clients.iter().map(|c| c.is.clone()).collect();
        for c in gone {
            if self.text.as_ref().is_some_and(|t| t.0 == c.is.number) {
                self.text = None;
            }
            (self.settings.tell)(Event::Disconnected, &c.is);
        }
    }

    /// Until something happens, or it is time to do something. Whether the bell rang, to which listeners somebody came, and which clients have something.
    fn wait(&self) -> io::Result<(bool, Vec<usize>, Vec<(usize, PollFlags)>)> {
        let now = Instant::now();
        let mut until = self.deaf;
        let mut at = |t: Instant| until = Some(until.map_or(t, |u| u.min(t)));
        if self.clients.iter().any(Peer::wants_picture) {
            at(self.looked.map_or(now, |l| l + self.every));
        }
        for c in &self.clients {
            if c.asks_still() {
                at(c.came + TO_ASK);
            }
            if let Some(goes) = c.goes {
                at(goes);
            }
            if c.stream.as_ref().is_some_and(|s| s.has_more()) && Self::hears(c) {
                at(now);
            }
        }
        let mut all = vec![PollFd::new(&self.shared.bell, PollFlags::IN)];
        let listens = if self.deaf.is_none() { PollFlags::IN } else { PollFlags::empty() };
        all.extend(self.settings.listeners.iter().map(|(l, _)| PollFd::from_borrowed_fd(l.fd(), listens)));
        let first = all.len();
        for c in &self.clients {
            let Some(s) = &c.stream else { continue };
            let mut flags = PollFlags::empty();
            if Self::hears(c) {
                flags |= PollFlags::IN;
            }
            if c.waiting() > 0 || s.has_to_write() {
                flags |= PollFlags::OUT;
            }
            all.push(PollFd::from_borrowed_fd(s.fd(), flags));
        }
        let wait = until.and_then(|u| Timespec::try_from(u.saturating_duration_since(now)).ok());
        match poll(&mut all, wait.as_ref()) {
            Ok(_) | Err(Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
        let is = |f: &PollFd<'_>| !f.revents().is_empty();
        let comes = all[1..first].iter().enumerate().filter(|(_, f)| is(f)).map(|(n, _)| n).collect();
        // Each one has a stream except while it is being secured, that is never here.
        let peers = all[first..].iter().zip(&self.clients).enumerate().filter(|(_, (f, c))| is(f) || c.stream.as_ref().is_some_and(|s| s.has_more())).map(|(n, (f, _))| (n, f.revents())).collect();
        Ok((is(&all[0]), comes, peers))
    }
    /// One that goes, or does not read, is not heard.
    fn hears(c: &Peer) -> bool {
        c.goes.is_none() && !c.secures && c.waiting() < FULL
    }

    /// Somebody else changed something. True if it is over.
    fn rung(&mut self) -> bool {
        let _ = rustix::io::read(&self.shared.bell, &mut [0u8; 8]);
        let mut common = self.shared.lock();
        let (over, drop_all) = (common.over, std::mem::take(&mut common.drop_all));
        drop(common);
        self.place = self.settings.inputs.has_place();
        let now = Instant::now();
        for c in &mut self.clients {
            if drop_all {
                c.go(now);
            }
            if c.session.is_in() {
                c.session.set_place(self.place);
                c.locks = c.person.lights();
                c.session.set_leds(c.locks);
            }
        }
        over
    }

    fn accept(&mut self, n: usize, now: Instant) {
        let (listener, browser) = &self.settings.listeners[n];
        let (stream, to, from) = match listener.accept() {
            Ok(all) => all,
            Err(e) => {
                // Without descriptors it would be asked again and again.
                if !matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted | io::ErrorKind::ConnectionAborted) {
                    self.deaf = Some(now + Duration::from_secs(1));
                }
                return;
            }
        };
        let mut challenge = [0; 16];
        if !matches!(rustix::rand::getrandom(&mut challenge, rustix::rand::GetRandomFlags::empty()), Ok(16)) {
            return;
        }
        // TLS of a browser goes under it all, and its session has nothing of it.
        let (stream, auth) = match (self.settings.auth, browser) {
            (Auth::Tls { password, .. }, true) => match self.settings.secure.as_ref().map(|s| s(stream)) {
                Some(Ok(s)) => (s, if password { Auth::Password } else { Auth::None }),
                _ => return,
            },
            (auth, _) => (stream, auth),
        };
        let coming = |c: &&mut Peer| !c.is.is_in && c.goes.is_none();
        if self.clients.iter_mut().filter(coming).count() >= self.settings.most.max(1) {
            if let Some(oldest) = self.clients.iter_mut().find(coming) {
                oldest.gone = true;
                oldest.goes = Some(now);
            }
        }
        let is = Client { number: self.next, from, to, websocket: *browser, is_in: false };
        self.next += 1;
        self.shared.lock().clients.push(is.clone());
        (self.settings.tell)(Event::Connected, &is);
        self.clients.push(Peer {
            is,
            stream: Some(stream),
            session: Session::new(auth, self.settings.lets, challenge),
            browser: browser.then(WebSocket::default),
            wire: Vec::new(),
            sent: 0,
            person: Person::new(&self.settings.inputs),
            alone: false,
            came: now,
            secures: false,
            goes: None,
            gone: false,
            locks: 0,
        });
    }

    fn serve(&mut self, at: usize, flags: PollFlags, buffer: &mut [u8], now: Instant) {
        let Some(c) = self.clients.get_mut(at) else { return };
        if !Self::hears(c) {
            c.gone |= flags.intersects(PollFlags::HUP | PollFlags::ERR);
            return;
        }
        if !c.hear(buffer) {
            c.gone = true;
            return;
        }
        while self.clients[at].goes.is_none() {
            let done = match self.clients[at].session.next() {
                Ok(None) => return,
                Ok(Some(act)) => self.act(at, act, now),
                Err(e) => Err(e),
            };
            if done.is_err() {
                self.clients[at].go(now);
            }
        }
    }

    fn act(&mut self, at: usize, act: Act, now: Instant) -> Result<(), Closed> {
        let c = &mut self.clients[at];
        match act {
            Act::Secure => c.secures = true,
            Act::Answer(response) => {
                let common = self.shared.lock();
                let in_time = common.ends.is_none_or(|e| SystemTime::now() < e);
                let right = common.password.as_ref().is_some_and(|p| c.session.is_right(&response, p)) && in_time;
                drop(common);
                c.session.answered(right)?;
            }
            Act::Enter { shared } => self.enter(at, shared, now)?,
            Act::Key { sym, code, down } => {
                c.key(sym, code, down, self.settings.locks);
                self.every = SOON;
            }
            Act::Pointer { buttons, x, y } => {
                let s = self.settings.screen.surface();
                let size = (s.width().min(0xffff) as u16, s.height().min(0xffff) as u16);
                c.person.pointer(if self.place { Ok((x, y)) } else { Err((x, y)) }, size, buttons);
                self.every = SOON;
            }
            Act::HasText => c.session.ask_text(),
            Act::Text(text) => {
                self.text = Some((c.is.number, text));
                self.clients.iter_mut().enumerate().filter(|(n, c)| *n != at && c.session.is_in()).for_each(|(_, c)| c.session.has_text());
            }
            Act::WantsText => {
                if let Some((_, text)) = &self.text {
                    c.session.send_text(text);
                }
            }
            Act::TurnOff => _ = (self.settings.wish)(Wish::TurnOff),
            Act::Reset => _ = (self.settings.wish)(Wish::Reset),
            Act::Size { width, height } => {
                let done = (self.settings.wish)(Wish::Size { width, height });
                c.session.sized(done);
            }
            // There is no sound yet: it is not let.
            Act::Sound(_) | Act::SoundFormat(_) => {}
        }
        Ok(())
    }

    fn enter(&mut self, at: usize, shared: bool, now: Instant) -> Result<(), Closed> {
        let others = |c: &(usize, &mut Peer)| c.0 != at && c.1.is.is_in && c.1.goes.is_none();
        match self.settings.share {
            Share::Ignore => {}
            Share::AllowExclusive if shared => {
                if self.clients.iter_mut().enumerate().filter(others).any(|(_, c)| c.alone) {
                    return Err(Closed("another one is alone here"));
                }
            }
            Share::AllowExclusive => self.clients.iter_mut().enumerate().filter(others).for_each(|(_, c)| c.go(now)),
            Share::ForceShared if !shared => return Err(Closed("it wants to be alone, and nobody may")),
            Share::ForceShared => {}
        }
        // What it sees is of now, and what changed goes to the others.
        self.see(now);
        let c = &mut self.clients[at];
        c.alone = !shared && self.settings.share == Share::AllowExclusive;
        c.session.enter(self.settings.screen.surface(), &self.settings.name);
        c.session.set_place(self.place);
        c.locks = c.person.lights();
        c.session.set_leds(c.locks);
        c.is.is_in = true;
        let is = c.is.clone();
        if let Some(its) = self.shared.lock().clients.iter_mut().find(|c| c.number == is.number) {
            its.is_in = true;
        }
        (self.settings.tell)(Event::Initialized, &is);
        Ok(())
    }

    /// Looks at the screen, and tells all what changed.
    fn see(&mut self, now: Instant) {
        self.looked = Some(now);
        self.settings.screen.look();
        let cursor = self.settings.screen.cursor();
        let surface = self.settings.screen.surface();
        if surface.is_changed() {
            let changed = surface.take();
            self.every = SOON;
            self.clients.iter_mut().filter(|c| c.session.is_in()).for_each(|c| c.session.changed(&changed));
        } else {
            self.every = (self.every * 5 / 4).min(LATER);
        }
        if let Some(cursor) = cursor {
            self.clients.iter_mut().filter(|c| c.session.is_in()).for_each(|c| c.session.set_cursor(&cursor));
        }
    }
    fn look(&mut self, now: Instant) {
        if self.deaf.is_some_and(|d| now >= d) {
            self.deaf = None;
        }
        if !self.clients.iter().any(Peer::wants_picture) || self.looked.is_some_and(|l| now < l + self.every) {
            return;
        }
        self.see(now);
        let surface = self.settings.screen.surface();
        self.clients.iter_mut().filter(|c| c.wants_picture()).for_each(|c| {
            c.gone |= catch_unwind(AssertUnwindSafe(|| c.session.picture(surface))).is_err();
        });
    }
}

/// Of one that is already connected.
pub fn unix(s: UnixStream) -> io::Result<Box<dyn Stream>> {
    s.set_nonblocking(true)?;
    Ok(Box::new(Plain(s)))
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
