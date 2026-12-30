// Own
//! What goes wrong, with the text that whoever asked will read.

use std::fmt;
use std::sync::Mutex;

pub mod code {
    //! The numbers of Linux, also where the system has others: tools print the text of these.
    pub const EPERM: i32 = 1;
    pub const ENOENT: i32 = 2;
    pub const EIO: i32 = 5;
    pub const EAGAIN: i32 = 11;
    pub const ENOMEM: i32 = 12;
    pub const EACCES: i32 = 13;
    pub const EBUSY: i32 = 16;
    pub const EEXIST: i32 = 17;
    pub const EINVAL: i32 = 22;
    pub const EFBIG: i32 = 27;
    pub const ERANGE: i32 = 34;
    pub const ENOSPC: i32 = 28;
    pub const ENOTSUP: i32 = 95;
    pub const ETIMEDOUT: i32 = 110;
    /// What was there is another thing now.
    pub const ESTALE: i32 = 116;
    /// The image is not used any more, because it was found damaged.
    pub const ENOMEDIUM: i32 = 123;
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: i32,
    /// A whole sentence without a point at the end. Empty: the text of the code.
    message: String,
    /// What went wrong below, for tools that say it in a line of its own before this one.
    pub cause: Option<String>,
    /// More lines for a person, each one with its end of line.
    pub hint: String,
    /// The image itself is wrong, and it is not to be written any more.
    pub corrupt: bool,
}

impl Error {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), cause: None, hint: String::new(), corrupt: false }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(code::EINVAL, message)
    }

    /// What a table says cannot be. Whoever opened the image marks it.
    pub fn corrupt(message: impl Into<String>) -> Self {
        Self { corrupt: true, ..Self::new(code::EIO, message) }
    }

    pub fn code(code: i32) -> Self {
        Self::new(code, "")
    }

    /// `what: the text of the code`, as when a step of a longer work fails.
    pub fn at(self, what: impl fmt::Display) -> Self {
        Self { message: format!("{what}: {}", strerror(self.code)), ..self }
    }

    /// The same, and what was there before is told in a line of its own.
    pub fn after(self, what: impl fmt::Display) -> Self {
        let cause = Some(self.to_string());
        Self { cause, ..self.at(what) }
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// The same, with something before it.
    pub fn before(self, what: impl fmt::Display) -> Self {
        Self { message: format!("{what}{self}"), ..self }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint.push_str(&hint.into());
        self
    }
}

/// Something that a person should know, and that stops nothing.
pub fn warn(text: impl fmt::Display) {
    eprintln!("{text}");
}

type Last = Box<dyn Fn() + Send>;
static LAST: Mutex<Option<Last>> = Mutex::new(None);

/// What a program still has to do when a disk ends it.
pub fn before_the_end(last: Last) {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(last);
}

/// For the disks whose work is to find a difference: it is said, and the program ends there with 1.
pub fn end(text: impl fmt::Display) -> ! {
    eprintln!("{text}");
    // Who comes second waits here, and does not end it before the first has done all.
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(last) = &*last {
        last();
    }
    std::process::exit(1)
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.message.is_empty() { f.write_str(&strerror(self.code)) } else { f.write_str(&self.message) }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        match e.raw_os_error() {
            Some(n) if cfg!(unix) => Self::code(n),
            _ => Self::new(code::EIO, e.to_string()),
        }
    }
}

/// The text of a code, as the system says it.
pub fn strerror(code: i32) -> String {
    let text = std::io::Error::from_raw_os_error(code).to_string();
    match text.rfind(" (os error") {
        Some(at) => text[..at].to_string(),
        None => text,
    }
}
