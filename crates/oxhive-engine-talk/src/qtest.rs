// Spec: docs/engine-specs/qtest.md
//! The protocol with which the tests of QEMU take the place of the processors of a machine.
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oxhive_engine_base::{Door, Lines, Machine, Ns, Order, Sink, Slot, Space};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex};

/// The longest request, and the most that one reads or writes.
const MOST: u64 = 64 << 20;
/// The most that is filled with one value.
const MOST_FILLED: u64 = 1 << 36;

/// What the protocol asks of the rest of the program.
pub trait Around: Send {
    /// The order of the bytes of the processors.
    fn order(&self) -> Order;
    /// The device that has this path in the tree of QMP, or this last part of it.
    fn device(&self, path: &str) -> Option<Arc<Slot>>;
    /// Whether the program has this part.
    fn has(&self, _prefix: &str, _name: &str) -> bool {
        false
    }
    /// The orders of only some machines. `None` if it is not one of them.
    fn other(&mut self, _words: &[&str]) -> Option<String> {
        None
    }
}

pub struct Qtest<A> {
    machine: Arc<Machine>,
    door: Door,
    around: A,
    /// The device whose lines are told.
    watched: Option<Arc<Slot>>,
    moved: Arc<Moved>,
}

/// The lines that moved since the last answer.
#[derive(Default)]
struct Moved(Mutex<String>);

impl Moved {
    fn text(&self) -> std::sync::MutexGuard<'_, String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}
impl Sink for Moved {
    fn line(&self, line: u16, high: bool) {
        *self.text() += &format!("IRQ {} {line}\n", if high { "raise" } else { "lower" });
    }
}

/// `Err` is something that is wrong in the request itself.
type Done = Result<String, String>;

impl<A: Around> Qtest<A> {
    pub fn new(machine: &Arc<Machine>, around: A) -> Self {
        Qtest { door: machine.door(), machine: machine.clone(), around, watched: None, moved: Arc::default() }
    }

    /// Serves whoever is at the other end until it closes. In `log` stays each request and each answer.
    pub fn serve(&mut self, from: impl Read, mut to: impl Write, mut log: Option<&mut dyn Write>) -> io::Result<()> {
        let mut from = BufReader::new(from);
        let mut line = Vec::new();
        loop {
            line.clear();
            if (&mut from).take(MOST * 2 + 256).read_until(b'\n', &mut line)? == 0 {
                return Ok(());
            }
            if line.pop() != Some(b'\n') {
                // It closed in the middle of one, or one has no end.
                return Ok(());
            }
            let answer = match std::str::from_utf8(&line) {
                Ok(text) => self.answer(text),
                Err(_) => "ERR that is not text\n".into(),
            };
            if let Some(log) = &mut log {
                log.write_all(&line)?;
                log.write_all(b"\n")?;
                log.write_all(answer.as_bytes())?;
            }
            to.write_all(answer.as_bytes())?;
            to.flush()?;
        }
    }

    /// The answer to one request with its end of line, and before it the lines that moved.
    pub fn answer(&mut self, request: &str) -> String {
        let words: Vec<&str> = request.split(' ').collect();
        let answer = self.does(&words).unwrap_or_else(|e| format!("ERR {e}"));
        let mut out = std::mem::take(&mut *self.moved.text());
        out += &answer;
        out.push('\n');
        out
    }

    fn does(&mut self, words: &[&str]) -> Done {
        let ok = || Ok("OK".to_string());
        let name = words[0];
        let n = |at: usize| number(words, at);
        let width = |name: &str| match name.as_bytes().last() {
            Some(b'b') => 1,
            Some(b'w') => 2,
            Some(b'l') => 4,
            _ => 8,
        };
        match name {
            "outb" | "outw" | "outl" => {
                let (at, value) = (port(n(1)?)?, n(2)?);
                self.put(Space::PORTS, at, value, width(name));
                ok()
            }
            "inb" | "inw" | "inl" => {
                let value = self.get(Space::PORTS, port(n(1)?)?, width(name));
                Ok(format!("OK 0x{value:04x}"))
            }
            "writeb" | "writew" | "writel" | "writeq" => {
                self.put(Space::MEMORY, n(1)?, n(2)?, width(name));
                ok()
            }
            "readb" | "readw" | "readl" | "readq" => {
                let value = self.get(Space::MEMORY, n(1)?, width(name));
                Ok(format!("OK 0x{value:016x}"))
            }
            "read" => {
                let bytes = self.bytes(n(1)?, n(2)?)?;
                let mut out = String::with_capacity(5 + bytes.len() * 2);
                out += "OK 0x";
                for b in bytes {
                    for half in [b >> 4, b & 15] {
                        out.push(char::from(b"0123456789abcdef"[usize::from(half)]));
                    }
                }
                Ok(out)
            }
            "write" => {
                let (at, len) = (n(1)?, some(n(2)?)?);
                let digits = words.get(3).and_then(|d| d.strip_prefix("0x")).filter(|d| !d.is_empty()).ok_or("invalid argument size")?;
                let mut bytes = vec![0; len];
                for (b, two) in bytes.iter_mut().zip(digits.as_bytes().chunks(2)) {
                    let [Some(high), Some(low)] = [two.first(), two.get(1)].map(|d| char::from(*d.unwrap_or(&b'x')).to_digit(16)) else {
                        return Err("the bytes are not pairs of digits in sixteen".into());
                    };
                    *b = (high << 4 | low) as u8;
                }
                self.door.write(Space::MEMORY, at, &bytes);
                ok()
            }
            "b64read" => Ok(format!("OK {}", STANDARD.encode(self.bytes(n(1)?, n(2)?)?))),
            "b64write" => {
                let (at, len) = (n(1)?, some(n(2)?)?);
                let bytes = STANDARD.decode(words.get(3).ok_or("DATA is missing")?).map_err(|e| format!("DATA is not base 64: {e}"))?;
                self.door.write(Space::MEMORY, at, &bytes[..len.min(bytes.len())]);
                ok()
            }
            "memset" => {
                let (mut at, mut left, value) = (n(1)?, n(2)?, n(3)? as u8);
                if left > MOST_FILLED {
                    return Err(format!("{left} bytes are too many"));
                }
                let piece = vec![value; left.min(1 << 20) as usize];
                while left > 0 {
                    let now = left.min(piece.len() as u64);
                    self.door.write(Space::MEMORY, at, &piece[..now as usize]);
                    left -= now;
                    at = match at.checked_add(now) {
                        Some(next) => next,
                        None => break,
                    };
                }
                ok()
            }
            "endianness" => Ok(format!("OK {}", if self.around.order() == Order::Big { "big" } else { "little" })),
            // A clock that moves by itself is moved by nobody, and then these are not known.
            "clock_step" if self.machine.clock.is_held() => {
                let now = self.machine.clock.now();
                let to = match words.get(1) {
                    Some(_) => now.after(n(1)?),
                    None => match self.machine.next_due() {
                        Some(at) => at,
                        None => return Ok("FAIL cannot advance clock to the next deadline because there is no pending deadline".into()),
                    },
                };
                self.step(to)?;
                let then = self.machine.clock.now();
                Ok(if then == now { "FAIL could not advance time".into() } else { format!("OK {}", then.0) })
            }
            "clock_set" if self.machine.clock.is_held() => {
                let good = self.step(Ns(n(1)?))?;
                Ok(format!("{} {}", if good { "OK" } else { "FAIL" }, self.machine.clock.now().0))
            }
            "irq_intercept_in" | "irq_intercept_out" => self.watch(name == "irq_intercept_out", words.get(1).ok_or("PATH is missing")?, words.get(2).copied()),
            "set_irq_in" => {
                let [_, path, group, ..] = words else { return Err("PATH, NAME, NUMBER and LEVEL are needed".into()) };
                let (line, high) = (n(3)?, n(4)? != 0);
                let Some(slot) = self.around.device(path) else { return Ok("FAIL Unknown device".into()) };
                let found = slot.shape().lines_in.iter().find(|l| l.name == *group && line < u64::from(l.count)).map(|l| l.first + line as u16);
                let Some(line) = found else { return Err(format!("{path} has no line {line} of {group}")) };
                self.machine.set_line(&slot, line, high);
                ok()
            }
            "module_load" => {
                let [_, prefix, name, ..] = words else { return Err("PREFIX and NAME are needed".into()) };
                Ok(if self.around.has(prefix, name) { "OK" } else { "FAIL" }.into())
            }
            _ => Ok(self.around.other(words).unwrap_or_else(|| format!("FAIL Unknown command '{name}'"))),
        }
    }

    fn step(&self, to: Ns) -> Result<bool, String> {
        self.machine.step(to).map_err(|e| e.to_string())
    }

    fn watch(&mut self, out: bool, path: &str, group: Option<&str>) -> Done {
        let Some(slot) = self.around.device(path) else { return Ok("FAIL Unknown device".into()) };
        if let Some(already) = &self.watched {
            return Ok(if Arc::ptr_eq(already, &slot) { "OK" } else { "FAIL IRQ intercept already enabled" }.into());
        }
        if !out && group.is_some() {
            return Ok("FAIL Interception of named in-GPIOs not yet supported".into());
        }
        let shape = slot.shape();
        let lines = if out { &shape.lines_out } else { &shape.lines_in };
        let all = |lines: &[Lines]| {
            let first = lines.iter().map(|l| l.first).min()?;
            let end = lines.iter().map(|l| l.first.saturating_add(l.count)).max()?;
            Some((first, end - first))
        };
        let found = match group {
            Some(g) => lines.iter().find(|l| l.name == g).map(|l| (l.first, l.count)),
            // Those without a name if there are some, and if not all.
            None => lines.iter().find(|l| l.name.starts_with("unnamed-gpio")).map(|l| (l.first, l.count)).or_else(|| all(lines)),
        };
        let Some((first, count)) = found.filter(|(_, count)| *count > 0) else { return Ok("FAIL No intercepts installed".into()) };
        if out {
            self.machine.watch_out(&slot, first, count, self.moved.clone());
        } else {
            self.machine.watch_in(&slot, first, count, self.moved.clone());
        }
        self.watched = Some(slot);
        Ok("OK".into())
    }

    fn put(&mut self, space: Space, at: u64, value: u64, width: usize) {
        let mut bytes = [0; 8];
        self.around.order().bytes(value, &mut bytes[..width]);
        self.door.write(space, at, &bytes[..width]);
    }
    fn get(&mut self, space: Space, at: u64, width: usize) -> u64 {
        let mut bytes = [0; 8];
        self.door.read(space, at, &mut bytes[..width]);
        self.around.order().number(&bytes[..width])
    }
    fn bytes(&mut self, at: u64, len: u64) -> Result<Vec<u8>, String> {
        let mut out = vec![0; some(len)?];
        self.door.read(Space::MEMORY, at, &mut out);
        Ok(out)
    }
}

fn some(len: u64) -> Result<usize, String> {
    if len == 0 || len > MOST { Err("invalid argument size".into()) } else { Ok(len as usize) }
}
fn port(at: u64) -> Result<u64, String> {
    if at > 0xffff { Err(format!("there is no port {at:#x}")) } else { Ok(at) }
}
/// As in C: in sixteen, in eight or in ten. One below zero goes round.
fn number(words: &[&str], at: usize) -> Result<u64, String> {
    let word = words.get(at).ok_or_else(|| format!("{} needs more words", words[0]))?;
    let (below, digits) = match word.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, *word),
    };
    let (base, digits) = match digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
        Some(hex) => (16, hex),
        None if digits.len() > 1 && digits.starts_with('0') => (8, &digits[1..]),
        None => (10, digits),
    };
    // The library would take a sign here.
    let n = if digits.starts_with(['+', '-']) { None } else { u64::from_str_radix(digits, base).ok() };
    n.map(|n| if below { n.wrapping_neg() } else { n }).ok_or_else(|| format!("{word:?} is not a number"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::{Memory, Options, Part, Reset, Setup};

    struct Pc(Arc<Machine>);
    impl Around for Pc {
        fn order(&self) -> Order {
            Order::Little
        }
        fn device(&self, path: &str) -> Option<Arc<Slot>> {
            self.0.slot(path)
        }
    }

    fn pc() -> Qtest<Pc> {
        let memory = Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
        let kind = oxhive_engine_chips::KINDS.iter().find(|k| k.name == "serial").unwrap();
        for (name, at) in [("com1", 0x3f8), ("com2", 0x2f8)] {
            let s = machine.add(name, kind.make(&Options::default()).unwrap()).unwrap();
            machine.place(&s, 0, Some((Space::PORTS, at)));
        }
        machine.reset_all(Reset::On);
        Qtest::new(&machine, Pc(machine.clone()))
    }

    fn all(q: &mut Qtest<Pc>, talk: &[(&str, &str)]) {
        for (request, answer) in talk {
            assert_eq!(q.answer(request), format!("{answer}\n"), "{request}");
        }
    }

    /// What the page says, word by word.
    #[test]
    fn each_request_and_the_form_of_its_answer() {
        all(
            &mut pc(),
            &[
                ("endianness", "OK little"),
                ("writeq 0x1000 0x1122334455667788", "OK"),
                ("readb 0x1000", "OK 0x0000000000000088"),
                ("readw 4096", "OK 0x0000000000007788"),
                ("readl 010000", "OK 0x0000000055667788"),
                ("read 0x1000 4", "OK 0x88776655"),
                ("write 0x1000 4 0xaB", "OK"),
                ("read 0x1000 4", "OK 0xab000000"),
                ("write 0x1000 1 0x", "ERR invalid argument size"),
                ("b64write 0x1000 3 AQID", "OK"),
                ("b64read 0x1000 3", "OK AQID"),
                ("memset 0x1000 2 0xff", "OK"),
                ("memset 0x1000 0 0x0", "OK"),
                ("read 0x1000 3", "OK 0xffff03"),
                ("inb 0x80", "OK 0x00ff"),
                ("inl 0x9999", "OK 0xffffffff"),
                ("readl 0x40000000", "OK 0x0000000000000000"),
                ("no such", "FAIL Unknown command 'no'"),
                ("module_load a b", "FAIL"),
            ],
        );
    }

    #[test]
    fn the_clock() {
        all(
            &mut pc(),
            &[
                ("clock_step", "FAIL cannot advance clock to the next deadline because there is no pending deadline"),
                ("clock_step 1000", "OK 1000"),
                ("clock_set 5000", "OK 5000"),
                ("clock_set 4000", "FAIL 5000"),
                ("clock_step 0", "FAIL could not advance time"),
                // A letter to itself, with FIFOs and a level of 14: the guest is told four letters later.
                ("outb 0x3fb 3", "OK"),
                ("outb 0x3fa 0xc1", "OK"),
                ("outb 0x3fc 0x10", "OK"),
                ("outb 0x3f8 7", "OK"),
                ("clock_step", "OK 4171664"),
                ("clock_step", "FAIL cannot advance clock to the next deadline because there is no pending deadline"),
            ],
        );
    }

    #[test]
    fn the_lines_of_a_device() {
        all(
            &mut pc(),
            &[
                ("irq_intercept_out nobody", "FAIL Unknown device"),
                ("irq_intercept_in com1", "FAIL No intercepts installed"),
                ("irq_intercept_in com1 irq", "FAIL Interception of named in-GPIOs not yet supported"),
                ("irq_intercept_out com1", "OK"),
                ("irq_intercept_out com1", "OK"),
                ("irq_intercept_out com2", "FAIL IRQ intercept already enabled"),
                ("outb 0x3f9 2", "IRQ raise 0\nOK"),
                ("inb 0x3fa", "IRQ lower 0\nOK 0x0002"),
                ("outb 0x2f9 2", "OK"),
                ("set_irq_in com1 unnamed-gpio-in 0 1", "ERR com1 has no line 0 of unnamed-gpio-in"),
            ],
        );
    }

    #[test]
    fn what_is_wrong_ends_nothing() {
        let mut q = pc();
        for bad in [
            "", " ", "outb", "outb 1", "outb 0x10000 1", "outb x 1", "inb 0x", "inb 08", "read 0 0", "read 0 0xffffffffffffffff", "write 0 1", "write 0 1 12", "write 0 1 0xg0", "write 0 1 0x1",
            "b64write 0 1 *", "b64write 0 1", "memset 0 0xffffffffffffffff 1", "clock_step x", "clock_step 0xffffffffffffffff", "irq_intercept_in", "set_irq_in", "set_irq_in com1", "module_load", "inb  1",
        ] {
            let got = q.answer(bad);
            assert!(got.starts_with("ERR ") || got.starts_with("FAIL "), "{bad:?}: {got}");
        }
        all(&mut q, &[("readq 0xffffffffffffffff", "OK 0x0000000000000000"), ("write 0xffffffffffffffff 2 0x0102", "OK"), ("memset 0xffffffffffffffff 5 1", "OK"), ("endianness", "OK little")]);
    }

    #[test]
    fn served_by_lines_until_it_closes() {
        let (mut out, mut log) = (Vec::new(), Vec::new());
        pc().serve(&b"endianness\ninb 0x3fd\n\xff\nendian"[..], &mut out, Some(&mut log)).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "OK little\nOK 0x0060\nERR that is not text\n");
        assert!(log.starts_with(b"endianness\nOK little\n"));
    }
}
