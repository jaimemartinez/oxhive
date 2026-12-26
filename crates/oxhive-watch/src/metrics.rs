//! Prometheus text format. What is not known is left out: a missing series is honest, a zero is not.

use crate::engine::Engine;
use crate::rules::Rule;
use crate::source::Observation;
use std::fmt::Write;

pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

#[derive(Default)]
struct Page(String);

fn escape(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

impl Page {
    /// One family: all its samples together, as the format requires. Without samples, nothing.
    fn family(&mut self, name: &str, kind: &str, help: &str, samples: impl IntoIterator<Item = (Vec<(&'static str, String)>, f64)>) {
        let mut samples = samples.into_iter().peekable();
        if samples.peek().is_none() {
            return;
        }
        let _ = writeln!(self.0, "# HELP oxhive_{name} {help}\n# TYPE oxhive_{name} {kind}");
        for (labels, value) in samples {
            let labels: Vec<_> = labels.iter().map(|(k, v)| format!("{k}=\"{}\"", escape(v))).collect();
            let labels = if labels.is_empty() { String::new() } else { format!("{{{}}}", labels.join(",")) };
            let _ = writeln!(self.0, "oxhive_{name}{labels} {value}");
        }
    }

    fn gauge(&mut self, name: &str, help: &str, samples: impl IntoIterator<Item = (Vec<(&'static str, String)>, f64)>) {
        self.family(name, "gauge", help, samples);
    }

    fn one(&mut self, name: &str, help: &str, value: f64) {
        self.gauge(name, help, [(vec![], value)]);
    }
}

fn yes(b: bool) -> f64 {
    f64::from(u8::from(b))
}

/// `obs` is `None` when the last look is too old to be shown.
pub fn render(engine: &Engine, obs: Option<&Observation>, now: u64) -> String {
    let mut p = Page::default();
    let l = |k: &'static str, v: &dyn ToString| vec![(k, v.to_string())];
    p.gauge("build_info", "Version of this module.", [(l("version", &env!("CARGO_PKG_VERSION")), 1.0)]);
    if let Some(obs) = obs {
        p.one("last_check_timestamp_seconds", "When the other modules were last read.", obs.at as f64);
        p.gauge("source_up", "Whether each module that provides data answered. Its metrics are missing if not.",
            obs.sources().iter().filter(|s| s.state != "absent" || s.name == "vm").map(|s| (l("source", &s.name), yes(s.state == "ok"))));
        if let Some(f) = obs.vm.ok() {
            let n = &f.node;
            p.one("node_uptime_seconds", "Time since the node started.", n.uptime as f64);
            p.one("node_cpu_cores", "Processor cores of the node.", n.cores.into());
            p.one("node_cpu_usage_ratio", "Processor in use, from 0 to 1.", n.cpu_percent / 100.0);
            p.one("node_memory_total_bytes", "Memory of the node.", n.memory_total as f64);
            p.one("node_memory_used_bytes", "Memory in use on the node.", n.memory_used as f64);
            p.gauge("storage_size_bytes", "Size of the drive of the machines, of the containers and of the backups.", f.stores.iter().filter(|s| s.problem.is_none()).map(|s| (l("store", &s.name), s.total as f64)));
            p.gauge("storage_free_bytes", "Free space on that drive.", f.stores.iter().filter(|s| s.problem.is_none()).map(|s| (l("store", &s.name), s.free as f64)));

            p.gauge("vm_info", "Name of each machine.", f.vms.iter().map(|v| (vec![("vm", v.id.to_string()), ("name", v.name.clone())], 1.0)));
            const STATES: [&str; 4] = ["running", "paused", "stopped", "other"];
            p.gauge("vm_state", "1 for the state each machine is in.", f.vms.iter().flat_map(|v| {
                let state = STATES.iter().find(|s| **s == v.status).unwrap_or(&"other");
                STATES.map(|s| (vec![("vm", v.id.to_string()), ("state", s.to_string())], yes(s == *state)))
            }));
            let on = || f.vms.iter().filter(|v| v.status != "stopped");
            p.gauge("vm_cpu_cores", "Processor cores assigned.", f.vms.iter().map(|v| (l("vm", &v.id), v.cores.into())));
            p.gauge("vm_cpu_usage_ratio", "Use of its cores, from 0 to 1.", on().map(|v| (l("vm", &v.id), v.cpu_percent / 100.0)));
            p.gauge("vm_memory_limit_bytes", "Memory assigned.", f.vms.iter().map(|v| (l("vm", &v.id), v.memory as f64)));
            p.gauge("vm_memory_used_bytes", "Memory of the node it takes.", on().map(|v| (l("vm", &v.id), v.memory_used as f64)));
            p.gauge("vm_start_time_seconds", "When it was started.", on().filter_map(|v| Some((l("vm", &v.id), v.started? as f64))));

            if let Some(b) = &f.backups {
                let of = |v: &crate::source::Vm| b.vms.get(&v.id).cloned().unwrap_or_default();
                let last = || f.vms.iter().filter_map(|v| Some((l("vm", &v.id), of(v).last_good?)));
                p.gauge("vm_backups", "Verified backups of each machine.", f.vms.iter().map(|v| (l("vm", &v.id), of(v).good.into())));
                p.gauge("vm_backups_damaged", "Backups that did not pass their check.", f.vms.iter().map(|v| (l("vm", &v.id), of(v).damaged.into())));
                p.gauge("vm_backup_last_ok", "Whether the newest backup passed its check. Missing if there is none.",
                    f.vms.iter().filter(|v| b.vms.contains_key(&v.id)).map(|v| (l("vm", &v.id), yes(of(v).last_ok))));
                p.gauge("vm_backup_last_good_timestamp_seconds", "When the last verified backup was made. Missing if there is none.", last().map(|(k, t)| (k, t as f64)));
                p.gauge("vm_backup_last_good_age_seconds", "Age of the last verified backup.", last().map(|(k, t)| (k, now.saturating_sub(t) as f64)));
                p.one("backups_unreadable", "Backups whose record cannot be read.", b.unreadable.into());
            }
            if let Some(a) = &f.audit {
                p.one("audit_records", "Number of the last record of the audit log.", a.records as f64);
                p.one("audit_check", "First 48 bits of the hash of that record. Kept elsewhere, it shows later whether the log was rewritten.", a.check as f64);
                p.one("audit_failing", "Whether the audit log cannot be written.", yes(a.failing));
            }
            p.one("backups_available", "Whether the backups can be read.", yes(f.backups.is_some()));
        }
        if let Some(modules) = obs.supervisor.ok() {
            const STATES: [&str; 6] = ["starting", "running", "backoff", "failed", "stopping", "stopped"];
            p.gauge("module_state", "1 for the state each module is in.",
                modules.iter().flat_map(|m| STATES.map(|s| (vec![("module", m.name.clone()), ("state", s.into())], yes(s == m.state)))));
            p.gauge("module_healthy", "Whether it answers its check.", modules.iter().filter_map(|m| Some((l("module", &m.name), yes(m.healthy?)))));
            p.family("module_restarts_total", "counter", "Starts after the first one.", modules.iter().map(|m| (l("module", &m.name), m.restarts as f64)));
        }
        if let Some(c) = obs.cluster.ok() {
            p.one("cluster_quorum", "Whether the cluster can take decisions.", yes(c.quorum));
            if let Some(s) = c.consensus.saves {
                p.one("cluster_saves", "Whether the last change asked from this node was saved in time. Without it a majority is not enough.", yes(s));
            }
            if let Some(ms) = c.consensus.disk_ms {
                p.one("cluster_disk_seconds", "What the disk of this node takes for each write of the cluster.", ms as f64 / 1000.0);
            }
            p.gauge("cluster_node_up", "Whether each node of the cluster answers from here.", c.nodes.iter().map(|n| (l("node", &n.name), yes(n.up))));
            p.gauge("cluster_node_maintenance", "Whether it is in maintenance.", c.nodes.iter().map(|n| (l("node", &n.name), yes(n.maintenance))));
        }
    }
    let (ok, failed) = engine.tasks();
    p.family("tasks_total", "counter", "Tasks finished since this module was installed.", [(l("result", &"ok"), ok as f64), (l("result", &"error"), failed as f64)]);
    p.gauge("alerts", "Alerts under way of each rule.", Rule::ALL.map(|r| (l("rule", &r.spec().name), engine.firing().filter(|a| a.rule == r).count() as f64)));
    p.gauge("alert_active", "1 for each alert under way.", engine.firing().map(|a| (l("alert", &a.key), 1.0)));
    let d: Vec<_> = engine.destinations().into_iter().map(|n| (engine.delivery(&n), n)).collect();
    p.gauge("notifications_queued", "Messages not delivered yet.", d.iter().map(|((_, q), n)| (l("destination", n), *q as f64)));
    p.gauge("notifications_failing", "Whether the last attempt failed.", d.iter().map(|((s, _), n)| (l("destination", n), yes(s.error.is_some()))));
    p.family("notifications_sent_total", "counter", "Messages delivered.", d.iter().map(|((s, _), n)| (l("destination", n), s.sent as f64)));
    p.family("notifications_dropped_total", "counter", "Messages given up.", d.iter().map(|((s, _), n)| (l("destination", n), s.dropped as f64)));
    p.0
}
