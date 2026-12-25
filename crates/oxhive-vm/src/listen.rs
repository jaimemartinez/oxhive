//! The port where other nodes reach this one, opened and closed from the page while the server runs:
//! neither the machines nor the page notice. Only paired nodes get past its handshake (`nodes.rs`).
//!
//! What was chosen is in the data folder, so it outlives a restart and an update. If somebody gave
//! an address to the server when it was started, that one counts and the page changes nothing.

use crate::api::App;
use crate::error::{Error, Result};
use crate::manager::{Manager, write_atomic};
use crate::tasks::{Tasks, now};
use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

const FILE: &str = "node-listen.json";
/// The port could not be opened at the start: something else has it, or the network is not there yet.
const AGAIN: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    port: Option<u16>,
}

#[derive(Default)]
struct Now {
    /// Where it listens. Nothing if it does not.
    address: Option<SocketAddr>,
    /// The one chosen in the page.
    port: Option<u16>,
    problem: Option<String>,
    /// When a paired node last came in, in Unix seconds: the only proof that nothing on the way stops them.
    arrived: Option<u64>,
    work: Option<JoinHandle<()>>,
}

pub struct Door {
    file: PathBuf,
    now: Mutex<Now>,
    /// One change at a time.
    turn: tokio::sync::Mutex<()>,
}

/// Every address of the node, also those of IPv4.
async fn bind(port: u16) -> std::io::Result<TcpListener> {
    match TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)).await {
        Err(e) if !matches!(e.kind(), ErrorKind::AddrInUse | ErrorKind::PermissionDenied) => TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await,
        r => r,
    }
}

/// The firewalls that are set to run on this node, by what anybody can read. Their rules are only for root.
fn firewalls(root: &Path) -> Vec<&'static str> {
    let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap_or_default();
    // Without the comments.
    let says = |text: &str, words: &[&str]| text.lines().map(|l| l.split('#').next().unwrap_or_default()).any(|l| words.iter().any(|w| l.contains(w)));
    let there = |p: &str| root.join(p).symlink_metadata().is_ok();
    [
        ("ufw", says(&read("etc/ufw/ufw.conf").to_ascii_lowercase().replace(' ', ""), &["enabled=yes"])),
        ("firewalld", there("sys/fs/cgroup/system.slice/firewalld.service")),
        // The file that comes with it lets everything in.
        ("nftables", there("etc/systemd/system/sysinit.target.wants/nftables.service") && says(&read("etc/nftables.conf"), &["drop", "reject", "include"])),
        ("iptables", there("etc/iptables/rules.v4") || there("etc/iptables/rules.v6")),
    ].into_iter().filter(|(_, on)| *on).map(|(n, _)| n).collect()
}

impl Door {
    pub fn new(data: &Path) -> Self {
        Self { file: data.join(FILE), now: Mutex::default(), turn: Default::default() }
    }

    pub fn opened(&self, at: SocketAddr) {
        let mut now = self.now.lock().unwrap();
        (now.address, now.problem) = (Some(at), None);
    }

    pub fn arrived(&self) {
        self.now.lock().unwrap().arrived = Some(now());
    }

    pub fn address(&self) -> Option<SocketAddr> {
        self.now.lock().unwrap().address
    }

    pub fn view(&self) -> Value {
        let now = self.now.lock().unwrap();
        json!({
            "port": now.address.map(|a| a.port()).or(now.port), "fixed": now.address.is_some() && now.port.is_none(),
            "problem": now.problem, "arrived": now.arrived, "firewalls": firewalls(Path::new("/")),
        })
    }

    fn fixed(&self) -> bool {
        let now = self.now.lock().unwrap();
        now.address.is_some() && now.port.is_none()
    }

    fn save(&self, port: Option<u16>) -> Result<()> {
        Ok(write_atomic(&self.file, &serde_json::to_vec(&Saved { port })?)?)
    }

    fn saved(&self) -> anyhow::Result<Option<u16>> {
        match std::fs::read(&self.file) {
            Ok(b) => Ok(serde_json::from_slice::<Saved>(&b)?.port),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Waits until the port is free again.
    async fn stop(&self) {
        let work = std::mem::take(&mut *self.now.lock().unwrap()).work;
        if let Some(w) = work {
            w.abort();
            let _ = w.await;
        }
    }
}

const FIXED: &str = "Whoever started this server chose where it listens to other nodes, with --node-listen or OXHIVE_NODE_LISTEN: it is changed there";

impl Manager {
    async fn listen_at(self: &Arc<Self>, port: u16, listener: Option<TcpListener>, tasks: Arc<Tasks>) {
        self.nodes.door.stop().await;
        let (m, mut first) = (self.clone(), listener);
        let mut now = self.nodes.door.now.lock().unwrap();
        (now.port, now.address) = (Some(port), first.as_ref().and_then(|l| l.local_addr().ok()));
        now.work = Some(tokio::spawn(async move {
            loop {
                let l = match first.take() {
                    Some(l) => Ok(l),
                    None => bind(port).await,
                };
                let why = match l {
                    Ok(l) => m.clone().serve_nodes(l, tasks.clone()).await.err().map_or("it stopped".into(), |e| format!("{e:#}")),
                    Err(e) => e.to_string(),
                };
                {
                    let mut now = m.nodes.door.now.lock().unwrap();
                    (now.address, now.problem) = (None, Some(format!("Port {port} could not be opened: {why}")));
                }
                tokio::time::sleep(AGAIN).await;
            }
        }));
    }

    /// Opens what was chosen before. That it cannot is told in the page: the rest of the server goes on.
    pub async fn reopen_to_nodes(self: &Arc<Self>, tasks: Arc<Tasks>) {
        let _turn = self.nodes.door.turn.lock().await;
        match self.nodes.door.saved() {
            Ok(None) => {}
            Ok(Some(port)) => self.listen_at(port, None, tasks).await,
            Err(e) => self.nodes.door.now.lock().unwrap().problem = Some(format!("What was chosen cannot be read, so other nodes cannot come in: {} ({e:#})", self.nodes.door.file.display())),
        }
    }

    /// Who would be left out without that port, or with another one.
    fn who_needs_it(&self, in_cluster: bool) -> Option<String> {
        let names: Vec<_> = self.nodes.peers().into_iter().map(|p| p.name).collect();
        if !names.is_empty() {
            return Some(format!("{} would no longer reach this node: machines are moved, managed and protected through that port. Unpair first", names.join(", ")));
        }
        in_cluster.then(|| "This node is in a cluster, and the others move machines to it through that port. Take it out of the cluster first".into())
    }

    pub async fn open_to_nodes(self: &Arc<Self>, port: u16, in_cluster: bool, tasks: Arc<Tasks>) -> Result<()> {
        let door = &self.nodes.door;
        let _turn = door.turn.lock().await;
        if door.fixed() {
            return Err(Error::conflict(FIXED));
        }
        if port < 1024 {
            return Err(Error::bad("Choose a port from 1024 to 65535"));
        }
        let (address, chosen) = { let now = door.now.lock().unwrap(); (now.address, now.port) };
        if address.is_some() && chosen == Some(port) {
            return Ok(());
        }
        if address.is_some() && let Some(why) = self.who_needs_it(in_cluster) {
            return Err(Error::conflict(why));
        }
        // It may be this very port, which was being tried again.
        if chosen == Some(port) {
            door.stop().await;
        }
        let l = bind(port).await.map_err(|e| Error::conflict(match e.kind() {
            ErrorKind::AddrInUse => format!("Something else on this node already uses port {port}: choose another one"),
            _ => format!("Port {port} could not be opened: {e}"),
        }));
        let done = match l {
            Ok(l) => door.save(Some(port)).map(|()| l),
            Err(e) => Err(e),
        };
        match done {
            Ok(l) => { self.listen_at(port, Some(l), tasks).await; Ok(()) }
            Err(e) => {
                // As it was before asking.
                if chosen == Some(port) { self.listen_at(port, None, tasks).await }
                Err(e)
            }
        }
    }

    pub async fn close_to_nodes(self: &Arc<Self>, in_cluster: bool) -> Result<()> {
        let door = &self.nodes.door;
        let _turn = door.turn.lock().await;
        if door.fixed() {
            return Err(Error::conflict(FIXED));
        }
        if let Some(why) = self.who_needs_it(in_cluster) {
            return Err(Error::conflict(why));
        }
        // First what is written: after a cut it is never open when somebody was told that it was not.
        door.save(None)?;
        door.stop().await;
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Opening {
    port: u16,
}

pub async fn open(State(app): State<App>, Json(b): Json<Opening>) -> Result<StatusCode> {
    app.manager.open_to_nodes(b.port, app.modules.in_cluster(), app.tasks.clone()).await.map(|()| StatusCode::NO_CONTENT)
}

pub async fn close(State(app): State<App>) -> Result<StatusCode> {
    app.manager.close_to_nodes(app.modules.in_cluster()).await.map(|()| StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_firewall_that_is_on_is_named() {
        let root = std::env::temp_dir().join(format!("oxhive-door-{}", crate::auth::random_hex(6).unwrap()));
        let put = |p: &str, t: &str| { let f = root.join(p); std::fs::create_dir_all(f.parent().unwrap()).unwrap(); std::fs::write(f, t).unwrap() };
        assert!(firewalls(&root).is_empty());
        put("etc/ufw/ufw.conf", "# ENABLED=yes starts it\nENABLED=no\n");
        // The one of the package, turned on.
        put("etc/nftables.conf", "table inet filter {\n chain input {\n  type filter hook input priority filter; # policy drop\n }\n}\n");
        put("etc/systemd/system/sysinit.target.wants/nftables.service", "");
        assert!(firewalls(&root).is_empty());
        put("etc/ufw/ufw.conf", "ENABLED=yes\n");
        put("etc/nftables.conf", "chain input { type filter hook input priority 0; policy drop; }\n");
        put("sys/fs/cgroup/system.slice/firewalld.service/cgroup.procs", "1\n");
        put("etc/iptables/rules.v4", "*filter\n");
        assert_eq!(firewalls(&root), ["ufw", "firewalld", "nftables", "iptables"]);
        let _ = std::fs::remove_dir_all(root);
    }
}
