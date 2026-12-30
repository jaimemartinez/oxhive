//! The messages of everything that makes up Oxhive on this node, in one place: the modules, the
//! services with root, what QEMU said and what was done. Nothing is copied: each one is read where
//! it is kept, which is where its size is limited. The design is in docs/LOGS.md.

mod redact;

use crate::api::App;
use crate::error::{Error, Result};
use crate::manager::Manager;
use crate::tasks::{State as TaskState, Task, now};
use axum::{Json, Router, extract::{Query, State}, routing::get};
use oxhive_node::client;
use oxhive_node::proto::{Ask, Fault, Message, UNITS};
use oxhive_box::proto::is_box;
use redact::{Lines, Names};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

const MOST: usize = 1000;
/// Of each line, and of what is read of a file: a module may have written without end.
const LONGEST: usize = 2000;
const MAX_FILE: u64 = 64 << 20;
/// For the report: enough to see what happened, and little enough to send.
const REPORT_LINES: usize = 1500;
const REPORT_SIZE: usize = 3 << 20;
const ACTIVITY: &str = "activity";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Line {
    /// Unix milliseconds. When the line itself does not say, by when it was written.
    at: u64,
    /// `activity`, `machine-ID`, or the name of the module or service.
    source: String,
    level: Level,
    text: String,
    vm: Option<u32>,
    /// Its own time is known. If not, `at` is the last time that its file was written, and it changes.
    dated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Level {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Search {
    /// Only this one; without it, all.
    source: Option<String>,
    /// Only what is about this machine.
    vm: Option<u32>,
    /// Every word has to be there, in any order.
    q: Option<String>,
    /// Only warnings and errors.
    #[serde(default)]
    problems: bool,
    /// Older than this, in Unix milliseconds.
    before: Option<u64>,
    /// Not older than this, to follow what is new.
    after: Option<u64>,
    /// How many, up to 1000.
    limit: Option<usize>,
}

/// What a machine or a container is called, to find what is said of it.
#[derive(Clone)]
struct About {
    id: u32,
    name: String,
}

/// "machine 100", "VM 100", "oxhive-100", "vms/100", the same of a container, or its name.
fn is_about(text: &str, a: &About) -> bool {
    let (id, lower) = (a.id.to_string(), text.to_ascii_lowercase());
    let whole = |at: usize, len: usize| {
        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        edge(lower[..at].chars().next_back()) && edge(lower[at + len..].chars().next())
    };
    let by_id = lower.match_indices(&id).any(|(at, _)| whole(at, id.len()) && ["machine ", "vm ", "vm-", "oxhive-", "vms/", "vms\\", "container ", "boxes/", "oxc-"].iter().any(|p| lower[..at].ends_with(p)));
    let name = a.name.to_ascii_lowercase();
    by_id || (name.len() > 2 && lower.match_indices(&name).any(|(at, _)| whole(at, name.len())))
}

fn level_of(text: &str) -> Level {
    let lower = text.trim_start().to_ascii_lowercase();
    let has = |w: &[&str]| w.iter().any(|w| lower.contains(w));
    if has(&["panicked", "fatal", "error:"]) || lower.starts_with("error") || lower.starts_with("failed") || lower.starts_with("problem") {
        Level::Error
    } else if has(&["warning", "could not", "cannot ", "failed", "refused"]) {
        Level::Warning
    } else {
        Level::Info
    }
}

impl Search {
    fn takes(&self, l: &Line, about: Option<&About>) -> bool {
        let words = self.q.as_deref().unwrap_or_default().to_lowercase();
        let text = l.text.to_lowercase();
        self.before.is_none_or(|b| l.at < b)
            && self.after.is_none_or(|a| l.at >= a)
            && !(self.problems && l.level == Level::Info)
            && words.split_whitespace().all(|w| text.contains(w))
            && about.is_none_or(|a| l.vm == Some(a.id) || (l.vm.is_none() && is_about(&l.text, a)))
    }

    fn wants(&self, source: &str) -> bool {
        self.source.as_ref().is_none_or(|s| s == source)
    }
}

fn written(path: &Path) -> u64 {
    path.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

/// The lines of a file with the time of each one, from old to new.
fn lines_of(path: &Path, times: &Path, source: &str, vm: Option<u32>) -> std::io::Result<Vec<Line>> {
    use std::io::Read;
    let mut bytes = vec![];
    std::fs::File::open(path)?.take(MAX_FILE).read_to_end(&mut bytes)?;
    let marks: Vec<(u64, u64)> = std::fs::read_to_string(times).unwrap_or_default().lines().filter_map(|l| {
        let (len, at) = l.split_once(' ')?;
        Some((len.parse().ok()?, at.parse::<u64>().ok()?.saturating_mul(1000)))
    }).collect();
    let (last, mut at_byte, mut mark, mut out, mut secrets) = (written(path), 0u64, 0, vec![], Lines::default());
    for raw in bytes.split_inclusive(|b| *b == b'\n') {
        at_byte += raw.len() as u64;
        while marks.get(mark).is_some_and(|(len, _)| *len < at_byte) {
            mark += 1;
        }
        let text: String = String::from_utf8_lossy(&raw[..raw.len().min(4 * LONGEST)]).chars().filter(|c| !c.is_control() || *c == '\t').take(LONGEST).collect();
        let text = text.trim_end();
        if !text.is_empty() && !(vm.is_some() && crate::qemu::is_waiting(text)) {
            let level = level_of(text);
            let Some(text) = secrets.next(text) else { continue };
            out.push(Line { at: marks.get(mark).map_or(last, |m| m.1), source: source.into(), level, text, vm, dated: marks.get(mark).is_some() });
        }
    }
    Ok(out)
}

/// The newest `most` lines of a module that match, from new to old.
fn module(dir: &Path, name: &str, most: usize, after: u64, takes: &dyn Fn(&Line) -> bool) -> std::io::Result<Vec<Line>> {
    let mut out = vec![];
    for n in 0..=100 {
        let end = if n == 0 { String::new() } else { format!(".{n}") };
        let file = dir.join(format!("{name}.log{end}"));
        // The rest is older still.
        if file.exists() && written(&file) < after {
            break;
        }
        match lines_of(&file, &dir.join(format!("{name}.times{end}")), name, None) {
            Ok(l) => out.extend(l.into_iter().rev().filter(takes).take(most - out.len())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        }
        if out.len() >= most {
            break;
        }
    }
    Ok(out)
}

/// The modules that ever wrote something here.
fn modules(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix(".log").map(str::to_owned)).collect();
    all.sort();
    all
}

fn activity(t: &Task) -> Line {
    let (level, how) = match t.state {
        TaskState::Running => (Level::Info, "under way".into()),
        TaskState::Ok => (Level::Info, t.message.as_ref().map_or("done".into(), |m| format!("done. {m}"))),
        TaskState::Error => (Level::Error, format!("failed: {}", t.message.as_deref().unwrap_or("the reason is not known"))),
    };
    let of = t.vm.map_or(String::new(), |id| format!(" ({} {id})", if is_box(id) { "container" } else { "machine" }));
    Line { at: t.ended.unwrap_or(t.started) * 1000, source: ACTIVITY.into(), level, text: redact::secrets(&format!("{}: {}{of}, {how}", t.user, t.action)), vm: t.vm, dated: true }
}

fn from_journal(unit: &str, m: Message, secrets: &mut Lines) -> Option<Line> {
    let level = match m.level {
        0..=3 => Level::Error,
        4 => Level::Warning,
        _ => level_of(&m.text),
    };
    Some(Line { at: m.at, source: unit.into(), level, text: secrets.next(&m.text.replace(['\n', '\r'], " "))?, vm: None, dated: true })
}

struct Found {
    lines: Vec<Line>,
    /// There may be older ones.
    more: bool,
    sources: Vec<String>,
    /// What could not be read, and why: a search that looks complete and is not misleads.
    missing: Vec<Value>,
}

/// All of it blocks: with a drive that hangs, for as long as it hangs.
fn find(m: &Manager, tasks: &[Task], s: &Search, most: usize) -> Found {
    let dir = m.data.join("logs");
    let machines: Vec<About> = m.names().into_iter().chain(m.box_names()).map(|(id, name)| About { id, name }).collect();
    // One that no longer exists still left something behind.
    let about = s.vm.map(|id| machines.iter().find(|a| a.id == id).cloned().unwrap_or(About { id, name: String::new() }));
    let takes = |l: &Line| s.takes(l, about.as_ref());
    let (mut lines, mut missing, mut more) = (vec![], vec![], false);
    let mut add = |got: Vec<Line>| {
        more |= got.len() >= most;
        lines.extend(got);
    };
    let names = modules(&dir);
    for name in names.iter().filter(|n| s.wants(n)) {
        match module(&dir, name, most, s.after.unwrap_or(0), &takes) {
            Ok(l) => add(l),
            Err(e) => missing.push(json!({ "source": name, "why": e.to_string() })),
        }
    }
    let mut absent = false;
    for unit in UNITS.into_iter().filter(|u| s.wants(u)) {
        // Without the service there is nothing to ask the others for.
        if absent {
            break;
        }
        match client::ask::<Vec<Message>>(&m.node_service(), &Ask::Messages { unit: unit.into(), lines: 5000 }, Duration::from_secs(12)) {
            Ok(l) => {
                let mut secrets = Lines::default();
                let l: Vec<Line> = l.into_iter().filter_map(|l| from_journal(unit, l, &mut secrets)).collect();
                add(l.into_iter().rev().filter(&takes).take(most).collect());
            }
            Err(Fault::Absent(why)) => {
                absent = true;
                if cfg!(target_os = "linux") { missing.push(json!({ "source": "services with root", "why": why })) }
            }
            Err(e) => missing.push(json!({ "source": unit, "why": e.to_string() })),
        }
    }
    if s.wants(ACTIVITY) {
        let mut l: Vec<Line> = tasks.iter().map(activity).filter(&takes).collect();
        l.sort_by_key(|l| std::cmp::Reverse(l.at));
        l.truncate(most);
        add(l);
    }
    for a in &machines {
        let source = format!("machine-{}", a.id);
        if !s.wants(&source) || s.vm.is_some_and(|id| id != a.id) {
            continue;
        }
        let file = m.data.join("vms").join(a.id.to_string()).join("qemu.log");
        match lines_of(&file, Path::new(""), &source, Some(a.id)) {
            Ok(l) => add(l.into_iter().rev().filter(&takes).take(most).collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => missing.push(json!({ "source": source, "why": e.to_string() })),
        }
    }
    // The order inside each source is kept: many lines share the same time.
    lines.sort_by_key(|l| std::cmp::Reverse(l.at));
    if lines.len() > most {
        more = true;
        // Those of the same moment go together, or the next page would leave some out.
        let last = lines[most - 1].at;
        let end = lines[most..].iter().position(|l| l.at != last).map_or(lines.len(), |n| most + n);
        lines.truncate(end.min(most + 5 * MOST));
    }
    let mut sources = names;
    if !absent { sources.extend(UNITS.map(String::from)) }
    sources.push(ACTIVITY.into());
    Found { lines, more, sources, missing }
}

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/logs", get(list))
        .route("/logs/report", get(report))
}

async fn list(State(app): State<App>, Query(s): Query<Search>) -> Result<Json<Value>> {
    let most = s.limit.unwrap_or(200).clamp(1, MOST);
    let (m, tasks) = (app.manager.clone(), app.tasks.list());
    let work = tokio::task::spawn_blocking(move || find(&m, &tasks, &s, most));
    let f = tokio::time::timeout(Duration::from_secs(60), work).await.map_err(|_| Error::conflict("The logs could not be read in time: the drive where they are may not be answering"))??;
    let next = f.more.then(|| f.lines.last().map(|l| l.at)).flatten();
    Ok(Json(json!({ "lines": f.lines, "next": next, "sources": f.sources, "missing": f.missing, "zone": crate::manager::zone_name().ok() })))
}

/// A text to send to whoever helps, with a name to keep it. It is read before it goes out.
async fn report(State(app): State<App>) -> Result<Json<Value>> {
    let (m, tasks) = (app.manager.clone(), app.tasks.list());
    let (supervisor, users) = (app.modules.supervisor().await, app.auth.users().iter().filter_map(|u| u["name"].as_str().map(str::to_owned)).collect());
    let work = tokio::task::spawn_blocking(move || write_report(&m, &tasks, &supervisor, users));
    let (text, hidden) = tokio::time::timeout(Duration::from_secs(90), work).await.map_err(|_| Error::conflict("The logs could not be read in time: the drive where they are may not be answering"))??;
    Ok(Json(json!({ "name": format!("oxhive-report-{}.txt", now()), "text": text, "hidden": hidden })))
}

fn write_report(m: &Arc<Manager>, tasks: &[Task], supervisor: &Value, users: Vec<String>) -> (String, Value) {
    let mut names = Names::default();
    names.add("node", m.node()["hostname"].as_str().map(str::to_owned));
    names.add("node", m.nodes_view()["nodes"].as_array().into_iter().flatten().filter_map(|n| n["name"].as_str().map(str::to_owned)).collect::<Vec<_>>());
    names.add("user", users);
    // Of tasks from other nodes or of users that no longer exist, too.
    names.add("user", tasks.iter().flat_map(|t| t.user.split('@').map(str::to_owned).collect::<Vec<_>>()));
    names.add_numbered("machine", m.names());
    names.add("location", m.storage_seen().iter().filter_map(|l| l["name"].as_str().map(str::to_owned)));
    let drives = m.node_drives();
    let serials = drives.pointer("/data/drives").and_then(Value::as_array).into_iter().flatten().flat_map(|d| [d["serial"].as_str(), d["id"].as_str()]).flatten().map(str::to_owned);
    names.add("serial", serials.collect::<Vec<_>>());

    let node = m.node();
    let mut out = String::new();
    let mut section = |title: &str, body: String| out += &format!("\n== {title} ==\n{body}\n");
    section("Node", format!("Oxhive {}\n{}\nUp for {} hours, {} cores, {} MiB of memory, {} used\n{} machines", env!("CARGO_PKG_VERSION"), node["os"].as_str().unwrap_or("?"),
        node["uptime"].as_u64().unwrap_or(0) / 3600, node["cores"], node["memory_total"].as_u64().unwrap_or(0) >> 20, node["memory_used"].as_u64().unwrap_or(0) >> 20, m.names().len()));
    let services = supervisor.pointer("/data/modules").and_then(Value::as_array).map(|l| {
        l.iter().map(|x| format!("{}: {}, {} restarts, last exit: {}", x["name"].as_str().unwrap_or("?"), x["state"].as_str().unwrap_or("?"), x["restarts"], x["last_exit"].as_str().unwrap_or("none"))).collect::<Vec<_>>().join("\n")
    });
    section("Services", services.unwrap_or_else(|| format!("Not known: the supervisor is {}", supervisor["state"].as_str().unwrap_or("?"))));
    let health = drives.pointer("/data/drives").and_then(Value::as_array).map(|l| {
        l.iter().map(|d| format!("{} {} ({}): {}. {}", d["name"].as_str().unwrap_or("?"), d["model"].as_str().unwrap_or("?"), d["kind"].as_str().unwrap_or("?"), d["health"].as_str().unwrap_or("?"),
            d["why"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(". "))).collect::<Vec<_>>().join("\n")
    });
    section("Drives", health.unwrap_or_else(|| "Not known".into()));
    let stores: Vec<String> = m.storage_seen().iter().map(|l| format!("{}: {}, {} free of {}", l["name"].as_str().unwrap_or("data folder"), l["problem"].as_str().unwrap_or("ready"), l["free"], l["total"])).collect();
    section("Storage", stores.join("\n"));

    let first = find(m, tasks, &Search { source: Some(String::new()), ..Search::default() }, 1);
    let mut sources = first.sources;
    sources.extend(m.names().into_iter().map(|(id, _)| format!("machine-{id}")));
    // The same for each one, so that one that writes a lot does not leave the others out.
    let each = REPORT_SIZE / sources.len().max(1);
    for source in sources {
        let f = find(m, tasks, &Search { source: Some(source.clone()), ..Search::default() }, REPORT_LINES);
        let mut lines = vec![];
        let mut size = 0;
        for l in &f.lines {
            let line = format!("{} {}", stamp(l.at), l.text);
            size += line.len();
            if size > each {
                lines.push("(the older ones do not fit)".into());
                break;
            }
            lines.push(line);
        }
        lines.reverse();
        lines.extend(f.missing.iter().map(|x| format!("Could not be read: {}", x["why"].as_str().unwrap_or("?"))));
        if !lines.is_empty() {
            section(&format!("Log of {source}"), lines.join("\n"));
        }
    }
    let (text, hidden) = names.hide(&out);
    let intro = "Report of Oxhive. What looks like a password or a key was removed, and names and addresses replaced by others\nthat are the same in the whole text. Read it before you send it: a program can write anything in its log.\nThe times are in UTC.\n";
    (format!("{intro}{text}"), hidden)
}

fn stamp(ms: u64) -> String {
    let t = time::OffsetDateTime::from_unix_timestamp((ms / 1000) as i64).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    format!("{}-{:02}-{:02} {:02}:{:02}:{:02}", t.year(), u8::from(t.month()), t.day(), t.hour(), t.minute(), t.second())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(std::path::PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("oxhive-logs-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn each_line_gets_its_time_from_the_marks() {
        let d = Dir::new("times");
        std::fs::write(d.0.join("vm.log.1"), "old 1\nold 2\n").unwrap();
        std::fs::write(d.0.join("vm.times.1"), "6 100\n12 200\n").unwrap();
        std::fs::write(d.0.join("vm.log"), "Oxhive at x\nWarning: y\nhalf a li").unwrap();
        // The second mark was made with the line halfway.
        std::fs::write(d.0.join("vm.times"), "12 300\n15 310\nbroken\n24 320\n").unwrap();
        let all = module(&d.0, "vm", 100, 0, &|_| true).unwrap();
        let seen: Vec<(u64, &str)> = all.iter().map(|l| (l.at, l.text.as_str())).collect();
        assert_eq!(seen[1..], [(320_000, "Warning: y"), (300_000, "Oxhive at x"), (200_000, "old 2"), (100_000, "old 1")]);
        // What came after the last mark is from when the file was last written.
        assert!(all[0].text == "half a li" && all[0].at > 1_700_000_000_000 && !all[0].dated && all[1].dated);
        assert_eq!((all[1].level, all[2].level), (Level::Warning, Level::Info));
        assert_eq!(module(&d.0, "vm", 2, 0, &|l| l.text.starts_with("old")).unwrap().len(), 2, "it goes on in the older files");
        assert_eq!(module(&d.0, "vm", 1, 0, &|_| true).unwrap().len(), 1);
        assert_eq!(modules(&d.0), ["vm"]);
    }

    #[test]
    fn a_key_of_several_lines_is_not_shown_nor_found() {
        let d = Dir::new("key");
        std::fs::write(d.0.join("vm.log"), "a\n-----BEGIN KEY-----\nshort\n-----END KEY-----\nb\n").unwrap();
        let all = module(&d.0, "vm", 100, 0, &|_| true).unwrap();
        assert_eq!(all.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["b", "(hidden)", "a"]);
        // The search goes over what is shown, so nobody guesses a secret letter by letter.
        std::fs::write(d.0.join("vm.log"), "Password: abc\n").unwrap();
        assert!(module(&d.0, "vm", 100, 0, &|l| l.text.contains("abc")).unwrap().is_empty());
    }

    #[test]
    fn a_strange_file_does_not_break_it() {
        let d = Dir::new("strange");
        let mut long = vec![b'z'; 100_000];
        long.extend(b"\n\xff\xfe\x1b[31mred\x07\n\n");
        std::fs::write(d.0.join("vm.log"), long).unwrap();
        let all = module(&d.0, "vm", 100, 0, &|_| true).unwrap();
        assert_eq!((all.len(), all[1].text.len()), (2, LONGEST));
        assert!(all[0].text.ends_with("[31mred"));
    }

    #[test]
    fn finds_what_is_about_a_machine() {
        let a = About { id: 100, name: "web".into() };
        for yes in ["Warning: machine 100: no space", "Machine 100 arrived", "/var/lib/oxhive/vms/100/disk-0.qcow2", "oxhive-100: gone", "Shutting down web (at most 90 s)"] {
            assert!(is_about(yes, &a), "{yes}");
        }
        for no in ["machine 1001 arrived", "100 lines", "it took 100 ms", "the website", "Machine 200"] {
            assert!(!is_about(no, &a), "{no}");
        }
        assert!(!is_about("machine 200 is fine", &About { id: 1, name: "a".into() }));
        let c = About { id: 1_000_002, name: "db".into() };
        let done = activity(&Task { id: 1, action: "start".into(), vm: Some(c.id), machine: None, user: "ana".into(), started: 1, ended: Some(2), state: TaskState::Ok, message: None, by: None, about: None, place: None, made: None, progress: None, cancel: None });
        assert_eq!(done.text, "ana: start (container 1000002), done");
        for yes in ["Container 1000002 waits: the drive of the node is almost full", "/var/lib/oxhive-box/boxes/1000002/disk.img", done.text.as_str()] {
            assert!(is_about(yes, &c) && !is_about(yes, &a), "{yes}");
        }
        // One with letters that are longer in lower case.
        assert!(is_about("İİ machine 100", &a));
    }

    #[test]
    fn a_search_has_to_match_everything() {
        let l = Line { at: 1000, source: "vm".into(), level: Level::Warning, text: "Warning: the disk of machine 100 is full".into(), vm: None, dated: true };
        let s = |q: &str| Search { q: Some(q.into()), ..Search::default() };
        assert!(s("").takes(&l, None) && s("FULL disk").takes(&l, None) && !s("full net").takes(&l, None));
        assert!(!Search { before: Some(1000), ..Search::default() }.takes(&l, None));
        assert!(Search { after: Some(1000), ..Search::default() }.takes(&l, None) && !Search { after: Some(1001), ..Search::default() }.takes(&l, None));
        assert!(Search { problems: true, ..Search::default() }.takes(&l, None));
        let of = |id| About { id, name: String::new() };
        assert!(Search::default().takes(&l, Some(&of(100))) && !Search::default().takes(&l, Some(&of(10))));
        // What QEMU says of another machine is never about this one.
        assert!(!Search::default().takes(&Line { vm: Some(101), ..l }, Some(&of(100))));
    }
}
