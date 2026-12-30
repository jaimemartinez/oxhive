//! What processor the machines of this node see, by what each node of the cluster can give (`cpu.rs`).
//!
//! It is asked to QEMU once, and again if its program changes. The other nodes hear it with the greeting of the networks between
//! nodes, and what each one said last stays written, so that one that is switched off goes on counting.

use super::*;
use crate::cpu::{self, GENERATIONS, Generation, Level, Offered, Part};
use std::time::SystemTime;

#[derive(Default)]
pub(super) struct Processors {
    /// With the program that said it.
    asked: tokio::sync::Mutex<Option<(Binary, Arc<Asked>)>>,
    /// The last time that it did not answer, and why.
    failed: Mutex<Option<(Instant, String)>>,
    /// The names of the nodes of the cluster the last time that they were known.
    kin: Mutex<Option<Vec<String>>>,
}

/// Which program it is: when it is updated, it is another one.
pub(super) type Binary = (PathBuf, Option<SystemTime>, u64);

pub(super) fn binary(program: &Path) -> Binary {
    let file = std::fs::metadata(program);
    (program.into(), file.as_ref().ok().and_then(|m| m.modified().ok()), file.map_or(0, |m| m.len()))
}

pub(super) struct Asked {
    pub(super) offered: Offered,
    /// All that each model has here.
    contents: BTreeMap<String, BTreeSet<String>>,
}

/// Another node, and what it said.
struct Other {
    name: String,
    said: Option<Offered>,
}

/// It is not asked again before this if it did not answer: every start would wait for it.
const AGAIN: Duration = Duration::from_secs(60);

impl Manager {
    fn has_levels(&self) -> bool {
        self.accel.first().is_some_and(|a| a == "kvm")
    }

    /// What this node can give. An error if its QEMU does not say it.
    pub(super) async fn asked_processor(&self) -> anyhow::Result<Arc<Asked>> {
        anyhow::ensure!(self.has_levels(), "this node does not have KVM, so its machines have a processor made by QEMU");
        let mut asked = self.processors.asked.lock().await;
        let now = binary(&self.tools.system);
        if let Some((program, a)) = &*asked && *program == now {
            return Ok(a.clone());
        }
        if let Some((when, why)) = &*self.processors.failed.lock().unwrap() && when.elapsed() < AGAIN {
            anyhow::bail!("{why}");
        }
        match self.ask_processor().await {
            Ok(a) => {
                let a = Arc::new(a);
                *asked = Some((now, a.clone()));
                *self.processors.failed.lock().unwrap() = None;
                Ok(a)
            }
            Err(e) => {
                eprintln!("Warning: QEMU does not say what processors this node can give to its machines: {e:#}");
                *self.processors.failed.lock().unwrap() = Some((Instant::now(), format!("{e:#}")));
                Err(e)
            }
        }
    }

    async fn ask_processor(&self) -> anyhow::Result<Asked> {
        let dir = self.data.join("processor");
        std::fs::create_dir_all(&dir)?;
        let reach = Reach { kvm: true, ..Default::default() };
        let args = |qmp: &Endpoint| ["-machine", "none,accel=kvm", "-nodefaults", "-display", "none", "-qmp", &qemu::qmp_option(qmp)].map(String::from).to_vec();
        let mut h = self.launch_helper(&dir, &reach, args).await?;
        let version = h.exec("query-version", None).await?["qemu"].take();
        let number = |k: &str| version[k].as_u64().unwrap_or(0);
        let definitions = h.exec("query-cpu-definitions", None).await?;
        let mut full = BTreeMap::new();
        let known: Vec<&str> = definitions.as_array().into_iter().flatten().filter_map(|d| d["name"].as_str()).collect();
        for model in std::iter::once("max").chain(GENERATIONS.iter().map(Generation::model)).filter(|m| known.contains(m)) {
            let args = json!({ "type": "full", "model": { "name": model } });
            full.insert(model.to_string(), h.exec("query-cpu-model-expansion", Some(args)).await?["model"]["props"].take());
        }
        h.close().await?;
        let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let most = full.remove("max").context("it does not know the processor of this node")?;
        let read = Offered::read(&info, (number("major"), number("minor")), &definitions, &most, &full);
        let offered = Offered { faults: cpu::faults_here(), ..read };
        Ok(Asked { offered, contents: full.iter().map(|(m, p)| (m.clone(), cpu::on(p))).collect() })
    }

    /// For the greeting of the other nodes.
    pub(super) async fn processor_to_tell(&self) -> Option<Value> {
        if !self.has_levels() {
            return None;
        }
        self.asked_processor().await.ok().and_then(|a| serde_json::to_value(&a.offered).ok())
    }

    /// The other nodes of the cluster, or the paired ones if there is none.
    async fn processors_beside(&self) -> Vec<Other> {
        let kin = match self.kin_names().await {
            Some(names) => {
                *self.processors.kin.lock().unwrap() = Some(names.clone());
                Some(names)
            }
            None => self.processors.kin.lock().unwrap().clone(),
        };
        let heard = self.processors_heard();
        let mut all: Vec<Other> = self.nodes.peers().into_iter()
            .filter(|p| kin.as_ref().is_none_or(|k| k.iter().any(|n| n.eq_ignore_ascii_case(&p.name))))
            .map(|p| Other { said: heard.get(&p.fingerprint).cloned(), name: p.name }).collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all
    }

    /// The processor with which a machine starts now. Nothing: all that this node has.
    pub(super) async fn level_of(&self, s: &Settings) -> Result<Option<Level>> {
        let Some(chosen) = s.processor.as_deref().filter(|p| *p != cpu::NODE && s.arch() == Arch::X86_64) else { return Ok(None) };
        if !self.has_levels() {
            return Ok(None);
        }
        let shared = chosen == cpu::SHARED;
        let asked = match self.asked_processor().await {
            Ok(a) => a,
            // It is better on than off, and the page says it.
            Err(_) if shared => return Ok(None),
            Err(e) => return Err(Error::conflict(format!("It is not known whether this node can give the machine the processor that was chosen for it: {e:#}"))),
        };
        let beside = self.processors_beside().await;
        let own = &asked.offered;
        let (all, _) = cpu::together(own, &beside.iter().map(|o| o.said.as_ref()).collect::<Vec<_>>());
        if shared {
            return Ok(cpu::best(&all).and_then(|g| Level::new(g, &all, s.nests())));
        }
        let g = cpu::generation(chosen).ok_or_else(|| Error::conflict("This version of Oxhive does not know the processor that was chosen for the machine: update it, or choose another one"))?;
        // Only those that can give it: with the rest it does not count.
        let able: Vec<&Offered> = all.into_iter().filter(|o| cpu::best_is(g, o)).collect();
        match Level::new(g, &able, s.nests()).filter(|_| cpu::best_is(g, own)) {
            Some(l) => Ok(Some(l)),
            None => Err(Error::conflict(format!("This node cannot give the machine the processor that was chosen for it ({}): {}. Choose another one in its settings", g.text, cpu::lacking(g, own)))),
        }
    }

    /// What can be chosen, what each choice loses and which node holds the others back.
    pub async fn processors_view(&self) -> Value {
        let asked = match self.asked_processor().await {
            Ok(a) => a,
            Err(e) => return json!({ "able": false, "why": format!("{e:#}") }),
        };
        let own = &asked.offered;
        let beside = self.processors_beside().await;
        let said: Vec<Option<&Offered>> = beside.iter().map(|o| o.said.as_ref()).collect();
        let (all, parts) = cpu::together(own, &said);
        let view = |g: &Generation, all: &[&Offered]| {
            let l = Level::new(g, all, false)?;
            let lost = cpu::loss(own, &l, asked.contents.get(&l.model));
            Some(json!({ "id": g.id, "text": g.text, "loses": lost.words, "names": lost.names, "protections": lost.protections, "unseen": cpu::unseen(&l, all.iter().map(|o| &o.faults)) }))
        };
        let shared = cpu::best(&all).and_then(|g| view(g, &all));
        let levels: Vec<Value> = GENERATIONS.iter().rev().filter(|g| cpu::best_is(g, own)).filter_map(|g| {
            let able: Vec<&Offered> = all.iter().copied().filter(|o| cpu::best_is(g, o)).collect();
            let mut v = view(g, &able)?;
            // Where the machine could not start, by itself or by high availability.
            v["not_in"] = json!(beside.iter().filter(|o| o.said.as_ref().is_none_or(|s| !cpu::best_is(g, s))).map(|o| &o.name).collect::<Vec<_>>());
            Some(v)
        }).collect();
        // The place of each one that counts, after this node.
        let mut at = 0;
        let nodes: Vec<Value> = beside.iter().zip(&parts).map(|(o, part)| {
            let holds = if *part == Part::Counts { at += 1; cpu::holds(&all, at) } else { None };
            let s = o.said.as_ref();
            json!({
                "name": o.name, "part": part, "holds": holds, "processor": s.map(|s| &s.name), "maker": s.map(|s| &s.maker), "qemu": s.map(|s| qemu_text(s.qemu)),
                "inside": s.is_some_and(|s| s.inside), "level": s.and_then(Offered::generation).map(|g| g.text), "unprotected": s.map(Offered::unprotected).unwrap_or_default(),
            })
        }).collect();
        json!({
            "able": true,
            "node": { "name": System::host_name(), "processor": own.name, "maker": own.maker, "qemu": qemu_text(own.qemu), "inside": own.inside, "level": own.generation().map(|g| g.text), "unprotected": own.unprotected() },
            "shared": shared,
            "levels": levels,
            "nodes": nodes,
        })
    }

    /// What there is to know before a running machine goes to that node: it can also be that it does not come back.
    pub(super) fn about_going(&self, node: &str, version: (u64, u64), level: Option<&Level>) -> Vec<String> {
        let Some(there) = self.processors_heard().remove(node) else { return vec![] };
        let mut all = vec![];
        if there.inside {
            all.push("That node is itself a virtual machine. Between nodes like that, a few machines of every hundred crashed just after moving while they ran, also with QEMU alone. If this one matters, move it switched off".into());
        }
        if there.qemu > version {
            all.push(format!("Its QEMU is {} and this machine runs on {}. A running machine only goes to the same version or to a later one, so it cannot come back while it runs until this node has QEMU {} too. Switched off, it can always come back", qemu_text(there.qemu), qemu_text(version), qemu_text(there.qemu)));
        }
        if level.is_some() && !there.scales && crate::cpu::name_here().is_some_and(|here| here != there.name) {
            all.push("Its processor is another one and cannot keep the rhythm of the clock that this machine has seen until now. Linux and Windows notice it and go on, but a program that counts time with the processor itself may be wrong until the machine is switched off and on".into());
        }
        // Only what is new for it: the rest was said when it was chosen.
        let new: BTreeSet<String> = there.faults.difference(&crate::cpu::faults_here()).cloned().collect();
        let unseen = level.map(|l| crate::cpu::unseen(l, [&new])).unwrap_or_default();
        if !unseen.is_empty() {
            all.push(format!("Its processor has faults that this one does not have, and the system of the machine will not protect its programs from each other against them, because it sees an older processor: {}. What keeps the machines apart is done by the node", unseen.join(", ")));
        }
        let bare = level.map(|l| crate::cpu::bare(l, &there)).unwrap_or_default();
        if !bare.is_empty() {
            all.push(format!("This machine was started without what its system needs against {}, and that node has it: switch the machine off and on there to have it", bare.join(", ")));
        }
        all
    }
}

fn qemu_text(v: (u64, u64)) -> String {
    format!("{}.{}", v.0, v.1)
}
