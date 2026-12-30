//! What goes by one card, to a file that others opened, in the format of pcap.

use crate::frame::{headers, is_of};
use crate::proto::{Captured, Card, End, Fault, MAX_CAPTURE, MAX_MIB, Result};
use crate::socket::{open, quiet};
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The largest frame with the offloads of a virtual card, and its headers.
const LARGEST: usize = 65535 + 64;

pub fn begin(out: &mut impl Write) -> std::io::Result<()> {
    let mut h = 0xa1b2_c3d4u32.to_le_bytes().to_vec();
    h.extend([2, 0, 4, 0]);
    h.extend([0; 8]);
    h.extend((LARGEST as u32).to_le_bytes());
    // Ethernet.
    h.extend(1u32.to_le_bytes());
    out.write_all(&h)
}

/// How much it takes in the file. With its real size, although not all of it is kept.
pub fn add(out: &mut impl Write, at: Duration, frame: &[u8], whole: bool) -> std::io::Result<u64> {
    let kept = if whole { frame } else { &frame[..headers(frame)] };
    for n in [at.as_secs() as u32, at.subsec_micros(), kept.len() as u32, frame.len() as u32] {
        out.write_all(&n.to_le_bytes())?;
    }
    out.write_all(kept)?;
    Ok(16 + kept.len() as u64)
}

pub fn capture(card: &Card, mac: [u8; 6], seconds: u64, mib: u64, whole: bool, file: File, gone: impl Fn() -> bool) -> Result<Captured> {
    if !(1..=MAX_CAPTURE).contains(&seconds) || !(1..=MAX_MIB).contains(&mib) {
        return Err(Fault::Refused(format!("a capture has up to {MAX_CAPTURE} seconds and {MAX_MIB} MiB")));
    }
    let mut s = open(card, Duration::from_millis(200), None)?;
    let fail = |e: std::io::Error| Fault::Failed(format!("the capture cannot be written: {e}"));
    let mut out = BufWriter::new(file);
    begin(&mut out).map_err(fail)?;
    let (end, most) = (Instant::now() + Duration::from_secs(seconds), mib << 20);
    let (mut buf, mut done) = (vec![0; LARGEST], Captured { packets: 0, bytes: 24, end: End::Time });
    let mut looked = Instant::now();
    while Instant::now() < end {
        if looked.elapsed() > Duration::from_millis(200) {
            looked = Instant::now();
            if gone() {
                done.end = End::Asked;
                break;
            }
        }
        let n = match s.read(&mut buf) {
            Ok(n) => n,
            Err(e) if quiet(&e) => {
                out.flush().map_err(fail)?;
                continue;
            }
            // Its machine was switched off, and what there was is kept.
            Err(_) => {
                done.end = End::Off;
                break;
            }
        };
        if !is_of(&buf[..n], mac) {
            continue;
        }
        if done.bytes + 16 + n as u64 > most {
            done.end = End::Size;
            break;
        }
        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        done.bytes += add(&mut out, at, &buf[..n], whole).map_err(fail)?;
        done.packets += 1;
    }
    out.flush().map_err(fail)?;
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_a_pcap_that_says_what_it_left_out() {
        let mut f = vec![];
        begin(&mut f).unwrap();
        assert_eq!((f.len(), &f[20..]), (24, &[1, 0, 0, 0][..]));
        let frame = [&[0; 12][..], &[0x12, 0x34], b"secret"].concat();
        assert_eq!(add(&mut f, Duration::from_micros(1_000_002), &frame, false).unwrap(), 30);
        assert_eq!(&f[24..40], &[1, 0, 0, 0, 2, 0, 0, 0, 14, 0, 0, 0, 20, 0, 0, 0]);
        assert!(!String::from_utf8_lossy(&f).contains("secret"));
        add(&mut f, Duration::ZERO, &frame, true).unwrap();
        assert!(String::from_utf8_lossy(&f).ends_with("secret"));
    }
}
