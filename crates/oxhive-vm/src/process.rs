//! Processes that are perhaps not our children: those that an earlier server left running.

use std::time::Duration;
use sysinfo::{CpuRefreshKind, Pid, Process, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, Signal, System};

/// Whether it still does something. One that ended goes on being listed until its parent collects
/// it, and the parent of what a dead server left is the first process of the node or of the
/// container, which may never do it.
pub fn runs(p: &Process) -> bool {
    match p.status() {
        ProcessStatus::Dead => false,
        // Its first thread ended, but others may still have its files open.
        ProcessStatus::Zombie => std::fs::read_dir(format!("/proc/{}/task", p.pid())).is_ok_and(|threads| threads.count() > 1),
        _ => true,
    }
}

/// What the kernel says of one process.
#[cfg(target_os = "linux")]
pub struct Seen {
    pub name: String,
    /// As in `runs`.
    pub runs: bool,
    /// Of processor, since it began.
    pub used: Duration,
    /// Bytes.
    pub memory: u64,
    /// In seconds since 1970, as `sysinfo` says it.
    pub started: u64,
}

/// Only its own files. To find one, `sysinfo` goes through every process of the node and each of their threads, so whoever
/// asks every second for each machine does it with the square of how many there are.
#[cfg(target_os = "linux")]
pub fn look(pid: u32) -> Option<Seen> {
    let text = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
    let text = String::from_utf8_lossy(&text);
    // The name may have anything inside, also parentheses.
    let (open, close) = (text.find('(')?, text.rfind(')')?);
    let rest: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    // Numbered as in its manual, where the state is the third.
    let field = |n: usize| rest.get(n - 3)?.parse::<u64>().ok();
    let hz = rustix::param::clock_ticks_per_second();
    let runs = match *rest.first()? {
        "X" | "x" => false,
        "Z" => std::fs::read_dir(format!("/proc/{pid}/task")).is_ok_and(|threads| threads.count() > 1),
        _ => true,
    };
    Some(Seen {
        name: text.get(open + 1..close)?.into(),
        runs,
        used: Duration::from_secs_f64((field(14)? + field(15)?) as f64 / hz as f64),
        memory: field(24)? * rustix::param::page_size() as u64,
        started: field(22)? / hz + booted(),
    })
}

/// Only read once: if the clock is corrected, what began does not change.
#[cfg(target_os = "linux")]
fn booted() -> u64 {
    static AT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *AT.get_or_init(System::boot_time)
}

/// How much of a processor each one uses, from one look to the next.
#[cfg(target_os = "linux")]
#[derive(Default)]
pub struct Looks(std::sync::Mutex<std::collections::HashMap<u32, (std::time::Instant, Duration, f32)>>);

#[cfg(target_os = "linux")]
impl Looks {
    /// Between two looks that are closer than this there is hardly anything to count.
    const APART: Duration = Duration::from_millis(500);
    /// Nobody asks for it any more.
    const OLD: Duration = Duration::from_secs(60);

    /// In hundredths of one processor, if it runs.
    pub fn of(&self, pid: u32) -> Option<(f32, Seen)> {
        let seen = look(pid).filter(|s| s.runs);
        let (mut all, now) = (self.0.lock().unwrap(), std::time::Instant::now());
        let Some(seen) = seen else {
            all.remove(&pid);
            return None;
        };
        let cpu = match all.get(&pid) {
            // Another one with its number has used less.
            Some((_, used, _)) if *used > seen.used => 0.0,
            Some((at, _, cpu)) if now - *at < Self::APART => return Some((*cpu, seen)),
            Some((at, used, _)) => ((seen.used - *used).as_secs_f64() / (now - *at).as_secs_f64() * 100.0) as f32,
            None => {
                all.retain(|_, (at, ..)| now - *at < Self::OLD);
                0.0
            }
        };
        all.insert(pid, (now, seen.used, cpu));
        Some((cpu, seen))
    }
}

/// Whether it was sent.
pub fn send(pid: u32, what: Signal) -> bool {
    let (pid, mut sys) = (Pid::from_u32(pid), System::new());
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
    sys.process(pid).and_then(|p| p.kill_with(what)) == Some(true)
}

/// Until it no longer runs, which is not the same as until it is collected.
pub fn wait(pid: Pid) {
    #[cfg(target_os = "linux")]
    while look(pid.as_u32()).is_some_and(|s| s.runs) {
        std::thread::sleep(Duration::from_millis(10));
    }
    #[cfg(not(target_os = "linux"))]
    let mut sys = System::new();
    #[cfg(not(target_os = "linux"))]
    loop {
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
        if !sys.process(pid).is_some_and(runs) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Bytes of memory of the node, and those that can be had now, as of the last time that it was read.
pub fn memory(sys: &System) -> (u64, u64) {
    let (total, free) = (sys.total_memory(), sys.available_memory());
    let cache = std::fs::read_to_string("/proc/spl/kstat/zfs/arcstats").map_or(0, |s| spare(&s));
    (total, free.saturating_add(cache).min(total))
}

/// The cache of ZFS is given back when somebody needs memory, in seconds and not all of it: neither what is being used
/// nor a minimum. Linux counts all of it as in use. Bytes that can be had, or none if that is not known.
fn spare(stats: &str) -> u64 {
    let of = |name| figure(stats, name);
    let unused = || ["mru_evictable_data", "mru_evictable_metadata", "mfu_evictable_data", "mfu_evictable_metadata"].into_iter().try_fold(0u64, |sum, n| Some(sum.saturating_add(of(n)?)));
    let all = || Some(of("size")?.saturating_sub(of("c_min")?).min(unused()?));
    all().unwrap_or(0)
}

fn figure(stats: &str, name: &str) -> Option<u64> {
    stats.lines().find_map(|l| match l.split_whitespace().collect::<Vec<_>>()[..] {
        [n, _, v] if n == name => v.parse().ok(),
        _ => None,
    })
}

/// The least that the cache of ZFS keeps, in bytes, on a node with some pool. It counts from the beginning, although it
/// is not that large yet: it would be too late to say so to a machine that was promised that memory.
pub fn cache_that_stays() -> u64 {
    let zfs = std::path::Path::new("/proc/spl/kstat/zfs");
    // Each pool has a folder there.
    let pools = std::fs::read_dir(zfs).is_ok_and(|d| d.flatten().any(|e| e.path().is_dir()));
    let stats = || std::fs::read_to_string(zfs.join("arcstats")).ok();
    if pools { stats().and_then(|s| figure(&s, "c_min")).unwrap_or(0) } else { 0 }
}

/// The node, with its processors and its memory already read: until then there are none.
pub fn node() -> System {
    let mut sys = System::new();
    list_processors(&mut sys);
    sys.refresh_memory();
    sys
}

fn list_processors(sys: &mut System) {
    sys.refresh_cpu_list(CpuRefreshKind::nothing().with_cpu_usage());
}

/// Before each look at what the processes use, which is measured against the processors in use.
///
/// On Linux `sysinfo` keeps the list of the first time, and refreshing it with one more than those is a panic. So
/// here it is never refreshed: it is made again when there is another number, and the total time, which is all
/// that the processes need besides, is read with them.
pub fn look_at_processors(sys: &mut System) {
    if !cfg!(target_os = "linux") {
        sys.refresh_cpu_usage();
    } else if in_use().is_some_and(|n| n != sys.cpus().len()) {
        list_processors(sys);
    }
}

fn in_use() -> Option<usize> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let one = |l: &&str| l.strip_prefix("cpu").is_some_and(|l| l.starts_with(|c: char| c.is_ascii_digit()));
    Some(text.lines().filter(one).count()).filter(|n| *n > 0)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn listed(pid: Pid) -> (ProcessStatus, bool) {
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
        let p = sys.process(pid).expect("nobody collected it");
        (p.status(), runs(p))
    }

    fn until(done: impl Fn() -> bool) {
        let begun = std::time::Instant::now();
        while !done() {
            assert!(begun.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn one_that_ended_does_not_run_although_nobody_collects_it() {
        let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let pid = Pid::from_u32(child.id());
        assert!(listed(pid).1);
        child.kill().unwrap();
        wait(pid);
        assert_eq!(listed(pid), (ProcessStatus::Zombie, false));
        child.wait().unwrap();
    }

    #[test]
    fn one_whose_first_thread_ended_still_runs() {
        extern "C" fn stay(_: *mut libc::c_void) -> *mut libc::c_void {
            // SAFETY: no preconditions.
            unsafe { libc::sleep(60) };
            std::ptr::null_mut()
        }
        // SAFETY: the child only closes files, starts a thread and ends its own.
        let id = unsafe {
            let id = libc::fork();
            if id == 0 {
                // Nothing of the tests that run at the same time stays open here.
                libc::syscall(libc::SYS_close_range, 3, libc::c_uint::MAX, 0);
                let mut thread = std::mem::zeroed();
                libc::pthread_create(&mut thread, std::ptr::null(), stay, std::ptr::null_mut());
                libc::syscall(libc::SYS_exit, 0);
            }
            id
        };
        assert!(id > 0);
        let pid = Pid::from_u32(id as u32);
        until(|| listed(pid).0 == ProcessStatus::Zombie);
        assert!(listed(pid).1, "its other thread goes on");
        // SAFETY: it is our child, and it was not collected.
        unsafe { libc::kill(id, libc::SIGKILL) };
        wait(pid);
        assert_eq!(listed(pid), (ProcessStatus::Zombie, false));
        // SAFETY: the same.
        unsafe { libc::waitpid(id, std::ptr::null_mut(), 0) };
    }

    #[test]
    fn the_cache_of_zfs_can_be_had() {
        let stats = "13 1 0x01 147 39984 5127 9000\nname                            type data\nhits                            4    900\nc                               4    8000\nc_min                           4    500\nc_max                           4    9000\nsize                            4    7500\ncompressed_size                 4    7000\nmru_evictable_data              4    3000\nmru_evictable_metadata          4    100\nmfu_evictable_data              4    3900\nmfu_evictable_metadata          4    50\n";
        assert_eq!(spare(stats), 7000, "not the minimum, although nobody uses it");
        assert_eq!(spare(&stats.replace("3900", "900")), 4050, "nor what is being used");
        assert_eq!(spare(&stats.replace("7500", "300")), 0, "never below what it keeps");
        assert_eq!((spare(""), spare(&stats.replace("c_min", "other")), spare(&stats.replace("mfu_evictable_data", "other"))), (0, 0, 0), "what is not understood is not counted");
        let (total, free) = memory(&node());
        assert!(free > 0 && free <= total);
    }

    /// With the same figures as `sysinfo`, which others still ask.
    #[test]
    fn one_is_looked_at_by_itself() {
        // With a parenthesis and a space in its name.
        let name = std::env::temp_dir().join(format!("a) S {}", std::process::id()));
        std::fs::copy("/bin/sh", &name).unwrap();
        let mut child = std::process::Command::new(&name).args(["-c", "while :; do :; done"]).spawn().unwrap();
        let (id, looks) = (child.id(), Looks::default());
        until(|| look(id).is_some_and(|s| s.name.starts_with("a) S ")));
        assert_eq!(looks.of(id).unwrap().0, 0.0, "there is nothing to compare it with yet");
        std::thread::sleep(Duration::from_millis(1200));
        let (cpu, seen) = looks.of(id).unwrap();
        // On a computer with other work it gets less.
        assert!(cpu > 1.0 && cpu < 130.0, "{cpu}");
        assert_eq!(looks.of(id).unwrap().0, cpu, "it is too soon");
        let (mut sys, pid) = (System::new(), Pid::from_u32(id));
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing().with_memory());
        let p = sys.process(pid).unwrap();
        assert!(p.start_time().abs_diff(seen.started) <= 1 && p.name().to_string_lossy() == seen.name && seen.runs);
        assert!(p.memory() > 0 && p.memory().abs_diff(seen.memory) <= 1 << 20, "{} {}", p.memory(), seen.memory);
        assert!(send(id, Signal::Kill));
        wait(pid);
        assert!(look(id).is_some_and(|s| !s.runs) && looks.of(id).is_none(), "nobody has collected it");
        child.wait().unwrap();
        assert!(look(id).is_none() && looks.of(id).is_none() && !send(id, Signal::Kill));
        std::fs::remove_file(name).unwrap();
    }

    #[test]
    fn processes_are_measured_without_refreshing_the_list_of_processors() {
        let mut sys = node();
        let all = sys.cpus().len();
        assert!(sys.total_memory() > 0);
        assert_eq!(in_use(), Some(all));
        let mut child = std::process::Command::new("sh").args(["-c", "while :; do :; done"]).spawn().unwrap();
        let pid = Pid::from_u32(child.id());
        let mut used = 0.0;
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(500));
            look_at_processors(&mut sys);
            sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing().with_cpu());
            used = sys.process(pid).unwrap().cpu_usage();
        }
        let _ = child.kill();
        let _ = child.wait();
        // Of one core. On a computer with other work it gets less.
        assert!(used > 1.0 && used < 130.0, "{used}");
        assert_eq!(sys.cpus().len(), all);
    }
}
