//! Clock of the host since it booted, in milliseconds. It goes on while the host is suspended and
//! every process of the host reads the same, so a deadline can be handed from one to another.
//! Readings from different hosts are never compared.

pub type Ms = u64;

#[cfg(target_os = "linux")]
pub fn now() -> Ms {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000
}

#[cfg(windows)]
pub fn now() -> Ms {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTickCount64() -> u64;
    }
    // SAFETY: no arguments and no preconditions.
    unsafe { GetTickCount64() }
}

/// Only for development: it does not promise to count suspended time.
#[cfg(not(any(target_os = "linux", windows)))]
pub fn now() -> Ms {
    use std::{sync::OnceLock, time::Instant};
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as Ms
}
