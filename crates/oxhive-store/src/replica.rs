//! A replica: applies the writers' requests to the local engine.

use crate::BLOCK;
use crate::engine::{Block, Engine, Error, Meta, Write};
use crate::proto::{Item, Lease, Request, Response, Standing};

/// Blocks per inventory page.
const PAGE: usize = 4096;
/// Limit per scrub request, so the replica is not held for long.
const MAX_SCRUB: u64 = 4 << 20;
pub const MAX_ITEMS: usize = 64;
/// Maximum volume size: 4 PiB.
pub const MAX_BLOCKS: u64 = 1 << 40;

pub struct Replica {
    pub engine: Engine,
}

impl Replica {
    pub fn new(engine: Engine) -> Self {
        Self { engine }
    }

    pub fn handle(&mut self, lease: Lease, req: Request) -> Response {
        match self.apply(lease, req) {
            Ok(r) => r,
            Err(Error::NoSpace) => Response::NoSpace,
            Err(e) => Response::Failed(e.to_string()),
        }
    }

    fn standing(&self, vol: u64) -> Standing {
        Standing {
            suspicion: self.engine.suspicion(),
            healthy: self.engine.healthy(vol),
            sealed: self.engine.meta(vol).unwrap_or_default().sealed,
        }
    }

    fn apply(&mut self, lease: Lease, req: Request) -> Result<Response, Error> {
        if let Some(e) = self.engine.failure() {
            return Err(Error::Down(e.into()));
        }
        let vol = lease.vol;
        let meta = self.engine.meta(vol).unwrap_or_default();
        let holder = (lease.epoch, lease.nonce);
        if lease.epoch < meta.promised.0 || (lease.epoch == meta.promised.0 && lease.nonce != meta.promised.1) {
            return Ok(Response::Fenced { epoch: meta.promised.0 });
        }
        if let Request::Prepare { blocks } = req {
            if lease.epoch == 0 || blocks == 0 || blocks > MAX_BLOCKS || (meta.blocks != 0 && meta.blocks != blocks) {
                return Ok(Response::Failed("invalid epoch or volume size".into()));
            }
            // Fsynced before answering: a forgotten promise would allow two writers.
            self.engine.set_meta(vol, Meta { blocks, promised: holder, ..meta })?;
            return Ok(Response::Ok(self.standing(vol)));
        }
        if meta.promised != holder {
            return Ok(Response::NotReady);
        }
        let standing = self.standing(vol);
        Ok(match req {
            Request::Prepare { .. } => unreachable!("already handled"),
            Request::Inventory { from } => {
                let mut blocks = self.engine.inventory(vol, from, PAGE + 1);
                let next = (blocks.len() > PAGE).then(|| blocks.pop().expect("not empty").0);
                Response::Inventory { standing, blocks, next }
            }
            Request::Write { items, joining } => {
                if !joining && !(standing.healthy && standing.sealed == lease.epoch) {
                    return Ok(Response::NotReady);
                }
                let valid = |i: &Item| i.block < meta.blocks && i.key.epoch <= lease.epoch && i.data.as_ref().is_none_or(|d| d.len() == BLOCK);
                if items.len() > MAX_ITEMS || !items.iter().all(valid) {
                    return Ok(Response::Failed("invalid write".into()));
                }
                let writes: Vec<Write> = items.iter().map(|i| Write { block: i.block, key: i.key, data: i.data.as_deref() }).collect();
                self.engine.write(vol, &writes)?;
                // If this fails the engine goes out of service, but this batch is already durable.
                let _ = self.engine.maintain();
                Response::Written
            }
            Request::Seal { suspicion } => {
                if suspicion != standing.suspicion {
                    return Ok(Response::NotReady);
                }
                self.engine.set_meta(vol, Meta { sealed: lease.epoch, healthy: suspicion, ..meta })?;
                Response::Ok(self.standing(vol))
            }
            Request::Beat => Response::Ok(standing),
            Request::Read { block } => Response::Block(match self.engine.read(vol, block)? {
                Block::Absent => None,
                Block::Good(k, d) => Some((k, Some(d))),
                Block::Lost(k) => Some((k, None)),
            }),
            Request::Scrub { bytes } => {
                let read = self.engine.scrub(bytes.min(MAX_SCRUB))?.read;
                self.engine.maintain()?;
                Response::Scrubbed { read, lost: self.engine.lost(vol).into_iter().take(PAGE).collect() }
            }
        })
    }
}
