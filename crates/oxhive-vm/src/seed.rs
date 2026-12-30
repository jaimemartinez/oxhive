//! Initial guest configuration, read by cloud-init from a small disc (NoCloud).
//!
//! The documents are written as JSON, which is also YAML: every value travels inside a quoted
//! string, so none can add keys. The values are checked on top of that.

use crate::error::{Error, Result};
use crate::model::{Network, Vm};
use crate::networks::Answers;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha_crypt::{Algorithm, Params, PasswordHasher, ShaCrypt};
use std::net::IpAddr;

/// Whoever becomes root in the guest can read the hash, so guessing must be slow.
const ROUNDS: u32 = 100_000;
const KEY_TYPES: [&str; 7] = [
    "ssh-ed25519", "ssh-rsa", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521",
    "sk-ssh-ed25519@openssh.com", "sk-ecdsa-sha2-nistp256@openssh.com",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
pub enum Address {
    #[default]
    Dhcp,
    Static {
        /// With its prefix length: `192.0.2.10/24`.
        address: String,
        #[serde(default)]
        gateway: Option<IpAddr>,
        #[serde(default)]
        dns: Vec<IpAddr>,
    },
}

/// For which processor the programs of a system are, when it is not that of its kernel. See `guest-arm.sh`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Programs {
    Arm64,
    /// ARM of 32 bits, version 7.
    Armhf,
}

impl Programs {
    /// As Debian calls it.
    fn name(self) -> &'static str {
        match self {
            Self::Arm64 => "arm64",
            Self::Armhf => "armhf",
        }
    }
}

/// As stored with the machine.
#[derive(Clone, Serialize, Deserialize)]
pub struct Guest {
    /// cloud-init configures the system again when this changes.
    instance_id: String,
    pub hostname: String,
    user: String,
    ssh_keys: Vec<String>,
    /// In crypt format; the password itself is never kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password_hash: Option<String>,
    pub network: Address,
    /// cloud-init installs the QEMU agent. Those from before it could be chosen go without it.
    #[serde(default)]
    agent: bool,
    /// The guest looks at its cards again on each start. In one from before that, its files may have been
    /// changed by hand since, and they would be lost.
    #[serde(default)]
    follows: bool,
    /// Its cards ask for their address as themselves, and not as the system that is in the disk, which a copy
    /// has the same. One from before that goes on as it was: it would be given another address.
    #[serde(default)]
    as_cards: bool,
    /// How its cards were set up the last time that it started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cards: Option<Value>,
    /// Its first start makes the system again for that processor, and keeps a kernel of the node's own kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    programs: Option<Programs>,
    /// With compilers of the node's own kind, which write programs for that processor.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    compiler: bool,
}

impl Guest {
    /// The address that its first card was given, if it is always the same one.
    pub fn fixed_v4(&self) -> Option<std::net::Ipv4Addr> {
        let Address::Static { address, .. } = &self.network else { return None };
        address.split('/').next()?.parse().ok()
    }
}

impl std::fmt::Debug for Guest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.view())
    }
}

/// As requested. Without Debug, so that the password cannot end up in a log.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewGuest {
    hostname: String,
    user: String,
    #[serde(default)]
    ssh_keys: Vec<String>,
    /// Absent, the one already set is kept; empty, it is removed.
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    network: Address,
    #[serde(default = "yes")]
    agent: bool,
    /// Only for the systems that are known to work: see `arm_linux.rs`.
    #[serde(skip)]
    programs: Option<Programs>,
    #[serde(skip)]
    compiler: bool,
}

fn yes() -> bool {
    true
}

fn new_instance() -> anyhow::Result<String> {
    Ok(format!("oxhive-{}", crate::auth::random_hex(12)?))
}

fn is_hostname(s: &str) -> bool {
    let label = |l: &str| {
        (1..=63).contains(&l.len()) && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !l.starts_with('-') && !l.ends_with('-')
    };
    s.len() <= 253 && s.split('.').all(label)
}

/// The closest valid host name: machine names allow a little more.
pub fn hostname_from(name: &str) -> String {
    let labels = name.split('.').map(|l| l.replace('_', "-").trim_matches('-').to_string());
    let host = labels.filter(|l| !l.is_empty()).collect::<Vec<_>>().join(".");
    if host.is_empty() { "machine".into() } else { host }
}

pub fn check_key(key: &str) -> Result<()> {
    let mut parts = key.splitn(3, ' ');
    let (kind, data, comment) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    // Options such as command="…" go before the type, so they are refused too.
    let good = key.len() <= 16 * 1024
        && KEY_TYPES.contains(&kind)
        && data.len() >= 40
        && data.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
        && comment.chars().all(|c| c.is_alphanumeric() || c == ' ' || c.is_ascii_graphic());
    if good { Ok(()) } else { Err(Error::bad("Invalid SSH public key: paste one whole line of a .pub file for each key")) }
}

impl Address {
    fn validate(&self) -> Result<()> {
        let Address::Static { gateway, dns, .. } = self else { return Ok(()) };
        let ip = self.ip().ok_or_else(|| Error::bad("The address must include its prefix length, such as 192.0.2.10/24"))?;
        let usable = |ip: &IpAddr| !(ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() || ip.to_string() == "255.255.255.255");
        if !usable(&ip) || !gateway.iter().chain(dns).all(usable) {
            return Err(Error::bad("That network address cannot be given to a machine"));
        }
        if gateway.is_some_and(|g| g == ip || g.is_ipv4() != ip.is_ipv4()) {
            return Err(Error::bad("The gateway must be another address of the same kind"));
        }
        if dns.len() > 4 {
            return Err(Error::bad("At most 4 DNS servers"));
        }
        Ok(())
    }

    fn ip(&self) -> Option<IpAddr> {
        let Address::Static { address, .. } = self else { return None };
        let (ip, prefix) = address.split_once('/')?;
        let ip: IpAddr = ip.parse().ok()?;
        let digits = prefix.len() <= 3 && prefix.bytes().all(|b| b.is_ascii_digit());
        let max = if ip.is_ipv4() { 32 } else { 128 };
        (digits && (1..=max).contains(&prefix.parse::<u8>().ok()?)).then_some(ip)
    }
}

impl NewGuest {
    pub fn validate(&self) -> Result<()> {
        if !is_hostname(&self.hostname) {
            return Err(Error::bad("Invalid host name: use letters, digits and hyphens"));
        }
        let first = |c: char| c.is_ascii_lowercase() || c == '_';
        let user = self.user.len() <= 32 && self.user.starts_with(first) && self.user.chars().all(|c| first(c) || c.is_ascii_digit() || c == '-');
        if !user || self.user == "root" {
            return Err(Error::bad("Invalid user: up to 32 lowercase letters, digits, '-' or '_', and not root"));
        }
        if self.ssh_keys.len() > 32 {
            return Err(Error::bad("At most 32 SSH keys"));
        }
        self.ssh_keys.iter().try_for_each(|k| check_key(k))?;
        if self.password.as_ref().is_some_and(|p| p.len() > 256 || p.contains(char::is_control)) {
            return Err(Error::bad("The password must be a single line of at most 256 characters"));
        }
        self.network.validate()
    }

    pub fn with_programs(self, programs: Programs, compiler: bool) -> Self {
        Self { programs: Some(programs), compiler, ..self }
    }

    /// Hashes the password, so it takes a moment. `old` lends the one it had.
    pub fn build(self, old: Option<&Guest>) -> Result<Guest> {
        self.validate()?;
        let password_hash = match self.password.as_deref() {
            None => old.and_then(|g| g.password_hash.clone()),
            Some("") => None,
            Some(p) => {
                let mut salt = [0; 12];
                getrandom::fill(&mut salt).map_err(|e| anyhow::anyhow!("no system randomness: {e}"))?;
                let params = Params::new(ROUNDS).map_err(|e| anyhow::anyhow!("{e}"))?;
                let hash = ShaCrypt::new(Algorithm::Sha512Crypt, params).hash_password_with_salt(p.as_bytes(), &salt);
                Some(hash.map_err(|e| anyhow::anyhow!("could not hash the password: {e}"))?.to_string())
            }
        };
        let (hostname, user, ssh_keys, network) = (self.hostname, self.user, self.ssh_keys, self.network);
        Ok(Guest { instance_id: new_instance()?, hostname, user, ssh_keys, password_hash, network, agent: self.agent, follows: true, as_cards: old.is_none_or(|g| g.as_cards), cards: None, programs: self.programs.or(old.and_then(|g| g.programs)), compiler: self.compiler || old.is_some_and(|g| g.compiler) })
    }
}

/// How a card gets its address.
enum How {
    Asks,
    Has { address: String, gateway: Option<IpAddr>, dns: Vec<IpAddr> },
    /// Nobody would answer, and the start would wait for it.
    Nothing,
}

impl Guest {
    /// The same configuration for another machine, which must configure itself from scratch.
    pub fn renewed(&self, hostname: String) -> anyhow::Result<Self> {
        Ok(Self { instance_id: new_instance()?, hostname, follows: true, cards: None, ..self.clone() }.for_a_copy())
    }

    /// It is not to be given the address of the one that its disks come from.
    pub fn for_a_copy(self) -> Self {
        Self { as_cards: true, ..self }
    }

    /// One more key that opens it.
    pub fn let_in(&mut self, key: &str) -> Result<()> {
        check_key(key)?;
        if !self.ssh_keys.iter().any(|k| k == key) {
            self.ssh_keys.push(key.into());
        }
        Ok(())
    }

    /// What the API shows: that there is a password, never its hash.
    pub fn view(&self) -> Value {
        json!({
            "instance_id": self.instance_id, "hostname": self.hostname, "user": self.user, "ssh_keys": self.ssh_keys,
            "password_set": self.password_hash.is_some(), "network": self.network, "agent": self.agent, "follows_cards": self.follows, "programs": self.programs, "compiler": self.compiler,
        })
    }

    /// The card in position `i`: how it gets its address, whether that is certain, whether there is a way out
    /// for IPv4 through it, and the ending of the names of its network.
    fn card(&self, i: usize, network: &Network) -> (How, bool, bool, Option<String>) {
        let given = if let Network::Named { tap, .. } = network { tap.as_ref().and_then(|t| t.given.as_ref()) } else { None };
        let zone = given.and_then(|g| g.zone.clone());
        if let (0, Address::Static { address, gateway, dns }) = (i, &self.network) {
            return (How::Has { address: address.clone(), gateway: *gateway, dns: dns.clone() }, true, gateway.is_some_and(|g| g.is_ipv4()), zone);
        }
        let Some(g) = given else {
            // Of a bridge of the node, or of an older module, nothing is known.
            return (How::Asks, matches!(network, Network::User { .. }), true, None);
        };
        let written = g.address.filter(|_| (1..=32).contains(&g.prefix)).map(|a| How::Has { address: format!("{a}/{}", g.prefix), gateway: g.router.map(Into::into), dns: g.dns.iter().map(|d| (*d).into()).collect() });
        match (g.asked, written) {
            (Answers::Always, _) => (How::Asks, true, g.router.is_some(), zone),
            // Whoever answers there may know its name servers too, and DHCP was chosen for the first one.
            (Answers::Perhaps, w) if i == 0 || w.is_none() => (How::Asks, false, true, zone),
            (_, Some(w)) => (w, true, g.router.is_some(), zone),
            _ => (How::Nothing, false, false, zone),
        }
    }

    /// Only one card is the way out, the first one that has it: with two, which of them is used is a matter of luck.
    fn network_config(&self, vm: &Vm) -> Value {
        let cards: Vec<_> = vm.settings.networks.iter().enumerate().map(|(i, c)| (i, c, self.card(i, &c.network))).collect();
        let way_out = cards.iter().find(|c| c.2.2).map(|c| c.0);
        let waited = way_out.or(cards.iter().find(|c| !matches!(c.2.0, How::Nothing)).map(|c| c.0));
        let mut all = serde_json::Map::new();
        for (i, c, (how, certain, _, zone)) in cards {
            // By its slot: it keeps its name when another one is taken out.
            let name = format!("eth{}", c.slot.map_or(i, usize::from));
            let mut e = json!({ "match": { "macaddress": vm.mac(c) }, "set-name": name });
            // Otherwise the start waits up to two minutes for it.
            if !certain && waited != Some(i) {
                e["optional"] = json!(true);
            }
            let mut names = json!({});
            match how {
                How::Asks => {
                    e["dhcp4"] = json!(true);
                    if self.as_cards {
                        e["dhcp-identifier"] = json!("mac");
                    }
                    if way_out.is_some_and(|w| w != i) {
                        // Not every system knows the first one, and then the other says which goes last.
                        e["dhcp4-overrides"] = json!({ "use-routes": false, "route-metric": 1000 + i });
                    }
                }
                How::Has { address, gateway, dns } => {
                    e["addresses"] = json!([address]);
                    if let Some(g) = gateway.filter(|g| g.is_ipv6() || way_out == Some(i)) {
                        e["routes"] = json!([{ "to": if g.is_ipv4() { "0.0.0.0/0" } else { "::/0" }, "via": g }]);
                    }
                    if !dns.is_empty() {
                        names["addresses"] = json!(dns);
                    }
                }
                How::Nothing => {}
            }
            if let Some(z) = zone {
                names["search"] = json!([z]);
            }
            if names != json!({}) {
                e["nameservers"] = names;
            }
            all.insert(name, e);
        }
        json!({ "version": 2, "ethernets": all })
    }

    /// What was written before it followed its cards: only the first one. Those systems do not read it again,
    /// but cloud-init gives a card the name that is here on every start, also when it changes nothing else, and
    /// what was set up by hand for `ens4` would find an `eth1`.
    fn only_the_first(&self, vm: &Vm) -> Value {
        let mut config = vec![];
        if let Some(c) = vm.settings.networks.first() {
            let subnet = match &self.network {
                Address::Dhcp => json!({ "type": "dhcp" }),
                Address::Static { address, gateway, .. } => {
                    let mut s = json!({ "type": if address.contains(':') { "static6" } else { "static" }, "address": address });
                    if let Some(g) = gateway {
                        s["gateway"] = json!(g);
                    }
                    s
                }
            };
            config.push(json!({ "type": "physical", "name": "eth0", "mac_address": vm.mac(c), "subnets": [subnet] }));
            if let Address::Static { dns, .. } = &self.network
                && !dns.is_empty()
            {
                config.push(json!({ "type": "nameserver", "address": dns }));
            }
        }
        json!({ "version": 1, "config": config })
    }

    /// For a machine whose cards are plugged in. Whether something changed.
    pub fn set_cards(&mut self, vm: &Vm) -> bool {
        if !self.follows {
            return false;
        }
        let new = Some(self.network_config(vm));
        let changed = self.cards != new;
        self.cards = new;
        changed
    }

    fn documents(&self, vm: &Vm) -> [(&'static str, String); 3] {
        // `user` renames the default user of the image, which keeps its groups and its sudo: cloud-init adds it to `users`, and what is
        // there with its name counts before what the image says, so here there is nothing but what was asked for.
        // FreeBSD has its own reader, nuageinit, which knows nothing of `user`: it makes those of the list, and with `default` in it one called freebsd, whose password everybody knows.
        let mut own = json!({ "name": self.user });
        let mut user = json!({ "hostname": self.hostname, "manage_etc_hosts": true, "user": { "name": self.user }, "chpasswd": { "expire": false } });
        // An empty list is not valid.
        if !self.ssh_keys.is_empty() {
            (user["ssh_authorized_keys"], own["ssh_authorized_keys"]) = (json!(self.ssh_keys), json!(self.ssh_keys));
        }
        if let Some(hash) = &self.password_hash {
            own["passwd"] = json!(hash);
        }
        user["users"] = json!([own]);
        if self.follows {
            user["updates"] = json!({ "network": { "when": ["boot-new-instance", "boot"] } });
        }
        if let Some(hash) = &self.password_hash {
            user["password"] = json!(hash);
            // Most images only accept keys over SSH, and here there are none to log in with.
            if self.ssh_keys.is_empty() {
                user["ssh_pwauth"] = json!(true);
            }
        }
        let mut files = vec![];
        if self.agent {
            user["package_update"] = json!(true);
            user["packages"] = json!(["qemu-guest-agent"]);
            // In this order: nuageinit does not go on after a file whose folder is not there. A `runcmd` would take the place of that of the image.
            files.push(json!({ "path": FREEBSD, "permissions": "0755", "content": include_str!("guest-freebsd.sh").replace("USER", &self.user) }));
            files.push(json!({ "path": AGAIN, "permissions": "0755", "content": include_str!("guest-agent.sh") }));
        }
        if let Some(p) = self.programs {
            // The system that it makes has the agent already.
            if let Some(o) = user.as_object_mut() {
                o.remove("packages");
            }
            let make = include_str!("guest-arm.sh").replace("arm=ARCH", &format!("arm={}", p.name())).replace("compiler=NO", if self.compiler { "compiler=yes" } else { "compiler=no" });
            files.push(json!({ "path": COMPILER, "permissions": "0755", "content": include_str!("guest-arm-compiler.sh") }));
            files.push(json!({ "path": FOR_ARM, "permissions": "0755", "content": make }));
        }
        if !files.is_empty() {
            user["write_files"] = json!(files);
        }
        let network = match &self.cards {
            _ if !self.follows => self.only_the_first(vm),
            Some(c) => c.clone(),
            None => self.network_config(vm),
        };
        [
            ("meta-data", format!("{:#}\n", json!({ "instance-id": self.instance_id, "local-hostname": self.hostname }))),
            ("network-config", format!("{network:#}\n")),
            ("user-data", format!("#cloud-config\n{user:#}\n")),
        ]
    }

    /// The disc for this machine.
    pub fn disc(&self, vm: &Vm) -> Vec<u8> {
        self.disc_with(vm, || None)
    }

    /// The same, with what translates its programs faster if it has them for another processor.
    pub fn disc_with(&self, vm: &Vm, faster: impl FnOnce() -> Option<Vec<u8>>) -> Vec<u8> {
        let mut files: Vec<_> = self.documents(vm).into_iter().map(|(n, t)| (n, t.into_bytes())).collect();
        if let Some(b) = self.programs.and_then(|_| faster()) {
            files.insert(2, ("programs.tgz", b));
        }
        iso(&files)
    }
}

// ---- ISO 9660 ----
//
// One folder, described twice: plain ISO 9660 and Joliet, which keeps the names as they are.
// Both descriptions point to the same contents.

/// cloud-init runs what is here at each start, after the packages.
const AGAIN: &str = "/var/lib/cloud/scripts/per-boot/oxhive-guest-agent";
const COMPILER: &str = "/usr/local/sbin/oxhive-arm-compiler";
/// Before the one of the agent, which would look for it in a system that is about to go.
const FOR_ARM: &str = "/var/lib/cloud/scripts/per-boot/oxhive-arm";
/// nuageinit writes there the commands of its first start, and runs what there is.
const FREEBSD: &str = "/var/cache/nuageinit/runcmds";
const SECTOR: usize = 2048;

/// Numbers are stored in both byte orders, one after the other.
fn both16(n: u16) -> [u8; 4] {
    let ([a, b], [c, d]) = (n.to_le_bytes(), n.to_be_bytes());
    [a, b, c, d]
}

fn both32(n: usize) -> [u8; 8] {
    let n = n as u32;
    std::array::from_fn(|i| if i < 4 { n.to_le_bytes()[i] } else { n.to_be_bytes()[i - 4] })
}

fn record(name: &[u8], sector: usize, size: usize, folder: bool) -> Vec<u8> {
    let len = (33 + name.len()).next_multiple_of(2);
    let mut r = vec![len as u8, 0];
    r.extend(both32(sector));
    r.extend(both32(size));
    r.extend([126, 1, 1, 0, 0, 0, 0]); // a fixed date: the disc only changes with its contents
    r.extend([if folder { 2 } else { 0 }, 0, 0]);
    r.extend(both16(1));
    r.push(name.len() as u8);
    r.extend(name);
    r.resize(len, 0);
    r
}

fn descriptor(joliet: bool, sectors: usize, tables: usize, root: usize) -> Vec<u8> {
    let mut d = vec![0; SECTOR];
    let mut put = |at: usize, b: &[u8]| d[at..at + b.len()].copy_from_slice(b);
    let text = |s: &str, len: usize| -> Vec<u8> {
        let s = format!("{s:len$}");
        if joliet { utf16(&s)[..len].to_vec() } else { s.into_bytes() }
    };
    put(0, &[if joliet { 2 } else { 1 }]);
    put(1, b"CD001\x01");
    put(8, &text("", 32));
    put(40, &text("cidata", 32));
    put(80, &both32(sectors));
    if joliet {
        put(88, b"%/E");
    }
    put(120, &both16(1));
    put(124, &both16(1));
    put(128, &both16(SECTOR as u16));
    put(132, &both32(10));
    put(140, &(tables as u32).to_le_bytes());
    put(148, &(tables as u32 + 1).to_be_bytes());
    put(156, &record(&[0], root, SECTOR, true));
    put(190, &text("", 623));
    for at in [813, 830, 847, 864] {
        put(at, &[b'0'; 16]);
    }
    put(881, &[1]);
    d
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

/// `files` in alphabetical order. The names must fit in ISO 9660 once in capitals.
fn iso(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    const FIRST_FILE: usize = 25;
    let sectors_of = |len: usize| len.div_ceil(SECTOR).max(1);
    let total = FIRST_FILE + files.iter().map(|(_, b)| sectors_of(b.len())).sum::<usize>();
    let mut out = vec![0; 16 * SECTOR];
    out.extend(descriptor(false, total, 19, 23));
    out.extend(descriptor(true, total, 21, 24));
    let mut end = b"\xffCD001\x01".to_vec();
    end.resize(SECTOR, 0);
    out.extend(end);
    let sector = |mut b: Vec<u8>| {
        b.resize(SECTOR, 0);
        b
    };
    for root in [23u32, 24] {
        out.extend(sector([&[1, 0][..], &root.to_le_bytes(), &[1, 0, 0, 0]].concat()));
        out.extend(sector([&[1, 0][..], &root.to_be_bytes(), &[0, 1, 0, 0]].concat()));
    }
    for joliet in [false, true] {
        let own = if joliet { 24 } else { 23 };
        let mut folder = [record(&[0], own, SECTOR, true), record(&[1], own, SECTOR, true)].concat();
        let mut at = FIRST_FILE;
        for (name, body) in files {
            let name = if joliet { utf16(name) } else { format!("{}.;1", name.to_ascii_uppercase()).into_bytes() };
            folder.extend(record(&name, at, body.len(), false));
            at += sectors_of(body.len());
        }
        out.extend(sector(folder));
    }
    for (_, body) in files {
        out.extend(body);
        out.resize(out.len().next_multiple_of(SECTOR), 0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha_crypt::PasswordVerifier;

    fn key(comment: &str) -> String {
        format!("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI{}{comment}", "A".repeat(43))
    }

    fn request(change: Value) -> Result<NewGuest> {
        let mut v = json!({ "hostname": "web-1", "user": "ana", "ssh_keys": [key(" ana@laptop")] });
        v.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        let g: NewGuest = serde_json::from_value(v)?;
        g.validate().map(|_| g)
    }

    fn vm() -> Vm {
        serde_json::from_str(r#"{"id":258,"disks":[],"settings":{"name":"a","cores":1,"memory_mib":64}}"#).unwrap()
    }

    /// Reads the disc as a guest would, through one of its two folders.
    fn files(iso: &[u8], joliet: bool) -> Vec<(String, String)> {
        let long = |at: usize| u32::from_le_bytes(iso[at..at + 4].try_into().unwrap()) as usize;
        let d = (16 + usize::from(joliet)) * SECTOR;
        assert_eq!((&iso[d + 1..d + 6], iso.len()), (&b"CD001"[..], long(d + 80) * SECTOR));
        let mut at = long(d + 156 + 2) * SECTOR;
        let mut out = vec![];
        while iso[at] > 0 {
            let name = &iso[at + 33..at + 33 + iso[at + 32] as usize];
            if iso[at + 25] & 2 == 0 {
                let wide: Vec<u16> = name.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
                let name = if joliet { String::from_utf16(&wide).unwrap() } else { String::from_utf8(name.to_vec()).unwrap() };
                let from = long(at + 2) * SECTOR;
                out.push((name, String::from_utf8(iso[from..from + long(at + 10)].to_vec()).unwrap()));
            }
            at += iso[at] as usize;
        }
        out
    }

    #[test]
    fn the_disc_holds_the_documents_under_both_names() {
        let network = json!({ "mode": "static", "address": "192.0.2.10/24", "gateway": "192.0.2.1", "dns": ["192.0.2.53", "2001:db8::53"] });
        let g = request(json!({ "network": network, "password": "s3cret-é" })).unwrap().build(None).unwrap();
        let disc = g.disc(&vm());
        assert_eq!(&disc[16 * SECTOR + 40..16 * SECTOR + 48], b"cidata  ");
        let (plain, joliet) = (files(&disc, false), files(&disc, true));
        assert_eq!(plain.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["META-DATA.;1", "NETWORK-CONFIG.;1", "USER-DATA.;1"]);
        assert_eq!(joliet.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["meta-data", "network-config", "user-data"]);
        assert!(plain.iter().zip(&joliet).all(|(a, b)| a.1 == b.1));

        let doc = |i: usize| serde_json::from_str::<Value>(joliet[i].1.trim_start_matches("#cloud-config\n")).unwrap();
        assert!(joliet[2].1.starts_with("#cloud-config\n"));
        assert_eq!(doc(0)["local-hostname"], "web-1");
        let net = &doc(1)["ethernets"]["eth0"];
        assert_eq!((&net["match"]["macaddress"], &net["addresses"], &net["routes"]), (&json!("52:54:00:00:01:02"), &json!(["192.0.2.10/24"]), &json!([{ "to": "0.0.0.0/0", "via": "192.0.2.1" }])));
        assert_eq!(net["nameservers"]["addresses"][1], "2001:db8::53");
        assert_eq!((&doc(2)["user"]["name"], &doc(2)["ssh_authorized_keys"][0]), (&json!("ana"), &json!(key(" ana@laptop"))));
        assert!(doc(2)["ssh_pwauth"].is_null(), "there is a key to log in with");
        // For FreeBSD, which does not read `user` and would make its own one.
        let own = &doc(2)["users"][0];
        assert!(doc(2)["users"].as_array().unwrap().len() == 1 && own["name"] == "ana" && own["ssh_authorized_keys"] == doc(2)["ssh_authorized_keys"] && own["passwd"] == doc(2)["password"], "{own}");
        assert!(doc(2)["runcmd"].is_null(), "that of the image counts");
        assert_eq!(doc(2)["packages"], json!(["qemu-guest-agent"]), "unless told otherwise");
        let (first, again) = (&doc(2)["write_files"][0], &doc(2)["write_files"][1]);
        assert!(first["path"] == FREEBSD && first["permissions"] == "0755" && first["content"].as_str().unwrap().contains("[ \"$(uname)\" = FreeBSD ] || exit 0\n"), "{first}");
        assert!(first["content"].as_str().unwrap().contains("echo 'ana ALL=(ALL) NOPASSWD:ALL'"), "{first}");
        assert!(own["sudo"].is_null(), "that of the image counts");
        assert!(again["path"] == AGAIN && again["permissions"] == "0755" && again["content"].as_str().unwrap().starts_with("#!/bin/sh\n"));
        assert!(!disc.windows(8).any(|w| w == "s3cret-é".as_bytes().get(..8).unwrap()));
    }

    #[test]
    fn the_agent_is_optional_and_never_added_to_what_there_was() {
        let packages = |g: &Guest| files(&g.disc(&vm()), true)[2].1.contains("packages");
        let without = request(json!({ "agent": false })).unwrap().build(None).unwrap();
        assert!(!packages(&without) && without.view()["agent"] == false);
        let mut old = serde_json::to_value(request(json!({})).unwrap().build(None).unwrap()).unwrap();
        old.as_object_mut().unwrap().remove("agent");
        assert!(!packages(&serde_json::from_value(old).unwrap()));
    }

    fn with_cards(networks: Value, given: &[Option<Value>]) -> Vm {
        let mut vm: Vm = serde_json::from_value(json!({ "id": 258, "disks": [], "settings": { "name": "a", "cores": 1, "memory_mib": 64, "networks": networks } })).unwrap();
        for (c, g) in vm.settings.networks.iter_mut().zip(given) {
            if let Network::Named { tap, .. } = &mut c.network {
                *tap = Some(crate::model::Tap { name: "oxt1".into(), mtu: 1500, given: g.clone().map(|g| serde_json::from_value(g).unwrap()) });
            }
        }
        vm
    }

    fn given(asked: &str, address: Option<&str>, router: Option<&str>) -> Option<Value> {
        Some(json!({ "asked": asked, "address": address, "prefix": 24, "router": router, "dns": [], "zone": null, "name": null, "address6": null, "router6": null }))
    }

    fn named(network: &str, slot: u8) -> Value {
        json!({ "mode": "named", "network": network, "slot": slot })
    }

    #[test]
    fn every_card_is_set_up_and_one_is_the_way_out() {
        let auto = || request(json!({})).unwrap().build(None).unwrap();
        let of = |g: &Guest, vm: &Vm| {
            let v: Value = serde_json::from_str(&files(&g.disc(vm), true)[1].1).unwrap();
            v["ethernets"].clone()
        };
        let mut lan = given("always", Some("10.1.0.9"), Some("10.1.0.1")).unwrap();
        lan["zone"] = "lan.internal".into();
        let vm = with_cards(json!([named("db", 0), { "mode": "user", "slot": 1 }, named("lan", 2), named("alone", 5), named("office", 6), { "mode": "bridge", "bridge": "br0", "slot": 7 }]),
            &[given("never", Some("10.2.0.9"), None), None, Some(lan), given("never", None, None), given("perhaps", None, None), None]);
        let net = of(&auto(), &vm);
        assert_eq!(net["eth0"], json!({ "match": { "macaddress": "52:54:00:00:01:02" }, "set-name": "eth0", "addresses": ["10.2.0.9/24"] }), "fixed, and it leads nowhere");
        assert_eq!(net["eth1"], json!({ "match": { "macaddress": "52:54:00:10:01:02" }, "set-name": "eth1", "dhcp4": true, "dhcp-identifier": "mac" }), "the way out");
        // Its disk may be made into others later, with the identity of this system.
        for (name, e) in net.as_object().unwrap() {
            assert_eq!(e["dhcp-identifier"] == "mac", e["dhcp4"] == true, "{name} asks as itself, if it asks: {e}");
        }
        assert_eq!((&net["eth2"]["dhcp4"], &net["eth2"]["dhcp4-overrides"]["use-routes"], &net["eth2"]["nameservers"]), (&json!(true), &json!(false), &json!({ "search": ["lan.internal"] })));
        assert!(net["eth2"]["optional"].is_null(), "the node always answers");
        assert_eq!(net["eth5"], json!({ "match": { "macaddress": "52:54:00:50:01:02" }, "set-name": "eth5", "optional": true }), "nobody would answer");
        for far in ["eth6", "eth7"] {
            assert_eq!((&net[far]["dhcp4"], &net[far]["optional"], &net[far]["dhcp4-overrides"]["use-routes"]), (&json!(true), &json!(true), &json!(false)));
        }

        // The one that is waited for, although it is not certain.
        let net = of(&auto(), &with_cards(json!([named("office", 0), { "mode": "user", "slot": 1 }]), &[given("perhaps", Some("192.0.2.7"), None)]));
        assert!(net["eth0"]["dhcp4"] == true && net["eth0"]["optional"].is_null() && net["eth0"]["dhcp4-overrides"].is_null(), "{net}");
        assert_eq!(net["eth1"]["dhcp4-overrides"]["use-routes"], false);
        // A fixed one of IPv6 does not take the way out of IPv4 from the next.
        let fixed = json!({ "network": { "mode": "static", "address": "2001:db8::5/64", "gateway": "2001:db8::1" } });
        let net = of(&request(fixed).unwrap().build(None).unwrap(), &with_cards(json!([named("lan", 0), { "mode": "user", "slot": 1 }]), &[given("always", Some("10.1.0.9"), None)]));
        assert_eq!((&net["eth0"]["routes"][0]["to"], &net["eth1"]["dhcp4-overrides"]), (&json!("::/0"), &Value::Null));
        assert_eq!(of(&auto(), &with_cards(json!([]), &[])), json!({}));
        // A module that says nothing of them.
        assert_eq!(of(&auto(), &with_cards(json!([named("lan", 0)]), &[None]))["eth0"]["dhcp4"], true);
    }

    #[test]
    fn the_cards_travel_with_the_machine_and_are_looked_at_on_each_start() {
        let mut g = request(json!({})).unwrap().build(None).unwrap();
        let vm = with_cards(json!([named("alone", 0)]), &[given("never", None, None)]);
        assert!(g.set_cards(&vm) && !g.set_cards(&vm));
        // One with an address that somebody chose is found by it, and the next start says so to its system.
        let mut other = vm.clone();
        other.settings.networks[0].mac = Some(crate::model::CardMac { of: vm.address_of.unwrap_or(vm.id), address: "00:50:56:12:34:56".into() });
        let mut changed = g.clone();
        assert!(changed.set_cards(&other) && changed.network_config(&other)["ethernets"]["eth0"]["match"]["macaddress"] == "00:50:56:12:34:56");
        let there: Guest = serde_json::from_value(serde_json::to_value(&g).unwrap()).unwrap();
        // The other node does not know yet what the network has for it.
        assert!(there.disc(&with_cards(json!([named("alone", 0)]), &[None])) == g.disc(&vm));
        let updates = |g: &Guest| files(&g.disc(&vm), true)[2].1.contains("boot-new-instance");
        assert!(updates(&g) && g.view()["follows_cards"] == true);
        // In one from before, what was changed by hand stays.
        let mut old = serde_json::to_value(&g).unwrap();
        old.as_object_mut().unwrap().remove("follows");
        let old: Guest = serde_json::from_value(old).unwrap();
        assert!(!updates(&old) && updates(&old.renewed("b".into()).unwrap()));
        assert!(old.renewed("b".into()).unwrap().cards.is_none(), "its cards have other addresses");
    }

    #[test]
    fn a_copy_asks_for_its_address_as_itself() {
        let vm = with_cards(json!([named("lan", 0)]), &[None]);
        let asks = |g: &Guest| g.network_config(&vm)["ethernets"]["eth0"]["dhcp-identifier"].clone();
        let new = request(json!({})).unwrap().build(None).unwrap();
        assert_eq!(asks(&new), "mac");
        let mut old = serde_json::to_value(&new).unwrap();
        old.as_object_mut().unwrap().remove("as_cards");
        let old: Guest = serde_json::from_value(old).unwrap();
        // It keeps the address that it has, also when it is saved again.
        let saved = request(json!({})).unwrap().build(Some(&old)).unwrap();
        assert!(asks(&old).is_null() && asks(&saved).is_null());
        // Nor once it has been kept and read by this version, and saved once more.
        let kept: Guest = serde_json::from_value(serde_json::to_value(&saved).unwrap()).unwrap();
        assert!(asks(&kept).is_null() && asks(&request(json!({})).unwrap().build(Some(&kept)).unwrap()).is_null());
        assert!(asks(&saved.for_a_copy()) == "mac" && asks(&old.renewed("b".into()).unwrap()) == "mac");
    }

    #[test]
    fn a_machine_from_before_is_left_as_it_is_until_it_is_saved_again() {
        // As that version kept it.
        let mut old: Guest = serde_json::from_value(json!({
            "instance_id": "oxhive-0123", "hostname": "web-1", "user": "ana", "ssh_keys": [key("")],
            "network": { "mode": "static", "address": "192.0.2.10/24", "gateway": "192.0.2.1", "dns": ["192.0.2.53"] },
        })).unwrap();
        let vm = with_cards(json!([named("lan", 0), named("db", 1), { "mode": "user", "slot": 2 }]), &[given("never", None, None), given("always", Some("10.2.0.9"), None)]);
        let read = |g: &Guest| {
            let f = files(&g.disc(&vm), true);
            [0, 1, 2].map(|i| serde_json::from_str::<Value>(f[i].1.trim_start_matches("#cloud-config\n")).unwrap())
        };
        // It starts twice, and the node restarts between them.
        for _ in 0..2 {
            assert!(!old.set_cards(&vm), "nothing to keep");
            let [meta, network, user] = read(&old);
            assert_eq!(meta["instance-id"], "oxhive-0123", "the same system: it does nothing again");
            assert!(user["updates"].is_null(), "nor looks at its network");
            // Not even the name of a second card: what somebody wrote for it by hand goes by that name.
            assert_eq!(network, json!({ "version": 1, "config": [
                { "type": "physical", "name": "eth0", "mac_address": "52:54:00:00:01:02", "subnets": [{ "type": "static", "address": "192.0.2.10/24", "gateway": "192.0.2.1" }] },
                { "type": "nameserver", "address": ["192.0.2.53"] },
            ] }));
            old = serde_json::from_value(serde_json::to_value(&old).unwrap()).unwrap();
        }
        assert_eq!(old.view()["follows_cards"], false, "the page offers to save it again");

        let mut saved = request(json!({})).unwrap().build(Some(&old)).unwrap();
        assert!(saved.set_cards(&vm) && saved.view()["follows_cards"] == true);
        let [meta, network, user] = read(&saved);
        assert_ne!(meta["instance-id"], "oxhive-0123");
        assert_eq!((network["ethernets"].as_object().unwrap().len(), &user["updates"]["network"]["when"][1]), (3, &json!("boot")));
    }

    /// Written for `cloud-init schema`, which the tests of the repository run on them.
    #[test]
    fn writes_the_documents_for_cloud_init_to_check() {
        let own = std::env::temp_dir().join(format!("oxhive-seeds-{}", std::process::id()));
        let to = std::env::var_os("OXHIVE_TEST_SEEDS").map_or_else(|| own.clone(), Into::into);
        let vm = with_cards(json!([{ "mode": "user", "slot": 0 }, named("lan", 1), named("alone", 2), named("db", 3)]),
            &[None, given("always", Some("10.1.0.9"), Some("10.1.0.1")), given("never", None, None), given("never", Some("10.2.0.9"), None)]);
        let fixed = json!({ "mode": "static", "address": "192.0.2.10/24", "gateway": "192.0.2.1", "dns": ["192.0.2.53"] });
        for (name, change) in [("keys", json!({})), ("password", json!({ "ssh_keys": [], "password": "one two" })), ("neither", json!({ "ssh_keys": [], "agent": false })), ("fixed", json!({ "network": fixed }))] {
            let dir = to.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            for (file, text) in request(change).unwrap().build(None).unwrap().documents(&vm) {
                std::fs::write(dir.join(file), text).unwrap();
            }
        }
        let _ = std::fs::remove_dir_all(own);
    }

    #[test]
    fn a_long_document_spans_several_sectors() {
        let keys: Vec<_> = (0..30).map(|i| key(&format!(" {i}{}", "x".repeat(300)))).collect();
        let g = request(json!({ "ssh_keys": keys })).unwrap().build(None).unwrap();
        let text = files(&g.disc(&vm()), true).remove(2).1;
        assert!(text.len() > 4 * SECTOR && text.contains(&keys[29]));
    }

    #[test]
    fn passwords_are_hashed_kept_and_removed() {
        let g = request(json!({ "password": "correct horse", "ssh_keys": [] })).unwrap().build(None).unwrap();
        let hash = g.password_hash.clone().unwrap();
        assert!(hash.starts_with("$6$rounds=100000$"), "{hash}");
        let check = |p: &str| ShaCrypt::default().verify_password(p.as_bytes(), hash.as_str()).is_ok();
        assert!(check("correct horse") && !check("wrong"));
        assert!(files(&g.disc(&vm()), true)[2].1.contains("\"ssh_pwauth\": true"));
        assert!(!g.view().to_string().contains("$6$") && g.view()["password_set"] == true);

        let kept = request(json!({})).unwrap().build(Some(&g)).unwrap();
        assert_eq!(kept.password_hash, g.password_hash);
        assert_ne!(kept.instance_id, g.instance_id, "a change must be applied by the guest");
        assert!(request(json!({ "password": "" })).unwrap().build(Some(&g)).unwrap().password_hash.is_none());
    }

    #[test]
    fn refuses_values_that_could_add_configuration() {
        for bad in [
            json!({ "hostname": "a\nruncmd: [x]" }), json!({ "hostname": "-a" }), json!({ "hostname": "a..b" }), json!({ "hostname": "" }),
            json!({ "user": "root" }), json!({ "user": "a: b" }), json!({ "user": "Ana" }), json!({ "user": "a\"" }), json!({ "user": "" }),
            json!({ "ssh_keys": [key("\nssh-rsa x")] }), json!({ "ssh_keys": [key(" a\u{2028}b")] }), json!({ "ssh_keys": [key(" a\u{85}b")] }),
            json!({ "ssh_keys": [format!("command=\"x\" {}", key(""))] }), json!({ "ssh_keys": ["ssh-rsa"] }), json!({ "ssh_keys": [""] }),
            json!({ "password": "a\nb" }), json!({ "runcmd": ["x"] }),
            json!({ "network": { "mode": "static", "address": "192.0.2.1" } }), json!({ "network": { "mode": "static", "address": "192.0.2.1/33" } }),
            json!({ "network": { "mode": "static", "address": "192.0.2.1/+4" } }), json!({ "network": { "mode": "static", "address": "127.0.0.1/8" } }),
            json!({ "network": { "mode": "static", "address": "192.0.2.1/24", "gateway": "2001:db8::1" } }),
            json!({ "network": { "mode": "static", "address": "192.0.2.1/24", "gateway": "192.0.2.1" } }),
            json!({ "network": { "mode": "static", "address": "192.0.2.1/24", "dns": ["x"] } }),
        ] {
            assert!(request(bad.clone()).is_err(), "{bad}");
        }
        for good in ["José García", "it's \"quoted\": [x]"] {
            let g = request(json!({ "ssh_keys": [key(&format!(" {good}"))] })).unwrap().build(None).unwrap();
            let doc: Value = serde_json::from_str(files(&g.disc(&vm()), true)[2].1.trim_start_matches("#cloud-config\n")).unwrap();
            assert_eq!(doc["ssh_authorized_keys"][0], key(&format!(" {good}")));
        }
        assert_eq!([hostname_from("a_b.c"), hostname_from("db_"), hostname_from("x")], ["a-b.c", "db", "x"]);
        assert!(["a_-", "9.", "a-_.b"].iter().all(|n| is_hostname(&hostname_from(n))));
    }
}
