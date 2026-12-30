// Spec: docs/engine-specs/linux-user.md
//! The command line, and the variables of the environment that say the same.
use crate::{debug, log, plugins};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

#[derive(Default, Debug)]
pub struct Line {
    pub prefix: Option<OsString>,
    pub stack: u64,
    pub name: Option<OsString>,
    pub release: Option<OsString>,
    pub set: Vec<OsString>,
    pub unset: Vec<OsString>,
    pub strace: bool,
    /// Regions of one block of one instruction.
    pub small: bool,
    /// Tells at the end what the translation has cost.
    pub counts: bool,
    pub plugins: Vec<plugins::Asks>,
    pub plugin_log: bool,
    pub log_file: Option<OsString>,
    pub debugger: Option<debug::Asks>,
    pub program: OsString,
    pub args: Vec<OsString>,
}

/// What ends it before it begins: the text, whether it goes to the ordinary output, and the number.
pub struct End(pub String, pub bool, pub i32);

/// The options with a value, and the variable of each one.
const VALUES: [(&str, &str); 18] = [
    ("g", "QEMU_GDB"), ("L", "QEMU_LD_PREFIX"), ("s", "QEMU_STACK_SIZE"), ("cpu", "QEMU_CPU"), ("E", "QEMU_SET_ENV"), ("U", "QEMU_UNSET_ENV"), ("0", "QEMU_ARGV0"), ("r", "QEMU_UNAME"), ("B", "QEMU_GUEST_BASE"),
    ("R", "QEMU_RESERVED_VA"), ("t", "QEMU_RTSIG_MAP"), ("d", "QEMU_LOG"), ("D", "QEMU_LOG_FILENAME"), ("dfilter", "QEMU_DFILTER"), ("p", "QEMU_PAGESIZE"), ("tb-size", "QEMU_TB_SIZE"), ("seed", "QEMU_RAND_SEED"), ("plugin", "QEMU_PLUGIN"),
];
const FLAGS: [(&str, &str); 6] = [("h", ""), ("help", ""), ("one-insn-per-tb", "QEMU_ONE_INSN_PER_TB"), ("strace", "QEMU_STRACE"), ("version", "QEMU_VERSION"), ("counts", "OXHIVE_COUNTS")];

pub fn read(arch: &str, args: Vec<OsString>, env: impl Fn(&str) -> Option<OsString>) -> Result<Line, End> {
    let mut l = Line { stack: 8 << 20, ..Line::default() };
    for (o, v) in VALUES {
        if let Some(x) = env(v) {
            l.value(arch, o, &x)?;
        }
    }
    for (o, v) in FLAGS {
        if !v.is_empty() && env(v).is_some() {
            l.flag(arch, o)?;
        }
    }
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        let text = a.as_bytes();
        if text.first() != Some(&b'-') || text.len() == 1 {
            l.program = a;
            break;
        }
        let o = String::from_utf8_lossy(text.strip_prefix(b"--").unwrap_or(&text[1..])).into_owned();
        if o.is_empty() {
            l.program = args.next().unwrap_or_default();
            break;
        }
        if FLAGS.iter().any(|f| f.0 == o) {
            l.flag(arch, &o)?;
        } else if VALUES.iter().any(|v| v.0 == o) {
            let v = args.next().ok_or_else(|| End(format!("qemu: missing argument for option '{o}'\n"), false, 1))?;
            l.value(arch, &o, &v)?;
        } else {
            return Err(End(format!("qemu: unknown option '{o}'\n"), false, 1));
        }
    }
    if l.program.is_empty() {
        return Err(End("qemu: no user program specified\n".into(), false, 1));
    }
    l.args = args.collect();
    Ok(l)
}

/// A number with `k`, `K`, `M` or `G` at its end.
fn size(text: &str) -> Option<u64> {
    let (n, by) = match text.char_indices().last()? {
        (i, 'k' | 'K') => (&text[..i], 10),
        (i, 'M') => (&text[..i], 20),
        (i, 'G') => (&text[..i], 30),
        _ => (text, 0),
    };
    let n = match n.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16).ok()?,
        None => n.parse().ok()?,
    };
    n.checked_shl(by)
}

impl Line {
    fn value(&mut self, arch: &str, o: &str, v: &OsStr) -> Result<(), End> {
        let list = |v: &OsStr| v.as_bytes().split(|b| *b == b',').map(|p| OsStr::from_bytes(p).to_os_string()).collect::<Vec<_>>();
        match o {
            "L" => self.prefix = Some(v.into()),
            "s" => {
                self.stack = size(&v.to_string_lossy()).filter(|s| *s != 0).ok_or_else(|| help(arch, 1))?;
                self.stack = self.stack.max(32 * 4096);
            }
            "E" => self.set.extend(list(v)),
            "U" => self.unset.extend(list(v)),
            "0" => self.name = Some(v.into()),
            "r" => self.release = Some(v.into()),
            // What does not change what a program gives. The rest is told that it is not there yet.
            "p" | "tb-size" | "seed" | "t" | "dfilter" | "R" => {}
            "cpu" => {
                let v = v.to_string_lossy();
                // Those of the models of x86 that have AVX2.
                let big = ["max", "Haswell", "Broadwell", "Skylake", "Cascadelake", "Cooperlake", "Icelake", "SapphireRapids", "GraniteRapids", "SierraForest", "EPYC"];
                if arch == "x86_64" && (big.iter().any(|m| v.starts_with(m)) || v.contains("avx")) {
                    oxhive_engine_cpu_x86::say_all();
                }
            }
            "g" => self.debugger = Some(debug::asks(&v.to_string_lossy()).map_err(|t| End(format!("qemu-{arch}: {t}\n"), false, 1))?),
            "D" => self.log_file = Some(v.into()),
            "d" => {
                for item in v.to_string_lossy().split(',') {
                    match item {
                        "plugin" => self.plugin_log = true,
                        "strace" => self.strace = true,
                        _ if log::ITEMS.contains(&item) || item.starts_with("trace:") => {}
                        _ => return Err(End(format!("Log items (comma separated):\n{}\n", log::ITEMS.join("\n")), true, 1)),
                    }
                }
            }
            "plugin" if v == "help" => return Err(End(plugins::help().to_string_lossy().into_owned(), true, 0)),
            "plugin" => plugins::asks(&mut self.plugins, &v.to_string_lossy()).map_err(|t| End(format!("qemu-{arch}: -plugin {}: {t}\n", v.to_string_lossy()), false, 1))?,
            _ => return Err(End(format!("qemu: the option '{o}' is not done yet\n"), false, 1)),
        }
        Ok(())
    }

    fn flag(&mut self, arch: &str, o: &str) -> Result<(), End> {
        match o {
            "h" | "help" => return Err(help(arch, 0)),
            "version" => return Err(End(format!("qemu-{arch} version 10.0.16\nCopyright (c) the Oxhive authors\n"), true, 0)),
            "strace" => self.strace = true,
            "counts" => self.counts = true,
            _ => self.small = true,
        }
        Ok(())
    }
}

fn help(arch: &str, code: i32) -> End {
    let mut t = format!("usage: qemu-{arch} [options] program [arguments...]\nRuns a program of Linux for {arch}.\n\nOptions and associated environment variables:\n\n");
    for (o, v) in FLAGS {
        t += &format!("-{o:<20} {v}\n");
    }
    for (o, v) in VALUES {
        t += &format!("-{:<20} {v}\n", format!("{o} value"));
    }
    End(t, true, code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(args: &str, env: &[(&str, &str)]) -> Result<Line, String> {
        read("x86_64", args.split_whitespace().map(OsString::from).collect(), |n| env.iter().find(|e| e.0 == n).map(|e| OsString::from(e.1))).map_err(|e| e.0)
    }

    #[test]
    fn the_line_wins() {
        let l = line("-s 64k --strace -E A=1,B=2 -- prog -x", &[("QEMU_STACK_SIZE", "1M"), ("QEMU_SET_ENV", "C=3")]).unwrap();
        assert_eq!((l.stack, l.strace, l.program.to_str(), l.args.len()), (32 * 4096, true, Some("prog"), 1));
        assert_eq!(l.set, ["C=3", "A=1", "B=2"].map(OsString::from));
        assert_eq!(line("prog", &[("QEMU_STACK_SIZE", "16M")]).unwrap().stack, 16 << 20);
    }

    #[test]
    fn what_is_said_of_a_fault() {
        assert_eq!(line("-nothing p", &[]).unwrap_err(), "qemu: unknown option 'nothing'\n");
        assert_eq!(line("-E", &[]).unwrap_err(), "qemu: missing argument for option 'E'\n");
        assert_eq!(line("", &[]).unwrap_err(), "qemu: no user program specified\n");
    }
}
