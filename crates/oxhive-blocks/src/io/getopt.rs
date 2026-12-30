// Own
//! Options as the C library of Linux reads them, for the program and for its commands: joined, with their value stuck or apart, after the other
//! arguments too, and the long ones cut short.

/// A long option. It has the same meaning as the short one `letter`, which need not be in the list of the short ones.
#[derive(Clone, Copy, Debug)]
pub struct Long {
    pub name: &'static str,
    pub value: bool,
    pub letter: char,
}

pub struct Options<'a> {
    words: &'a [&'a str],
    /// Letters, each one with `:` after it if it has a value.
    letters: &'static str,
    longs: &'static [Long],
    /// What is left of a word of joined letters.
    joined: &'a str,
    others: Vec<&'a str>,
}

impl<'a> Options<'a> {
    pub fn new(words: &'a [&'a str], letters: &'static str, longs: &'static [Long]) -> Self {
        Self { words, letters, longs, joined: "", others: vec![] }
    }

    /// The next option with its value, or what is wrong with it, without the name of who complains.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<Result<(char, &'a str), String>> {
        while self.joined.is_empty() {
            let (&word, rest) = self.words.split_first()?;
            self.words = rest;
            match word.strip_prefix('-') {
                Some("-") => {
                    self.others.extend_from_slice(rest);
                    self.words = &[];
                    return None;
                }
                Some(long) if long.starts_with('-') && !self.longs.is_empty() => return Some(self.long(&long[1..])),
                Some(letters) if !letters.is_empty() => self.joined = letters,
                _ => self.others.push(word),
            }
        }
        let mut left = self.joined.chars();
        let letter = left.next()?;
        self.joined = left.as_str();
        let known = self.letters.find(letter).filter(|_| letter != ':');
        let Some(at) = known else { return Some(Err(format!("invalid option -- '{letter}'"))) };
        if !self.letters[at + letter.len_utf8()..].starts_with(':') {
            return Some(Ok((letter, "")));
        }
        let stuck = std::mem::take(&mut self.joined);
        if !stuck.is_empty() {
            return Some(Ok((letter, stuck)));
        }
        Some(self.value().map(|v| (letter, v)).ok_or_else(|| format!("option requires an argument -- '{letter}'")))
    }

    fn value(&mut self) -> Option<&'a str> {
        let (&value, rest) = self.words.split_first()?;
        self.words = rest;
        Some(value)
    }

    fn long(&mut self, text: &'a str) -> Result<(char, &'a str), String> {
        let (name, stuck) = text.split_once('=').map_or((text, None), |(n, v)| (n, Some(v)));
        let like: Vec<&Long> = self.longs.iter().filter(|l| l.name.starts_with(name)).collect();
        let option = match like.iter().find(|l| l.name == name) {
            Some(&exact) => exact,
            // Two names of the same thing are no doubt.
            None => match like[..] {
                [] => return Err(format!("unrecognized option '--{text}'")),
                [first, ref more @ ..] if more.iter().all(|l| l.letter == first.letter) => first,
                _ => {
                    let names: String = like.iter().map(|l| format!(" '--{}'", l.name)).collect();
                    return Err(format!("option '--{text}' is ambiguous; possibilities:{names}"));
                }
            },
        };
        match (option.value, stuck) {
            (false, None) => Ok((option.letter, "")),
            (false, Some(_)) => Err(format!("option '--{}' doesn't allow an argument", option.name)),
            (true, Some(v)) => Ok((option.letter, v)),
            (true, None) => self.value().map(|v| (option.letter, v)).ok_or_else(|| format!("option '--{}' requires an argument", option.name)),
        }
    }

    /// What is not an option, once [`Options::next`] has given all of them.
    pub fn others(self) -> Vec<&'a str> {
        self.others
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONGS: &[Long] = &[
        Long { name: "cmd", value: true, letter: 'c' },
        Long { name: "cache", value: true, letter: 't' },
        Long { name: "nocache", value: false, letter: 'n' },
        Long { name: "native-aio", value: false, letter: 'k' },
    ];

    /// Everything that was understood, in one text, up to the first complaint.
    fn read(words: &[&str], longs: &'static [Long]) -> String {
        let mut options = Options::new(words, "abP:", longs);
        let mut said = String::new();
        while let Some(o) = options.next() {
            match o {
                Ok((c, v)) => said += &format!("{c}({v}) "),
                Err(e) => return said + &e,
            }
        }
        said + &options.others().join("|")
    }

    #[test]
    fn short_ones() {
        assert_eq!(read(&["0", "-abP7", "4k", "-P", "-1", "-"], &[]), "a() b() P(7) P(-1) 0|4k|-");
        assert_eq!(read(&["-a", "--", "-b"], &[]), "a() -b");
        assert_eq!(read(&["-ax"], &[]), "a() invalid option -- 'x'");
        assert_eq!(read(&["-a:"], &[]), "a() invalid option -- ':'");
        assert_eq!(read(&["--foo"], &[]), "invalid option -- '-'");
        assert_eq!(read(&["-é"], &[]), "invalid option -- 'é'");
        assert_eq!(read(&["1", "-aP"], &[]), "a() option requires an argument -- 'P'");
    }

    #[test]
    fn long_ones() {
        assert_eq!(read(&["--cm", "x", "--cache=y", "z", "--no"], LONGS), "c(x) t(y) n() z");
        assert_eq!(read(&["--c", "x"], LONGS), "option '--c' is ambiguous; possibilities: '--cmd' '--cache'");
        assert_eq!(read(&["--foo=1"], LONGS), "unrecognized option '--foo=1'");
        assert_eq!(read(&["--noc=1"], LONGS), "option '--nocache' doesn't allow an argument");
        assert_eq!(read(&["--cmd"], LONGS), "option '--cmd' requires an argument");
        assert_eq!(read(&["--cmd="], LONGS), "c() ");
    }
}
