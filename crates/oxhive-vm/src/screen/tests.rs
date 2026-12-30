use super::*;
use tokio::io::{AsyncReadExt, DuplexStream, ReadHalf, WriteHalf};
use tokio::task::JoinHandle;

const W: u16 = 8;
const H: u16 = 4;

/// Speaks as QEMU does. What it is asked and told is noted down.
struct Fake {
    w: WriteHalf<DuplexStream>,
    heard: Arc<Mutex<Vec<Vec<u8>>>>,
    reads: JoinHandle<()>,
}

async fn hear(mut r: ReadHalf<DuplexStream>, heard: Arc<Mutex<Vec<Vec<u8>>>>) {
    while let Ok(kind) = r.read_u8().await {
        let more = match kind {
            0 => 19,
            2 => { let mut b = [0; 3]; r.read_exact(&mut b).await.unwrap(); 4 * b[2] as usize }
            3 => 9,
            5 => 5,
            6 => 7,
            251 => 23,
            255 => match r.read_u8().await.unwrap() {
                0 => 10,
                _ => {
                    r.read_u8().await.unwrap();
                    let op = r.read_u8().await.unwrap();
                    r.read_exact(&mut vec![0; if op == 2 { 6 } else { 0 }]).await.unwrap();
                    heard.lock().unwrap().push(vec![1, op]);
                    continue;
                }
            },
            k => panic!("it said {k}"),
        };
        let mut m = vec![0; more];
        r.read_exact(&mut m).await.unwrap();
        if kind == 255 {
            m.insert(0, 0);
        }
        m.insert(0, kind);
        if kind != 6 && kind != 0 && kind != 2 {
            heard.lock().unwrap().push(m);
        }
    }
}

async fn serve(theirs: DuplexStream) -> Fake {
    let (mut r, mut w) = tokio::io::split(theirs);
    w.write_all(b"RFB 003.008\n").await.unwrap();
    r.read_exact(&mut [0; 12]).await.unwrap();
    w.write_all(&[1, 1]).await.unwrap();
    assert_eq!(r.read_u8().await.unwrap(), 1);
    w.write_all(&[0; 4]).await.unwrap();
    assert_eq!(r.read_u8().await.unwrap(), 0);
    let mut hello = [W.to_be_bytes(), H.to_be_bytes()].concat();
    hello.extend([0; 20]);
    w.write_all(&hello).await.unwrap();
    let heard = Arc::default();
    Fake { w, reads: tokio::spawn(hear(r, Arc::clone(&heard))), heard }
}

impl Fake {
    async fn dot(&mut self, x: u16, y: u16, c: u8) {
        let mut m = vec![0, 0, 0, 1];
        [x, y, 1, 1].iter().for_each(|v| m.extend(v.to_be_bytes()));
        m.extend([0, 0, 0, 0, c, 0, 0, 0]);
        self.w.write_all(&m).await.unwrap();
    }

    async fn relative(&mut self, on: u16) {
        let mut m = vec![0, 0, 0, 1];
        [on ^ 1, 0, 1, 1].iter().for_each(|v| m.extend(v.to_be_bytes()));
        m.extend((-257i32).to_be_bytes());
        self.w.write_all(&m).await.unwrap();
    }

    /// Everything of this kind until now.
    async fn take(&self, kind: u8) -> Vec<Vec<u8>> {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let mut all = self.heard.lock().unwrap();
        let (mine, rest) = all.drain(..).partition(|m| m[0] == kind);
        *all = rest;
        mine
    }
}

async fn open(s: &Screen, user: &str) -> (Place, Fake) {
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let qemu = tokio::spawn(serve(theirs));
    let p = s.enter(user, async || Ok(Wires { screen: Box::new(ours), tools: None })).await.unwrap();
    (p, qemu.await.unwrap())
}

async fn join(s: &Screen, user: &str) -> Place {
    s.enter(user, async || panic!("there was one already")).await.unwrap()
}

#[tokio::test(start_paused = true)]
async fn asks_for_pictures_only_while_somebody_can_take_them() {
    let s = Screen::default();
    let (p, mut q) = open(&s, "ana").await;
    assert_eq!(q.take(3).await.len(), 0, "nobody is ready yet");
    assert!(p.news(true).marks.is_some(), "the first one, still black");
    assert!(p.news(true).marks.is_none());
    let asked = q.take(3).await;
    assert_eq!((asked.len(), asked[0][1]), (1, 0), "all of it the first time");
    q.dot(3, 2, 0x55).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(p.picture().px[2 * W as usize + 3], 0x55);
    // Not ready: what changes is owed, and QEMU rests.
    assert!(p.news(false).marks.is_none());
    q.take(3).await;
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert!(q.take(3).await.is_empty());
    assert!(p.news(true).marks.is_some());
}

#[tokio::test]
async fn whoever_uses_it_does_not_wait_for_the_last_picture() {
    let s = Screen::default();
    let (ana, mut qemu) = open(&s, "ana").await;
    ana.news(false);
    assert!(qemu.take(3).await.is_empty(), "nobody can take any");
    assert!(ana.key(30, true));
    assert_eq!(qemu.take(3).await.len(), 1);
    // And the next one, with that one still here.
    qemu.dot(1, 1, 9).await;
    assert_eq!(qemu.take(3).await.len(), 1);
    qemu.dot(2, 1, 9).await;
    qemu.take(3).await;
    assert!(ana.news(true).marks.is_some_and(|m| m.any()));
}

#[tokio::test(start_paused = true)]
async fn one_types_and_the_others_look() {
    let s = Screen::default();
    let (ana, q) = open(&s, "ana").await;
    let ben = join(&s, "ben").await;
    assert_eq!(s.looking().await, 2);
    assert!(ana.key(30, true) && !ben.key(31, true) && !ben.point(1, 0, 0));
    assert_eq!(q.take(255).await, [rfb::key(30, true).to_vec()]);
    ben.ask();
    assert!(ben.waiting() && !ben.control());
    // Another one does not take the turn of the first who asked.
    let eva = join(&s, "eva").await;
    eva.ask();
    assert!(!ben.answer(true), "only whoever has it can give it");
    assert!(ana.answer(true));
    assert!(ben.control() && !ana.control());
    assert_eq!(q.take(255).await, [rfb::key(30, false).to_vec()], "what was held is released");
    ana.ask();
    assert!(!ben.answer(false) && ben.control() && !ana.waiting());
    let state = eva.news(false).state.unwrap();
    assert_eq!((state["control"].as_u64(), state["people"].as_array().unwrap().len()), (Some(2), 3));
}

/// `Instant` here is the real one, so this waits by turning the clock of the question back.
#[tokio::test]
async fn whoever_does_not_answer_gives_it() {
    let s = Screen::default();
    let (ana, _q) = open(&s, "ana").await;
    let ben = join(&s, "ben").await;
    ben.ask();
    ben.news(false);
    assert!(ana.control());
    ana.hub.state.lock().unwrap().asking.as_mut().unwrap().1 = Instant::now().checked_sub(ANSWER + Duration::from_secs(1)).unwrap();
    ben.news(false);
    assert!(ben.control() && !ben.waiting());
}

#[tokio::test(start_paused = true)]
async fn whoever_leaves_holds_nothing() {
    let s = Screen::default();
    let (ana, q) = open(&s, "ana").await;
    let ben = join(&s, "ben").await;
    ana.key(29, true);
    ana.key(46, true);
    ana.point(1, 65535, 65535);
    assert_eq!(q.take(5).await, [rfb::pointer(1, W - 1, H - 1).to_vec()]);
    q.take(255).await;
    drop(ana);
    assert_eq!(q.take(255).await, [rfb::key(29, false).to_vec(), rfb::key(46, false).to_vec()]);
    assert_eq!(q.take(5).await, [rfb::pointer(0, W - 1, H - 1).to_vec()]);
    assert!(ben.control());
}

#[tokio::test(start_paused = true)]
async fn many_keys_at_once_are_not_kept() {
    let s = Screen::default();
    let (ana, q) = open(&s, "ana").await;
    for k in 1..=100 {
        ana.key(k, true);
    }
    assert_eq!(q.take(255).await.len(), 32);
    ana.release();
    assert_eq!(q.take(255).await.len(), 32);
    ana.release();
    assert!(q.take(255).await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn moves_the_pointer_as_the_guest_wants_it() {
    let s = Screen::default();
    let (ana, mut q) = open(&s, "ana").await;
    ana.point(8, 0, 65535);
    assert_eq!(q.take(5).await, [rfb::pointer(8, 0, H - 1).to_vec(), rfb::pointer(0, 0, H - 1).to_vec()], "the wheel does not stay pressed");
    ana.push(0, 5, -5);
    assert!(q.take(5).await.is_empty(), "it wants positions");
    // Something has to have been asked for it to be told.
    ana.news(true);
    ana.news(true);
    q.relative(1).await;
    q.take(3).await;
    ana.point(0, 1, 1);
    ana.push(1, 5, i16::MIN);
    assert_eq!(q.take(5).await, [rfb::pointer(1, 0x7fff + 5, 0x7fff - 2000).to_vec()]);
}

#[tokio::test(start_paused = true)]
async fn asks_only_for_sizes_that_make_sense() {
    let s = Screen::default();
    let (ana, q) = open(&s, "ana").await;
    let ben = join(&s, "ben").await;
    assert!(!ana.resize(0, 0) && !ana.resize(100, 700) && !ana.resize(9000, 700) && !ana.resize(8192, 8192) && !ben.resize(800, 600));
    assert!(ana.resize(1027, 700));
    assert_eq!(q.take(251).await, [rfb::resize(1024, 700).to_vec()]);
}

#[tokio::test(start_paused = true)]
async fn closes_when_nobody_is_left_and_not_at_once() {
    let s = Screen::default();
    let (ana, q) = open(&s, "ana").await;
    drop(ana);
    tokio::time::sleep(LINGER / 2).await;
    let ben = join(&s, "ben").await;
    tokio::time::sleep(LINGER * 3).await;
    assert!(ben.news(false).over.is_none());
    drop(ben);
    tokio::time::sleep(LINGER * 2).await;
    assert!(q.reads.is_finished(), "QEMU draws for nobody");
    let (eva, _q) = open(&s, "eva").await;
    assert!(eva.control());
}

#[tokio::test(start_paused = true)]
async fn says_when_it_is_over() {
    let s = Screen::default();
    let (ana, q) = open(&s, "ana").await;
    s.close("The machine moved to another node").await;
    assert_eq!(ana.news(true).over.as_deref(), Some("The machine moved to another node"));
    assert!(!ana.key(30, true));
    drop(q);
    let (ben, q) = open(&s, "ben").await;
    q.reads.abort();
    drop(q);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(ben.news(true).over.is_some(), "QEMU went away");
}

#[tokio::test(start_paused = true)]
async fn does_not_let_everybody_in() {
    let s = Screen::default();
    let (_ana, _q) = open(&s, "ana").await;
    let mut all = vec![];
    for _ in 1..MAX_SEATS {
        all.push(join(&s, "ben").await);
    }
    assert!(s.enter("eva", async || panic!()).await.is_err());
    all.pop();
    join(&s, "eva").await;
}

#[tokio::test(start_paused = true)]
async fn waits_for_qemu_only_so_long() {
    let s = Screen::default();
    let (ours, _theirs) = tokio::io::duplex(64);
    assert!(s.enter("ana", async || Ok(Wires { screen: Box::new(ours), tools: None })).await.is_err());
}

/// Each time that it is opened, the next of these.
fn door<const N: usize>(ports: [tokio::io::DuplexStream; N]) -> Door {
    let ports = Mutex::new(VecDeque::from(ports));
    Box::new(move || -> Opening {
        let next = ports.lock().unwrap().pop_front().map(|p| Box::new(p) as Box<dyn Wire>);
        Box::pin(async { next })
    })
}

#[tokio::test(start_paused = true)]
async fn the_tools_are_greeted_until_they_answer_and_found_again() {
    let s = Screen::default();
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let ((port, inside), (again, inside_again)) = (tokio::io::duplex(1 << 16), tokio::io::duplex(1 << 16));
    let qemu = tokio::spawn(serve(theirs));
    let ana = s.enter("ana", async || Ok(Wires { screen: Box::new(ours), tools: Some(door([port, again])) })).await.unwrap();
    let _q = qemu.await.unwrap();
    for (n, side) in [inside, inside_again].into_iter().enumerate() {
        let (r, mut w) = tokio::io::split(side);
        let mut guest = tools::Reader::new(r);
        // The first two are lost.
        let mut greeted = 0;
        while greeted < 3 {
            let h = tokio::time::timeout(Duration::from_secs(20), guest.next()).await.expect("it is greeted again").unwrap();
            greeted += matches!(h, Some(Heard::Here { asks: true, .. })) as u32;
        }
        w.write_all(&tools::tests::here(false, false)).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(ana.news(false).state.unwrap()["tools"], true, "port {n}");
        // They asked too, and that has one answer. Another greeting is one that asks.
        let mut answers = 0;
        let insists = async {
            loop {
                match guest.next().await.unwrap() {
                    Some(Heard::Here { asks: true, .. }) => break,
                    Some(Heard::Here { asks: false, .. }) => answers += 1,
                    _ => {}
                }
            }
        };
        assert!(tokio::time::timeout(Duration::from_secs(100), insists).await.is_err(), "once they answer nobody insists");
        assert_eq!(answers, 1);
        drop((guest, w));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(ana.news(false).state.unwrap()["tools"], false);
    }
}

#[tokio::test(start_paused = true)]
async fn the_clipboard_only_moves_when_it_is_asked() {
    let s = Screen::default();
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (port, inside) = tokio::io::duplex(1 << 22);
    let qemu = tokio::spawn(serve(theirs));
    let ana = s.enter("ana", async || Ok(Wires { screen: Box::new(ours), tools: Some(door([port])) })).await.unwrap();
    let _q = qemu.await.unwrap();
    let ben = join(&s, "ben").await;
    let soon = || tokio::time::sleep(Duration::from_millis(20));
    assert_eq!(ana.news(false).state.unwrap()["tools"], false);
    assert!(!ana.put("before") && !ana.fetch());

    let (r, mut w) = tokio::io::split(inside);
    let mut guest = tools::Reader::new(r);
    let mut hears = async || loop {
        if let Some(h) = guest.next().await.unwrap() {
            return h;
        }
    };
    assert!(matches!(hears().await, Heard::Here { asks: true, .. }));
    w.write_all(&tools::tests::here(true, false)).await.unwrap();
    let Heard::Here { caps, asks: false } = hears().await else { panic!() };
    soon().await;
    assert_eq!(ana.news(false).state.unwrap()["tools"], true);

    // From the person to the machine, and only whoever has the keyboard.
    assert!(!ben.put("mine") && ana.put("a text"));
    assert_eq!(hears().await, Heard::Copied(true));
    w.write_all(&caps.fetch()).await.unwrap();
    assert_eq!(hears().await, Heard::Text("a text".into()));
    // Something else is copied there: ours is no longer the one.
    w.write_all(&caps.offer()).await.unwrap();
    soon().await;
    w.write_all(&caps.fetch()).await.unwrap();
    soon().await;
    assert_eq!(ana.news(false).state.unwrap()["copied"], 1);

    // What the guest sends without being asked reaches nobody.
    w.write_all(&caps.give(Some("take this"))).await.unwrap();
    soon().await;
    assert!(ana.news(false).text.is_none() && ben.news(false).text.is_none());
    assert!(!ben.fetch() && ana.fetch());
    while hears().await != (Heard::Pastes { text: true }) {}
    w.write_all(&caps.give(Some("inside"))).await.unwrap();
    soon().await;
    assert_eq!((ben.news(false).text, ana.news(false).text.as_deref()), (None, Some("inside")));
    w.write_all(&caps.give(Some("again"))).await.unwrap();
    soon().await;
    assert!(ana.news(false).text.is_none());

    // The tools say nonsense: the screen goes on without them.
    w.write_all(&[9; 200]).await.unwrap();
    soon().await;
    assert_eq!(ana.news(false).state.unwrap()["tools"], false);
    assert!(!ana.put("late") && ana.key(30, true));
}

#[tokio::test(start_paused = true)]
async fn a_file_goes_at_the_pace_of_the_machine() {
    let s = Screen::default();
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (port, inside) = tokio::io::duplex(100 << 10);
    let qemu = tokio::spawn(serve(theirs));
    let ana = s.enter("ana", async || Ok(Wires { screen: Box::new(ours), tools: Some(door([port])) })).await.unwrap();
    let _q = qemu.await.unwrap();
    let ben = join(&s, "ben").await;
    let soon = || tokio::time::sleep(Duration::from_millis(20));
    let (mut r, mut w) = tokio::io::split(inside);
    assert!(ana.file("a", 1).is_err(), "nobody is there");
    w.write_all(&tools::tests::here(true, false)).await.unwrap();
    soon().await;
    assert!(ben.file("a", 1).is_err() && ana.file("a", MAX_FILE + 1).is_err());
    let piece = vec![7; tools::MAX_PIECE];
    let size = 10 * piece.len() as u64;
    assert_eq!(ana.file("dir/a.bin", size).unwrap(), "a.bin");
    assert!(ana.file("b", 1).is_err(), "one at a time");
    assert!(ana.piece(&piece) && ana.news(false).file.is_none(), "it was not wanted yet");
    w.write_all(&tools::tests::status(1, 0)).await.unwrap();
    soon().await;
    assert_eq!(ana.news(false).file.unwrap()["wanted"], true);
    // The guest reads nothing: soon no more is taken.
    let mut taken = 0;
    while ana.piece(&piece) {
        taken += 1;
        soon().await;
        assert!(taken < 9);
    }
    let drained = tokio::spawn(async move {
        let mut b = vec![0; 1 << 16];
        while r.read(&mut b).await.is_ok_and(|n| n > 0) {}
    });
    soon().await;
    for _ in taken..10 {
        assert!(ana.piece(&piece));
        soon().await;
    }
    assert!(!ana.piece(&[1]), "more than it said");
    assert_eq!(ana.news(false).file.unwrap()["gone"], size);
    w.write_all(&tools::tests::status(1, 3)).await.unwrap();
    soon().await;
    assert_eq!(ana.news(false).file.unwrap()["saved"], true);
    ana.file("c", 5).unwrap();
    w.write_all(&tools::tests::status(2, 5)).await.unwrap();
    soon().await;
    assert!(ana.news(false).file.unwrap()["why"].as_str().unwrap().contains("locked"));
    assert!(ana.file("d", 5).is_ok());
    drop(ana);
    assert!(ben.file("e", 5).is_ok(), "whoever left took theirs away");
    drained.abort();
}

#[tokio::test(start_paused = true)]
async fn it_sounds_only_for_whoever_listens() {
    let s = Screen::default();
    let (ana, mut q) = open(&s, "ana").await;
    let ben = join(&s, "ben").await;
    ben.listen(true);
    ana.listen(false);
    assert_eq!(q.take(1).await, [[1, 2], [1, 0]]);
    let mut m = vec![255, 1, 0, 2];
    m.extend((sound::PIECE as u32 * 4 * 40).to_be_bytes());
    m.extend(vec![50; sound::PIECE * 4 * 40]);
    q.w.write_all(&m).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!((ana.news(false).sounds.len(), ben.news(false).sounds.len()), (0, MAX_SOUNDS), "what is late is left");
    drop(ben);
    assert_eq!(q.take(1).await, [[1, 1]], "QEMU stops telling it");
}

#[tokio::test(start_paused = true)]
async fn the_hands_of_an_android_only_obey_whoever_has_it() {
    let s = Screen::default();
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (port, inside) = tokio::io::duplex(1 << 16);
    let qemu = tokio::spawn(serve(theirs));
    let ana = s.enter("ana", async || Ok(Wires { screen: Box::new(ours), tools: Some(door([port])) })).await.unwrap();
    let _q = qemu.await.unwrap();
    let ben = join(&s, "ben").await;
    let soon = || tokio::time::sleep(Duration::from_millis(20));
    let (mut r, mut w) = tokio::io::split(inside);
    w.write_all(&tools::tests::here(true, false)).await.unwrap();
    soon().await;
    let one = [1, 0, 0, 0x80, 0xff, 0xff];
    assert!(!ana.button(4) && !ana.touch(&one, None) && ana.news(false).state.unwrap()["turned"].is_null(), "it is no Android");
    w.write_all(&tools::tests::turned(3)).await.unwrap();
    soon().await;
    assert_eq!(ana.news(false).state.unwrap()["turned"], 3);
    let mut b = vec![0; 1 << 16];
    let _ = r.read(&mut b).await.unwrap();
    assert!(!ben.button(4) && !ben.write("a") && !ben.turn(1) && !ben.touch(&one, None));
    assert!(!ana.touch(&[], None) && !ana.touch(&[2, 0, 0, 0, 0, 0], Some(1)) && !ana.touch(&[11; 56], Some(1)) && !ana.write("") && !ana.write(&"a".repeat(MAX_WRITTEN + 1)));
    assert!(!ben.files() && !ben.piece_of("a", 0) && !ana.piece_of("../a", 0));
    assert!(ana.button(4) && ana.write("ñ") && ana.turn(5) && ana.touch(&one, Some(u32::MAX)) && ana.scroll(1, 2, 0, -256) && ana.files());
    w.write_all(&[tools::tests::there("3 a.txt\n"), tools::tests::there("4 b.txt\n")].concat()).await.unwrap();
    soon().await;
    assert!(ben.news(false).taken.is_none());
    assert!(matches!(ana.news(false).taken, Some(Taken::Files(f)) if f == [("a.txt".to_string(), 3)]), "what nobody asked for is not taken");
    assert!(ana.piece_of("a.txt", 0));
    // Whoever leaves takes the fingers away.
    drop(ana);
    let want = [tools::button(4), tools::write("ñ"), tools::turn(1), tools::touch(0, &one), tools::scroll(1, 2, 0, -256), tools::files(), tools::piece("a.txt", 0), tools::touch(0, &[0])].concat();
    let mut got = vec![0; want.len()];
    tokio::time::timeout(Duration::from_secs(5), r.read_exact(&mut got)).await.unwrap().unwrap();
    untimed(&mut got);
    assert_eq!(got, want);
}

/// Takes away the moment that each finger has, and gives them.
fn untimed(all: &mut [u8]) -> Vec<i64> {
    let (mut k, mut out) = (0, vec![]);
    while k + 36 <= all.len() {
        if all[k + 12..k + 16] == 1005u32.to_le_bytes() {
            out.push(i64::from_le_bytes(all[k + 28..k + 36].try_into().unwrap()));
            all[k + 28..k + 36].fill(0);
        }
        k += 8 + u32::from_le_bytes(all[k + 4..k + 8].try_into().unwrap()) as usize;
    }
    out
}

/// With an Android whose hands answer, and what reaches them.
async fn hands(s: &Screen) -> (Place, Fake, ReadHalf<DuplexStream>, WriteHalf<DuplexStream>) {
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (port, inside) = tokio::io::duplex(1 << 10);
    let qemu = tokio::spawn(serve(theirs));
    let ana = s.enter("ana", async || Ok(Wires { screen: Box::new(ours), tools: Some(door([port])) })).await.unwrap();
    let q = qemu.await.unwrap();
    let (mut r, mut w) = tokio::io::split(inside);
    w.write_all(&[tools::tests::here(true, false), tools::tests::turned(0)].concat()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    let mut b = vec![0; 1 << 10];
    let n = r.read(&mut b).await.unwrap();
    let clock = tools::touch(0, &[]);
    assert!({ untimed(&mut b[..n]); b[..n].ends_with(&clock) }, "our clock is told before any finger");
    (ana, q, r, w)
}

#[tokio::test(start_paused = true)]
async fn fingers_that_arrive_together_keep_when_they_moved() {
    let s = Screen::default();
    let (ana, _q, mut r, _w) = hands(&s).await;
    ana.clock(5000);
    // A throw of 200 ms, of which nothing arrives until its end. Its clock is the one of the computer, that is why it is waited for so.
    std::thread::sleep(Duration::from_millis(230));
    for i in 0..=10u8 {
        assert!(ana.touch(&[1, 0, 0, i, 0, 0], Some(5010 + u32::from(i) * 20)));
    }
    // It says to be in the future, and that is not believed.
    assert!(ana.touch(&[0], Some(9000)));
    let mut got = vec![0; 11 * tools::touch(0, &[1, 0, 0, 0, 0, 0]).len() + tools::touch(0, &[0]).len()];
    tokio::time::timeout(Duration::from_secs(5), r.read_exact(&mut got)).await.unwrap().unwrap();
    let at = untimed(&mut got);
    assert!(at.len() == 12 && at[..11].windows(2).all(|w| w[1] - w[0] == 20) && at[10] <= at[11] && at[11] <= clock(), "{at:?}");
}

#[tokio::test(start_paused = true)]
async fn a_finger_that_could_not_be_said_to_leave_does_not_become_the_next_one() {
    let s = Screen::default();
    let (ana, _q, mut r, _w) = hands(&s).await;
    let one = |y: u8| [1, 0, 0, 0, 0, y];
    // The machine reads nothing, until no more fits.
    let mut told = 0;
    while ana.touch(&one(9), None) {
        told += 1;
        tokio::task::yield_now().await;
        assert!(told < 1000);
    }
    assert!(!ana.touch(&[0], None), "it does not fit");
    let mut all = vec![];
    let mut b = vec![0; 1 << 16];
    while let Ok(n) = tokio::time::timeout(Duration::from_millis(100), r.read(&mut b)).await {
        all.extend(&b[..n.unwrap()]);
    }
    untimed(&mut all);
    assert_eq!(all, [tools::touch(0, &one(9)).repeat(told), tools::touch(0, &[0])].concat(), "it is told as soon as it can be");
    assert!(ana.touch(&one(1), None), "and then the next one");
}

#[tokio::test(start_paused = true)]
async fn the_fingers_of_whoever_gives_the_keyboard_do_not_stay() {
    let s = Screen::default();
    let (ana, _q, mut r, _w) = hands(&s).await;
    let ben = join(&s, "ben").await;
    let one = [1, 0, 0, 0, 0, 9];
    assert!(ana.touch(&one, None));
    ben.ask();
    assert!(ana.answer(true) && !ana.touch(&[0], None) && ben.touch(&one, None));
    let want = [tools::touch(0, &one), tools::touch(0, &[0]), tools::touch(0, &one)].concat();
    let mut got = vec![0; want.len()];
    tokio::time::timeout(Duration::from_secs(5), r.read_exact(&mut got)).await.unwrap().unwrap();
    untimed(&mut got);
    assert_eq!(got, want);
}
