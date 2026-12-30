use oxhive_supervisor::config::{Config, HealthUrl, Log, Module, Policy};
use oxhive_supervisor::http;
use oxhive_supervisor::supervisor::{ModuleStatus, State, Supervisor};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("oxhive-sup-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        Self(d)
    }
    fn arg(&self, key: &str, file: &str) -> String {
        format!("{key}={}", self.0.join(file).display())
    }
    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.0.join(file)).unwrap_or_default()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The `fake_module` example, which `cargo test` builds along with the tests.
fn fake() -> PathBuf {
    let bin = Path::new(env!("CARGO_BIN_EXE_oxhive"));
    let p = bin.parent().unwrap().join("examples").join(format!("fake_module{}", std::env::consts::EXE_SUFFIX));
    assert!(p.is_file(), "{} is missing; use `cargo test -p oxhive-supervisor`", p.display());
    p
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn module(name: &str, args: &[String]) -> Module {
    Module { name: name.into(), command: fake(), args: args.to_vec(), env: Default::default(), health_url: None }
}

fn with_health(mut m: Module) -> Module {
    let port = free_port();
    m.args.push(format!("health={port}"));
    m.health_url = Some(HealthUrl::parse(&format!("http://127.0.0.1:{port}/healthz")).unwrap());
    m
}

fn config(modules: Vec<Module>) -> Config {
    Config {
        policy: Policy {
            restart_base_secs: 0.05,
            restart_max_secs: 0.4,
            max_failures: 4,
            failed_retry_secs: 1.0,
            health_interval_secs: 0.1,
            health_timeout_secs: 0.3,
            health_failures: 3,
            stop_grace_secs: 5.0,
            ..Policy::default()
        },
        modules,
        ..Config::default()
    }
}

fn get(s: &Supervisor, name: &str) -> ModuleStatus {
    s.status().get().into_iter().find(|m| m.name == name).unwrap()
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < end, "not met in time: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn knock(addr: &str) -> String {
    let mut c = std::net::TcpStream::connect(addr).expect("the grandchild should still be alive");
    let mut s = String::new();
    c.read_to_string(&mut s).unwrap();
    s
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_does_not_affect_the_others() {
    let d = Dir::new();
    let mut missing = module("missing", &[]);
    missing.command = d.0.join("not-there");
    let mut c = config(vec![
        missing,
        module("broken", &["exit=3".into(), d.arg("pids", "broken")]),
        with_health(module("healthy", &[d.arg("pids", "healthy")])),
    ]);
    c.policy.failed_retry_secs = 3.0;
    let s = Supervisor::start(c, &d.0).unwrap();
    until("healthy module running", || get(&s, "healthy").state == State::Running).await;
    let pid = get(&s, "healthy").pid.unwrap();
    until("broken module failed", || get(&s, "broken").state == State::Failed).await;
    let broken =get(&s, "broken");
    assert!(broken.last_exit.unwrap().contains("exited by itself"));
    // On reaching "failed", exactly the allowed attempts were made, and no more follow immediately.
    assert_eq!(d.read("broken").lines().count(), 4);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(d.read("broken").lines().count(), 4);
    // But it is still retried once in a while.
    until("missing module failed", || get(&s, "missing").state == State::Failed).await;
    assert!(get(&s, "missing").last_exit.unwrap().contains("could not start"));
    until("slow retry", || d.read("broken").lines().count() == 5).await;

    let healthy = get(&s, "healthy");
    assert_eq!((healthy.pid, healthy.restarts, healthy.healthy), (Some(pid), 0, Some(true)));
    assert_eq!(d.read("healthy").trim(), pid.to_string());
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restarts_with_growing_wait() {
    let d = Dir::new();
    let mut c = config(vec![module("broken", &["exit=1".into()])]);
    (c.policy.restart_base_secs, c.policy.restart_max_secs, c.policy.max_failures) = (0.2, 10.0, 100);
    let t = Instant::now();
    let s = Supervisor::start(c, &d.0).unwrap();
    until("four starts", || get(&s, "broken").restarts >= 3).await;
    // Minimum with jitter: (0.2 + 0.4 + 0.8) / 2.
    assert!(t.elapsed() >= Duration::from_millis(700), "{:?}", t.elapsed());
    // Stopping during the wait is immediate.
    until("waiting", || get(&s, "broken").state == State::Backoff).await;
    let (t, r) = (Instant::now(), s.status());
    s.shutdown().await;
    assert!(t.elapsed() < Duration::from_millis(500));
    assert_eq!(r.get()[0].state, State::Stopped);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_healthy_period_clears_the_failures() {
    let d = Dir::new();
    let hang = d.0.join("hang");
    let mut c = config(vec![with_health(module("a", &[d.arg("hang", "hang")]))]);
    c.policy.reset_after_secs = 0.5;
    let s = Supervisor::start(c, &d.0).unwrap();
    until("running", || get(&s, "a").state == State::Running).await;
    std::fs::write(&hang, "").unwrap();
    until("restarted", || get(&s, "a").failures == 1).await;
    std::fs::remove_file(&hang).unwrap();
    until("forgotten", || get(&s, "a").failures == 0).await;
    assert_eq!(get(&s, "a").state, State::Running);
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn restarts_a_hung_module_without_killing_its_children() {
    let d = Dir::new();
    let args = ["deaf".into(), d.arg("hang", "hang"), d.arg("child", "grandchild"), d.arg("pids", "pids")];
    let mut c = config(vec![with_health(module("stuck", &args)), with_health(module("healthy", &[]))]);
    c.policy.stop_grace_secs = 0.3;
    let s = Supervisor::start(c, &d.0).unwrap();
    until("running", || s.status().get().iter().all(|m| m.state == State::Running)).await;
    until("grandchild ready", || !d.read("grandchild").is_empty()).await;
    let (old, healthy, grandchild) = (get(&s, "stuck").pid, get(&s, "healthy").pid, d.read("grandchild"));
    std::fs::remove_file(d.0.join("grandchild")).unwrap();

    std::fs::write(d.0.join("hang"), "").unwrap();
    until("detected", || get(&s, "stuck").last_exit.is_some()).await;
    std::fs::remove_file(d.0.join("hang")).unwrap();
    until("restarted", || {
        let m = get(&s, "stuck");
        m.state == State::Running && m.pid != old
    })
    .await;
    let why = get(&s, "stuck").last_exit.unwrap();
    assert!(why.contains("hung") && why.contains("killed"), "{why}");
    // The grandchild inherited the dead module's output: it neither died nor held up the restart.
    assert_eq!(knock(&grandchild), "alive");
    assert_eq!((get(&s, "healthy").pid, get(&s, "healthy").restarts), (healthy, 0));

    until("second grandchild", || !d.read("grandchild").is_empty()).await;
    s.shutdown().await;
    assert_eq!(knock(&d.read("grandchild")), "alive");
}

#[cfg(any(target_os = "linux", windows))]
#[tokio::test(flavor = "multi_thread")]
async fn one_that_works_without_answering_is_waited_for() {
    let d = Dir::new();
    let mut c = config(vec![with_health(module("a", &["busy".into(), d.arg("hang", "hang")]))]);
    c.policy.slow_secs = 4.0;
    let s = Supervisor::start(c, &d.0).unwrap();
    until("running", || get(&s, "a").state == State::Running).await;
    let pid = get(&s, "a").pid;
    std::fs::write(d.0.join("hang"), "").unwrap();
    until("slow", || get(&s, "a").silent_since.is_some()).await;
    // Well after it would have been taken for hung.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let m = get(&s, "a");
    assert!(m.pid == pid && m.healthy == Some(false) && m.last_exit.is_none(), "{m:?}");
    std::fs::remove_file(d.0.join("hang")).unwrap();
    until("back", || get(&s, "a").healthy == Some(true)).await;
    let m = get(&s, "a");
    assert!(m.pid == pid && m.restarts == 0 && m.silent_since.is_none(), "{m:?}");
    // But not for ever.
    let t = Instant::now();
    std::fs::write(d.0.join("hang"), "").unwrap();
    until("restarted", || get(&s, "a").last_exit.is_some()).await;
    let why = get(&s, "a").last_exit.unwrap();
    assert!(why.contains("hung (it was working, but it has not answered for") && t.elapsed() > Duration::from_millis(3500), "{why} {:?}", t.elapsed());
    s.shutdown().await;
}

/// The leases of the machines do not wait.
#[tokio::test(flavor = "multi_thread")]
async fn the_availability_is_not_waited_for() {
    let d = Dir::new();
    let mut m = with_health(module("ha", &["busy".into(), d.arg("hang", "hang")]));
    m.command = d.0.join(format!("oxhive-ha{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(fake(), &m.command).unwrap();
    let mut c = config(vec![m]);
    c.policy.slow_secs = 1000.0;
    let s = Supervisor::start(c, &d.0).unwrap();
    until("running", || get(&s, "ha").state == State::Running).await;
    std::fs::write(d.0.join("hang"), "").unwrap();
    until("restarted", || get(&s, "ha").last_exit.is_some()).await;
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_short_of_memory_gives_its_modules_time() {
    let d = Dir::new();
    let pressure = d.0.join("pressure");
    let short = |full: &str| std::fs::write(&pressure, format!("some avg10=95.00 avg60=9.00 avg300=1.00 total=9\nfull avg10={full} avg60=9.00 avg300=1.00 total=9\n")).unwrap();
    let start = |secs| {
        let mut c = config(vec![with_health(module("slow", &["deaf".into(), d.arg("hang", "hang")]))]);
        (c.policy.stop_grace_secs, c.policy.starved_secs, c.policy.pressure) = (0.3, secs, pressure.clone());
        Supervisor::start(c, &d.0).unwrap()
    };
    short("60.00");
    let s = start(60.0);
    until("running", || get(&s, "slow").state == State::Running).await;
    let old = get(&s, "slow").pid;
    std::fs::write(d.0.join("hang"), "").unwrap();
    until("seen", || get(&s, "slow").healthy == Some(false)).await;
    // Five times what it takes without that.
    tokio::time::sleep(Duration::from_secs(6)).await;
    let m = get(&s, "slow");
    assert_eq!((m.pid, m.restarts, m.healthy), (old, 0, Some(false)));

    // There is memory again and it goes on without answering: it was hung.
    short("0.00");
    until("restarted", || get(&s, "slow").restarts > 0).await;
    std::fs::remove_file(d.0.join("hang")).unwrap();
    s.shutdown().await;

    // Nor is it waited for without end.
    short("60.00");
    let s = start(1.0);
    until("running", || get(&s, "slow").state == State::Running).await;
    std::fs::write(d.0.join("hang"), "").unwrap();
    until("restarted", || get(&s, "slow").restarts > 0).await;
    std::fs::remove_file(d.0.join("hang")).unwrap();
    s.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clean_and_forced_stop() {
    let d = Dir::new();
    let mut c = config(vec![module("good", &[]), module("deaf", &["deaf".into()])]);
    c.policy.stop_grace_secs = 1.0;
    let s = Supervisor::start(c, &d.0).unwrap();
    until("started", || ["good", "deaf"].iter().all(|n| d.read(&format!("logs/{n}.log")).contains("ready"))).await;
    let (t, r) = (Instant::now(), s.status());
    s.shutdown().await;
    assert!(t.elapsed() >= Duration::from_secs(1) && t.elapsed() < Duration::from_secs(4), "{:?}", t.elapsed());
    let m = r.get();
    assert!(m.iter().all(|m| m.state == State::Stopped && m.pid.is_none()));
    assert!(m[0].last_exit.as_ref().unwrap().contains("clean"), "{m:?}");
    assert!(m[1].last_exit.as_ref().unwrap().contains("killed"), "{m:?}");
    assert!(d.read("logs/good.log").contains("bye"));
}

#[tokio::test(flavor = "multi_thread")]
async fn rotates_the_log_while_running() {
    let d = Dir::new();
    let mut c = config(vec![module("spam", &["spam".into()])]);
    c.log = Log { max_bytes: 1024, keep: 2 };
    let s = Supervisor::start(c, &d.0).unwrap();
    let old = |n: u32| d.0.join(format!("logs/spam.log.{n}"));
    until("two rotations", || old(2).is_file()).await;
    // After truncation, the module keeps writing from the start, without leaving a hole of zeros.
    until("still writing", || d.read("logs/spam.log").contains("line")).await;
    assert!(!d.read("logs/spam.log").contains('\0'));
    assert_eq!(get(&s, "spam").restarts, 0);
    s.shutdown().await;
    assert!(!old(3).exists());
    assert!(std::fs::metadata(old(2)).unwrap().len() <= 2048);
}

fn oxhive() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_oxhive"));
    c.env_remove("OXHIVE_DATA");
    c
}

fn start_run(data: &Path, cfg: &Path) -> std::process::Child {
    let mut c = oxhive();
    c.args(["run", "--supervised", "--data"]).arg(data).arg("--config").arg(cfg);
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn executable_end_to_end() {
    let d = Dir::new();
    let addr = format!("127.0.0.1:{}", free_port());
    let file = d.0.join("oxhive.toml");
    // TOML literal strings: Windows backslashes are not interpreted.
    std::fs::write(
        &file,
        format!(
            "listen = '{addr}'\n[[modules]]\nname = 'fake'\ncommand = '{}'\nargs = ['{}']\n[modules.env]\nSECRET = 'xyzzy'\n",
            fake().display(),
            d.arg("child", "grandchild"),
        ),
    )
    .unwrap();
    let mut run = start_run(&d.0, &file);
    let status = || oxhive().args(["status", "--json", "--listen", &addr]).output().unwrap();
    until("status available", || status().status.success()).await;
    until("running", || String::from_utf8_lossy(&status().stdout).contains("running")).await;
    until("grandchild ready", || !d.read("grandchild").is_empty()).await;
    let out = String::from_utf8(status().stdout).unwrap();
    assert!(out.contains("\"fake\"") && !out.contains("xyzzy"), "{out}");
    let table = oxhive().args(["status", "--config"]).arg(&file).output().unwrap();
    assert!(String::from_utf8_lossy(&table.stdout).contains("running"));

    let sock = addr.parse().unwrap();
    assert_eq!(http::fetch(sock, "/healthz", true, Duration::from_secs(2)).await.unwrap(), b"ok");
    assert!(http::fetch(sock, "/other", true, Duration::from_secs(2)).await.is_err());

    // A second supervisor with the same data refuses to start.
    let second = start_run(&d.0, &file).wait_with_output().unwrap();
    assert!(!second.status.success() && String::from_utf8_lossy(&second.stderr).contains("already running"));

    // It closes when stdin closes, and the live grandchild does not keep our pipes open.
    drop(run.stdin.take());
    let t = Instant::now();
    let out = tokio::task::spawn_blocking(move || run.wait_with_output().unwrap()).await.unwrap();
    assert!(out.status.success() && t.elapsed() < Duration::from_secs(10));
    assert!(String::from_utf8_lossy(&out.stderr).contains("clean shutdown"));
    assert!(!status().status.success());
    assert_eq!(knock(&d.read("grandchild")), "alive");
}

/// As `oxhive.service` starts it. Without privileges nobody can have more priority than usual.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root"]
async fn only_what_goes_first_keeps_the_priority() {
    let d = Dir::new();
    let mut text = format!("listen = '127.0.0.1:{}'\n", free_port());
    for name in ["oxhive-cluster", "oxhive-ha", "oxhive-vm"] {
        std::fs::copy(fake(), d.0.join(name)).unwrap();
        let args = [d.arg("pids", &format!("{name}.pid")), d.arg("child", &format!("{name}.port"))];
        text += &format!("[[modules]]\nname = '{name}'\ncommand = '{}'\nargs = {args:?}\n", d.0.join(name).display());
    }
    std::fs::write(d.0.join("oxhive.toml"), text).unwrap();
    let mut c = Command::new("nice");
    c.args(["-n", "-10", env!("CARGO_BIN_EXE_oxhive"), "run", "--supervised", "--data"]).arg(&d.0).arg("--config").arg(d.0.join("oxhive.toml"));
    let mut run = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();

    let nice = |pid: &str| {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
        stat.rsplit_once(") ").unwrap().1.split(' ').nth(16).unwrap().parse::<i32>().unwrap()
    };
    let mut seen = vec![];
    for name in ["oxhive-cluster", "oxhive-ha", "oxhive-vm"] {
        until("its child is ready", || !d.read(&format!("{name}.port")).is_empty()).await;
        let pid = d.read(&format!("{name}.pid")).trim().to_string();
        let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap();
        seen.push((name, nice(&pid), nice(children.trim())));
    }
    let own = nice(&run.id().to_string());
    drop(run.stdin.take());
    run.wait().unwrap();
    for name in ["oxhive-cluster", "oxhive-ha", "oxhive-vm"] {
        assert_eq!(knock(&d.read(&format!("{name}.port"))), "alive");
    }
    assert_eq!(own, -10, "it has to run as root");
    assert_eq!(seen, [("oxhive-cluster", -10, -10), ("oxhive-ha", -10, -10), ("oxhive-vm", 0, 0)]);
}

/// Handed over as `oxhive.service` asks for it: those two apart, also after a start of their own, and the rest where systemd left it.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs root and systemd 254"]
async fn what_goes_first_has_a_group_of_its_own() {
    let names = ["oxhive-cluster", "oxhive-ha", "oxhive-vm"];
    for (without, there) in [(false, "first"), (true, "manager")] {
        let d = Dir::new();
        let mut text = format!("listen = '127.0.0.1:{}'\n", free_port());
        for name in names {
            std::fs::copy(fake(), d.0.join(name)).unwrap();
            text += &format!("[[modules]]\nname = '{name}'\ncommand = '{}'\nargs = {:?}\n", d.0.join(name).display(), [d.arg("pids", &format!("{name}.pid"))]);
        }
        std::fs::write(d.0.join("oxhive.toml"), text).unwrap();
        let unit = format!("oxhive-first-{}-{there}", std::process::id());
        let mut c = Command::new("systemd-run");
        c.args(["--quiet", "--collect", "--unit", &unit, "-p", "Delegate=cpu memory", "-p", "DelegateSubgroup=manager"]);
        if without {
            c.args(["-E", "OXHIVE_WITHOUT_FIRST=1"]);
        }
        c.args([env!("CARGO_BIN_EXE_oxhive"), "run", "--data"]).arg(&d.0).arg("--config").arg(d.0.join("oxhive.toml"));
        assert!(c.status().unwrap().success());

        let last = |name: &str| d.read(&format!("{name}.pid")).lines().last().unwrap_or_default().to_string();
        let group = |pid: &str| std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default().trim().to_string();
        for name in names {
            until("it runs", || !last(name).is_empty()).await;
        }
        let seen = names.map(|n| group(&last(n)));
        let root = format!("/sys/fs/cgroup/system.slice/{unit}.service");
        let limit = std::fs::read_to_string(format!("{root}/first/cpu.max")).ok();
        let weight = std::fs::read_to_string(format!("{root}/first/cpu.weight")).ok();
        // One that ends is started again by the supervisor alone.
        let before = last(names[0]);
        assert!(Command::new("kill").args(["-9", &before]).status().unwrap().success());
        until("it runs again", || last(names[0]) != before).await;
        let again = group(&last(names[0]));
        assert!(Command::new("systemctl").args(["stop", &unit]).status().unwrap().success());

        let at = |g: &str| format!("0::/system.slice/{unit}.service/{g}");
        assert_eq!(seen, [at(there), at(there), at("manager")]);
        assert_eq!(again, at(there));
        assert_eq!((limit.is_some_and(|l| !l.starts_with("max")), weight.as_deref()), if without { (false, None) } else { (true, Some("10000\n")) });
    }
}
