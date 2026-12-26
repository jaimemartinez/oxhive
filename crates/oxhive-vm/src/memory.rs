//! Gives back to the node the memory that was needed for an instant.
//!
//! Exports, pictures and passwords take some MiB each. When they are freed, the allocator keeps them for the thread that had them, and with many threads that
//! was more than 100 MiB which nobody used. Asking the kernel for each large piece also cures it, but made the backups 40% slower.
//!
//! So the pieces stay with the allocator, in two areas instead of eight for each processor, and it gives back what is left over at their ends. What is
//! free in the middle is given back from here. Neither is enough alone: 54 and 92 MiB after many exports, and 7 with both.

use std::time::Duration;

const EVERY: Duration = Duration::from_secs(5);
const GROWN: u64 = 8 << 20;

/// Before there are other threads.
pub fn prepare() {
    // Without the first one, it changes the second one by itself.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 32 << 20);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 4 << 20);
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

/// What only this process has.
fn own() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kib: u64 = status.lines().find_map(|l| l.strip_prefix("RssAnon:"))?.trim().strip_suffix(" kB")?.parse().ok()?;
    Some(kib << 10)
}

/// What is free goes back to the node. Nothing that is in use moves.
fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0);
    }
}

/// After something that took a lot, without waiting for the next look.
pub async fn give_back_now() {
    let _ = tokio::task::spawn_blocking(give_back).await;
}

/// Looks now and then whether it has grown. While it has not, it costs reading one file.
pub fn watch() {
    let look = || {
        let mut least = own()?;
        loop {
            std::thread::sleep(EVERY);
            let now = own()?;
            least = if now > least + GROWN {
                give_back();
                own()?
            } else {
                least.min(now)
            };
        }
    };
    // Without it everything works the same, with more memory.
    let _ = std::thread::Builder::new().name("memory".into()).spawn(move || -> Option<()> { look() });
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    use super::*;

    /// In small pieces, that the allocator never asks the kernel for one by one. Something after them is still in use, so they cannot go by themselves.
    #[test]
    fn what_was_freed_goes_back() {
        let pieces: Vec<Vec<u8>> = (0..1024).map(|_| vec![1; 64 << 10]).collect();
        let last = vec![1u8; 1000];
        let full = own().unwrap();
        drop(pieces);
        give_back();
        let after = own().unwrap();
        // Other tests take memory at the same time.
        assert!(after + (32 << 20) < full, "{full} -> {after}");
        assert_eq!(last.len(), 1000);
    }
}
