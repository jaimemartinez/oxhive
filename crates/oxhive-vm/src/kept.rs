//! The program itself kept in memory. When a server runs out, the kernel throws away first what it can read again from the
//! drive, and that is the program of whoever has to answer: each step waits for the drive, with everything else asking for it too.

use rustix::mm::{MlockAllFlags, mlock, mlockall, munlockall};
use rustix::process::{Resource, getrlimit};
use std::io::Result;

/// The program and its libraries, all of them already read. Returns the bytes. What it works with is not included: without swap
/// it stays anyway. Not with `mlockall` and what comes later, because then asking for memory past the limit fails.
/// If it does not fit in the limit, or it is not allowed, everything goes on as without this.
pub fn keep_program() -> Result<u64> {
    let mut kept = 0;
    for (from, to) in files(&std::fs::read_to_string("/proc/self/maps")?) {
        // SAFETY: a range that this process has, and its contents do not change.
        if let Err(e) = unsafe { mlock(from as *mut _, to - from) } {
            // Half of it is of no use.
            let _ = munlockall();
            return Err(e.into());
        }
        kept += (to - from) as u64;
    }
    Ok(kept)
}

/// Also what it works with, now and from now on, as soon as it is used. For the ones that keep the leases: a machine that runs
/// well would be lost because its node was slow to say so. Only without a limit, or asking for memory past it would fail.
pub fn keep_all() -> Result<u64> {
    let bytes = keep_program()?;
    if getrlimit(Resource::Memlock).current.is_none() {
        mlockall(MlockAllFlags::CURRENT | MlockAllFlags::FUTURE | MlockAllFlags::ONFAULT)?;
    }
    Ok(bytes)
}

/// For the ones that keep the leases, at the beginning: without it they go on as well.
pub fn keep_or_say() {
    match keep_all() {
        Ok(bytes) => println!("The program stays in memory: {} MiB", bytes.div_ceil(1 << 20)),
        Err(e) => eprintln!("WARNING: it cannot be kept in memory ({e}): if the node runs out, its protected machines may stop"),
    }
}

/// The parts of `/proc/self/maps` that come from a file and are only of this process.
fn files(maps: &str) -> Vec<(usize, usize)> {
    maps.lines().filter_map(|l| {
        let mut w = l.split_whitespace();
        let (range, mode, path) = (w.next()?, w.next()?, w.nth(3)?);
        let (from, to) = range.split_once('-')?;
        (path.starts_with('/') && mode.starts_with('r') && mode.ends_with('p')).then_some((usize::from_str_radix(from, 16).ok()?, usize::from_str_radix(to, 16).ok()?))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_comes_from_files() {
        let maps = "\
1000-3000 r--p 00000000 fe:01 77                         /usr/lib/oxhive/oxhive-vm
3000-9000 r-xp 00002000 fe:01 77                         /usr/lib/oxhive/oxhive-vm
9000-a000 ---p 00008000 fe:01 77                         /usr/lib/oxhive/oxhive-vm
a000-b000 rw-p 00000000 00:00 0                          [heap]
b000-c000 rw-s 00000000 00:01 9                          /memfd:x (deleted)
c000-d000 rw-p 00000000 00:00 0
";
        assert_eq!(files(maps), [(0x1000, 0x3000), (0x3000, 0x9000)]);
        let own = files(&std::fs::read_to_string("/proc/self/maps").unwrap());
        assert!(own.iter().any(|&(from, to)| (from..to).contains(&(files as *const () as usize))), "the code of this test");
    }
}
