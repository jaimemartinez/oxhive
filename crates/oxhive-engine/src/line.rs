// Spec: docs/engine-specs/command-line.md
//! The command line: which options there are, and how one with several values is cut.

/// All of them that take a value.
const WITH: &[&str] = &[
    "machine", "M", "cpu", "accel", "smp", "numa", "add-fd", "set", "global", "boot", "m", "mem-path", "k", "audio", "audiodev", "device", "name", "uuid", "fda", "fdb", "hda", "hdb", "hdc", "hdd", "cdrom",
    "blockdev", "drive", "mtdblock", "sd", "fsdev", "virtfs", "iscsi", "usbdevice", "display", "spice", "vga", "vnc", "netdev", "nic", "net", "chardev", "tpmdev", "bios", "pflash", "kernel", "shim", "append",
    "initrd", "dtb", "compat", "fw_cfg", "serial", "parallel", "monitor", "qmp", "qmp-pretty", "mon", "debugcon", "pidfile", "overcommit", "gdb", "d", "D", "dfilter", "seed", "L", "action", "loadvm",
    "option-rom", "rtc", "icount", "watchdog-action", "echr", "incoming", "sandbox", "readconfig", "trace", "plugin", "qtest", "qtest-log", "run-with", "msg", "dump-vmstate", "object", "g", "acpitable", "smbios",
    "xen-domid", "prom-env", "semihosting-config",
];
const WITHOUT: &[&str] = &[
    "help", "h", "version", "mem-prealloc", "snapshot", "usb", "nographic", "full-screen", "preconfig", "S", "s", "no-reboot", "no-shutdown", "daemonize", "only-migratable", "nodefaults", "no-user-config",
    "enable-sync-profile", "perfmap", "jitdump", "win2k-hack", "no-fd-bootchk", "enable-kvm", "xen-attach", "xen-domid-restrict", "semihosting", "old-param",
];

/// One option as it was given, with its value if it takes one. A word without a dash is the first disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Given {
    pub name: &'static str,
    pub value: String,
}

impl Given {
    /// How it was given, for whoever has to correct it.
    pub fn said(&self) -> String {
        if self.value.is_empty() { format!("-{}", self.name) } else { format!("-{} {}", self.name, self.value) }
    }
}

/// `Err` is for a person, with the option before it.
pub fn options(words: impl IntoIterator<Item = String>) -> Result<Vec<Given>, String> {
    let mut words = words.into_iter();
    let mut out = Vec::new();
    while let Some(word) = words.next() {
        let Some(name) = word.strip_prefix('-').filter(|n| !n.is_empty()) else {
            out.push(Given { name: "hda", value: word });
            continue;
        };
        let name = name.strip_prefix('-').unwrap_or(name);
        let find = |list: &[&'static str]| list.iter().find(|n| **n == name).copied();
        let (name, value) = match (find(WITH), find(WITHOUT)) {
            (Some(n), _) => (n, words.next().ok_or_else(|| format!("{word}: it needs a value"))?),
            (_, Some(n)) => (n, String::new()),
            _ => return Err(format!("{word}: there is no such option")),
        };
        out.push(Given { name, value });
    }
    Ok(out)
}

/// `key=value,key=value` in the older grammar. The first value may go alone if `first` says of which key it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values(pub Vec<(String, String)>);

impl Values {
    pub fn of(text: &str, first: Option<&str>) -> Values {
        let mut out = Vec::new();
        let mut rest = text;
        while !rest.is_empty() {
            // The key ends in `=`; without one before the next comma it is a word alone.
            let end = rest.find(['=', ',']).unwrap_or(rest.len());
            let alone = rest.as_bytes().get(end) != Some(&b'=');
            let (key, from) = match first {
                _ if !alone => (Some(rest[..end].to_string()), end + 1),
                Some(f) if out.is_empty() => (Some(f.to_string()), 0),
                _ => (None, 0),
            };
            let mut value = String::new();
            let mut at = from;
            // A comma twice is one of the value.
            loop {
                let next = rest[at..].find(',').map_or(rest.len(), |n| at + n);
                value.push_str(&rest[at..next]);
                if rest[next..].starts_with(",,") {
                    value.push(',');
                    at = next + 2;
                } else {
                    rest = rest.get(next + 1..).unwrap_or("");
                    break;
                }
            }
            out.push(match key {
                Some(key) => (key, value),
                None => match value.strip_prefix("no").filter(|k| !k.is_empty()) {
                    Some(key) => (key.to_string(), "off".into()),
                    None => (value, "on".into()),
                },
            });
        }
        Values(out)
    }
    /// The last one counts.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
    pub fn yes(&self, key: &str) -> Result<Option<bool>, String> {
        match self.get(key) {
            None => Ok(None),
            Some("on" | "yes" | "true" | "y") => Ok(Some(true)),
            Some("off" | "no" | "false" | "n") => Ok(Some(false)),
            Some(_) => Err(format!("Parameter '{key}' expects 'on' or 'off'")),
        }
    }
    /// Refuses the first key that is not one of these.
    pub fn only(&self, keys: &[&str]) -> Result<(), String> {
        match self.0.iter().find(|(k, _)| !keys.contains(&k.as_str())) {
            Some((k, _)) => Err(format!("Invalid parameter '{k}'")),
            None => Ok(()),
        }
    }
}

/// A size; a number without a letter is of `unit` bytes.
pub fn size(text: &str, unit: u64) -> Option<u64> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        return Some(hex).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|h| u64::from_str_radix(h, 16).ok())?.checked_mul(unit);
    }
    let end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let (number, letter) = text.split_at(end);
    let times = match letter.to_ascii_uppercase().as_str() {
        "" => unit,
        l @ ("B" | "K" | "M" | "G" | "T" | "P" | "E") => 1 << (10 * "BKMGTPE".find(l)?),
        _ => return None,
    };
    let (whole, part) = number.split_once('.').unwrap_or((number, ""));
    if (whole.is_empty() && part.is_empty()) || part.contains('.') || (number.contains('.') && times == 1) {
        return None;
    }
    let whole = if whole.is_empty() { 0 } else { whole.parse::<u64>().ok()? }.checked_mul(times)?;
    // What is after the point is less than one: 18 digits of it say all that 64 bits can.
    let digits = &part[..part.len().min(18)];
    let part = if digits.is_empty() { 0 } else { digits.parse::<u128>().ok()? * u128::from(times) };
    let ten = 10u128.pow(digits.len() as u32);
    whole.checked_add(u64::try_from((part + ten / 2) / ten).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_and_their_values() {
        let line = |t: &str| options(t.split(' ').map(String::from));
        let got = line("-m 64 --S -device -x disk").unwrap();
        assert_eq!(got.iter().map(Given::said).collect::<Vec<_>>(), ["-m 64", "-S", "-device -x", "-hda disk"]);
        assert!(line("-no-such").is_err() && line("-m").is_err());
        let v = Values::of("e1000,id=a,,b,wait,noboot,x=1=2,x=3,", Some("driver"));
        assert_eq!(v.0, [("driver", "e1000"), ("id", "a,b"), ("wait", "on"), ("boot", "off"), ("x", "1=2"), ("x", "3")].map(|(k, v)| (k.to_string(), v.to_string())));
        assert_eq!((v.get("x"), v.yes("wait"), v.yes("boot"), v.yes("z")), (Some("3"), Ok(Some(true)), Ok(Some(false)), Ok(None)));
        assert_eq!(v.yes("x"), Err("Parameter 'x' expects 'on' or 'off'".into()));
        assert_eq!(v.only(&["driver"]), Err("Invalid parameter 'id'".into()));
    }

    #[test]
    fn sizes() {
        const M: u64 = 1 << 20;
        for (text, wanted) in [
            ("64", Some(64 * M)),
            ("1.5", Some(M + M / 2)),
            (".5G", Some(512 * M)),
            ("1.k", Some(1024)),
            ("2b", Some(2)),
            ("0x10", Some(16 * M)),
            ("0x1E", Some(30 * M)),
            ("1e", Some(1 << 60)),
            ("1.5b", None),
            ("-1", None),
            ("-0", None),
            ("", None),
            (".", None),
            ("1.2.3k", None),
            ("16E", None),
            ("1kk", None),
        ] {
            assert_eq!(size(text, M), wanted, "{text}");
        }
        assert_eq!(size("1.5", 1), None);
    }
}
