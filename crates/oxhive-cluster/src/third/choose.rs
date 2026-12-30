//! Which third vote a cluster has: choosing it, taking it away, and having another file when the pair of nodes changes.
//! The members of the consensus follow from what is agreed here (`Node::maintain_members`).

use super::apart::Apart;
use super::place::{Chosen, Kind, Place, THIRD, is_third, read_places, write_places};
use super::voter::{State, handed, vote_of};
use super::{Ballot, first_blocks};
use crate::clock::now;
use crate::identity::random_bytes;
use crate::model::{Code, Command, Data, Outcome, PublicKey, Rejection, Types, to_hex};
use crate::node::{Failure, Node, rejection};
use crate::transport::{Answer, Proposal, Request, Response, TransportError};
use openraft::alias::{EntryOf, LogIdOf};
use openraft::raft::{AppendEntriesRequest, VoteRequest};
use openraft::{EntryPayload, Snapshot};
use oxhive_witness::shelf::Op;
use oxhive_witness::wire::{Ask, Code as Pairing, hex, once};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::time::Duration;

/// Each node has to begin a process and look at the drive.
const TRY: Duration = Duration::from_secs(25);
const AGAIN: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Serialize)]
pub struct ThirdStatus {
    pub id: u64,
    #[serde(flatten)]
    pub chosen: Chosen,
    /// As it is told to a person.
    pub title: String,
    pub votes: bool,
    /// There are not two nodes, so it is not needed. With two again, it votes again.
    pub rests: bool,
    /// All that follows is what this node sees.
    pub answers: bool,
    pub why: Option<String>,
    /// It gave back something older than what it had confirmed. Another one has to be chosen.
    pub spoilt: bool,
    pub sees_other: bool,
    pub took_ms: u64,
}

impl ThirdStatus {
    pub fn warnings(&self) -> Option<String> {
        if self.rests {
            None
        } else if self.spoilt {
            Some(format!("{} does not count any more: {}. Until another one is chosen, the loss of either node stops the protected machines", self.title, self.why.as_deref().unwrap_or("it went back")))
        } else if !self.answers {
            let why = self.why.as_ref().map(|w| format!(" ({w})")).unwrap_or_default();
            Some(format!("{} has the third vote and does not answer this node{why}. Nothing stops because of that alone, but until it answers the loss of a node would stop the protected machines", self.title))
        } else if !self.votes {
            Some(format!("{} does not vote yet: it is being given what the cluster knows", self.title))
        } else {
            None
        }
    }
}

/// What a person asks for.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Wanted {
    /// The identity of a location that both have.
    Drive(String),
    /// The code that the witness gave.
    Witness { code: String, name: String },
}

/// A location, for both nodes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Offer {
    pub mark: String,
    pub name: String,
    /// Why it cannot be there.
    pub why_not: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Offers {
    /// Why nothing can be chosen now, whatever it is.
    pub refused: Option<String>,
    pub drives: Vec<Offer>,
}

/// What both can use, by what each one says.
fn offers(mine: &[Place], theirs: &[Place], me: &str, other: &str) -> Vec<Offer> {
    let one = |p: &Place| {
        let there = theirs.iter().find(|t| t.mark == p.mark);
        let why_not = match (&p.why_not, there) {
            (Some(e), _) => Some(format!("{me}: {e}")),
            (_, None) => Some(format!("{other} does not have it")),
            (_, Some(Place { why_not: Some(e), .. })) => Some(format!("{other}: {e}")),
            _ => None,
        };
        Offer { mark: p.mark.clone(), name: p.name.clone(), why_not }
    };
    mine.iter().map(one).collect()
}

fn conflict(e: impl Into<String>) -> Failure {
    rejection(Code::Conflict, e)
}

impl Node {
    pub(crate) fn places(&self) -> Vec<Place> {
        read_places(self.log_path())
    }

    /// The VM manager of this node says which locations there are, whenever it changes.
    pub fn set_places(&self, all: Vec<Place>) -> anyhow::Result<()> {
        let before = self.places();
        if before == all {
            return Ok(());
        }
        write_places(self.log_path(), &all)?;
        let root = |l: &[Place], mark: &str| l.iter().find(|p| p.mark == mark).map(|p| p.path.clone());
        if let Some((_, Chosen { kind: Kind::Drive { mark }, .. })) = self.view.with(Chosen::of)
            && root(&before, &mark) != root(&all, &mark)
        {
            self.thirds.forget();
        }
        Ok(())
    }

    /// The one that should vote now.
    pub(crate) fn wanted_third(&self, data: &Data) -> Option<(u64, Chosen)> {
        Chosen::of(data).filter(|(_, c)| data.present().into_keys().eq(c.pair) || self.half_way(data, c))
    }

    /// A third node is there and does not vote yet: until then, the third vote goes on.
    fn half_way(&self, data: &Data, c: &Chosen) -> bool {
        let m = self.metrics();
        let voters: BTreeSet<u64> = m.membership_config.voter_ids().filter(|v| !m.membership_config.membership().get_node(v).is_some_and(is_third)).collect();
        let present = data.present();
        voters.iter().copied().eq(c.pair) && c.pair.iter().all(|n| present.contains_key(n))
    }

    pub(crate) fn third_status(&self, data: &Data) -> Option<ThirdStatus> {
        let (id, chosen) = Chosen::of(data)?;
        let m = self.metrics();
        let votes = m.membership_config.voter_ids().any(|v| v == id);
        let h = self.thirds.health(&chosen);
        let rests = !votes && data.present().len() != 2;
        Some(ThirdStatus { id, title: chosen.title(), votes, rests, answers: h.answers, why: h.why, spoilt: h.spoilt, sees_other: h.sees_other, took_ms: h.took.as_millis() as u64, chosen })
    }

    /// This node has its end of the one that was agreed, and takes over what it knows if that is all that is missing.
    pub(crate) async fn follow_third(&self) {
        let chosen = self.view.with(Chosen::of);
        self.thirds.prune();
        self.thirds.follow(chosen.as_ref(), &self.view);
        if let Some(id) = self.thirds.is_behind()
            && self.metrics().current_leader.is_none_or(|l| l != self.identity.id && !self.answers(l))
        {
            self.take_over(id).await;
        }
        self.renew_third().await;
    }

    /// The other node agreed something with the third vote alone and is gone. The third vote stands for election in the hands
    /// of this node, which gives it its own vote, and as a leader it gives this node all that it has. After that this one
    /// is as good as any other to lead.
    async fn take_over(&self, id: u64) {
        let limit = Duration::from_secs(30);
        let Some((vote, log)) = self.thirds.lead(id, self.metrics().current_term, limit).await else { return };
        let applied = self.view.state().and_then(|s| s.meta.last_log_id);
        let Some(all) = handed(log, applied) else {
            eprintln!("WARNING: what the third vote knows cannot be read: it is of another version.");
            return;
        };
        // Its last word on who votes is what counts for its election.
        let said = all.entries.iter().rev().find_map(|e| match &e.payload {
            EntryPayload::Membership(m) => Some(m.clone()),
            _ => None,
        });
        let said = said.or_else(|| all.state.as_ref().map(|s| s.meta.last_membership.membership().clone()));
        let said = said.unwrap_or_else(|| self.view.state().map(|s| s.meta.last_membership.membership().clone()).unwrap_or_default());
        let wins = |c: &BTreeSet<u64>| [id, self.identity.id].iter().filter(|n| c.contains(n)).count() * 2 > c.len();
        if said.get_joint_config().is_empty() || !said.get_joint_config().iter().all(wins) {
            return;
        }
        let asked = VoteRequest::<Types>::new(vote_of(vote), all.last);
        if !self.raft.vote(asked).await.is_ok_and(|r| r.is_granted_to(&vote_of(vote))) {
            return;
        }
        println!("Taking from the third vote what the other node agreed before it went.");
        let vote = vote_of(Ballot { committed: true, ..vote });
        if let Some(State { meta, data }) = all.state
            && let Err(e) = self.raft.install_full_snapshot(vote, Snapshot { meta, snapshot: data }).await
        {
            eprintln!("WARNING: the state that the third vote has could not be taken: {e}");
            return;
        }
        for piece in Pieces::new(all.prev, all.entries) {
            let r = self.raft.append_entries(AppendEntriesRequest { vote, prev_log_id: piece.0, entries: piece.1, leader_commit: None }).await;
            if !matches!(r, Ok(Ok(_))) {
                eprintln!("WARNING: what the third vote has could not be taken: {r:?}");
                return;
            }
        }
    }

    // ---- Choosing it ----

    /// The other node, if there are two and it can be asked about this.
    async fn other(&self) -> Result<(u64, String), Failure> {
        if !self.has_quorum() {
            return Err(Failure::NoQuorum);
        }
        let present = self.view.with(|d| d.present());
        let [a, b] = present.values().collect::<Vec<_>>()[..] else {
            return Err(conflict(format!("a third vote is for a cluster of two nodes, and this one has {}", present.len())));
        };
        if !present.contains_key(&self.identity.id) {
            return Err(conflict("this node is still joining; try again in a few seconds"));
        }
        let other = if a.id == self.identity.id { b } else { a };
        match self.versions(&present).await.get(&other.id).copied().flatten() {
            None => Err(conflict(format!("{} does not answer. Both nodes have to be there for this", other.data.name))),
            Some(v) if v < 2 => Err(conflict(format!("{} has an earlier version of Oxhive, which does not know of a third vote: update it first", other.data.name))),
            _ => Ok((other.id, other.data.name.clone())),
        }
    }

    pub async fn offers(&self) -> Offers {
        let none = |e: String| Offers { refused: Some(e), drives: vec![] };
        let (id, name) = match self.other().await {
            Ok(o) => o,
            Err(e) => return none(e.to_string()),
        };
        match self.ask(id, &Request::Places, Duration::from_secs(3)).await {
            Ok(Response::Places(theirs)) => Offers { refused: None, drives: offers(&self.places(), &theirs, &self.identity.data.name, &name) },
            _ => none(format!("{name} does not answer")),
        }
    }

    pub async fn choose_third(&self, w: Wanted, by: &str) -> Result<(), Failure> {
        let _alone = self.choosing.try_lock().map_err(|_| conflict("another third vote is being chosen now"))?;
        let (kind, name, secret) = match w {
            Wanted::Drive(mark) => {
                let o = self.offers().await;
                if let Some(e) = o.refused {
                    return Err(conflict(e));
                }
                let d = o.drives.into_iter().find(|d| d.mark == mark).ok_or_else(|| rejection(Code::NotFound, "this node does not have that location"))?;
                if let Some(e) = d.why_not {
                    return Err(conflict(e));
                }
                (Kind::Drive { mark }, d.name, None)
            }
            Wanted::Witness { code, name } => {
                let c = Pairing::parse(&code).map_err(|e| rejection(Code::Invalid, e.to_string()))?;
                if !crate::model::valid_name(&name) {
                    return Err(rejection(Code::Invalid, "the name of the witness: 1 to 64 letters, digits, dots, hyphens or underscores"));
                }
                (Kind::Witness { address: c.address, key: PublicKey(c.key) }, name, Some(hex(&c.secret)))
            }
        };
        self.found(kind, name, secret, by).await
    }

    /// Makes the file, sees that both can use it, and only then asks the cluster to count on it.
    async fn found(&self, kind: Kind, name: String, secret: Option<String>, by: &str) -> Result<(), Failure> {
        let (other, other_name) = self.other().await?;
        let mut pair = [self.identity.id, other];
        pair.sort();
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let by = by.chars().filter(|c| !c.is_control()).take(64).collect();
        let c = Chosen { kind, name, nonce: PublicKey(random_bytes()), pair, by, at };
        let (old, expect) = self.view.with(|d| (Chosen::of(d), d.records.get(THIRD).map_or(0, |r| r.version)));
        self.make(&c, secret).await.map_err(|e| conflict(format!("{} cannot have the third vote: {e}", c.title())))?;
        let tried = async {
            self.thirds.try_one(&c).await.map_err(|e| format!("{} cannot use it: {e}", self.identity.data.name))?;
            match self.ask(other, &Request::Try(c.clone()), TRY).await {
                Ok(Response::Tried(None)) => Ok(()),
                Ok(Response::Tried(Some(e))) => Err(format!("{other_name} cannot use it: {e}")),
                Ok(_) | Err(TransportError::Unreachable(_)) => Err(format!("{other_name} does not answer")),
                Err(e) => Err(format!("{other_name} did not say whether it can use it: {e}")),
            }
        };
        let done = match tried.await {
            Ok(()) => self.submit(Proposal::Third { chosen: Some(c.clone()), expect }).await.map(|_| ()),
            Err(e) => Err(conflict(format!("{} cannot have the third vote: {e}", c.title()))),
        };
        match &done {
            // It may still be agreed.
            Err(Failure::Uncertain) => {}
            Err(_) => self.unmake(&c).await,
            Ok(()) => {
                if let Some((_, old)) = old {
                    self.unmake(&old).await;
                }
            }
        }
        done
    }

    async fn make(&self, c: &Chosen, secret: Option<String>) -> Result<(), String> {
        let first = first_blocks(&self.identity.psk.0, &c.nonce.0);
        match &c.kind {
            Kind::Drive { .. } => {
                let root = self.thirds.root(&c.kind).ok_or("this node does not have that location")?;
                Apart::new(c.file(&root)).create(&first).await.map_err(|e| e.to_string())
            }
            Kind::Witness { address, key } => {
                let nodes = self.view.with(|d| d.present());
                let keys: Vec<String> = c.pair.iter().filter_map(|n| nodes.get(n)).map(|n| to_hex(&n.key.0)).collect();
                let members = keys.try_into().map_err(|_| "one of the nodes is not there any more")?;
                let blocks = first.iter().filter_map(|o| match o {
                    Op::Write { at, data } => Some((*at, hex(data))),
                    Op::Read { .. } => None,
                });
                let a = Ask::New { secret, store: to_hex(&c.nonce.0), members, first: blocks.collect() };
                once(address, &key.0, &self.identity.private.0, &a).await.map_err(|e| format!("{e:#}"))
            }
        }
    }

    /// One that nobody counts on. If it cannot be, some KB are left there.
    async fn unmake(&self, c: &Chosen) {
        let r = match &c.kind {
            Kind::Drive { .. } => match self.thirds.root(&c.kind) {
                Some(root) => Apart::new(c.file(&root)).remove().await.map_err(|e| e.to_string()),
                None => Ok(()),
            },
            Kind::Witness { address, key } => once(address, &key.0, &self.identity.private.0, &Ask::Forget { store: to_hex(&c.nonce.0) }).await.map_err(|e| format!("{e:#}")),
        };
        if let Err(e) = r {
            eprintln!("WARNING: the third vote that is not used any more could not be deleted from {}: {e}", c.title());
        }
    }

    /// From here on, two nodes and nothing else.
    pub async fn no_third(&self) -> Result<(), Failure> {
        let _alone = self.choosing.lock().await;
        let Some((version, c)) = self.view.with(Chosen::of) else { return Ok(()) };
        // With only one of the two there is no majority without it.
        if self.view.with(|d| d.present().len()) == 2 {
            self.other().await?;
        }
        self.submit(Proposal::Third { chosen: None, expect: version }).await?;
        self.unmake(&c).await;
        Ok(())
    }

    /// The leader's side.
    pub(crate) async fn agree_third(&self, chosen: Option<Chosen>, expect: u64) -> Answer {
        let refused = |message: &str| Answer::Decided { outcome: Outcome::Rejection(Rejection { code: Code::Conflict, message: message.into() }), index: None };
        let present = self.view.with(|d| d.present());
        if let Some(c) = &chosen {
            if !present.keys().copied().eq(c.pair) {
                return refused("the nodes of the cluster have changed meanwhile: try again");
            }
            if self.versions(&present).await.values().any(|v| v.is_none_or(|v| v < 2)) {
                return refused("both nodes have to answer, with a version of Oxhive that knows of a third vote");
            }
        }
        let value = chosen.and_then(|c| serde_json::to_string(&c).ok());
        self.write(Command::Record { key: THIRD.into(), value, expect }).await
    }

    /// A cluster that had a third vote is of two nodes again, and not of the same ones: it is made again in the same place.
    /// By one that had it, because a witness gives another one only to who has one there.
    async fn renew_third(&self) {
        let (chosen, present) = self.view.with(|d| (Chosen::of(d), d.present().into_keys().collect::<Vec<u64>>()));
        let Some((_, c)) = chosen else { return };
        if present.len() != 2 || present == c.pair || present.iter().find(|n| c.half(**n).is_some()) != Some(&self.identity.id) || !self.has_quorum() {
            return;
        }
        let Ok(mut last) = self.choosing.try_lock() else { return };
        if last.is_some_and(|t| t.until(now()) < AGAIN) || present.iter().any(|n| !self.answers(*n)) {
            return;
        }
        *last = Some(now());
        let by = format!("{} (the nodes changed)", self.identity.data.name);
        match self.found(c.kind.clone(), c.name.clone(), None, &by).await {
            Ok(()) => {
                *last = None;
                println!("{} has the third vote again.", c.title());
            }
            Err(e) => eprintln!("WARNING: {e}. It will be tried again."),
        }
    }
}

/// What is given to the consensus at once.
struct Pieces {
    prev: Option<LogIdOf<Types>>,
    left: std::vec::IntoIter<EntryOf<Types>>,
    begun: bool,
}

impl Pieces {
    fn new(prev: Option<LogIdOf<Types>>, all: Vec<EntryOf<Types>>) -> Self {
        Self { prev, left: all.into_iter(), begun: false }
    }
}

impl Iterator for Pieces {
    type Item = (Option<LogIdOf<Types>>, Vec<EntryOf<Types>>);

    /// At least one, also without entries: it tells who leads.
    fn next(&mut self) -> Option<Self::Item> {
        let piece: Vec<_> = self.left.by_ref().take(200).collect();
        if piece.is_empty() && self.begun {
            return None;
        }
        self.begun = true;
        let last = piece.last().map(|e| e.log_id);
        let prev = self.prev;
        self.prev = last.or(prev);
        Some((prev, piece))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_is_offered_only_if_both_can() {
        let p = |mark: &str, why: Option<&str>| Place { mark: mark.into(), name: format!("loc-{mark}"), path: "/x".into(), why_not: why.map(Into::into) };
        let mine = [p("a", None), p("b", Some("it is NFS 3")), p("c", None), p("d", None)];
        let theirs = [p("a", None), p("b", None), p("c", Some("it is read only")), p("e", None)];
        let l = offers(&mine, &theirs, "north", "south");
        let why: Vec<_> = l.iter().map(|o| o.why_not.as_deref()).collect();
        assert_eq!(why, [None, Some("north: it is NFS 3"), Some("south: it is read only"), Some("south does not have it")]);
        assert!(l.iter().all(|o| o.name == format!("loc-{}", o.mark)));
    }
}
