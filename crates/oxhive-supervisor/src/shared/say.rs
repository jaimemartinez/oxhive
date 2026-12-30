//! What every program of Oxhive writes for its log. Those of the standard library end the thread if it cannot
//! be written, and the log is on the drive that may be full. Included with `#[path]` before anything else.
#![allow(unused_macros)]

macro_rules! println {
    () => { drop(std::io::Write::write_all(&mut std::io::stdout(), b"\n")) };
    ($($t:tt)*) => { drop(std::io::Write::write_fmt(&mut std::io::stdout(), format_args!("{}\n", format_args!($($t)*)))) };
}

macro_rules! eprintln {
    () => { drop(std::io::Write::write_all(&mut std::io::stderr(), b"\n")) };
    ($($t:tt)*) => { drop(std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("{}\n", format_args!($($t)*)))) };
}
