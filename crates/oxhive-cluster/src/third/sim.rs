//! Two nodes, the wire between them and the drive with the third vote, with everything that can go wrong with each. The
//! third vote is the real code. The consensus of the nodes is a small one written here, which does what openraft
//! does and at any moment: what is looked at is that an entry that was agreed is never lost nor changed, and that who
//! believes to lead with a majority knows of everything that was agreed before it asked.

use super::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

const PSK: [u8; 32] = [7; 32];
const NONCE: [u8; 32] = [9; 32];
/// The third vote in the consensus. Between the other two, so that who wins a tie is not always the same.
const THIRD: u64 = 2;
const ID: [u64; 2] = [1, 3];

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn under(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.under(n) == 0
    }
}

type Blocks = BTreeMap<u64, Vec<u8>>;

struct Asked {
    id: u64,
    node: usize,
    op: Op,
    /// The process that asked for it is not there any more.
    orphan: bool,
    /// Blocks that are written already.
    done: BTreeSet<usize>,
}

#[derive(Default)]
struct Drive {
    blocks: Blocks,
    asked: Vec<Asked>,
    answers: BTreeMap<u64, io::Result<Vec<u8>>>,
    last: u64,
    now: Duration,
}

impl Drive {
    fn put(&mut self, at: u64, data: &[u8]) {
        self.blocks.insert(at / BLOCK as u64, data.to_vec());
    }

    /// One thing of one request, and whether it ended.
    fn step(&mut self, i: usize, dice: &mut Dice) {
        let a = &mut self.asked[i];
        let answer = match &a.op {
            Op::Read { at, len } => {
                let from = at / BLOCK as u64;
                let all = (from..from + *len as u64 / BLOCK as u64).flat_map(|b| self.blocks.get(&b).cloned().unwrap_or(vec![0; BLOCK]));
                Some(all.collect())
            }
            Op::Write { at, data } => {
                // In any order, and a block may be seen half written.
                let left: Vec<usize> = (0..data.len() / BLOCK).filter(|b| !a.done.contains(b)).collect();
                let b = left[dice.under(left.len())];
                let new = &data[b * BLOCK..][..BLOCK];
                let place = at / BLOCK as u64 + b as u64;
                if a.done.is_empty() && dice.one_in(4) {
                    let mut torn = self.blocks.get(&place).cloned().unwrap_or(vec![0; BLOCK]);
                    torn[..200].copy_from_slice(&new[..200]);
                    self.blocks.insert(place, torn);
                    // The rest of it comes in another step.
                    None
                } else {
                    self.blocks.insert(place, new.to_vec());
                    a.done.insert(b);
                    (left.len() == 1).then(Vec::new)
                }
            }
        };
        if let Some(bytes) = answer {
            let a = self.asked.swap_remove(i);
            if !a.orphan {
                self.answers.insert(a.id, Ok(bytes));
            }
        }
    }
}

type Shared<T> = Arc<Mutex<T>>;

struct SimShelf(usize, Shared<Drive>);

struct Wait(Shared<Drive>, u64);

impl Future for Wait {
    type Output = io::Result<Vec<u8>>;

    fn poll(self: Pin<&mut Self>, _: &mut Context) -> Poll<Self::Output> {
        self.0.lock().unwrap().answers.remove(&self.1).map_or(Poll::Pending, Poll::Ready)
    }
}

impl Shelf for SimShelf {
    fn batch(&mut self, ops: Vec<Op>) -> oxhive_witness::shelf::Work<'_> {
        Box::pin(async move {
            oxhive_witness::shelf::check(&ops, Some(self.0)).expect("it asks only for what it may");
            let mut all = vec![];
            for op in ops {
                let id = {
                    let mut d = self.1.lock().unwrap();
                    d.last += 1;
                    let id = d.last;
                    d.asked.push(Asked { id, node: self.0, op, orphan: false, done: BTreeSet::new() });
                    id
                };
                all.push(Wait(self.1.clone(), id).await?);
            }
            Ok(all)
        })
    }

    fn pending(&mut self) -> bool {
        self.1.lock().unwrap().asked.iter().any(|a| a.node == self.0 && a.orphan && matches!(a.op, Op::Write { .. }))
    }
}

struct SimMemory(Shared<High>);

impl Memory for SimMemory {
    fn save(&mut self, h: &High) -> Saved<'_> {
        *self.0.lock().unwrap() = h.clone();
        Box::pin(async { Ok(()) })
    }
}

#[derive(Debug)]
enum Req {
    Append { vote: Ballot, prev: Option<At>, entries: Vec<Entry>, asked: u64 },
    Install { vote: Ballot, snap: Snap },
    Vote { vote: Ballot, last: Option<At>, only_ask: bool },
    Lead { above: u64 },
    Beat,
}

#[derive(Debug)]
enum Rep {
    Append { vote: Ballot, asked: u64, r: Result<Appended> },
    Vote { vote: Ballot, only_ask: bool, r: Result<Voted> },
    Lead(Result<Option<(Ballot, Log)>>),
    Beat,
}

#[derive(Default)]
struct Line {
    asks: VecDeque<Req>,
    says: Vec<Rep>,
    /// For `compact`.
    state: Option<Snap>,
}

struct NextAsk(Shared<Line>);

impl Future for NextAsk {
    type Output = Req;

    fn poll(self: Pin<&mut Self>, _: &mut Context) -> Poll<Req> {
        self.0.lock().unwrap().asks.pop_front().map_or(Poll::Pending, Poll::Ready)
    }
}

async fn attend(mut t: Third, line: Shared<Line>) {
    let from = line.clone();
    let compact: Compact = Box::new(move || from.lock().unwrap().state.clone());
    loop {
        let said = match NextAsk(line.clone()).await {
            Req::Append { vote, prev, entries, asked } => Rep::Append { vote, asked, r: t.append(vote, prev, entries, &compact).await },
            Req::Install { vote, snap } => Rep::Append { vote, asked: 0, r: t.install(vote, snap).await },
            Req::Vote { vote, last, only_ask } => Rep::Vote { vote, only_ask, r: t.vote(vote, last, only_ask).await },
            Req::Lead { above } => Rep::Lead(t.lead(THIRD, above).await),
            Req::Beat => {
                let _ = t.beat().await;
                let _ = t.remember().await;
                Rep::Beat
            }
        };
        line.lock().unwrap().says.push(said);
    }
}

#[derive(Clone, Debug)]
enum Msg {
    Vote { vote: Ballot, last: Option<At> },
    Given { vote: Ballot, top: Ballot, yes: bool },
    Append { vote: Ballot, log: Log, prev: Option<At>, commit: u64, asked: u64 },
    Accepted { vote: Ballot, top: Ballot, last: Option<At>, asked: u64, fits: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Role {
    #[default]
    Follows,
    Asks,
    Leads,
}

struct Server {
    // On its own drive.
    vote: Ballot,
    log: Log,
    high: Shared<High>,
    // In memory.
    commit: u64,
    role: Role,
    heard: Duration,
    patience: Duration,
    /// Up to where each of the others has it, and how many times it failed to follow from there.
    peer: Option<At>,
    third: Option<At>,
    third_failed: u8,
    peer_whole: bool,
    /// What it is asking to be sure that it still leads, and what was agreed when it began.
    sure: Option<(u64, u64)>,
    asked: u64,
    waiting: bool,
    up: bool,
    paused: bool,
    /// What the third vote said last, for whoever reads a failure.
    said: String,
    line: Shared<Line>,
    task: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
}

struct World {
    dice: Dice,
    drive: Shared<Drive>,
    nodes: Vec<Server>,
    wire: Vec<(usize, Msg)>,
    cut: bool,
    drive_cut: [bool; 2],
    /// What was agreed, for ever.
    agreed: BTreeMap<u64, At>,
    /// Old copies of the drive, with the numbers that each half had.
    copies: Vec<(Blocks, [(u64, u64); 2])>,
    old_copies: bool,
    fault: Option<String>,
    elections: usize,
    taken: usize,
}

fn numbers(blocks: &Blocks) -> [(u64, u64); 2] {
    let seal = Seal::new(&PSK, &NONCE);
    [0, 1].map(|h| {
        let bytes: Vec<u8> = (0..GROUPS * SLOTS).flat_map(|b| blocks.get(&(head_at(h, 0, b) / BLOCK as u64)).cloned().unwrap_or(vec![0; BLOCK])).collect();
        seal.newest(h, &bytes).map_or((0, 0), |h| h.number())
    })
}

impl World {
    fn new(seed: u64, old_copies: bool) -> Self {
        let mut drive = Drive::default();
        for op in first_blocks(&PSK, &NONCE) {
            let Op::Write { at, data } = op else { unreachable!() };
            drive.put(at, &data);
        }
        let node = || Server {
            vote: Ballot::default(), log: Log::default(), high: Default::default(), commit: 0, role: Role::Follows, heard: Duration::ZERO,
            patience: Duration::from_secs(2), peer: None, third: None, third_failed: 0, peer_whole: false, sure: None, asked: 0, waiting: false, up: false, paused: false, said: String::new(),
            line: Default::default(), task: None,
        };
        let mut w = Self {
            dice: Dice(seed), drive: Arc::new(Mutex::new(drive)), nodes: vec![node(), node()], wire: vec![], cut: false, drive_cut: [false; 2],
            agreed: BTreeMap::new(), copies: vec![], old_copies, fault: None, elections: 0, taken: 0,
        };
        w.start(0);
        w.start(1);
        w
    }

    fn now(&self) -> Duration {
        self.drive.lock().unwrap().now
    }

    fn start(&mut self, n: usize) {
        let drive = self.drive.clone();
        // Their clocks are not at the same point.
        let skew = Duration::from_secs(1000 * (n as u64 + 1));
        let clock = Box::new(move || Moment::since_the_beginning(drive.lock().unwrap().now + skew));
        let (s, now) = (&mut self.nodes[n], self.drive.lock().unwrap().now);
        let high = s.high.lock().unwrap().clone();
        let t = Third::new(Box::new(SimShelf(n, self.drive.clone())), Box::new(SimMemory(s.high.clone())), clock, &PSK, &NONCE, n, high);
        s.line = Default::default();
        s.task = Some(Box::pin(attend(t, s.line.clone())));
        (s.role, s.heard, s.sure, s.waiting, s.up, s.paused) = (Role::Follows, now, None, false, true, false);
        s.commit = s.log.base().map_or(0, |b| b.index);
        self.keep_state(n);
    }

    fn crash(&mut self, n: usize) {
        let s = &mut self.nodes[n];
        (s.up, s.paused, s.task) = (false, false, None);
        let mut d = self.drive.lock().unwrap();
        // What it had asked for never gets there, or does later.
        let lost = self.dice.one_in(2);
        d.asked.retain_mut(|a| {
            if a.node == n {
                a.orphan = true;
            }
            a.node != n || !lost && matches!(a.op, Op::Write { .. })
        });
    }

    /// The drive does not answer that node any more, and it gives it up. What it asked for may still be done.
    fn give_up(&mut self, n: usize) {
        let mut d = self.drive.lock().unwrap();
        let ids: Vec<u64> = d.asked.iter_mut().filter(|a| a.node == n && !a.orphan).map(|a| { a.orphan = true; a.id }).collect();
        for id in ids {
            d.answers.insert(id, Err(io::Error::other("it does not answer")));
        }
    }

    fn poll(&mut self, n: usize) {
        let s = &mut self.nodes[n];
        if !s.up || s.paused {
            return;
        }
        if let Some(t) = &mut s.task {
            assert!(t.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
        }
        let says = std::mem::take(&mut s.line.lock().unwrap().says);
        for r in says {
            self.hear_third(n, r);
        }
    }

    fn send(&mut self, from: usize, m: Msg) {
        if !self.cut {
            self.wire.push((1 - from, m));
        }
    }

    fn keep_state(&mut self, n: usize) {
        let s = &self.nodes[n];
        let all = s.log.entries.iter().map(|e| e.at).rfind(|a| a.index <= s.commit).or(s.log.base());
        s.line.lock().unwrap().state = all.map(|last| Snap { last, bytes: b"state".to_vec() });
    }

    // ---- The consensus of a node ----

    fn follow(&mut self, n: usize, vote: Ballot) {
        let s = &mut self.nodes[n];
        if vote > s.vote {
            s.vote = vote;
            s.role = Role::Follows;
            s.sure = None;
        }
    }

    fn stand(&mut self, n: usize) {
        let (now, patience) = (self.now(), Duration::from_millis(1000 + self.dice.next() % 2000));
        let s = &mut self.nodes[n];
        (s.heard, s.patience) = (now, patience);
        let (vote, last) = (Ballot { term: s.vote.term + 1, node: ID[n], committed: false }, s.log.last());
        // Sometimes it only asks first, which changes nothing.
        s.line.lock().unwrap().asks.push_back(Req::Vote { vote, last, only_ask: true });
        if self.dice.one_in(2) {
            let s = &mut self.nodes[n];
            (s.vote, s.role, s.sure) = (vote, Role::Asks, None);
            s.line.lock().unwrap().asks.push_back(Req::Vote { vote, last, only_ask: false });
            self.send(n, Msg::Vote { vote, last });
        }
    }

    fn won(&mut self, n: usize, vote: Ballot) {
        let s = &mut self.nodes[n];
        if s.role != Role::Asks || s.vote != vote {
            return;
        }
        s.vote.committed = true;
        s.role = Role::Leads;
        (s.peer, s.third, s.third_failed, s.peer_whole) = (s.log.last(), s.log.last(), 0, false);
        self.elections += 1;
        self.propose(n);
    }

    fn propose(&mut self, n: usize) {
        let s = &mut self.nodes[n];
        let index = s.log.last().map_or(0, |l| l.index) + 1;
        s.log.entries.push(Entry { at: At { term: s.vote.term, node: s.vote.node, index }, bytes: vec![n as u8; 40] });
        self.replicate(n);
    }

    fn after(log: &Log, at: Option<At>) -> Vec<Entry> {
        log.entries.iter().filter(|e| at.is_none_or(|a| e.at.index > a.index)).cloned().collect()
    }

    fn replicate(&mut self, n: usize) {
        let s = &mut self.nodes[n];
        let (vote, asked, base) = (s.vote, s.asked, s.log.base());
        // What it lacks may not be there one by one any more: then all of it goes, with the state.
        let gone = |at: Option<At>| base.is_some_and(|b| at.is_none_or(|a| a.index < b.index));
        let whole = s.peer_whole || gone(s.peer);
        if gone(s.third) {
            s.third_failed = 2;
        }
        let prev = if whole { base } else { s.peer };
        let log = Log { snap: s.log.snap.clone().filter(|_| whole), entries: Self::after(&s.log, prev) };
        let m = Msg::Append { vote, log, prev, commit: s.commit, asked };
        if s.line.lock().unwrap().asks.len() < 3 {
            let req = match (s.third_failed, s.log.snap.clone()) {
                (0, _) => Req::Append { vote, prev: s.third, entries: Self::after(&s.log, s.third), asked },
                (2.., Some(snap)) => Req::Install { vote, snap },
                _ => Req::Append { vote, prev: base, entries: Self::after(&s.log, base), asked },
            };
            s.line.lock().unwrap().asks.push_back(req);
        }
        self.send(n, m);
    }

    /// Something has got to a majority: itself and another one.
    fn agree(&mut self, n: usize) {
        let s = &self.nodes[n];
        let top = s.peer.max(s.third).filter(|a| (a.term, a.node) == (s.vote.term, s.vote.node));
        let Some(top) = top.filter(|t| t.index > s.commit) else { return };
        self.commit(n, top.index);
    }

    fn commit(&mut self, n: usize, up_to: u64) {
        let s = &mut self.nodes[n];
        let new: Vec<At> = s.log.entries.iter().map(|e| e.at).filter(|a| a.index > s.commit && a.index <= up_to).collect();
        s.commit = s.commit.max(up_to.min(s.log.last().map_or(0, |l| l.index)));
        for a in new {
            let there = *self.agreed.entry(a.index).or_insert(a);
            if there != a {
                self.fault.get_or_insert(format!("entry {} was agreed as {there:?} and then as {a:?}", a.index));
            }
        }
        self.keep_state(n);
    }

    fn answered(&mut self, n: usize, asked: u64) {
        let s = &mut self.nodes[n];
        if let Some((_, before)) = s.sure.filter(|(q, _)| asked >= *q) {
            s.sure = None;
            // A leader may count what it has only once something of its own was agreed.
            let own = s.log.entries.iter().any(|e| e.at.index <= s.commit && (e.at.term, e.at.node) == (s.vote.term, s.vote.node));
            if own && s.commit < before {
                self.fault.get_or_insert(format!("node {n} was sure to lead, and did not know of entry {before}, agreed before it asked"));
            }
        }
    }

    fn adopt(&mut self, n: usize, log: Log) {
        let s = &mut self.nodes[n];
        if let Some(snap) = log.snap.filter(|x| x.last.index > s.commit && !s.log.has(Some(x.last))) {
            s.commit = snap.last.index;
            s.log = Log { snap: Some(snap), entries: vec![] };
        }
        for e in log.entries {
            if s.log.has(Some(e.at)) {
                continue;
            }
            s.log.entries.retain(|x| x.at.index < e.at.index);
            s.log.entries.push(e);
        }
        self.keep_state(n);
    }

    fn hear(&mut self, n: usize, m: Msg) {
        if !self.nodes[n].up || self.nodes[n].paused {
            return;
        }
        let now = self.now();
        match m {
            Msg::Vote { vote, last } => {
                let s = &self.nodes[n];
                let yes = vote > s.vote && last >= s.log.last();
                if yes {
                    self.follow(n, vote);
                }
                let top = self.nodes[n].vote;
                self.send(n, Msg::Given { vote, top, yes });
            }
            Msg::Given { vote, top, yes } => {
                if yes { self.won(n, vote) } else { self.follow(n, Ballot { committed: false, ..top }) }
            }
            Msg::Append { vote, log, prev, commit, asked } => {
                let last = log.last().or(prev);
                let mut fits = false;
                if vote >= self.nodes[n].vote {
                    self.follow(n, vote);
                    self.nodes[n].heard = now;
                    fits = log.snap.is_some() || self.nodes[n].log.has(prev);
                    if fits {
                        self.adopt(n, log);
                        self.commit(n, commit.min(last.map_or(0, |l| l.index)));
                    }
                }
                let top = self.nodes[n].vote;
                self.send(n, Msg::Accepted { vote, top, last, asked, fits });
            }
            Msg::Accepted { vote, top, last, asked, fits } => {
                self.follow(n, top);
                let s = &mut self.nodes[n];
                if s.role == Role::Leads && s.vote == vote {
                    if fits {
                        s.peer = s.peer.max(last);
                        s.peer_whole = false;
                        self.answered(n, asked);
                        self.agree(n);
                    } else {
                        s.peer_whole = true;
                    }
                }
            }
        }
    }

    fn hear_third(&mut self, n: usize, r: Rep) {
        if !matches!(r, Rep::Beat) {
            self.nodes[n].said = format!("{r:?}").chars().take(400).collect();
        }
        match r {
            Rep::Append { vote, asked, r: Ok(r) } => {
                let s = &mut self.nodes[n];
                if s.role != Role::Leads || s.vote != vote {
                    return;
                }
                match r {
                    Appended::Done(last) => {
                        (s.third, s.third_failed) = (last, 0);
                        self.answered(n, asked);
                        self.agree(n);
                    }
                    Appended::Conflict(_) => s.third_failed = s.third_failed.saturating_add(1),
                    Appended::Higher(v) => self.follow(n, Ballot { committed: false, ..v }),
                }
            }
            Rep::Vote { vote, only_ask: false, r: Ok(r) } if r.granted => self.won(n, vote),
            Rep::Vote { r: Ok(r), .. } if r.behind && !self.nodes[n].waiting => {
                let s = &mut self.nodes[n];
                s.waiting = true;
                s.line.lock().unwrap().asks.push_back(Req::Lead { above: s.vote.term });
            }
            Rep::Vote { r: Ok(r), .. } if !r.granted => self.follow(n, Ballot { committed: false, ..r.vote }),
            Rep::Lead(r) => {
                self.nodes[n].waiting = false;
                let Ok(Some((vote, log))) = r else { return };
                let s = &mut self.nodes[n];
                // As if another one asked for its vote.
                if vote > s.vote && log.last() >= s.log.last() {
                    self.follow(n, Ballot { committed: true, ..vote });
                    self.adopt(n, log);
                    self.taken += 1;
                }
            }
            _ => {}
        }
    }

    // ---- What happens ----

    fn step(&mut self, faults: bool) {
        self.drive.lock().unwrap().now += Duration::from_millis(self.dice.next() % 20);
        match self.dice.under(12) {
            0..5 => {
                let mut d = self.drive.lock().unwrap();
                let ready: Vec<usize> = (0..d.asked.len()).filter(|i| d.asked[*i].orphan && self.dice.one_in(6) || !self.drive_cut[d.asked[*i].node] && !d.asked[*i].orphan).collect();
                if !ready.is_empty() {
                    let i = ready[self.dice.under(ready.len())];
                    d.step(i, &mut self.dice);
                }
            }
            5..8 if !self.wire.is_empty() => {
                let i = self.dice.under(self.wire.len());
                let (to, m) = self.wire.swap_remove(i);
                if self.dice.one_in(30) {
                    self.wire.push((to, m.clone()));
                }
                if !faults || !self.dice.one_in(15) {
                    self.hear(to, m);
                }
            }
            8..11 => {
                let n = self.dice.under(2);
                self.tick(n);
            }
            11 if faults && self.dice.one_in(6) => self.trouble(),
            _ => {}
        }
        self.poll(0);
        self.poll(1);
    }

    fn tick(&mut self, n: usize) {
        let now = self.now();
        let s = &mut self.nodes[n];
        if !s.up || s.paused {
            return;
        }
        if s.line.lock().unwrap().asks.is_empty() {
            s.line.lock().unwrap().asks.push_back(Req::Beat);
        }
        if s.role != Role::Leads {
            if now > s.heard + s.patience {
                self.stand(n);
            }
            return;
        }
        if s.sure.is_none() && self.dice.one_in(3) {
            s.asked += 1;
            s.sure = Some((s.asked, self.agreed.keys().next_back().copied().unwrap_or(0)));
        }
        if self.dice.one_in(3) {
            self.propose(n);
        } else {
            self.replicate(n);
        }
        // What was agreed long ago is not kept one by one.
        let s = &mut self.nodes[n];
        if self.dice.one_in(20) && s.commit > 0 {
            let i = s.log.entries.iter().rposition(|e| e.at.index <= s.commit);
            if let Some(i) = i {
                let last = s.log.entries[i].at;
                s.log.entries.drain(..=i);
                s.log.snap = Some(Snap { last, bytes: b"state".to_vec() });
            }
        }
    }

    fn trouble(&mut self) {
        let n = self.dice.under(2);
        match self.dice.under(10) {
            0 => {
                self.cut = !self.cut;
                if self.cut && self.dice.one_in(2) {
                    self.wire.clear();
                }
            }
            1 => self.drive_cut[n] = !self.drive_cut[n],
            2 => self.drive_cut = [self.dice.one_in(2); 2],
            3 | 4 if self.nodes[n].up => self.crash(n),
            3 | 4 => self.start(n),
            5 | 6 if self.nodes[n].up => self.nodes[n].paused = !self.nodes[n].paused,
            7 => self.give_up(n),
            8 if self.old_copies => {
                let d = self.drive.lock().unwrap();
                let c = (d.blocks.clone(), numbers(&d.blocks));
                self.copies.push(c);
            }
            9 if self.old_copies => {
                // Older than what each node wrote down that it had seen: that is what is promised to be noticed.
                let high = [0, 1].map(|n| self.nodes[n].high.lock().unwrap().clone());
                let older = |c: &[(u64, u64); 2]| (0..2).all(|n| c[n] < high[n].mine && c[1 - n] < high[n].theirs);
                if let Some(i) = self.copies.iter().position(|(_, c)| older(c)) {
                    let mut d = self.drive.lock().unwrap();
                    d.blocks = self.copies.swap_remove(i).0;
                    d.asked.retain(|a| matches!(a.op, Op::Read { .. }) || !a.orphan);
                }
            }
            _ => {}
        }
    }

    /// Everything works again, or one of the nodes does not come back and all the rest does.
    fn mend(&mut self, dead: Option<usize>) {
        (self.cut, self.drive_cut) = (dead.is_some(), [false; 2]);
        for n in 0..2 {
            self.nodes[n].paused = false;
            if dead == Some(n) {
                if self.nodes[n].up {
                    self.crash(n);
                }
            } else if !self.nodes[n].up {
                self.start(n);
            }
        }
    }
}

#[derive(Default, Debug)]
struct Seen {
    agreed: usize,
    elections: usize,
    taken: usize,
}

fn story(seed: u64, old_copies: bool) -> std::result::Result<Seen, String> {
    let mut w = World::new(seed, old_copies);
    let fine = |w: &mut World, steps: usize, faults: bool| {
        for _ in 0..steps {
            w.step(faults);
            if let Some(f) = w.fault.take() {
                return Err(format!("seed {seed}: {f}"));
            }
        }
        Ok(())
    };
    for round in 0..3 {
        fine(&mut w, 6000, true)?;
        if old_copies {
            continue;
        }
        let dead = match w.dice.under(3) {
            2 => None,
            n => Some(n),
        };
        w.mend(dead);
        let before = w.agreed.len();
        fine(&mut w, 15_000, false)?;
        if w.agreed.len() < before + 3 {
            return Err(format!("seed {seed}: stuck in round {round}, without node {dead:?}. {:?}", w.nodes.iter().map(|s| (s.role, s.vote, s.log.last(), s.high.lock().unwrap().clone(), s.waiting, &s.said)).collect::<Vec<_>>()));
        }
    }
    Ok(Seen { agreed: w.agreed.len(), elections: w.elections, taken: w.taken })
}

fn seeds(least: u64) -> std::ops::Range<u64> {
    let n = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok());
    if let Some(s) = n("OXHIVE_THIRD_SEED") {
        return s..s + 1;
    }
    let from = n("OXHIVE_THIRD_FROM").unwrap_or(0);
    from..from + n("OXHIVE_THIRD_SEEDS").unwrap_or(least)
}

fn many(least: u64, old_copies: bool, weak: Option<Weak>) -> std::result::Result<Seen, String> {
    let all = seeds(least);
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get() as u64);
    let work: Vec<_> = (0..threads)
        .map(|t| {
            let all = all.clone();
            std::thread::spawn(move || {
                WEAK.set(weak);
                let mut seen = Seen::default();
                for seed in all.filter(|s| s % threads == t) {
                    let s = story(seed, old_copies)?;
                    seen = Seen { agreed: seen.agreed + s.agreed, elections: seen.elections + s.elections, taken: seen.taken + s.taken };
                }
                Ok(seen)
            })
        })
        .collect();
    work.into_iter().map(|w| w.join().map_err(|_| "it panicked".to_string())?).try_fold(Seen::default(), |a, s| {
        s.map(|s: Seen| Seen { agreed: a.agreed + s.agreed, elections: a.elections + s.elections, taken: a.taken + s.taken })
    })
}

#[test]
fn nothing_agreed_is_lost_and_whoever_is_left_goes_on() {
    let seen = many(60, false, None).unwrap_or_else(|e| panic!("{e}"));
    println!("{seen:?}");
    assert!(seen.taken > 0 || seeds(60).count() < 60, "nobody ever had to take over the log of the third vote: {seen:?}");
}

#[test]
fn a_drive_that_gives_back_an_old_copy_is_noticed() {
    println!("{:?}", many(400, true, None).unwrap_or_else(|e| panic!("{e}")));
}

/// Those of the rules that chance finds soon. The other three have a story of their own, below: the seldom one took 1660 of these.
macro_rules! needed {
    ($name:ident, $rule:ident, $old:expr) => {
        #[test]
        fn $name() {
            let found = many(600, $old, Some(Weak::$rule)).expect_err("without this rule nothing happened, so nobody would notice that it is missing");
            println!("{found}");
            assert!(found.contains("agreed") && !found.contains("stuck"), "it was found by something else: {found}");
        }
    };
}

needed!(one_that_lacks_something_gets_no_vote, VotesForOneBehind, false);
needed!(an_old_copy_is_not_believed, TakesOldOnes, true);

/// These two are found by the third vote not working any more, which is where they lead when what is there is checked.
#[test]
fn a_late_write_and_a_header_too_soon_are_found() {
    for rule in [Weak::SameTurn, Weak::HeadFirst] {
        println!("{}", many(3000, false, Some(rule)).expect_err("without this rule nothing happened"));
    }
}

/// A log that does not fit is written again as a state.
#[test]
fn a_full_area_becomes_a_state() {
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("votes");
    oxhive_witness::shelf::create(&path, &first_blocks(&PSK, &NONCE), false).unwrap();
    struct Here(oxhive_witness::shelf::Disk);
    impl Shelf for Here {
        fn batch(&mut self, ops: Vec<Op>) -> oxhive_witness::shelf::Work<'_> {
            let r = self.0.run(&ops);
            Box::pin(async move { r })
        }
    }
    let open = |half| {
        let disk = oxhive_witness::shelf::Disk::open(&path, false).unwrap();
        Third::new(Box::new(Here(disk)), Box::new(SimMemory(Default::default())), Box::new(crate::clock::now), &PSK, &NONCE, half, High::default())
    };
    runtime.block_on(async {
        let (mut a, vote) = (open(0), Ballot { term: 1, node: 1, committed: true });
        let at = |index| At { term: 1, node: 1, index };
        let agreed = Arc::new(Mutex::new(0u64));
        let state = agreed.clone();
        let compact: Compact = Box::new(move || Some(*state.lock().unwrap()).filter(|i| *i > 0).map(|i| Snap { last: At { term: 1, node: 1, index: i }, bytes: vec![b's'; 50] }));
        for i in 1..=40u64 {
            let e = Entry { at: at(i), bytes: vec![i as u8; 600_000] };
            assert_eq!(a.append(vote, (i > 1).then(|| at(i - 1)), vec![e], &compact).await, Ok(Appended::Done(Some(at(i)))));
            *agreed.lock().unwrap() = i;
        }
        // The other one is behind, and takes all of it.
        let mut b = open(1);
        let ask = Ballot { term: 2, node: 3, committed: false };
        assert!(!b.vote(ask, Some(at(5)), false).await.unwrap().granted, "the leader is there");
        std::thread::sleep(ALIVE);
        let r = b.vote(ask, Some(at(5)), false).await.unwrap();
        assert!(!r.granted && r.behind);
        let (won, log) = b.lead(2, 1).await.unwrap().unwrap();
        assert!(won.node == 2 && won.term == 2 && log.last() == Some(at(40)) && log.snap.is_some());
        assert_eq!(log.entries.last().unwrap().bytes, vec![40; 600_000]);
        assert_eq!(a.append(vote, Some(at(40)), vec![], &compact).await, Ok(Appended::Higher(won)));
        assert!(b.vote(Ballot { term: 3, node: 3, committed: false }, Some(at(40)), false).await.unwrap().granted);
    });
}

/// A real file, and both nodes do one thing each time: what chance seldom does.
struct InStep(Arc<oxhive_witness::shelf::Disk>);

impl Shelf for InStep {
    fn batch(&mut self, ops: Vec<Op>) -> oxhive_witness::shelf::Work<'_> {
        Box::pin(async move {
            let mut out = vec![];
            for op in ops {
                out.append(&mut self.0.run(&[op])?);
                tokio::task::yield_now().await;
            }
            Ok(out)
        })
    }
}

fn in_step<T>(weak: Option<Weak>, story: impl AsyncFnOnce(Third, Third) -> T) -> T {
    WEAK.set(weak);
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("votes");
    oxhive_witness::shelf::create(&path, &first_blocks(&PSK, &NONCE), false).unwrap();
    let disk = Arc::new(oxhive_witness::shelf::Disk::open(&path, false).unwrap());
    let [a, b] = [0, 1].map(|half| Third::new(Box::new(InStep(disk.clone())), Box::new(SimMemory(Default::default())), Box::new(crate::clock::now), &PSK, &NONCE, half, High::default()));
    let out = tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(story(a, b));
    WEAK.set(None);
    out
}

/// Both ask for the vote at once. If each looked first and wrote then, neither would know of the other one.
#[test]
fn two_that_ask_in_step() {
    let both = |weak| in_step(weak, async |mut a, mut b| {
        let vote = |node| Ballot { term: 1, node, committed: false };
        let (a, b) = tokio::join!(a.vote(vote(1), None, false), b.vote(vote(3), None, false));
        (a.unwrap().granted, b.unwrap().granted)
    });
    assert_eq!(both(None), (false, true));
    assert_eq!(both(Some(Weak::ReadsFirst)), (true, true), "without this rule nothing happened");
}

/// Both nodes take over what the third vote has, at once: it would be one leader in two places.
#[test]
fn two_that_take_over_in_step() {
    let both = |weak| in_step(weak, async |mut a, mut b| {
        let (a, b) = tokio::join!(a.lead(THIRD, 1), b.lead(THIRD, 1));
        (a.unwrap().map(|x| x.0), b.unwrap().map(|x| x.0))
    });
    assert_eq!(both(None), (None, None));
    let (a, b) = both(Some(Weak::TwoTakeOver));
    assert!(a.is_some() && a == b, "without this rule nothing happened: {a:?} {b:?}");
}

/// The other one was chosen since the last time that the leader wrote. What it writes now was not agreed.
#[test]
fn a_leader_that_was_away_writes_again() {
    let away = |weak| in_step(weak, async |mut a, mut b| {
        let (old, new) = (Ballot { term: 1, node: 1, committed: true }, Ballot { term: 2, node: 3, committed: false });
        let entry = |index| Entry { at: At { term: 1, node: 1, index }, bytes: vec![1; 40] };
        let none: Compact = Box::new(|| None);
        assert_eq!(a.append(old, None, vec![entry(1)], &none).await, Ok(Appended::Done(Some(entry(1).at))));
        // It has to see that nothing changes for a while.
        b.vote(new, Some(entry(1).at), true).await.unwrap();
        std::thread::sleep(ALIVE);
        assert!(b.vote(new, Some(entry(1).at), false).await.unwrap().granted);
        a.append(old, Some(entry(1).at), vec![entry(2)], &none).await
    });
    assert_eq!(away(None), Ok(Appended::Higher(Ballot { term: 2, node: 3, committed: false })));
    assert!(matches!(away(Some(Weak::LeaderDoesNotLook)), Ok(Appended::Done(_))));
}
