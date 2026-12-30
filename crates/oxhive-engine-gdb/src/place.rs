// Spec: docs/engine-specs/gdb.md
//! Where the debugger is waited for.

/// `-s`.
pub const SHORT: &str = "tcp::1234";

/// The text of `-gdb` as what a character device takes. `None`: `none`, that there is no debugger any more.
///
/// Whoever joins can do all with the guest, so without an address it is only for this computer: another one has to be written.
pub fn place(text: &str) -> Result<Option<String>, &'static str> {
    if text.is_empty() {
        return Err("gdbstub: missing connection string");
    }
    if text == "none" {
        return Ok(None);
    }
    let Some(rest) = text.strip_prefix("tcp:") else { return Ok(Some(text.into())) };
    let host = if rest.starts_with(':') { "127.0.0.1" } else { "" };
    Ok(Some(format!("tcp:{host}{rest},server=on,wait=off,nodelay=on")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_computer_unless_it_is_written() {
        let of = |t| place(t).unwrap().unwrap();
        assert_eq!(of(SHORT), "tcp:127.0.0.1:1234,server=on,wait=off,nodelay=on");
        assert_eq!(of("tcp:0.0.0.0:7"), "tcp:0.0.0.0:7,server=on,wait=off,nodelay=on");
        assert_eq!(of("tcp:[::1]:7"), "tcp:[::1]:7,server=on,wait=off,nodelay=on");
        assert_eq!(of("unix:/s,server=on"), "unix:/s,server=on");
        assert_eq!((place("none"), place("").is_err()), (Ok(None), true));
    }
}
