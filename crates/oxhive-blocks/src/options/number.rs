// From: util/cutils.c, util/qemu-option.c
// Copyright (c) 2006 Fabrice Bellard
// Copyright (c) 2009 Kevin Wolf
// The whole notices are in NOTICES.md.
//! Numbers, sizes and yes or no, from a text. The errors are those of the old options, with the name of the option.

use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrong {
    /// It is not one.
    Text,
    /// It is one, and does not fit.
    Range,
}

const SPACE: [char; 6] = [' ', '\t', '\n', '\u{b}', '\u{c}', '\r'];

/// Whether it has a minus, and what is after the sign.
fn sign(text: &str) -> (bool, &str) {
    let t = text.trim_start_matches(SPACE);
    match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    }
}

/// The digits at the beginning of `text`, and what comes after them. `None`: there are none. The number is `None` if it does not fit.
fn digits(text: &str, base: u32) -> Option<(Option<u64>, &str)> {
    let end = text.bytes().position(|c| !(c as char).is_digit(base)).unwrap_or(text.len());
    let (number, rest) = text.split_at(end);
    let value = number.bytes().try_fold(0u64, |n, c| n.checked_mul(base.into())?.checked_add((c as char).to_digit(base)?.into()));
    (end > 0).then_some((value, rest))
}

/// Without its sign: the size and what follows. Also `0x`, `0b`, and octal with a 0.
fn based(text: &str) -> Option<(Option<u64>, &str)> {
    let b = text.as_bytes();
    let other = match (b.first(), b.get(1)) {
        (Some(b'0'), Some(b'x' | b'X')) => digits(&text[2..], 16),
        (Some(b'0'), Some(b'b' | b'B')) => digits(&text[2..], 2),
        (Some(b'0'), _) => return digits(text, 8),
        _ => return digits(text, 10),
    };
    other.or_else(|| digits(text, 8))
}

/// Decimal, `0x`, `0b` or octal with a 0 in front; space and a sign may go before. A negative one is its complement to 2^64.
pub fn whole(text: &str) -> std::result::Result<u64, Wrong> {
    let (negative, text) = sign(text);
    match based(text) {
        Some((value, "")) => value.map(|v| if negative { v.wrapping_neg() } else { v }).ok_or(Wrong::Range),
        _ => Err(Wrong::Text),
    }
}

/// The same with a sign that counts.
pub fn signed(text: &str) -> std::result::Result<i64, Wrong> {
    let (negative, text) = sign(text);
    match based(text) {
        Some((value, "")) => value.and_then(|v| i64::try_from(if negative { -i128::from(v) } else { i128::from(v) }).ok()).ok_or(Wrong::Range),
        _ => Err(Wrong::Text),
    }
}

fn suffix(c: u8) -> Option<u32> {
    Some(match c.to_ascii_uppercase() {
        b'B' => 0,
        b'K' => 10,
        b'M' => 20,
        b'G' => 30,
        b'T' => 40,
        b'P' => 50,
        b'E' => 60,
        _ => return None,
    })
}

/// Bytes, with a suffix B, K, M, G, T, P or E or without it. With a suffix it may have decimals (`1.5k`), if it is not in hexadecimal.
/// What is not wanted: octal (`010` is 10), exponents (`1e3`), and anything negative, also `-0`.
pub fn bytes(text: &str) -> std::result::Result<u64, Wrong> {
    let (negative, t) = sign(text);
    let (value, mut rest) = match digits(t, 10) {
        Some(d) => d,
        // `.5k`
        None if t.starts_with('.') && t[1..].starts_with(|c: char| c.is_ascii_digit()) => (Some(0), t),
        None => return Err(Wrong::Text),
    };
    // One that does not fit has to be a number to its end to be told apart.
    let range = |rest: &str| Err(if rest.is_empty() { Wrong::Range } else { Wrong::Text });
    let Some(mut value) = value.filter(|_| !negative) else {
        let dot = digits(t, 10).is_none();
        return range(if dot { digits(&t[1..], 10).map_or(rest, |(_, r)| r) } else { rest });
    };
    if value == 0 && rest.starts_with(['x', 'X']) {
        return match digits(&rest[1..], 16) {
            Some((v, "")) => v.ok_or(Wrong::Range),
            _ => Err(Wrong::Text),
        };
    }
    // Of 2^64.
    let mut part = 0u64;
    if let Some(after) = rest.strip_prefix('.') {
        let end = after.bytes().position(|c| !c.is_ascii_digit()).unwrap_or(after.len());
        let fraction: f64 = if end == 0 { 0.0 } else { format!("0.{}", &after[..end]).parse().unwrap_or(0.0) };
        if fraction >= 1.0 {
            value = match value.checked_add(1) {
                Some(v) => v,
                None => return range(&after[end..]),
            };
        } else {
            part = (fraction * 18446744073709551616.0) as u64;
            // Never nothing, if it was something.
            if part == 0 && after[..end].bytes().any(|c| c != b'0') {
                part = 1;
            }
        }
        rest = &after[end..];
    }
    let mut shift = 0;
    if let Some(s) = rest.bytes().next().and_then(suffix) {
        shift = s;
        rest = &rest[1..];
    }
    if shift == 0 && part != 0 {
        return Err(Wrong::Text);
    }
    let part = u128::from(part) << shift;
    let whole = (u128::from(value) << shift) + (part >> 64) + (part >> 63 & 1);
    match u64::try_from(whole) {
        Ok(v) if rest.is_empty() => Ok(v),
        _ => range(rest),
    }
}

/// `on`, `yes`, `true`, `y` and `off`, `no`, `false`, `n`.
pub fn yes(text: &str) -> Option<bool> {
    match text {
        "on" | "yes" | "true" | "y" => Some(true),
        "off" | "no" | "false" | "n" => Some(false),
        _ => None,
    }
}

/// `Parameter 'NAME' expects a number`...
pub fn number(name: &str, text: &str) -> Result<u64> {
    whole(text).map_err(|w| match w {
        Wrong::Range => Error::invalid(format!("Value '{text}' is too large for parameter '{name}'")),
        Wrong::Text => Error::invalid(format!("Parameter '{name}' expects a number")),
    })
}

/// `Parameter 'NAME' expects a non-negative number below 2^64`... with the suffixes in the hint.
pub fn size(name: &str, text: &str) -> Result<u64> {
    bytes(text).map_err(|w| match w {
        Wrong::Range => Error::invalid(format!("Value '{text}' is out of range for parameter '{name}'")),
        Wrong::Text => Error::invalid(format!("Parameter '{name}' expects a non-negative number below 2^64"))
            .hint("Optional suffix k, M, G, T, P or E means kilo-, mega-, giga-, tera-, peta-\nand exabytes, respectively.\n"),
    })
}

/// `Parameter 'NAME' expects 'on' or 'off'`.
pub fn switch(name: &str, text: &str) -> Result<bool> {
    yes(text).ok_or_else(|| Error::invalid(format!("Parameter '{name}' expects 'on' or 'off'")))
}

#[cfg(test)]
mod tests {
    use super::{Wrong::*, *};

    #[test]
    fn sizes() {
        let good = [
            ("0", 0), ("010", 10), ("1.", 1), ("1.k", 1024), (".5k", 512), ("1.5K", 1536), ("0.1k", 102), (" 1", 1), ("+1", 1), ("1b", 1), ("0x1b", 27), ("0x10", 16),
            ("1e", 1 << 60), ("1.0", 1), ("15.5E", 17870283321406128128), ("18446744073709551615", u64::MAX), ("0.00000000000000000000000000000000000001k", 0),
        ];
        for (t, n) in good {
            assert_eq!(bytes(t), Ok(n), "{t}");
        }
        for t in ["", "k", "1e3", "0x1k", "1.5", "1.5b", "1 ", "1kk", "nan", "inf", ".", ".k", "1..k", "0x", "0x1.8", "0b1", "-1x", "- 1", "é", "1é", "99999999999999999999k", "-.5k"] {
            assert_eq!(bytes(t), Err(Text), "{t}");
        }
        for t in ["-1", "-0", "16E", "99999999999999999999", "-.5", "18446744073709551615.99999999999999999999999", "0x10000000000000000"] {
            assert_eq!(bytes(t), Err(Range), "{t}");
        }
    }

    #[test]
    fn numbers() {
        for (t, n) in [("0x10", 16), ("010", 8), (" 16", 16), ("+16", 16), ("-1", u64::MAX), ("0", 0), ("-18446744073709551615", 1), ("0b101", 5)] {
            assert_eq!(whole(t), Ok(n), "{t}");
        }
        for t in ["", "1k", "08", "0x", "0xg", "16 ", "+-1", "é", "1.5", "99999999999999999999x"] {
            assert_eq!(whole(t), Err(Text), "{t}");
        }
        assert_eq!(whole("18446744073709551616"), Err(Range));
        assert_eq!(signed("-9223372036854775808"), Ok(i64::MIN));
        assert_eq!(signed("9223372036854775808"), Err(Range));
    }
}
