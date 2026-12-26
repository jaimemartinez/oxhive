//! Reads `oxhive-vm` through its public API, with a token that only looks.

use crate::history::Usage;
use crate::judge::Snapshot;
use anyhow::{Context, Result, anyhow, ensure};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::net::SocketAddr;
use std::time::Duration;

/// A year by two hours of a machine is less than 1 MiB.
const MOST: usize = 32 << 20;

pub struct Source {
    pub vm: SocketAddr,
    pub token: String,
    client: reqwest::Client,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Node {
    pub hostname: Option<String>,
    pub cores: u32,
    pub memory_total: u64,
    /// Nodes of before do not say it.
    #[serde(default)]
    pub for_machines: Option<oxhive_placement::promise::Memory>,
}

impl Node {
    pub fn memory_for_machines(&self) -> oxhive_placement::promise::Memory {
        self.for_machines.clone().unwrap_or_else(|| oxhive_placement::promise::Room::of(self.cores.into(), self.memory_total >> 20, 0, None).memory())
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Vm {
    pub id: u32,
    #[serde(default)]
    pub identity: Option<String>,
    pub settings: Settings,
    /// What it will have from its next start.
    #[serde(default)]
    pub next: Option<Settings>,
    pub status: String,
    #[serde(default)]
    pub template: bool,
    #[serde(default)]
    pub disks: Vec<Disk>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Settings {
    pub name: String,
    pub cores: u32,
    pub memory_mib: u64,
    #[serde(default)]
    pub iso: Option<String>,
    #[serde(default)]
    pub networks: Vec<Value>,
    #[serde(default)]
    pub autostart: Option<Value>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Disk {
    pub size_gib: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Location {
    pub name: Option<String>,
    pub total: Option<u64>,
    pub free: Option<u64>,
    #[serde(default)]
    pub unused: Vec<Unused>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Unused {
    pub name: String,
    #[serde(default)]
    pub stored: u64,
    pub created: Option<u64>,
    #[serde(default)]
    pub ours: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Iso {
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Backups {
    #[serde(default)]
    pub items: Vec<Backup>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Backup {
    pub vm: Option<u32>,
    /// `own` if it is of the machine that has that number now. Servers of before did not say it.
    #[serde(default)]
    pub of: Option<String>,
    pub created: u64,
    /// `null` until it is checked.
    pub verified: Option<Verified>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Verified {
    pub damaged: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Fleet {
    pub nodes: Vec<Other>,
}

/// Another node that this one manages.
#[derive(Clone, Debug, Deserialize)]
pub struct Other {
    pub name: String,
    pub managed: bool,
    pub state: String,
    pub node: Option<Node>,
    pub vms: Option<Vec<Vm>>,
    pub storage: Option<Vec<Location>>,
}

/// All that can be asked at once. What fails is missing, and it is said.
#[derive(Clone, Debug)]
pub struct Look {
    pub node: Node,
    pub vms: Vec<Vm>,
    pub storage: Option<Vec<Location>>,
    pub isos: Option<Vec<Iso>>,
    pub backups: Option<Backups>,
    pub fleet: Option<Fleet>,
    pub problems: Vec<String>,
}

impl Source {
    pub fn new(vm: SocketAddr, token: String) -> Result<Self> {
        ensure!(vm.ip().is_loopback(), "{vm} is not on this machine");
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self { vm, token, client })
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let sent = self.client.get(format!("http://{}/api{path}", self.vm)).bearer_auth(&self.token).send().await;
        let mut r = sent.map_err(|e| anyhow!(if e.is_connect() { "oxhive-vm is not running" } else { "oxhive-vm did not answer in time" }))?;
        ensure!(r.status().as_u16() == 200, "oxhive-vm answered {path} with code {}", r.status().as_u16());
        let mut body = Vec::new();
        while let Some(b) = r.chunk().await.map_err(|_| anyhow!("the answer to {path} was cut"))? {
            body.extend_from_slice(&b);
            ensure!(body.len() <= MOST, "the answer to {path} is too large");
        }
        serde_json::from_slice(&body).with_context(|| format!("the answer to {path} is not understood"))
    }

    pub async fn tell(&self, watch: SocketAddr, token: &str, notice: &Value) -> Result<()> {
        let sent = self.client.post(format!("http://{watch}/v1/notices")).bearer_auth(token).header("content-type", "application/json").body(notice.to_string()).send().await;
        let r = sent.map_err(|_| anyhow!("the alerts module does not answer"))?;
        let status = r.status().as_u16();
        if status == 204 {
            return Ok(());
        }
        let why = r.bytes().await.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v["message"].as_str().map(str::to_owned));
        Err(anyhow!(why.unwrap_or_else(|| format!("the alerts module answered with code {status}"))))
    }

    pub async fn look(&self) -> Result<Look> {
        let (node, vms): (Node, Vec<Vm>) = (self.get("/node").await?, self.get("/vms").await?);
        // Without a size, everything would look full.
        ensure!(node.memory_total > 0 && node.cores > 0, "the node has just started and has not measured itself yet");
        let (storage, isos, backups, fleet) = tokio::join!(self.get("/storage"), self.get("/isos"), self.get("/backups"), self.get("/fleet"));
        let mut problems = vec![];
        fn keep<T>(what: &str, r: Result<T>, problems: &mut Vec<String>) -> Option<T> {
            r.map_err(|e| problems.push(format!("There is no news of {what}: {e:#}"))).ok()
        }
        Ok(Look {
            node, vms, storage: keep("the storage", storage, &mut problems), isos: keep("the ISO images", isos, &mut problems),
            backups: keep("the backups", backups, &mut problems), fleet: keep("the other nodes", fleet, &mut problems), problems,
        })
    }

    /// The year by two hours, and the last month by half an hour.
    pub async fn history(&self, vm: Option<u32>) -> Result<(Usage, Usage)> {
        let base = vm.map_or("/node".into(), |id| format!("/vms/{id}"));
        Ok((self.get(&format!("{base}/metrics?range=detail")).await?, self.get(&format!("{base}/metrics?range=month")).await?))
    }

    pub async fn snapshots(&self, vm: u32) -> Result<Vec<Snapshot>> {
        #[derive(Deserialize)]
        struct Kept {
            name: String,
            created: u64,
            #[serde(default)]
            automatic: bool,
        }
        // Those of a rule go when it says.
        let all: Vec<Kept> = self.get(&format!("/vms/{vm}/snapshots")).await?;
        Ok(all.into_iter().filter(|s| !s.automatic).map(|s| Snapshot { name: s.name, created: s.created }).collect())
    }
}

/// Average power of the whole node, if its firmware measures it (ACPI power meter). What the
/// processor alone counts is not that, and it is not used.
pub fn watts() -> Option<f64> {
    let dir = std::fs::read_dir("/sys/class/hwmon").ok()?;
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).ok().map(|t| t.trim().to_string());
    dir.flatten().map(|d| d.path()).filter(|p| read(p.join("name")).as_deref() == Some("power_meter"))
        .find_map(|p| read(p.join("power1_average"))?.parse::<f64>().ok()).map(|w| w / 1e6).filter(|w| (1.0..1e5).contains(w))
}
