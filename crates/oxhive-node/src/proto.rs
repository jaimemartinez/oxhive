//! What is asked and answered: one line of JSON each way, and one question per connection.

use serde::{Deserialize, Serialize};

pub const SOCKET: &str = "/run/oxhive-node/vm.sock";
pub const MAX_QUESTION: u64 = 1 << 10;
pub const MAX_ANSWER: u64 = 8 << 20;
/// The services whose messages can be read. The journal has those of the whole node, which are
/// nobody's business here.
pub const UNITS: [&str; 16] = ["oxhive", "oxhive-box", "oxhive-devices", "oxhive-folders", "oxhive-front", "oxhive-keeper", "oxhive-machines", "oxhive-mirror", "oxhive-net", "oxhive-node", "oxhive-seal", "oxhive-shares", "oxhive-store", "oxhive-trace", "oxhive-update", "oxhive-volumes"];
pub const MAX_LINES: u32 = 5000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Ask {
    /// The drives of the node and how they are.
    Drives {},
    /// The last messages of one of `UNITS`, from old to new.
    Messages { unit: String, lines: u32 },
    /// Whether the kernel killed that process for lack of memory, after those Unix seconds. The answer is a
    /// `Killed` or null, and nothing else of what the kernel says.
    Killed { pid: u32, since: u64 },
}

/// To the service that wraps the key of the encrypted disks with the TPM, which is another one.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum SealAsk {
    /// Whether the node has a TPM that can be used.
    Ready {},
    /// Of 64 hexadecimal digits.
    Seal { key: String },
    Open { blob: String },
}

/// From best to worst, except the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Health {
    /// Its own check and its counters were read, and nothing is wrong in them.
    Good,
    /// It works, but something says that it will not for long.
    Worn,
    Failing,
    /// It could not be read. It is not known to be good or bad.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Nvme,
    Ssd,
    Hdd,
    /// Given by a hypervisor: the real one is somewhere else.
    Virtual,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Drive {
    /// The one of the kernel, which may change after a restart.
    pub name: String,
    /// It does not change: from the serial number, or the name if it has none.
    pub id: String,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub size: u64,
    pub kind: Kind,
    pub health: Health,
    /// Why it is so: what is wrong or, if it is not known, why it could not be read.
    pub why: Vec<String>,
    /// Worth knowing, but nothing to act on.
    pub notes: Vec<String>,
    /// Unix seconds of what is said here; null if it was never read.
    pub read: Option<u64>,
    pub celsius: Option<i64>,
    pub hours: Option<u64>,
    /// Percent of the life that its maker gives it. It can go over 100.
    pub used: Option<u64>,
    pub written: Option<u64>,
    /// Sectors that it replaced, that wait to be replaced, and errors that it could not correct.
    pub replaced: Option<u64>,
    pub waiting: Option<u64>,
    pub errors: Option<u64>,
    /// Folders of the node that are on it, also through partitions, LVM and RAID.
    pub mounts: Vec<String>,
    /// `major:minor` of those, to find out what else is on it.
    pub devices: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Drives {
    pub drives: Vec<Drive>,
    /// Whether smartctl is installed, which reads the drives that are not NVMe.
    pub smartctl: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Unix milliseconds.
    pub at: u64,
    /// As in syslog: 3 or less is an error, 4 a warning.
    pub level: u8,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Killed {
    /// Unix seconds.
    pub at: u64,
    /// It was a limit of some control group, and not the memory of the whole node.
    pub limit: bool,
}

/// `absent`: this module is not there or does not answer. `failed`: it could not find out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", content = "message", rename_all = "lowercase")]
pub enum Fault {
    Absent(String),
    Refused(String),
    Failed(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::Absent(m) | Self::Refused(m) | Self::Failed(m)) = self;
        f.write_str(m)
    }
}

impl std::error::Error for Fault {}

pub type Result<T> = std::result::Result<T, Fault>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_unknown_is_understood() {
        let read = |t: &str| serde_json::from_str::<Ask>(t);
        assert_eq!(read(r#"{"op":"drives"}"#).unwrap(), Ask::Drives {});
        assert!(read(r#"{"op":"messages","unit":"oxhive-net","lines":10}"#).is_ok());
        assert_eq!(read(r#"{"op":"killed","pid":7,"since":9}"#).unwrap(), Ask::Killed { pid: 7, since: 9 });
        for bad in ["", "{}", r#"{"op":"format"}"#, r#"{"op":"drives","device":"/dev/sda"}"#, r#"{"op":"messages","unit":"a"}"#, r#"{"op":"messages","unit":"a","lines":-1}"#] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }
}
