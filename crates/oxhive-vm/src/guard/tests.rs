//! With a real QEMU, without anything to boot, and the guard as it runs in production.

use super::*;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Lab {
    dir: std::path::PathBuf,
    qemu: Child,
}

impl Lab {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("oxhive-guard-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let args = "-name oxhive-7 -machine q35 -accel tcg -m 64 -display none -nodefaults -blockdev driver=null-co,node-name=d,size=1048576 -qmp unix:qmp.sock,server=on,wait=off";
        let qemu = Command::new("qemu-system-x86_64").args(args.split(' ')).current_dir(&dir).stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap();
        let lab = Self { dir, qemu };
        while std::os::unix::net::UnixStream::connect(lab.dir.join("qmp.sock")).is_err() {
            std::thread::sleep(Duration::from_millis(50));
        }
        lab
    }

    async fn guarded(until: u64) -> Self {
        let lab = Self::new();
        attach(&lab.dir, "oxhive-7", lab.qemu.id(), until).await.unwrap();
        lab
    }

    /// Somebody asks QEMU for something long and leaves without the answer.
    fn leave_a_question(&self) {
        let mut s = std::os::unix::net::UnixStream::connect(self.dir.join("qmp.sock")).unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut line = || r.read_line(&mut String::new()).unwrap();
        line();
        s.write_all(b"{\"execute\":\"qmp_capabilities\"}\n").unwrap();
        line();
        s.write_all(b"{\"execute\":\"human-monitor-command\",\"arguments\":{\"command-line\":\"qemu-io d \\\"sleep 700\\\"\"}}\n").unwrap();
        std::thread::sleep(Duration::from_millis(200));
    }

    fn guard(&self) -> i32 {
        let of = |p: &std::path::Path| Some((p.file_name()?.to_str()?.parse().ok()?, std::fs::read_link(p.join("cwd")).ok()?, std::fs::read(p.join("cmdline")).ok()?));
        let all = std::fs::read_dir("/proc").unwrap().filter_map(|p| of(&p.unwrap().path()));
        let here = std::fs::canonicalize(&self.dir).unwrap();
        all.into_iter().find(|(_, cwd, cmd)| *cwd == here && String::from_utf8_lossy(cmd).contains("\0guard\0")).expect("there is no guard").0
    }

    /// How long QEMU took to end, or nothing if it is still there.
    async fn ends_in(&mut self, limit: u64) -> Option<u64> {
        let since = Instant::now();
        while since.elapsed() < Duration::from_millis(limit) {
            if let Some(s) = self.qemu.try_wait().unwrap() {
                assert_eq!(std::os::unix::process::ExitStatusExt::signal(&s), Some(libc::SIGKILL));
                return Some(since.elapsed().as_millis() as u64);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        None
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = (self.qemu.kill(), self.qemu.wait());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn signal(pid: i32, s: libc::c_int) {
    // SAFETY: no pointers; the process is one of this test.
    assert_eq!(unsafe { libc::kill(pid, s) }, 0);
}

#[tokio::test]
async fn ends_the_machine_at_its_deadline_and_not_before() {
    let mut lab = Lab::guarded(now() + 3_000).await;
    let told = ask(&lab.dir, Ask::Extend { until: now() + 6_000 }).await.unwrap().unwrap();
    assert_eq!(told.pid, lab.qemu.id());
    // An old order does not bring it closer.
    assert_eq!(ask(&lab.dir, Ask::Extend { until: now() + 10 }).await.unwrap().unwrap().until, told.until);
    assert_eq!(lab.ends_in(told.until - now() - 500).await, None);
    lab.ends_in(3_000).await.expect("it goes on after its deadline");
    assert!(now() >= told.until && now() < told.until + 2_000, "{} ms late", now() - told.until);
    assert!(ask(&lab.dir, Ask::Status).await.unwrap().is_none());
    let wrote = std::fs::read_to_string(lab.dir.join(LOG)).unwrap();
    assert!(wrote.lines().count() == 2 && wrote.lines().last().unwrap().contains("nobody has moved its deadline"), "{wrote}");
}

/// Its log is not written each time that it is renewed, but it says why each guard ended.
#[tokio::test]
async fn it_writes_down_what_it_was_asked_and_how_it_ended() {
    let mut lab = Lab::guarded(now() + 60_000).await;
    for i in 0..5 {
        ask(&lab.dir, Ask::Extend { until: now() + 60_000 + i * 100 }).await.unwrap().unwrap();
    }
    ask(&lab.dir, Ask::Release).await.unwrap().unwrap();
    attach(&lab.dir, "oxhive-7", lab.qemu.id(), now() + 60_000).await.unwrap();
    lab.qemu.kill().unwrap();
    lab.ends_in(3_000).await.unwrap();
    let read = || std::fs::read_to_string(lab.dir.join(LOG)).unwrap();
    for _ in 0..100 {
        if read().lines().count() >= 5 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let wrote = read();
    let what = ["it guards process", "it is asked to let go", "it let go of process", "it guards process", "not because of its deadline"];
    assert!(wrote.lines().count() == what.len() && wrote.lines().zip(what).all(|(l, w)| l.contains(w)), "{wrote}");
}

#[tokio::test]
async fn a_guard_that_is_stopped_does_not_miss_the_deadline() {
    let mut lab = Lab::guarded(now() + 3_000).await;
    signal(lab.guard(), libc::SIGSTOP);
    assert!(ask(&lab.dir, Ask::Extend { until: now() + 60_000 }).await.is_err());
    lab.ends_in(6_000).await.expect("only the guard could end it");
}

#[tokio::test]
async fn without_its_guard_the_machine_ends() {
    let mut lab = Lab::guarded(now() + 60_000).await;
    let guard = lab.guard();
    // What systemd or a terminal send to everybody does not count.
    signal(guard, libc::SIGTERM);
    assert_eq!(lab.ends_in(500).await, None);
    signal(guard, libc::SIGKILL);
    lab.ends_in(3_000).await.expect("QEMU outlives its guard");
}

#[tokio::test]
async fn once_released_it_goes_on_and_can_be_guarded_again() {
    let mut lab = Lab::guarded(now() + 2_000).await;
    ask(&lab.dir, Ask::Release).await.unwrap().unwrap();
    assert_eq!(lab.ends_in(3_000).await, None);
    assert!(ask(&lab.dir, Ask::Status).await.unwrap().is_none());
    attach(&lab.dir, "oxhive-7", lab.qemu.id(), now() + 60_000).await.unwrap();
    signal(lab.guard(), libc::SIGKILL);
    lab.ends_in(3_000).await.expect("the second guard does not count");
}

#[tokio::test]
async fn an_answer_for_somebody_who_left_does_not_mislead_it() {
    let mut lab = Lab::new();
    lab.leave_a_question();
    let e = attach(&lab.dir, "oxhive-8", lab.qemu.id(), now() + 60_000).await.unwrap_err().to_string();
    assert!(e.contains("another machine"), "{e}");
    assert_eq!(lab.ends_in(500).await, None);
    lab.leave_a_question();
    attach(&lab.dir, "oxhive-7", lab.qemu.id(), now() + 60_000).await.unwrap();
    // It is really tied to it.
    signal(lab.guard(), libc::SIGKILL);
    lab.ends_in(3_000).await.expect("QEMU outlives its guard");
}

#[tokio::test]
async fn it_does_not_guard_what_it_was_not_asked_to() {
    let mut lab = Lab::new();
    let refused = async |name: &str, pid: u32| attach(&lab.dir, name, pid, now() + 60_000).await.unwrap_err().to_string();
    assert!(refused("oxhive-8", lab.qemu.id()).await.contains("another machine"));
    assert!(refused("oxhive-7", std::process::id()).await.contains("is not QEMU"));
    assert_eq!(lab.ends_in(500).await, None, "a guard that did not start must not touch it");
}

/// What is held is that process and never its number: a guard that ended says nothing of who has it now.
#[tokio::test]
async fn what_it_watches_is_never_taken_for_another_process() {
    let (mut mine, mut other) = (Lab::guarded(now() + 60_000).await, Lab::new());
    let (held, until) = hold(&mine.dir).await.unwrap().unwrap();
    assert!(held.runs() && until > now());
    // A guard whose machine ends while it is asked, and its number is by then the one of another machine.
    for answers in [vec![other.qemu.id()], vec![other.qemu.id(), mine.qemu.id()]] {
        let dir = other.dir.join(answers.len().to_string());
        std::fs::create_dir(&dir).unwrap();
        let l = std::os::unix::net::UnixListener::bind(dir.join("guard.sock")).unwrap();
        let fake = std::thread::spawn(move || {
            for pid in answers {
                let (mut s, _) = l.accept().unwrap();
                std::io::BufRead::read_line(&mut std::io::BufReader::new(s.try_clone().unwrap()), &mut String::new()).unwrap();
                std::io::Write::write_all(&mut s, format!("{{\"pid\":{pid},\"until\":1}}\n").as_bytes()).unwrap();
            }
        });
        assert!(!matches!(hold(&dir).await, Ok(Some(_))));
        fake.join().unwrap();
    }
    held.kill();
    assert!(mine.ends_in(5_000).await.is_some() && !held.runs());
    // Its number is free now, and this reaches nobody.
    held.kill();
    assert!(!held.runs() && other.ends_in(500).await.is_none());
    // Not a machine.
    let mut sleeps = Command::new("sleep").arg("60").spawn().unwrap();
    assert!(Held::open(sleeps.id()).is_none());
    sleeps.kill().unwrap();
    sleeps.wait().unwrap();
}
