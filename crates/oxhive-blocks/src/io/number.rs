// Own
//! The numbers of the commands.

/// The largest size or place.
const MOST: u64 = i64::MAX as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrong {
    NotANumber,
    TooLarge,
}

impl Wrong {
    /// What is said of `text`, which is not a size.
    pub fn say(self, text: &str) -> String {
        match self {
            Self::NotANumber => format!("Parsing error: non-numeric argument, or extraneous/unrecognized suffix -- {text}"),
            Self::TooLarge => format!("Parsing error: argument too large -- {text}"),
        }
    }
}

/// What the C library skips before a number.
fn skip_blanks(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r'])
}

fn sign(text: &str) -> (bool, &str) {
    match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    }
}

/// The digits at the beginning in that base, and what follows them. None: there are none. Without number: it does not fit.
fn digits(text: &str, base: u32) -> Option<(Option<u64>, &str)> {
    let end = text.find(|c: char| !c.is_digit(base)).unwrap_or(text.len());
    let (number, rest) = text.split_at(end);
    (end > 0).then(|| (u64::from_str_radix(number, base).ok(), rest))
}

/// Bytes: decimal, perhaps with a fraction and a unit, or hexadecimal without them.
pub fn size(text: &str) -> Result<u64, Wrong> {
    let (negative, number) = sign(skip_blanks(text));
    let value = match number.strip_prefix("0x").or_else(|| number.strip_prefix("0X")) {
        Some(hex) => match digits(hex, 16) {
            Some((value, "")) => value,
            _ => return Err(Wrong::NotANumber),
        },
        None => decimal(number)?,
    };
    match value {
        Some(value) if !negative && value <= MOST => Ok(value),
        _ => Err(Wrong::TooLarge),
    }
}

fn decimal(text: &str) -> Result<Option<u64>, Wrong> {
    let (whole, rest) = digits(text, 10).unwrap_or((Some(0), text));
    let some = rest.len() < text.len();
    let (fraction, rest) = match rest.strip_prefix('.') {
        Some(rest) => {
            let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            if !some && end == 0 {
                return Err(Wrong::NotANumber);
            }
            rest.split_at(end)
        }
        None if !some => return Err(Wrong::NotANumber),
        None => ("", rest),
    };
    let bits = match rest.to_ascii_lowercase().as_str() {
        "" | "b" => 0,
        "k" => 10,
        "m" => 20,
        "g" => 30,
        "t" => 40,
        "p" => 50,
        "e" => 60,
        _ => return Err(Wrong::NotANumber),
    };
    if bits == 0 && fraction.contains(|c| c != '0') {
        return Err(Wrong::NotANumber);
    }
    // To the nearest byte, and as exact as a number of 64 bits with a point is: others round it in the same way.
    let part = (format!("0.{fraction}0").parse::<f64>().unwrap_or(0.0) * (1u64 << bits) as f64 + 0.5) as u128;
    Ok(whole.and_then(|w| u64::try_from((u128::from(w) << bits) + part).ok()))
}

/// A number as C writes them: `0x`, `0b`, octal with a zero before, or decimal. None if there is anything else, or if it is below zero.
pub fn plain(text: &str) -> Option<u64> {
    let (negative, number) = sign(skip_blanks(text));
    let lower = number.to_ascii_lowercase();
    let (number, base) = if let Some(hex) = lower.strip_prefix("0x") {
        (hex, 16)
    } else if let Some(binary) = lower.strip_prefix("0b") {
        (binary, 2)
    } else if lower.starts_with('0') {
        (lower.as_str(), 8)
    } else {
        (lower.as_str(), 10)
    };
    match digits(number, base) {
        Some((Some(value), "")) if value <= MOST && (value == 0 || !negative) => Some(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        for (text, value) in [
            ("0", 0),
            ("512", 512),
            ("08", 8),
            ("010", 10),
            ("+512", 512),
            ("\t512", 512),
            ("1b", 1),
            ("1K", 1024),
            ("1.5k", 1536),
            ("1.1k", 1126),
            ("1.9999k", 2048),
            ("7.9e", 9108079886394091136),
            ("1.k", 1024),
            (".5k", 512),
            ("1.", 1),
            ("0.0001k", 0),
            ("1.0000001k", 1024),
            ("0x200", 512),
            ("0X1b", 27),
            ("0x1e", 30),
            ("7e", 7 << 60),
            ("7.5e", 15 << 59),
            ("9223372036854775807", i64::MAX as u64),
        ] {
            assert_eq!(size(text), Ok(value), "{text}");
        }
    }

    #[test]
    fn what_is_no_size() {
        for text in ["", "k", ".", ".k", "-", "x", "0x", "0x1k", "0x1.8", "1.5", "1.5b", "1kk", "1kb", "1KiB", "1e3", "nan", "1,5k", "1_0", "512\t", "0b11", "é", "1é", "1.é"] {
            assert_eq!(size(text), Err(Wrong::NotANumber), "{text}");
        }
        for text in ["-1", "-0", "8e", "9e", "9223372036854775808", "18446744073709551616", "99999999999999999999999", "0xffffffffffffffffff", "99999999999999999999e"] {
            assert_eq!(size(text), Err(Wrong::TooLarge), "{text}");
        }
    }

    #[test]
    fn plain_numbers() {
        for (text, value) in [("0", Some(0)), ("-0", Some(0)), ("+5", Some(5)), ("0xAb", Some(171)), ("010", Some(8)), ("0b11", Some(3)), ("\t7", Some(7))] {
            assert_eq!(plain(text), value, "{text}");
        }
        for text in ["", "08", "-1", "1k", "x", "0x", "1.5", "7\t", "99999999999999999999", "0b", "0x+1", "--1"] {
            assert_eq!(plain(text), None, "{text}");
        }
    }
}
