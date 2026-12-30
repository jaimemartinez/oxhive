// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! The tool for images: the same orders, words and answers as `qemu-img`.
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"),
//! to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense,
//! and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
//! DEALINGS IN THE SOFTWARE.

mod amend;
mod bench;
mod bitmap;
mod chain;
mod check;
mod commit;
mod compare;
mod convert;
mod create;
mod dd;
mod disk;
mod getopt;
mod help;
pub mod info;
mod map;
mod measure;
mod progress;
mod rebase;
mod resize;
mod snapshot;
mod sparse;

pub use create::new;

use crate::Error;
use crate::options::number::{self, Wrong};
use getopt::{Got, Id, Long, Options};
use std::ffi::OsString;
use std::fmt::Display;
use std::io::Write;

/// The code with which the program ends, once what was wrong has been told.
type Run<T = ()> = Result<T, i32>;

/// Where an order writes.
pub struct Tool<'a> {
    /// The name with which the program was called.
    name: String,
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
    /// Something could not be written to the output.
    lost: bool,
    /// Those of `--object`.
    objects: crate::crypto::secret::Held,
}

impl Tool<'_> {
    fn say(&mut self, what: impl Display) {
        self.lost |= write!(self.out, "{what}").is_err();
    }

    fn flush(&mut self) {
        self.lost |= self.out.flush().is_err();
    }

    fn error(&mut self, what: impl Display) {
        // There is nobody left to tell that this one could not be written.
        let _ = writeln!(self.err, "{}: {what}", self.name);
    }

    fn warn(&mut self, what: impl Display) {
        self.error(format_args!("warning: {what}"));
    }

    /// An error with its hint, and something before it.
    fn fault(&mut self, before: impl Display, e: &Error) {
        if let Some(cause) = &e.cause {
            self.error(cause);
        }
        self.error(format_args!("{before}{e}"));
        let _ = self.err.write_all(e.hint.as_bytes());
    }

    fn told<T>(&mut self, done: crate::Result<T>) -> Run<T> {
        done.map_err(|e| {
            self.fault("", &e);
            1
        })
    }

    /// The order itself is badly written.
    fn usage<T>(&mut self, what: impl Display) -> Run<T> {
        self.error(what);
        let _ = writeln!(self.err, "Try '{} --help' for more information", self.name);
        Err(1)
    }

    /// A size, with the words for one that is not.
    fn bytes(&mut self, what: &str, text: &str, from: u64, to: u64) -> Run<u64> {
        match number::bytes(text) {
            Err(Wrong::Text) => {
                self.error(format_args!("Invalid {what} specified. You may use k, M, G, T, P or E suffixes for"));
                self.error("kilobytes, megabytes, gigabytes, terabytes, petabytes and exabytes.");
                Err(1)
            }
            Ok(n) if (from..=to).contains(&n) => Ok(n),
            _ => {
                self.error(format_args!("Invalid {what} specified. Must be between {from} and {to}."));
                Err(1)
            }
        }
    }

    /// The next option of an order. Help and errors end it here.
    fn option(&mut self, options: &mut Options) -> Run<Option<(Id, String)>> {
        match options.next() {
            None => Ok(None),
            Some(Got::Missing(word, _)) => self.usage(format_args!("missing argument for option '{word}'")),
            Some(Got::Unknown(word, _)) => self.usage(format_args!("unrecognized option '{word}'")),
            Some(Got::Option(Id::Letter('h'), _)) => {
                help::print(self);
                Err(0)
            }
            Some(Got::Option(id, value)) => Ok(Some((id, value))),
        }
    }

    /// `--object`. `code` is that of an error.
    fn object(&mut self, text: &str, code: i32) -> Run {
        use crate::options::objects::{Asked, Kind, read};
        let done = match read(text) {
            Ok(Asked::Help(text)) => {
                self.say(text);
                return Err(0);
            }
            Ok(Asked::Make(wanted)) if matches!(wanted.kind, Kind::Secret { .. } | Kind::SecretKeyring { .. } | Kind::Tls { .. } | Kind::ThrottleGroup(_)) => self.objects.add(&wanted),
            Ok(Asked::Make(wanted)) => {
                self.error(format_args!("object '{}' cannot be made yet", wanted.id));
                return Err(code);
            }
            Err(e) => Err(e),
        };
        done.map_err(|e| {
            self.fault("", &e);
            code
        })
    }

    /// `human` or `json`.
    fn json(&mut self, output: Option<&str>) -> Run<bool> {
        match output {
            None | Some("human") => Ok(false),
            Some("json") => Ok(true),
            Some(_) => {
                self.error("--output must be used with human or json as argument.");
                Err(1)
            }
        }
    }

    fn one_name(&mut self, options: Options) -> Run<String> {
        match <[String; 1]>::try_from(options.others()) {
            Ok([name]) => Ok(name),
            Err(_) => self.usage("Expecting one image file name"),
        }
    }
}

const HELP: Long = Long { name: "help", value: false, id: Id::Letter('h') };
const OBJECT: Long = Long { name: "object", value: true, id: Id::Name("object") };
const IMAGE_OPTS: Long = Long { name: "image-opts", value: false, id: Id::Name("image-opts") };
const SHARE: Long = Long { name: "force-share", value: false, id: Id::Letter('U') };
const OUTPUT: Long = Long { name: "output", value: true, id: Id::Name("output") };
const FORMAT: Long = Long { name: "format", value: true, id: Id::Letter('f') };

pub fn main(args: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let name = args.first().map(|a| std::path::Path::new(a).file_name().unwrap_or(a).to_string_lossy().into_owned());
    let mut tool = Tool { name: name.unwrap_or_else(|| "oxhive-img".into()), out, err, lost: false, objects: Default::default() };
    let mut words = vec![tool.name.clone()];
    for arg in args.iter().skip(1) {
        let Some(word) = arg.to_str() else {
            tool.error(format_args!("'{}' is not written in UTF-8", arg.to_string_lossy()));
            return 1;
        };
        words.push(word.to_string());
    }
    let code = run(&mut tool, words).err().unwrap_or(0);
    tool.flush();
    if tool.lost && code == 0 {
        tool.error("the output could not be written");
        return 1;
    }
    code
}

fn run(tool: &mut Tool, words: Vec<String>) -> Run {
    if words.len() < 2 {
        return tool.usage("Not enough arguments");
    }
    const LONGS: &[Long] =
        &[HELP, Long { name: "version", value: false, id: Id::Letter('V') }, Long { name: "trace", value: true, id: Id::Letter('T') }];
    let mut options = Options::new(words, "hVT:", LONGS).strict();
    while let Some((id, _)) = tool.option(&mut options)? {
        if id == Id::Letter('V') {
            tool.say(help::VERSION);
            return Ok(());
        }
    }
    let words = options.others();
    let order = match words.first().map(String::as_str) {
        None => return Ok(()),
        Some("amend") => amend::run,
        Some("bench") => bench::run,
        Some("bitmap") => bitmap::run,
        Some("check") => check::run,
        Some("commit") => commit::run,
        Some("compare") => compare::run,
        Some("convert") => convert::run,
        Some("create") => create::run,
        Some("dd") => dd::run,
        Some("info") => info::run,
        Some("map") => map::run,
        Some("measure") => measure::run,
        Some("rebase") => rebase::run,
        Some("resize") => resize::run,
        Some("snapshot") => snapshot::run,
        Some(other) => return tool.usage(format_args!("Command not found: {other}")),
    };
    order(tool, words)
}
