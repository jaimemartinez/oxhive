//! Whether a module that does not answer advances. That its port accepts a connection proves nothing: the system
//! does it for it, even while it is stopped.

/// What a process has done since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Progress {
    pub cpu_ms: u64,
    /// Read and written, to files or to others.
    pub bytes: u64,
    /// One of its threads waits for a drive.
    pub waits: bool,
}

/// What a module that is stuck still does now and then, such as looking at its clocks.
const IDLE_MS: u64 = 50;
const IDLE_BYTES: u64 = 64 << 10;

impl Progress {
    pub fn since(&self, before: &Self) -> bool {
        self.waits || self.cpu_ms >= before.cpu_ms + IDLE_MS || self.bytes >= before.bytes + IDLE_BYTES
    }
}

/// Nothing if it cannot be known.
#[cfg(target_os = "linux")]
pub fn of(pid: u32) -> Option<Progress> {
    let read = |f: String| std::fs::read_to_string(format!("/proc/{pid}/{f}")).ok();
    let own = read("stat".into())?;
    let fields = after_name(&own)?;
    let ticks = |i: usize| fields.get(i).and_then(|f| f.parse::<u64>().ok());
    // SAFETY: it only answers a number.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as u64;
    let io = read("io".into()).unwrap_or_default();
    let bytes = io.lines().filter_map(|l| l.strip_prefix("rchar: ").or(l.strip_prefix("wchar: "))?.parse::<u64>().ok()).sum();
    let threads = std::fs::read_dir(format!("/proc/{pid}/task")).ok()?.flatten();
    let waits = threads.filter_map(|t| std::fs::read_to_string(t.path().join("stat")).ok()).any(|s| after_name(&s).is_some_and(|f| f[0] == "D"));
    Some(Progress { cpu_ms: (ticks(11)? + ticks(12)?) * 1000 / hz, bytes, waits })
}

/// The name goes between brackets and may have spaces, and brackets too.
#[cfg(target_os = "linux")]
fn after_name(stat: &str) -> Option<Vec<&str>> {
    let v: Vec<_> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    (!v.is_empty()).then_some(v)
}

#[cfg(windows)]
pub fn of(pid: u32) -> Option<Progress> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{GetProcessIoCounters, GetProcessTimes, IO_COUNTERS, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: the handle is closed here, and the system fills in what it is given.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
        let mut io: IO_COUNTERS = std::mem::zeroed();
        let ok = GetProcessTimes(process, &mut made, &mut ended, &mut kernel, &mut user) != 0 && GetProcessIoCounters(process, &mut io) != 0;
        CloseHandle(process);
        let ms = |t: FILETIME| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) / 10_000;
        ok.then(|| Progress { cpu_ms: ms(kernel) + ms(user), bytes: io.ReadTransferCount + io.WriteTransferCount, waits: false })
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn of(_: u32) -> Option<Progress> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_little_is_not_progress() {
        let before = Progress { cpu_ms: 100, bytes: 1000, waits: false };
        assert!(!before.since(&before));
        assert!(!Progress { cpu_ms: 149, bytes: 60_000, waits: false }.since(&before));
        assert!(Progress { cpu_ms: 150, ..before }.since(&before));
        assert!(Progress { bytes: 1000 + (64 << 10), ..before }.since(&before));
        assert!(Progress { waits: true, ..before }.since(&before));
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn what_this_process_does_is_seen() {
        let before = of(std::process::id()).unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_millis(300);
        while std::time::Instant::now() < end {}
        assert!(of(std::process::id()).unwrap().cpu_ms >= before.cpu_ms + 50);
        assert!(of(u32::MAX).is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_name_with_brackets_is_not_a_state() {
        assert_eq!(after_name("7 (a) D (b) S 1 2").unwrap(), ["S", "1", "2"]);
    }
}
