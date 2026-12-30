// Own
//! How sizes, times and rates are written.

use std::fmt::Write;
use std::time::Duration;

const UNITS: [(&str, u32); 6] = [("EiB", 60), ("PiB", 50), ("TiB", 40), ("GiB", 30), ("MiB", 20), ("KiB", 10)];

/// In the largest unit that is not above it, with three decimals unless they are nothing.
pub fn amount(value: f64) -> String {
    let unit = UNITS.iter().find(|(_, bits)| value >= (1u64 << bits) as f64);
    let (number, name) = match unit {
        Some(&(name, bits)) => (format!("{:.3}", value / (1u64 << bits) as f64), name),
        None => (format!("{value:.6}"), "bytes"),
    };
    let number = match number.split_once('.') {
        Some((whole, decimals)) if decimals.starts_with("000") => whole,
        _ => &number,
    };
    format!("{number} {name}")
}

/// So many each second. Never a number that is none, also if no time was seen to pass.
fn rate(count: f64, time: Duration) -> f64 {
    if time.is_zero() { f64::INFINITY } else { count / time.as_secs_f64() }
}

/// `H:MM:SS.CC`, or with `short` and less than a second `SS.CC sec`.
fn clock(time: Duration, short: bool) -> String {
    let (seconds, hundredths) = (time.as_secs(), time.subsec_millis() / 10);
    if short && seconds == 0 {
        return format!("00.{hundredths:02} sec");
    }
    format!("{}:{:02}:{:02}.{hundredths:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

/// What is said of a transfer that went well: with `compact`, one line for a program to read.
pub fn report(word: &str, offset: u64, bytes: u64, time: Duration, compact: bool) -> String {
    let (speed, ops) = (rate(bytes as f64, time), rate(1.0, time));
    if compact {
        return format!("{bytes},1,{},{speed:.3},{ops:.3}\n", clock(time, false));
    }
    format!(
        "{word} {bytes}/{bytes} bytes at offset {offset}\n{}, 1 ops; {} ({}/sec and {ops:.4} ops/sec)\n",
        amount(bytes as f64),
        clock(time, true),
        amount(speed)
    )
}

/// What was read, 16 bytes in each line, given to `out` some lines at a time.
pub fn dump(bytes: &[u8], offset: u64, out: &mut dyn std::io::Write) {
    let mut text = String::new();
    for (n, line) in bytes.chunks(16).enumerate() {
        let _ = write!(text, "{:08x}:  ", offset + n as u64 * 16);
        for b in line {
            for digit in [b >> 4, b & 15] {
                text.push(char::from_digit(digit.into(), 16).unwrap_or('?'));
            }
            text.push(' ');
        }
        text.push(' ');
        text.extend(line.iter().map(|&b| if b.is_ascii_alphanumeric() { char::from(b) } else { '.' }));
        text.push('\n');
        if text.len() > 1 << 15 {
            let _ = out.write_all(text.as_bytes());
            text.clear();
        }
    }
    let _ = out.write_all(text.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts() {
        for (value, text) in [
            (0.0, "0 bytes"),
            (512.0, "512 bytes"),
            (1023.5, "1023.500000 bytes"),
            (1536.0, "1.500 KiB"),
            (65536.0, "64 KiB"),
            (1048575.0, "1023.999 KiB"),
            (1048577.0, "1 MiB"),
            (4296015872.0, "4.001 GiB"),
            (9.3e18, "8.066 EiB"),
            (f64::INFINITY, "inf EiB"),
        ] {
            assert_eq!(amount(value), text);
        }
    }

    #[test]
    fn reports() {
        let say = |ms, compact| report("wrote", 4096, 65536, Duration::from_millis(ms), compact);
        assert_eq!(say(10, false), "wrote 65536/65536 bytes at offset 4096\n64 KiB, 1 ops; 00.01 sec (6.250 MiB/sec and 100.0000 ops/sec)\n");
        assert_eq!(say(3_723_450, false).lines().nth(1).unwrap(), "64 KiB, 1 ops; 1:02:03.45 (17.600881 bytes/sec and 0.0003 ops/sec)");
        assert_eq!(say(500, true), "65536,1,0:00:00.50,131072.000,2.000\n");
        assert!(say(0, false).ends_with("(inf EiB/sec and inf ops/sec)\n"));
    }

    #[test]
    fn dumps() {
        let mut out = vec![];
        dump(b"0123456789abcdefab \0", 0x1f0, &mut out);
        let wanted = "000001f0:  30 31 32 33 34 35 36 37 38 39 61 62 63 64 65 66  0123456789abcdef\n00000200:  61 62 20 00  ab..\n";
        assert_eq!(String::from_utf8(out).unwrap(), wanted);
    }
}
