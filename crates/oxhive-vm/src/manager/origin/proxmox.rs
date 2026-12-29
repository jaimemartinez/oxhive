//! Proxmox VE, by its API: https://pve.proxmox.com/pve-docs/api-viewer/. Only `GET`, except for signing in.
//!
//! It has no way of giving a disk to an account that only reads, nor to any other through the API. So the
//! list and the definition come from here, and the disks from the files that a person exports there.

use super::door::Door;
use super::{Card, Detail, Disk, Found, size, tidy, url_part};
use crate::generation::Guid;
use crate::model::Bus;
use anyhow::{Context, Result, bail, ensure};
use axum::http::{Method, StatusCode, header};
use serde_json::Value;

const MOST: usize = 16 << 20;

pub struct Session {
    header: (header::HeaderName, String),
}

/// The names of the privileges that only let look.
fn only_looks(privilege: &str) -> bool {
    privilege.ends_with(".Audit") || privilege == "Pool.Audit"
}

impl Session {
    pub async fn open(door: &Door, user: &str, password: &str) -> Result<Self> {
        ensure!(user.contains('@') && user.len() <= 200 && !user.contains(['\r', '\n', '=']), "the user has to end in its realm, as in reader@pve, or be a token, as in reader@pve!oxhive");
        if user.contains('!') {
            ensure!(password.len() <= 200 && password.bytes().all(|b| b.is_ascii_graphic()), "that is not the secret of a token");
            return Ok(Self { header: (header::AUTHORIZATION, format!("PVEAPIToken={user}={password}")) });
        }
        let form = url::form_urlencoded::Serializer::new(String::new()).append_pair("username", user).append_pair("password", password).finish();
        let r = door.ask(Method::POST, "/api2/json/access/ticket", &[(header::CONTENT_TYPE, "application/x-www-form-urlencoded".into())], form, MOST).await?;
        ensure!(r.status != StatusCode::UNAUTHORIZED, "{} does not accept that user and password", door.host);
        ensure!(r.status.is_success(), "{} answers with error {} when signing in: is it Proxmox VE?", door.host, r.status.as_u16());
        let v: Value = serde_json::from_slice(&r.body).context("it does not answer like Proxmox VE")?;
        ensure!(v["data"]["NeedTFA"].as_u64() != Some(1) && v["data"]["NeedTFA"] != true, "that user has a second factor: make an API token for it in Proxmox VE and use it here");
        let ticket = v["data"]["ticket"].as_str().filter(|t| t.len() < 4096 && t.bytes().all(|b| b.is_ascii_graphic() && b != b';')).context("it does not answer like Proxmox VE")?;
        Ok(Self { header: (header::COOKIE, format!("PVEAuthCookie={}", url_part(ticket))) })
    }

    async fn get(&self, door: &Door, path: &str) -> Result<Value> {
        let r = door.ask(Method::GET, &format!("/api2/json{path}"), std::slice::from_ref(&self.header), String::new(), MOST).await?;
        match r.status {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED => bail!("{} does not accept that account, or its session has ended", door.host),
            StatusCode::FORBIDDEN => bail!("that account may not see it: give it the role PVEAuditor over / in Proxmox VE"),
            s => bail!("{} answers with error {}", door.host, s.as_u16()),
        }
        let mut v: Value = serde_json::from_slice(&r.body).context("it does not answer like Proxmox VE")?;
        ensure!(v.get("data").is_some(), "it does not answer like Proxmox VE");
        Ok(v["data"].take())
    }

    /// What it is, and what the account could do besides looking.
    pub async fn about(&self, door: &Door) -> Result<(String, Vec<String>)> {
        let v = self.get(door, "/version").await?;
        let name = format!("Proxmox VE {}", tidy(v["version"].as_str().context("it does not answer like Proxmox VE")?, 30));
        // Only to say it: without an answer nothing is known.
        let all = self.get(door, "/access/permissions").await.unwrap_or_default();
        let mut more: Vec<String> = all.as_object().into_iter().flatten().filter_map(|(_, p)| p.as_object()).flatten().filter(|(k, _)| !only_looks(k)).map(|(k, _)| tidy(k, 40)).collect();
        more.sort();
        more.dedup();
        Ok((name, more))
    }

    pub async fn list(&self, door: &Door) -> Result<Vec<Found>> {
        let v = self.get(door, "/cluster/resources?type=vm").await?;
        found(&v)
    }

    pub async fn detail(&self, door: &Door, f: &Found) -> Result<Detail> {
        let node = f.place.as_deref().unwrap_or_default();
        let v = self.get(door, &format!("/nodes/{}/qemu/{}/config?current=1", url_part(node), url_part(&f.key))).await?;
        detail(&v)
    }
}

fn found(v: &Value) -> Result<Vec<Found>> {
    let mut out = vec![];
    for m in v.as_array().context("it does not answer like Proxmox VE")? {
        let Some(id) = m["vmid"].as_u64() else { continue };
        let node = m["node"].as_str().unwrap_or_default();
        out.push(Found {
            key: id.to_string(),
            name: tidy(m["name"].as_str().unwrap_or("without a name"), 80),
            place: Some(tidy(node, 80)),
            running: m["status"] == "running",
            cores: m["maxcpu"].as_f64().map(|n| n as u32).filter(|n| *n > 0),
            memory_mib: m["maxmem"].as_u64().map(|n| n >> 20),
            note: None,
            why_not: match m["type"].as_str() {
                Some("qemu") => None,
                Some("lxc") => Some("It is a container and not a machine".into()),
                _ => Some("It is not known what it is".into()),
            },
        });
    }
    Ok(out)
}

/// They come as text or as numbers.
fn text(v: &Value, key: &str) -> Option<String> {
    match &v[key] {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(u8::from(*b).to_string()),
        _ => None,
    }
}

/// `scsi0` of the kind `scsi`.
fn place(key: &str, kind: &str) -> Option<u32> {
    let n = key.strip_prefix(kind)?;
    if n.len() > 3 || !n.bytes().all(|b| b.is_ascii_digit()) { None } else { n.parse().ok() }
}

/// `volume,size=32G,ssd=1`: what comes first, and the rest by its name.
fn parts(text: &str) -> (String, Vec<(String, String)>) {
    let mut first = String::new();
    let mut rest = vec![];
    for (i, p) in text.split(',').enumerate() {
        match p.split_once('=') {
            Some(("file" | "volume", v)) => first = v.into(),
            Some((k, v)) => rest.push((k.to_string(), v.to_string())),
            None if i == 0 => first = p.into(),
            None => {}
        }
    }
    (first, rest)
}

fn option<'a>(all: &'a [(String, String)], key: &str) -> Option<&'a str> {
    all.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// The definition of one, as qm.conf(5) says.
pub(super) fn detail(v: &Value) -> Result<Detail> {
    let all = v.as_object().context("it does not answer like Proxmox VE")?;
    let number = |key: &str, usual: u64| text(v, key).and_then(|t| parts(&t.replace("current=", "")).0.parse::<u64>().ok()).unwrap_or(usual);
    let mut d = Detail {
        cores: u32::try_from(number("cores", 1).saturating_mul(number("sockets", 1))).unwrap_or(u32::MAX),
        memory_mib: number("memory", 512),
        uefi: v["bios"] == "ovmf",
        windows: v["ostype"].as_str().is_some_and(|o| o.starts_with('w')),
        uuid: text(v, "smbios1").and_then(|t| option(&parts(&t).1, "uuid").and_then(Guid::told)),
        os: v["ostype"].as_str().and_then(crate::systems::called).map(|r| r.id.clone()),
        ..Default::default()
    };
    if text(v, "arch").is_some_and(|a| a != "x86_64") {
        d.why_not = Some("It is for another kind of processor".into());
    }
    let mut disks = vec![];
    let mut left = vec![];
    for (key, value) in all {
        let Some(value) = value.as_str() else { continue };
        for kind in ["virtio", "scsi", "sata", "ide"] {
            let Some(n) = place(key, kind) else { continue };
            let (volume, options) = parts(value);
            if option(&options, "media") == Some("cdrom") {
                match volume.contains("cloudinit") {
                    true => left.push("Its configuration by cloud-init. What it already did inside stays".to_string()),
                    false if volume != "none" => left.push(format!("The disc in its drive, {}", tidy(&volume, 80))),
                    false => {}
                }
                continue;
            }
            let bytes = option(&options, "size").and_then(size);
            disks.push(((kind, n), Disk { name: key.clone(), size: bytes, bus: if kind == "virtio" { Bus::Virtio } else { Bus::Sata }, file: None, there: Some(tidy(&volume, 120)) }));
        }
        if let Some(n) = place(key, "net") {
            let (_, options) = parts(value);
            let model = options.iter().find(|(k, _)| ["virtio", "e1000", "e1000e", "rtl8139", "vmxnet3", "vmxnet", "e1000-82540em", "e1000-82544gc", "e1000-82545em", "i82551", "i82557b", "i82559er", "ne2k_isa", "ne2k_pci", "pcnet"].contains(&k.as_str()));
            d.cards.push((n, Card { model: model.map(|m| tidy(&m.0, 20)), address: model.map(|m| tidy(&m.1, 20)), network: option(&options, "bridge").map(|b| tidy(b, 40)), port_group: None }));
        }
        for (kind, what) in [("hostpci", "A device of its node (PCI)"), ("usb", "A USB device"), ("serial", "A serial port"), ("parallel", "A parallel port"), ("virtiofs", "A folder of its node"), ("unused", "A disk that is not connected")] {
            if place(key, kind).is_some() {
                left.push(format!("{what}: {}", tidy(value, 80)));
            }
        }
    }
    for (key, what) in [("args", "Options of QEMU written by hand"), ("hookscript", "A script of its node"), ("ivshmem", "Memory shared with its node")] {
        if all.contains_key(key) {
            left.push(what.into());
        }
    }
    if let Some(t) = text(v, "efidisk0") {
        d.secure_boot = d.uefi && option(&parts(&t).1, "pre-enrolled-keys") == Some("1");
    }
    d.tpm = all.contains_key("tpmstate0");
    // The one that it starts from goes first.
    let order = text(v, "boot").unwrap_or_default();
    let first = option(&parts(&order).1, "order").map(str::to_string).or_else(|| text(v, "bootdisk")).unwrap_or_default();
    let first: Vec<&str> = first.split(';').collect();
    disks.sort_by_key(|((kind, n), d)| (first.iter().position(|f| *f == d.name).unwrap_or(usize::MAX), *kind != "virtio", *kind, *n));
    d.disks = disks.into_iter().map(|(_, d)| d).collect();
    d.cards.sort_by_key(|c| c.0);
    if all.contains_key("parent") {
        left.push("Its snapshots".into());
    }
    d.left = left;
    d.give = true;
    Ok(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_a_definition() {
        let d = detail(&json!({
            "name": "web", "cores": 2, "sockets": "2", "memory": "4096", "bios": "ovmf", "ostype": "win11", "boot": "order=scsi1;ide2;net0",
            "scsi0": "local-lvm:vm-100-disk-0,iothread=1,size=32G", "scsi1": "nfs:100/vm-100-disk-1.qcow2,size=528K", "ide2": "local:iso/a.iso,media=cdrom,size=4M",
            "efidisk0": "local-lvm:vm-100-disk-2,efitype=4m,pre-enrolled-keys=1,size=4M", "tpmstate0": "local-lvm:vm-100-disk-3,size=4M,version=v2.0",
            "net1": "e1000=BC:24:11:00:00:02,bridge=vmbr1", "net0": "virtio=BC:24:11:00:00:01,bridge=vmbr0,firewall=1", "hostpci0": "0000:01:00.0", "unused0": "local-lvm:vm-100-disk-9", "parent": "before",
            "scsihw": "virtio-scsi-single", "smbios1": "uuid=9AE9F2A1-5f60-4d0c-8b0e-2f7d0c3b1a55,manufacturer=Zm9v,base64=1", "scsi": "no", "scsi9999": "no", "virtiox": "no",
        })).unwrap();
        assert_eq!((d.cores, d.memory_mib, d.uefi, d.secure_boot, d.tpm, d.windows), (4, 4096, true, true, true, true));
        assert_eq!(d.uuid.unwrap().to_string(), "9ae9f2a1-5f60-4d0c-8b0e-2f7d0c3b1a55");
        assert_eq!(d.disks.iter().map(|d| (d.name.as_str(), d.size)).collect::<Vec<_>>(), [("scsi1", Some(528 << 10)), ("scsi0", Some(32 << 30))]);
        assert_eq!(d.cards.iter().map(|c| c.1.network.as_deref().unwrap()).collect::<Vec<_>>(), ["vmbr0", "vmbr1"]);
        assert_eq!((d.card(), d.cards[1].1.model.as_deref()), (None, Some("e1000")), "by the first one");
        assert!(d.changes().iter().any(|c| c.contains("VirtIO") && c.contains("as they were there")), "{:?}", d.changes());
        for (old, here) in [("e1000", "Intel e1000,"), ("e1000e", "Intel e1000e"), ("rtl8139", "RTL8139"), ("ne2k_pci", "RTL8139"), ("vmxnet3", "vmxnet3")] {
            let d = detail(&json!({ "scsi0": "x:y,size=1G", "net0": format!("{old}=BC:24:11:00:00:02,bridge=vmbr1") })).unwrap();
            assert!(d.card().is_some() && d.changes().iter().any(|c| c.contains(here)), "{old}");
        }
        assert_eq!(d.left.len(), 4, "{:?}", d.left);
        assert!(d.why_not.is_none() && d.give);
        // As the version 9 writes the memory, and with what it takes when nothing is said.
        let d = detail(&json!({ "memory": "current=2048,max=4096", "arch": "aarch64" })).unwrap();
        assert!((d.cores, d.memory_mib, d.uefi) == (1, 2048, false) && d.why_not.is_some());
        assert!(detail(&json!([])).is_err() && found(&json!({})).is_err());
    }

    #[test]
    fn what_comes_from_outside_does_not_get_out_of_its_place() {
        let f = found(&json!([{ "vmid": 1, "name": "<b>\u{202e}x\n", "node": "../../x", "type": "qemu", "maxcpu": -4, "maxmem": 1u64 << 30 }, { "name": "nothing" }, { "vmid": 2, "type": "lxc" }])).unwrap();
        assert_eq!((f.len(), f[0].name.as_str(), f[0].cores, f[0].memory_mib), (2, "<b>x", None, Some(1024)));
        assert_eq!(url_part(f[0].place.as_deref().unwrap()), "..%2F..%2Fx");
        assert!(f[0].why_not.is_none() && f[1].why_not.is_some());
        let d = detail(&json!({ "cores": 4_000_000_000u64, "sockets": 9, "scsi0": "x,size=99999999999999T", "scsi1": ",,,=,size=", "net0": "=" })).unwrap();
        assert!(d.cores == u32::MAX && d.disks.iter().all(|d| d.size.is_none()));
    }

    #[test]
    fn says_what_an_account_can_do_besides_looking() {
        assert!(only_looks("VM.Audit") && only_looks("Datastore.Audit") && !only_looks("VM.PowerMgmt") && !only_looks("Sys.Modify"));
    }
}
