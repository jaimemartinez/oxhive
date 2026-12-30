// Spec: docs/engine-specs/virtio-9p.md
//! What a person says of a share (`-fsdev`), already cut in names and values.
use crate::server::Limits;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    /// All as it is in the host. It needs its privileges.
    Passthrough,
    /// The same, and it does not matter if the owner cannot be given.
    None,
    /// In extended attributes of each file.
    Attributes,
    /// In a folder beside each file.
    Folder,
}
impl Model {
    pub fn is_mapped(self) -> bool {
        matches!(self, Model::Attributes | Model::Folder)
    }
}
/// What to do when there is more than one file system in the folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Several {
    /// The numbers of their files are changed so that no two are the same.
    Remap,
    Forbid,
    Warn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setup {
    pub model: Model,
    pub several: Several,
    /// What is written begins to go to the drive at once.
    pub at_once: bool,
    /// The permissions on the host of the files and the folders of a mapped model.
    pub files: u32,
    pub folders: u32,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { model: Model::Attributes, several: Several::Remap, at_once: false, files: 0o600, folders: 0o700 }
    }
}

#[derive(Clone, Debug)]
pub enum What {
    Memory,
    Folder(PathBuf, Setup),
}
#[derive(Clone, Debug)]
pub struct Asked {
    pub id: String,
    pub limits: Limits,
    pub what: What,
}

/// The option by which its kind goes, that is also the first word.
pub const KIND: &str = "fsdriver";
const BOTH: &[&str] = &["id", KIND, "readonly", "max_xattr"];
const LOCAL: &[&str] = &["path", "security_model", "writeout", "fmode", "dmode", "multidevs"];
/// Those of the limits, after `throttling.`.
const LIMITS: &[&str] = &[
    "bps-total", "bps-read", "bps-write", "iops-total", "iops-read", "iops-write", "bps-total-max", "bps-read-max", "bps-write-max", "iops-total-max", "iops-read-max", "iops-write-max", "bps-total-max-length", "bps-read-max-length",
    "bps-write-max-length", "iops-total-max-length", "iops-read-max-length", "iops-write-max-length", "iops-size",
];
const MODELS: &str = "Valid options are: security_model=[passthrough|mapped-xattr|mapped-file|none]";

/// One that begins with 0 is in eights, and with 0x in sixteens.
fn number(key: &str, text: &str) -> Result<u64, String> {
    let read = match text.strip_prefix('0') {
        Some(rest) if rest.starts_with(['x', 'X']) => u64::from_str_radix(&rest[1..], 16),
        Some(rest) if !rest.is_empty() => u64::from_str_radix(rest, 8),
        _ => text.parse(),
    };
    // `parse` takes a sign.
    read.ok().filter(|_| !text.contains('+')).ok_or_else(|| format!("Parameter '{key}' expects a number"))
}

/// Reads one. Whatever it does not know is refused, and nothing is passed over in silence.
pub fn read(all: &[(String, String)]) -> Result<Asked, String> {
    // The last one counts.
    let get = |key: &str| all.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    let id = get("id").ok_or("fsdev: No id specified")?;
    let kind = get(KIND).ok_or("fsdev: No fsdriver specified")?;
    let own = match kind {
        "local" => LOCAL,
        "synth" => &[],
        _ => return Err(format!("fsdev: fsdriver {kind} not found")),
    };
    for (key, _) in all {
        let limit = key.strip_prefix("throttling.").is_some_and(|k| LIMITS.contains(&k));
        if !(limit || BOTH.contains(&key.as_str()) || LOCAL.contains(&key.as_str())) {
            return Err(format!("Invalid parameter '{key}'"));
        }
        if limit && kind == "local" {
            return Err(format!("'{key}': a limit for a folder is not there yet"));
        }
        if limit || !BOTH.contains(&key.as_str()) && !own.contains(&key.as_str()) {
            return Err(format!("'{key}' is invalid for fsdriver '{kind}'"));
        }
    }
    let read_only = match get("readonly") {
        None | Some("off" | "no" | "false" | "n") => false,
        Some("on" | "yes" | "true" | "y") => true,
        Some(_) => return Err("Parameter 'readonly' expects 'on' or 'off'".into()),
    };
    let attributes = match get("max_xattr") {
        None => Limits::default().attributes,
        Some(t) => u32::try_from(number("max_xattr", t)?).map_err(|_| format!("max_xattr value '{t}' too large"))?,
    };
    let limits = Limits { read_only, attributes };
    if kind == "synth" {
        return Ok(Asked { id: id.into(), limits, what: What::Memory });
    }
    let model = match get("security_model") {
        Some("passthrough") => Model::Passthrough,
        Some("mapped" | "mapped-xattr") => Model::Attributes,
        Some("mapped-file") => Model::Folder,
        Some("none") => Model::None,
        Some(other) => return Err(format!("invalid security_model property '{other}'\n{MODELS}")),
        None => return Err(format!("security_model property not set\n{MODELS}")),
    };
    let several = match get("multidevs") {
        None | Some("remap") => Several::Remap,
        Some("forbid") => Several::Forbid,
        Some("warn") => Several::Warn,
        Some(other) => return Err(format!("invalid multidevs property '{other}'\nValid options are: multidevs=[remap|forbid|warn]")),
    };
    let path = get("path").ok_or("path property not set")?;
    let permissions = |key: &str, others: u32| match get(key) {
        None => Ok(others),
        Some(_) if !model.is_mapped() => Err(format!("{key} is only valid for mapped security modes")),
        Some(t) => number(key, t).map(|n| n as u32 & 0o777),
    };
    let (files, folders) = (permissions("fmode", 0o600)?, permissions("dmode", 0o700)?);
    let at_once = match get("writeout") {
        None => false,
        Some("immediate") => true,
        Some(other) => return Err(format!("invalid writeout property '{other}'\nValid options are: writeout=immediate")),
    };
    Ok(Asked { id: id.into(), limits, what: What::Folder(path.into(), Setup { model, several, at_once, files, folders }) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> Result<Asked, String> {
        read(&text.split(',').map(|o| o.split_once('=').unwrap()).map(|(k, v)| (k.into(), v.into())).collect::<Vec<_>>())
    }

    #[test]
    fn a_folder_with_all_that_it_can_say() {
        let a = said("fsdriver=local,id=a,path=/srv/x,security_model=mapped-file,readonly=on,max_xattr=0,writeout=immediate,fmode=0644,dmode=0x1ed,multidevs=warn").unwrap();
        assert_eq!((a.id.as_str(), a.limits.read_only, a.limits.attributes), ("a", true, 0));
        let What::Folder(path, setup) = a.what else { panic!() };
        assert_eq!(path.to_str(), Some("/srv/x"));
        assert_eq!(setup, Setup { model: Model::Folder, several: Several::Warn, at_once: true, files: 0o644, folders: 0o755 });
        let a = said("fsdriver=local,id=a,path=/,security_model=mapped").unwrap();
        assert!(matches!(a.what, What::Folder(_, s) if s == Setup::default()) && !a.limits.read_only && a.limits.attributes == 1024);
        assert!(matches!(said("fsdriver=synth,id=a").unwrap().what, What::Memory));
    }

    #[test]
    fn each_refusal_has_its_sentence() {
        let hint = "\nValid options are: security_model=[passthrough|mapped-xattr|mapped-file|none]";
        for (text, why) in [
            ("fsdriver=local", "fsdev: No id specified".into()),
            ("id=a", "fsdev: No fsdriver specified".into()),
            ("id=a,fsdriver=proxy", "fsdev: fsdriver proxy not found".into()),
            ("id=a,fsdriver=synth,path=/", "'path' is invalid for fsdriver 'synth'".into()),
            ("id=a,fsdriver=synth,throttling.bps-total=1", "'throttling.bps-total' is invalid for fsdriver 'synth'".into()),
            ("id=a,fsdriver=synth,what=1", "Invalid parameter 'what'".into()),
            ("id=a,fsdriver=local,path=/", format!("security_model property not set{hint}")),
            ("id=a,fsdriver=local,path=/,security_model=all", format!("invalid security_model property 'all'{hint}")),
            ("id=a,fsdriver=local,path=/,security_model=none,multidevs=x", "invalid multidevs property 'x'\nValid options are: multidevs=[remap|forbid|warn]".into()),
            ("id=a,fsdriver=local,security_model=none", "path property not set".into()),
            ("id=a,fsdriver=local,path=/,security_model=none,fmode=0600", "fmode is only valid for mapped security modes".into()),
            ("id=a,fsdriver=local,path=/,security_model=passthrough,dmode=0600", "dmode is only valid for mapped security modes".into()),
            // They are looked at in this order.
            ("id=a,fsdriver=local,max_xattr=4294967296", "max_xattr value '4294967296' too large".into()),
            ("id=a,fsdriver=local,path=/,security_model=none,writeout=later", "invalid writeout property 'later'\nValid options are: writeout=immediate".into()),
            ("id=a,fsdriver=local,path=/,security_model=mapped,fmode=+7", "Parameter 'fmode' expects a number".into()),
            ("id=a,fsdriver=local,path=/,security_model=mapped,fmode=089", "Parameter 'fmode' expects a number".into()),
        ] {
            assert_eq!(said(text).unwrap_err(), why, "{text}");
        }
    }
}
