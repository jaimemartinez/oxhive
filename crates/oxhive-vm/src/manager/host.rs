//! Shuts the machines down together with their node.
//!
//! This is not done by the server: it may be stopped, dead or being upgraded, and closing it must
//! never touch a machine. It is a separate command that systemd runs once the server is closed,
//! and that works with nothing but the data folder.

use super::*;
use crate::tasks::Tasks;
use futures_util::future::join_all;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// For each machine.
    pub each: Duration,
    /// For all of them. When it runs out, those left are switched off.
    pub all: Duration,
}

/// The opposite of the automatic start: first those started by hand, on which nothing depends,
/// and then the last ones to start. Those with the same order go together.
fn groups(vms: &[Vm]) -> Vec<Vec<u32>> {
    let mut by: BTreeMap<Option<u32>, Vec<u32>> = BTreeMap::new();
    for v in vms {
        by.entry(v.settings.autostart.map(|a| a.order)).or_default().push(v.id);
    }
    let by_hand = by.remove(&None);
    by_hand.into_iter().chain(by.into_values().rev()).collect()
}

/// What each group may use, so that one that hangs does not leave the next ones without time.
fn share(l: Limits, left: Duration, groups: usize) -> Duration {
    l.each.min(left / groups.max(1) as u32)
}

impl Manager {
    /// Shuts down every running machine and returns once their processes are gone, or it is out of
    /// time. The server must be closed: QEMU serves only one of us.
    pub async fn leave_with_node(self: &Arc<Self>, tasks: &Arc<Tasks>, limits: Limits) {
        let end = Instant::now() + limits.all;
        // One that hangs must not spend the time of the others.
        join_all(self.entries().iter().map(|e| tokio::time::timeout(Duration::from_secs(20), self.adopt_one(e)))).await;
        let vms: Vec<Vm> = self.entries().iter().filter(|e| e.runtime().is_some()).map(|e| e.vm()).collect();
        self.start_again(&vms);
        let groups = groups(&vms);
        for (i, group) in groups.iter().enumerate() {
            let limit = share(limits, end.saturating_duration_since(Instant::now()), groups.len() - i);
            let names: Vec<_> = group.iter().map(u32::to_string).collect();
            println!("Shutting down {} (at most {} s)", names.join(", "), limit.as_secs());
            let work: Vec<_> = group.iter().map(|id| {
                let (this, id) = (self.clone(), *id);
                tasks.spawn("shut down with the node", Some(id), "oxhive", async move { this.leave_or_else(id, limit).await })
            }).collect();
            join_all(work.iter().map(|t| tasks.finished(*t))).await;
            for t in work.iter().filter_map(|t| tasks.get(*t)) {
                println!("Machine {}: {}", t.vm.unwrap_or_default(), t.message.as_deref().unwrap_or("shut down"));
            }
        }
    }

    async fn leave_or_else(&self, id: u32, limit: Duration) -> Result<Option<String>> {
        let e = self.entry(id)?;
        let Some(rt) = e.runtime() else { return Ok(None) };
        if e.require_not_handed().is_err() {
            return Ok(Some("Left as it is: it was handed over to another node".into()));
        }
        // Nobody wanted it off: it may go on somewhere else.
        e.ha.expect(Some(ha::Off::Ended));
        if e.start.call_off() {
            let _op = e.op.lock().await;
            if e.runtime().is_none() {
                return Ok(None);
            }
        }
        let ask = async {
            let status = e.qmp("query-status", None).await?["status"].take();
            if status != "running" {
                // A paused guest cannot shut down. If it was leaving for another node, it no longer is.
                let _ = e.qmp("migrate_cancel", None).await;
                e.qmp("cont", None).await?;
            }
            self.leave(&e, rt.pid, limit).await
        };
        let why = match tokio::time::timeout(limit, ask).await {
            Ok(Ok(true)) => return Ok(None),
            Ok(Err(err)) => err.message,
            _ => format!("The guest did not shut down within {} s", limit.as_secs()),
        };
        self.power_off(&e, &rt).await?;
        Err(anyhow::anyhow!("{why}, so it was switched off").into())
    }
}

#[cfg(test)]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;
    use crate::agent::Line;
    use crate::agent::fake::{Agent, Mood};
    use crate::tasks::State;

    #[test]
    fn goes_in_the_opposite_order_with_a_share_for_each() {
        let vm = |id: u32, order: Option<u32>| -> Vm {
            let auto = order.map(|o| json!({ "order": o }));
            serde_json::from_value(json!({ "id": id, "disks": [], "settings": { "name": "a", "cores": 1, "memory_mib": 64, "autostart": auto } })).unwrap()
        };
        let all = [vm(100, Some(1)), vm(101, None), vm(102, Some(5)), vm(103, Some(1)), vm(104, None), vm(105, Some(0))];
        assert_eq!(groups(&all), [vec![101, 104], vec![102], vec![100, 103], vec![105]]);
        assert!(groups(&[]).is_empty());
        let (s, l) = (Duration::from_secs, Limits { each: Duration::from_secs(90), all: Duration::from_secs(300) });
        assert_eq!([share(l, s(300), 1), share(l, s(300), 3), share(l, s(300), 6), share(l, s(0), 2)], [s(90), s(90), s(50), s(0)]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn leaves_nothing_running_and_remembers_it() {
        let lab = Lab::new().await;
        let settings = |name: &str, order: Option<u32>| serde_json::from_value(json!({ "name": name, "cores": 1, "memory_mib": 64, "networks": [], "autostart": order.map(|o| json!({ "order": o })) })).unwrap();
        for (name, order) in [("hand", None), ("last", Some(9)), ("off", Some(3))] {
            lab.0.create(None, settings(name, order), vec![]).await.unwrap();
        }
        // The server that was there before had already started everything in this boot.
        lab.0.pretend_all_started();
        for id in [100, 101, 102] {
            lab.0.start(id).await.unwrap();
        }
        lab.0.command(101, "stop").await.unwrap();
        lab.0.disconnect().await;

        let second = Lab::open(&lab.1);
        let tasks = Arc::new(Tasks::load(lab.1.join("tasks.jsonl")));
        // It has no system inside, so only the limit gets it out.
        let agent = Agent::new(Mood::Good).await;
        *second.entry(102).unwrap().guest.fake.lock().unwrap() = Some(Line::Open(agent.endpoint()));
        let begun = Instant::now();
        second.leave_with_node(&tasks, Limits { each: Duration::from_secs(3), all: Duration::from_secs(9) }).await;
        assert!(begun.elapsed() < Duration::from_secs(60));
        assert!(second.entries().iter().all(|e| e.runtime().is_none()));
        assert!(agent.saw("guest-shutdown"), "it was asked nicely first");
        let log: Vec<_> = tasks.list().into_iter().rev().map(|t| (t.vm.unwrap(), t.state)).collect();
        assert_eq!(log, [(101, State::Error), (102, State::Error), (100, State::Error)]);
        assert!(tasks.list()[0].message.as_ref().unwrap().contains("switched off"));
        let mut told = vec![];
        tasks.audit.read(|e| { told.push(e.text()); std::ops::ControlFlow::Continue(()) }).unwrap();
        assert!(told.len() == 3 && told.iter().all(|t| t.starts_with("Oxhive could not shut down machine")), "{told:?}");

        // In the same boot, the next server starts what was on and starts with the node, in order.
        assert_eq!(Lab::open(&lab.1).planned(), [100, 102]);
        lab.0.adopt().await;
    }
}
