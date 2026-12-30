//! Measures what the machines and the node use, for their history and for Prometheus.
//!
//! In a task of its own, and each machine apart: a QEMU that hangs, a guest that does not answer or
//! a drive that is gone lose their own samples and hold up nobody.

use super::*;
use crate::metrics::{METRICS, Metric::{self, *}, RANGES, Series};
use axum::http::StatusCode;
use std::fmt::Write;
use std::sync::atomic::AtomicU64;

/// Name, help and value.
type Counter<T, V> = (&'static str, &'static str, fn(&T) -> V);

/// For the processor and the memory.
const EVERY: u64 = 2;
/// For what has to be asked, which is the finest step that is kept.
const COUNT: u64 = 10;
const SIZE: Duration = Duration::from_secs(60);
/// The most that a power cut loses, besides what the system had not written yet.
const SAVE: Duration = Duration::from_secs(300);
/// Longer than this between two readings and nobody knows when it happened.
const STALE: Duration = Duration::from_secs(25);

/// Counters that only grow, until whoever counts starts again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Disk {
    read: u64,
    written: u64,
    reads: u64,
    writes: u64,
    /// Nanoseconds spent in all of them.
    reading: u64,
    writing: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Traffic {
    /// Counted by the guest, because the node cannot tell.
    by_guest: bool,
    received: u64,
    sent: u64,
}

/// The last reading of each thing, and when.
#[derive(Clone, Default)]
struct Now {
    /// Of the process it is about.
    pid: u32,
    usage: Option<(Instant, f32, u64)>,
    disk: Option<(Instant, Disk)>,
    traffic: Option<(Instant, Traffic)>,
    space: Option<(Instant, u64)>,
}

/// What is known of the use of a machine, or of the node.
#[derive(Default)]
pub(super) struct Meter {
    pub(super) history: Arc<Series>,
    now: Mutex<Now>,
    counting: AtomicBool,
    sizing: AtomicBool,
}

/// For the node only.
#[derive(Default)]
pub(super) struct Saving {
    under_way: AtomicBool,
    problem: Mutex<Option<String>>,
    /// Size of the drive of the data folder.
    drive: AtomicU64,
}

pub(super) fn unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Frees the turn however the work ends.
struct Turn(Arc<Entry>, fn(&Entry) -> &AtomicBool);
impl Turn {
    fn take(e: &Arc<Entry>, of: fn(&Entry) -> &AtomicBool) -> Option<Self> {
        (!of(e).swap(true, Ordering::AcqRel)).then(|| Self(e.clone(), of))
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        self.1(&self.0).store(false, Ordering::Release);
    }
}

impl Now {
    /// Another process counts from the beginning.
    fn of(&mut self, pid: u32) -> &mut Self {
        if self.pid != pid {
            *self = Self { pid, ..Default::default() };
        }
        self
    }

    fn disk(&mut self, at: Instant, d: Disk) -> Vec<(Metric, f64, f64)> {
        let mut out = vec![];
        if let Some((before, b)) = self.disk.replace((at, d)).filter(|(b, _)| at - *b <= STALE && at > *b) {
            let secs = (at - before).as_secs_f64();
            let grew = |new: u64, old: u64| new.checked_sub(old).map(|n| n as f64);
            for (m, new, old) in [(DiskRead, d.read, b.read), (DiskWrite, d.written, b.written)] {
                out.extend(grew(new, old).map(|n| (m, n / secs, secs)));
            }
            for (m, n, t) in [(ReadTime, grew(d.reads, b.reads), grew(d.reading, b.reading)), (WriteTime, grew(d.writes, b.writes), grew(d.writing, b.writing))] {
                // With no operations there is nothing that took any time.
                out.extend(n.zip(t).filter(|(n, _)| *n > 0.0).map(|(n, t)| (m, t / n / 1e6, n)));
            }
        }
        out
    }

    fn traffic(&mut self, at: Instant, t: Traffic) -> Vec<(Metric, f64, f64)> {
        let Some((before, b)) = self.traffic.replace((at, t)).filter(|(b, o)| at - *b <= STALE && at > *b && o.by_guest == t.by_guest) else { return vec![] };
        let secs = (at - before).as_secs_f64();
        let names = if t.by_guest { [GuestIn, GuestOut] } else { [NetIn, NetOut] };
        let grew = [(t.received, b.received), (t.sent, b.sent)].map(|(new, old)| new.checked_sub(old));
        names.into_iter().zip(grew).filter_map(|(m, n)| Some((m, n? as f64 / secs, secs))).collect()
    }
}

/// From `query-blockstats`: the disks of the machine, without its ISO image or its firmware.
fn blocks(stats: &Value) -> Disk {
    let mut d = Disk::default();
    for b in stats.as_array().into_iter().flatten().filter(|b| b["device"].as_str().is_some_and(|n| n.starts_with("disk"))) {
        let n = |k: &str| b["stats"][k].as_u64().unwrap_or(0);
        d.read += n("rd_bytes");
        d.written += n("wr_bytes");
        d.reads += n("rd_operations");
        d.writes += n("wr_operations");
        d.reading += n("rd_total_time_ns");
        d.writing += n("wr_total_time_ns");
    }
    d
}

/// `/proc/diskstats`, only of whole drives: what is built on them (partitions, LVM, RAID) would count twice.
fn drives(text: &str, whole: impl Fn(&str) -> bool) -> Option<Disk> {
    let (mut d, mut any) = (Disk::default(), false);
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 11 || !whole(f[2]) {
            continue;
        }
        let n = |i: usize| f[i].parse::<u64>().unwrap_or(0);
        any = true;
        d.reads += n(3);
        d.read += n(5) * 512;
        d.reading += n(6) * 1_000_000;
        d.writes += n(7);
        d.written += n(9) * 512;
        d.writing += n(10) * 1_000_000;
    }
    any.then_some(d)
}

/// `/proc/net/dev`, only of real cards: bridges and tunnels carry the same again.
fn cards(text: &str, real: impl Fn(&str) -> bool) -> Option<Traffic> {
    let (mut t, mut any) = (Traffic::default(), false);
    for (name, rest) in text.lines().filter_map(|l| l.split_once(':')) {
        let f: Vec<u64> = rest.split_whitespace().map(|v| v.parse().unwrap_or(0)).collect();
        if real(name.trim()) && f.len() > 8 {
            any = true;
            t.received += f[0];
            t.sent += f[8];
        }
    }
    any.then_some(t)
}

/// Only on Linux: elsewhere it is not measured.
fn node_counters() -> (Option<Disk>, Option<Traffic>) {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let has = |dir: &str, name: &str| Path::new(dir).join(name).join("device").exists();
    (drives(&read("/proc/diskstats"), |n| has("/sys/block", n) && !n.starts_with("sr")), cards(&read("/proc/net/dev"), |n| has("/sys/class/net", n)))
}

/// The interfaces of the node that a QEMU has open, as the kernel tells.
#[cfg(target_os = "linux")]
fn taps(pid: u32) -> Vec<String> {
    let of = |f: std::fs::DirEntry| {
        let text = std::fs::read_to_string(f.path()).ok()?;
        text.lines().find_map(|l| l.strip_prefix("iff:")).map(|n| n.trim().to_string()).filter(|n| is_safe_name(n, 15))
    };
    let mut all: Vec<_> = std::fs::read_dir(format!("/proc/{pid}/fdinfo")).into_iter().flatten().flatten().filter_map(of).collect();
    all.sort();
    all.dedup();
    all
}
#[cfg(not(target_os = "linux"))]
fn taps(_: u32) -> Vec<String> {
    vec![]
}

/// What the machine receives is what its interface sends.
fn tapped(names: &[String]) -> Option<Traffic> {
    let n = |name: &str, what: &str| std::fs::read_to_string(format!("/sys/class/net/{name}/statistics/{what}")).ok()?.trim().parse::<u64>().ok();
    let mut t = Traffic::default();
    for name in names {
        t.received += n(name, "tx_bytes")?;
        t.sent += n(name, "rx_bytes")?;
    }
    Some(t)
}

/// What a file takes, which is less than its size if it has holes.
fn taken(path: &Path) -> std::io::Result<u64> {
    let m = std::fs::metadata(path)?;
    #[cfg(unix)]
    return Ok(std::os::unix::fs::MetadataExt::blocks(&m) * 512);
    #[cfg(not(unix))]
    Ok(m.len())
}

impl Manager {
    fn history_file(&self, id: Option<u32>) -> PathBuf {
        match id {
            // In its folder, so it goes away with the machine whatever happens.
            Some(id) => self.vm_dir(id).join("metrics.bin"),
            None => self.data.join("metrics.bin"),
        }
    }

    pub async fn follow_usage(self: Arc<Self>) {
        let (mut sys, mut busy) = (crate::process::node(), super::busy::Busy::default());
        // The processor is measured between two looks, and one may come late.
        let mut looked: BTreeMap<u32, Instant> = BTreeMap::new();
        let (mut last, mut counted) = (None::<Instant>, 0);
        let (mut sized, mut saved) = (None::<Instant>, Instant::now());
        loop {
            let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
            let left = EVERY * 1000 - ms % (EVERY * 1000);
            tokio::time::sleep(Duration::from_millis(if left < 500 { left + EVERY * 1000 } else { left })).await;
            let (now, wall) = (Instant::now(), unix());
            let entries = self.entries();

            busy.look(&mut sys);
            sys.refresh_memory();
            let since = |t: Instant| (now - t <= STALE).then(|| (now - t).as_secs_f64());
            if let Some(secs) = last.and_then(since) {
                let (total, free) = crate::process::memory(&sys);
                let (cpu, memory) = (busy.percent(), total - free);
                self.meter.now.lock().unwrap().usage = Some((now, cpu, memory));
                self.meter.history.add(wall, &[(Cpu, cpu.clamp(0.0, 100.0).into(), secs), (Memory, memory as f64, secs)]);
            }
            last = Some(now);
            self.look_at_processes(&mut sys, &entries, &mut looked, now, wall);

            // Close to the end of each step, so that it is about that step.
            let slot = wall / COUNT;
            if slot != counted && wall % COUNT >= COUNT - EVERY || slot > counted + 1 {
                counted = slot;
                self.count_node(now, wall);
                for e in &entries {
                    self.count_vm(e);
                }
            }
            if sized.is_none_or(|t| t.elapsed() >= SIZE) {
                sized = Some(now);
                self.size_all(&entries);
            }
            if saved.elapsed() >= SAVE && !self.saving.under_way.swap(true, Ordering::AcqRel) {
                saved = now;
                let this = self.clone();
                tokio::spawn(async move {
                    this.save_usage().await;
                    this.saving.under_way.store(false, Ordering::Release);
                });
            }
        }
    }

    fn look_at_processes(&self, sys: &mut System, entries: &[Arc<Entry>], looked: &mut BTreeMap<u32, Instant>, now: Instant, wall: u64) {
        let on: Vec<(u32, &Arc<Entry>)> = entries.iter().filter_map(|e| Some((e.runtime()?.pid, e))).collect();
        looked.retain(|pid, _| on.iter().any(|(p, _)| p == pid));
        let pids: Vec<Pid> = on.iter().map(|(p, _)| Pid::from_u32(*p)).collect();
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), true, ProcessRefreshKind::nothing().with_cpu().with_memory());
        for (pid, e) in on {
            let Some(p) = sys.process(Pid::from_u32(pid)).filter(|p| p.name().to_string_lossy().starts_with("qemu-system")) else {
                looked.remove(&pid);
                continue;
            };
            let Some(before) = looked.insert(pid, now).filter(|t| now - *t <= STALE) else { continue };
            let (cpu, memory, secs) = ((p.cpu_usage() / e.vm().settings.cores as f32).clamp(0.0, 100.0), p.memory(), (now - before).as_secs_f64());
            e.meter.now.lock().unwrap().of(pid).usage = Some((now, cpu, memory));
            e.meter.history.add(wall, &[(Cpu, cpu.into(), secs), (Memory, memory as f64, secs)]);
        }
    }

    fn count_node(&self, now: Instant, wall: u64) {
        let (disk, traffic) = node_counters();
        let mut n = self.meter.now.lock().unwrap();
        let mut got = disk.map(|d| n.disk(now, d)).unwrap_or_default();
        got.extend(traffic.map(|t| n.traffic(now, t)).unwrap_or_default());
        got.extend(n.space.filter(|(t, _)| now - *t < SIZE * 2 + STALE).map(|(_, b)| (Space, b as f64, COUNT as f64)));
        drop(n);
        self.meter.history.add(wall, &got);
    }

    fn count_vm(&self, e: &Arc<Entry>) {
        let (Some(rt), Some(turn)) = (e.runtime().filter(|r| !r.held), Turn::take(e, |e| &e.meter.counting)) else { return };
        tokio::spawn(async move {
            let e = &turn.0;
            let traffic = e.traffic(rt.pid);
            // Behind whoever is asking something, but not for long.
            let stats = match tokio::time::timeout(Duration::from_secs(2), e.qmp.lock()).await {
                Ok(mut c) => c.execute(&rt.qmp, "query-blockstats", None).await.ok(),
                Err(_) => None,
            };
            let now = Instant::now();
            // It may have ended meanwhile.
            if e.runtime().is_none_or(|r| r.pid != rt.pid) {
                return;
            }
            let mut n = e.meter.now.lock().unwrap();
            let n = n.of(rt.pid);
            let mut got = stats.map(|s| n.disk(now, blocks(&s))).unwrap_or_default();
            got.extend(traffic.map(|(at, t)| n.traffic(at, t)).unwrap_or_default());
            got.extend(n.space.filter(|(t, _)| now - *t < SIZE * 2 + STALE).map(|(_, b)| (Space, b as f64, COUNT as f64)));
            e.meter.history.add(unix(), &got);
        });
    }

    fn size_all(self: &Arc<Self>, entries: &[Arc<Entry>]) {
        if !self.meter.sizing.swap(true, Ordering::AcqRel) {
            let this = self.clone();
            tokio::task::spawn_blocking(move || {
                if let (Ok(total), Ok(free)) = (fs4::total_space(&this.data), fs4::available_space(&this.data)) {
                    this.saving.drive.store(total, Ordering::Relaxed);
                    this.meter.now.lock().unwrap().space = Some((Instant::now(), total.saturating_sub(free)));
                }
                this.meter.sizing.store(false, Ordering::Release);
            });
        }
        for e in entries {
            let (Some(rt), Ok(files)) = (e.runtime(), self.disk_files(&e.vm())) else { continue };
            let Some(turn) = Turn::take(e, |e| &e.meter.sizing).filter(|_| !files.is_empty()) else { continue };
            // A device does not say it, and asking its pool runs a program: unknown is not zero.
            if files.iter().any(|f| storage::is_fixed(f)) {
                continue;
            }
            tokio::task::spawn_blocking(move || {
                if let Ok(all) = files.iter().map(|f| taken(f)).sum::<std::io::Result<u64>>() {
                    turn.0.meter.now.lock().unwrap().of(rt.pid).space = Some((Instant::now(), all));
                }
            });
        }
    }

    /// One after another: if the drive does not answer, a single thread waits for it.
    pub(super) async fn save_usage(&self) {
        let mut result = self.meter.history.save(&self.history_file(None)).await;
        for e in self.entries() {
            if result.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::TimedOut) {
                break;
            }
            let id = e.vm().id;
            // Another one may have its number by now.
            if self.entry(id).is_ok_and(|now| Arc::ptr_eq(&now, &e))
                && let Err(err) = e.meter.history.save(&self.history_file(Some(id))).await
                && self.entry(id).is_ok()
            {
                result = Err(err);
            }
        }
        let problem = result.err().map(|e| e.to_string());
        let mut last = self.saving.problem.lock().unwrap();
        if let Some(p) = problem.as_ref().filter(|_| last.is_none()) {
            eprintln!("Warning: the history of use cannot be written: {p}");
        }
        *last = problem;
    }

    // ---- What is shown ----

    /// `range` is one of `metrics::RANGES`.
    pub async fn usage(&self, id: Option<u32>, range: &str) -> Result<Value> {
        let r = RANGES.iter().position(|(name, ..)| *name == range).ok_or_else(|| Error::bad("The range must be hour, day, week, month, year or detail"))?;
        let (history, file) = match id.filter(|id| oxhive_box::proto::is_box(*id)) {
            Some(id) => (self.box_history(id)?, self.box_history_file(id)),
            None => {
                let entry = id.map(|id| self.entry(id)).transpose()?;
                (entry.as_ref().map_or(&self.meter, |e| &e.meter).history.clone(), self.history_file(id))
            }
        };
        let p = history.points(&file, r, unix()).await.map_err(|e| Error { status: StatusCode::SERVICE_UNAVAILABLE, message: format!("The history cannot be read: {e}") })?;
        let mut series = serde_json::Map::new();
        for (m, name) in METRICS {
            let of = |high: bool| p.values.iter().map(|v| v[m as usize].map(|(a, h)| round(m, if high { h } else { a }))).collect::<Vec<_>>();
            let any = p.values.iter().any(|v| v[m as usize].is_some());
            series.insert(name.into(), if any { json!({ "average": of(false), "highest": of(true) }) } else { Value::Null });
        }
        let drive = Some(self.saving.drive.load(Ordering::Relaxed)).filter(|d| *d > 0 && id.is_none());
        Ok(json!({ "range": range, "step": p.step, "from": p.from, "count": p.values.len(), "series": series, "drive": drive, "problem": *self.saving.problem.lock().unwrap() }))
    }

    /// Text for Prometheus, only with what is already known. What is not known is left out.
    pub fn prometheus(&self, whole: bool, sees: impl Fn(u32) -> bool) -> String {
        let mut p = Page(String::new());
        let vms: Vec<_> = self.entries().into_iter().filter(|e| sees(e.vm().id)).map(|e| {
            let (v, mut now) = (self.view_of(&e), e.meter.now.lock().unwrap().clone());
            if e.runtime().is_none_or(|r| r.pid != now.pid) {
                now = Now::default();
            }
            (v, now)
        }).collect();
        if whole {
            let n = self.meter.now.lock().unwrap().clone();
            let (cores, memory) = { let s = self.sys.lock().unwrap(); (s.cpus().len(), s.total_memory()) };
            p.family("node_cpu_cores", "gauge", "Processor cores of the node.", [(String::new(), cores as f64)]);
            p.family("node_memory_total_bytes", "gauge", "Memory of the node.", [(String::new(), memory as f64)]);
            p.group("node", &[(String::new(), n)]);
            let drive = self.saving.drive.load(Ordering::Relaxed);
            p.family("node_drive_size_bytes", "gauge", "Size of the drive of the data folder.", (drive > 0).then_some((String::new(), drive as f64)));
        }
        let label = |v: &VmView| format!("vm=\"{}\"", v.vm.id);
        // The name of a machine only has letters, digits, dots and hyphens.
        p.family("vm_info", "gauge", "Name of each machine.", vms.iter().map(|(v, _)| (format!("{},name=\"{}\"", label(v), v.vm.settings.name), 1.0)));
        const STATES: [&str; 4] = ["running", "paused", "stopped", "other"];
        p.family("vm_state", "gauge", "1 for the state each machine is in.", vms.iter().flat_map(|(v, _)| {
            let state = STATES.iter().find(|s| **s == v.status && v.problem.is_none()).unwrap_or(&"other");
            STATES.map(|s| (format!("{},state=\"{s}\"", label(v)), f64::from(u8::from(s == *state))))
        }));
        p.family("vm_cpu_cores", "gauge", "Processor cores assigned.", vms.iter().map(|(v, _)| (label(v), v.vm.settings.cores.into())));
        p.family("vm_memory_limit_bytes", "gauge", "Memory assigned.", vms.iter().map(|(v, _)| (label(v), (v.vm.settings.memory_mib << 20) as f64)));
        self.share_metrics(&mut p, &sees);
        // What the guest calls each one may have a bar or quotes.
        let inside: Vec<_> = self.entries().into_iter().filter(|e| sees(e.vm().id)).flat_map(|e| {
            let id = e.vm().id;
            e.guest_rooms().unwrap_or_default().into_iter().map(move |r| (format!("vm=\"{id}\",path=\"{}\"", r.path.replace('\\', "\\\\").replace('"', "\\\"")), r))
        }).collect();
        p.family("vm_file_system_used_bytes", "gauge", "Used in each file system of the guest, as its agent says.", inside.iter().map(|(l, r)| (l.clone(), r.used as f64)));
        p.family("vm_file_system_size_bytes", "gauge", "Size of each file system of the guest, as its agent says.", inside.iter().map(|(l, r)| (l.clone(), r.total as f64)));
        p.family("vm_start_time_seconds", "gauge", "When it was started.", vms.iter().filter_map(|(v, _)| Some((label(v), v.started? as f64))));
        let all: Vec<_> = vms.into_iter().map(|(v, n)| (label(&v), n)).collect();
        p.group("vm", &all);
        p.0
    }
}

/// More digits would only make the answer longer.
fn round(m: Metric, v: f32) -> Value {
    match m {
        Cpu | ReadTime | WriteTime => json!((f64::from(v) * 100.0).round() / 100.0),
        _ => json!(f64::from(v).round() as u64),
    }
}

pub(super) struct Page(String);

impl Page {
    /// All its samples together, as the format wants. Without samples, nothing.
    pub(super) fn family(&mut self, name: &str, kind: &str, help: &str, samples: impl IntoIterator<Item = (String, f64)>) {
        let mut samples = samples.into_iter().peekable();
        if samples.peek().is_none() {
            return;
        }
        let _ = writeln!(self.0, "# HELP oxhive_{name} {help}\n# TYPE oxhive_{name} {kind}");
        for (labels, value) in samples {
            let labels = if labels.is_empty() { labels } else { format!("{{{labels}}}") };
            let _ = writeln!(self.0, "oxhive_{name}{labels} {value}");
        }
    }

    /// What is measured both of the node and of each machine.
    fn group(&mut self, of: &str, all: &[(String, Now)]) {
        let fresh = |t: Instant, most: Duration| t.elapsed() < most;
        let usage = |f: fn(f32, u64) -> f64| all.iter().filter_map(move |(l, n)| n.usage.filter(|u| fresh(u.0, STALE)).map(|u| (l.clone(), f(u.1, u.2)))).collect::<Vec<_>>();
        self.family(&format!("{of}_cpu_usage_ratio"), "gauge", "Use of its cores, from 0 to 1.", usage(|c, _| f64::from(c) / 100.0));
        self.family(&format!("{of}_memory_used_bytes"), "gauge", "Memory of the node in use.", usage(|_, m| m as f64));
        let help = if of == "vm" { "Room that the files of its disks take." } else { "Used on the drive of the data folder." };
        self.family(&format!("{of}_{}", if of == "vm" { "disk_allocated_bytes" } else { "drive_used_bytes" }), "gauge", help,
            all.iter().filter_map(|(l, n)| n.space.filter(|s| fresh(s.0, SIZE * 2 + STALE)).map(|s| (l.clone(), s.1 as f64))));
        const DISK: [Counter<Disk, f64>; 6] = [
            ("disk_read_bytes_total", "Bytes read from the disks.", |d| d.read as f64),
            ("disk_written_bytes_total", "Bytes written to the disks.", |d| d.written as f64),
            ("disk_reads_total", "Reads completed.", |d| d.reads as f64),
            ("disk_writes_total", "Writes completed.", |d| d.writes as f64),
            ("disk_read_time_seconds_total", "Time spent in all the reads.", |d| d.reading as f64 / 1e9),
            ("disk_write_time_seconds_total", "Time spent in all the writes.", |d| d.writing as f64 / 1e9),
        ];
        for (name, help, value) in DISK {
            self.family(&format!("{of}_{name}"), "counter", help, all.iter().filter_map(|(l, n)| n.disk.filter(|d| fresh(d.0, STALE)).map(|d| (l.clone(), value(&d.1)))));
        }
        const NET: [Counter<Traffic, u64>; 2] = [
            ("network_received_bytes_total", "Bytes received. The source is who counts them: the host or, behind NAT, the guest.", |t| t.received),
            ("network_sent_bytes_total", "Bytes sent. The source is who counts them: the host or, behind NAT, the guest.", |t| t.sent),
        ];
        for (name, help, value) in NET {
            self.family(&format!("{of}_{name}"), "counter", help, all.iter().filter_map(|(l, n)| {
                let (_, t) = n.traffic.filter(|t| fresh(t.0, STALE))?;
                let comma = if l.is_empty() { "" } else { "," };
                Some((format!("{l}{comma}source=\"{}\"", if t.by_guest { "guest" } else { "host" }), value(&t) as f64))
            }));
        }
    }
}

impl Entry {
    /// By the node if it sees all the cards. Those behind NAT are inside QEMU, which does not count.
    fn traffic(&self, pid: u32) -> Option<(Instant, Traffic)> {
        let cards = self.vm().settings.networks.len();
        let names = if cards > 0 { taps(pid) } else { vec![] };
        if cards > 0 && names.len() == cards {
            return tapped(&names).map(|t| (Instant::now(), t));
        }
        self.guest_traffic(pid).map(|(at, (received, sent))| (at, Traffic { by_guest: true, received, sent }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(read: u64, reads: u64, reading: u64) -> Disk {
        Disk { read, reads, reading, ..Default::default() }
    }

    #[test]
    fn rates_come_from_two_readings_of_the_same_process() {
        let (mut n, t) = (Now::default(), Instant::now());
        let after = |s: u64| t + Duration::from_secs(s);
        assert!(n.of(1).disk(after(0), disk(1000, 10, 0)).is_empty(), "one reading says nothing");
        assert_eq!(n.disk(after(10), disk(21_000, 30, 40_000_000)), [(DiskRead, 2000.0, 10.0), (DiskWrite, 0.0, 10.0), (ReadTime, 2.0, 20.0)]);
        // It started counting again, a reading was lost, or the process is another one.
        assert!(!n.disk(after(20), disk(5, 1, 1)).iter().any(|v| [DiskRead, ReadTime].contains(&v.0)));
        assert!(n.disk(after(60), disk(500, 1, 1)).is_empty());
        assert!(n.of(2).disk(after(70), disk(900, 1, 1)).is_empty());

        let mine = |by_guest, received| Traffic { by_guest, received, sent: received };
        assert!(n.traffic(after(0), mine(false, 0)).is_empty());
        assert_eq!(n.traffic(after(10), mine(false, 50)), [(NetIn, 5.0, 10.0), (NetOut, 5.0, 10.0)]);
        assert!(n.traffic(after(20), mine(true, 90)).is_empty(), "somebody else counts now");
        assert_eq!(n.traffic(after(30), mine(true, 100)), [(GuestIn, 1.0, 10.0), (GuestOut, 1.0, 10.0)]);
        assert!(n.traffic(after(30), mine(true, 100)).is_empty(), "the guest has not said anything new");
    }

    #[test]
    fn nothing_is_counted_twice() {
        let text = "   8  0 sda 10 0 100 20 30 0 200 40 0 0 0\n   8  1 sda1 9 0 90 9 9 0 90 9 0 0 0\n 253  0 dm-0 9 0 90 9 9 0 90 9 0 0 0\nodd\n";
        let whole = |n: &str| n == "sda";
        assert_eq!(drives(text, whole), Some(Disk { read: 51200, written: 102400, reads: 10, writes: 30, reading: 20_000_000, writing: 40_000_000 }));
        assert_eq!(drives(text, |_| false), None, "not known is not zero");
        let text = "Inter-|   Receive\n face |bytes\n  eth0: 100 1 0 0 0 0 0 0 200 1 0 0 0 0 0 0\n br0:100 1 0 0 0 0 0 0 200 1 0 0 0 0 0 0\n";
        assert_eq!(cards(text, |n| n == "eth0"), Some(Traffic { by_guest: false, received: 100, sent: 200 }));
        let stats = json!([{ "device": "disk0", "stats": { "rd_bytes": 5, "rd_operations": 1, "rd_total_time_ns": 9 } }, { "device": "disk1", "stats": { "rd_bytes": 5 } }, { "device": "cd", "stats": { "rd_bytes": 100 } }, { "node-name": "x" }]);
        assert_eq!(blocks(&stats), disk(10, 1, 9));
    }
}
