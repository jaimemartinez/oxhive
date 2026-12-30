//! Shares the connections to a service among the machines that give it.
//!
//! It ends each connection and opens another one: the kernel of the node never forwards what the
//! machines say. It has no privileges and decides nothing. What to share is in a file that
//! `oxhive-net` writes, and what the filter of the networks does not let through does not get here.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

/// Of all the services. Each one is two sockets.
pub const MOST: usize = 12_000;
/// Of one service, so that it does not leave the others without any.
pub const MOST_EACH: usize = 6_000;
const PIECE: usize = 64 << 10;
/// Machines that are tried for a connection before giving it up.
const TRIES: usize = 3;
/// Times in a row that a machine has to fail to get no new connections.
const FAILURES: u32 = 3;

#[derive(Clone, Copy, Debug)]
pub struct Times {
    pub connect: Duration,
    /// Between one test of a machine and the next.
    pub test: Duration,
    /// A connection counts at least this long. Otherwise a machine that cuts them at once would
    /// always be the one with the fewest, and would get them all.
    pub counts: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self { connect: Duration::from_secs(2), test: Duration::from_secs(3), counts: Duration::from_secs(1) }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub services: Vec<Service>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// Only to say of which one it is.
    pub id: String,
    pub at: SocketAddr,
    /// The address with which the machines are called.
    pub from: IpAddr,
    pub to: Vec<Target>,
    /// The machines are told who calls, with the first line of the PROXY protocol.
    #[serde(default)]
    pub proxy: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub vm: String,
    pub at: SocketAddr,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// Why the last plan could not be followed: the one before goes on.
    pub problem: Option<String>,
    /// What the program that this one took over from still has open.
    #[serde(default)]
    pub before: Option<Before>,
    pub services: Vec<ServiceReport>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Before {
    pub open: usize,
    /// When it is cut, in seconds since 1970.
    pub until: u64,
    /// How many programs have it: one that takes over may find another that had not ended.
    #[serde(default)]
    pub programs: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceReport {
    pub id: String,
    /// Why it does not listen.
    pub problem: Option<String>,
    pub open: usize,
    pub total: u64,
    /// Those that no machine took, or that were too many.
    pub lost: u64,
    /// No machine passes the test. It is more likely that the test is wrong, so all get connections.
    pub none: bool,
    pub to: Vec<TargetReport>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TargetReport {
    pub vm: String,
    pub at: SocketAddr,
    /// Nothing until it is known.
    pub good: Option<bool>,
    /// Since when it is, or is not, in seconds since 1970.
    pub since: Option<u64>,
    pub error: Option<String>,
    pub open: usize,
    pub total: u64,
    /// It is not of the service any more, and what it had open goes on until it ends.
    pub leaving: bool,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Health {
    /// Unknown at the beginning, and then it gets connections like those that are good.
    good: Option<bool>,
    since: Option<u64>,
    failures: u32,
    error: Option<String>,
}

struct Machine {
    target: Target,
    open: AtomicUsize,
    /// Those that are over but still count.
    recent: AtomicUsize,
    total: AtomicU64,
    health: Mutex<Health>,
}

impl Machine {
    fn new(target: Target) -> Arc<Self> {
        Arc::new(Self { target, open: Default::default(), recent: Default::default(), total: Default::default(), health: Default::default() })
    }

    fn out(&self) -> bool {
        lock(&self.health).good == Some(false)
    }

    fn load(&self) -> usize {
        self.open.load(Relaxed) + self.recent.load(Relaxed)
    }

    fn passed(&self) {
        let mut h = lock(&self.health);
        if h.good != Some(true) {
            h.since = Some(now());
        }
        (h.good, h.failures, h.error) = (Some(true), 0, None);
    }

    fn failed(&self, why: String) {
        let mut h = lock(&self.health);
        h.failures = h.failures.saturating_add(1);
        h.error = Some(why);
        if h.failures >= FAILURES && h.good != Some(false) {
            (h.good, h.since) = (Some(false), Some(now()));
        }
    }
}

/// A connection that counts for its machine until it ends in any manner.
struct Held {
    machine: Arc<Machine>,
    began: Instant,
    counts: Duration,
}

impl Held {
    fn new(machine: Arc<Machine>, counts: Duration) -> Self {
        machine.open.fetch_add(1, Relaxed);
        Self { machine, began: Instant::now(), counts }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.machine.open.fetch_sub(1, Relaxed);
        if let Some(left) = self.counts.checked_sub(self.began.elapsed())
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            self.machine.recent.fetch_add(1, Relaxed);
            let m = self.machine.clone();
            rt.spawn(async move {
                sleep(left).await;
                m.recent.fetch_sub(1, Relaxed);
            });
        }
    }
}

struct Count(Arc<AtomicUsize>);

impl Count {
    fn take(of: &Arc<AtomicUsize>, most: usize) -> Option<Self> {
        of.try_update(Relaxed, Relaxed, |n| (n < most).then_some(n + 1)).ok()?;
        Some(Self(of.clone()))
    }
}

impl Drop for Count {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

struct Running {
    spec: Mutex<Service>,
    /// Where it listens. The one that takes over gets the same one, with who is waiting in it.
    door: Mutex<Option<Arc<TcpListener>>>,
    machines: Mutex<Vec<Arc<Machine>>>,
    /// Out of the service, with something still open.
    leaving: Mutex<Vec<Arc<Machine>>>,
    problem: Mutex<Option<String>>,
    open: Arc<AtomicUsize>,
    turn: AtomicUsize,
    total: AtomicU64,
    lost: AtomicU64,
    all: Arc<AtomicUsize>,
    times: Times,
}

impl Running {
    fn set(&self, spec: Service) {
        let mut machines = lock(&self.machines);
        let mut before = std::mem::take(&mut *machines);
        let mut leaving = lock(&self.leaving);
        before.extend(leaving.drain(..));
        // One that comes back goes on with what it had.
        *machines = spec.to.iter().map(|t| match before.iter().position(|m| m.target == *t) {
            Some(i) => before.swap_remove(i),
            None => Machine::new(t.clone()),
        }).collect();
        *leaving = before;
        *lock(&self.spec) = spec;
    }

    /// What another one knew. Otherwise a machine that is out would get connections again.
    fn remember(&self, was: &ServiceReport) {
        self.total.store(was.total, Relaxed);
        self.lost.store(was.lost, Relaxed);
        for m in lock(&self.machines).iter() {
            if let Some(w) = was.to.iter().find(|w| !w.leaving && w.vm == m.target.vm && w.at == m.target.at) {
                m.total.store(w.total, Relaxed);
                *lock(&m.health) = Health { good: w.good, since: w.since, failures: if w.good == Some(false) { FAILURES } else { 0 }, error: w.error.clone() };
            }
        }
    }

    /// The one with the fewest, and among equals each one in its turn.
    fn choose(&self, tried: &[SocketAddr]) -> Option<Arc<Machine>> {
        let all: Vec<_> = lock(&self.machines).iter().filter(|m| !tried.contains(&m.target.at)).map(|m| (m.load(), m.out(), m.clone())).collect();
        let none = all.iter().all(|(_, out, _)| *out);
        let can: Vec<_> = all.into_iter().filter(|(_, out, _)| none || !out).collect();
        let least = can.iter().map(|(n, _, _)| *n).min()?;
        let equal: Vec<_> = can.into_iter().filter(|(n, _, _)| *n == least).collect();
        let turn = self.turn.fetch_add(1, Relaxed) % equal.len();
        equal.into_iter().nth(turn).map(|(_, _, m)| m)
    }

    async fn serve(self: Arc<Self>, client: TcpStream, who: SocketAddr) {
        let (from, proxy, at) = {
            let s = lock(&self.spec);
            (s.from, s.proxy, s.at)
        };
        let mut tried = Vec::new();
        while tried.len() < TRIES {
            let Some(m) = self.choose(&tried) else { break };
            tried.push(m.target.at);
            // Counted from now on, so that many at once do not all go to the same one.
            let _held = Held::new(m.clone(), self.times.counts);
            match connect(from, m.target.at, self.times.connect).await {
                Ok(machine) => {
                    m.total.fetch_add(1, Relaxed);
                    let _ = carry(client, machine, proxy.then(|| hello(who, at))).await;
                    return;
                }
                Err(e) => m.failed(e),
            }
        }
        self.lost.fetch_add(1, Relaxed);
    }

    /// Whether each machine takes connections. For it, one that is opened and closed.
    async fn test(self: Arc<Self>) {
        loop {
            let (from, proxy) = {
                let s = lock(&self.spec);
                (s.from, s.proxy)
            };
            let machines = lock(&self.machines).clone();
            let most = self.times.connect;
            let tests: Vec<_> = machines.into_iter().map(|m| {
                tokio::spawn(async move {
                    match connect(from, m.target.at, most).await {
                        Ok(mut s) => {
                            m.passed();
                            if proxy {
                                let _ = timeout(most, s.write_all(b"PROXY UNKNOWN\r\n")).await;
                            }
                        }
                        Err(e) => m.failed(e),
                    }
                })
            }).collect();
            for t in tests {
                let _ = t.await;
            }
            lock(&self.leaving).retain(|m| m.open.load(Relaxed) > 0);
            sleep(self.times.test).await;
        }
    }

    async fn listen(self: Arc<Self>) {
        let at = lock(&self.spec).at;
        loop {
            // The address may not be there yet: it comes with the network.
            let given = lock(&self.door).clone();
            let listener = match given.map_or_else(|| door(at).map(Arc::new), Ok) {
                Ok(l) => l,
                Err(e) => {
                    *lock(&self.problem) = Some(format!("It cannot listen at {at}: {e}"));
                    sleep(Duration::from_secs(1)).await;
                    continue;
                }
            };
            *lock(&self.problem) = None;
            *lock(&self.door) = Some(listener.clone());
            loop {
                match listener.accept().await {
                    Ok((client, who)) => {
                        self.total.fetch_add(1, Relaxed);
                        let (Some(one), Some(all)) = (Count::take(&self.open, MOST_EACH), Count::take(&self.all, MOST)) else {
                            self.lost.fetch_add(1, Relaxed);
                            continue;
                        };
                        let me = self.clone();
                        tokio::spawn(async move {
                            let _counted = (one, all);
                            me.serve(client, who).await;
                        });
                    }
                    // Of one that left before it was attended to, or without room for more files.
                    Err(_) => sleep(Duration::from_millis(20)).await,
                }
            }
        }
    }

    fn report(&self) -> ServiceReport {
        let one = |m: &Arc<Machine>, leaving| {
            let h = lock(&m.health);
            TargetReport {
                vm: m.target.vm.clone(), at: m.target.at, good: h.good, since: h.since, error: h.error.clone(),
                open: m.open.load(Relaxed), total: m.total.load(Relaxed), leaving,
            }
        };
        let mut to: Vec<_> = lock(&self.machines).iter().map(|m| one(m, false)).collect();
        let none = !to.is_empty() && to.iter().all(|t| t.good == Some(false));
        to.extend(lock(&self.leaving).iter().filter(|m| m.open.load(Relaxed) > 0).map(|m| one(m, true)));
        ServiceReport {
            id: lock(&self.spec).id.clone(), problem: lock(&self.problem).clone(),
            open: self.open.load(Relaxed), total: self.total.load(Relaxed), lost: self.lost.load(Relaxed), none, to,
        }
    }
}

fn hello(who: SocketAddr, at: SocketAddr) -> String {
    let family = if who.is_ipv4() { "TCP4" } else { "TCP6" };
    format!("PROXY {family} {} {} {} {}\r\n", who.ip(), at.ip(), who.port(), at.port())
}

async fn connect(from: IpAddr, to: SocketAddr, most: Duration) -> Result<TcpStream, String> {
    let go = async {
        let s = if to.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
        options::late_port(&s);
        s.bind(SocketAddr::new(from, 0))?;
        s.connect(to).await
    };
    match timeout(most, go).await {
        Ok(Ok(s)) => Ok(s),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => Err("Nothing listens at that port".into()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("It does not answer".into()),
    }
}

/// Until both have finished. One that has said everything may still be listening.
async fn carry(mut client: TcpStream, mut machine: TcpStream, first: Option<String>) -> std::io::Result<()> {
    for s in [&client, &machine] {
        let _ = s.set_nodelay(true);
        options::notice_when_gone(s);
    }
    if let Some(f) = first {
        machine.write_all(f.as_bytes()).await?;
    }
    tokio::io::copy_bidirectional_with_sizes(&mut client, &mut machine, PIECE, PIECE).await.map(drop)
}

#[cfg(target_os = "linux")]
mod options {
    use rustix::net::sockopt;
    use std::os::fd::AsRawFd;
    use std::time::Duration;
    use tokio::net::{TcpSocket, TcpStream};

    /// The port is chosen when it is known where it goes, so that the same one serves for several
    /// machines. Otherwise they run out with a few hundred connections each second.
    pub fn late_port(s: &TcpSocket) {
        unsafe extern "C" {
            fn setsockopt(fd: i32, level: i32, name: i32, value: *const i32, len: u32) -> i32;
        }
        // SAFETY: IP_BIND_ADDRESS_NO_PORT (24) of IPPROTO_IP reads one `int`, and that is what it gets.
        // Where it does not exist, it goes on without it.
        unsafe { setsockopt(s.as_raw_fd(), 0, 24, &1, 4) };
    }

    /// Whoever was turned off without saying so stops counting in about a minute.
    pub fn notice_when_gone(s: &TcpStream) {
        let _ = sockopt::set_socket_keepalive(s, true);
        let _ = sockopt::set_tcp_keepidle(s, Duration::from_secs(30));
        let _ = sockopt::set_tcp_keepintvl(s, Duration::from_secs(10));
        let _ = sockopt::set_tcp_keepcnt(s, 3);
        let _ = sockopt::set_tcp_user_timeout(s, 60_000);
    }
}

#[cfg(not(target_os = "linux"))]
mod options {
    use tokio::net::{TcpSocket, TcpStream};
    pub fn late_port(_: &TcpSocket) {}
    pub fn notice_when_gone(_: &TcpStream) {}
}

fn door(at: SocketAddr) -> std::io::Result<TcpListener> {
    let s = if at.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    #[cfg(unix)]
    s.set_reuseaddr(true)?;
    s.bind(at)?;
    s.listen(1024)
}

fn ready(l: std::net::TcpListener) -> std::io::Result<TcpListener> {
    l.set_nonblocking(true)?;
    TcpListener::from_std(l)
}

struct Shared {
    what: Arc<Running>,
    tasks: [JoinHandle<()>; 2],
}

impl Shared {
    fn stop(&self) {
        self.tasks.iter().for_each(JoinHandle::abort);
        lock(&self.what.door).take();
    }
}

/// What is being shared now.
#[derive(Default)]
pub struct Front {
    running: Mutex<BTreeMap<SocketAddr, Shared>>,
    problem: Mutex<Option<String>>,
    all: Arc<AtomicUsize>,
    before: Mutex<Option<Before>>,
    times: Times,
}

/// What one gives to the one that takes over from it.
#[derive(Debug, Serialize, Deserialize)]
pub struct Handover {
    pub plan: Plan,
    /// Of each socket that goes with it.
    pub doors: Vec<SocketAddr>,
    pub report: Report,
}

impl Front {
    pub fn new(times: Times) -> Self {
        Self { times, ..Self::default() }
    }

    /// From now on, this. What does not change is not interrupted.
    pub fn follow(&self, plan: &Plan) {
        self.begin(plan, &mut BTreeMap::new(), &Report::default());
    }

    /// Goes on from where another one was.
    pub fn resume(&self, h: &Handover, doors: Vec<std::net::TcpListener>) -> std::io::Result<()> {
        let mut doors = h.doors.iter().copied().zip(doors.into_iter().map(ready)).map(|(at, l)| Ok((at, Arc::new(l?)))).collect::<std::io::Result<_>>()?;
        self.begin(&h.plan, &mut doors, &h.report);
        Ok(())
    }

    /// What another one needs to go on from here. This one goes on until `leave`.
    pub fn hand(&self) -> (Handover, Vec<Arc<TcpListener>>) {
        let running = lock(&self.running);
        let (doors, sockets) = running.iter().filter_map(|(at, s)| Some((*at, lock(&s.what.door).clone()?))).unzip();
        let plan = Plan { services: running.values().map(|s| lock(&s.what.spec).clone()).collect() };
        drop(running);
        (Handover { plan, doors, report: self.report() }, sockets)
    }

    /// Takes nothing new. What is open goes on.
    pub fn leave(&self) {
        for s in std::mem::take(&mut *lock(&self.running)).into_values() {
            s.stop();
        }
    }

    /// Connections open in all the services, also those that are no longer declared and those of
    /// whoever was before.
    pub fn open(&self) -> usize {
        self.all.load(Relaxed) + lock(&self.before).map_or(0, |b| b.open)
    }

    /// Programs of before that have not ended.
    pub fn programs(&self) -> u32 {
        lock(&self.before).map_or(0, |b| b.programs)
    }

    pub fn before(&self, b: Option<Before>) {
        *lock(&self.before) = b;
    }

    fn begin(&self, plan: &Plan, doors: &mut BTreeMap<SocketAddr, Arc<TcpListener>>, was: &Report) {
        let mut running = lock(&self.running);
        running.retain(|at, s| {
            let stays = plan.services.iter().any(|s| s.at == *at);
            if !stays {
                s.stop();
            }
            stays
        });
        for s in &plan.services {
            if let Some(r) = running.get(&s.at) {
                r.what.set(s.clone());
                continue;
            }
            let r = Arc::new(Running {
                spec: Mutex::new(s.clone()), door: Mutex::new(doors.remove(&s.at)), machines: Default::default(), leaving: Default::default(), problem: Default::default(), open: Default::default(),
                turn: Default::default(), total: Default::default(), lost: Default::default(), all: self.all.clone(), times: self.times,
            });
            r.set(s.clone());
            if let Some(w) = was.services.iter().find(|w| w.id == s.id) {
                r.remember(w);
            }
            let tasks = [tokio::spawn(r.clone().listen()), tokio::spawn(r.clone().test())];
            running.insert(s.at, Shared { what: r, tasks });
        }
    }

    pub fn say(&self, problem: Option<String>) {
        *lock(&self.problem) = problem;
    }

    pub fn report(&self) -> Report {
        Report { problem: lock(&self.problem).clone(), before: *lock(&self.before), services: lock(&self.running).values().map(|s| s.what.report()).collect() }
    }
}
