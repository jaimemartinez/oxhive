//! Every module of packaging/etc/oxhive.toml, with the arguments that it has there: the options of
//! a program and the ones that the supervisor gives it are written in different places.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LIST: &str = include_str!("../../../packaging/etc/oxhive.toml");
const OXHIVE: &str = env!("CARGO_BIN_EXE_oxhive");

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let d = std::env::temp_dir().join(format!("oxhive-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
    /// The same list, with its folders in here.
    fn list(&self, text: &str) -> String {
        let here = self.0.display().to_string().replace('\\', "/");
        text.replace("/var/lib/oxhive", &here).replace("/etc/oxhive", &here)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn program(name: &str) -> PathBuf {
    Path::new(OXHIVE).with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX))
}

fn modules(text: &str) -> Vec<toml::Value> {
    text.parse::<toml::Table>().unwrap()["modules"].as_array().unwrap().clone()
}

fn field<'a>(m: &'a toml::Value, name: &str) -> &'a str {
    m[name].as_str().unwrap()
}

/// They belong to other crates, so a test of this one alone may not have them.
fn built(list: &[toml::Value]) {
    let missing: Vec<_> = list.iter().map(|m| field(m, "command")).filter(|c| !program(c).is_file()).collect();
    assert!(missing.is_empty(), "use `cargo build --workspace --bins` first: {missing:?}");
}

fn private(c: &mut Command, d: &Dir) {
    for (k, _) in std::env::vars_os().filter(|(k, _)| k.to_string_lossy().starts_with("OXHIVE_")) {
        c.env_remove(k);
    }
    c.env("HOME", &d.0).env("USERPROFILE", &d.0).env("XDG_RUNTIME_DIR", &d.0);
}

/// With the limit that systemd has by itself, some restarts in a short time leave a service off for good.
#[test]
fn no_unit_that_starts_again_is_given_up() {
    let mut seen = 0;
    for f in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/systemd")).unwrap() {
        let f = f.unwrap().path();
        let text = std::fs::read_to_string(&f).unwrap().replace("\r\n", "\n");
        if text.lines().any(|l| l.starts_with("Restart=") && l != "Restart=no") {
            seen += 1;
            // Only there systemd reads it.
            let head = text.split_once("\n[Service]\n").map_or("", |(u, _)| u);
            assert!(head.lines().any(|l| l == "StartLimitIntervalSec=0"), "{}: it needs StartLimitIntervalSec=0 in [Unit]", f.display());
        }
    }
    assert!(seen >= 9, "only {seen} were found");
}

#[test]
fn every_module_of_the_package_runs_and_stops() {
    let d = Dir::new("packaged");
    let list = modules(LIST);
    let taken = list.iter().filter_map(|m| m.get("health_url")?.as_str()?.split('/').nth(2)).filter(|a| std::net::TcpListener::bind(a).is_err()).collect::<Vec<_>>();
    built(&list);
    assert!(taken.is_empty(), "something else has these addresses: {taken:?}");
    let addr = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    let file = d.0.join("oxhive.toml");
    std::fs::write(&file, format!("listen = \"{addr}\"\n{}", d.list(LIST))).unwrap();
    let mut c = Command::new(OXHIVE);
    private(&mut c, &d);
    c.args(["run", "--supervised", "--data"]).arg(&d.0).arg("--config").arg(&file);
    let mut run = c.stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();

    let status = || -> Vec<Value> {
        let out = Command::new(OXHIVE).args(["status", "--json", "--listen", &addr]).output().unwrap().stdout;
        let v: Value = serde_json::from_slice(&out).unwrap_or_default();
        v.as_array().or_else(|| v["modules"].as_array()).cloned().unwrap_or_default()
    };
    let log = |name: &str| std::fs::read_to_string(d.0.join("logs").join(format!("{name}.log"))).unwrap_or_default();
    let (start, mut good) = (Instant::now(), None::<Instant>);
    let wrong = loop {
        let now = status();
        // One that asks for no health is only known to run because it does not end.
        let runs = |m: &&toml::Value| now.iter().any(|s| s["name"] == field(m, "name") && s["state"] == "running" && s["restarts"] == 0 && (s["healthy"] == true || m.get("health_url").is_none()));
        let bad = list.iter().find(|m| !runs(m)).map(|m| field(m, "name"));
        good = if bad.is_none() { good.or(Some(Instant::now())) } else { None };
        if good.is_some_and(|g| g.elapsed() > Duration::from_secs(3)) {
            break None;
        }
        let ended = now.iter().find(|s| s["restarts"].as_u64() > Some(0)).and_then(|s| s["name"].as_str());
        if ended.is_some() || start.elapsed() > Duration::from_secs(60) {
            break ended.or(bad).map(|n| format!("{n} does not run: {now:?}\n{}", log(n)));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    drop(run.stdin.take());
    let out = run.wait_with_output().unwrap();
    assert_eq!(wrong, None);
    let said = String::from_utf8_lossy(&out.stderr);
    for m in &list {
        let how = said.lines().rfind(|l| l.contains(&format!("[{}]", field(m, "name")))).unwrap_or_default();
        assert!(how.contains("clean shutdown (exit") && how.ends_with(": 0)"), "{said}\n{}", log(field(m, "name")));
    }
}

/// Those that are written as a comment need a cluster to run. Here, that they take their options.
#[test]
fn the_modules_to_uncomment_take_their_options() {
    let d = Dir::new("commented");
    let text: String = LIST.lines().filter_map(|l| l.strip_prefix("# ")).filter(|l| *l == "[[modules]]" || l.split_once(" = ").is_some_and(|(k, _)| !k.contains(' '))).flat_map(|l| [l, "\n"]).collect();
    let list = modules(&d.list(&text));
    assert!(list.len() >= 2, "{text}");
    built(&list);
    for m in &list {
        let mut c = Command::new(program(field(m, "command")));
        private(&mut c, &d);
        c.args(m["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap())).arg("--supervised").env("OXHIVE_DATA", &d.0);
        let mut run = c.stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        drop(run.stdin.take());
        let start = Instant::now();
        while run.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(30) {
                run.kill().unwrap();
                panic!("{} goes on without stdin", field(m, "name"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let out = run.wait_with_output().unwrap();
        // 2 is only for options that it does not understand.
        assert_ne!(out.status.code(), Some(2), "{}", String::from_utf8_lossy(&out.stderr));
        println!("{}: {} {}", field(m, "name"), out.status, String::from_utf8_lossy(&out.stderr));
    }
}

/// A service that fills the stack of a thread ends at once, and the usual one was not enough: see `shared/threads.rs`.
#[test]
fn every_service_gives_its_threads_room() {
    let mut seen = 0;
    for c in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("..")).unwrap() {
        let main = c.unwrap().path().join("src/main.rs");
        let Ok(text) = std::fs::read_to_string(&main) else { continue };
        assert!(!text.contains("tokio::main") && !text.contains("Runtime::new()"), "{}: use threads::run", main.display());
        let own = text.matches("new_multi_thread()").count();
        assert_eq!(own, text.matches("thread_stack_size(threads::STACK)").count(), "{}", main.display());
        seen += (own > 0 || text.contains("threads::run(")) as u32;
    }
    assert!(seen >= 13, "only {seen}");
}
