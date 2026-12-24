//! What networks between nodes need alive: whoever gives the addresses, and the calls by which a
//! node knows whether it hears the others. If this stops, what is plugged in goes on talking.

use crate::model::{Desired, Key};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Without hearing a node for this long, it is no longer connected.
const SILENCE: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Contact {
    /// Both hear each other.
    pub connected: bool,
    /// Seconds since 1970 at which it began or stopped being so.
    pub since: u64,
    /// A packet as large as those of the machines also gets through.
    pub large: bool,
}

struct Heard {
    contact: Contact,
    last: Instant,
    last_large: Option<Instant>,
    hears_us: bool,
}

static HEARD: Mutex<BTreeMap<(Key, Key), Heard>> = Mutex::new(BTreeMap::new());

fn heard() -> MutexGuard<'static, BTreeMap<(Key, Key), Heard>> {
    HEARD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What `us` knows of `peer`. Nothing until it is heard for the first time.
pub fn contact(us: Key, peer: Key) -> Option<Contact> {
    let mut all = heard();
    let h = all.get_mut(&(us, peer))?;
    refresh(h, Instant::now());
    Some(h.contact)
}

fn refresh(h: &mut Heard, now: Instant) {
    let connected = h.hears_us && now.duration_since(h.last) < SILENCE;
    if connected != h.contact.connected {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        h.contact = Contact { connected, since, large: h.contact.large };
    }
    h.contact.large = h.last_large.is_some_and(|l| now.duration_since(l) < SILENCE);
}

/// A call of `peer` arrived.
pub fn note(us: Key, peer: Key, hears_us: bool, large: bool) {
    let now = Instant::now();
    let mut all = heard();
    let contact = Contact { connected: false, since: 0, large: false };
    let h = all.entry((us, peer)).or_insert(Heard { contact, last: now, last_large: None, hears_us });
    // Late: the silence before it also counts.
    refresh(h, now);
    (h.last, h.hears_us) = (now, hears_us);
    if large {
        h.last_large = Some(now);
    }
    refresh(h, now);
}

/// Whether anything came from it lately, although it may not hear us.
#[cfg(target_os = "linux")]
fn arrives(us: Key, peer: Key) -> bool {
    heard().get(&(us, peer)).is_some_and(|h| h.last.elapsed() < SILENCE)
}

/// Those that a node has to hear, and the largest packet between them.
pub fn peers(d: &Desired) -> Option<(Key, BTreeMap<Key, Option<std::net::SocketAddr>>, u32)> {
    let mut out: Option<(Key, BTreeMap<_, _>, u32)> = None;
    for n in &d.networks {
        let Some(s) = n.shared() else { continue };
        for p in &s.peers {
            let o = out.get_or_insert_with(|| (s.key, BTreeMap::new(), 0));
            let e = o.1.entry(p.key).or_insert(p.endpoint);
            *e = e.or(p.endpoint);
            o.2 = o.2.max(d.mtu(n));
        }
    }
    out
}

#[cfg(target_os = "linux")]
pub use linux::run;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::engine::Engine;
    use crate::giver::{Table, answer};
    use crate::host::Host;
    use crate::model::{MESH, PROBE_PORT, TUNNEL_OVERHEAD};
    use crate::wg;
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use std::collections::BTreeSet;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};
    use std::sync::{Arc, RwLock};

    const MAGIC: &[u8] = b"oxhive-1";
    const CALL: Duration = Duration::from_secs(2);
    /// Where a node is, is told again to the kernel this often while it does not answer.
    const RETRY: Duration = Duration::from_secs(10);

    type Tables = Arc<RwLock<BTreeMap<String, Table>>>;

    /// In the background, for as long as the program lives. It follows what is applied.
    pub fn run<H: Host + 'static>(engine: Arc<Engine<H>>) {
        std::thread::spawn(move || {
            let tables = Tables::default();
            let open = Arc::new(Mutex::new(BTreeSet::new()));
            let mut calls = None::<Calls>;
            loop {
                let d = engine.in_effect().ok().flatten().map(|s| s.desired).unwrap_or_default();
                let now: BTreeMap<_, _> = d.networks.iter().filter_map(|n| Some((n.giver_tap(), Table::of(&d, n)?))).collect();
                for tap in now.keys() {
                    if open.lock().unwrap_or_else(PoisonError::into_inner).insert(tap.clone()) {
                        let (tap, tables, open) = (tap.clone(), tables.clone(), open.clone());
                        std::thread::spawn(move || {
                            serve(&tap, &tables);
                            open.lock().unwrap_or_else(PoisonError::into_inner).remove(&tap);
                        });
                    }
                }
                *tables.write().unwrap_or_else(PoisonError::into_inner) = now;
                let wanted = peers(&d);
                if calls.as_ref().map(|c| c.us) != wanted.as_ref().map(|w| w.0) {
                    calls = None;
                }
                match wanted {
                    Some((us, peers, mtu)) => {
                        calls = calls.or_else(|| Calls::open(us));
                        match &mut calls {
                            Some(c) => c.round(&peers, mtu),
                            None => std::thread::sleep(Duration::from_secs(1)),
                        }
                    }
                    None => std::thread::sleep(Duration::from_secs(1)),
                }
            }
        });
    }

    fn tap(name: &str) -> std::io::Result<File> {
        /// `struct ifreq` with the name and the flags.
        #[repr(C, align(8))]
        struct Request([u8; 40]);
        let f = std::fs::OpenOptions::new().read(true).write(true).open("/dev/net/tun")?;
        let mut r = Request([0; 40]);
        r.0[..name.len()].copy_from_slice(name.as_bytes());
        r.0[16..18].copy_from_slice(&0x1002u16.to_ne_bytes()); // IFF_TAP | IFF_NO_PI
        // SAFETY: TUNSETIFF reads and writes a `struct ifreq`, and that is what it gets.
        unsafe { rustix::ioctl::ioctl(&f, rustix::ioctl::Updater::<0x4004_54ca, Request>::new(&mut r))? };
        Ok(f)
    }

    /// Until its network is gone. After a failure, whoever started it does so again.
    fn serve(name: &str, tables: &Tables) {
        let table = || tables.read().unwrap_or_else(PoisonError::into_inner).get(name).cloned();
        std::thread::sleep(Duration::from_millis(500)); // the interface may still be on its way
        // Opening it would create it, without the mark that says that it is ours.
        if !std::path::Path::new("/sys/class/net").join(name).exists() {
            return;
        }
        let Ok(mut f) = tap(name) else { return };
        let mut buffer = vec![0; 1 << 16];
        while table().is_some() {
            match poll(&mut [PollFd::new(&f, PollFlags::IN)], Some(&Timespec { tv_sec: 1, tv_nsec: 0 })) {
                Ok(0) | Err(rustix::io::Errno::INTR) => continue,
                Ok(_) => {}
                Err(_) => return,
            }
            let Ok(n) = f.read(&mut buffer) else { return };
            if let Some(reply) = table().and_then(|t| answer(&buffer[..n], &t)) {
                let _ = f.write(&reply);
            }
        }
    }

    struct Calls {
        us: Key,
        socket: UdpSocket,
        retried: Instant,
    }

    impl Calls {
        fn open(us: Key) -> Option<Self> {
            let socket = UdpSocket::bind((us.address(), PROBE_PORT)).ok()?;
            socket.set_read_timeout(Some(Duration::from_millis(250))).ok()?;
            Some(Self { us, socket, retried: Instant::now() })
        }

        /// Calls everybody, and then listens until it is time to call again.
        fn round(&mut self, peers: &BTreeMap<Key, Option<SocketAddr>>, mtu: u32) {
            let by_address: BTreeMap<Ipv6Addr, Key> = peers.keys().map(|k| (k.address(), *k)).collect();
            // With its IPv6 (40) and UDP (8) headers, as large as the largest of a machine.
            let large = (mtu + TUNNEL_OVERHEAD - 48) as usize;
            for (ip, k) in &by_address {
                let hears = [MAGIC, &[u8::from(arrives(self.us, *k))]].concat();
                let _ = self.socket.send_to(&hears, (*ip, PROBE_PORT));
                let mut hears = hears;
                hears.resize(large, 0);
                let _ = self.socket.send_to(&hears, (*ip, PROBE_PORT));
            }
            if self.retried.elapsed() > RETRY {
                self.retried = Instant::now();
                // The kernel follows a node that moves, but not if both do at once.
                for (k, e) in peers.iter().filter(|(k, e)| e.is_some() && !arrives(self.us, **k)) {
                    let _ = wg::set_peer(MESH, k, *e);
                }
            }
            let (start, mut buffer) = (Instant::now(), [0; 1 << 14]);
            while start.elapsed() < CALL {
                let Ok((n, SocketAddr::V6(from))) = self.socket.recv_from(&mut buffer) else { continue };
                let peer = by_address.get(SocketAddrV6::ip(&from));
                if let (Some(k), true, Some(hears)) = (peer, buffer[..n].starts_with(MAGIC), buffer[..n].get(MAGIC.len())) {
                    note(self.us, *k, *hears == 1, n >= large);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connected_is_when_both_hear_each_other() {
        let (a, b) = (Key([1; 32]), Key([2; 32]));
        assert_eq!(contact(a, b), None);
        note(a, b, false, false);
        assert!(!contact(a, b).unwrap().connected);
        note(a, b, true, false);
        let c = contact(a, b).unwrap();
        assert!(c.connected && !c.large && c.since > 0);
        note(a, b, true, true);
        assert!(contact(a, b).unwrap().large);
        heard().get_mut(&(a, b)).unwrap().last -= SILENCE;
        let c = contact(a, b).unwrap();
        assert!(!c.connected);
        assert!(contact(b, a).is_none());
    }
}
