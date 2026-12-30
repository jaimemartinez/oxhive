// Own
//! What the program says, and when it comes out.
//!
//! Whoever joins standard output and standard error in one pipe sees the order in which each thing leaves the program, and tests compare it. So standard
//! output leaves as it does from a program in C: line by line in a terminal, and if not only when what is kept has no more room.

use std::io::Write;
use std::sync::{Arc, Mutex, MutexGuard};

pub struct Kept<W: Write> {
    to: W,
    /// Whoever ends the program in the middle of an order lets it out too.
    kept: Arc<Mutex<Vec<u8>>>,
    room: usize,
    lines: bool,
}

impl<W: Write> Kept<W> {
    /// `room`: the size of the blocks of where it goes. `lines`: it is a terminal.
    pub fn new(to: W, room: usize, lines: bool) -> Self {
        let room = room.clamp(1, 1 << 20);
        Self { to, kept: Arc::new(Mutex::new(Vec::with_capacity(room))), room, lines }
    }

    fn kept(&self) -> MutexGuard<'_, Vec<u8>> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes what is kept now, for the end of the program.
    pub fn rest(&self) -> Box<dyn Fn() -> Vec<u8> + Send> {
        let kept = self.kept.clone();
        Box::new(move || std::mem::take(&mut *kept.lock().unwrap_or_else(|e| e.into_inner())))
    }

    fn add(&mut self, bytes: &[u8]) {
        let n = bytes.len().min(self.room - self.kept().len());
        let (now, mut rest) = bytes.split_at(n);
        self.kept().extend_from_slice(now);
        // What fills it exactly stays until there is more.
        if !rest.is_empty() {
            self.let_out();
            let whole = rest.len() - rest.len() % self.room;
            self.send(&rest[..whole]);
            rest = &rest[whole..];
            self.kept().extend_from_slice(rest);
        }
    }

    /// Nobody can be told that standard output is broken, and the commands are done all the same.
    fn send(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() {
            let _ = self.to.write_all(bytes);
        }
    }

    pub fn let_out(&mut self) {
        let mut kept = std::mem::take(&mut *self.kept());
        self.send(&kept);
        kept.clear();
        *self.kept() = kept;
        let _ = self.to.flush();
    }
}

/// `flush` here is only what a macro asks for: what lets things out is [`Kept::let_out`].
impl<W: Write> Write for Kept<W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        match bytes.iter().rposition(|&b| b == b'\n') {
            Some(end) if self.lines => {
                self.add(&bytes[..=end]);
                self.let_out();
                self.add(&bytes[end + 1..]);
            }
            _ => self.add(bytes),
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The two outputs, and the name of the program before what is said of an error.
pub struct Say<'a> {
    pub out: Kept<Box<dyn Write + 'a>>,
    err: Box<dyn Write + 'a>,
    program: String,
}

impl<'a> Say<'a> {
    pub fn new(out: Kept<Box<dyn Write + 'a>>, err: Box<dyn Write + 'a>, program: &str) -> Self {
        let program = program.rsplit('/').next().unwrap_or(program).to_string();
        Self { out, err, program }
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    /// A line on standard output.
    pub fn line(&mut self, text: &str) {
        let _ = self.out.write_all(format!("{text}\n").as_bytes());
    }

    /// A line on standard error, at once and in one piece.
    pub fn plain(&mut self, text: &str) {
        let _ = self.err.write_all(format!("{text}\n").as_bytes());
    }

    /// The same, with the name of the program.
    pub fn error(&mut self, text: &str) {
        self.plain(&format!("{}: {text}", self.program));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Each write that reaches the system, by itself.
    struct Pieces<'a>(&'a RefCell<Vec<usize>>);
    impl Write for Pieces<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().push(bytes.len());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn pieces(room: usize, lines: bool, texts: &[&str]) -> Vec<usize> {
        let seen = RefCell::new(vec![]);
        let mut out = Kept::new(Pieces(&seen), room, lines);
        for text in texts {
            out.write_all(text.as_bytes()).unwrap();
        }
        drop(out);
        seen.into_inner()
    }

    #[test]
    fn it_comes_out_when_there_is_no_room_and_not_before() {
        assert_eq!(pieces(8, false, &["1234", "567\n"]), []);
        assert_eq!(pieces(8, false, &["1234", "567\n", "9"]), [8]);
        assert_eq!(pieces(8, false, &["1234", "56789"]), [8]);
        assert_eq!(pieces(8, false, &["123", "4567812345678123456781"]), [8, 16]);
    }

    #[test]
    fn a_terminal_sees_each_line() {
        assert_eq!(pieces(100, true, &["1\n2", "3\n", "4"]), [2, 3]);
    }

    #[test]
    fn the_name_is_the_last_part_of_the_path() {
        let mut err = vec![];
        Say::new(Kept::new(Box::new(std::io::sink()), 1, false), Box::new(&mut err), "/a/b/qemu-io").error("no");
        assert_eq!(err, b"qemu-io: no\n");
    }
}
