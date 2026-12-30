// Spec: docs/engine-specs/command-line.md
//! The other end of a channel: a socket, the input and output of the program, or nobody. The rest of the kinds come with their writer.
use crate::line::Values;
use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};

pub enum End {
    Unix(UnixStream),
    Stdio,
    Nobody,
}

impl End {
    /// As in `-chardev`: its kind, and its values.
    pub fn open(kind: &str, v: &Values) -> Result<End, String> {
        match kind {
            "null" => Ok(End::Nobody),
            "stdio" => Ok(End::Stdio),
            "socket" => {
                let path = v.get("path").ok_or("only sockets with a path are there yet")?;
                let bad = |what: &'static str| move |e: io::Error| format!("{what} {path}: {e}");
                if v.yes("server")? != Some(true) {
                    return UnixStream::connect(path).map(End::Unix).map_err(bad("Failed to connect to"));
                }
                if v.yes("wait")? == Some(false) {
                    return Err("a server that does not wait is not there yet".into());
                }
                let _ = std::fs::remove_file(path);
                let heard = UnixListener::bind(path).map_err(bad("Failed to listen on"))?;
                heard.accept().map(|(s, _)| End::Unix(s)).map_err(bad("Failed to listen on"))
            }
            other => Err(format!("{other}: that kind of channel is not there yet")),
        }
    }
    /// In its short form: `unix:PATH,server=on`, `stdio`, `null`.
    pub fn short(text: &str) -> Result<End, String> {
        match text.strip_prefix("unix:") {
            Some(path) => End::open("socket", &Values::of(path, Some("path"))),
            None => End::open(text, &Values::default()),
        }
    }
    pub fn halves(self) -> io::Result<(Box<dyn Read + Send>, Box<dyn Write + Send>)> {
        Ok(match self {
            End::Unix(s) => (Box::new(s.try_clone()?), Box::new(s)),
            End::Stdio => (Box::new(io::stdin()), Box::new(io::stdout())),
            End::Nobody => (Box::new(io::empty()), Box::new(io::sink())),
        })
    }
}
