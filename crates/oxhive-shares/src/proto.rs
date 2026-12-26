//! What is asked and answered: one line of JSON each way, and one question per connection.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const SOCKET: &str = "/run/oxhive-shares/vm.sock";
pub const MAX_QUESTION: u64 = 8 << 10;
pub const MAX_ANSWER: u64 = 1 << 20;

/// It is never shown, nor written in a message by mistake.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("(hidden)")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum What {
    /// NFS 4, whose locks are seen by every computer without other services.
    Nfs { server: String, path: String },
    /// SMB 3. `share` may go on with folders inside it.
    Smb {
        server: String,
        share: String,
        user: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        domain: String,
    },
    /// A drive of blocks, for one node at a time. The user is that of CHAP, if it asks for one.
    Iscsi {
        server: String,
        #[serde(default = "iscsi_port")]
        port: u16,
        target: String,
        #[serde(default)]
        lun: u16,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        user: String,
    },
    /// The same, with NVMe over TCP.
    Nvme {
        server: String,
        #[serde(default = "nvme_port")]
        port: u16,
        nqn: String,
        #[serde(default = "first_space")]
        space: u32,
    },
}

fn iscsi_port() -> u16 {
    3260
}

fn nvme_port() -> u16 {
    4420
}

fn first_space() -> u32 {
    1
}

/// What is in a drive of blocks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Holds {
    /// Zeros wherever it was looked at: both ends and some places in between.
    Nothing {},
    /// Prepared by Oxhive. With `node`, that one has it mounted or did not leave it well, and to take it the kernel looks for up to
    /// `wait` seconds at whether it still writes.
    Ours { node: Option<String>, wait: u64 },
    Other { what: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub bytes: u64,
    pub holds: Holds,
    /// Whether its server says that it confirms what is only in its memory.
    #[serde(default)]
    pub cache: Option<bool>,
    /// Of what was read. To erase it, it has to be given back, and what is there has to be still the same.
    pub seal: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub enum Ask {
    /// All of them, without asking any server.
    Look {},
    /// Connects it and keeps it connected from then on. With the name of one that is there, it changes its password.
    Connect {
        name: String,
        what: What,
        password: Option<Secret>,
        /// The seal of what somebody saw in a drive of blocks and agreed to lose.
        #[serde(default)]
        erase: Option<String>,
        /// Although another node did not leave it well: somebody made sure that it is off.
        #[serde(default)]
        take: bool,
    },
    /// What is in a drive of blocks, without changing it. It does not stay connected.
    Examine { what: What, password: Option<Secret> },
    /// `force` leaves behind a server that does not answer, with whatever was still open there.
    Disconnect {
        name: String,
        force: bool,
        /// Somebody said that its server loses nothing of what it confirms, so it does not matter that it went away.
        #[serde(default)]
        keeps: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// It is mounted. Whether its server answers now is for whoever uses it to see.
    Connected,
    /// It is tried again and again.
    Waiting,
    /// Being connected, changed or disconnected now, for as long as its server takes and no more than a limit.
    Changing,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Share {
    pub name: String,
    pub what: What,
    pub folder: PathBuf,
    pub state: State,
    pub problem: Option<String>,
    /// The last time that its server went away and came back, in seconds since 1970.
    #[serde(default)]
    pub broke: Option<u64>,
    /// Whether its server says that it confirms what is only in its memory. None if it does not say it.
    #[serde(default)]
    pub cache: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shares {
    /// The number of the user that writes there: an NFS server knows it by it.
    pub uid: u32,
    pub shares: Vec<Share>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    /// The question makes no sense or is not allowed.
    Refused,
    Missing,
    /// The server does not answer, or this module does not.
    Absent,
    /// Something has files open there.
    Busy,
    /// It left, but its server had gone away and come back since it was connected.
    Unsure,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fault {
    pub why: Why,
    pub message: String,
}

impl Fault {
    pub fn new(why: Why, message: impl Into<String>) -> Self {
        Self { why, message: message.into() }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Fault {}

pub type Result<T> = std::result::Result<T, Fault>;

/// The same as the name of a storage location, which it will be.
pub fn is_name(name: &str) -> bool {
    (1..=32).contains(&name.len()) && name.as_bytes()[0].is_ascii_alphanumeric() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn is_server(s: &str) -> bool {
    if s.contains(':') {
        return s.parse::<std::net::Ipv6Addr>().is_ok();
    }
    (1..=253).contains(&s.len()) && s.split('.').all(|p| (1..=63).contains(&p.len()) && !p.starts_with('-') && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)))
}

/// Folders with a name, without going up or anything that is not text.
fn are_folders(path: &str) -> bool {
    path.len() <= 1000 && !path.contains(|c: char| c.is_control() || c == '\\') && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// Names of targets. They go to a program and to the kernel, in a list with commas.
fn is_code(s: &str) -> bool {
    s.len() <= 223 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b".:-_".contains(&b))
}

fn is_person(s: &str, max: usize) -> bool {
    s.len() <= max && !s.contains(|c: char| c.is_control() || "\\/\"[]:|<>+=;,?*".contains(c))
}

impl What {
    pub fn check(&self) -> Result<()> {
        let no = |m: &str| Err(Fault::new(Why::Refused, m));
        let (Self::Nfs { server, .. } | Self::Smb { server, .. } | Self::Iscsi { server, .. } | Self::Nvme { server, .. }) = self;
        if !is_server(server) {
            return no("write the name or the address of the server, without anything else");
        }
        match self {
            Self::Nfs { path, .. } if path != "/" && !path.strip_prefix('/').is_some_and(are_folders) => no("write the complete path of the folder in the server, such as /export/machines"),
            Self::Smb { share, .. } if !are_folders(share) => no("write the name of the shared folder, without the server"),
            Self::Smb { user, domain, .. } if user.is_empty() || !is_person(user, 104) || !is_person(domain, 253) => no("write the user, and its domain apart"),
            Self::Iscsi { target, .. } if !["iqn.", "eui.", "naa."].iter().any(|p| target.starts_with(p)) || !is_code(target) => no("write the name of the target, such as iqn.2024-01.com.example:machines"),
            Self::Iscsi { user, .. } if !is_person(user, 104) => no("that user cannot be used"),
            Self::Nvme { nqn, .. } if !nqn.starts_with("nqn.") || !is_code(nqn) => no("write the name of the drive, such as nqn.2024-01.com.example:machines"),
            Self::Iscsi { port: 0, .. } | Self::Nvme { port: 0, .. } => no("that port does not exist"),
            _ => Ok(()),
        }
    }

    /// How the kernel and everybody else call it.
    pub fn source(&self) -> String {
        let bare = |s: &str| if s.contains(':') { format!("[{s}]") } else { s.to_string() };
        match self {
            Self::Nfs { server, path } => format!("{}:{path}", bare(server)),
            // With the brackets the kernel would look for a server of that name.
            Self::Smb { server, share, .. } => format!("//{server}/{share}"),
            // The same drive, by whatever address it is reached.
            Self::Iscsi { target, lun, .. } => format!("{target}/{lun}"),
            Self::Nvme { nqn, space, .. } => format!("{nqn}/{space}"),
        }
    }

    pub fn server(&self) -> (&str, u16) {
        match self {
            Self::Nfs { server, .. } => (server, 2049),
            Self::Smb { server, .. } => (server, 445),
            Self::Iscsi { server, port, .. } | Self::Nvme { server, port, .. } => (server, *port),
        }
    }

    pub fn is_blocks(&self) -> bool {
        matches!(self, Self::Iscsi { .. } | Self::Nvme { .. })
    }
}

pub fn check_password(p: &Secret) -> Result<()> {
    if p.0.is_empty() || p.0.len() > 256 || p.0.contains(['\0', '\n', '\r']) {
        return Err(Fault::new(Why::Refused, "the password is empty, too long or has a line break"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nfs(server: &str, path: &str) -> What {
        What::Nfs { server: server.into(), path: path.into() }
    }

    fn smb(share: &str, user: &str) -> What {
        What::Smb { server: "nas".into(), share: share.into(), user: user.into(), domain: String::new() }
    }

    #[test]
    fn only_what_makes_sense_is_asked_of_the_kernel() {
        for good in [nfs("nas.example.com", "/export/vm"), nfs("192.0.2.5", "/"), nfs("2001:db8::5", "/a b"), smb("machines", "ana"), smb("machines/oxhive", "ana@example.com")] {
            good.check().unwrap();
        }
        for bad in [nfs("", "/x"), nfs("-o", "/x"), nfs("nas,ro", "/x"), nfs("nas:/x", "/x"), nfs("a b", "/x"), nfs("nas", ""), nfs("nas", "x"), nfs("nas", "/x/../y"), nfs("nas", "/x\ny"), nfs("nas", "//x"), nfs("nas", "/x/"),
            smb("", "ana"), smb("/machines", "ana"), smb("a\\b", "ana"), smb("../x", "ana"), smb("machines", ""), smb("machines", "ana,pass=x"), smb("machines", "DOM\\ana")] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
        let block = |target: &str, user: &str| What::Iscsi { server: "nas".into(), port: 3260, target: target.into(), lun: 0, user: user.into() };
        block("iqn.2024-01.com.example:vm", "").check().unwrap();
        for (t, u) in [("--logout", ""), ("iqn.x y", ""), ("iqn.x/../y", ""), ("iqn.x", "a\nb"), ("", "")] {
            assert!(block(t, u).check().is_err(), "{t} {u}");
        }
        assert!(What::Nvme { server: "nas".into(), port: 4420, nqn: "nqn.x,hostnqn=y".into(), space: 1 }.check().is_err());
        assert_eq!(nfs("2001:db8::5", "/x").source(), "[2001:db8::5]:/x");
        assert_eq!(smb("m/x", "a").source(), "//nas/m/x");
        assert!(is_name("nas-1") && !is_name(".x") && !is_name("a/b") && !is_name("") && !is_name(&"a".repeat(33)));
    }

    #[test]
    fn a_password_is_never_shown() {
        let ask = Ask::Connect { name: "nas".into(), what: smb("m", "ana"), password: Some(Secret("hunter2".into())), erase: None, take: false };
        assert!(!format!("{ask:?}").contains("hunter2"));
        // Nor is there a place for it in what is answered.
        let s = Share { name: "nas".into(), what: smb("m", "ana"), folder: "/x".into(), state: State::Waiting, problem: None, broke: None, cache: None };
        assert!(!serde_json::to_string(&s).unwrap().contains("password"));
        for bad in [r#"{"op":"look","x":1}"#, r#"{"op":"connect","name":"a","what":{"kind":"nfs","server":"n","path":"/","options":"suid"},"password":null}"#, r#"{"op":"mount"}"#] {
            assert!(serde_json::from_str::<Ask>(bad).is_err(), "{bad}");
        }
    }
}
