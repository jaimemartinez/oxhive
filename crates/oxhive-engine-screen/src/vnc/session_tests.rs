// Own
//! Clients that behave well and clients that do not.
use super::*;
use crate::vnc::encode::reader::{Bytes, Reader, wanted};

const CHALLENGE: [u8; 16] = [7; 16];

fn screen(w: u32, h: u32) -> Surface {
    let mut s = Surface::default();
    s.size(w, h).unwrap();
    for y in 0..h {
        s.put(0, y as usize, &(0..w).map(|x| if x / 40 % 3 == 0 { 0x102030 } else { (x * 7919 + y * 104_729) & 0xff_ffff }).collect::<Vec<u32>>());
    }
    s
}
fn sent(s: &mut Session) -> Vec<u8> {
    std::mem::take(&mut s.out)
}
/// One that is in, of the last version and without a password.
fn inside(screen: &Surface, lets: Lets) -> Session {
    let mut s = Session::new(Auth::None, lets, CHALLENGE);
    s.give(b"RFB 003.008\n\x01\x01");
    assert_eq!(s.next(), Ok(Some(Act::Enter { shared: true })));
    s.enter(screen, "a machine");
    assert_eq!(s.next(), Ok(None));
    sent(&mut s);
    s
}
fn encodings(s: &mut Session, all: &[i32]) {
    let mut m = vec![2, 0];
    m.extend((all.len() as u16).to_be_bytes());
    all.iter().for_each(|e| m.extend(e.to_be_bytes()));
    s.give(&m);
    assert_eq!(s.next(), Ok(None));
}
fn ask(s: &mut Session, more: bool, [x, y, w, h]: [u16; 4]) {
    let mut m = vec![3, more.into()];
    [x, y, w, h].iter().for_each(|n| m.extend(n.to_be_bytes()));
    s.give(&m);
    assert_eq!(s.next(), Ok(None));
}
/// Draws an answer over what the client had, and says how many rectangles it was.
fn draw(client: &mut Reader, to: &mut [Vec<u8>], width: usize, bytes: &[u8]) -> usize {
    let mut from = Bytes(bytes);
    assert_eq!(from.some(2), [0, 0]);
    let n = from.u16();
    for _ in 0..n {
        let (r, _, points) = client.rect(&mut from, PixelFormat::OURS);
        points.into_iter().enumerate().for_each(|(n, p)| to[(r.y + n / r.width) * width + r.x + n % r.width] = p);
    }
    assert!(from.0.is_empty());
    n
}

#[test]
fn who_comes_in() {
    let page = screen(16, 1);
    let mut s = Session::new(Auth::None, Lets::default(), CHALLENGE);
    s.give(b"RFB 003");
    assert_eq!(s.next(), Ok(None));
    s.give(b".008\n");
    assert_eq!(s.next(), Ok(None));
    assert_eq!(sent(&mut s), b"RFB 003.008\n\x01\x01");
    s.give(&[1, 0]);
    assert_eq!(s.next(), Ok(Some(Act::Enter { shared: false })));
    s.enter(&page, "one");
    assert_eq!(sent(&mut s), [&[0; 4][..], &[0, 16, 0, 1, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0, 0, 0, 0, 3], b"one"].concat());
    // The version 7 is not told that nothing was asked, and the 3 does not choose.
    for (version, answer) in [(b"RFB 003.007\n\x01", vec![1, 1]), (b"RFB 003.003\n\x01", vec![0, 0, 0, 1]), (b"RFB 003.005\n\x01", vec![0, 0, 0, 1])] {
        let mut s = Session::new(Auth::None, Lets::default(), CHALLENGE);
        sent(&mut s);
        s.give(version);
        let act = s.next();
        assert_eq!(sent(&mut s), answer);
        assert_eq!(act, if answer.len() == 2 { Ok(None) } else { Ok(Some(Act::Enter { shared: true })) });
    }
    for bad in [b"RFB 004.000\n", b"RFB 003.889\n", b"GET / HTTP/1", b"RFB 003.00a\n", b"RFB 003.008 "] {
        let mut s = Session::new(Auth::None, Lets::default(), CHALLENGE);
        s.give(bad);
        assert!(s.next().is_err());
    }
}

#[test]
fn a_password() {
    // The DES of a known answer (FIPS 81 and its key, with the bits of each byte the other way round as VNC has them).
    let key = [0x01u8, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef].map(u8::reverse_bits);
    let mut challenge = [0; 16];
    challenge[..8].copy_from_slice(b"Now is t");
    challenge[8..].copy_from_slice(b"he time ");
    let right = [0x3f, 0xa4, 0x0e, 0x8a, 0x98, 0x4d, 0x48, 0x15, 0x6a, 0x27, 0x17, 0x87, 0xab, 0x88, 0x83, 0xf9];
    let mut s = Session::new(Auth::Password, Lets::default(), challenge);
    s.give(b"RFB 003.008\n\x02");
    assert_eq!(s.next(), Ok(None));
    assert!(sent(&mut s).ends_with(&challenge));
    s.give(&right);
    assert_eq!(s.next(), Ok(Some(Act::Answer(right))));
    assert!(s.is_right(&right, &key) && s.is_right(&right, &[&key[..], b"more"].concat()) && !s.is_right(&right, &key[..7]) && !s.is_right(&[0; 16], &key));
    // Until it is said that it is right it asks for nothing.
    s.give(&[1]);
    assert_eq!((s.next(), s.is_in()), (Ok(None), false));
    s.answered(true).unwrap();
    assert_eq!(sent(&mut s), [0; 4]);
    assert_eq!(s.next(), Ok(Some(Act::Enter { shared: true })));
    let mut s = Session::new(Auth::Password, Lets::default(), challenge);
    s.give(b"RFB 003.008\n\x02");
    s.next().unwrap();
    sent(&mut s);
    assert!(s.answered(false).is_err());
    assert_eq!(sent(&mut s), b"\0\0\0\x01\0\0\0\x15Authentication failed");
    // It cannot choose to have none.
    let mut s = Session::new(Auth::Password, Lets::default(), challenge);
    s.give(b"RFB 003.008\n\x01");
    assert!(s.next().is_err());
}

#[test]
fn first_tls() {
    let auth = Auth::Tls { certificates: true, password: false };
    let begin = |rest: &[u8]| {
        let mut s = Session::new(auth, Lets::default(), CHALLENGE);
        s.give(b"RFB 003.008\n\x13\0\x02");
        assert_eq!(s.next(), Ok(None));
        assert!(sent(&mut s).ends_with(&[1, 19, 0, 2, 0, 1, 0, 0, 1, 4]));
        s.give(rest);
        (s.next(), s)
    };
    let (act, mut s) = begin(&[0, 0, 1, 4]);
    assert_eq!((act, sent(&mut s), s.waits()), (Ok(Some(Act::Secure)), vec![1], 0));
    s.secured();
    assert_eq!(sent(&mut s), [0; 4]);
    s.give(&[1]);
    assert_eq!(s.next(), Ok(Some(Act::Enter { shared: true })));
    // What was said in the clear is never taken as if it had come by TLS.
    assert!(begin(&[0, 0, 1, 4, 1]).0.is_err());
    assert!(begin(&[0, 0, 1, 1]).0.is_err());
    let mut old = Session::new(auth, Lets::default(), CHALLENGE);
    old.give(b"RFB 003.003\n");
    assert!(old.next().is_err());
}

#[test]
fn a_picture_and_what_changes() {
    let mut page = screen(200, 150);
    for encoding in [0, 5, 6, 7, 16] {
        let mut s = inside(&page, Lets::default());
        encodings(&mut s, &[encoding, 5, 0]);
        page.take();
        assert!(!s.wants_picture());
        ask(&mut s, false, [0, 0, 200, 150]);
        assert!(s.wants_picture());
        s.picture(&page);
        let (mut client, mut points) = (Reader::default(), vec![Vec::new(); 200 * 150]);
        draw(&mut client, &mut points, 200, &sent(&mut s));
        let same = |page: &Surface, points: &[Vec<u8>]| page.points().iter().zip(points).all(|(a, b)| wanted(encoding, PixelFormat::OURS, *a) == *b);
        assert!(same(&page, &points));
        // Nothing is sent until something changes, and then only that.
        ask(&mut s, true, [0, 0, 200, 150]);
        s.picture(&page);
        assert!(s.out.is_empty() && s.wants_picture());
        page.put(35, 77, &[0xabcdef ^ encoding as u32; 3]);
        s.changed(&page.take());
        s.picture(&page);
        let some = sent(&mut s);
        assert!(!some.is_empty() && some.len() < 16 + 80 && !s.wants_picture(), "{encoding}: {}", some.len());
        assert_eq!(draw(&mut client, &mut points, 200, &some), 1);
        assert!(same(&page, &points));
        // Where the client says that it wants it again.
        ask(&mut s, false, [190, 149, 65535, 65535]);
        s.picture(&page);
        assert_eq!(draw(&mut client, &mut points, 200, &sent(&mut s)), 1);
    }
}

/// Must not 15 and 16: the size changes in between, and a client that does not know it is never told of what is out of the one that it had.
#[test]
fn another_size() {
    let (small, large) = (screen(64, 40), screen(300, 90));
    for (knows, told) in [(-223, Some(0)), (-308, Some(16)), (0, None)] {
        let mut s = inside(&small, Lets::default());
        encodings(&mut s, &[knows]);
        let mut to = vec![Vec::new(); 300 * 90];
        for (page, was) in [(&large, (64, 40)), (&small, (300, 90)), (&large, (64, 40))] {
            ask(&mut s, false, [0, 0, was.0, was.1]);
            sent(&mut s);
            s.picture(page);
            let mut width = 64;
            if let Some(more) = told {
                let m = sent(&mut s);
                let size = [(page.width() as u16).to_be_bytes(), (page.height() as u16).to_be_bytes()].concat();
                assert!(m.len() == 16 + more && m[8..12] == size && m[12..16] == knows.to_be_bytes(), "{m:?}");
                assert!(!s.wants_picture());
                ask(&mut s, true, [0, 0, 1, 1]);
                s.picture(page);
                width = page.width();
            }
            // Whatever is out of the size would panic here.
            let high = if told.is_some() { page.height() } else { 40 };
            draw(&mut Reader::default(), &mut to[..width * high], width, &sent(&mut s));
        }
    }
}

/// Must not 20: one that does not read.
#[test]
fn it_never_fills_the_memory() {
    // It asks for pictures.
    let mut page = Surface::default();
    page.size(4000, 4000).unwrap();
    let mut s = inside(&page, Lets { power: true, ..Lets::default() });
    let mut most = 0;
    for _ in 0..50 {
        ask(&mut s, false, [0, 0, 4000, 4000]);
        s.picture(&page);
        most = most.max(s.out.len());
    }
    assert!(most > PICTURE && most < TOO_MUCH, "{most}");
    // What was cut comes with the next ones.
    let (mut to, mut client) = (vec![Vec::new(); 4000 * 4000], Reader::default());
    let mut n = 0;
    while !to.iter().all(|p| p.len() == 4) {
        draw(&mut client, &mut to, 4000, &sent(&mut s));
        ask(&mut s, true, [0; 4]);
        s.picture(&page);
        n += 1;
        assert!(n < 20);
    }
    // It asks for what is short to say, many times.
    let mut s = inside(&screen(16, 16), Lets::default());
    let mut end = Ok(None);
    for _ in 0..30000 {
        s.give(&[&[0, 0, 0, 0][..], &[0; 16]].concat());
        end = s.next();
        if end.is_err() {
            break;
        }
    }
    assert_eq!(end, Err(Closed("it does not read what it asks for")));
    assert!(s.out.len() < TOO_MUCH + 2000);
    // What it says that it is going to send is not kept before it comes, and before it is in it is nothing.
    let mut s = inside(&screen(16, 16), Lets::default());
    s.give(&[6, 0, 0, 0, 0, 0x10, 0, 0]);
    assert_eq!(s.next(), Ok(None));
    assert!(s.came.capacity() < 100);
    s.give(&vec![b'a'; TEXT]);
    assert_eq!(s.next(), Ok(Some(Act::Text(vec![b'a'; TEXT]))));
    s.give(&[6, 0, 0, 0, 0, 0x10, 0, 1]);
    assert!(s.next().is_err());
    // The same after it is let loose.
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(&vec![0; 50 << 20]).unwrap();
    let bomb = z.finish().unwrap();
    assert!(bomb.len() < 100_000);
    assert_eq!(unzip(&bomb), Err(Closed("its text is longer than 1 MiB")));
}

#[test]
fn keys_pointers_and_the_rest() {
    let mut s = inside(&screen(64, 64), Lets { power: true, sound: true, lossy: true });
    let mut one = |s: &mut Session, m: &[u8]| {
        s.give(m);
        s.next().unwrap()
    };
    assert_eq!(one(&mut s, &[4, 1, 0, 0, 0, 0, 0xff, 0x0d]), Some(Act::Key { sym: 0xff0d, code: None, down: true }));
    assert_eq!(one(&mut s, &[255, 0, 0, 0, 0, 0, 0, 0x61, 0, 0, 0, 30]), Some(Act::Key { sym: 0x61, code: Some(30), down: false }));
    // Only what it moves, until there is one that has a place.
    assert_eq!(one(&mut s, &[5, 1, 0, 10, 0, 20]), Some(Act::Pointer { buttons: 1, x: 0, y: 0 }));
    assert_eq!(one(&mut s, &[5, 0, 0, 7, 0, 25]), Some(Act::Pointer { buttons: 0, x: -3, y: 5 }));
    s.set_place(true);
    assert_eq!(one(&mut s, &[5, 0, 0, 7, 0, 25]), Some(Act::Pointer { buttons: 0, x: 7, y: 25 }));
    s.set_leds(2);
    assert!(sent(&mut s).is_empty(), "it does not know of them yet");
    encodings(&mut s, &[-257, -258, -258, -259, -261, -309, CLIPBOARD, -308]);
    let m = sent(&mut s);
    let head = |x: u8, w: u8, what: i32| [&[0, 0, 0, 1, 0, x, 0, 0, 0, w, 0, w][..], &what.to_be_bytes()].concat();
    let text = [&[3, 0, 0, 0][..], &(-8i32).to_be_bytes(), &0x1b00_0001u32.to_be_bytes(), &[0; 4]].concat();
    assert_eq!(m, [head(0, 64, -258), head(0, 64, -259), vec![250, 0, 1, 1], text, head(1, 64, -257), head(0, 1, -261), vec![2]].concat());
    s.set_place(false);
    assert_eq!(sent(&mut s), head(0, 64, -257));
    assert_eq!(one(&mut s, &[5, 0, 0x7f, 0xfe, 0x80, 0x01]), Some(Act::Pointer { buttons: 0, x: -1, y: 2 }));
    assert_eq!(one(&mut s, &[250, 0, 1, 2]), Some(Act::TurnOff));
    assert_eq!(one(&mut s, &[250, 0, 1, 3]), None);
    assert_eq!(sent(&mut s), [250, 0, 1, 0]);
    assert_eq!(one(&mut s, &[255, 1, 0, 0]), Some(Act::Sound(true)));
    assert_eq!(one(&mut s, &[255, 1, 0, 2, 3, 2, 0, 0, 0xac, 0x44]), Some(Act::SoundFormat(Sound { format: 3, channels: 2, frequency: 44100 })));
    let mut size = vec![251, 0, 3, 32, 2, 88, 1, 0];
    size.extend([0; 16]);
    assert_eq!(one(&mut s, &size), Some(Act::Size { width: 800, height: 600 }));
    s.sized(true);
    assert_eq!(sent(&mut s)[4..8], [0, 1, 0, 4]);
    // Texts, there and back.
    let mut with = |s: &mut Session, flags: u32, more: &[u8]| {
        let mut m = vec![6, 0, 0, 0];
        m.extend((-4 - more.len() as i32).to_be_bytes());
        m.extend(flags.to_be_bytes());
        m.extend(more);
        s.give(&m);
        s.next()
    };
    assert_eq!(with(&mut s, NOTIFY | OF_TEXT, &[]), Ok(Some(Act::HasText)));
    assert_eq!(with(&mut s, REQUEST | OF_TEXT, &[]), Ok(Some(Act::WantsText)));
    s.send_text("año".as_bytes());
    let m = sent(&mut s);
    assert_eq!(with(&mut s, PROVIDE | OF_TEXT, &m[12..]), Ok(Some(Act::Text("año".into()))));
    assert!(with(&mut s, PROVIDE | OF_TEXT, b"nothing").is_err());
    // The pointer: a point that is seen, one that is half seen and one that is not.
    let c = Cursor { width: 3, height: 1, hot: (1, 0), points: vec![0xff010203, 0x80ff0000, 0] };
    encodings(&mut s, &[-239]);
    sent(&mut s);
    s.set_cursor(&c);
    assert_eq!(sent(&mut s)[16..], [3, 2, 1, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0xc0]);
    encodings(&mut s, &[-239, -314]);
    sent(&mut s);
    s.set_cursor(&c);
    assert_eq!(sent(&mut s)[16..], [0, 0, 0, 0, 1, 2, 3, 255, 128, 0, 0, 128, 0, 0, 0, 0]);
    // What was not allowed.
    let mut s = inside(&screen(64, 64), Lets::default());
    encodings(&mut s, &[-259, -309]);
    assert!(sent(&mut s).is_empty());
    for bad in [&[250u8, 0, 1, 2][..], &[255, 1, 0, 0], &[255, 7], &[99]] {
        let mut s = inside(&screen(64, 64), Lets::default());
        s.give(bad);
        assert!(s.next().is_err());
    }
}

/// Any bytes, also with a good beginning: it ends or it goes on, and what waits has its limits.
#[test]
fn any_bytes() {
    let mut odd = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |most: u64| {
        odd ^= odd << 13;
        odd ^= odd >> 7;
        odd ^= odd << 17;
        (odd >> 20) % most
    };
    let page = screen(100, 60);
    let mut asked = 0;
    for _ in 0..3000 {
        let mut s = inside(&page, Lets { lossy: true, power: true, sound: true });
        for _ in 0..next(60) {
            let mut m: Vec<u8> = (0..next(40)).map(|_| [0, 1, 255, next(256) as u8][next(4) as usize]).collect();
            if next(8) != 0 {
                m.insert(0, [0, 2, 3, 3, 4, 5, 6, 250, 251, 255][next(10) as usize]);
            }
            if next(6) == 0 {
                m = [&[2, 0, 0, 3][..], &([0, 5, 6, 7, 16, -260][next(6) as usize]).to_be_bytes(), &(-300 + next(320) as i32).to_be_bytes(), &CLIPBOARD.to_be_bytes()].concat();
            }
            s.give(&m);
            let end = loop {
                match s.next() {
                    Ok(Some(_)) => asked += 1,
                    Ok(None) => break false,
                    Err(_) => break true,
                }
            };
            s.picture(&page);
            assert!(s.out.len() < TOO_MUCH && s.waits() <= TEXT + 100);
            if end {
                break;
            }
        }
    }
    assert!(asked > 1000, "{asked}");
}
