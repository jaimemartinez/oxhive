//! Connections with the other nodes that nobody uses now. Opening one takes a whole exchange of keys, and with many protected
//! machines there are many questions each second.

use crate::clock::{Moment, now};
use crate::model::Peer;
use crate::transport::Channel;
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Duration;

/// With each node. More questions at once open their own.
const MOST: usize = 4;
/// The other side closes them after a minute.
const IDLE: Duration = Duration::from_secs(10);

/// With when each one was last used.
type Idle = Vec<(Moment, Box<dyn Channel>)>;

#[derive(Default)]
pub struct Kept(Mutex<HashMap<u64, (Peer, Idle)>>);

impl Kept {
    /// The last one that was used. If the node has another key or address by now, none of those that there were counts.
    pub fn take(&self, node: u64, peer: &Peer) -> Option<Box<dyn Channel>> {
        self.take_at(node, peer, now())
    }

    fn take_at(&self, node: u64, peer: &Peer, now: Moment) -> Option<Box<dyn Channel>> {
        let mut all = self.0.lock().unwrap();
        if all.get(&node).is_some_and(|(p, _)| p != peer) {
            all.remove(&node);
        }
        // All the others were used before this one.
        all.get_mut(&node)?.1.pop().filter(|(since, _)| !now.until(since.plus(IDLE)).is_zero()).map(|(_, c)| c)
    }

    /// Only one that has just been answered.
    pub fn keep(&self, node: u64, peer: Peer, channel: Box<dyn Channel>) {
        let mut all = self.0.lock().unwrap();
        let of = all.entry(node).or_insert_with(|| (peer.clone(), vec![]));
        // It changed while this one was in use.
        if of.0 == peer && of.1.len() < MOST {
            of.1.push((now(), channel));
        }
    }

    /// Something went wrong with that node: the others may be as dead as that one, and would take as long to say so.
    pub fn forget(&self, node: u64) {
        self.0.lock().unwrap().remove(&node);
    }

    /// Closes the ones that are not used, and those of whoever is not a member any more, or not with that key.
    pub fn tidy(&self, members: &BTreeMap<u64, Peer>) {
        self.tidy_at(members, now());
    }

    fn tidy_at(&self, members: &BTreeMap<u64, Peer>, now: Moment) {
        self.0.lock().unwrap().retain(|id, (peer, l)| {
            l.retain(|(since, _)| !now.until(since.plus(IDLE)).is_zero());
            !l.is_empty() && members.get(id) == Some(peer)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PublicKey;
    use crate::transport::{BoxFut, Request, Response, TransportError};
    use std::sync::Arc;

    /// It is open while somebody has it.
    struct Open(#[allow(dead_code)] Arc<()>);

    impl Channel for Open {
        fn call<'a>(&'a mut self, _: &'a Request, _: Duration) -> BoxFut<'a, Result<Response, TransportError>> {
            Box::pin(async { Ok(Response::Probe(true)) })
        }
    }

    #[test]
    fn it_loses_those_of_who_is_not_the_same_any_more() {
        let peer = |key: u8, at: &str| Peer { address: at.into(), key: PublicKey([key; 32]) };
        let (k, open) = (Kept::default(), Arc::new(()));
        let left = || Arc::strong_count(&open) - 1;
        let fill = |n: usize| (0..n).for_each(|_| k.keep(2, peer(1, "a"), Box::new(Open(open.clone()))));

        fill(MOST + 3);
        assert_eq!(left(), MOST, "few of each node");
        assert!(k.take(3, &peer(1, "a")).is_none());
        drop(k.take(2, &peer(1, "a")).unwrap());
        assert_eq!(left(), MOST - 1);

        // Another key, or another address.
        assert!(k.take(2, &peer(9, "a")).is_none() && left() == 0);
        fill(2);
        assert!(k.take(2, &peer(1, "b")).is_none() && left() == 0);
        // One that was in use when the key changed does not come back.
        k.keep(2, peer(9, "a"), Box::new(Open(open.clone())));
        fill(1);
        assert_eq!(left(), 1);
        k.forget(2);

        // It was taken out, or its key was changed, and nobody asks it anything.
        fill(2);
        k.tidy(&[(2, peer(1, "a"))].into());
        assert_eq!(left(), 2);
        k.tidy(&[(3, peer(1, "a"))].into());
        assert_eq!(left(), 0);
        fill(2);
        k.tidy(&[(2, peer(9, "a"))].into());
        assert_eq!(left(), 0);

        // Idle, and also if nothing tidied them.
        fill(2);
        k.tidy_at(&[(2, peer(1, "a"))].into(), now().plus(IDLE + Duration::from_secs(1)));
        assert_eq!(left(), 0);
        fill(1);
        assert!(k.take_at(2, &peer(1, "a"), now().plus(IDLE + Duration::from_secs(1))).is_none() && left() == 0);
        fill(2);
        k.forget(2);
        assert_eq!(left(), 0);
    }
}
