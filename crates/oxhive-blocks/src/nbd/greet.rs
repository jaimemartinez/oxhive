// Spec: docs/engine-specs/NBD.md
//! What a server says to a client until they agree on an export. Nothing here holds more of what comes than a name.

use super::export::Export;
use super::proto::{self, MAX_DATA, MAX_TEXT, Mode, can, info, opt, rep};
use super::stream::{Input, Secure, Socket, Stream};
use std::io::{self, IoSlice};
use std::sync::Arc;
use std::time::Duration;

/// What the server has for whoever comes.
pub trait House: Send + Sync {
    fn find(&self, name: &str) -> Option<Arc<Export>>;
    fn list(&self) -> Vec<Arc<Export>>;
    fn tls(&self) -> Option<&dyn Secure>;
    /// Many connections for each export are allowed.
    fn multi(&self) -> bool;
    /// Waits for a place to be served. False: there will be none.
    fn enter(&self) -> bool;
}

/// Why a connection ended before it was served.
#[derive(Debug)]
pub enum Refused {
    /// It said goodbye, or never said anything.
    Quiet,
    Because(String),
}

pub struct Agreed {
    pub stream: Arc<dyn Stream>,
    pub input: Input,
    pub export: Arc<Export>,
    pub mode: Mode,
    /// Contexts for the status of blocks, in the order of their numbers.
    pub contexts: Vec<u32>,
}

type Step<T> = Result<T, Refused>;

fn because<T>(why: impl Into<String>) -> Step<T> {
    Err(Refused::Because(why.into()))
}

/// `Failed to read what: why`.
fn lost(way: &str, what: &str, e: io::Error) -> Refused {
    let why = match e.kind() {
        io::ErrorKind::UnexpectedEof => "Unexpected end-of-file before all data were read".to_string(),
        // Time is up: the connection is just closed.
        io::ErrorKind::TimedOut => return Refused::Quiet,
        _ => crate::Error::from(e).to_string(),
    };
    Refused::Because(format!("Failed to {way} {what}: {why}"))
}

struct Talk<'a> {
    house: &'a dyn House,
    socket: Arc<Socket>,
    stream: Arc<dyn Stream>,
    input: Input,
    /// Answers that go together when the option has been attended.
    out: Vec<u8>,
    secure: bool,
    fixed: bool,
    zeroes: bool,
    mode: Mode,
    contexts: Option<(Arc<Export>, Vec<u32>)>,
    option: u32,
    /// Of the option, what has not been read.
    left: u32,
}

/// What an option had wrong inside, and the connection goes on.
struct Wrong(String);

enum Trouble {
    Wrong(Wrong),
    Refused(Refused),
}

impl From<Refused> for Trouble {
    fn from(r: Refused) -> Self {
        Self::Refused(r)
    }
}

type Try<T> = Result<T, Trouble>;

/// Agrees on an export with whoever is at the other end, in no more than `time`.
pub fn greet(socket: Arc<Socket>, house: &dyn House, time: Option<Duration>) -> Step<Agreed> {
    let mut t = Talk {
        house,
        stream: socket.clone(),
        socket,
        input: Input::default(),
        out: Vec::new(),
        secure: false,
        fixed: false,
        zeroes: true,
        mode: Mode::Simple,
        contexts: None,
        option: 0,
        left: 0,
    };
    t.out.extend(proto::GREETING.to_be_bytes());
    t.out.extend(proto::OPTION.to_be_bytes());
    t.out.extend(((proto::FIXED | proto::NO_ZEROES) as u16).to_be_bytes());
    // Somebody who only looks whether the port is open is not worth a message.
    t.socket.limit(time).and_then(|()| t.stream.send(&mut [IoSlice::new(&t.out)])).map_err(|_| Refused::Quiet)?;
    t.out.clear();
    let flags = match t.input.next(&*t.stream, 4) {
        Ok(Some(b)) => proto::u32_at(b, 0),
        _ => return Err(Refused::Quiet),
    };
    if flags & !(proto::FIXED | proto::NO_ZEROES) != 0 {
        return because(format!("Unknown client flags 0x{flags:x} received"));
    }
    t.fixed = flags & proto::FIXED != 0;
    t.zeroes = flags & proto::NO_ZEROES == 0;
    loop {
        let header = t.input.need(&*t.stream, 16).map_err(|e| lost("read", "opts magic", e))?;
        if proto::u64_at(header, 0) != proto::OPTION {
            return because("Bad magic received");
        }
        (t.option, t.left) = (proto::u32_at(header, 8), proto::u32_at(header, 12));
        if t.left > MAX_DATA {
            return because(format!("len ({}) is larger than max len ({MAX_DATA})", t.left));
        }
        if let Some((export, contexts)) = t.attend()? {
            t.send()?;
            return Ok(Agreed { stream: t.stream, input: t.input, export, mode: t.mode, contexts });
        }
        t.send()?;
    }
}

impl Talk<'_> {
    fn send(&mut self) -> Step<()> {
        if !self.out.is_empty() {
            self.stream.send(&mut [IoSlice::new(&self.out)]).map_err(|e| lost("send", "option reply", e))?;
            self.out.clear();
        }
        Ok(())
    }

    fn reply(&mut self, kind: u32, parts: &[&[u8]]) {
        let len: usize = parts.iter().map(|p| p.len()).sum();
        self.out.extend(proto::OPTION_REPLY.to_be_bytes());
        self.out.extend(self.option.to_be_bytes());
        self.out.extend(kind.to_be_bytes());
        self.out.extend((len as u32).to_be_bytes());
        parts.iter().for_each(|p| self.out.extend(*p));
    }

    /// The rest of the option is thrown away first.
    fn refuse(&mut self, kind: u32, why: &str) -> Step<()> {
        self.skip()?;
        self.reply(kind, &[why.as_bytes()]);
        Ok(())
    }

    fn skip(&mut self) -> Step<()> {
        let left = std::mem::take(&mut self.left);
        self.input.skip(&*self.stream, left as u64).map_err(|e| lost("read", "option data", e))
    }

    fn take(&mut self, n: usize) -> Try<&[u8]> {
        if n > self.left as usize {
            return Err(Trouble::Wrong(Wrong(format!("Inconsistent lengths in option {}", opt::name(self.option)))));
        }
        self.left -= n as u32;
        self.input.need(&*self.stream, n).map_err(|e| lost("read", "option data", e).into())
    }

    fn number(&mut self) -> Try<u32> {
        self.take(4).map(|b| proto::u32_at(b, 0))
    }

    /// A name of `len` bytes that must be a good one.
    fn text(&mut self, len: u32) -> Try<String> {
        if len as usize > MAX_TEXT {
            return Err(Trouble::Wrong(Wrong(format!("Invalid name length: {len}"))));
        }
        let b = self.take(len as usize)?;
        if b.contains(&0) {
            return Err(Trouble::Wrong(Wrong(format!("Unexpected embedded NUL in option {}", opt::name(self.option)))));
        }
        Ok(String::from_utf8_lossy(b).into_owned())
    }

    /// `Some` when the client has entered an export.
    fn attend(&mut self) -> Step<Option<(Arc<Export>, Vec<u32>)>> {
        let name = opt::name(self.option);
        if self.option == opt::ABORT && (self.fixed || self.secure) {
            self.skip()?;
            self.reply(rep::ACK, &[]);
            // It may have gone without waiting for it.
            let _ = self.send();
            return Err(Refused::Quiet);
        }
        if !self.fixed && self.option != opt::EXPORT_NAME {
            return because(format!("Unsupported option {} ({name})", self.option));
        }
        if self.house.tls().is_some() && !self.secure {
            return self.before_tls().map(|()| None);
        }
        match self.option {
            opt::EXPORT_NAME => return self.export_name().map(Some),
            opt::INFO | opt::GO => match self.enter() {
                Ok(entered) => return Ok(entered),
                Err(Trouble::Wrong(Wrong(why))) => self.refuse(rep::INVALID, &why)?,
                Err(Trouble::Refused(r)) => return Err(r),
            },
            opt::LIST_CONTEXTS | opt::SET_CONTEXTS => {
                if self.option == opt::SET_CONTEXTS {
                    self.contexts = None;
                }
                match self.choose_contexts() {
                    Ok(()) => {}
                    Err(Trouble::Wrong(Wrong(why))) => self.refuse(rep::INVALID, &why)?,
                    Err(Trouble::Refused(r)) => return Err(r),
                }
            }
            opt::LIST | opt::STARTTLS | opt::STRUCTURED | opt::EXTENDED if self.left != 0 => {
                self.refuse(rep::INVALID, &format!("option '{name}' has unexpected length"))?;
            }
            opt::LIST => self.list()?,
            opt::STARTTLS if self.secure => self.refuse(rep::INVALID, "TLS already enabled")?,
            opt::STARTTLS => self.refuse(rep::POLICY, "TLS not configured")?,
            opt::STRUCTURED => match self.mode {
                Mode::Simple => {
                    self.mode = Mode::Structured;
                    self.reply(rep::ACK, &[]);
                }
                Mode::Structured => self.refuse(rep::INVALID, "structured reply already negotiated")?,
                Mode::Extended => self.refuse(rep::EXT_HEADER_REQD, "extended headers already negotiated")?,
            },
            opt::EXTENDED => {
                if self.mode == Mode::Extended {
                    self.refuse(rep::INVALID, "extended headers already negotiated")?;
                } else {
                    self.mode = Mode::Extended;
                    self.reply(rep::ACK, &[]);
                }
            }
            n => self.refuse(rep::UNSUP, &format!("Unsupported option {n} ({name})"))?,
        }
        Ok(None)
    }

    fn before_tls(&mut self) -> Step<()> {
        match self.option {
            opt::EXPORT_NAME => because(format!("Option 0x{:x} not permitted before TLS", self.option)),
            opt::STARTTLS if self.left != 0 => because("option 'starttls' has unexpected length"),
            opt::STARTTLS => self.start_tls(),
            n => self.refuse(rep::TLS_REQD, &format!("Option 0x{n:x} not permitted before TLS")),
        }
    }

    fn start_tls(&mut self) -> Step<()> {
        // What came in the clear after the option could be from somebody in the middle, to be taken for something said inside.
        if !self.input.is_empty() {
            return because("data after starttls");
        }
        let Some(tls) = self.house.tls() else { return because("TLS not configured") };
        self.reply(rep::ACK, &[]);
        self.send()?;
        self.stream = tls.wrap(self.socket.clone()).map_err(Refused::Because)?;
        self.secure = true;
        (self.mode, self.contexts) = (Mode::Simple, None);
        Ok(())
    }

    fn list(&mut self) -> Step<()> {
        for e in self.house.list() {
            let (name, description) = (e.name().as_bytes(), e.description().as_bytes());
            self.reply(rep::SERVER, &[&(name.len() as u32).to_be_bytes(), name, description]);
            if self.out.len() > 256 << 10 {
                        self.send()?;
            }
        }
        self.reply(rep::ACK, &[]);
        Ok(())
    }

    fn flags(&self, export: &Export, contexts: bool) -> u16 {
        let mut f = export.flags(self.house.multi());
        if self.mode >= Mode::Structured {
            f |= can::DF;
        }
        if self.mode == Mode::Extended && contexts {
            f |= can::STATUS_PAYLOAD;
        }
        f
    }

    /// The contexts that were agreed, if they were for this export.
    fn contexts_for(&mut self, export: &Arc<Export>) -> Vec<u32> {
        self.contexts.take().filter(|(of, _)| Arc::ptr_eq(of, export)).map(|(_, c)| c).unwrap_or_default()
    }

    fn place(&mut self) -> Step<()> {
        // The time to negotiate does not run while it waits for others to leave.
        if self.house.enter() { self.socket.limit(None).map_err(|_| Refused::Quiet) } else { Err(Refused::Quiet) }
    }

    fn export_name(&mut self) -> Step<(Arc<Export>, Vec<u32>)> {
        if self.mode == Mode::Extended {
            return because("Extended headers already negotiated");
        }
        if self.left as usize > MAX_TEXT {
            return because("Bad length received");
        }
        let name = match self.text(self.left) {
            Ok(name) => name,
            Err(Trouble::Wrong(Wrong(why))) => return Err(Refused::Because(why)),
            Err(Trouble::Refused(r)) => return Err(r),
        };
        let Some(export) = self.house.find(&name) else { return because("export not found") };
        self.place()?;
        let contexts = self.contexts_for(&export);
        self.out.extend(export.size().to_be_bytes());
        self.out.extend(self.flags(&export, !contexts.is_empty()).to_be_bytes());
        if self.zeroes {
            self.out.extend([0; 124]);
        }
        Ok((export, contexts))
    }

    fn enter(&mut self) -> Try<Option<(Arc<Export>, Vec<u32>)>> {
        let len = self.number()?;
        let name = self.text(len)?;
        let count = proto::u16_at(self.take(2)?, 0);
        if self.left != count as u32 * 2 {
            return Err(Trouble::Wrong(Wrong(format!("Inconsistent lengths in option {}", opt::name(self.option)))));
        }
        let (mut asked_name, mut asked_sizes) = (false, false);
        for _ in 0..count {
            match proto::u16_at(self.take(2)?, 0) {
                info::NAME => asked_name = true,
                info::BLOCK_SIZE => asked_sizes = true,
                _ => {}
            }
        }
        let Some(export) = self.house.find(&name) else {
            self.unknown(&name)?;
            return Ok(None);
        };
        let go = self.option == opt::GO;
        if asked_name {
            self.reply(rep::INFO, &[&info::NAME.to_be_bytes(), name.as_bytes()]);
        }
        if !export.description().is_empty() {
            self.reply(rep::INFO, &[&info::DESCRIPTION.to_be_bytes(), export.description().as_bytes()]);
        }
        let [least, preferred, largest] = export.blocks();
        let least = if go && !asked_sizes { 1 } else { least };
        self.reply(rep::INFO, &[&info::BLOCK_SIZE.to_be_bytes(), &least.to_be_bytes(), &preferred.to_be_bytes(), &largest.to_be_bytes()]);
        let agreed = self.contexts.as_ref().is_some_and(|(of, c)| Arc::ptr_eq(of, &export) && !c.is_empty());
        let flags = self.flags(&export, agreed || !go);
        self.reply(rep::INFO, &[&info::EXPORT.to_be_bytes(), &export.size().to_be_bytes(), &flags.to_be_bytes()]);
        if !go && !asked_sizes && least > 1 {
            self.refuse(rep::BLOCK_SIZE_REQD, "request NBD_INFO_BLOCK_SIZE to use this export")?;
            return Ok(None);
        }
        if !go {
            self.reply(rep::ACK, &[]);
            return Ok(None);
        }
        self.place()?;
        self.reply(rep::ACK, &[]);
        let contexts = self.contexts_for(&export);
        Ok(Some((export, contexts)))
    }

    fn unknown(&mut self, name: &str) -> Step<()> {
        let mut end = name.len().min(80);
        let dots = if name.len() >= 80 { "..." } else { "" };
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        self.refuse(rep::UNKNOWN, &format!("export '{}{dots}' not present", &name[..end]))
    }

    fn choose_contexts(&mut self) -> Try<()> {
        let set = self.option == opt::SET_CONTEXTS;
        if set && self.mode == Mode::Simple {
            return Err(Trouble::Wrong(Wrong(format!("request option '{}' when structured reply is not negotiated", opt::name(self.option)))));
        }
        let len = self.number()?;
        let name = self.text(len)?;
        let Some(export) = self.house.find(&name) else { return Ok(self.unknown(&name)?) };
        let queries = self.number()?;
        let all: Vec<_> = export.contexts().collect();
        let mut chosen = vec![!set && queries == 0; all.len()];
        for _ in 0..queries {
            let len = self.number()?;
            if len as usize > MAX_TEXT {
                if len > self.left {
                    return Err(Trouble::Wrong(Wrong(format!("Inconsistent lengths in option {}", opt::name(self.option)))));
                }
                let rest = self.left - len;
                self.left = len;
                self.skip()?;
                self.left = rest;
                continue;
            }
            let query = self.take(len as usize)?;
            // In a list, a beginning that ends with a colon stands for all that begin so.
            let wide = !set && [&b"base:"[..], b"qemu:", proto::BITMAP.as_bytes()].contains(&query);
            for ((_, name), chosen) in all.iter().zip(&mut chosen) {
                *chosen |= name.as_bytes() == query || (wide && name.as_bytes().starts_with(query));
            }
        }
        if self.left != 0 {
            return Err(Trouble::Wrong(Wrong(format!("Inconsistent lengths in option {}", opt::name(self.option)))));
        }
        let mut agreed = Vec::new();
        for ((number, name), _) in all.iter().zip(chosen).filter(|(_, c)| *c) {
            self.reply(rep::CONTEXT, &[&(if set { *number } else { 0 }).to_be_bytes(), name.as_bytes()]);
            agreed.push(*number);
        }
        self.reply(rep::ACK, &[]);
        if set {
            self.contexts = Some((export, agreed));
        }
        Ok(())
    }
}
