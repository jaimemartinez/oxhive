//! The live screen of the machines. The design and its reasons are in `docs/SCREEN.md`.
//!
//! QEMU draws for one client only, this one, over a connection that is handed to it: nobody else
//! finds a door. From here each browser gets what it lacks to see the last picture, as fast as its
//! network and its processor take it. Nothing is kept or asked of QEMU while nobody looks.

mod encode;
mod flow;
mod rfb;
pub mod session;
mod sound;
mod pace;
mod port;
mod phone;
mod tools;

pub use session::{PING, SILENT, Visit, Watch, same_site, watch};
pub use port::{Port, place};
pub use tools::{CHARDEV as TOOLS, off};

use encode::Marks;
use rfb::{Event, Picture, Shape};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, mpsc};
use tools::{Caps, FileNow, Heard, Piece};

/// People looking at one machine. Each one costs a copy of its picture.
const MAX_SEATS: usize = 8;
/// Whoever took a picture this short ago is still looking.
const LATELY: Duration = Duration::from_millis(200);
/// Somebody may be back at once: the page was reloaded, or the network went for a moment.
const LINGER: Duration = Duration::from_secs(5);
/// QEMU looks at the screen less and less often while nothing changes there, down to once every
/// three seconds, and right after a key it looks too early and then waits 80 ms. An empty message
/// of this kind makes it look again in 30 ms at most.
const NUDGE: [u8; 8] = [6, 0, 0, 0, 0, 0, 0, 0];
/// How often it is asked, and until how long after the last key or change.
const PACE: [(Duration, Duration); 3] = [
    (Duration::from_millis(300), Duration::from_millis(15)),
    (Duration::from_secs(3), Duration::from_millis(60)),
    (Duration::MAX, Duration::from_millis(250)),
];
/// To the tools that do not answer: the first wait and the longest one.
const GREET: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(30));
const REOPEN: Duration = Duration::from_secs(1);
/// Whoever has the keyboard and does not answer to somebody who asks for it.
const ANSWER: Duration = Duration::from_secs(15);

/// Of 20 ms.
const MAX_SOUNDS: usize = 15;
const MAX_FINGERS: u8 = 10;
/// The clock of the fingers. The hands of an Android live no longer than this process, so they always hear the same one.
static BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);

fn clock() -> i64 {
    BEGAN.elapsed().as_millis() as i64
}

/// Typed at once.
const MAX_WRITTEN: usize = 256;
const MAX_FILE: u64 = 4 << 30;
/// What a browser may send of a file before the rest has left.
const FILE_AHEAD: u64 = 4 * tools::MAX_PIECE as u64;

pub trait Wire: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Wire for T {}

/// What a machine is seen and used through.
pub struct Wires {
    pub screen: Box<dyn Wire>,
    /// Towards the tools inside, if the machine has a port for them.
    pub tools: Option<Door>,
}

/// Opens the way to the tools each time that it is needed.
pub type Door = Box<dyn Fn() -> Opening + Send + Sync>;
pub type Opening = std::pin::Pin<Box<dyn Future<Output = Option<Box<dyn Wire>>> + Send>>;

/// The one of each machine, while somebody looks.
#[derive(Default)]
pub struct Screen(tokio::sync::Mutex<Option<Arc<Hub>>>);

pub struct Hub {
    picture: RwLock<Picture>,
    state: Mutex<State>,
    to_qemu: mpsc::Sender<Vec<u8>>,
    to_tools: mpsc::Sender<ToTools>,
    /// Somebody can take another picture.
    wanted: Notify,
    empty: Notify,
    touched: Mutex<Instant>,
    /// When somebody last did something to the machine, which its own changes are not.
    used: Mutex<Option<Instant>>,
}

/// What goes to the tools inside, and how much of it is of the file that is being sent.
struct ToTools(Vec<u8>, u64);

/// A file on its way to the machine. One at a time.
struct Sending {
    seat: u32,
    id: u32,
    size: u64,
    /// Given to us, and already on the way inside.
    got: u64,
    gone: u64,
    now: Option<FileNow>,
    news: bool,
}

#[derive(Default)]
struct State {
    seats: BTreeMap<u32, Seat>,
    next: u32,
    shape: Option<Arc<Shape>>,
    relative: bool,
    leds: u8,
    /// Whether the guest can change the size of its screen; not known until somebody asks.
    resizes: Option<bool>,
    control: Option<u32>,
    asking: Option<(u32, Instant)>,
    over: Option<String>,
    /// `None` without a port for them; and if somebody answers there.
    tools: Option<Option<Caps>>,
    /// Goes up each time that a text is copied inside; 0 when there is none.
    copied: u32,
    copies: u32,
    /// What a person gave to the machine, until something else is copied there.
    held: Option<Arc<str>>,
    /// Who asked for what was copied inside.
    fetching: Option<u32>,
    sending: Option<Sending>,
    files: u32,
    /// Who asked for the files of an Android, or for a piece of one.
    taking: Option<u32>,
    /// Of an Android, in quarters: its picture comes always from the same side.
    turned: Option<u8>,
    /// It could not be told that some finger left: until it is, no other one is, or it would seem to be that one, jumping.
    stuck: bool,
}

struct Seat {
    user: String,
    marks: Marks,
    /// It can be sent another picture now.
    ready: bool,
    /// When it could last take one.
    lately: Option<Instant>,
    shape_sent: bool,
    news: bool,
    keys: Vec<u8>,
    buttons: u8,
    at: (u16, u16),
    text: Option<String>,
    taken: Option<Taken>,
    listens: bool,
    /// The fingers that it has on the screen of an Android, and the pace of its clock.
    touches: u8,
    pace: pace::Pace,
    sounds: VecDeque<Arc<[u8]>>,
    wake: Arc<Notify>,
}

/// The place of somebody who looks. When it is dropped, the keys that it held are released.
pub struct Place {
    pub hub: Arc<Hub>,
    id: u32,
    pub wake: Arc<Notify>,
}

/// What an Android gives of its downloads.
pub enum Taken {
    Files(Vec<(String, u64)>),
    Piece(Option<Piece>),
}

/// What there is to tell to one browser.
pub struct News {
    pub marks: Option<Marks>,
    pub shape: Option<Option<Arc<Shape>>>,
    pub state: Option<Value>,
    /// What was copied inside, because this one asked for it.
    pub text: Option<String>,
    pub taken: Option<Taken>,
    pub file: Option<Value>,
    pub sounds: Vec<Arc<[u8]>>,
    pub over: Option<String>,
}

impl Screen {
    /// Joins those who are looking or, if nobody is, asks QEMU for the screen with `connect`.
    pub async fn enter<F: Future<Output = anyhow::Result<Wires>>>(&self, user: &str, connect: impl FnOnce() -> F) -> anyhow::Result<Place> {
        let mut hub = self.0.lock().await;
        if let Some(h) = hub.as_ref()
            && let Some(p) = h.clone().sit(user)?
        {
            return Ok(p);
        }
        let new = tokio::time::timeout(Duration::from_secs(10), async { Hub::start(connect().await?).await }).await.map_err(|_| anyhow::anyhow!("QEMU does not answer"))??;
        *hub = Some(new.clone());
        new.sit(user)?.ok_or_else(|| anyhow::anyhow!("The screen was closed at once"))
    }

    /// Before QEMU goes away on purpose, such as when the machine moves to another node.
    pub async fn close(&self, why: &str) {
        if let Some(h) = self.0.lock().await.take() {
            h.end(why);
        }
    }

    pub async fn looking(&self) -> usize {
        self.0.lock().await.as_ref().map_or(0, |h| h.state.lock().unwrap().seats.len())
    }
}

impl Hub {
    async fn start(wires: Wires) -> anyhow::Result<Arc<Self>> {
        let (r, mut w) = tokio::io::split(wires.screen);
        let mut reader = rfb::begin(tokio::io::BufReader::with_capacity(256 << 10, r), &mut w).await?;
        let (to_qemu, mut from_seats) = mpsc::channel::<Vec<u8>>(512);
        let (to_tools, from_us) = mpsc::channel(64);
        let hub = Arc::new(Self {
            picture: RwLock::new(Picture::new(reader.picture.w, reader.picture.h)),
            state: Mutex::new(State { tools: wires.tools.is_some().then_some(None), ..Default::default() }),
            to_qemu,
            to_tools,
            wanted: Notify::new(),
            empty: Notify::new(),
            touched: Mutex::new(Instant::now()),
            used: Mutex::default(),
        });

        if let Some(door) = wires.tools {
            tokio::spawn(hub.clone().talk(door, from_us));
        }
        let this = hub.clone();
        let writing = async move {
            loop {
                let calm = this.touched.lock().unwrap().elapsed();
                let pace = PACE.iter().find(|(until, _)| calm < *until).map_or(PACE[2].1, |p| p.1);
                let next = tokio::select! {
                    m = from_seats.recv() => m,
                    _ = tokio::time::sleep(pace) => {
                        if this.somebody_looks() { Some(NUDGE.to_vec()) } else { continue }
                    }
                };
                let Some(mut m) = next else { return };
                while let Ok(more) = from_seats.try_recv() {
                    m.extend(more);
                }
                if w.write_all(&m).await.is_err() {
                    return;
                }
            }
        };
        // The next picture is asked for when somebody can take it. Reading does not wait for that:
        // sound, the pointer and the end come at any time.
        let owed = Arc::new((Mutex::new(None), Notify::new()));
        let (this, owes) = (hub.clone(), owed.clone());
        let asking = async move {
            loop {
                owes.1.notified().await;
                this.wait_for_somebody().await;
                let next = owes.0.lock().unwrap().take();
                if let Some((changed, w, h)) = next {
                    let _ = this.to_qemu.send(rfb::ask(changed, w, h).to_vec()).await;
                }
            }
        };
        let this = hub.clone();
        let reading = async move {
            // The first time, all of it: QEMU only tells what changes from then on.
            let (mut changed, mut asked) = (false, false);
            let mut sound = sound::Sound::default();
            loop {
                if !asked {
                    *owed.0.lock().unwrap() = Some((changed, reader.picture.w, reader.picture.h));
                    owed.1.notify_one();
                    (changed, asked) = (true, true);
                }
                for e in reader.next().await? {
                    match e {
                        Event::Drawn(rects) => {
                            asked = false;
                            this.draw(&reader.picture, &rects);
                        }
                        Event::Resized => {
                            (changed, asked) = (false, false);
                            *this.picture.write().unwrap() = Picture::new(reader.picture.w, reader.picture.h);
                            this.tell(|s| {
                                let all = Marks::all(&this.picture.read().unwrap());
                                s.seats.values_mut().for_each(|p| p.marks = all.clone());
                            });
                        }
                        Event::Shape(shape) => this.tell(|s| {
                            s.shape = Some(Arc::new(shape));
                            s.seats.values_mut().for_each(|p| p.shape_sent = false);
                        }),
                        Event::Relative(on) => this.tell(|s| s.relative = on),
                        Event::Leds(l) => this.tell(|s| s.leds = l),
                        Event::Resizes(yes) => this.tell(|s| s.resizes = Some(yes)),
                        Event::Bell => {}
                        Event::Sound(b) => {
                            let pieces: Vec<Arc<[u8]>> = sound.add(&b).into_iter().map(Into::into).collect();
                            let mut s = this.state.lock().unwrap();
                            for p in s.seats.values_mut().filter(|p| p.listens && !pieces.is_empty()) {
                                p.sounds.extend(pieces.iter().cloned());
                                // Late sound is worth nothing.
                                let old = p.sounds.len().saturating_sub(MAX_SOUNDS);
                                p.sounds.drain(..old);
                                p.wake.notify_one();
                            }
                        }
                    }
                }
            }
            #[allow(unreachable_code)]
            anyhow::Ok(())
        };
        let this = hub.clone();
        tokio::spawn(async move {
            let why = tokio::select! {
                r = reading => r.err().map_or(String::new(), |e| format!("{e:#}")),
                _ = writing => "QEMU closed its screen".into(),
                () = asking => String::new(),
                _ = this.nobody_left() => "nobody looks".into(),
            };
            this.end(&why);
        });
        Ok(hub)
    }

    /// With the tools inside. Without them, or if they say something strange, the rest goes on.
    async fn talk(self: Arc<Self>, door: Door, mut out: mpsc::Receiver<ToTools>) {
        while self.state.lock().unwrap().over.is_none() {
            if let Some(io) = door().await {
                self.clone().talk_once(io, &mut out).await;
            }
            // What was for the one that is gone.
            while out.try_recv().is_ok() {}
            tokio::time::sleep(REOPEN).await;
        }
    }

    async fn talk_once(self: Arc<Self>, io: Box<dyn Wire>, out: &mut mpsc::Receiver<ToTools>) {
        let (r, mut w) = tokio::io::split(io);
        let mut reader = tools::Reader::new(tokio::io::BufReader::new(r));
        let hears = async {
            loop {
                match reader.next().await {
                    Ok(Some(h)) => self.heard(h),
                    Ok(None) => {}
                    Err(_) => return,
                }
            }
        };
        let says = async {
            let (mut m, mut wait) = (ToTools(tools::announce(true), 0), GREET.0);
            // QEMU keeps it until somebody opens the port inside.
            while w.write_all(&m.0).await.is_ok() {
                if m.1 > 0 {
                    self.filed(|f| f.gone += m.1);
                }
                // What was behind has already gone.
                if out.is_empty() && std::mem::take(&mut self.state.lock().unwrap().stuck) {
                    m = ToTools(tools::touch(clock(), &[0]), 0);
                    continue;
                }
                // A greeting may get lost while the port is opened inside, and the tools may start later.
                m = loop {
                    match tokio::time::timeout(wait, out.recv()).await {
                        Ok(Some(next)) => break next,
                        Ok(None) => return,
                        Err(_) if self.state.lock().unwrap().tools == Some(None) => {
                            wait = (wait * 2).min(GREET.1);
                            break ToTools(tools::announce(true), 0);
                        }
                        Err(_) => {}
                    }
                };
            }
        };
        let over = async {
            while self.state.lock().unwrap().over.is_none() {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        };
        tokio::select! { _ = hears => {} _ = says => {} _ = over => {} }
        self.filed(|f| f.now = Some(FileNow::Refused("The machine stopped listening")));
        self.tell(|s| (s.tools, s.copied, s.held, s.fetching, s.taking, s.turned, s.stuck) = (s.tools.map(|_| None), 0, None, None, None, None, false));
    }

    fn heard(&self, h: Heard) {
        match h {
            Heard::Here { caps, asks } => {
                self.tell(|s| s.tools = Some(Some(caps)));
                if asks {
                    self.to_guest(tools::announce(false));
                }
            }
            Heard::Copied(text) => self.tell(|s| {
                s.held = None;
                s.copies = s.copies.wrapping_add(1).max(1);
                s.copied = if text { s.copies } else { 0 };
            }),
            Heard::Emptied => self.tell(|s| s.copied = 0),
            Heard::Pastes { text } => {
                let (caps, held) = { let s = self.state.lock().unwrap(); (s.tools.flatten(), s.held.clone()) };
                if let Some(c) = caps {
                    self.to_guest(c.give(held.as_deref().filter(|_| text)));
                }
            }
            Heard::Files(all) => self.gives(Taken::Files(all)),
            Heard::Piece(p) => self.gives(Taken::Piece(p)),
            Heard::Turned(to) => {
                self.tell(|s| s.turned = Some(to));
                // Only our clock, so that they know it before the first finger.
                self.to_guest(tools::touch(clock(), &[]));
            }
            Heard::File { id, now } => self.filed(|f| if f.id == id { f.now = Some(now) }),
            // Only to whoever asked for it.
            Heard::Text(t) => {
                let mut s = self.state.lock().unwrap();
                if let Some(p) = s.fetching.take().and_then(|id| s.seats.get_mut(&id)) {
                    p.text = Some(t);
                    p.wake.notify_one();
                }
            }
        }
    }

    /// Only to whoever asked for it, and once for each time.
    fn gives(&self, what: Taken) {
        let mut s = self.state.lock().unwrap();
        if let Some(p) = s.taking.take().and_then(|id| s.seats.get_mut(&id)) {
            p.taken = Some(what);
            p.wake.notify_one();
        }
    }

    fn to_guest(&self, m: Vec<u8>) -> bool {
        self.to_tools.try_send(ToTools(m, 0)).is_ok()
    }

    /// All the fingers of somebody, as they were `at`.
    fn fingers(&self, s: &mut State, id: u32, at: i64, fingers: &[u8]) -> bool {
        let Some(p) = s.seats.get_mut(&id).filter(|_| !s.stuck) else { return false };
        let done = self.to_guest(tools::touch(at, fingers));
        if done {
            p.touches = fingers[0];
        } else if fingers[0] < p.touches {
            (p.touches, s.stuck) = (0, true);
        }
        done
    }

    fn lift(&self, s: &mut State, id: u32) {
        if s.seats.get(&id).is_some_and(|p| p.touches > 0) {
            self.fingers(s, id, clock(), &[0]);
        }
    }

    /// The keyboard, and all that goes with it, to somebody else or to nobody.
    fn give(&self, s: &mut State, to: Option<u32>) -> Vec<u8> {
        if let Some(had) = s.control.filter(|c| Some(*c) != to) {
            self.lift(s, had);
        }
        s.give(to)
    }

    /// Something changed in the file on its way.
    fn filed(&self, f: impl FnOnce(&mut Sending)) {
        let mut s = self.state.lock().unwrap();
        let s = &mut *s;
        if let Some(x) = &mut s.sending {
            f(x);
            x.news = true;
            if let Some(p) = s.seats.get(&x.seat) {
                p.wake.notify_one();
            }
        }
    }

    fn tell(&self, f: impl FnOnce(&mut State)) {
        let mut s = self.state.lock().unwrap();
        f(&mut s);
        for p in s.seats.values_mut() {
            p.news = true;
            p.wake.notify_one();
        }
    }

    fn draw(&self, new: &Picture, rects: &[rfb::Rect]) {
        let mut p = self.picture.write().unwrap();
        let mut any = false;
        for r in rects {
            for y in r.y..r.y + r.h {
                let k = y * p.w + r.x;
                if p.px[k..k + r.w] != new.px[k..k + r.w] {
                    any = true;
                    p.px[k..k + r.w].copy_from_slice(&new.px[k..k + r.w]);
                }
            }
        }
        drop(p);
        if !any {
            return;
        }
        // A cursor that blinks is not somebody at work.
        if rects.iter().map(|r| r.w * r.h).sum::<usize>() > 1024 {
            *self.touched.lock().unwrap() = Instant::now();
        }
        let mut s = self.state.lock().unwrap();
        for p in s.seats.values_mut() {
            rects.iter().for_each(|r| p.marks.add(r));
            p.wake.notify_one();
        }
    }

    /// Whether the next picture is wanted. While somebody uses the machine it does not wait until the last one is taken: QEMU looks every 30 ms, and if
    /// it has not been asked by then it leaves that picture out and takes 80. What changes in between is sent at once with it. Neither does an
    /// Android that somebody looks at: a phone has films and things that move by themselves.
    fn somebody_looks(&self) -> bool {
        let used = self.used.lock().unwrap().is_some_and(|t| t.elapsed() < flow::HURRY);
        let s = self.state.lock().unwrap();
        let phone = s.turned.is_some();
        s.seats.values().any(|p| p.ready || used || phone && p.lately.is_some_and(|t| t.elapsed() < LATELY))
    }

    async fn wait_for_somebody(&self) {
        loop {
            let wanted = self.wanted.notified();
            if self.somebody_looks() {
                return;
            }
            wanted.await;
        }
    }

    async fn nobody_left(&self) {
        loop {
            let left = self.empty.notified();
            if self.state.lock().unwrap().seats.is_empty() {
                tokio::time::sleep(LINGER).await;
                let mut s = self.state.lock().unwrap();
                if s.seats.is_empty() {
                    // With the lock held: whoever comes now starts another one.
                    s.over = Some(String::new());
                    return;
                }
            }
            left.await;
        }
    }

    fn end(&self, why: &str) {
        self.tell(|s| {
            s.over.get_or_insert_with(|| why.into());
        });
    }

    /// `None` if this one is over.
    fn sit(self: Arc<Self>, user: &str) -> anyhow::Result<Option<Place>> {
        let mut s = self.state.lock().unwrap();
        if s.over.is_some() {
            return Ok(None);
        }
        anyhow::ensure!(s.seats.len() < MAX_SEATS, "Too many people are looking at this machine");
        s.next += 1;
        let (id, wake) = (s.next, Arc::new(Notify::new()));
        let marks = Marks::all(&self.picture.read().unwrap());
        s.seats.insert(id, Seat { user: user.into(), marks, ready: false, lately: None, shape_sent: false, news: true, keys: vec![], buttons: 0, at: (0, 0), text: None, taken: None, listens: false, touches: 0, pace: Default::default(), sounds: VecDeque::new(), wake: wake.clone() });
        s.control.get_or_insert(id);
        drop(s);
        // The others see who has come.
        self.tell(|_| {});
        Ok(Some(Place { hub: self, id, wake }))
    }
}

impl State {
    /// As if the hands of this one had left the keyboard and the mouse.
    fn let_go(&mut self, id: u32) -> Vec<u8> {
        let Some(p) = self.seats.get_mut(&id) else { return vec![] };
        let mut out: Vec<u8> = p.keys.drain(..).flat_map(|k| rfb::key(k, false)).collect();
        if std::mem::take(&mut p.buttons) != 0 {
            let (x, y) = if self.relative { (0x7fff, 0x7fff) } else { p.at };
            out.extend(rfb::pointer(0, x, y));
        }
        out
    }

    /// What to tell QEMU if this one listens, or not, and that changes something.
    fn listen(&mut self, seat: u32, on: bool) -> Vec<u8> {
        let any = |s: &Self| s.seats.values().any(|p| p.listens);
        let before = any(self);
        if let Some(p) = self.seats.get_mut(&seat) {
            p.listens = on;
            p.sounds.clear();
        }
        if any(self) != before { rfb::sound(on) } else { vec![] }
    }

    fn stop_file(&mut self, seat: u32) -> Option<Vec<u8>> {
        self.sending.take_if(|f| f.seat == seat).map(|f| tools::file_stop(f.id))
    }

    fn give(&mut self, id: Option<u32>) -> Vec<u8> {
        let before = std::mem::replace(&mut self.control, id);
        self.asking = None;
        before.filter(|b| Some(*b) != id).map_or(vec![], |b| self.let_go(b))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut s = self.hub.state.lock().unwrap();
        let mut out = s.let_go(self.id);
        out.extend(s.listen(self.id, false));
        self.hub.lift(&mut s, self.id);
        s.stop_file(self.id).map(|m| self.hub.to_guest(m));
        s.seats.remove(&self.id);
        if s.asking.is_some_and(|(who, _)| who == self.id) {
            s.asking = None;
        }
        if s.control == Some(self.id) {
            let next = s.asking.map(|(who, _)| who).or_else(|| s.seats.keys().next().copied());
            out.extend(s.give(next));
        }
        drop(s);
        self.hub.send(out);
        self.hub.tell(|_| {});
        self.hub.empty.notify_one();
        self.hub.wanted.notify_one();
    }
}

impl Hub {
    fn send(&self, m: Vec<u8>) {
        if !m.is_empty() {
            // If QEMU reads nothing for this long, one more key changes nothing.
            let _ = self.to_qemu.try_send(m);
        }
    }
}

impl Place {
    fn seat<T>(&self, f: impl FnOnce(&mut Seat) -> T) -> Option<T> {
        self.hub.state.lock().unwrap().seats.get_mut(&self.id).map(f)
    }

    /// `ready` says whether a picture can be sent now; only then there are marks.
    pub fn news(&self, ready: bool) -> News {
        let mut s = self.hub.state.lock().unwrap();
        if s.asking.is_some_and(|(_, since)| since.elapsed() > ANSWER) {
            let out = { let to = s.asking.map(|a| a.0); self.hub.give(&mut s, to) };
            self.hub.send(out);
            s.seats.values_mut().for_each(|p| {
                p.news = true;
                p.wake.notify_one();
            });
        }
        let shape = s.shape.clone();
        let Some(p) = s.seats.get_mut(&self.id) else { return News { marks: None, shape: None, state: None, text: None, taken: None, file: None, sounds: vec![], over: Some(String::new()) } };
        let marks = (ready && p.marks.any()).then(|| p.marks.take());
        let shape = (!std::mem::replace(&mut p.shape_sent, true)).then_some(shape);
        let (told, text, taken) = (std::mem::take(&mut p.news), p.text.take(), p.taken.take());
        let sounds = p.sounds.drain(..).collect();
        if ready {
            p.lately = Some(Instant::now());
        }
        let was = std::mem::replace(&mut p.ready, ready && marks.is_none());
        let now = p.ready;
        let state = told.then(|| {
            let people: Vec<_> = s.seats.iter().map(|(id, p)| json!({ "id": id, "user": p.user })).collect();
            json!({ "t": "state", "you": self.id, "people": people, "control": s.control, "asking": s.asking.map(|a| a.0), "relative": s.relative, "leds": s.leds, "resizes": s.resizes,
                "tools": s.tools.map(|t| t.is_some()), "files": s.tools.flatten().is_some_and(|c| c.files), "copied": s.copied, "turned": s.turned, "timed": true })
        });
        let file = s.sending.as_mut().filter(|f| f.seat == self.id && f.news).map(|f| {
            f.news = false;
            let why = match f.now { Some(FileNow::Refused(w)) => Some(w), _ => None };
            json!({ "t": "file", "gone": f.gone, "size": f.size, "wanted": f.now.is_some(), "saved": f.now == Some(FileNow::Saved), "why": why })
        });
        if file.as_ref().is_some_and(|f| f["saved"] == true || !f["why"].is_null()) {
            s.sending = None;
        }
        let over = s.over.clone();
        drop(s);
        if now && !was {
            self.hub.wanted.notify_one();
        }
        News { marks, shape, state, text, taken, file, sounds, over }
    }

    /// These were taken and in the end not sent.
    pub fn owe(&self, marks: Marks) {
        self.seat(|p| p.marks.join(marks));
    }

    pub fn picture(&self) -> std::sync::RwLockReadGuard<'_, Picture> {
        self.hub.picture.read().unwrap()
    }

    fn act(&self, f: impl FnOnce(&mut Seat, bool) -> Option<Vec<u8>>) -> bool {
        let mut s = self.hub.state.lock().unwrap();
        if s.control != Some(self.id) || s.over.is_some() {
            return false;
        }
        let relative = s.relative;
        let out = s.seats.get_mut(&self.id).and_then(|p| f(p, relative));
        drop(s);
        let now = Instant::now();
        (*self.hub.touched.lock().unwrap(), *self.hub.used.lock().unwrap()) = (now, Some(now));
        self.hub.wanted.notify_one();
        if let Some(m) = out {
            self.hub.send(m);
        }
        true
    }

    /// False if somebody else has the keyboard. The same for the rest of what is done to the machine.
    pub fn key(&self, code: u8, down: bool) -> bool {
        self.act(|p, _| {
            p.keys.retain(|k| *k != code);
            if down {
                // Nobody has more fingers, and a list without end would be memory of others.
                if p.keys.len() >= 32 {
                    return None;
                }
                p.keys.push(code);
            }
            Some(rfb::key(code, down).to_vec())
        })
    }

    pub fn release(&self) {
        let out = {
            let mut s = self.hub.state.lock().unwrap();
            self.hub.lift(&mut s, self.id);
            s.let_go(self.id)
        };
        self.hub.send(out);
    }

    /// A position from 0 to 65535 on each side, wherever the browser believes the screen to end.
    pub fn point(&self, buttons: u8, x: u16, y: u16) -> bool {
        let (w, h) = { let p = self.picture(); (p.w, p.h) };
        let scale = |v: u16, side: usize| ((v as usize * side.saturating_sub(1) + 32767) / 65535) as u16;
        self.act(|p, relative| {
            if relative {
                return None;
            }
            (p.buttons, p.at) = (buttons & 0x7f, (scale(x, w), scale(y, h)));
            // The wheel is a button that is pressed and released.
            let held = p.buttons & 7;
            let mut out = rfb::pointer(p.buttons, p.at.0, p.at.1).to_vec();
            if held != p.buttons {
                out.extend(rfb::pointer(held, p.at.0, p.at.1));
                p.buttons = held;
            }
            Some(out)
        })
    }

    pub fn push(&self, buttons: u8, dx: i16, dy: i16) -> bool {
        self.act(|p, relative| {
            if !relative {
                return None;
            }
            let by = |d: i16| (0x7fff + d.clamp(-2000, 2000) as i32) as u16;
            let held = buttons & 7;
            let mut out = rfb::pointer(buttons & 0x7f, by(dx), by(dy)).to_vec();
            if held != buttons & 0x7f {
                out.extend(rfb::pointer(held, 0x7fff, 0x7fff));
            }
            p.buttons = held;
            Some(out)
        })
    }

    pub fn resize(&self, w: u16, h: u16) -> bool {
        let ok = (320..=rfb::MAX_SIDE).contains(&w) && (200..=rfb::MAX_SIDE).contains(&h) && w as usize * h as usize <= rfb::MAX_POINTS;
        // Some guests only have widths that are multiples of 8.
        let done = ok && self.act(|_, _| Some(rfb::resize(w & !7, h).to_vec()));
        if done && self.caps().is_some_and(|c| c.monitors) {
            self.hub.to_guest(tools::monitors(w & !7, h));
        }
        done
    }

    /// Offers a file to the machine, which says in the news if it wants it. The clean name comes back.
    pub fn file(&self, name: &str, size: u64) -> Result<String, &'static str> {
        let Some(_) = self.caps().filter(|c| c.files && self.control()) else { return Err("The machine does not take files now") };
        let name = tools::file_name(name).ok_or("That name cannot be used")?;
        if size > MAX_FILE {
            return Err("It is too large: the most is 4 GiB");
        }
        let id = {
            let mut s = self.hub.state.lock().unwrap();
            if s.sending.is_some() {
                return Err("Another file is being sent to this machine");
            }
            s.files += 1;
            let id = s.files;
            s.sending = Some(Sending { seat: self.id, id, size, got: 0, gone: 0, now: None, news: false });
            id
        };
        self.hub.to_guest(tools::file_start(id, &name, size));
        Ok(name)
    }

    /// False if it does not follow what was agreed: more than there is, or faster than it leaves.
    pub fn piece(&self, b: &[u8]) -> bool {
        let id = {
            let mut s = self.hub.state.lock().unwrap();
            // It may have ended with a piece still on its way here.
            let Some(f) = s.sending.as_mut().filter(|f| f.seat == self.id && f.now == Some(FileNow::Wanted)) else { return true };
            if b.is_empty() || b.len() > tools::MAX_PIECE || f.got + b.len() as u64 > f.size || f.got - f.gone > FILE_AHEAD {
                return false;
            }
            f.got += b.len() as u64;
            f.id
        };
        self.hub.to_tools.try_send(ToTools(tools::file_piece(id, b), b.len() as u64)).is_ok()
    }

    pub fn listen(&self, on: bool) {
        let m = self.hub.state.lock().unwrap().listen(self.id, on);
        self.hub.send(m);
    }

    pub fn stop_file(&self) {
        let gone = self.hub.state.lock().unwrap().stop_file(self.id);
        gone.map(|m| self.hub.to_guest(m));
    }

    fn caps(&self) -> Option<Caps> {
        self.hub.state.lock().unwrap().tools.flatten()
    }

    /// Leaves a text in the clipboard of the machine. Nothing is pasted there.
    pub fn put(&self, text: &str) -> bool {
        let Some(caps) = self.caps().filter(|_| self.control() && text.len() <= tools::MAX_TEXT) else { return false };
        self.hub.state.lock().unwrap().held = Some(text.into());
        self.hub.to_guest(caps.offer())
    }

    /// Asks for the text that was copied inside; it comes with the news.
    pub fn fetch(&self) -> bool {
        let Some(caps) = self.caps().filter(|_| self.control()) else { return false };
        {
            let mut s = self.hub.state.lock().unwrap();
            if s.copied == 0 {
                return false;
            }
            s.fetching = Some(self.id);
        }
        self.hub.to_guest(caps.fetch())
    }

    /// Whether it is an Android whose hands answer.
    pub fn is_phone(&self) -> bool {
        self.hub.state.lock().unwrap().turned.is_some()
    }

    /// Only for an Android, which says how it is turned as soon as it answers.
    fn phone(&self, m: Vec<u8>) -> bool {
        let there = self.hub.state.lock().unwrap().turned.is_some();
        there && self.act(|_, _| None) && self.hub.to_guest(m)
    }

    pub fn button(&self, code: u32) -> bool {
        self.phone(tools::button(code))
    }

    pub fn write(&self, text: &str) -> bool {
        !text.is_empty() && text.len() <= MAX_WRITTEN && self.phone(tools::write(text))
    }

    /// `fingers` as `tools::touch` says, and when it was in the clock of the browser, if it says so. False if it is not of that form, or cannot be told now.
    pub fn touch(&self, fingers: &[u8], said: Option<u32>) -> bool {
        let good = fingers.first().is_some_and(|n| *n <= MAX_FINGERS && fingers.len() == 1 + 5 * *n as usize);
        if !good || !self.is_phone() || !self.act(|_, _| None) {
            return false;
        }
        let now = clock();
        let mut s = self.hub.state.lock().unwrap();
        let at = said.and_then(|t| s.seats.get_mut(&self.id).map(|p| p.pace.told(t, now, p.touches == 0))).unwrap_or(now);
        self.hub.fingers(&mut s, self.id, at, fingers)
    }

    /// The clock of the browser alone: with it, it is known how late a first finger comes.
    pub fn clock(&self, said: u32) {
        self.seat(|p| if p.touches == 0 { p.pace.told(said, clock(), true); });
    }

    /// The wheel, there: `right` and `up` in parts of 256 of a notch.
    pub fn scroll(&self, x: u16, y: u16, right: i16, up: i16) -> bool {
        self.phone(tools::scroll(x, y, right, up))
    }

    /// Asks which files an Android has in its downloads.
    pub fn files(&self) -> bool {
        self.takes() && self.phone(tools::files())
    }

    /// And for a piece of one of them.
    pub fn piece_of(&self, name: &str, at: u64) -> bool {
        tools::file_name(name).is_some_and(|n| n == name) && self.takes() && self.phone(tools::piece(name, at))
    }

    fn takes(&self) -> bool {
        let mut s = self.hub.state.lock().unwrap();
        let mine = s.control == Some(self.id);
        if mine {
            s.taking = Some(self.id);
        }
        mine
    }

    pub fn turn(&self, to: u8) -> bool {
        self.phone(tools::turn(to))
    }

    /// Takes the keyboard if nobody has it, and otherwise asks for it.
    pub fn ask(&self) {
        let id = self.id;
        self.hub.tell(|s| match s.control {
            Some(c) if c == id => {}
            None => s.control = Some(id),
            Some(_) => {
                if s.asking.is_none() {
                    s.asking = Some((id, Instant::now()));
                }
            }
        });
    }

    /// Whoever has the keyboard gives it, or not, to whoever asks for it. True if it changed hands.
    pub fn answer(&self, yes: bool) -> bool {
        let mut s = self.hub.state.lock().unwrap();
        let Some((who, _)) = s.asking.filter(|_| s.control == Some(self.id)) else { return false };
        let out = if yes { self.hub.give(&mut s, Some(who)) } else { s.asking = None; vec![] };
        drop(s);
        self.hub.send(out);
        self.hub.tell(|_| {});
        yes
    }

    /// While somebody waits for an answer it has to be looked at again.
    pub fn waiting(&self) -> bool {
        self.hub.state.lock().unwrap().asking.is_some()
    }

    pub fn control(&self) -> bool {
        self.hub.state.lock().unwrap().control == Some(self.id)
    }
}

#[cfg(test)]
mod tests;
