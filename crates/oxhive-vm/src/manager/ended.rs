//! Why a machine is off, when it was the system or something outside that ended it. Lack of memory is only said
//! with proof: the control group of the machine, or the messages of the kernel, which `oxhive-node` reads. See
//! docs/RESOURCES.md.

use super::*;
use crate::groups::{Groups, Killed};
use crate::tasks::Tasks;
use oxhive_node::{client, proto::Ask};
use std::sync::OnceLock;

/// The memory is told as it was at its fullest in the last moments: once the machine is gone, there is room again.
const BEFORE: Duration = Duration::from_secs(30);
/// What the kernel says takes a moment to be in the journal.
const TRIES: u8 = 4;
/// In the activity.
const TASK: &str = "stop by the system";
/// How long an end for memory is told to who watches.
const DAY: u64 = 24 * 3600;
/// The last looks count whatever their age: a server without memory may take longer than that for each.
const LOOKS: usize = 3;
/// Machines with the most memory that are told.
const NAMED: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum By {
    /// It went past its own ceiling.
    Ceiling,
    /// The node had no memory left.
    Node,
    /// Neither the node nor itself: a limit that somebody put on Oxhive, or on something that contains it.
    Limit,
    /// The node was running out of it, and `systemd-oomd` did not wait for the kernel.
    Early,
    /// Signal 9 that nobody here sent, and nothing says that it was for its memory.
    Outside,
    /// QEMU itself failed.
    Failed,
}

/// Those with which a program ends that finds itself wrong, or is: ILL, ABRT, BUS, FPE and SEGV.
const FAULTS: [i32; 5] = [4, 6, 7, 8, 11];

impl By {
    pub(super) fn told(self) -> &'static str {
        match self {
            By::Ceiling => "Its process took much more memory than the machine has, so the system ended it. The others were not touched. Its log may say more.",
            By::Node => "The node ran out of memory and the system stopped this machine.",
            By::Limit => "The system stopped this machine, because a limit of memory was reached that somebody put on Oxhive as a whole.",
            By::Early => "The node was running out of memory and the system (systemd-oomd) stopped this machine.",
            By::Outside => "Something outside Oxhive ended its process.",
            By::Failed => "QEMU, the program that runs the machine, failed. For the machine it was as a power cut. Its log says more.",
        }
    }

    /// Here there was no room for it. On another node there may be.
    pub(super) fn starved(self) -> bool {
        matches!(self, By::Node | By::Limit | By::Early)
    }
}

/// For the alerts, which cannot depend on whether the machine is still off, or still here.
#[derive(Clone, Debug, Serialize)]
pub struct MemoryEnd {
    id: u32,
    name: String,
    at: u64,
    own: bool,
    why: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Holder {
    id: u32,
    memory: u64,
}

/// The memory of the node at one moment, in bytes.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
struct Look {
    total: u64,
    used: u64,
    /// From more to less. Only those with the most are told.
    machines: Vec<Holder>,
    /// Of all the machines together. The rest is of containers and of the other programs of the node.
    all_machines: u64,
}

/// For the page of the machine.
#[derive(Clone, Debug, Serialize)]
pub(super) struct EndedView {
    by: By,
    at: u64,
    /// Just before. Only for whoever sees the whole node.
    memory: Option<Look>,
}

/// It has ended, and it is not known why yet.
#[derive(Clone, Debug)]
struct Pending {
    pid: u32,
    since: u64,
    at: u64,
    memory: Option<Look>,
    proof: Option<By>,
    tries: u8,
}

/// Of a machine.
#[derive(Default)]
pub(super) struct End {
    /// The process that is a child of ours, so how it ends will be known.
    child: u32,
    /// How it ended: its signal, if it was one.
    exit: Option<(u32, Option<i32>)>,
    /// The same in words, with its code.
    how: Option<(u32, String)>,
    /// The process that we are killing ourselves.
    ours: u32,
    /// The process that we have asked to end.
    asked: u32,
    pending: Option<Pending>,
    known: Option<EndedView>,
}

#[derive(Default)]
pub(super) struct Ends {
    looks: Mutex<VecDeque<(Instant, Look)>>,
    tasks: OnceLock<Arc<Tasks>>,
    /// The last one of each machine.
    memory: Mutex<BTreeMap<u32, MemoryEnd>>,
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Wait,
    /// It ended by itself.
    Nothing,
    AskTheKernel { killed: bool },
    Known(By),
}

/// What can be said without asking anybody.
fn judge(p: &Pending, child: u32, exit: Option<(u32, Option<i32>)>) -> Verdict {
    if let Some(by) = p.proof {
        return Verdict::Known(by);
    }
    match exit.filter(|e| e.0 == p.pid) {
        Some((_, Some(9))) => Verdict::AskTheKernel { killed: true },
        Some((_, Some(s))) if FAULTS.contains(&s) => Verdict::Known(By::Failed),
        Some(_) => Verdict::Nothing,
        None if child == p.pid => Verdict::Wait,
        // It was started by the server before this one, and only its parent hears how it ended.
        None => Verdict::AskTheKernel { killed: false },
    }
}

/// What the C library writes when a program finds itself wrong, just before it ends.
fn says_that_it_failed(log: &[u8]) -> bool {
    let end = String::from_utf8_lossy(&log[log.len().saturating_sub(4096)..]);
    end.contains(": Assertion `") && end.trim_end().ends_with("' failed.")
}

/// What the group of a machine says. If the limit may be of a group above, only the kernel knows.
pub(super) fn proof(g: &Groups, id: u32) -> Option<By> {
    match g.killed(id)? {
        Killed::Ceiling => Some(By::Ceiling),
        Killed::Node => (!g.is_limited()).then_some(By::Node),
        Killed::Early => Some(By::Early),
    }
}

/// The fullest look at which the machine still had its memory. While it is ending it has none, and that look would
/// say that all of it was of others.
fn before(looks: &VecDeque<(Instant, Look)>, id: u32) -> Option<Look> {
    let mut l = looks.iter().map(|l| &l.1).filter(|l| l.machines.iter().any(|h| h.id == id)).max_by_key(|l| l.used)?.clone();
    l.machines.truncate(NAMED);
    Some(l)
}

impl Entry {
    /// Before killing it ourselves.
    pub(super) fn we_end(&self, pid: u32) {
        self.end.lock().unwrap().ours = pid;
    }

    /// Before asking QEMU itself to end.
    pub(super) fn we_ask_to_end(&self, pid: u32) {
        self.end.lock().unwrap().asked = pid;
    }

    pub(super) fn is_ended_by_us(&self, pid: u32) -> bool {
        let e = self.end.lock().unwrap();
        e.ours == pid || e.asked == pid
    }

    /// Its code or its signal, if it was heard.
    pub(super) fn how_it_ended(&self, pid: u32) -> Option<String> {
        self.end.lock().unwrap().how.as_ref().filter(|h| h.0 == pid).map(|h| h.1.clone())
    }

    /// Its process is gone, and how it ended is about to be heard.
    pub(super) fn is_to_be_heard(&self, pid: u32) -> bool {
        let e = self.end.lock().unwrap();
        e.child == pid && e.how.as_ref().is_none_or(|h| h.0 != pid)
    }

    /// It has just been started, and we will hear how it ends.
    pub(super) fn is_child(&self, pid: u32) {
        let mut e = self.end.lock().unwrap();
        (e.child, e.known) = (pid, None);
    }

    /// Before `clear_runtime`.
    pub(super) fn heard_end(&self, pid: u32, status: std::process::ExitStatus) {
        let by = if self.is_ended_by_us(pid) {
            "Oxhive ended it"
        } else if self.ha.has_passed() {
            "Its deadline had passed, so its guard ended it"
        } else {
            "Oxhive had not asked it to end"
        };
        println!("The QEMU of machine {} (process {pid}) ended: {status}. {by}", self.vm().id);
        #[cfg(unix)]
        let signal = std::os::unix::process::ExitStatusExt::signal(&status);
        #[cfg(not(unix))]
        let signal = { let _ = status; None };
        let mut end = self.end.lock().unwrap();
        (end.exit, end.how) = (Some((pid, signal)), Some((pid, status.to_string())));
    }

    pub(super) fn ended_view(&self) -> Option<EndedView> {
        self.runtime().is_none().then(|| self.end.lock().unwrap().known.clone()).flatten()
    }

    pub(super) fn ended_by_system(&self) -> Option<&'static str> {
        self.ended_view().map(|v| v.by.told())
    }

    /// Found in its group when it was closed. Returns whether nobody had looked before.
    fn found_killed(&self, by: By) -> bool {
        let mut end = self.end.lock().unwrap();
        let e = &mut *end;
        match &mut e.pending {
            Some(p) => p.proof = p.proof.or(Some(by)),
            None if e.known.is_none() => {
                e.known = Some(EndedView { by, at: now(), memory: None });
                return true;
            }
            None => {}
        }
        false
    }
}

impl Manager {
    /// Only once, before anything happens.
    pub fn use_tasks(&self, tasks: Arc<Tasks>) {
        let _ = self.ends.tasks.set(tasks);
    }

    /// The ends for memory of the last day.
    pub fn memory_ends(&self) -> Vec<MemoryEnd> {
        let mut all = self.ends.memory.lock().unwrap();
        all.retain(|_, d| now().saturating_sub(d.at) < DAY);
        all.values().cloned().collect()
    }

    fn tell_memory(&self, e: &Entry, by: By, at: u64) {
        if !matches!(by, By::Outside | By::Failed) {
            let vm = e.vm();
            self.ends.memory.lock().unwrap().insert(vm.id, MemoryEnd { id: vm.id, name: vm.settings.name.clone(), at, own: by == By::Ceiling, why: by.told() });
        }
    }

    pub(super) fn found_killed(&self, e: &Entry, by: By) {
        if e.found_killed(by) {
            self.tell_memory(e, by, now());
        }
    }

    /// How the memory is now, after looking at every machine.
    pub(super) fn look_at_all_memory(&self) {
        let (total, used) = { let sys = self.sys.lock().unwrap(); (sys.total_memory(), sys.used_memory()) };
        let mut machines: Vec<_> = self.entries().iter().filter_map(|e| Some(Holder { id: e.vm().id, memory: e.runtime()?.memory })).filter(|h| h.memory > 0).collect();
        machines.sort_by_key(|h| std::cmp::Reverse(h.memory));
        let all_machines = machines.iter().map(|h| h.memory).sum();
        let mut looks = self.ends.looks.lock().unwrap();
        looks.push_back((Instant::now(), Look { total, used, machines, all_machines }));
        while looks.len() > LOOKS && looks[0].0.elapsed() > BEFORE {
            looks.pop_front();
        }
    }

    /// Its process is gone. Returns what is known for certain already.
    pub(super) fn note_end(&self, e: &Entry, pid: u32, since: u64, by_deadline: bool) -> Option<By> {
        let proof = self.groups().and_then(|g| proof(g, e.vm().id));
        let memory = before(&self.ends.looks.lock().unwrap(), e.vm().id);
        let mut end = e.end.lock().unwrap();
        if end.ours == pid || by_deadline {
            return None;
        }
        let at = now();
        if let Some(by) = proof {
            end.known = Some(EndedView { by, at, memory: memory.clone() });
        }
        end.pending = Some(Pending { pid, since, at, memory, proof, tries: 0 });
        proof
    }

    /// Apart from who looks at the machines, because the journal may take long to read.
    pub async fn follow_ends(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            self.judge_ends().await;
        }
    }

    /// Finds out why those that have just ended did.
    async fn judge_ends(&self) {
        join_all(self.entries().iter().map(|e| self.judge_end(e))).await;
    }

    async fn judge_end(&self, e: &Entry) {
        let (p, verdict) = {
            let mut end = e.end.lock().unwrap();
            let Some(p) = end.pending.clone() else { return };
            match judge(&p, end.child, end.exit) {
                Verdict::Wait => return,
                Verdict::Nothing => return end.pending = None,
                v => (p, v),
            }
        };
        let by = match verdict {
            Verdict::Known(by) => by,
            Verdict::AskTheKernel { killed } => match self.ask_the_kernel(&p).await {
                Some(by) => by,
                None if p.tries + 1 < TRIES => {
                    if let Some(p) = &mut e.end.lock().unwrap().pending {
                        p.tries += 1;
                    }
                    return;
                }
                None if killed => By::Outside,
                // All that is left of how it ended, if it was so. It is a new one at each start.
                None if says_that_it_failed(&super::end_of(&self.vm_dir(e.vm().id).join("qemu.log"))) => By::Failed,
                // Nobody knows how it ended.
                None => return e.end.lock().unwrap().pending = None,
            },
            _ => return,
        };
        self.conclude(e, p, by);
    }

    async fn ask_the_kernel(&self, p: &Pending) -> Option<By> {
        let (socket, ask) = (self.node_service(), Ask::Killed { pid: p.pid, since: p.since });
        let answer = tokio::task::spawn_blocking(move || client::ask::<Option<oxhive_node::proto::Killed>>(&socket, &ask, Duration::from_secs(12))).await;
        // Without that service, or if it cannot find out, there is no proof.
        answer.ok()?.ok()?.map(|k| if k.limit { By::Limit } else { By::Node })
    }

    fn conclude(&self, e: &Entry, p: Pending, by: By) {
        let id = e.vm().id;
        self.tell_memory(e, by, p.at);
        {
            let mut end = e.end.lock().unwrap();
            end.pending = None;
            if e.runtime().is_none() {
                end.known = Some(EndedView { by, at: p.at, memory: p.memory });
            }
        }
        if by.starved() {
            self.starved_late(e, by);
        }
        eprintln!("Warning: machine {id}: {}", by.told());
        if let Some(tasks) = self.ends.tasks.get() {
            // Whoever sees the machine reads this, and not all of them may know how loaded the node is.
            let more = if matches!(by, By::Node | By::Early) { " Its page says what to do." } else { "" };
            let text = format!("{}{more}", by.told());
            tasks.spawn(TASK, Some(id), "oxhive", async move { Err::<(), _>(anyhow::anyhow!(text).into()) });
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::backup::tests::Lab;
    use super::*;

    fn ended(pid: u32, proof: Option<By>) -> Pending {
        Pending { pid, since: 0, at: 0, memory: None, proof, tries: 0 }
    }

    #[test]
    fn says_only_what_is_proven() {
        let p = ended(7, None);
        assert_eq!(judge(&p, 7, None), Verdict::Wait);
        assert_eq!(judge(&p, 7, Some((6, Some(9)))), Verdict::Wait, "that was another one");
        assert_eq!(judge(&p, 7, Some((7, Some(9)))), Verdict::AskTheKernel { killed: true });
        for exit in [None, Some(15)] {
            assert_eq!(judge(&p, 7, Some((7, exit))), Verdict::Nothing, "{exit:?}");
        }
        for exit in FAULTS {
            assert_eq!(judge(&p, 7, Some((7, Some(exit)))), Verdict::Known(By::Failed), "{exit}");
        }
        assert_eq!(judge(&p, 0, None), Verdict::AskTheKernel { killed: false });
        assert_eq!(judge(&ended(7, Some(By::Node)), 7, None), Verdict::Known(By::Node));
        assert!(By::Node.starved() && By::Limit.starved() && By::Early.starved() && !By::Ceiling.starved() && !By::Outside.starved());
    }

    #[test]
    fn knows_a_failure_by_the_last_thing_that_was_written() {
        let line = "qemu-system-x86_64: block.c:2948: bdrv_replace_child_noperm: Assertion `old_bs != new_bs' failed.\n";
        assert!(says_that_it_failed(line.as_bytes()) && says_that_it_failed(format!("{}{line}", "é".repeat(5000)).as_bytes()));
        assert!(!says_that_it_failed(b"") && !says_that_it_failed(format!("{line}terminating on signal 15 from pid 1\n").as_bytes()));
    }

    #[test]
    fn tells_the_memory_from_when_the_machine_had_it() {
        let look = |used, ids: &[u32]| (Instant::now(), Look { total: 9, used, machines: ids.iter().map(|&id| Holder { id, memory: 1 }).collect(), all_machines: 0 });
        let mut looks: VecDeque<_> = [look(6, &[7, 8]), look(8, &[8, 7]), look(9, &[8])].into();
        assert_eq!(before(&looks, 7), Some(look(8, &[8, 7]).1), "at the last one it was already ending");
        assert_eq!(before(&looks, 8).unwrap().used, 9);
        assert_eq!(before(&looks, 1), None);
        looks.push_back(look(9, &[1, 2, 3, 4, 5, 6, 7]));
        assert_eq!(before(&looks, 7).unwrap().machines.len(), NAMED);
    }

    /// Until the activity has it so many times.
    async fn told(m: &Arc<Manager>, tasks: &Arc<Tasks>, count: usize) -> Vec<String> {
        for _ in 0..200 {
            m.judge_ends().await;
            let all: Vec<_> = tasks.list().into_iter().filter(|t| t.action == TASK).filter_map(|t| t.message).collect();
            if all.len() == count {
                return all;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the activity does not say it {count} times: {:?}", tasks.list());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_signal_without_proof_is_something_outside() {
        let lab = Lab::new().await;
        let m = &lab.0;
        let tasks = Arc::new(Tasks::load(lab.1.join("tasks.jsonl")));
        m.use_tasks(tasks.clone());
        m.use_node_service(lab.1.join("nobody.sock"));
        let e = m.entry(100).unwrap();
        // SAFETY: no pointers; a QEMU of this test.
        let kill = |pid: u32| unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        let off = async || while e.runtime().is_some() { tokio::time::sleep(Duration::from_millis(20)).await };

        // Asked for here, whatever it takes.
        m.start(100).await.unwrap();
        let pid = e.runtime().unwrap().pid;
        e.we_end(pid);
        kill(pid);
        off().await;
        for _ in 0..=TRIES { m.judge_ends().await }
        assert!(e.ended_view().is_none() && tasks.list().is_empty(), "it was us");

        m.start(100).await.unwrap();
        m.look_at_all_memory();
        kill(e.runtime().unwrap().pid);
        off().await;
        assert_eq!(told(m, &tasks, 1).await, [By::Outside.told()], "and nothing of the memory");
        assert_eq!(e.ended_by_system(), Some(By::Outside.told()));
        assert!(m.memory_ends().is_empty());

        // On again, that is over.
        m.start(100).await.unwrap();
        assert!(e.ended_view().is_none());

        // With proof, it goes with the memory of the moment before.
        *m.ends.looks.lock().unwrap() = [7, 8, 2].map(|used| (Instant::now(), Look { total: 9, used, machines: vec![Holder { id: 100, memory: 1 }], all_machines: 1 })).into();
        kill(e.runtime().unwrap().pid);
        off().await;
        m.found_killed(&e, By::Node);
        assert!(told(m, &tasks, 2).await.iter().any(|t| t.starts_with(By::Node.told())));
        let v = e.ended_view().unwrap();
        assert!(v.by == By::Node && v.memory.unwrap().used == 8);
        m.start(100).await.unwrap();
        let ends = m.memory_ends();
        assert!(ends.len() == 1 && ends[0].id == 100 && !ends[0].own, "it is told although it runs again: {ends:?}");
        lab.end().await;
    }
}
