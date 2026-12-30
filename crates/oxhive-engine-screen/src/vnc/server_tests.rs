// Own
//! The whole server, with real sockets.
use super::*;
use oxhive_engine_base::{Answer, Ask, Input, Outside, Request, Token, inputs};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// One that is painted from outside, and counts how many times it is looked at.
struct Fake {
    surface: Surface,
    colour: Arc<AtomicU32>,
    looks: Arc<AtomicUsize>,
}
impl Screen for Fake {
    fn look(&mut self) {
        self.looks.fetch_add(1, Ordering::Relaxed);
        self.surface.put(8, 1, &[self.colour.load(Ordering::Relaxed)]);
    }
    fn surface(&mut self) -> &mut Surface {
        &mut self.surface
    }
}

struct Trial {
    server: Server,
    at: std::net::SocketAddr,
    inputs: Arc<Inputs>,
    colour: Arc<AtomicU32>,
    looks: Arc<AtomicUsize>,
    told: Arc<Mutex<Vec<(Event, u64)>>>,
}
fn serve(auth: Auth, browser: bool, share: Share, most: usize) -> Trial {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let (colour, looks, told) = (Arc::new(AtomicU32::new(1)), Arc::new(AtomicUsize::new(0)), Arc::new(Mutex::new(Vec::new())));
    let mut surface = Surface::default();
    surface.size(1024, 768).unwrap();
    let inputs = Inputs::new();
    let tells = told.clone();
    let server = Server::new(Settings {
        listeners: vec![(Listener::Tcp(listener), browser)],
        name: "QEMU (a)".into(),
        auth,
        lets: Lets::default(),
        share,
        most,
        locks: true,
        inputs: inputs.clone(),
        screen: Box::new(Fake { surface, colour: colour.clone(), looks: looks.clone() }),
        secure: None,
        wish: Box::new(|_| false),
        tell: Box::new(move |e, c| tells.lock().unwrap().push((e, c.number))),
    })
    .unwrap();
    Trial { server, at, inputs, colour, looks, told }
}
fn call(t: &Trial) -> TcpStream {
    let s = TcpStream::connect(t.at).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s
}
fn some(s: &mut TcpStream, n: usize) -> Vec<u8> {
    let mut b = vec![0; n];
    s.read_exact(&mut b).unwrap();
    b
}
/// It ends, with whatever is left before.
fn ends(mut s: TcpStream) -> bool {
    let mut b = [0; 4096];
    loop {
        match s.read(&mut b) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(e) => return e.kind() == io::ErrorKind::ConnectionReset,
        }
    }
}
fn come(t: &Trial, shared: u8) -> TcpStream {
    let mut s = call(t);
    assert_eq!(some(&mut s, 12), b"RFB 003.008\n");
    s.write_all(b"RFB 003.008\n\x01").unwrap();
    assert_eq!(some(&mut s, 6), [1, 1, 0, 0, 0, 0]);
    s.write_all(&[shared]).unwrap();
    s
}
fn is_in(s: &mut TcpStream) {
    let init = some(s, 32);
    assert_eq!((&init[..4], &init[24..]), (&[4, 0, 3, 0][..], &b"QEMU (a)"[..]));
}
const ALL: [u8; 10] = [3, 0, 0, 0, 0, 0, 4, 0, 3, 0];
const NEXT: [u8; 10] = [3, 1, 0, 0, 0, 0, 4, 0, 3, 0];
const PICTURE: usize = 4 + 12 + 1024 * 768 * 4;
fn until(what: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !what() {
        assert!(Instant::now() < end, "it never happens");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Must not 20, and what a screen that nobody sees costs: it is not looked at.
#[test]
fn it_looks_only_for_somebody() {
    let t = serve(Auth::None, false, Share::default(), 32);
    let mut s = come(&t, 1);
    is_in(&mut s);
    let still = |t: &Trial| {
        let before = t.looks.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(600));
        t.looks.load(Ordering::Relaxed) - before
    };
    assert_eq!(still(&t), 0, "it asked for nothing");
    s.write_all(&ALL).unwrap();
    // The rows may come in several rectangles.
    let head = some(&mut s, 4);
    let mut points = 0;
    for _ in 0..u16::from_be_bytes([head[2], head[3]]) {
        let r = some(&mut s, 12);
        let n = usize::from(u16::from_be_bytes([r[4], r[5]])) * usize::from(u16::from_be_bytes([r[6], r[7]]));
        some(&mut s, n * 4);
        points += n;
    }
    assert_eq!(points, 1024 * 768);
    assert_eq!(still(&t), 0, "it has all that it asked for");
    s.write_all(&NEXT).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!((1..=5).contains(&still(&t)), "nothing changes, so it looks four times in a second");
    t.colour.store(0x112233, Ordering::Relaxed);
    let head = some(&mut s, 16);
    assert_eq!((&head[..4], &head[6..8]), (&[0, 0, 0, 1][..], &[0, 1][..]));
    let n = usize::from(u16::from_be_bytes([head[8], head[9]])) * 4;
    assert!(some(&mut s, n).chunks(4).any(|p| p[..3] == [0x33, 0x22, 0x11]));
    drop(s);
    until(|| t.server.clients().is_empty());
    assert_eq!(still(&t), 0);
    let told: Vec<Event> = t.told.lock().unwrap().iter().map(|e| e.0).collect();
    assert_eq!(told, [Event::Connected, Event::Initialized, Event::Disconnected]);
}

/// Must not 20: one that asks and never reads, while another one works.
#[test]
fn one_that_does_not_read() {
    let t = serve(Auth::None, false, Share::default(), 32);
    let mut bad = come(&t, 1);
    bad.set_write_timeout(Some(Duration::from_millis(300))).unwrap();
    let mut sent = 0;
    // It is not heard any more, so what it writes does not go.
    while sent < 64 << 20 {
        match bad.write(&ALL.repeat(1000)) {
            Ok(n) => sent += n,
            Err(_) => break,
        }
    }
    assert!(sent < 64 << 20, "it swallowed {sent} bytes");
    let mut good = come(&t, 1);
    is_in(&mut good);
    good.write_all(&ALL).unwrap();
    some(&mut good, PICTURE);
    t.server.drop_clients();
    until(|| t.server.clients().is_empty());
}

#[test]
fn a_password_and_its_end() {
    let t = serve(Auth::Password, false, Share::default(), 32);
    let answers = |password: &[u8]| {
        let mut s = call(&t);
        some(&mut s, 12);
        s.write_all(b"RFB 003.008\n\x02").unwrap();
        let all = some(&mut s, 18);
        let challenge: [u8; 16] = all[2..].try_into().unwrap();
        s.write_all(&crate::vnc::session::answer(&challenge, password)).unwrap();
        some(&mut s, 4)[3] == 0
    };
    assert!(!answers(b""), "there is none, and nobody comes in");
    t.server.set_password(Some(b"secret"));
    assert!(answers(b"secret") && !answers(b"secreT") && !answers(b""));
    t.server.set_end(Some(SystemTime::now() - Duration::from_secs(1)));
    assert!(!answers(b"secret"));
    t.server.set_end(Some(SystemTime::now() + Duration::from_secs(3600)));
    assert!(answers(b"secret"));
    t.server.set_password(None);
    assert!(!answers(b"secret") && !answers(b""));
}

#[test]
fn who_may_be_with_whom() {
    let t = serve(Auth::None, false, Share::AllowExclusive, 32);
    let mut first = come(&t, 1);
    is_in(&mut first);
    let mut alone = come(&t, 0);
    is_in(&mut alone);
    assert!(ends(first), "it wanted to be alone");
    assert!(ends(come(&t, 1)), "and it is");
    assert_eq!(t.server.clients().iter().filter(|c| c.is_in).count(), 1);
    let t = serve(Auth::None, false, Share::ForceShared, 32);
    is_in(&mut come(&t, 1));
    assert!(ends(come(&t, 0)));
    let t = serve(Auth::None, false, Share::Ignore, 32);
    let (mut a, mut b) = (come(&t, 0), come(&t, 0));
    is_in(&mut a);
    is_in(&mut b);
}

/// Those that never say who they are, and one that speaks nonsense.
#[test]
fn many_that_do_not_come_in() {
    let t = serve(Auth::None, false, Share::default(), 3);
    let first = call(&t);
    let others: Vec<_> = (0..20).map(|_| call(&t)).collect();
    assert!(ends(first));
    until(|| t.server.clients().len() == 3);
    drop(others);
    let mut s = call(&t);
    s.write_all(&[0xff; 5000]).unwrap();
    assert!(ends(s));
    until(|| t.server.clients().is_empty());
}

#[test]
fn a_browser() {
    let t = serve(Auth::None, true, Share::default(), 32);
    let mut s = call(&t);
    s.write_all(b"GET / HTTP/1.1\r\nHost: a\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: binary\r\n\r\n").unwrap();
    let mut said = Vec::new();
    while !said.ends_with(b"\r\n\r\n") {
        said.extend(some(&mut s, 1));
    }
    assert!(said.starts_with(b"HTTP/1.1 101"));
    assert_eq!(some(&mut s, 14), b"\x82\x0cRFB 003.008\n");
    // A mask of zeros changes nothing.
    let says = |s: &mut TcpStream, what: &[u8]| s.write_all(&[&[0x82, 0x80 | what.len() as u8, 0, 0, 0, 0], what].concat()).unwrap();
    says(&mut s, b"RFB 003.008\n\x01\x01");
    let mut came = Vec::new();
    while came.len() < 6 + 32 {
        let head = some(&mut s, 2);
        assert!(head[0] == 0x82 && head[1] < 126);
        came.extend(some(&mut s, head[1].into()));
    }
    assert!(came.ends_with(b"QEMU (a)"));
    says(&mut s, &ALL);
    let head = some(&mut s, 10);
    assert_eq!((&head[..2], u64::from_be_bytes(head[2..].try_into().unwrap()) as usize >= PICTURE), (&[0x82, 127][..], true));
    let mut bad = call(&t);
    bad.write_all(b"GET /x HTTP/1.1\r\n\r\n").unwrap();
    assert_eq!(some(&mut bad, 12), b"HTTP/1.1 404");
    assert!(ends(bad));
}

/// What it presses comes, its capitals are put as the machine needs, and all is let go when it goes.
#[test]
fn keys_that_are_let_go() {
    let t = serve(Auth::None, false, Share::default(), 32);
    let mut keyboard = t.inputs.outside_of_trial("keyboard");
    let mut n = 0;
    let mut ask = || {
        n += 1;
        match keyboard.ask(Token { epoch: 0, ask: Ask(n) }, Request::Input { with: inputs::KEYS }) {
            Some(Answer::Input(all)) => all.to_vec(),
            _ => Vec::new(),
        }
    };
    ask();
    let mut s = come(&t, 1);
    is_in(&mut s);
    s.write_all(&[4, 1, 0, 0, 0, 0, 0, b'A']).unwrap();
    until(|| t.server.clients().iter().any(|c| c.is_in));
    std::thread::sleep(Duration::from_millis(200));
    drop(s);
    until(|| t.server.clients().is_empty());
    let key = |n: u32, down| Input::Key { usage: 7 << 16 | n, down };
    assert_eq!(ask(), [key(0x39, true), key(0x39, false), key(4, true), key(4, false)]);
}
