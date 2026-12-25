//! Processes that are perhaps not our children: those that an earlier server left running.

use std::time::Duration;
use sysinfo::{CpuRefreshKind, Pid, Process, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};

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

/// Until it no longer runs, which is not the same as until it is collected.
pub fn wait(pid: Pid) {
    let mut sys = System::new();
    loop {
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
        if !sys.process(pid).is_some_and(runs) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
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

    fn look(pid: Pid) -> (ProcessStatus, bool) {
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
        assert!(look(pid).1);
        child.kill().unwrap();
        wait(pid);
        assert_eq!(look(pid), (ProcessStatus::Zombie, false));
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
        until(|| look(pid).0 == ProcessStatus::Zombie);
        assert!(look(pid).1, "its other thread goes on");
        // SAFETY: it is our child, and it was not collected.
        unsafe { libc::kill(id, libc::SIGKILL) };
        wait(pid);
        assert_eq!(look(pid), (ProcessStatus::Zombie, false));
        // SAFETY: the same.
        unsafe { libc::waitpid(id, std::ptr::null_mut(), 0) };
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
