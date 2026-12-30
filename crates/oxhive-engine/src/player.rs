// Spec: docs/engine-specs/usb-mtp.md
// Public: Media Transfer Protocol Specification 1.1, USB-IF, April 2011
// Public: PIMA 15740:2000
//! A folder of the node for a guest, as a media player shows its own (`usb-mtp`). The ends are of `oxhive_engine_usb::player`.
//!
//! The guest never names a place: only numbers that it was given, and the last part of the name of what it makes. Each one is opened from the folder that is open since the beginning, a part at a time and without following links, so that nothing outside can be reached even if somebody changes the folder meanwhile.
use crate::chars::plain;
use jiff::Timestamp;
use oxhive_engine_base::{Answer, Back, Frame, Options, Outside, Packet, Request, Token, Work};
use oxhive_engine_usb::player::{MOST, says};
use rustix::fs::{self, Access, AtFlags, CWD, FileType, Mode, OFlags, inotify};
use std::collections::{HashMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

const STORAGE: u32 = 0x0001_0001;
const ROOT: u32 = 1;
const ALL: u32 = 0xffff_ffff;
const HEAD: usize = 12;
/// What a description of a new object has before its name.
const FIXED: usize = 52;
const DEEP: usize = 128;

mod is {
    pub const ORDER: u16 = 1;
    pub const DATA: u16 = 2;
    pub const ANSWER: u16 = 3;
    pub const EVENT: u16 = 4;
}
mod format {
    pub const ANY: u16 = 0x3000;
    pub const FOLDER: u16 = 0x3001;
}
/// How an order went.
mod code {
    pub const GOOD: u16 = 0x2001;
    pub const FAILED: u16 = 0x2002;
    pub const NO_SESSION: u16 = 0x2003;
    pub const NOT_KNOWN: u16 = 0x2005;
    pub const PARAMETER: u16 = 0x2006;
    pub const INCOMPLETE: u16 = 0x2007;
    pub const STORAGE: u16 = 0x2008;
    pub const HANDLE: u16 = 0x2009;
    pub const OTHER_FORMAT: u16 = 0x200b;
    pub const FULL: u16 = 0x200c;
    pub const READ_ONLY: u16 = 0x200e;
    pub const PARTIAL: u16 = 0x2012;
    pub const NO_STORAGE: u16 = 0x2013;
    pub const BY_FORMAT: u16 = 0x2014;
    pub const NO_INFO: u16 = 0x2015;
    pub const PARENT: u16 = 0x201a;
    pub const NOT_A_PARAMETER: u16 = 0x201d;
    pub const OPEN: u16 = 0x201e;
    pub const DESTINATION: u16 = 0x2020;
    pub const PROPERTY: u16 = 0xa801;
}
const NEW: u16 = 0x4002;
const GONE: u16 = 0x4003;
const CHANGED: u16 = 0x4007;
const ORDERS: [u16; 16] = [0x1001, 0x1002, 0x1003, 0x1004, 0x1005, 0x1006, 0x1007, 0x1008, 0x1009, 0x100b, 0x100c, 0x100d, 0x101b, 0x9801, 0x9802, 0x9803];
/// The properties of an object, and the type of each one.
const PROPERTIES: [(u16, u16); 6] = [(0xdc01, 6), (0xdc02, 4), (0xdc04, 8), (0xdc0b, 6), (0xdc41, 10), (0xdc44, 0xffff)];

/// Who makes the other end of a player, once there is a device for it. Takes what is its own of the options.
pub fn outside(options: &mut Options) -> Result<crate::fobs::Other, String> {
    let root = options.text("rootdir").map(String::from).filter(|r| r.starts_with('/')).ok_or("usb-mtp: rootdir must be configured and be an absolute path")?;
    let read_only = options.yes("readonly").map_err(|e| e.to_string())? != Some(false);
    let name = options.text("desc").map(String::from).unwrap_or_else(|| Path::new(&root).file_name().map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned()));
    options.0.retain(|(n, _)| !matches!(n.as_str(), "rootdir" | "readonly" | "desc"));
    let folder = fs::openat(CWD, &*root, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()).map_err(|_| "usb-mtp: rootdir does not exist/not readable")?;
    if !read_only && fs::accessat(CWD, &*root, Access::WRITE_OK, AtFlags::empty()).is_err() {
        return Err("usb-mtp: rootdir does not have write permissions".into());
    }
    Ok(Box::new(move |back| {
        let way = Arc::new(Way { queue: Mutex::default(), bell: Condvar::new(), back });
        let (to, all) = channel();
        let folder = Folder::new(folder, watch(&to));
        let mut player = Player { way: way.clone(), folder, name, read_only, turn: 0, session: 0, coming: vec![], waits: Waits::Order, info: None };
        std::thread::spawn(move || player.serve(&all));
        Box::new(End { way, to })
    }))
}

/// Tells what happens in the folders that are being watched. Without it the guest is not told.
fn watch(to: &Sender<News>) -> Option<Arc<OwnedFd>> {
    let fd = match inotify::init(inotify::CreateFlags::CLOEXEC) {
        Ok(fd) => Arc::new(fd),
        Err(e) => {
            eprintln!("usb-mtp: file monitoring init failed: {}", plain(&e.into()));
            return None;
        }
    };
    let (its, to) = (fd.clone(), to.clone());
    std::thread::spawn(move || {
        let mut room = [MaybeUninit::uninit(); 4096];
        let mut all = inotify::Reader::new(&*its, &mut room);
        loop {
            match all.next() {
                Ok(e) => {
                    let name = e.file_name().map(|n| OsString::from_vec(n.to_bytes().to_vec()));
                    if to.send(News::Happened(e.wd(), e.events(), name)).is_err() {
                        return;
                    }
                }
                Err(rustix::io::Errno::INTR) => {}
                Err(_) => return,
            }
        }
    });
    Some(fd)
}

enum News {
    /// From the guest: its token, how it ends, in which turn, and its bytes.
    Came(Token, u8, u8, Arc<[u8]>),
    Happened(i32, inotify::ReadFlags, Option<OsString>),
}
#[derive(Default)]
struct Queue {
    turn: u8,
    hears: Option<Token>,
    all: VecDeque<Vec<u8>>,
}
/// To the guest.
struct Way {
    queue: Mutex<Queue>,
    bell: Condvar,
    back: Back,
}
/// So many packets wait for the guest at most.
const LEFT: usize = 4;
/// The guest does not want it any more.
struct Over;

impl Way {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Waits until there is room.
    fn send(&self, turn: u8, what: u8, bytes: &[u8]) -> Result<(), Over> {
        let mut q = self.lock();
        while q.turn == turn && q.all.len() >= LEFT {
            q = self.bell.wait(q).unwrap_or_else(|e| e.into_inner());
        }
        if q.turn != turn {
            return Err(Over);
        }
        let all = [&[what, turn], bytes].concat();
        if let Some(token) = q.hears.take() {
            drop(q);
            self.back.answer(token, packet(all));
        } else {
            q.all.push_back(all);
        }
        Ok(())
    }
}
fn packet(b: Vec<u8>) -> Answer {
    Answer::Packets([Packet { bytes: b.into(), work: Work::default() }].into())
}

struct End {
    way: Arc<Way>,
    to: Sender<News>,
}
impl Outside for End {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        match what {
            Request::Hear { .. } => {
                let mut q = self.way.lock();
                let first = q.all.pop_front();
                q.hears = if first.is_none() { Some(token) } else { None };
                drop(q);
                self.way.bell.notify_all();
                first.map(packet)
            }
            Request::Transmit { bytes: Frame::Own(b), .. } => {
                let (Some(what), Some(turn)) = (b.first().copied(), b.get(1).copied()) else { return Some(Answer::Failed) };
                if matches!(what, says::CANCEL | says::RESET) {
                    // What was on its way is for nobody, and whoever waits to send more stops.
                    let mut q = self.way.lock();
                    q.turn = turn;
                    q.all.clear();
                    drop(q);
                    self.way.bell.notify_all();
                }
                match self.to.send(News::Came(token, what, turn, b)) {
                    Ok(()) => None,
                    Err(_) => Some(Answer::Failed),
                }
            }
            what if !what.is_work() => None,
            _ => Some(Answer::Failed),
        }
    }
    fn forget(&mut self, token: Token) {
        self.way.lock().hears.take_if(|t| *t == token);
    }
}
impl Drop for End {
    fn drop(&mut self) {
        // Nobody waits for ever to tell something to who is not there.
        let mut q = self.way.lock();
        q.turn = q.turn.wrapping_add(1);
        q.all.clear();
        drop(q);
        self.way.bell.notify_all();
    }
}

// The folder.

struct Object {
    parent: u32,
    name: OsString,
    is_folder: bool,
    /// Those inside, once somebody looked.
    inside: Option<Vec<u32>>,
    watch: Option<i32>,
}
struct Folder {
    root: OwnedFd,
    all: HashMap<u32, Object>,
    next: u32,
    inotify: Option<Arc<OwnedFd>>,
}

fn is_shown(name: &OsStr) -> bool {
    !name.as_bytes().starts_with(b".")
}
fn folder_at(at: &OwnedFd, name: &OsStr) -> io::Result<OwnedFd> {
    Ok(fs::openat(at, name, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())?)
}
/// Whether it is a folder, if it is one of those that are shown.
fn look(at: &OwnedFd, name: &OsStr) -> Option<bool> {
    if !is_shown(name) || fs::accessat(at, name, Access::READ_OK, AtFlags::empty()).is_err() {
        return None;
    }
    match FileType::from_raw_mode(fs::statat(at, name, AtFlags::SYMLINK_NOFOLLOW).ok()?.st_mode) {
        FileType::Directory => Some(true),
        FileType::RegularFile => Some(false),
        _ => None,
    }
}
fn names(at: &OwnedFd) -> io::Result<Vec<OsString>> {
    let mut all = Vec::new();
    for e in fs::Dir::read_from(at)? {
        let name = e?.file_name().to_bytes().to_vec();
        if name != b"." && name != b".." {
            all.push(OsString::from_vec(name));
        }
    }
    all.sort_unstable();
    Ok(all)
}
/// With all that it has inside. A link goes, and not what it leads to.
fn remove(at: &OwnedFd, name: &OsStr, deep: usize) -> io::Result<()> {
    if let Ok(inside) = folder_at(at, name) {
        if deep == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut end = Ok(());
        for n in names(&inside)? {
            if let Err(e) = remove(&inside, &n, deep - 1) {
                end = Err(e);
            }
        }
        end?;
        return Ok(fs::unlinkat(at, name, AtFlags::REMOVEDIR)?);
    }
    Ok(fs::unlinkat(at, name, AtFlags::empty())?)
}

impl Folder {
    fn new(root: OwnedFd, inotify: Option<Arc<OwnedFd>>) -> Folder {
        let mut f = Folder { root, all: HashMap::new(), next: ROOT, inotify };
        f.forget();
        f
    }
    /// The numbers that the guest had.
    fn forget(&mut self) {
        for w in self.all.values().filter_map(|o| o.watch) {
            self.unwatch(w);
        }
        self.all.clear();
        self.next = ROOT + 1;
        self.all.insert(ROOT, Object { parent: 0, name: OsString::new(), is_folder: true, inside: None, watch: None });
    }
    fn unwatch(&self, watch: i32) {
        if let Some(i) = &self.inotify {
            let _ = inotify::remove_watch(&**i, watch);
        }
    }
    fn open(&self, n: u32) -> io::Result<OwnedFd> {
        let mut way = Vec::new();
        let mut at = n;
        while at != ROOT {
            let o = self.all.get(&at).filter(|_| way.len() < DEEP).ok_or(io::ErrorKind::NotFound)?;
            way.push(&*o.name);
            at = o.parent;
        }
        way.into_iter().rev().try_fold(self.root.try_clone()?, |at, name| folder_at(&at, name))
    }
    /// The folder where one is, and its name there.
    fn place(&self, n: u32) -> io::Result<(OwnedFd, &OsStr)> {
        let o = self.all.get(&n).filter(|_| n != ROOT).ok_or(io::ErrorKind::NotFound)?;
        Ok((self.open(o.parent)?, &o.name))
    }
    fn file(&self, n: u32) -> io::Result<File> {
        let (at, name) = self.place(n)?;
        // Not one that would leave whoever opens it waiting, if it is something else by now.
        let f = File::from(fs::openat(&at, name, OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())?);
        if f.metadata()?.is_file() { Ok(f) } else { Err(io::ErrorKind::NotFound.into()) }
    }
    fn add(&mut self, parent: u32, name: OsString, is_folder: bool) -> u32 {
        let n = self.next;
        self.next += 1;
        self.all.insert(n, Object { parent, name, is_folder, inside: None, watch: None });
        if let Some(inside) = self.all.get_mut(&parent).and_then(|p| p.inside.as_mut()) {
            inside.push(n);
        }
        n
    }
    fn called(&self, parent: u32, name: &OsStr) -> Option<u32> {
        self.all.get(&parent)?.inside.as_ref()?.iter().copied().find(|n| self.all.get(n).is_some_and(|o| o.name == name))
    }
    /// It and those inside are not there any more.
    fn drop(&mut self, n: u32) {
        let parent = self.all.get(&n).map_or(0, |o| o.parent);
        if let Some(inside) = self.all.get_mut(&parent).and_then(|p| p.inside.as_mut()) {
            inside.retain(|i| *i != n);
        }
        let mut all = vec![n];
        while let Some(n) = all.pop() {
            let Some(o) = self.all.remove(&n) else { continue };
            all.extend(o.inside.unwrap_or_default());
            if let Some(w) = o.watch {
                self.unwatch(w);
            }
        }
    }
    /// What there is inside. It is looked for only once: after that, whoever watches says what changes.
    fn list(&mut self, n: u32) -> Vec<u32> {
        if let Some(inside) = self.all.get(&n).and_then(|o| o.inside.clone()) {
            return inside;
        }
        let Ok(at) = self.open(n) else { return vec![] };
        let watch = self.inotify.as_ref().and_then(|i| {
            use inotify::WatchFlags as W;
            let path = format!("/proc/self/fd/{}", at.as_raw_fd());
            let watch = inotify::add_watch(&**i, path, W::CREATE | W::DELETE | W::MOVED_FROM | W::MOVED_TO | W::CLOSE_WRITE | W::ONLYDIR);
            watch.inspect_err(|e| eprintln!("usb-mtp: failed to add watch: {}", plain(&(*e).into()))).ok()
        });
        if let Some(o) = self.all.get_mut(&n) {
            (o.inside, o.watch) = (Some(vec![]), watch);
        }
        for name in names(&at).unwrap_or_default() {
            if let Some(is_folder) = look(&at, &name) {
                self.add(n, name, is_folder);
            }
        }
        self.all.get(&n).and_then(|o| o.inside.clone()).unwrap_or_default()
    }
    /// What the guest is told of something that happened.
    fn happened(&mut self, watch: i32, what: inotify::ReadFlags, name: &OsStr) -> Option<(u16, u32)> {
        use inotify::ReadFlags as R;
        let folder = self.all.iter().find(|(_, o)| o.watch == Some(watch)).map(|(n, _)| *n)?;
        let known = self.called(folder, name);
        if what.intersects(R::DELETE | R::MOVED_FROM) {
            self.drop(known?);
            return Some((GONE, known?));
        }
        if let Some(n) = known {
            return what.intersects(R::CLOSE_WRITE | R::MOVED_TO).then_some((CHANGED, n));
        }
        let is_folder = look(&self.open(folder).ok()?, name)?;
        Some((NEW, self.add(folder, name.into(), is_folder)))
    }
}

// What is written and read.

struct Out(Vec<u8>);
impl Out {
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn text(&mut self, t: &str) -> &mut Self {
        let mut all: Vec<u16> = Vec::new();
        for c in t.chars() {
            if all.len() + c.len_utf16() > 254 {
                break;
            }
            all.extend(c.encode_utf16(&mut [0; 2]).iter());
        }
        if all.is_empty() {
            self.0.push(0);
            return self;
        }
        all.push(0);
        self.0.push(all.len() as u8);
        all.into_iter().fold(self, |s, c| s.u16(c))
    }
    fn list(&mut self, all: &[u16]) -> &mut Self {
        self.u32(all.len() as u32);
        all.iter().fold(self, |s, v| s.u16(*v))
    }
    fn long_list(&mut self, all: &[u32]) -> &mut Self {
        self.u32(all.len() as u32);
        all.iter().fold(self, |s, v| s.u32(*v))
    }
}
fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |v| u16::from_le_bytes([v[0], v[1]]))
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
}
/// A name for something new, if it is one.
fn name_at(b: &[u8], at: usize) -> Option<OsString> {
    let len = usize::from(*b.get(at)?);
    let units: Vec<u16> = b.get(at + 1..at + 1 + 2 * len)?.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    let name = String::from_utf16(&units).ok()?;
    let is_one = !name.is_empty() && name != "." && name != ".." && !name.contains('/') && name.len() <= 255;
    is_one.then(|| name.into())
}
fn date(seconds: i64) -> String {
    Timestamp::from_second(seconds).map_or_else(|_| String::new(), |t| t.strftime("%Y%m%dT%H%M%S").to_string())
}

// The orders.

/// An order: its code, its number, and what goes with it.
#[derive(Clone, Default)]
struct Order {
    code: u16,
    number: u32,
    with: Vec<u32>,
}
impl Order {
    /// Those that were not sent are 0.
    fn at(&self, n: usize) -> u32 {
        self.with.get(n).copied().unwrap_or(0)
    }
}
/// What the guest said that it is going to send.
struct Info {
    parent: u32,
    name: OsString,
    size: u32,
}
/// A file that is coming. It is another one until it has all arrived.
struct Coming {
    order: Order,
    info: Info,
    at: OwnedFd,
    own: OsString,
    file: File,
    got: u64,
    bad: bool,
}
impl Drop for Coming {
    fn drop(&mut self) {
        // If it was put in its place this one is not there.
        let _ = fs::unlinkat(&self.at, &*self.own, AtFlags::empty());
    }
}
enum Waits {
    Order,
    /// The description of something new.
    Info(Order),
    /// Its bytes, and how they go: `Err` if they are only thrown away.
    Bytes(Box<Result<Coming, (Order, u16)>>),
}

struct Player {
    way: Arc<Way>,
    folder: Folder,
    name: String,
    read_only: bool,
    turn: u8,
    /// 0 if there is none.
    session: u32,
    /// What came and is not whole; of bytes for a file, only their head.
    coming: Vec<u8>,
    waits: Waits,
    info: Option<Info>,
}
type Done = Result<Vec<u32>, u16>;

impl Player {
    fn serve(&mut self, all: &Receiver<News>) {
        for news in all {
            match news {
                News::Came(token, what, turn, bytes) => {
                    if matches!(what, says::CANCEL | says::RESET) {
                        self.turn = turn;
                        self.coming.clear();
                        self.waits = Waits::Order;
                        if what == says::RESET {
                            (self.session, self.info) = (0, None);
                            self.folder.forget();
                        }
                    } else if turn == self.turn {
                        // If the guest does not want the answer any more there is nothing else to do.
                        let _ = self.came(&bytes[2..], what == says::LAST);
                    }
                    self.way.back.answer(token, Answer::Done);
                }
                News::Happened(watch, what, name) => {
                    if let Some((code, n)) = name.and_then(|name| self.folder.happened(watch, what, &name)) {
                        let mut out = Out(vec![]);
                        out.u32(16).u16(is::EVENT).u16(code).u32(0).u32(n);
                        let _ = self.way.send(self.turn, says::EVENT, &out.0);
                    }
                }
            }
        }
    }

    // What goes.

    fn send(&self, kind: u16, order: &Order, bytes: &[u8]) -> Result<(), Over> {
        let mut out = Out(vec![]);
        out.u32((HEAD + bytes.len()) as u32).u16(kind).u16(order.code).u32(order.number);
        out.0.extend(bytes);
        let last = out.0.len().div_ceil(MOST) - 1;
        for (n, some) in out.0.chunks(MOST).enumerate() {
            self.way.send(self.turn, if n == last { says::LAST } else { says::MORE }, some)?;
        }
        Ok(())
    }
    fn answer(&self, order: &Order, how: Done) -> Result<(), Over> {
        let (code, with) = match how {
            Ok(with) => (code::GOOD, with),
            Err(code) => (code, vec![]),
        };
        let bytes: Vec<u8> = with.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.send(is::ANSWER, &Order { code, ..order.clone() }, &bytes)
    }

    // What comes.

    fn came(&mut self, b: &[u8], last: bool) -> Result<(), Over> {
        if let Waits::Bytes(_) = self.waits {
            return self.bytes(b, last);
        }
        if b.is_empty() && self.coming.is_empty() {
            // The end of one that was over by its length.
            return Ok(());
        }
        self.coming.extend(b);
        let len = u32_at(&self.coming, 0) as usize;
        if self.coming.len() > MOST {
            self.coming.clear();
            self.waits = Waits::Order;
            return self.way.send(self.turn, says::STALL, &[]);
        }
        if !last && (self.coming.len() < HEAD || self.coming.len() < len) {
            return Ok(());
        }
        let b = std::mem::take(&mut self.coming);
        let kind = u16_at(&b, 4);
        match std::mem::replace(&mut self.waits, Waits::Order) {
            Waits::Order if b.len() >= HEAD && kind == is::ORDER => {
                let order = Order { code: u16_at(&b, 6), number: u32_at(&b, 8), with: b[HEAD..].chunks(4).take(5).filter(|c| c.len() == 4).map(|c| u32_at(c, 0)).collect() };
                self.order(order)
            }
            Waits::Info(order) if b.len() >= HEAD && kind == is::DATA => {
                let how = self.describe(&order, &b[HEAD..]);
                self.answer(&order, how)
            }
            _ => self.way.send(self.turn, says::STALL, &[]),
        }
    }
    /// Some bytes for a file.
    fn bytes(&mut self, mut b: &[u8], last: bool) -> Result<(), Over> {
        // The head may come in pieces.
        if self.coming.len() < HEAD {
            let n = b.len().min(HEAD - self.coming.len());
            self.coming.extend(&b[..n]);
            b = &b[n..];
        }
        let has_head = self.coming.len() == HEAD;
        let whole = if u32_at(&self.coming, 0) == ALL { u64::MAX } else { u64::from(u32_at(&self.coming, 0)).saturating_sub(HEAD as u64) };
        let Waits::Bytes(how) = &mut self.waits else { return Ok(()) };
        let mut over = last;
        if let Ok(c) = &mut **how {
            c.got += b.len() as u64;
            // More than it said is for nothing: it will be wrong in any case.
            let most = if c.info.size == ALL { u64::MAX } else { c.info.size.into() };
            c.bad |= c.got <= most && c.file.write_all(b).is_err();
            over |= has_head && c.got >= whole;
        }
        if !over {
            return Ok(());
        }
        let is_data = has_head && u16_at(&self.coming, 4) == is::DATA;
        self.coming.clear();
        let Waits::Bytes(how) = std::mem::replace(&mut self.waits, Waits::Order) else { return Ok(()) };
        if !is_data {
            return self.way.send(self.turn, says::STALL, &[]);
        }
        match *how {
            Err((order, why)) => self.answer(&order, Err(why)),
            Ok(c) => self.answer(&c.order, put(&c)),
        }
    }

    fn order(&mut self, o: Order) -> Result<(), Over> {
        if self.session == 0 && !matches!(o.code, 0x1001 | 0x1002) && ORDERS.contains(&o.code) {
            return self.answer(&o, Err(code::NO_SESSION));
        }
        let mut out = Out(vec![]);
        let how: Done = match o.code {
            0x1001 => {
                out.u16(100).u32(6).u16(100).text("").u16(0).list(&ORDERS).list(&[]).list(&[]).list(&[]).list(&[format::ANY, format::FOLDER]);
                out.text("QEMU").text("QEMU filesharing").text("0.1").text("0123456789abcdef0123456789abcdef");
                Ok(vec![])
            }
            0x1002 if o.at(0) == 0 => Err(code::NOT_A_PARAMETER),
            0x1002 if self.session != 0 => {
                let n = self.session;
                return self.send(is::ANSWER, &Order { code: code::OPEN, ..o }, &n.to_le_bytes());
            }
            0x1002 => {
                self.session = o.at(0);
                self.folder.forget();
                Ok(vec![])
            }
            0x1003 => {
                (self.session, self.info) = (0, None);
                self.folder.forget();
                Ok(vec![])
            }
            0x1004 => {
                out.long_list(&[STORAGE]);
                Ok(vec![])
            }
            0x1005 => self.storage(o.at(0), &mut out),
            0x1006 | 0x1007 => self.inside(&o).map(|all| {
                if o.code == 0x1006 {
                    return vec![all.len() as u32];
                }
                out.long_list(&all);
                vec![]
            }),
            0x1008 => self.about(o.at(0), &mut out),
            0x1009 => return self.give(&o, 0, u64::MAX),
            0x101b if o.with.len() < 3 => Err(code::FAILED),
            0x101b => return self.give(&o, o.at(1).into(), o.at(2).into()),
            0x100b => self.delete(&o),
            0x100c => {
                self.waits = Waits::Info(o);
                return Ok(());
            }
            0x100d => {
                let how = self.begin(&o).map_err(|why| (o, why));
                self.waits = Waits::Bytes(Box::new(how));
                return Ok(());
            }
            0x9801 if !matches!(o.at(0), 0x3000 | 0x3001) => Err(code::OTHER_FORMAT),
            0x9801 => {
                out.list(&PROPERTIES.map(|p| p.0));
                Ok(vec![])
            }
            0x9802 if !matches!(o.at(1), 0x3000 | 0x3001) => Err(code::OTHER_FORMAT),
            0x9802 => match PROPERTIES.iter().find(|p| u32::from(p.0) == o.at(0)) {
                None => Err(code::PROPERTY),
                Some((what, kind)) => {
                    out.u16(*what).u16(*kind).0.push(0);
                    let empty = match kind {
                        4 => 2,
                        6 => 4,
                        8 => 8,
                        10 => 16,
                        _ => 1,
                    };
                    // The usual one, its group, and that it can be any.
                    out.0.extend(vec![0; empty + 4 + 1]);
                    Ok(vec![])
                }
            },
            0x9803 => self.property(&o, &mut out),
            _ => Err(code::NOT_KNOWN),
        };
        if how.is_ok() && !out.0.is_empty() {
            self.send(is::DATA, &o, &out.0)?;
        }
        self.answer(&o, how)
    }

    fn storage(&self, which: u32, out: &mut Out) -> Done {
        if which != STORAGE && which != ALL {
            return Err(code::STORAGE);
        }
        let (kind, access) = if self.read_only { (1, 1) } else { (3, 0) };
        out.u16(kind).u16(2).u16(access);
        match fs::fstatvfs(&self.folder.root) {
            Ok(v) => out.u64(v.f_blocks.saturating_mul(v.f_frsize)).u64(v.f_bavail.saturating_mul(v.f_frsize)).u32(ALL),
            Err(_) => out.u64(ALL.into()).u64(ALL.into()).u32(ALL),
        };
        out.text(&self.name).text("123456789abcdef");
        Ok(vec![])
    }
    fn inside(&mut self, o: &Order) -> Result<Vec<u32>, u16> {
        if !matches!(o.at(0), STORAGE | ALL) {
            return Err(code::STORAGE);
        }
        if o.at(1) != 0 {
            return Err(code::BY_FORMAT);
        }
        let n = self.is_folder(o.at(2))?;
        Ok(self.folder.list(n))
    }
    /// The one that the guest calls so, if it is a folder.
    fn is_folder(&self, n: u32) -> Result<u32, u16> {
        let n = if matches!(n, 0 | ALL) { ROOT } else { n };
        match self.folder.all.get(&n) {
            None => Err(code::HANDLE),
            Some(f) if !f.is_folder => Err(code::PARENT),
            _ => Ok(n),
        }
    }
    /// What there is to know of one, as it is now.
    fn stat(&self, n: u32) -> Result<(&Object, fs::Stat), u16> {
        let o = self.folder.all.get(&n).ok_or(code::HANDLE)?;
        let s = if n == ROOT {
            fs::fstat(&self.folder.root)
        } else {
            let (at, name) = self.folder.place(n).map_err(|_| code::HANDLE)?;
            fs::statat(&at, name, AtFlags::SYMLINK_NOFOLLOW)
        };
        Ok((o, s.map_err(|_| code::HANDLE)?))
    }
    fn about(&self, n: u32, out: &mut Out) -> Done {
        let (o, s) = self.stat(n)?;
        let size = if o.is_folder { 0 } else { u32::try_from(s.st_size).unwrap_or(ALL) };
        out.u32(STORAGE).u16(if o.is_folder { format::FOLDER } else { format::ANY }).u16(0).u32(size);
        // Nothing of pictures.
        out.u16(0).u32(0).u32(0).u32(0).u32(0).u32(0).u32(0);
        out.u32(above(o)).u16(o.is_folder.into()).u32(0).u32(0);
        out.text(&o.name.to_string_lossy()).text(&date(s.st_ctime)).text(&date(s.st_mtime)).text("");
        Ok(vec![])
    }
    fn property(&self, o: &Order, out: &mut Out) -> Done {
        let n = o.at(0);
        let (it, s) = self.stat(n)?;
        match o.at(1) {
            0xdc01 => out.u32(STORAGE),
            0xdc02 => out.u16(if it.is_folder { format::FOLDER } else { format::ANY }),
            0xdc04 => out.u64(if it.is_folder { 0 } else { s.st_size as u64 }),
            0xdc0b => out.u32(above(it)),
            0xdc41 => out.u64(0).u64(n.into()),
            0xdc44 => out.text(&it.name.to_string_lossy()),
            _ => return Err(code::PROPERTY),
        };
        Ok(vec![])
    }

    /// The bytes of a file, from one on.
    fn give(&self, o: &Order, from: u64, most: u64) -> Result<(), Over> {
        let n = o.at(0);
        if self.folder.all.get(&n).is_none_or(|it| it.is_folder) {
            return self.answer(o, Err(code::HANDLE));
        }
        let Ok((file, size)) = self.folder.file(n).and_then(|f| f.metadata().map(|m| (f, m.len()))) else { return self.answer(o, Err(code::FAILED)) };
        let len = size.saturating_sub(from).min(most);
        let mut out = Out(vec![]);
        out.u32(u32::try_from(len + HEAD as u64).unwrap_or(ALL)).u16(is::DATA).u16(o.code).u32(o.number);
        let (mut went, mut short) = (0, false);
        loop {
            let had = out.0.len();
            let n = (len - went).min((MOST - had) as u64) as usize;
            out.0.resize(had + n, 0);
            // What is not there any more goes as zeros: how much there is was said already.
            short = short || file.read_exact_at(&mut out.0[had..], from + went).is_err();
            if short {
                out.0[had..].fill(0);
            }
            went += n as u64;
            self.way.send(self.turn, if went == len { says::LAST } else { says::MORE }, &out.0)?;
            if went == len {
                break;
            }
            out.0.clear();
        }
        let good = if o.code == 0x101b { vec![len as u32] } else { vec![] };
        self.answer(o, if short { Err(code::INCOMPLETE) } else { Ok(good) })
    }

    fn delete(&mut self, o: &Order) -> Done {
        if self.read_only {
            return Err(code::READ_ONLY);
        }
        if o.at(1) != 0 {
            return Err(code::BY_FORMAT);
        }
        let n = o.at(0);
        let those = if n == ALL || n == ROOT {
            self.folder.list(ROOT)
        } else {
            self.folder.all.get(&n).ok_or(code::HANDLE)?;
            vec![n]
        };
        let mut left = false;
        for n in those {
            if self.folder.place(n).and_then(|(at, name)| remove(&at, name, DEEP)).is_ok() {
                self.folder.drop(n);
            } else {
                left = true;
            }
        }
        if left { Err(code::PARTIAL) } else { Ok(vec![]) }
    }
    /// Something new is going to come. A folder is made at once.
    fn describe(&mut self, o: &Order, b: &[u8]) -> Done {
        self.info = None;
        if self.read_only {
            return Err(code::READ_ONLY);
        }
        if o.at(0) != 0 && o.at(0) != STORAGE {
            return Err(code::NO_STORAGE);
        }
        if o.at(0) == 0 && o.at(1) != 0 {
            return Err(code::DESTINATION);
        }
        let parent = self.is_folder(o.at(1))?;
        if b.len() < FIXED {
            return Err(code::NO_INFO);
        }
        let name = name_at(b, FIXED).ok_or(code::PARAMETER)?;
        // So that it is known if it is there already.
        self.folder.list(parent);
        let is_folder = u16_at(b, 4) == format::FOLDER;
        if is_folder {
            let at = self.folder.open(parent).map_err(|_| code::HANDLE)?;
            fs::mkdirat(&at, &*name, Mode::from_raw_mode(0o755)).map_err(|_| code::FULL)?;
        }
        let n = self.folder.called(parent, &name).unwrap_or_else(|| self.folder.add(parent, name.clone(), is_folder));
        if !is_folder {
            self.info = Some(Info { parent, name, size: u32_at(b, 8) });
        }
        Ok(vec![STORAGE, parent, n])
    }
    fn begin(&mut self, o: &Order) -> Result<Coming, u16> {
        if self.read_only {
            return Err(code::READ_ONLY);
        }
        let info = self.info.take().ok_or(code::NO_INFO)?;
        let at = self.folder.open(info.parent).map_err(|_| code::HANDLE)?;
        // Nobody is shown one with that name.
        let own = OsString::from(format!(".oxhive-player-{}-{}", std::process::id(), o.number));
        let file = fs::openat(&at, &*own, OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::from_raw_mode(0o644)).map_err(|_| code::FULL)?;
        Ok(Coming { order: o.clone(), info, at, own, file: file.into(), got: 0, bad: false })
    }
}
/// A file that has come goes to its place, if it is all that was said.
fn put(c: &Coming) -> Done {
    if c.bad {
        return Err(code::FULL);
    }
    if c.info.size != ALL && c.got != u64::from(c.info.size) || c.info.size == ALL && c.got < ALL.into() {
        return Err(code::INCOMPLETE);
    }
    let done = c.file.sync_all().and_then(|()| Ok(fs::renameat(&c.at, &*c.own, &c.at, &*c.info.name)?));
    done.map(|()| vec![]).map_err(|_| code::FULL)
}
/// Those of the root have nobody above.
fn above(o: &Object) -> u32 {
    if o.parent == ROOT { 0 } else { o.parent }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(dir: &Path) -> Folder {
        Folder::new(File::open(dir).unwrap().into(), None)
    }
    fn seen(f: &mut Folder, n: u32) -> Vec<(u32, String, bool)> {
        f.list(n).into_iter().map(|n| (n, f.all[&n].name.to_string_lossy().into_owned(), f.all[&n].is_folder)).collect()
    }

    #[test]
    fn what_is_shown_and_what_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let p = |n: &str| dir.path().join(n);
        std::fs::create_dir_all(p("b/in")).unwrap();
        std::fs::write(p("a"), b"12").unwrap();
        std::fs::write(p(".hidden"), b"").unwrap();
        std::os::unix::fs::symlink("/etc", p("out")).unwrap();
        let mut f = folder(dir.path());
        assert_eq!(seen(&mut f, ROOT), [(2, "a".into(), false), (3, "b".into(), true)]);
        assert_eq!(seen(&mut f, 3), [(4, "in".into(), true)]);
        assert_eq!(io::read_to_string(f.file(2).unwrap()).unwrap(), "12");
        // It becomes a link to another folder after it was listed.
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(other.path().join("in")).unwrap();
        std::fs::remove_dir_all(p("b")).unwrap();
        std::os::unix::fs::symlink(other.path(), p("b")).unwrap();
        assert!(f.open(3).is_err() && f.open(4).is_err() && f.file(3).is_err());
        remove(&f.root, OsStr::new("b"), 9).unwrap();
        assert!(other.path().join("in").exists() && !p("b").exists());
    }

    #[test]
    fn names_that_are_not_ones() {
        let with = |t: &str| {
            let mut o = Out(vec![]);
            o.text(t);
            name_at(&o.0, 0)
        };
        for bad in ["", ".", "..", "a/b", "/"] {
            assert_eq!(with(bad), None, "{bad}");
        }
        assert_eq!(with("ñandú 🎵"), Some("ñandú 🎵".into()));
        // Half of a pair, and a length that is not true.
        assert_eq!((name_at(&[2, 0, 0xd8, 0, 0], 0), name_at(&[9, b'a', 0], 0), name_at(&[], 0)), (None, None, None));
        let mut long = Out(vec![]);
        long.text(&"🎵".repeat(200));
        assert_eq!((long.0[0], long.0.len()), (255, 511));
        assert_eq!(date(1_700_000_000), "20231114T221320");
    }

    #[test]
    fn a_folder_goes_with_all_that_it_has() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("a/b/c")).unwrap();
        std::fs::write(dir.path().join("a/b/.x"), b"").unwrap();
        let mut f = folder(dir.path());
        let a = f.list(ROOT)[0];
        let b = f.list(a)[0];
        let (at, name) = f.place(a).unwrap();
        remove(&at, name, DEEP).unwrap();
        f.drop(a);
        assert!(!dir.path().join("a").exists() && !f.all.contains_key(&b) && f.list(ROOT).is_empty());
    }
}
