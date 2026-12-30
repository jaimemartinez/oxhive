//! Remote access: the phones and laptops of people, and what each one is let into. The design is in
//! docs/NETWORKS-ACCESS.md.
//!
//! Only public keys are here: the private one is made by the device or its browser, and never
//! arrives. `oxhive-net` lets in what it is told and nothing else, and what it is told comes from
//! the users as they are at that moment: nothing here gives access by itself.

use crate::error::{Error, Result};
use crate::manager::write_atomic;
use crate::networks::Net;
use crate::tasks::now;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::Notify;

const DAY: u64 = 86400;
/// Without entering the page for so long, the devices wait until their owner does.
pub const IDLE_DAYS: u64 = 30;
/// Of those who enter with a provider that cannot be asked whether they still work there.
pub const COMPANY_DAYS: u64 = 7;
/// Of those of a directory, without it saying that they are still there.
pub const UNCONFIRMED_SECS: u64 = 3600;
const MOST: usize = 10;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteAccess {
    pub on: bool,
    /// Where the devices find this node from outside: a name or an address.
    pub address: String,
    /// UDP. The same number has to arrive here through the router, if there is one.
    pub port: u16,
    /// Addresses of the devices, which only they use.
    pub range: String,
}

impl Default for RemoteAccess {
    fn default() -> Self {
        Self { on: false, address: String::new(), port: 14794, range: "10.213.0.0/20".into() }
    }
}

impl RemoteAccess {
    /// The first address and how many there are.
    fn block(&self) -> Option<(u32, u32)> {
        let (base, len) = self.range.split_once('/')?;
        let (base, len): (Ipv4Addr, u32) = (base.parse().ok()?, len.parse().ok()?);
        let size = 1u32.checked_shl(32u32.checked_sub(len)?)?;
        ((16..=28).contains(&len) && base.is_private() && u32::from(base) % size == 0).then_some((u32::from(base), size))
    }

    pub fn check(&self) -> Result<()> {
        let a = self.address.as_str();
        let name = !a.is_empty() && a.len() <= 253 && a.split('.').all(|l| (1..=63).contains(&l.len()) && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') && !l.starts_with('-') && !l.ends_with('-'));
        if !(name || a.parse::<std::net::Ipv6Addr>().is_ok() || a.is_empty() && !self.on) {
            return Err(Error::bad("Write the name or the address by which the devices find this node from outside, without the port"));
        }
        if self.port < 1024 {
            return Err(Error::bad("The port has to be between 1024 and 65535"));
        }
        if self.block().is_none() {
            return Err(Error::bad("The addresses of the devices have to be a private block between /16 and /28, like 10.213.0.0/20"));
        }
        Ok(())
    }

    pub fn endpoint(&self) -> String {
        if self.address.contains(':') { format!("[{}]:{}", self.address, self.port) } else { format!("{}:{}", self.address, self.port) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonalDevice {
    pub id: String,
    pub name: String,
    /// In base64, as every program for this writes it.
    pub key: String,
    pub address: Ipv4Addr,
    pub created: u64,
    /// The networks that it was told to look for here. It does not learn of a new one by itself.
    pub networks: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceOwner {
    /// Which user it was, and with which password: of another one with the same name these are not.
    pub mark: String,
    /// When they last entered the page.
    pub entered: u64,
    /// When their directory last said that they are still there.
    #[serde(default)]
    pub confirmed: u64,
    pub devices: Vec<PersonalDevice>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceFile {
    pub settings: RemoteAccess,
    /// Offset of the last address that was given, so that one that is free waits for its turn.
    pub last: u32,
    pub people: BTreeMap<String, DeviceOwner>,
}

/// How the user signs in, which is how it can be known that they still may.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kin {
    Local,
    Directory,
    Provider,
}

impl DeviceOwner {
    /// Why their devices wait, if they do.
    pub fn waits(&self, kin: Kin, now: u64) -> Option<String> {
        let days = if kin == Kin::Provider { COMPANY_DAYS } else { IDLE_DAYS };
        if now >= self.entered + days * DAY {
            return Some(format!("Its owner has not entered this page for {days} days"));
        }
        if kin == Kin::Directory && now >= self.confirmed + UNCONFIRMED_SECS {
            return Some("The directory does not confirm its owner now".into());
        }
        None
    }
}

/// The file, and whoever waits for it to change.
pub struct Devices {
    path: PathBuf,
    pub file: DeviceFile,
    pub changed: Arc<Notify>,
}

impl Devices {
    pub fn load(data: &Path) -> anyhow::Result<Self> {
        let path = data.join("vpn.json");
        let file = match std::fs::read(&path) {
            // A damaged one lets nobody in, and stops nothing else.
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                eprintln!("Warning: remote access is off, because {} cannot be read: {e}", path.display());
                let _ = std::fs::rename(&path, path.with_extension("damaged"));
                DeviceFile::default()
            }),
            Err(e) if e.kind() == ErrorKind::NotFound => DeviceFile::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { path, file, changed: Default::default() })
    }

    /// Either it is on disk or it did not happen.
    pub fn edit<T>(&mut self, f: impl FnOnce(&mut DeviceFile) -> Result<T>) -> Result<T> {
        let mut next = self.file.clone();
        let out = f(&mut next)?;
        if next != self.file {
            write_atomic(&self.path, &serde_json::to_vec_pretty(&next)?)?;
            self.file = next;
        }
        self.changed.notify_one();
        Ok(out)
    }

    /// All the devices of somebody, before the name can be of somebody else.
    pub fn forget(&mut self, name: &str) -> Result<()> {
        if self.file.people.contains_key(name) {
            self.edit(|f| Ok(f.people.remove(name)))?;
        }
        Ok(())
    }

    /// Something that is only a date does not stop what was being done.
    pub fn touch(&mut self, name: &str, f: impl FnOnce(&mut DeviceOwner)) {
        if self.file.people.contains_key(name)
            && let Err(e) = self.edit(|all| {
                if let Some(o) = all.people.get_mut(name) {
                    f(o);
                }
                Ok(())
            })
        {
            eprintln!("Warning: could not write down when {name} was last seen: {}", e.message);
        }
    }
}

/// A public key as it is written by people, checked.
pub fn read_key(text: &str) -> Result<[u8; 32]> {
    let key = BASE64.decode(text.trim()).ok().and_then(|k| <[u8; 32]>::try_from(k).ok());
    key.filter(|k| *k != [0; 32]).ok_or_else(|| Error::bad("That is not the public key of a device: it has 44 characters and ends in ="))
}

/// The same in the way that `oxhive-net` writes them.
fn hex(key: &str) -> String {
    BASE64.decode(key).unwrap_or_default().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(key: &str) -> Option<String> {
    let b: Option<Vec<u8>> = (0..key.len()).step_by(2).map(|i| u8::from_str_radix(key.get(i..i + 2)?, 16).ok()).collect();
    b.filter(|b| b.len() == 32).map(|b| BASE64.encode(b))
}

/// What is asked for a new device.
pub struct Wanted<'a> {
    pub name: &'a str,
    /// Public, in base64.
    pub key: &'a str,
    pub networks: BTreeMap<String, Vec<String>>,
}

impl DeviceFile {
    pub fn add(&mut self, owner: &str, mark: &str, id: String, wanted: Wanted) -> Result<PersonalDevice> {
        let Wanted { name, key, networks } = wanted;
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
            return Err(Error::bad("Name the device, with up to 40 characters"));
        }
        let key = BASE64.encode(read_key(key)?);
        if self.people.get(owner).is_some_and(|p| p.mark != mark) {
            self.people.remove(owner);
        }
        let all = || self.people.values().flat_map(|p| &p.devices);
        if all().any(|d| d.key == key) {
            return Err(Error::conflict("A device with that key is already here"));
        }
        let (base, size) = self.settings.block().ok_or_else(|| Error::conflict("Remote access is not set up on this node"))?;
        let used: BTreeSet<u32> = all().map(|d| u32::from(d.address)).collect();
        // The first one and the last are not of anybody, as in any network.
        let turn = (1..size).map(|i| (self.last + i) % size).find(|n| (2..size - 1).contains(n) && !used.contains(&(base + n)));
        let offset = turn.ok_or_else(|| Error::conflict("There are no addresses left for more devices"))?;
        let device = PersonalDevice { id, name: name.into(), key, address: (base + offset).into(), created: now(), networks };
        let p = self.people.entry(owner.into()).or_insert_with(|| DeviceOwner { mark: mark.into(), entered: now(), confirmed: now(), devices: vec![] });
        if p.devices.iter().any(|d| d.name == device.name) {
            return Err(Error::conflict("You already have a device with that name"));
        }
        if p.devices.len() >= MOST {
            return Err(Error::conflict(format!("At most {MOST} devices: remove one first")));
        }
        p.devices.push(device.clone());
        self.last = offset;
        Ok(device)
    }

    pub fn remove(&mut self, owner: &str, id: &str) -> Result<String> {
        let missing = || Error::not_found("That device does not exist");
        let p = self.people.get_mut(owner).ok_or_else(missing)?;
        let at = p.devices.iter().position(|d| d.id == id).ok_or_else(missing)?;
        let name = p.devices.remove(at).name;
        if p.devices.is_empty() {
            self.people.remove(owner);
        }
        Ok(name)
    }

    /// With other addresses, what the devices have written would be wrong.
    pub fn set(&mut self, to: RemoteAccess) -> Result<()> {
        to.check()?;
        if to.range != self.settings.range && !self.people.is_empty() {
            return Err(Error::conflict("The addresses of the devices cannot change while there are devices: each one has its own written in it"));
        }
        self.settings = to;
        Ok(())
    }
}

// ---- What the network module is told ----

/// The last thing that was asked of it, and what it said.
#[derive(Clone)]
struct Told {
    ask: Value,
    /// When it answered.
    at: Instant,
    answer: std::result::Result<Value, String>,
}

#[derive(Default)]
pub struct Gate {
    turn: tokio::sync::Mutex<()>,
    last: Mutex<Option<Told>>,
}

impl Gate {
    /// The last answer. Nothing if it was never asked.
    pub fn last(&self) -> Option<std::result::Result<Value, String>> {
        self.last.lock().unwrap().as_ref().map(|t| t.answer.clone())
    }

    /// Tells it what there is now. `wanted` is looked at in its turn, so that something older never
    /// arrives after something newer.
    pub async fn tell(&self, net: Option<Net>, wanted: impl FnOnce() -> Option<Value>) -> std::result::Result<Value, String> {
        let since = Instant::now();
        let _turn = self.turn.lock().await;
        let Some(ask) = wanted() else { return Ok(Value::Null) };
        let known = self.last.lock().unwrap().clone();
        // Turned off, it stays so by itself. And whoever waited while another one asked for the same
        // has its answer: each change is told by its request and by the loop.
        if let Some(Told { ask: before, at, answer: Ok(answer) }) = &known
            && (ask["on"] == false || *at >= since)
            && *before == ask
        {
            return Ok(answer.clone());
        }
        let answer = match net {
            None => Err("The network module is not configured on this node".into()),
            Some(net) => net.call("PUT", "/v1/vm/door", &ask, 60).await.map_err(|e| {
                if e.status.as_u16() == 404 { "The network module of this node is of an earlier version, without remote access: update it and restart it".into() } else { e.message }
            }),
        };
        *self.last.lock().unwrap() = Some(Told { ask, at: Instant::now(), answer: answer.clone() });
        answer
    }
}

pub fn ask(settings: &RemoteAccess, devices: &[(&PersonalDevice, BTreeSet<u32>)]) -> Value {
    let list: Vec<_> = devices.iter().map(|(d, machines)| json!({ "key": hex(&d.key), "address": d.address, "machines": machines })).collect();
    json!({ "on": settings.on, "port": settings.port, "range": settings.range, "devices": if settings.on { list } else { vec![] } })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> String {
        BASE64.encode([n; 32])
    }

    #[test]
    fn addresses_are_of_one_device_and_wait_before_they_are_used_again() {
        let mut f = DeviceFile { settings: RemoteAccess { range: "10.9.0.0/28".into(), ..Default::default() }, ..Default::default() };
        let add = |f: &mut DeviceFile, who: &str, n: u8| f.add(who, "m", n.to_string(), Wanted { name: &format!("d{n}"), key: &key(n), networks: Default::default() }).map(|d| d.address.octets()[3]);
        assert_eq!((add(&mut f, "ana", 1).unwrap(), add(&mut f, "eva", 2).unwrap()), (2, 3));
        assert_eq!(f.remove("eva", "2").unwrap(), "d2");
        assert!(!f.people.contains_key("eva") && f.remove("eva", "2").is_err());
        assert_eq!(add(&mut f, "eva", 3).unwrap(), 4, "not the one that somebody else had a moment ago");
        assert!(add(&mut f, "eva", 1).is_err(), "the same key");
        let more: Vec<_> = (4..=13).map(|n| add(&mut f, if n % 2 == 0 { "ana" } else { "eva" }, n).unwrap()).collect();
        assert_eq!(more, (5..=14).collect::<Vec<u8>>());
        assert_eq!(add(&mut f, "ana", 39).unwrap(), 3, "now it is its turn");
        assert!(add(&mut f, "ana", 40).unwrap_err().message.contains("no addresses left"));
        // With another password, or of somebody else, those from before are gone.
        f.add("ana", "other", "x".into(), Wanted { name: "new", key: &key(50), networks: Default::default() }).unwrap();
        assert_eq!(f.people["ana"].devices.len(), 1);
    }

    #[test]
    fn what_is_wrong_is_refused() {
        for bad in ["", "x", &BASE64.encode([1; 31]), &key(0)] {
            assert!(read_key(bad).is_err(), "{bad}");
        }
        assert_eq!(from_hex(&hex(&key(7))).unwrap(), key(7));
        let with = |address: &str, port, range: &str| RemoteAccess { on: true, address: address.into(), port, range: range.into() }.check().is_ok();
        assert!(with("vpn.example.com", 14794, "10.213.0.0/20") && with("192.0.2.1", 51820, "192.168.8.0/24") && with("2001:db8::1", 14794, "10.213.0.0/20"));
        for (a, p, r) in [("", 14794, "10.213.0.0/20"), ("a b", 14794, "10.213.0.0/20"), ("a:1", 14794, "10.213.0.0/20"), ("a\nb", 14794, "10.213.0.0/20"), ("a", 80, "10.213.0.0/20"), ("a", 14794, "8.8.0.0/20"), ("a", 14794, "10.213.0.1/20"), ("a", 14794, "10.0.0.0/8"), ("a", 14794, "10.213.0.0/99")] {
            assert!(!with(a, p, r), "{a} {p} {r}");
        }
        assert_eq!(RemoteAccess { address: "2001:db8::1".into(), ..Default::default() }.endpoint(), "[2001:db8::1]:14794");
    }

    #[test]
    fn devices_wait_when_nobody_answers_for_their_owner() {
        let at = 1_000_000_000;
        let o = |entered, confirmed| DeviceOwner { mark: "m".into(), entered, confirmed, devices: vec![] };
        assert!(o(at - 29 * DAY, 0).waits(Kin::Local, at).is_none() && o(at - 30 * DAY, at).waits(Kin::Local, at).is_some());
        assert!(o(at - 6 * DAY, 0).waits(Kin::Provider, at).is_none() && o(at - 7 * DAY, 0).waits(Kin::Provider, at).is_some());
        assert!(o(at, at - 3599).waits(Kin::Directory, at).is_none() && o(at, at - 3600).waits(Kin::Directory, at).unwrap().contains("directory"));
    }
}
