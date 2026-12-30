//! Messages between nodes and their glue to openraft. The transport is pluggable: Noise over TCP
//! in production and a simulated network in tests.

use crate::clock::now;
use crate::pace::Pace;
use crate::model::{PublicKey, Data, Gone, NodeSpec, Peer, Outcome, Removal, Types};
use crate::third::place::{Chosen, Place};
use crate::third::voter::{ThirdChannel, Thirds};
use openraft::alias::{SnapshotMetaOf, SnapshotOf, VoteOf};
use openraft::errors::{RPCError, ReplicationClosed, StreamingError, Timeout, Unreachable};
use openraft::network::RPCOption;
use openraft::raft::{
    AppendEntriesRequest, AppendResult, SnapshotResponse, StreamAppendResult, TransferLeaderRequest,
    TransferLeaderResponse, VoteRequest, VoteResponse,
};
use openraft::{OptionalSend, RPCTypes, RaftNetworkFactory, RaftNetworkV2};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// What a node asks the leader for on its own behalf. The leader knows who is asking from the
/// channel, not from what the message says.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Proposal {
    Register { data: NodeSpec, key: PublicKey },
    Maintenance { node: u64, active: bool },
    Acquire { vm: String, duration_ms: u64 },
    Renew { vm: String, epoch: u64 },
    Release { vm: String, epoch: u64, renewed: u64 },
    Record { key: String, value: Option<String>, expect: u64 },
    /// Take a node out for ever.
    Remove { node: u64, by: String },
    /// Where the third vote is from now on, or nowhere. Judged by the leader.
    Third { chosen: Option<Chosen>, expect: u64 },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Answer {
    /// `index`: log entry that decided it, if it was ever proposed.
    Decided { outcome: Outcome, index: Option<u64> },
    NotLeader,
    /// It was proposed, but it is unknown whether it will be committed.
    Uncertain,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Request {
    Append(AppendEntriesRequest<Types>),
    Vote(VoteRequest<Types>),
    PreVote(VoteRequest<Types>),
    Snapshot { vote: VoteOf<Types>, meta: SnapshotMetaOf<Types>, data: Data },
    Transfer(TransferLeaderRequest<Types>),
    Proposal(Proposal),
    /// Are you the leader, with a majority following you?
    Probe,
    /// Which node has this key?
    Knows(PublicKey),
    /// What do you know of? One of an earlier version closes the connection.
    Version,
    /// What would removing this node do? Only the leader answers.
    Removal(u64),
    /// Which locations do you have for the third vote? From version 2 on.
    Places,
    /// Can you read and write there?
    Try(Chosen),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Response {
    Append(StreamAppendResult<Types>),
    Vote(VoteResponse<Types>),
    Snapshot(SnapshotResponse<Types>),
    Transfer(TransferLeaderResponse<Types>),
    Proposal(Answer),
    Probe(bool),
    Knows(Option<u64>),
    Version(u32),
    Removal(Removal),
    Places(Vec<Place>),
    /// Why not.
    Tried(Option<String>),
    /// Whoever asks was removed. `applied` tells which of two clusters is the newer one.
    Removed { gone: Gone, applied: u64 },
    Error(String),
}

#[derive(Clone, Debug)]
pub enum TransportError {
    /// It was never delivered.
    Unreachable(String),
    /// It was, or may have been, delivered; no response came back.
    NoResponse(String),
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Unreachable(m) => write!(f, "node unreachable: {m}"),
            Self::NoResponse(m) => write!(f, "no response: {m}"),
        }
    }
}

impl std::error::Error for TransportError {}

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Channel to a node. Dropping the future halfway must leave the channel usable.
pub trait Channel: Send + Sync {
    fn call<'a>(&'a mut self, p: &'a Request, limit: Duration) -> BoxFut<'a, Result<Response, TransportError>>;
}

pub trait Transport: Send + Sync + 'static {
    fn channel(&self, target: u64, peer: &Peer) -> Box<dyn Channel>;
}

/// Adapter for openraft.
pub struct RaftTransport {
    pub id: u64,
    pub transport: Arc<dyn Transport>,
    pub pace: Arc<Pace>,
    /// For the requests for votes: a late one counts while its election lasts.
    pub votes: Duration,
    pub thirds: Arc<Thirds>,
}

impl RaftNetworkFactory<Types> for RaftTransport {
    type Network = RaftChannel;

    async fn new_client(&mut self, target: u64, peer: &Peer) -> RaftChannel {
        let third = self.thirds.channel(peer);
        let channel = self.transport.channel(target, peer);
        RaftChannel { id: self.id, target, channel, third, thirds: self.thirds.clone(), pace: self.pace.clone(), votes: self.votes }
    }
}

pub struct RaftChannel {
    id: u64,
    target: u64,
    channel: Box<dyn Channel>,
    /// It is no node: the file in the shared drive or in the witness.
    third: Option<ThirdChannel>,
    thirds: Arc<Thirds>,
    pace: Arc<Pace>,
    votes: Duration,
}

impl RaftChannel {
    async fn rpc(&mut self, action: RPCTypes, p: Request, o: RPCOption) -> Result<Response, RPCError<Types>> {
        self.within(action, p, o.soft_ttl()).await
    }

    async fn ballot(&mut self, p: Request) -> Result<VoteResponse<Types>, RPCError<Types>> {
        let asked = now();
        match self.within(RPCTypes::Vote, p, self.votes).await? {
            Response::Vote(x) => {
                self.pace.answered(asked.until(now()));
                Ok(x)
            }
            _ => unexpected(),
        }
    }

    async fn within(&mut self, action: RPCTypes, p: Request, limit: Duration) -> Result<Response, RPCError<Types>> {
        match self.channel.call(&p, limit).await {
            Ok(Response::Error(e)) => Err(Unreachable::from_string(e).into()),
            Ok(r) => Ok(r),
            Err(e @ TransportError::Unreachable(_)) => Err(Unreachable::new(&e).into()),
            Err(TransportError::NoResponse(_)) => {
                Err(Timeout { action, id: self.id, target: self.target, timeout: limit }.into())
            }
        }
    }
}

fn unexpected<T>() -> Result<T, RPCError<Types>> {
    Err(Unreachable::from_string("unexpected response").into())
}

impl RaftNetworkV2<Types> for RaftChannel {
    type SnapshotData = Data;

    async fn append_entries(
        &mut self,
        r: AppendEntriesRequest<Types>,
        o: RPCOption,
    ) -> Result<AppendResult<Types>, RPCError<Types>> {
        if let Some(t) = &self.third {
            // Longer than a node has: openraft waits for it, and does not ask again meanwhile.
            return t.append(r, self.votes).await.map_err(|e| Unreachable::from_string(e).into());
        }
        match self.rpc(RPCTypes::AppendEntries, Request::Append(r), o).await? {
            Response::Append(x) => Ok(x.map_err(Into::into)),
            _ => unexpected(),
        }
    }

    async fn vote(&mut self, r: VoteRequest<Types>, _: RPCOption) -> Result<VoteResponse<Types>, RPCError<Types>> {
        if let Some(t) = &self.third {
            return t.vote(r, false, self.votes).await.map_err(|e| Unreachable::from_string(e).into());
        }
        let (vote, term) = (r.vote, r.vote.leader_id.term);
        let given = self.ballot(Request::Vote(r)).await?;
        if given.is_granted_to(&vote) {
            self.thirds.note_vote_of_a_node(term);
        }
        Ok(given)
    }

    async fn pre_vote(&mut self, r: VoteRequest<Types>, _: RPCOption) -> Result<VoteResponse<Types>, RPCError<Types>> {
        self.pace.asks();
        if let Some(t) = &self.third {
            return t.vote(r, true, self.votes).await.map_err(|e| Unreachable::from_string(e).into());
        }
        self.ballot(Request::PreVote(r)).await
    }

    async fn full_snapshot(
        &mut self,
        vote: VoteOf<Types>,
        s: SnapshotOf<Types, Data>,
        cancel: impl Future<Output = ReplicationClosed> + OptionalSend + 'static,
        o: RPCOption,
    ) -> Result<SnapshotResponse<Types>, StreamingError<Types>> {
        if let Some(t) = &self.third {
            let r = t.install(vote, s.meta, s.snapshot, self.votes).await;
            return r.map(SnapshotResponse::new).map_err(|e| StreamingError::from(Unreachable::from_string(e)));
        }
        let p = Request::Snapshot { vote, meta: s.meta, data: s.snapshot };
        tokio::select! {
            c = cancel => Err(c.into()),
            r = self.rpc(RPCTypes::InstallSnapshot, p, o) => match r? {
                Response::Snapshot(x) => Ok(x),
                _ => unexpected().map_err(Into::into),
            }
        }
    }

    async fn transfer_leader(
        &mut self,
        r: TransferLeaderRequest<Types>,
        o: RPCOption,
    ) -> Result<TransferLeaderResponse<Types>, RPCError<Types>> {
        if self.third.is_some() {
            return Err(Unreachable::from_string("the third vote cannot lead by itself").into());
        }
        match self.rpc(RPCTypes::TransferLeader, Request::Transfer(r), o).await? {
            Response::Transfer(x) => Ok(x),
            _ => unexpected(),
        }
    }
}
