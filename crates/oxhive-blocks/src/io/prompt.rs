// Own
//! Commands typed one in each line.
//!
//! LATER(terminal): history, and the tab key for the names of the commands. Until then a terminal gives the editing that the system has.

use super::session::Session;
use std::io::Read;

/// The longest piece of a line that is one command. What is left of it is the next.
const LONGEST: usize = 1023;

struct Lines<R> {
    from: R,
    buffer: Vec<u8>,
    ended: bool,
}

impl<R: Read> Lines<R> {
    fn ready(&self) -> Option<usize> {
        let piece = &self.buffer[..self.buffer.len().min(LONGEST)];
        match piece.iter().position(|&b| b == b'\n') {
            Some(at) => Some(at + 1),
            None if piece.len() == LONGEST => Some(LONGEST),
            None if self.ended && !piece.is_empty() => Some(piece.len()),
            None => None,
        }
    }

    /// The next line without its end, or None if there are no more. `wait` returns when there may be something to read.
    fn next(&mut self, mut wait: impl FnMut()) -> Option<String> {
        loop {
            if let Some(len) = self.ready() {
                let line: Vec<u8> = self.buffer.drain(..len).collect();
                // As a text of C, it ends at the first zero.
                let end = line.iter().position(|&b| b == 0 || b == b'\n').unwrap_or(len);
                return Some(String::from_utf8_lossy(&line[..end]).into_owned());
            }
            if self.ended {
                return None;
            }
            wait();
            let mut more = [0; 8192];
            match self.from.read(&mut more) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Ok(0) | Err(_) => self.ended = true,
                Ok(n) => self.buffer.extend_from_slice(&more[..n]),
            }
        }
    }
}

/// Until the end of the input or `quit`. `came` says whether there is something to read, after waiting for it a little.
pub fn attend(session: &mut Session, from: impl Read, terminal: bool, came: impl Fn() -> bool) {
    use std::io::Write;
    let mut lines = Lines { from, buffer: vec![], ended: false };
    while !session.over {
        let _ = write!(session.say.out, "{}> ", session.say.program().to_owned());
        session.say.out.let_out();
        let line = lines.next(|| {
            while session.busy() && !came() {
                session.attend();
            }
        });
        session.attend();
        let Some(line) = line else {
            if terminal {
                session.say.line("");
            }
            return;
        };
        session.line(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        let long = [b"\nab\0c\n".to_vec(), vec![b'x'; 1025], b"\nend".to_vec()].concat();
        let mut lines = Lines { from: &long[..], buffer: vec![], ended: false };
        let all: Vec<String> = std::iter::from_fn(|| lines.next(|| {})).collect();
        assert_eq!(all, ["".to_string(), "ab".into(), "x".repeat(1023), "xx".into(), "end".into()]);
    }
}
