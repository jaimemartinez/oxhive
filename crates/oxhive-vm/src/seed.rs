//! Initial guest configuration, read by cloud-init from a small disc (NoCloud).
//!
//! The documents are written as JSON, which is also YAML: every value travels inside a quoted
//! string, so none can add keys. The values are checked on top of that.

use crate::error::{Error, Result};
use crate::model::Vm;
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

fn check_key(key: &str) -> Result<()> {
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
        Ok(Guest { instance_id: new_instance()?, hostname, user, ssh_keys, password_hash, network, agent: self.agent })
    }
}

/// Address of the network card to configure.
fn first_card(vm: &Vm) -> Option<String> {
    vm.settings.networks.first().map(|c| vm.mac(c))
}

impl Guest {
    /// The same configuration for another machine, which must configure itself from scratch.
    pub fn renewed(&self, hostname: String) -> anyhow::Result<Self> {
        Ok(Self { instance_id: new_instance()?, hostname, ..self.clone() })
    }

    /// What the API shows: that there is a password, never its hash.
    pub fn view(&self) -> Value {
        json!({
            "instance_id": self.instance_id, "hostname": self.hostname, "user": self.user, "ssh_keys": self.ssh_keys,
            "password_set": self.password_hash.is_some(), "network": self.network, "agent": self.agent,
        })
    }

    fn documents(&self, vm: &Vm) -> [(&'static str, String); 3] {
        // `user` renames the default user of the image, which keeps its groups and its sudo.
        let mut user = json!({
            "hostname": self.hostname, "manage_etc_hosts": true, "user": self.user, "users": ["default"],
            "ssh_authorized_keys": self.ssh_keys, "chpasswd": { "expire": false },
        });
        if let Some(hash) = &self.password_hash {
            user["password"] = json!(hash);
            // Most images only accept keys over SSH, and here there are none to log in with.
            if self.ssh_keys.is_empty() {
                user["ssh_pwauth"] = json!(true);
            }
        }
        if self.agent {
            user["package_update"] = json!(true);
            user["packages"] = json!(["qemu-guest-agent"]);
            // Some distributions leave it stopped until the next start.
            user["runcmd"] = json!(["systemctl start qemu-guest-agent || rc-service qemu-guest-agent start || true"]);
        }
        let mut config = vec![];
        if let Some(mac) = first_card(vm) {
            let subnet = match &self.network {
                Address::Dhcp => json!({ "type": "dhcp" }),
                Address::Static { address, gateway, .. } => {
                    let v6 = address.contains(':');
                    let mut s = json!({ "type": if v6 { "static6" } else { "static" }, "address": address });
                    if let Some(g) = gateway {
                        s["gateway"] = json!(g);
                    }
                    s
                }
            };
            config.push(json!({ "type": "physical", "name": "eth0", "mac_address": mac, "subnets": [subnet] }));
            if let Address::Static { dns, .. } = &self.network
                && !dns.is_empty()
            {
                config.push(json!({ "type": "nameserver", "address": dns }));
            }
        }
        [
            ("meta-data", format!("{:#}\n", json!({ "instance-id": self.instance_id, "local-hostname": self.hostname }))),
            ("network-config", format!("{:#}\n", json!({ "version": 1, "config": config }))),
            ("user-data", format!("#cloud-config\n{user:#}\n")),
        ]
    }

    /// The disc for this machine.
    pub fn disc(&self, vm: &Vm) -> Vec<u8> {
        iso(&self.documents(vm))
    }
}

// ---- ISO 9660 ----
//
// One folder, described twice: plain ISO 9660 and Joliet, which keeps the names as they are.
// Both descriptions point to the same contents.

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
fn iso(files: &[(&str, String)]) -> Vec<u8> {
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
        out.extend(body.as_bytes());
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
        let net = &doc(1)["config"];
        assert_eq!((&net[0]["mac_address"], &net[0]["subnets"][0]["gateway"]), (&json!("52:54:00:00:01:02"), &json!("192.0.2.1")));
        assert_eq!(net[1]["address"][1], "2001:db8::53");
        assert_eq!((&doc(2)["user"], &doc(2)["ssh_authorized_keys"][0]), (&json!("ana"), &json!(key(" ana@laptop"))));
        assert!(doc(2)["ssh_pwauth"].is_null(), "there is a key to log in with");
        assert_eq!(doc(2)["packages"], json!(["qemu-guest-agent"]), "unless told otherwise");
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
