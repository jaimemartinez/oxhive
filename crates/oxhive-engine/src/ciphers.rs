// Spec: docs/engine-specs/virtio-crypto.md
//! Who ciphers for a guest that has the card for it: `-object cryptodev-backend-builtin`, what is told of it, and what it has done.
use crate::engine::Engine;
use oxhive_engine_base::{Machine, Slot};
use oxhive_engine_crypto::pace::Most;
use oxhive_engine_crypto::{Counts, Crypto};
use oxhive_engine_talk::json::{Json, Object, object, text, whole};
use oxhive_engine_talk::objects::{self, Property};
use oxhive_engine_talk::people::Own;
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub const KIND: &str = "cryptodev-backend-builtin";
/// In the order in which they are told: what is done with one key, and with two.
const SERVICES: [&str; 2] = ["akcipher", "cipher"];
const BYTES: &str = "throttle-bps";
const OPERATIONS: &str = "throttle-ops";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Backend {
    most: Mutex<Most>,
    /// What it did for all the cards that had it.
    counts: Arc<Counts>,
    /// Only while a card has it.
    now: Mutex<Option<Crypto>>,
}
impl Backend {
    fn new(a: &Object) -> Result<Backend, Fault> {
        match whole::<u32>(a, "queues") {
            None | Some(1) => {}
            Some(0) => return Err(format!("Property '{KIND}.queues' doesn't take value '0'").into()),
            Some(_) => return Err("Only support one queue in cryptodev-builtin backend".into()),
        }
        let most = Most { bytes: whole(a, BYTES).unwrap_or(0), operations: whole(a, OPERATIONS).unwrap_or(0) };
        Ok(Backend { most: Mutex::new(most), counts: Arc::default(), now: Mutex::new(None) })
    }
}
impl objects::Object for Backend {
    fn kind(&self) -> &str {
        KIND
    }
    fn properties(&self) -> Vec<Property> {
        [("queues", "uint32"), (BYTES, "uint64"), (OPERATIONS, "uint64")].map(|(name, kind)| Property::new(name, kind)).into()
    }
    fn get(&self, name: &str) -> Result<Json, Fault> {
        let most = *lock(&self.most);
        Ok(match name {
            BYTES => most.bytes.into(),
            OPERATIONS => most.operations.into(),
            _ => 1.into(),
        })
    }
    fn set(&self, name: &str, value: &Json) -> Result<(), Fault> {
        let mut most = lock(&self.most);
        let place = match name {
            BYTES => &mut most.bytes,
            OPERATIONS => &mut most.operations,
            _ => return Err(format!("Property '{KIND}.{name}' is not writable").into()),
        };
        *place = match value {
            Json::Uint(n) => *n,
            Json::Int(n) if *n >= 0 => *n as u64,
            _ => return Err(format!("Invalid parameter type for '{name}', expected: uint64").into()),
        };
        if let Some(c) = &*lock(&self.now) {
            c.set_most(*most);
        }
        Ok(())
    }
}

/// All that there are, by their names.
#[derive(Default)]
pub struct Ciphers(Mutex<BTreeMap<String, Arc<Backend>>>);
impl Ciphers {
    pub fn make(a: &Object) -> Result<Arc<Backend>, Fault> {
        Backend::new(a).map(Arc::new)
    }
    pub fn add(&self, id: &str, one: Arc<Backend>) {
        lock(&self.0).insert(id.into(), one);
    }
    pub fn remove(&self, id: &str) {
        lock(&self.0).remove(id);
    }
    pub fn has(&self, id: &str) -> bool {
        lock(&self.0).contains_key(id)
    }
    /// From now on it ciphers for that card, that has nobody else.
    pub fn join(&self, id: &str, machine: &Arc<Machine>, slot: &Arc<Slot>) -> Result<(), String> {
        let one = lock(&self.0).get(id).cloned().ok_or("'cryptodev' parameter expects a valid object")?;
        // With the lock of the limits, or one that is changed meanwhile would be lost.
        let most = lock(&one.most);
        let made = Crypto::new(*most, one.counts.clone()).map_err(|e| format!("{id}: {e}"))?;
        made.join(machine, slot);
        *lock(&one.now) = Some(made);
        Ok(())
    }
    pub fn leave(&self, id: &str) {
        if let Some(one) = lock(&self.0).get(id) {
            lock(&one.now).take();
        }
    }
    fn all(&self) -> Vec<(String, Arc<Backend>)> {
        lock(&self.0).iter().map(|(id, one)| (id.clone(), one.clone())).collect()
    }
}

/// What is counted, in its order: the name and the figure.
fn figures(c: &Counts) -> Vec<(String, u64)> {
    let sym = c.sym.iter().zip(["sym-encrypt", "sym-decrypt"]);
    let asym = c.asym.iter().zip(["asym-encrypt", "asym-decrypt", "asym-sign", "asym-verify"]);
    sym.chain(asym).flat_map(|((ops, bytes), name)| [(format!("{name}-ops"), ops.load(Relaxed)), (format!("{name}-bytes"), bytes.load(Relaxed))]).collect()
}

fn stats(e: &Engine, a: &Object) -> Result<Json, Fault> {
    let target = text(a, "target");
    if target != "cryptodev" {
        return Err(format!("the figures of the target '{target}' are not there yet").into());
    }
    // Without a list all are wanted; with one, those of this provider, and of them those that are named.
    let mut names: Option<Vec<&str>> = None;
    if let Some(all) = a.get("providers").and_then(Json::list) {
        let Some(one) = all.iter().find(|p| p.get("provider").and_then(Json::text) == Some("cryptodev")) else { return Ok(Json::List(Vec::new())) };
        names = one.get("names").and_then(Json::list).map(|n| n.iter().filter_map(Json::text).collect());
    }
    let one = |(id, b): (String, Arc<Backend>)| {
        let all = figures(&b.counts).into_iter().filter(|(name, _)| names.as_ref().is_none_or(|n| n.contains(&name.as_str())));
        let all: Vec<Json> = all.map(|(name, n)| object([("name", name.into()), ("value", n.into())])).collect();
        (!all.is_empty()).then(|| object([("provider", "cryptodev".into()), ("qom-path", format!("/objects/{id}").into()), ("stats", Json::List(all))]))
    };
    Ok(Json::List(e.ciphers.all().into_iter().filter_map(one).collect()))
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::new(orders::QUERY_CRYPTODEV, |e, _| {
        let client = || object([("queue", 0.into()), ("type", "builtin".into())]);
        let service = || Json::List(SERVICES.map(Json::from).into());
        Ok(Json::List(e.ciphers.all().into_iter().map(|(id, _)| object([("id", id.into()), ("service", service()), ("client", Json::List(vec![client()]))])).collect()))
    }),
    Order::lacking(orders::QUERY_STATS, "only the figures of who ciphers are there", stats),
    Order::lacking(orders::QUERY_STATS_SCHEMAS, "only the figures of who ciphers are there", |_, a| {
        if a.get("provider").and_then(Json::text).is_some_and(|p| p != "cryptodev") {
            return Ok(Json::List(Vec::new()));
        }
        let one = |(name, _): (String, u64)| {
            let unit = name.ends_with("-bytes").then(|| ("unit", "bytes".into()));
            object([("name", name.into()), ("type", "cumulative".into())].into_iter().chain(unit).chain([("exponent", 0.into())]))
        };
        let all = figures(&Counts::default()).into_iter().map(one).collect();
        Ok(Json::List(vec![object([("provider", "cryptodev".into()), ("target", "cryptodev".into()), ("stats", Json::List(all))])]))
    }),
];
pub const OWN: Own<Engine> = ("info cryptodev", |e, _, _| Ok(e.ciphers.all().iter().map(|(id, _)| format!("{id}: service=[{}]\n    queue 0: type=builtin\n", SERVICES.join("|"))).collect()));

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_talk::objects::Object as _;

    fn made(all: &[(&str, u64)]) -> Result<Backend, String> {
        Backend::new(&all.iter().map(|(k, v)| (*k, (*v).into())).collect()).map_err(|f| f.text)
    }

    #[test]
    fn its_limits_are_read_and_changed() {
        let b = made(&[("queues", 1), (OPERATIONS, 10)]).unwrap();
        assert_eq!((b.get(OPERATIONS).unwrap(), b.get(BYTES).unwrap(), b.get("queues").unwrap()), (10u64.into(), 0u64.into(), 1.into()));
        b.set(BYTES, &5u64.into()).unwrap();
        assert_eq!(*lock(&b.most), Most { bytes: 5, operations: 10 });
        assert!(b.set(BYTES, &(-1).into()).is_err() && b.set("queues", &2.into()).is_err());
        assert_eq!(made(&[("queues", 0)]).err().unwrap(), "Property 'cryptodev-backend-builtin.queues' doesn't take value '0'");
        assert!(made(&[("queues", 2)]).is_err());
    }

    #[test]
    fn twelve_figures_with_their_names() {
        let c = Counts::default();
        c.asym[3].1.store(7, Relaxed);
        let all = figures(&c);
        assert_eq!((all.len(), &all[0].0[..], &all[11]), (12, "sym-encrypt-ops", &("asym-verify-bytes".to_string(), 7)));
    }
}
