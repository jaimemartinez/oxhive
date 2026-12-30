// Spec: docs/engine-specs/command-line.md
//! The command line: which options there are, and how one with several values is cut.
use oxhive_engine_talk::keys::yes;
pub use oxhive_engine_talk::keys::size;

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

/// The values that an option takes, by their groups: what is refused is what is not here, and `query-command-line-options` answers with this. A device takes those of its kind.
pub struct Group {
    pub name: &'static str,
    /// Each key, and what is written after it.
    pub keys: &'static [(&'static str, What)],
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Text,
    Yes,
    Number,
    Size,
}
use What::{Number, Size, Text, Yes};

pub const GROUPS: &[Group] = &[
    Group {
        name: "machine",
        keys: &[
            ("type", Text), ("accel", Text), ("smm", Text), ("pflash0", Text), ("pflash1", Text), ("smbios-entry-point-type", Text), ("hmat", Yes), ("x-oem-id", Text), ("x-oem-table-id", Text), ("hpet", Text), ("graphics", Yes), ("fd-bootchk", Text), ("acpi", Yes), ("pcie", Text), ("usb", Yes),
            ("ioapic2", Text), ("rtc", Text), ("pic", Text), ("pit", Text), ("isa-serial", Yes), ("x-option-roms", Yes), ("auto-kernel-cmdline", Yes),
        ],
    },
    Group { name: "boot-opts", keys: &[("order", Text), ("once", Text), ("menu", Yes), ("splash", Text), ("splash-time", Number), ("reboot-timeout", Number), ("strict", Yes)] },
    Group { name: "accel", keys: &[("accel", Text), ("kernel-irqchip", Text), ("device", Text)] },
    Group {
        name: "smp-opts",
        keys: &[
            ("cpus", Number), ("maxcpus", Number), ("drawers", Number), ("books", Number), ("sockets", Number), ("dies", Number), ("clusters", Number), ("modules", Number), ("cores", Number), ("threads", Number),
        ],
    },
    Group { name: "numa", keys: &[] },
    Group { name: "memory", keys: &[("size", Size), ("slots", Number), ("maxmem", Size)] },
    Group { name: "global", keys: &[("driver", Text), ("property", Text), ("value", Text)] },
    Group { name: "name", keys: &[("guest", Text), ("process", Text), ("debug-threads", Yes)] },
    Group { name: "action", keys: &[("reboot", Text), ("shutdown", Text), ("panic", Text), ("watchdog", Text)] },
    Group {
        name: "chardev",
        keys: &[
            ("backend", Text), ("mux", Yes), ("chardev", Text), ("logfile", Text), ("logappend", Yes), ("size", Size), ("signal", Yes), ("path", Text), ("input-path", Text), ("append", Yes), ("host", Text), ("port", Text), ("fd", Text), ("to", Number), ("localaddr", Text), ("localport", Text), ("telnet", Yes),
            ("ipv4", Yes), ("ipv6", Yes), ("server", Yes), ("wait", Yes), ("delay", Yes), ("nodelay", Yes), ("reconnect", Number), ("reconnect-ms", Number), ("abstract", Yes), ("tight", Yes),
        ],
    },
    Group { name: "mon", keys: &[("chardev", Text), ("mode", Text), ("pretty", Yes)] },
    Group {
        name: "drive",
        keys: &[
            ("file", Text), ("format", Text), ("if", Text), ("unit", Number), ("media", Text), ("index", Number), ("bus", Number), ("cache", Text), ("readonly", Yes), ("read-only", Yes), ("discard", Text), ("aio", Text), ("werror", Text), ("rerror", Text), ("node-name", Text), ("key-secret", Text), ("encrypt.format", Text), ("encrypt.key-secret", Text),
            ("throttling.bps-total", Number), ("throttling.bps-read", Number), ("throttling.bps-write", Number), ("throttling.iops-total", Number), ("throttling.iops-read", Number),
            ("throttling.iops-write", Number), ("throttling.bps-total-max", Number), ("throttling.bps-read-max", Number), ("throttling.bps-write-max", Number), ("throttling.iops-total-max", Number),
            ("throttling.iops-read-max", Number), ("throttling.iops-write-max", Number), ("throttling.bps-total-max-length", Number), ("throttling.bps-read-max-length", Number), ("throttling.bps-write-max-length", Number),
            ("throttling.iops-total-max-length", Number), ("throttling.iops-read-max-length", Number), ("throttling.iops-write-max-length", Number), ("throttling.iops-size", Number), ("throttling.group", Text),
            ("bps", Number), ("bps_rd", Number), ("bps_wr", Number), ("iops", Number), ("iops_rd", Number),
            ("iops_wr", Number), ("bps_max", Number), ("bps_rd_max", Number), ("bps_wr_max", Number), ("iops_max", Number),
            ("iops_rd_max", Number), ("iops_wr_max", Number), ("iops_size", Number), ("group", Text),
        ],
    },
    Group { name: "add-fd", keys: &[("fd", Number), ("set", Number), ("opaque", Text)] },
    Group { name: "rtc", keys: &[("base", Text), ("clock", Text), ("driftfix", Text)] },
    Group { name: "msg", keys: &[("timestamp", Yes), ("guest-name", Yes)] },
    Group { name: "sandbox", keys: &[("enable", Yes), ("obsolete", Text), ("elevateprivileges", Text), ("spawn", Text), ("resourcecontrol", Text)] },
    Group { name: "device", keys: &[] },
    Group { name: "netdev", keys: &[] },
    Group { name: "fw_cfg", keys: &[("name", Text), ("file", Text), ("string", Text)] },
];

/// One option as it was given, with its value if it takes one. A word without a dash is the first disk.
#[derive(Clone, Debug, PartialEq)]
pub struct Given {
    pub name: &'static str,
    pub value: String,
    /// The file that says it, and its line. `None` in the command line.
    pub from: Option<String>,
}

impl Given {
    /// How it was given, for whoever has to correct it.
    pub fn said(&self) -> String {
        if let Some(from) = &self.from {
            return from.clone();
        }
        if self.name == "object" && self.value.contains("secret") {
            return "-object with a secret".into();
        }
        if self.value.is_empty() { format!("-{}", self.name) } else { format!("-{} {}", self.name, self.value) }
    }
}

/// The option with that name, if it takes a value.
pub fn with_value(name: &str) -> Option<&'static str> {
    WITH.iter().find(|n| **n == name).copied()
}

/// All of them, for a person.
pub fn all() -> String {
    let with = WITH.iter().map(|n| format!("  -{n} VALUE\n"));
    with.chain(WITHOUT.iter().map(|n| format!("  -{n}\n"))).collect()
}

/// In its usual form: 32 digits in sixteens, with dashes after the 8th, the 12th, the 16th and the 20th.
pub fn uuid(text: &str) -> Option<[u8; 16]> {
    let b = text.as_bytes();
    let dash = |n: usize| matches!(n, 8 | 13 | 18 | 23);
    if b.len() != 36 || !(0..36).all(|n| if dash(n) { b[n] == b'-' } else { b[n].is_ascii_hexdigit() }) {
        return None;
    }
    Some(u128::from_str_radix(&text.replace('-', ""), 16).ok()?.to_be_bytes())
}
pub fn uuid_text(id: &[u8; 16]) -> String {
    let t = format!("{:032x}", u128::from_be_bytes(*id));
    [&t[..8], &t[8..12], &t[12..16], &t[16..20], &t[20..]].join("-")
}

/// One that nobody has: random, but for what says that it is so.
pub fn new_uuid() -> std::io::Result<[u8; 16]> {
    let mut id = [0; 16];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut id)?;
    (id[6], id[8]) = (id[6] & 0x0f | 0x40, id[8] & 0x3f | 0x80);
    Ok(id)
}

/// `Err` is for a person, with the option before it.
pub fn options(words: impl IntoIterator<Item = String>) -> Result<Vec<Given>, String> {
    let mut words = words.into_iter();
    let mut out = Vec::new();
    while let Some(word) = words.next() {
        let Some(name) = word.strip_prefix('-').filter(|n| !n.is_empty()) else {
            out.push(Given { name: "hda", value: word, from: None });
            continue;
        };
        let name = name.strip_prefix('-').unwrap_or(name);
        let find = |list: &[&'static str]| list.iter().find(|n| **n == name).copied();
        let (name, value) = match (find(WITH), find(WITHOUT)) {
            (Some(n), _) => (n, words.next().ok_or_else(|| format!("{word}: it needs a value"))?),
            (_, Some(n)) => (n, String::new()),
            _ => return Err(format!("{word}: there is no such option")),
        };
        out.push(Given { name, value, from: None });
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
        let Some(text) = self.get(key) else { return Ok(None) };
        yes(text).map(Some).ok_or_else(|| format!("Parameter '{key}' expects 'on' or 'off'"))
    }
    /// Refuses the first key that is not of that group. `id` is of all of them, and it is not told apart.
    pub fn of_group(&self, name: &str) -> Result<(), String> {
        let keys = GROUPS.iter().find(|g| g.name == name).map_or(&[][..], |g| g.keys);
        match self.0.iter().find(|(k, _)| k != "id" && !keys.iter().any(|(n, _)| n == k)) {
            Some((k, _)) => Err(format!("Invalid parameter '{k}'")),
            None => Ok(()),
        }
    }
    /// Those of a group, and the others.
    pub fn apart(&self, name: &str) -> (Values, Vec<(String, String)>) {
        let keys = GROUPS.iter().find(|g| g.name == name).map_or(&[][..], |g| g.keys);
        let (own, rest) = self.0.iter().cloned().partition(|(k, _)| k == "id" || keys.iter().any(|(n, _)| n == k));
        (Values(own), rest)
    }
    /// Refuses the first key that is not one of these.
    pub fn only(&self, keys: &[&str]) -> Result<(), String> {
        match self.0.iter().find(|(k, _)| !keys.contains(&k.as_str())) {
            Some((k, _)) => Err(format!("Invalid parameter '{k}'")),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_uuid_is_read_and_written() {
        let text = "00112233-4455-6677-8899-aabbccddeeff";
        assert_eq!(uuid(text).map(|u| (u[1], u[15], uuid_text(&u))), Some((0x11, 0xff, text.to_string())));
        for bad in ["", "0011223344556677-8899-aabbccddeeff----", "+0112233-4455-6677-8899-aabbccddeeff", "00112233-4455-6677-8899-aabbccddeef\u{e9}"] {
            assert_eq!(uuid(bad), None, "{bad}");
        }
    }

    #[test]
    fn options_and_their_values() {
        let line = |t: &str| options(t.split(' ').map(String::from));
        let got = line("-m 64 --S -device -x disk").unwrap();
        assert_eq!(got.iter().map(Given::said).collect::<Vec<_>>(), ["-m 64", "-S", "-device -x", "-hda disk"]);
        assert_eq!(options(["-object".to_string(), "secret,id=a,data=rosebud".into()]).unwrap()[0].said(), "-object with a secret");
        assert!(line("-no-such").is_err() && line("-m").is_err());
        let v = Values::of("e1000,id=a,,b,wait,noboot,x=1=2,x=3,", Some("driver"));
        assert_eq!(v.0, [("driver", "e1000"), ("id", "a,b"), ("wait", "on"), ("boot", "off"), ("x", "1=2"), ("x", "3")].map(|(k, v)| (k.to_string(), v.to_string())));
        assert_eq!((v.get("x"), v.yes("wait"), v.yes("boot"), v.yes("z")), (Some("3"), Ok(Some(true)), Ok(Some(false)), Ok(None)));
        assert_eq!(v.yes("x"), Err("Parameter 'x' expects 'on' or 'off'".into()));
        assert_eq!(v.only(&["driver"]), Err("Invalid parameter 'id'".into()));
        assert_eq!(v.of_group("mon"), Err("Invalid parameter 'driver'".into()));
    }
}
