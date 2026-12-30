// Spec: docs/engine-specs/websocket.md
// Public: RFC 6455 (The WebSocket Protocol); RFC 9112 (HTTP/1.1)
//! What a browser puts around the protocol of VNC. A [`WebSocket`] takes the bytes that come and gives those that were inside; of a frame it keeps nothing but where it is in it, so a frame of any size costs nothing.
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha1::{Digest, Sha1};

/// The request, with its empty line.
const REQUEST: usize = 4096;
const FIELDS: usize = 32;
/// What the RFC gives to be put after the key.
const GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// Of a control frame.
const CONTROL: usize = 125;

const PIECE: u8 = 0;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

/// Where it is.
enum Step {
    /// The request, as much of it as there is.
    Asks(Vec<u8>),
    /// The beginning of a frame.
    Head(Vec<u8>),
    /// Inside one: what it is, its mask, turned to where it goes on, and what is left.
    Inside { kind: u8, mask: [u8; 4], left: u64 },
    /// It said that it goes, or it was told to.
    Over,
}

pub struct WebSocket {
    step: Step,
    /// A message that came in pieces has not ended.
    pieces: bool,
    /// Of the control frame that is being read.
    control: Vec<u8>,
    pong: Option<Vec<u8>>,
}

/// Nothing more is taken from it: what `out` has is sent and it is closed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Over;

impl Default for WebSocket {
    fn default() -> Self {
        WebSocket { step: Step::Asks(Vec::new()), pieces: false, control: Vec::new(), pong: None }
    }
}

impl WebSocket {
    /// Whether it asked and was told yes, so that there is somebody to speak with.
    pub fn is_open(&self) -> bool {
        matches!(self.step, Step::Head(_) | Step::Inside { .. })
    }
    /// What was inside goes to `inner`, and what has to be answered to `out`. `now` is in seconds since 1970.
    pub fn give(&mut self, mut bytes: &[u8], inner: &mut Vec<u8>, out: &mut Vec<u8>, now: u64) -> Result<(), Over> {
        while !bytes.is_empty() {
            match &mut self.step {
                Step::Over => return Err(Over),
                Step::Asks(all) => {
                    // From a little before what is new, as the empty line may come in two times.
                    let from = all.len().saturating_sub(3);
                    let had = all.len();
                    all.extend(&bytes[..bytes.len().min(REQUEST - had)]);
                    let Some(end) = all[from..].windows(4).position(|w| w == b"\r\n\r\n").map(|n| from + n + 4) else {
                        if all.len() == REQUEST {
                            return self.refuse("403 Request Entity Too Large", out, now);
                        }
                        return Ok(());
                    };
                    bytes = &bytes[end - had..];
                    match answer(&all[..end]) {
                        Ok(yes) => {
                            out.extend(yes.replace("DATE", &date(now)).into_bytes());
                            self.step = Step::Head(Vec::new());
                        }
                        Err(why) => return self.refuse(why, out, now),
                    }
                }
                Step::Head(head) => {
                    head.push(bytes[0]);
                    bytes = &bytes[1..];
                    match frame(head) {
                        Ok(None) => {}
                        Ok(Some((mask, left))) => {
                            let first = head[0];
                            let kind = first & 15;
                            if kind >= CLOSE {
                                self.control.clear();
                            } else {
                                if (kind == PIECE) != self.pieces {
                                    return self.close(1002, "the pieces are out of order", out);
                                }
                                self.pieces = first & 0x80 == 0;
                            }
                            self.step = Step::Inside { kind, mask, left };
                            self.ended(out)?;
                        }
                        Err((code, why)) => return self.close(code, why, out),
                    }
                }
                Step::Inside { kind, mask, left } => {
                    let n = usize::try_from(*left).unwrap_or(usize::MAX).min(bytes.len());
                    let (its, rest) = bytes.split_at(n);
                    let to = if *kind >= CLOSE { &mut self.control } else { &mut *inner };
                    let from = to.len();
                    to.extend(its);
                    for four in to[from..].chunks_mut(4) {
                        four.iter_mut().zip(*mask).for_each(|(b, m)| *b ^= m);
                    }
                    mask.rotate_left(n % 4);
                    *left -= n as u64;
                    bytes = rest;
                    self.ended(out)?;
                }
            }
        }
        Ok(())
    }
    /// If there is nothing left of the frame, what it asks for is done.
    fn ended(&mut self, out: &mut Vec<u8>) -> Result<(), Over> {
        let Step::Inside { kind, left: 0, .. } = self.step else { return Ok(()) };
        self.step = Step::Head(Vec::new());
        match kind {
            // One that is not sent yet is forgotten, as the RFC lets.
            PING => self.pong = Some(std::mem::take(&mut self.control)),
            CLOSE => {
                let code = match *self.control.as_slice() {
                    [] => 1000,
                    [high, low, ..] => u16::from_be_bytes([high, low]),
                    _ => 1002,
                };
                // Those that may be said in a frame.
                let code = if matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999) { code } else { 1002 };
                return self.close(code, "peer requested close", out);
            }
            _ => {}
        }
        Ok(())
    }
    fn refuse(&mut self, why: &str, out: &mut Vec<u8>, now: u64) -> Result<(), Over> {
        self.step = Step::Over;
        let version = if why.starts_with("400") { "Sec-WebSocket-Version: 13\r\n" } else { "" };
        out.extend(format!("HTTP/1.1 {why}\r\nServer: QEMU VNC\r\nDate: {}\r\n{version}Connection: close\r\nContent-Length: 0\r\n\r\n", date(now)).into_bytes());
        Err(Over)
    }
    /// Says goodbye.
    pub fn close(&mut self, code: u16, why: &str, out: &mut Vec<u8>) -> Result<(), Over> {
        if self.is_open() {
            head(CLOSE, 2 + why.len(), out);
            out.extend(code.to_be_bytes());
            out.extend(why.as_bytes());
        }
        self.step = Step::Over;
        Err(Over)
    }
    /// The answer to the last ping, if it waits. It goes between two frames.
    pub fn pong(&mut self, out: &mut Vec<u8>) {
        if let Some(its) = self.pong.take() {
            head(PONG, its.len(), out);
            out.extend(its);
        }
    }
}

/// The beginning of a frame of ours, whole and without a mask.
pub fn head(kind: u8, len: usize, out: &mut Vec<u8>) {
    out.push(0x80 | kind);
    match len {
        0..126 => out.push(len as u8),
        126..0x1_0000 => {
            out.push(126);
            out.extend((len as u16).to_be_bytes());
        }
        _ => {
            out.push(127);
            out.extend((len as u64).to_be_bytes());
        }
    }
}
/// `inner` in one frame.
pub fn wrap(inner: &[u8], out: &mut Vec<u8>) {
    head(BINARY, inner.len(), out);
    out.extend(inner);
}

type Bad = (u16, &'static str);

/// The mask and the length, when all the head is there.
fn frame(head: &[u8]) -> Result<Option<([u8; 4], u64)>, Bad> {
    let (Some(&first), Some(&second)) = (head.first(), head.get(1)) else { return Ok(None) };
    let kind = first & 15;
    if first & 0x70 != 0 {
        return Err((1002, "a bit that is reserved is set"));
    }
    if !matches!(kind, PIECE | BINARY | CLOSE | PING | PONG) {
        return Err((1003, "only binary, close, ping, and pong frames are supported"));
    }
    if second & 0x80 == 0 {
        return Err((1002, "client frames must be masked"));
    }
    if kind >= CLOSE {
        if first & 0x80 == 0 {
            return Err((1008, "only binary frames may be fragmented"));
        }
        if usize::from(second & 0x7f) > CONTROL {
            return Err((1002, "control frame is too large"));
        }
    }
    let more = match second & 0x7f {
        126 => 2,
        127 => 8,
        _ => 0,
    };
    let Some((len, mask)) = head.get(2..6 + more).map(|h| h.split_at(more)) else { return Ok(None) };
    let long = len.iter().fold(0, |all, b| all << 8 | u64::from(*b));
    let long = match more {
        0 => u64::from(second & 0x7f),
        2 if long < 126 => return Err((1002, "a length is not in its shortest form")),
        8 if long < 0x1_0000 || long >> 63 != 0 => return Err((1002, "a length is not in its shortest form")),
        _ => long,
    };
    Ok(Some(([mask[0], mask[1], mask[2], mask[3]], long)))
}

/// What is answered to that request, with `DATE` where the date goes.
fn answer(request: &[u8]) -> Result<String, &'static str> {
    const BAD: &str = "400 Bad Request";
    let text = std::str::from_utf8(request).map_err(|_| BAD)?;
    let mut lines = text.trim_end_matches("\r\n").split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (Some("GET"), Some(path), Some("HTTP/1.1"), None) = (first.next(), first.next(), first.next(), first.next()) else { return Err(BAD) };
    if path != "/" {
        return Err("404 Not Found");
    }
    let mut fields = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(BAD)?;
        if fields.len() == FIELDS || name.is_empty() || name.contains([' ', '\t']) {
            return Err(BAD);
        }
        fields.push((name, value.trim_matches([' ', '\t'])));
    }
    // One that has to be only once, and is.
    let one = |name: &str| {
        let mut its = fields.iter().filter(|f| f.0.eq_ignore_ascii_case(name)).map(|f| f.1);
        its.next().filter(|_| its.next().is_none())
    };
    let has = |list: &str, word: &str| list.split(',').any(|w| w.trim().eq_ignore_ascii_case(word));
    let right = one("Host").is_some()
        && one("Upgrade").is_some_and(|v| has(v, "websocket"))
        && one("Connection").is_some_and(|v| has(v, "upgrade"))
        && one("Sec-WebSocket-Version") == Some("13");
    let key = one("Sec-WebSocket-Key").filter(|k| k.len() == 24 && STANDARD.decode(k).is_ok_and(|k| k.len() == 16)).filter(|_| right).ok_or(BAD)?;
    let mut lists = fields.iter().filter(|f| f.0.eq_ignore_ascii_case("Sec-WebSocket-Protocol")).peekable();
    let protocol = match lists.peek() {
        None => "",
        Some(_) if lists.any(|f| has(f.1, "binary")) => "Sec-WebSocket-Protocol: binary\r\n",
        Some(_) => return Err(BAD),
    };
    let accept = STANDARD.encode(Sha1::new().chain_update(key).chain_update(GUID).finalize());
    Ok(format!("HTTP/1.1 101 Switching Protocols\r\nServer: QEMU VNC\r\nDate: DATE\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n{protocol}\r\n"))
}

/// As HTTP writes it.
fn date(now: u64) -> String {
    let (days, secs) = (now / 86400, now % 86400);
    // The year begins in March, so that the day that is not always there is the last one.
    let from = days + 719_468;
    let (era, day) = (from / 146_097, from % 146_097);
    let year = (day - day / 1460 + day / 36524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let of_month = of_year - (153 * month + 2) / 5 + 1;
    let names = ["Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec", "Jan", "Feb"];
    let week = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let year = era * 400 + year + u64::from(month >= 10);
    format!("{}, {of_month:02} {} {year:04} {:02}:{:02}:{:02} GMT", week[(days % 7) as usize], names[month as usize % 12], secs / 3600, secs / 60 % 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASKS: &str = "GET / HTTP/1.1\r\nHost: a\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n";

    fn asked(with: &str) -> (WebSocket, String, bool) {
        let (mut w, mut out) = (WebSocket::default(), Vec::new());
        let right = w.give(with.as_bytes(), &mut Vec::new(), &mut out, 784_111_777).is_ok();
        (w, String::from_utf8(out).unwrap(), right)
    }
    fn masked(first: u8, inner: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        head(0, inner.len(), &mut out);
        out[0] = first;
        out[1] |= 0x80;
        out.extend([1, 2, 3, 4]);
        out.extend(inner.iter().zip([1, 2, 3, 4].iter().cycle()).map(|(a, b)| a ^ b));
        out
    }

    #[test]
    fn who_asks() {
        // The key and its answer are those of the RFC, and the date that of RFC 9110.
        let (w, said, _) = asked(&format!("{ASKS}\r\n"));
        assert!(w.is_open() && said.starts_with("HTTP/1.1 101 ") && said.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n") && !said.contains("Protocol: "), "{said}");
        assert!(said.contains("Date: Sun, 06 Nov 1994 08:49:37 GMT\r\n"), "{said}");
        assert_eq!((date(0), date(951_782_400)), ("Thu, 01 Jan 1970 00:00:00 GMT".into(), "Tue, 29 Feb 2000 00:00:00 GMT".into()));
        assert!(asked(&format!("{ASKS}Sec-WebSocket-Protocol: chat, binary\r\n\r\n")).1.contains("Sec-WebSocket-Protocol: binary\r\n"));
        let no = |with: String, what: &str| {
            let (w, said, right) = asked(&with);
            assert!(!right && !w.is_open() && said.starts_with(&format!("HTTP/1.1 {what}")), "{with}: {said}");
        };
        no(format!("{ASKS}Sec-WebSocket-Protocol: binaryx\r\n\r\n"), "400");
        no(format!("{ASKS}Sec-WebSocket-Version: 13\r\n\r\n"), "400");
        no(format!("{}\r\n", ASKS.replace("GET / ", "GET /x ")), "404");
        for (what, with) in [("GET / ", "POST / "), ("HTTP/1.1", "HTTP/1.0"), (" HTTP/1.1", ""), ("GET / HTTP/1.1", "GET"), ("GET / HTTP/1.1", "GET/HTTP/1.1"), ("Host: a", "Host a"), ("dGhl", "dGh"), (": 13", ": 8")] {
            no(format!("{}\r\n", ASKS.replacen(what, with, 1)), "400");
        }
        // How much it may ask: 32 fields, and 4096 bytes.
        let more = |n| (0..n).map(|n| format!("X{n}: 1\r\n")).collect::<String>();
        assert!(asked(&format!("{ASKS}{}\r\n", more(27))).2);
        no(format!("{ASKS}{}\r\n", more(28)), "400");
        let long = |n: usize| format!("{ASKS}X: {}\r\n\r\n", "x".repeat(n - ASKS.len() - 7));
        assert!(asked(&long(4095)).2 && asked(&long(4096)).2);
        no(long(4097), "403");
    }

    /// Whole and one byte at a time.
    #[test]
    fn frames() {
        let mut all = format!("{ASKS}\r\n").into_bytes();
        let long: Vec<u8> = (0..70_000u32).map(|n| (n * 7 >> 3) as u8).collect();
        all.extend(masked(2, b"he"));
        all.extend(masked(0x89, b"ping"));
        all.extend(masked(0x80, b"llo"));
        all.extend(masked(0x82, b""));
        all.extend(masked(0x82, &long[..300]));
        all.extend(masked(0x82, &long));
        for by in [all.len(), 1, 7, 4096] {
            let (mut w, mut inner, mut out) = (WebSocket::default(), Vec::new(), Vec::new());
            all.chunks(by).for_each(|b| w.give(b, &mut inner, &mut out, 0).unwrap());
            assert!(inner[..5] == *b"hello" && inner[5..305] == long[..300] && inner[305..] == long, "{by}");
            out.clear();
            w.pong(&mut out);
            assert_eq!(out, b"\x8a\x04ping");
            out.clear();
            assert_eq!(w.give(&masked(0x88, &[3, 0xe9, b'x']), &mut inner, &mut out, 0), Err(Over));
            assert_eq!(out[..4], [0x88, 22, 3, 0xe9]);
            assert_eq!(w.give(b"x", &mut inner, &mut out, 0), Err(Over));
        }
    }

    #[test]
    fn what_is_not_let() {
        let big = |first, more: &[u8]| [&[first, 0xff], more, &[0; 4]].concat();
        for (what, code) in [
            (vec![0x82, 1, 0], 1002),
            (masked(0x81, b"a"), 1003),
            (masked(0x89, &[0; 126]), 1002),
            (masked(9, b""), 1008),
            (masked(0xc2, b""), 1002),
            (masked(0x80, b""), 1002),
            ([masked(2, b"a"), masked(0x82, b"a")].concat(), 1002),
            (vec![0x82, 0xfe, 0, 125, 0, 0, 0, 0], 1002),
            (big(0x82, &[0, 0, 0, 0, 0, 0, 0xff, 0xff]), 1002),
            (big(0x82, &[0x80, 0, 0, 0, 0, 0, 0, 0]), 1002),
            (masked(0x88, &[1]), 1002),
            (masked(0x88, &[3, 0xed]), 1002),
            (masked(0x88, &[]), 1000),
        ] {
            let mut w = asked(&format!("{ASKS}\r\n")).0;
            let mut out = Vec::new();
            assert_eq!(w.give(&what, &mut Vec::new(), &mut out, 0), Err(Over), "{what:x?}");
            assert_eq!((out[0], u16::from_be_bytes([out[2], out[3]])), (0x88, code), "{what:x?}");
        }
        // The largest there is keeps nothing.
        let mut w = asked(&format!("{ASKS}\r\n")).0;
        w.give(&big(0x82, &[0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]), &mut Vec::new(), &mut Vec::new(), 0).unwrap();
    }
}
