//! A replica: applies the writers' requests to the local engine.

use crate::BLOCK;
use crate::disk::Files;
use crate::engine::{Block, DROPPED, Engine, Error, Meta, View, Write};
pub use crate::engine::Plan;
use crate::proto::{Found, Item, Lease, Request, Response, Standing};

/// Blocks per inventory page.
const PAGE: usize = 4096;
/// Limit per scrub request, so the replica is not held for long.
const MAX_SCRUB: u64 = 4 << 20;
/// Blocks with data in a request.
pub const MAX_ITEMS: usize = 64;
/// Blocks in a request, counting those that are only zeros or missing.
pub const MAX_EMPTY: usize = 4096;
/// Maximum volume size: 4 PiB.
pub const MAX_BLOCKS: u64 = 1 << 40;
/// The block, after any that a volume can have, where its writers keep which uses it has had.
pub const HISTORY: u64 = MAX_BLOCKS;
/// After it, what was put aside: for each block a pair, with what it was and its data. The number comes from the block and
/// its version, so that whoever puts it aside again finds it there.
pub const ASIDE: u64 = HISTORY + 2;
pub const ASIDE_END: u64 = ASIDE + (2 << 40);
/// How many in each volume.
pub const MAX_ASIDE: usize = 128;
/// What is said to a write that makes no sense. Writers know by it a replica that does not know `HISTORY`.
pub const REFUSED: &str = "invalid write";

pub struct Replica {
    pub engine: Engine,
}

/// What a request needs before it can be answered.
enum Need {
    Nothing(Response),
    /// To store the metadata of its volume.
    Meta(Meta),
    /// To store its blocks.
    Blocks,
}

impl Replica {
    pub fn new(engine: Engine) -> Self {
        Self { engine }
    }

    pub fn handle(&mut self, lease: Lease, req: Request) -> Response {
        self.handle_many(&[(lease, req)]).pop().expect("one answer for each request")
    }

    /// Answers several requests, those of each volume in order. What they store shares its fsyncs,
    /// also when there are others between them: taking a disk mixes the questions and the seals of
    /// all its parts, and with two fsyncs for each one a busy drive takes half a minute.
    pub fn handle_many(&mut self, reqs: &[(Lease, Request)]) -> Vec<Response> {
        let mut out: Vec<Option<Response>> = vec![None; reqs.len()];
        // Accepted, but not stored nor answered yet.
        let mut waiting: Vec<(usize, Option<Meta>)> = Vec::new();
        for (i, (lease, req)) in reqs.iter().enumerate() {
            // Whoever looks at the state of a volume has to see what came before, and so does
            // whatever follows a promise or a seal.
            let stores = matches!(req, Request::Prepare { .. } | Request::Seal { .. } | Request::Write { .. } | Request::Rehearse);
            if waiting.iter().any(|(j, m)| reqs[*j].0.vol == lease.vol && (m.is_some() || !stores)) {
                self.store(reqs, &mut waiting, &mut out);
            }
            out[i] = Some(match self.examine(*lease, req) {
                Ok(Need::Meta(m)) => {
                    waiting.push((i, Some(m)));
                    continue;
                }
                Ok(Need::Blocks) => {
                    waiting.push((i, None));
                    continue;
                }
                Ok(Need::Nothing(r)) => r,
                Err(e) => refusal(&e),
            });
        }
        self.store(reqs, &mut waiting, &mut out);
        out.into_iter().map(|r| r.expect("one answer for each request")).collect()
    }

    fn store(&mut self, reqs: &[(Lease, Request)], waiting: &mut Vec<(usize, Option<Meta>)>, out: &mut [Option<Response>]) {
        let all = std::mem::take(waiting);
        if all.is_empty() {
            return;
        }
        let together = self.store_these(reqs, &all).map_err(|e| refusal(&e));
        // If they do not fit together, some of them still may.
        let alone = together == Err(Response::NoSpace) && all.len() > 1;
        for w in all {
            let r = if alone { self.store_these(reqs, std::slice::from_ref(&w)).map_err(|e| refusal(&e)) } else { together.clone() };
            out[w.0] = Some(match (r, w.1) {
                (Err(e), _) => e,
                (Ok(()), None) => Response::Written,
                (Ok(()), Some(_)) => Response::Ok(self.standing(reqs[w.0].0.vol)),
            });
        }
    }

    fn store_these(&mut self, reqs: &[(Lease, Request)], these: &[(usize, Option<Meta>)]) -> Result<(), Error> {
        let (mut metas, mut writes) = (Vec::new(), Vec::new());
        for (i, meta) in these {
            let (lease, req) = &reqs[*i];
            metas.extend(meta.map(|m| (lease.vol, m)));
            if let Request::Write { items, .. } = req {
                writes.extend(items.iter().map(|i| (lease.vol, Write { block: i.block, key: i.key, data: i.data.as_deref() })));
            }
        }
        // Its metadata does not change, so by itself it would not be written.
        if let Some((lease, _)) = these.iter().map(|(i, _)| &reqs[*i]).find(|r| r.1 == Request::Rehearse) {
            self.engine.rehearse(lease.vol)?;
        }
        self.engine.store(&metas, &writes.iter().map(|(v, w)| (*v, w)).collect::<Vec<_>>())?;
        // If this fails the engine goes out of service, but this batch is already durable.
        let _ = self.engine.maintain((writes.len() * BLOCK) as u64);
        Ok(())
    }

    fn standing(&self, vol: u64) -> Standing {
        Standing {
            suspicion: self.engine.suspicion(),
            healthy: self.engine.healthy(vol),
            sealed: self.engine.meta(vol).unwrap_or_default().sealed,
        }
    }

    /// Checks a request, and answers it if it stores nothing.
    fn examine(&mut self, lease: Lease, req: &Request) -> Result<Need, Error> {
        if let Some(e) = self.engine.failure() {
            return Err(Error::Down(e.into()));
        }
        let vol = lease.vol;
        let meta = self.engine.meta(vol).unwrap_or_default();
        let standing = self.standing(vol);
        let answer = |r| Ok(Need::Nothing(r));
        let refuse = |why: &str| answer(Response::Failed(why.into()));
        if meta.blocks == DROPPED {
            return refuse("the volume was deleted");
        }
        if *req == Request::Peek {
            return answer(Response::Peeked { promised: meta.promised.0, nonce: meta.promised.1, guard: meta.guard, sealed: meta.sealed, healthy: standing.healthy, lost: self.engine.lost_count(vol) as u64, stored: self.engine.stored(vol) });
        }
        if *req == Request::Rehearse {
            return Ok(self.engine.meta(vol).map_or(Need::Nothing(Response::Written), Need::Meta));
        }
        let holder = (lease.epoch, lease.nonce);
        if lease.epoch < meta.promised.0 || (lease.epoch == meta.promised.0 && lease.nonce != meta.promised.1) {
            return answer(Response::Fenced { epoch: meta.promised.0 });
        }
        if let Request::Prepare { blocks, guard } = *req {
            if lease.epoch == 0 || blocks == 0 || blocks > MAX_BLOCKS || (meta.blocks != 0 && meta.blocks != blocks) {
                return refuse("invalid epoch or volume size");
            }
            if guard.is_some_and(|g| g < meta.guard) {
                return answer(Response::Outdated { guard: meta.guard });
            }
            // Fsynced before answering: a forgotten promise would allow two writers.
            return Ok(Need::Meta(Meta { blocks, promised: holder, guard: guard.unwrap_or(0), ..meta }));
        }
        if meta.promised != holder {
            return answer(Response::NotReady);
        }
        answer(match req {
            Request::Prepare { .. } | Request::Peek | Request::Rehearse => unreachable!("already handled"),
            Request::Inventory { from } => {
                let mut blocks = self.engine.inventory(vol, *from, PAGE + 1);
                let next = (blocks.len() > PAGE).then(|| blocks.pop().expect("not empty").0);
                Response::Inventory { standing, blocks, next }
            }
            Request::Write { items, joining } => {
                if !joining && !(standing.healthy && standing.sealed == lease.epoch) {
                    return answer(Response::NotReady);
                }
                let valid = |i: &Item| (i.block < meta.blocks || i.block == HISTORY || (ASIDE..ASIDE_END).contains(&i.block)) && i.key.epoch <= lease.epoch && i.data.as_ref().is_none_or(|d| d.is_empty() || d.len() == BLOCK);
                let full = items.iter().filter(|i| i.data.as_ref().is_some_and(|d| !d.is_empty())).count();
                if items.len() > MAX_EMPTY || full > MAX_ITEMS || !items.iter().all(valid) {
                    return refuse(REFUSED);
                }
                return Ok(Need::Blocks);
            }
            Request::Seal { suspicion } => {
                if *suspicion != standing.suspicion {
                    return answer(Response::NotReady);
                }
                return Ok(Need::Meta(Meta { sealed: lease.epoch, healthy: *suspicion, ..meta }));
            }
            Request::Beat => Response::Ok(standing),
            Request::Read { blocks } => {
                if blocks.len() > MAX_ITEMS {
                    return refuse("too many blocks");
                }
                let found = self.engine.read_many(vol, blocks)?.into_iter().map(|b| match b {
                    Block::Absent => None,
                    Block::Good(key, d) => Some(Found { key, data: Some(d) }),
                    Block::Lost(key) => Some(Found { key, data: None }),
                });
                Response::Blocks(found.collect())
            }
            Request::Scrub { bytes } => {
                let read = self.engine.scrub((*bytes).min(MAX_SCRUB))?.read;
                self.engine.maintain(0)?;
                Response::Scrubbed { read, lost: self.engine.lost(vol, PAGE) }
            }
        })
    }
}

/// Answers from any thread, without waiting for what the replica is storing, what the holder of the promise asks when
/// there is nothing to say but yes. The rest gets no answer here, and is for the replica.
///
/// It says what there was at some moment between the question and the answer, as the replica would. A promise to another
/// writer is seen here before anybody is told of it, so whoever knows of it is not told otherwise.
#[derive(Clone)]
pub struct Front(View);

impl Front {
    pub fn new(r: &Replica) -> Self {
        Self(r.engine.view())
    }

    fn look(&self, lease: Lease, blocks: &[u64]) -> Option<(Meta, Plan)> {
        self.0.look(lease.vol, blocks).filter(|(m, _)| m.blocks != DROPPED && m.promised == (lease.epoch, lease.nonce))
    }

    /// The answer to `Beat`.
    pub fn beat(&self, lease: Lease) -> Option<Response> {
        let (meta, _) = self.look(lease, &[])?;
        let suspicion = self.0.suspicion();
        (meta.healthy >= suspicion && meta.sealed == lease.epoch).then_some(Response::Ok(Standing { suspicion, healthy: true, sealed: meta.sealed }))
    }

    /// What has to be read for `Read`, if all of it is here.
    pub fn plan(&self, lease: Lease, blocks: &[u64]) -> Option<Plan> {
        if blocks.len() > MAX_ITEMS {
            return None;
        }
        self.look(lease, blocks).map(|(_, p)| p).filter(Plan::whole)
    }

    pub fn files(&self) -> &dyn Files {
        self.0.files()
    }
}

/// The answer to `Read`, if everything could be read well.
pub fn all_found(read: Vec<Option<Block>>) -> Option<Response> {
    let found = read.into_iter().map(|b| if let Some(Block::Good(key, d)) = b { Some(Some(Found { key, data: Some(d) })) } else { None });
    found.collect::<Option<Vec<_>>>().map(Response::Blocks)
}

fn refusal(e: &Error) -> Response {
    match e {
        Error::NoSpace => Response::NoSpace,
        e => Response::Failed(e.to_string()),
    }
}
