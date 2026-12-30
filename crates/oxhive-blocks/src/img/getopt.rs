// Own
//! Options as the C library of Linux reads them. Besides the option it knows which word an error is about, which is what this tool prints.

#[derive(Clone, Copy, Debug)]
pub struct Long {
    pub name: &'static str,
    pub value: bool,
    pub id: Id,
}

/// The letter of an option, or the name of one that has no letter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Id {
    Letter(char),
    Name(&'static str),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Got {
    Option(Id, String),
    /// The word that is told, and what the C library would say of it.
    Unknown(String, String),
    Missing(String, String),
}

pub struct Options {
    words: Vec<String>,
    letters: &'static str,
    longs: &'static [Long],
    /// The next word to look at.
    next: usize,
    /// Those that are no options and were passed over: they go after the options.
    aside: std::ops::Range<usize>,
    joined: String,
    /// Stops at the first word that is no option.
    strict: bool,
}

impl Options {
    /// `words[0]` is the name of the command.
    pub fn new(words: Vec<String>, letters: &'static str, longs: &'static [Long]) -> Self {
        Self { words, letters, longs, next: 1, aside: 1..1, joined: String::new(), strict: false }
    }

    pub fn strict(mut self) -> Self {
        self.strict = true;
        self
    }

    fn before(&self) -> String {
        self.words.get(self.next.wrapping_sub(1)).cloned().unwrap_or_default()
    }

    /// Puts what was passed over after the options that came later.
    fn settle(&mut self) {
        if self.aside.is_empty() {
            self.aside = self.next..self.next;
        } else if self.aside.end != self.next {
            let count = self.aside.len();
            self.words[self.aside.start..self.next].rotate_left(count);
            self.aside = self.next - count..self.next;
        }
    }

    fn end(&mut self) -> Option<Got> {
        if !self.aside.is_empty() {
            self.next = self.aside.start;
        }
        None
    }

    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<Got> {
        if self.joined.is_empty() {
            self.next = self.next.min(self.words.len());
            self.settle();
            let option = |w: &String| w.len() > 1 && w.starts_with('-');
            while !self.strict && self.words.get(self.next).is_some_and(|w| !option(w)) {
                self.next += 1;
            }
            self.aside.end = self.next;
            let Some(word) = self.words.get(self.next).cloned() else { return self.end() };
            if !option(&word) {
                return None;
            }
            self.next += 1;
            if word == "--" {
                self.settle();
                self.aside.end = self.words.len();
                return self.end();
            }
            if let Some(long) = word.strip_prefix("--") {
                return Some(self.long(long));
            }
            // It is still the current word while letters of it are left.
            self.next -= 1;
            self.joined = word[1..].to_string();
        }
        let letter = self.joined.remove(0);
        let last = self.joined.is_empty();
        if last {
            self.next += 1;
        }
        let known = self.letters.find(letter).filter(|_| letter != ':' && letter != ';');
        let Some(at) = known else { return Some(Got::Unknown(self.before(), format!("invalid option -- '{letter}'"))) };
        if !self.letters[at + letter.len_utf8()..].starts_with(':') {
            return Some(Got::Option(Id::Letter(letter), String::new()));
        }
        if !last {
            self.next += 1;
            return Some(Got::Option(Id::Letter(letter), std::mem::take(&mut self.joined)));
        }
        match self.value() {
            Some(value) => Some(Got::Option(Id::Letter(letter), value)),
            None => Some(Got::Missing(self.before(), format!("option requires an argument -- '{letter}'"))),
        }
    }

    fn value(&mut self) -> Option<String> {
        let value = self.words.get(self.next).cloned()?;
        self.next += 1;
        Some(value)
    }

    fn long(&mut self, text: &str) -> Got {
        let (name, stuck) = text.split_once('=').map_or((text, None), |(n, v)| (n, Some(v)));
        let like: Vec<&Long> = self.longs.iter().filter(|l| l.name.starts_with(name)).collect();
        let long = match (like.iter().find(|l| l.name == name), &like[..]) {
            (Some(exact), _) => *exact,
            (None, []) => return Got::Unknown(self.before(), format!("unrecognized option '--{text}'")),
            (None, [first, more @ ..]) if more.iter().all(|l| l.id == first.id) => first,
            _ => {
                let names: String = like.iter().map(|l| format!(" '--{}'", l.name)).collect();
                return Got::Unknown(self.before(), format!("option '--{text}' is ambiguous; possibilities:{names}"));
            }
        };
        match (long.value, stuck) {
            (false, None) => Got::Option(long.id, String::new()),
            (false, Some(_)) => Got::Unknown(self.before(), format!("option '--{}' doesn't allow an argument", long.name)),
            (true, Some(v)) => Got::Option(long.id, v.to_string()),
            (true, None) => match self.value() {
                Some(v) => Got::Option(long.id, v),
                None => Got::Missing(self.before(), format!("option '--{}' requires an argument", long.name)),
            },
        }
    }

    /// What is not an option, once [`Options::next`] has given all of them.
    pub fn others(mut self) -> Vec<String> {
        self.words.split_off(self.next.min(self.words.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONGS: &[Long] = &[
        Long { name: "format", value: true, id: Id::Letter('f') },
        Long { name: "force", value: false, id: Id::Name("force") },
    ];

    fn read(words: &[&str]) -> String {
        let mut options = Options::new(std::iter::once("cmd").chain(words.iter().copied()).map(String::from).collect(), "f:qp", LONGS);
        let mut said = String::new();
        while let Some(got) = options.next() {
            said += &match got {
                Got::Option(Id::Letter(c), v) => format!("{c}({v}) "),
                Got::Option(Id::Name(n), v) => format!("{n}({v}) "),
                Got::Unknown(w, _) => return said + "unknown " + &w,
                Got::Missing(w, _) => return said + "missing " + &w,
            };
        }
        said + &options.others().join("|")
    }

    #[test]
    fn as_the_c_library() {
        assert_eq!(read(&["a", "-qp", "b", "-f", "x", "-fy", "c", "-"]), "q() p() f(x) f(y) a|b|c|-");
        assert_eq!(read(&["a", "-q", "--", "-p", "b"]), "q() a|-p|b");
        assert_eq!(read(&["a", "--form=x", "--forc", "b"]), "f(x) force() a|b");
        assert_eq!(read(&["a", "-Z"]), "unknown -Z");
        assert_eq!(read(&["-Zq"]), "unknown cmd");
        assert_eq!(read(&["a", "-f"]), "missing -f");
        assert_eq!(read(&["--for"]), "unknown --for");
        assert_eq!(read(&["--format"]), "missing --format");
        assert_eq!(read(&["-é"]), "unknown -é");
        assert_eq!(read(&["--"]), "");
        assert_eq!(read(&[]), "");
    }
}
