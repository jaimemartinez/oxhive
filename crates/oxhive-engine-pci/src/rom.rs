// Own
// Spec: docs/engine-specs/pcie.md
//! The program that a function has for the firmware: `romfile`, `romsize` and `rombar`, that all of them take.
use oxhive_engine_base::{Opt, Options, Refused};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// What was asked for the ROM of a function.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rom {
    /// The bytes of a file. `None` is what the function has by itself, in [`About::rom`](crate::About::rom); with none in them it has no ROM.
    pub bytes: Option<&'static [u8]>,
    /// How much of the memory of the guest it takes, a power of 2: what it has by itself if it is 0. A machine that moves keeps it, also if its file is another one there.
    pub size: u32,
    /// The guest does not find it.
    pub hidden: bool,
}

pub(crate) const OPTIONS: [Opt; 3] = [
    Opt { name: "romfile", kind: "text", about: "the file of its program for the firmware; empty for none" },
    Opt { name: "romsize", kind: "number", about: "how much of the memory that program takes, a power of 2" },
    Opt { name: "rombar", kind: "number", about: "0: the guest does not find that program" },
];

const MOST: u64 = 32 << 20;
/// Where a file is looked for that is said without a folder: the programs that a machine runs first, and those of its cards.
const FOLDERS: [&str; 3] = ["/usr/share/oxhive/firmware", "/usr/share/qemu", "/usr/share/seabios"];

/// `own` is the file of a function that says one.
pub(crate) fn of(options: &Options, own: Option<&str>) -> Result<Rom, Refused> {
    let size: u32 = options.fitting("romsize")?.unwrap_or(0);
    if size != 0 && (!size.is_power_of_two() || u64::from(size) > MOST) {
        return Err(Refused::new(format!("ROM size {size} is not a power of two, up to 32 MiB")));
    }
    let hidden = matches!(options.text("rombar"), Some("0" | "off"));
    let bytes = match options.text("romfile").or(own).filter(|_| !hidden) {
        None => None,
        Some("") => Some(&[][..]),
        Some(name) => Some(file(name)?),
    };
    if size != 0 && bytes.is_some_and(|b| b.len() > size as usize) {
        return Err(Refused::new(format!("romfile \"{}\" ({} bytes) is too large for ROM size {size}", options.text("romfile").or(own).unwrap_or(""), bytes.map_or(0, <[u8]>::len))));
    }
    Ok(Rom { bytes, size, hidden })
}

/// Where that file is. One that is said without a folder is one of those of the system.
pub fn found(name: &str) -> Option<PathBuf> {
    if name.contains('/') { Some(name.into()) } else { FOLDERS.iter().map(|f| Path::new(f).join(name)).find(|p| p.is_file()) }
}

/// Reads one. Those that are the same are kept once for all the machine, and not given back: there are as many as different programs were asked for.
fn file(name: &str) -> Result<&'static [u8], Refused> {
    static ALL: Mutex<Option<HashMap<Vec<u8>, &'static [u8]>>> = Mutex::new(None);
    let bad = |why: String| Refused::new(format!("romfile={name}: {why}"));
    let at = found(name).ok_or_else(|| bad("there is no such file".into()))?;
    let mut bytes = Vec::new();
    let file = std::fs::File::open(at).map_err(|e| bad(e.to_string()))?;
    if !file.metadata().map_err(|e| bad(e.to_string()))?.is_file() {
        return Err(bad("it is not a file".into()));
    }
    // One more than fits, to know that it does not.
    file.take(MOST + 1).read_to_end(&mut bytes).map_err(|e| bad(e.to_string()))?;
    if bytes.is_empty() || bytes.len() as u64 > MOST {
        return Err(bad("it has nothing, or more than 32 MiB".into()));
    }
    let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
    let all = all.get_or_insert_with(HashMap::new);
    if let Some(have) = all.get(&bytes) {
        return Ok(have);
    }
    let kept: &'static [u8] = Box::leak(bytes.clone().into_boxed_slice());
    all.insert(bytes, kept);
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_asked_for() {
        let with = |all: &[(&str, &str)], own| of(&Options(all.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect()), own);
        let at = std::env::temp_dir().join(format!("oxhive-rom-{}", std::process::id()));
        std::fs::write(&at, [0x55; 3000]).unwrap();
        let name = at.to_str().unwrap();
        assert_eq!(with(&[], None).unwrap(), Rom::default());
        let rom = with(&[("romfile", name), ("romsize", "4096")], None).unwrap();
        assert_eq!((rom.bytes.unwrap().len(), rom.size), (3000, 4096));
        // The same one is kept once.
        assert!(std::ptr::eq(rom.bytes.unwrap(), with(&[], Some(name)).unwrap().bytes.unwrap()));
        assert_eq!(with(&[("romfile", "")], Some(name)).unwrap().bytes, Some(&[][..]));
        assert!(with(&[("rombar", "0")], Some(name)).unwrap().hidden);
        for bad in [[("romfile", name), ("romsize", "2048")], [("romfile", name), ("romsize", "5000")], [("romfile", "/nowhere/rom"), ("romsize", "0")], [("romfile", "/"), ("romsize", "0")], [("romfile", "nothing-with-this-name"), ("romsize", "0")]] {
            assert!(with(&bad, None).is_err(), "{bad:?}");
        }
        std::fs::remove_file(at).unwrap();
    }
}
