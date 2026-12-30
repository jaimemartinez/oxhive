//! How long the queues of the VirtIO devices are, which says whether another QEMU can go on with the memory of a machine.
//!
//! The last revisions of QEMU 10.0 and 11.0, as that of Debian 13 since its 10.0.13, make all of them of 1024 places. From 11.1 on each device
//! has its own length again, and QEMU refuses a memory with longer ones, once all of it has arrived
//! (<https://gitlab.com/qemu-project/qemu/-/work_items/5019>). Nothing in the number of the version says it, because each distribution
//! brings corrections to its own. So both are asked: the QEMU of the machine how long they are, and the other one, how long it makes them for
//! that type of machine. If one day it makes them as long, the machine goes.

use super::backup::Helper;
use super::processors::Binary;
use super::*;

const LONGEST: u64 = 1024;

/// The first one that looks at it. Those before take any length: whatever they receive, they have room for 1024.
pub(super) const LOOKS: (u64, u64) = (11, 1);

/// By program and question, which one it was then and what it wrote.
type Told = BTreeMap<(PathBuf, &'static str), (Binary, String)>;

#[derive(Default)]
pub(super) struct Queues {
    /// By program and type of machine, whether it makes them long.
    asked: tokio::sync::Mutex<BTreeMap<(String, String), bool>>,
    /// What each program said of itself, by what it was asked.
    pub(super) told: Mutex<Told>,
}

/// The queue in which the length of that device is its own. In a network card a person may choose that of the first one.
fn telling(device: &str) -> u64 {
    (device == "virtio-net") as u64
}

/// The one that the system inside uses is looked at too: it stays when the machine goes to a QEMU that makes them of another length.
fn is_long(status: &Value) -> bool {
    ["vring-num", "vring-num-default"].iter().any(|n| status[n].as_u64() == Some(LONGEST))
}

/// As `--version` writes it, with the revision of the distribution.
fn revision(v: &Value) -> String {
    let package = v["package"].as_str().filter(|p| !p.is_empty()).map(|p| format!(" ({p})")).unwrap_or_default();
    format!("{}.{}.{}{package}", v["qemu"]["major"], v["qemu"]["minor"], v["qemu"]["micro"])
}

impl Entry {
    /// The revision of its QEMU, if the queues are long. Nothing too if it does not say it, as one from before 7.2.
    pub(super) async fn long_queues(&self) -> Option<String> {
        let all = self.qmp("x-query-virtio", None).await.ok()?;
        for d in all.as_array()? {
            let ask = json!({ "path": d["path"], "queue": telling(d["name"].as_str().unwrap_or_default()) });
            if self.qmp("x-query-virtio-queue-status", Some(ask)).await.is_ok_and(|s| is_long(&s)) {
                return self.qmp("query-version", None).await.ok().map(|v| revision(&v));
            }
        }
        None
    }
}

impl Manager {
    /// What the QEMU of this node writes when it is asked that, which only changes with the program. To know whether a machine can come,
    /// another node asks every few seconds, and on a node with much to do each start of QEMU may take seconds.
    pub(super) async fn told_by_qemu(&self, arch: Arch, what: &'static str) -> anyhow::Result<String> {
        let tools = self.tools.of(arch);
        let (key, now) = ((tools.system.clone(), what), processors::binary(&tools.system));
        if let Some((program, text)) = self.queues.told.lock().unwrap().get(&key)
            && *program == now
        {
            return Ok(text.clone());
        }
        let mut cmd = Program::qemu(&tools, Default::default());
        cmd.args(what.split(' ')).kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(20), cmd.output()).await.map_err(|_| anyhow::anyhow!("QEMU does not answer"))??;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        // One that failed is asked again.
        if out.status.success() && !text.is_empty() {
            self.queues.told.lock().unwrap().insert(key, (now, text.clone()));
        }
        Ok(text)
    }

    /// Whether the QEMU of this node can go on with a machine of that type with long queues, made by that revision.
    pub(super) async fn takes_long_queues(&self, arch: Arch, machine: &str, made_by: &str) -> anyhow::Result<bool> {
        anyhow::ensure!(crate::model::is_safe_name(machine, 64), "invalid type of machine");
        let tools = self.tools.of(arch);
        let version = self.told_by_qemu(arch, "--version").await?.lines().next().unwrap_or_default().trim().to_string();
        if version.ends_with(&format!(" {made_by}")) {
            return Ok(true);
        }
        let key = (version, machine.to_string());
        // One at a time: they all use the same folder.
        let mut asked = self.queues.asked.lock().await;
        if let Some(long) = asked.get(&key) {
            return Ok(*long);
        }
        let dir = self.data.join("queues");
        std::fs::create_dir_all(&dir)?;
        let args = |qmp: &Endpoint| ["-machine", machine, "-accel", qemu::TRANSLATES, "-S", "-m", "64", "-nodefaults", "-display", "none", "-device", "virtio-rng-pci", "-qmp", &qemu::qmp_option(qmp)].map(String::from).to_vec();
        let mut h = self.launch_helper_with(&tools, &dir, &Reach::default(), &[], args).await?;
        let long = Self::first_is_long(&mut h).await;
        h.close().await?;
        let long = long?;
        asked.insert(key, long);
        Ok(long)
    }

    async fn first_is_long(h: &mut Helper) -> anyhow::Result<bool> {
        let all = h.exec("x-query-virtio", None).await?;
        Ok(is_long(&h.exec("x-query-virtio-queue-status", Some(json!({ "path": all[0]["path"], "queue": 0 }))).await?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_revision_is_written_as_the_program_writes_it() {
        let v = json!({ "qemu": { "major": 10, "minor": 0, "micro": 13 }, "package": "Debian 1:10.0.13+ds-0+deb13u1" });
        assert_eq!(revision(&v), "10.0.13 (Debian 1:10.0.13+ds-0+deb13u1)");
        assert_eq!(revision(&json!({ "qemu": { "major": 11, "minor": 1, "micro": 0 }, "package": "" })), "11.1.0");
        assert!(is_long(&json!({ "vring-num": 256, "vring-num-default": 1024 })) && !is_long(&json!({ "vring-num-default": 256 })) && !is_long(&json!({})));
        assert!(is_long(&json!({ "vring-num": 1024, "vring-num-default": 256 })), "it came from one that makes them long");
        assert_eq!((telling("virtio-net"), telling("virtio-blk")), (1, 0));
    }
}
