// Own
//! The program: its options, and where its commands come from.

use super::command::{Opening, Refusal};
use super::files::Files;
use super::getopt::{Long, Options};
use super::out::{Kept, Say};
use super::prompt;
use super::session::{Drives, Session};
use crate::crypto::secret::Held;
use crate::options::objects;
use std::io::{IsTerminal, Read, Write};

const LETTERS: &str = "hVc:d:f:rsnCmki:t:T:U";
#[rustfmt::skip]
const LONGS: &[Long] = &[
    Long { name: "help", value: false, letter: 'h' },
    Long { name: "version", value: false, letter: 'V' },
    Long { name: "cmd", value: true, letter: 'c' },
    Long { name: "format", value: true, letter: 'f' },
    Long { name: "read-only", value: false, letter: 'r' },
    Long { name: "snapshot", value: false, letter: 's' },
    Long { name: "nocache", value: false, letter: 'n' },
    Long { name: "copy-on-read", value: false, letter: 'C' },
    Long { name: "misalign", value: false, letter: 'm' },
    Long { name: "native-aio", value: false, letter: 'k' },
    Long { name: "aio", value: true, letter: 'i' },
    Long { name: "discard", value: true, letter: 'd' },
    Long { name: "cache", value: true, letter: 't' },
    Long { name: "trace", value: true, letter: 'T' },
    Long { name: "force-share", value: false, letter: 'U' },
    Long { name: "object", value: true, letter: '1' },
    Long { name: "image-opts", value: false, letter: '2' },
];

const HELP: &str = " [OPTIONS]... [-c COMMAND]... [FILE]
Reads and writes a disk image as the commands say.

  -c, --cmd COMMAND    do this; it can be given many times. Without any, they are
                       read from standard input
  -f, --format FORMAT  format of the image; without it, it is guessed
      --image-opts     FILE is a list of image options
      --object LIST    make an object, as secret,id=ID,file=FILE or secret_keyring,id=ID,serial=KEY.
                       With data=PASSWORD everybody who uses this computer sees it in the list of processes
  -r, --read-only      only to be read
  -s, --snapshot       what is written is thrown away at the end
  -t, --cache MODE     none, directsync, writeback, writethrough or unsafe
  -n, --nocache        as -t none
  -C, --copy-on-read   keep in this layer what is read from behind
  -i, --aio MODE       threads, native or io_uring
  -k, --native-aio     as -i native
  -d, --discard MODE   ignore or unmap
  -m, --misalign       use memory that is not aligned
  -U, --force-share    although another program has it; only with -r
  -T, --trace LIST     traces
  -h, --help           this help
  -V, --version        the version

'NAME -c help' says which commands there are.
";

fn help(say: &mut Say) {
    let text = format!("Usage: {}{}", say.program(), HELP.replace("NAME", say.program()));
    let _ = say.out.write_all(text.as_bytes());
}

#[derive(Default)]
struct Asked {
    opening: Opening,
    commands: Vec<String>,
    image_opts: bool,
    misaligned: bool,
    objects: Held,
}

/// What the words of the program ask for, or the status with which it ends now.
fn asked(words: &[&str], say: &mut Say) -> Result<Asked, i32> {
    let mut asked = Asked::default();
    let mut options = Options::new(words, LETTERS, LONGS);
    while let Some(option) = options.next() {
        let (letter, value) = option.map_err(|wrong| {
            say.error(&wrong);
            help(say);
            1
        })?;
        match letter {
            'h' => {
                help(say);
                return Err(0);
            }
            'V' => {
                let text = format!("{} version {} (Oxhive)", say.program(), env!("CARGO_PKG_VERSION"));
                say.line(&text);
                return Err(0);
            }
            'c' => asked.commands.push(value.into()),
            'f' => asked.opening.format = Some(value.into()),
            'm' => asked.misaligned = true,
            // There is nothing to trace.
            'T' => say.error(&format!("warning: trace event '{}' does not exist", value.strip_prefix('-').unwrap_or(value))),
            '1' => match objects::read(value) {
                Ok(objects::Asked::Make(object)) => {
                    if let Err(e) = asked.objects.add(&object) {
                        say.error(&e.to_string());
                        return Err(1);
                    }
                }
                Ok(objects::Asked::Help(text)) => {
                    let _ = say.out.write_all(text.as_bytes());
                    return Err(0);
                }
                Err(e) => {
                    say.error(&e.to_string());
                    if !e.hint.is_empty() {
                        say.plain(e.hint.trim_end_matches('\n'));
                    }
                    return Err(1);
                }
            },
            '2' => asked.image_opts = true,
            _ => match asked.opening.take(letter, value) {
                Ok(_) => {}
                Err(Refusal::Error(text) | Refusal::Said(text) | Refusal::Plain(text)) => {
                    say.error(&text);
                    return Err(1);
                }
                Err(Refusal::Use(_)) => return Err(1),
            },
        }
    }
    match options.others()[..] {
        [] => {}
        [name] => asked.opening.name = Some(name.into()),
        _ => {
            help(say);
            return Err(1);
        }
    }
    if asked.image_opts && asked.opening.format.is_some() {
        say.error("--image-opts and -f are mutually exclusive");
        return Err(1);
    }
    Ok(asked)
}

/// Where the commands come from when none is among the arguments.
pub struct Input<'a> {
    pub from: Box<dyn Read + 'a>,
    pub terminal: bool,
    /// Whether there is something to read, after waiting for it a little.
    pub came: fn() -> bool,
}

/// All of the program but for the system: gives its status. `words` does not have its name.
pub fn run(words: &[&str], mut say: Say, input: Input, drives: &dyn Drives) -> i32 {
    let asked = match asked(words, &mut say) {
        Ok(asked) => asked,
        Err(status) => {
            say.out.let_out();
            return status;
        }
    };
    // The secrets stay while disks can be opened.
    let _objects = asked.objects;
    let mut session = Session::new(say, drives, asked.image_opts, asked.misaligned);
    if asked.opening.name.is_some() && !session.open(asked.opening) {
        session.say.out.let_out();
        return 1;
    }
    if asked.commands.is_empty() {
        prompt::attend(&mut session, input.from, input.terminal, input.came);
    }
    for command in &asked.commands {
        if session.over {
            break;
        }
        session.line(command);
        session.attend();
    }
    session.close();
    session.say.out.let_out();
    i32::from(session.failed)
}

/// `args` begin with the name of the program.
pub fn main(args: &[std::ffi::OsString]) -> i32 {
    let name = args.first().map_or("oxhive-io".into(), |a| a.to_string_lossy());
    let out = output();
    let rest = out.rest();
    crate::error::before_the_end(Box::new(move || {
        let _ = std::io::stdout().write_all(&rest()).and_then(|()| std::io::stdout().flush());
    }));
    let mut say = Say::new(out, Box::new(std::io::stderr()), &name);
    let words: Option<Vec<&str>> = args.iter().skip(1).map(|a| a.to_str()).collect();
    let Some(words) = words else {
        // Another name in its place could be that of another file.
        say.error("an argument is not in UTF-8");
        return 1;
    };
    let stdin = std::io::stdin();
    let terminal = stdin.is_terminal();
    run(&words, say, Input { from: Box::new(stdin), terminal, came }, &Files)
}

/// Standard output without what the library of Rust would keep of it.
#[cfg(unix)]
fn output() -> Kept<Box<dyn Write>> {
    use std::os::fd::AsFd;
    let out = std::io::stdout();
    let room = rustix::fs::fstat(&out).map_or(4096, |s| s.st_blksize as usize);
    let to: Box<dyn Write> = match out.as_fd().try_clone_to_owned() {
        Ok(fd) => Box::new(std::fs::File::from(fd)),
        Err(_) => Box::new(std::io::stdout()),
    };
    Kept::new(to, room, out.is_terminal())
}

#[cfg(not(unix))]
fn output() -> Kept<Box<dyn Write>> {
    Kept::new(Box::new(std::io::stdout()), 4096, std::io::stdout().is_terminal())
}

#[cfg(unix)]
fn came() -> bool {
    let mut one = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
    // SAFETY: it is given one entry, which is there until it returns.
    unsafe { libc::poll(&mut one, 1, 1) != 0 }
}

/// Then what was sent is told after the next line.
#[cfg(not(unix))]
fn came() -> bool {
    true
}
