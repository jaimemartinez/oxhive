//! The third vote of a cluster of two nodes, which has no computer of its own: it is a voter of the consensus like the
//! others, and what it promised and accepted is in a file that both nodes reach, in a shared drive or in a witness.
//!
//! The file has a half for each node, and each one writes only in its own. The third vote has promised the greatest of
//! the two halves, and its log is the one that goes further. Whoever wants something of it writes first, waits until
//! that is on the drive, and only then reads the other half: of two that ask at once, at least one sees the other. That
//! is Disk Paxos (Gafni and Lamport), and it leans neither on locks nor on clocks: a node that was stopped for an hour
//! in the middle writes late in its own half, and what it reads after that tells it that it lost.
//!
//! Clocks are only used to leave a leader that is alive in peace. The drive may tear what is written, be late with it,
//! or not answer. That it gives back something older than what it had confirmed is noticed as far as it can be, and then
//! the vote is not used any more.

mod seal;
#[cfg(test)]
mod sim;
pub mod apart;
pub mod choose;
pub mod place;
pub mod voter;

use crate::clock::Moment;
use oxhive_witness::shelf::{AREA, BLOCK, GROUPS, HEADS, Op, SLOTS, Shelf, area_at, head_at};
use seal::{Bytes, Seal};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::pin::Pin;
use std::time::Duration;

/// How often a node leaves a sign in its half when it has nothing else to write.
pub const BEAT: Duration = Duration::from_secs(1);
/// A leader that left a sign this recently is not replaced through the third vote. Only so that two nodes that do not hear
/// each other do not take it from one another for ever.
pub const ALIVE: Duration = Duration::from_secs(3);
/// What is sent at once, before it is encrypted.
const PIECE: usize = 1 << 20;

/// In the order in which one is worth more than another, which is that of the consensus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Ballot {
    pub term: u64,
    pub node: u64,
    /// A majority gave it: it leads.
    pub committed: bool,
}

/// An entry of the log, in the same order as there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct At {
    pub term: u64,
    pub node: u64,
    pub index: u64,
}

/// What an entry or a snapshot says is not looked at here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub at: At,
    pub bytes: Vec<u8>,
}

/// The state up to an entry, instead of all of them until there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snap {
    pub last: At,
    pub bytes: Vec<u8>,
}

/// The log of the third vote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Log {
    pub snap: Option<Snap>,
    pub entries: Vec<Entry>,
}

impl Log {
    fn last(&self) -> Option<At> {
        self.entries.last().map(|e| e.at).or(self.snap.as_ref().map(|s| s.last))
    }

    fn base(&self) -> Option<At> {
        self.snap.as_ref().map(|s| s.last)
    }

    /// Whether it goes through that entry. What a snapshot covers was agreed, so it is the same for everybody.
    fn has(&self, at: Option<At>) -> bool {
        at.is_none_or(|p| self.base().is_some_and(|b| p.index < b.index || p == b) || self.entries.iter().any(|e| e.at == p))
    }
}

/// What a node says in its half. Everything else there hangs from it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Head {
    /// Which process of that node wrote it, and its number: the greatest one counts.
    turn: u64,
    seq: u64,
    vote: Ballot,
    last: Option<At>,
    /// Which area has the log, since which number, up to where, and what all its pieces give together.
    area: u64,
    born: u64,
    end: u64,
    chain: String,
    /// It saw the drive go back.
    spoilt: bool,
}

impl Head {
    fn number(&self) -> (u64, u64) {
        (self.turn, self.seq)
    }

    fn group(&self) -> u64 {
        self.turn % GROUPS
    }
}

/// What a node remembers in its own drive about a third vote.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct High {
    /// Turns that were begun, whether something was written in them or not.
    pub turn: u64,
    /// The last one of them when nothing that was given up could still be written.
    #[serde(default)]
    pub ended: u64,
    /// The last thing that is known to be in each half.
    pub mine: (u64, u64),
    pub theirs: (u64, u64),
    /// Why it is not used any more.
    pub spoilt: Option<String>,
}

pub type Saved<'a> = Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + 'a>>;

/// Where that is kept. It is on the drive when this ends.
pub trait Memory: Send {
    fn save(&mut self, h: &High) -> Saved<'_>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Nothing is known of what was asked. It may work later.
    Unreachable(String),
    /// It is not used any more, here nor on the other node.
    Spoilt(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Unreachable(e) | Self::Spoilt(e) => f.write_str(e),
        }
    }
}

type Result<T> = std::result::Result<T, Trouble>;

fn unreachable(e: impl fmt::Display) -> Trouble {
    Trouble::Unreachable(e.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appended {
    /// Up to there, which may be less than what was sent.
    Done(Option<At>),
    Conflict(At),
    Higher(Ballot),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Voted {
    pub granted: bool,
    pub vote: Ballot,
    pub last: Option<At>,
    /// The only thing against it is that the third vote knows of something later: see `lead`.
    pub behind: bool,
}

struct Mine {
    head: Head,
    log: Log,
}

/// The state of this node up to an entry, from which it leads.
pub type Compact = Box<dyn Fn() -> Option<Snap> + Send + Sync>;

/// The end of the third vote that a node has. It does one thing at a time.
pub struct Third {
    shelf: Box<dyn Shelf>,
    memory: Box<dyn Memory>,
    clock: Box<dyn Fn() -> Moment + Send>,
    seal: Seal,
    half: usize,
    high: High,
    saved: High,
    mine: Option<Mine>,
    theirs: Head,
    /// When something new of the other node was seen, and when this one wrote.
    moved: Moment,
    wrote: Moment,
}

/// What a new file begins with: that nobody promised anything.
pub fn first_blocks(psk: &[u8; 32], nonce: &[u8; 32]) -> Vec<Op> {
    let seal = Seal::new(psk, nonce);
    (0..2).map(|half| Op::Write { at: head_at(half, 0, 0), data: seal.head(half, 0, 0, &Head::default()) }).collect()
}

fn heads(half: usize) -> Op {
    Op::Read { at: head_at(half, 0, 0), len: HEADS as u32 }
}

/// The mistakes that the simulator has to find, put back one by one.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weak {
    /// The other half is read before writing in its own.
    ReadsFirst,
    /// A leader does not look at the other half when it writes entries.
    LeaderDoesNotLook,
    /// A candidate that lacks something that was agreed gets the vote.
    VotesForOneBehind,
    /// A process that begins goes on where the one before it wrote.
    SameTurn,
    /// The header is written before what it tells of.
    HeadFirst,
    /// Something older than before is taken as good.
    TakesOldOnes,
    /// The log is taken over without looking whether another one did it too.
    TwoTakeOver,
}

#[cfg(test)]
thread_local!(pub static WEAK: std::cell::Cell<Option<Weak>> = const { std::cell::Cell::new(None) });

macro_rules! weak {
    ($rule:ident) => {{
        #[cfg(test)]
        let weak = WEAK.get() == Some(Weak::$rule);
        #[cfg(not(test))]
        let weak = false;
        weak
    }};
}

const OLDER: &str = "the drive or the witness gave back something older than what it had confirmed";
const TWICE: &str = "somebody else writes the vote of this node: there may be another computer with a copy of its system";

impl Third {
    /// `half`: 0 for the node with the lower number.
    pub fn new(shelf: Box<dyn Shelf>, memory: Box<dyn Memory>, clock: Box<dyn Fn() -> Moment + Send>, psk: &[u8; 32], nonce: &[u8; 32], half: usize, high: High) -> Self {
        let now = clock();
        Self { shelf, memory, clock, seal: Seal::new(psk, nonce), half, saved: high.clone(), high, mine: None, theirs: Head::default(), moved: now, wrote: now }
    }

    pub fn spoilt(&self) -> Option<&str> {
        self.high.spoilt.as_deref()
    }

    /// Whether the other node wrote there lately, whoever it was that it heard.
    pub fn sees_other(&self) -> bool {
        self.mine.is_some() && self.moved.until((self.clock)()) < ALIVE
    }

    async fn save(&mut self) -> Result<()> {
        if self.high != self.saved {
            self.memory.save(&self.high).await.map_err(|e| unreachable(format!("what it promised cannot be written down on this node: {e}")))?;
            self.saved = self.high.clone();
        }
        Ok(())
    }

    /// So that a drive that goes back is noticed after a restart too. Nothing hangs from it being the very last.
    pub async fn remember(&mut self) -> Result<()> {
        self.save().await
    }

    async fn spoil<T>(&mut self, why: &str) -> Result<T> {
        if self.high.spoilt.is_none() {
            self.high.spoilt = Some(why.into());
            // The other node is told, if it still can be.
            if let Some(mut m) = self.mine.take() {
                m.head.spoilt = true;
                m.head.seq += 1;
                let _ = self.shelf.batch(vec![self.head_op(&m.head)]).await;
            }
        }
        self.mine = None;
        self.save().await?;
        Err(Trouble::Spoilt(self.high.spoilt.clone().unwrap_or_default()))
    }

    fn head_op(&self, h: &Head) -> Op {
        let slot = h.seq % SLOTS;
        Op::Write { at: head_at(self.half, h.group(), slot), data: self.seal.head(self.half, h.group(), slot, h) }
    }

    async fn batch(&mut self, ops: Vec<Op>) -> Result<Vec<Vec<u8>>> {
        let n = ops.len();
        let r = self.shelf.batch(ops).await.and_then(|r| if r.len() == n { Ok(r) } else { Err(std::io::Error::other("it did not answer everything")) });
        if r.is_err() {
            // What was being written may be there, or arrive later: from here on it is another turn.
            self.mine = None;
        }
        r.map_err(unreachable)
    }

    /// Takes what was read of the other half.
    async fn learn(&mut self, bytes: &[u8]) -> Result<()> {
        let h = self.seal.newest(1 - self.half, bytes).map_err(unreachable)?;
        if h.spoilt {
            return self.spoil("the other node saw that the drive or the witness gave back something older than what it had confirmed").await;
        }
        if h.number() < self.high.theirs && !weak!(TakesOldOnes) {
            return self.spoil(OLDER).await;
        }
        if h.number() != self.theirs.number() {
            self.moved = (self.clock)();
        }
        self.high.theirs = h.number();
        self.theirs = h;
        Ok(())
    }

    /// The log of one half, or nothing if it is being changed right now.
    async fn read_log(&mut self, half: usize, h: &Head) -> Result<Option<Log>> {
        if h.end == 0 {
            return Ok(Some(Log::default()));
        }
        let r = self.batch(vec![Op::Read { at: area_at(half, h.group(), h.area), len: h.end.min(AREA) as u32 }]).await?;
        Ok(self.seal.log(half, h, &r[0]))
    }

    /// Begins a turn, if there is none.
    async fn ready(&mut self) -> Result<()> {
        if let Some(e) = &self.high.spoilt {
            return Err(Trouble::Spoilt(e.clone()));
        }
        if self.mine.is_some() {
            return Ok(());
        }
        let pending = self.shelf.pending();
        let r = self.batch(vec![heads(self.half), heads(1 - self.half)]).await?;
        let before = self.seal.newest(self.half, &r[0]).map_err(unreachable)?;
        if before.spoilt {
            return self.spoil(OLDER).await;
        }
        if before.number() < self.high.mine && !weak!(TakesOldOnes) {
            return self.spoil(OLDER).await;
        }
        if before.turn > self.high.turn && self.high.turn > 0 {
            return self.spoil(TWICE).await;
        }
        self.learn(&r[1]).await?;
        let Some(log) = self.read_log(self.half, &before).await? else {
            return Err(unreachable("what this node wrote there is damaged"));
        };
        if !pending {
            self.high.ended = self.high.turn.max(before.turn);
        }
        if !weak!(SameTurn) {
            let mut turn = self.high.turn.max(before.turn) + 1;
            // Never over what counts now.
            if turn % GROUPS == before.group() {
                turn += 1;
            }
            // Nor in a place where something of an earlier turn may still arrive, and spoil it.
            if turn > self.high.ended + GROUPS {
                return Err(unreachable("what this node tried to write there before has not ended"));
            }
            self.high.turn = turn;
        }
        self.save().await?;
        let head = Head { turn: self.high.turn.max(before.turn), seq: before.seq, area: 1, ..before };
        self.moved = (self.clock)();
        let ops = self.renewed(&head, &log)?;
        self.put(ops, log).await
    }

    /// The whole log in the other area, and the header that tells of it.
    fn renewed(&self, before: &Head, log: &Log) -> Result<(Vec<Op>, Head)> {
        let mut h = Head { seq: before.seq + 1, area: 1 - before.area, born: before.seq + 1, end: 0, chain: String::new(), last: log.last(), ..before.clone() };
        let mut data = vec![];
        if let Some(s) = &log.snap {
            data.extend(self.seal.piece(self.half, &mut h, &Bytes::snap(s)));
        }
        if !log.entries.is_empty() {
            data.extend(self.seal.piece(self.half, &mut h, &Bytes::entries(&log.entries)));
        }
        if h.end > AREA {
            return Err(unreachable("the state of the cluster does not fit in the third vote"));
        }
        let at = area_at(self.half, h.group(), h.area);
        let ops = if data.is_empty() { vec![] } else { vec![Op::Write { at, data }] };
        Ok((ops, h))
    }

    /// Writes, and looks at both halves after that.
    async fn put(&mut self, (mut ops, head): (Vec<Op>, Head), log: Log) -> Result<()> {
        ops.push(self.head_op(&head));
        if weak!(HeadFirst) {
            ops.reverse();
        }
        let first = weak!(ReadsFirst);
        let looks = [heads(self.half), heads(1 - self.half)];
        if first {
            ops.splice(0..0, looks);
        } else {
            ops.extend(looks);
        }
        self.mine = None;
        let r = self.batch(ops).await?;
        let [mine, theirs] = if first { [0, 1] } else { [r.len() - 2, r.len() - 1] };
        let number = head.number();
        self.wrote = (self.clock)();
        self.mine = Some(Mine { head, log });
        if !first {
            self.is_ours(&r[mine], number).await?;
        }
        self.high.mine = number;
        self.learn(&r[theirs]).await
    }

    /// Whether the last thing in its half is the last thing that it wrote.
    async fn is_ours(&mut self, bytes: &[u8], number: (u64, u64)) -> Result<()> {
        let there = self.seal.newest(self.half, bytes).map_err(unreachable)?.number();
        if there > number && !weak!(SameTurn) {
            return self.spoil(TWICE).await;
        }
        if there < number && !weak!(TakesOldOnes) && !weak!(SameTurn) {
            return self.spoil(OLDER).await;
        }
        Ok(())
    }

    /// Without writing, unless it is time to leave a sign.
    async fn look(&mut self) -> Result<()> {
        self.ready().await?;
        let m = self.mine.as_ref().expect("it is ready");
        if self.wrote.until((self.clock)()) >= BEAT {
            let head = Head { seq: m.head.seq + 1, ..m.head.clone() };
            let log = self.mine.take().expect("it is ready").log;
            return self.put((vec![], head), log).await;
        }
        let number = m.head.number();
        let r = self.batch(vec![heads(self.half), heads(1 - self.half)]).await?;
        self.is_ours(&r[0], number).await?;
        self.learn(&r[1]).await
    }

    /// Leaves its sign and sees that of the other. A node does it all the time, also while it has another leader.
    pub async fn beat(&mut self) -> Result<()> {
        self.look().await
    }

    fn head(&self) -> &Head {
        &self.mine.as_ref().expect("it is ready").head
    }

    /// Entries of the leader, which is this node. `compact` is asked for when there is no room.
    pub async fn append(&mut self, vote: Ballot, prev: Option<At>, mut entries: Vec<Entry>, compact: &Compact) -> Result<Appended> {
        self.ready().await?;
        let higher = |t: &Self| Some(t.head().vote.max(t.theirs.vote)).filter(|v| *v > vote);
        if let Some(v) = higher(self) {
            return Ok(Appended::Higher(v));
        }
        let mut size = 0;
        let fit = entries.iter().take_while(|e| { size += e.bytes.len() + 32; size <= PIECE }).count();
        entries.truncate(fit.max(1));
        // A hole would be taken for something that was agreed.
        let follows = |a: At, b: At| b.index == a.index + 1;
        if !entries.windows(2).all(|w| follows(w[0].at, w[1].at)) || prev.zip(entries.first()).is_some_and(|(p, e)| !follows(p, e.at)) {
            return Err(unreachable("entries with a hole between them"));
        }
        let mut m = self.mine.take().expect("it is ready");
        let fits = m.log.has(prev);
        let last = entries.last().map(|e| e.at).or(prev);
        // What it has already is not written again.
        entries.retain(|e| !m.log.has(Some(e.at)));
        if !fits {
            entries.clear();
        }
        let new_vote = m.head.vote != vote;
        m.head.vote = vote;
        if entries.is_empty() {
            let head = m.head.clone();
            self.mine = Some(m);
            if new_vote {
                let log = self.mine.take().expect("just put").log;
                self.put((vec![], Head { seq: head.seq + 1, ..head }), log).await?;
            } else {
                self.look().await?;
            }
        } else {
            let from = entries[0].at.index;
            let kept = m.log.entries.iter().take_while(|e| e.at.index < from).count();
            let goes_on = kept == m.log.entries.len();
            let mut head = Head { seq: m.head.seq + 1, last, ..m.head.clone() };
            let data = self.seal.piece(self.half, &mut head, &Bytes::entries(&entries));
            m.log.entries.truncate(kept);
            m.log.entries.extend(entries);
            let ops = if goes_on && head.end <= AREA {
                let at = area_at(self.half, head.group(), head.area) + m.head.end;
                (vec![Op::Write { at, data }], head)
            } else {
                if let Some(s) = compact().filter(|s| m.log.base().is_none_or(|b| b < s.last)) {
                    m.log.entries.retain(|e| e.at.index > s.last.index);
                    m.log.snap = Some(s);
                }
                self.renewed(&m.head, &m.log)?
            };
            self.put(ops, m.log).await?;
        }
        if let Some(v) = higher(self).filter(|_| !weak!(LeaderDoesNotLook)) {
            return Ok(Appended::Higher(v));
        }
        Ok(match prev {
            Some(p) if !fits => Appended::Conflict(p),
            _ => Appended::Done(last),
        })
    }

    /// The state of the leader, which is this node, instead of the entries that it does not have any more.
    pub async fn install(&mut self, vote: Ballot, snap: Snap) -> Result<Appended> {
        self.ready().await?;
        let higher = |t: &Self| Some(t.head().vote.max(t.theirs.vote)).filter(|v| *v > vote);
        if let Some(v) = higher(self) {
            return Ok(Appended::Higher(v));
        }
        let last = Some(snap.last);
        let mut m = self.mine.take().expect("it is ready");
        m.head.vote = vote;
        if !m.log.has(last) {
            m.log = Log { snap: Some(snap), entries: vec![] };
        }
        let ops = self.renewed(&m.head, &m.log)?;
        self.put(ops, m.log).await?;
        Ok(higher(self).map_or(Appended::Done(last), Appended::Higher))
    }

    /// What the third vote knows, by what this node last read.
    fn known(&self) -> (Ballot, Option<At>) {
        (self.head().vote.max(self.theirs.vote), self.head().last.max(self.theirs.last))
    }

    /// This node asks for the vote. `only_ask`: whether it would be given, without giving it.
    pub async fn vote(&mut self, vote: Ballot, last: Option<At>, only_ask: bool) -> Result<Voted> {
        self.look().await?;
        // The other one leads and is there.
        let busy = self.theirs.vote.committed && self.theirs.vote >= self.head().vote && self.sees_other();
        let judge = |t: &Self| {
            let (top, log) = t.known();
            let (lower, behind) = (vote < top, last < log && !weak!(VotesForOneBehind));
            Voted { granted: !lower && !behind && !busy, vote: top, last: log, behind: behind && !busy }
        };
        let seen = judge(self);
        if only_ask || !seen.granted {
            return Ok(seen);
        }
        let m = self.mine.take().expect("it was looked at");
        self.put((vec![], Head { seq: m.head.seq + 1, vote, ..m.head }), m.log).await?;
        Ok(judge(self))
    }

    /// The third vote stands for election itself, in the hands of this node, which lacks something that it knows. With the
    /// vote of this node it leads, and all it does is to give it that. `id` is its number in the consensus. Nothing
    /// if it cannot be now.
    pub async fn lead(&mut self, id: u64, above: u64) -> Result<Option<(Ballot, Log)>> {
        self.look().await?;
        let (top, _) = self.known();
        if self.theirs.vote.committed && self.theirs.vote >= self.head().vote && self.sees_other() {
            return Ok(None);
        }
        let vote = Ballot { term: top.term.max(above) + 1, node: id, committed: false };
        let m = self.mine.take().expect("it was looked at");
        self.put((vec![], Head { seq: m.head.seq + 1, vote, ..m.head }), m.log).await?;
        // The other one may be doing the same with the same number.
        if self.theirs.vote >= vote && !weak!(TwoTakeOver) {
            return Ok(None);
        }
        let log = if self.theirs.last > self.head().last {
            let h = self.theirs.clone();
            let Some(log) = self.read_log(1 - self.half, &h).await? else {
                // It changed meanwhile, or it is damaged: the next time it is read again.
                return Ok(None);
            };
            log
        } else {
            self.mine.as_ref().expect("just put").log.clone()
        };
        Ok(Some((vote, log)))
    }
}

const _: () = assert!(HEADS < 1 << 20 && AREA.is_multiple_of(BLOCK as u64));
