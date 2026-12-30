//! A node whose kernel does not tell which connections it has open: it is said, and not taken as if there were none.

use oxhive_net::Desired;
use oxhive_net::cards::Facts;
use oxhive_net::engine::{Engine, Options};
use oxhive_net::error::{Error, Result};
use oxhive_net::host::{Env, Host, Simulated};
use oxhive_net::plan::{NodeState, Step};
use oxhive_net::seen::{Asked, Open, Turn};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Mute(Simulated);

impl Host for Mute {
    fn read(&self, mine: &BTreeSet<String>) -> Result<(NodeState, Env)> {
        self.0.read(mine)
    }
    fn run(&self, steps: &[Step]) -> Result<()> {
        self.0.run(steps)
    }
    fn facts(&self, names: &BTreeSet<String>) -> BTreeMap<String, Facts> {
        self.0.facts(names)
    }
    fn see(&self, _: Option<&str>) -> Result<()> {
        Ok(())
    }
    fn sees(&self) -> bool {
        true
    }
    fn seen(&self) -> Result<String> {
        self.0.seen()
    }
    fn open(&self) -> Result<Vec<Open>> {
        Err(Error::Unsupported("the kernel does not know of this".into()))
    }
}

#[test]
fn a_kernel_that_does_not_tell_its_connections_is_not_one_without_any() {
    let dir = std::env::temp_dir().join(format!("oxhive-unseen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let e = Engine { host: Mute::default(), dir: dir.clone(), node: "a".into() };
    let d = Desired::from_json(r#"{ "nodes": [{ "name": "a", "ip": "0.0.0.0" }], "networks": [{ "name": "lan", "kind": { "local": { "node": "a" } }, "cidrs": ["10.0.0.0/24"] }] }"#).unwrap();
    e.apply(&d, &Options { accept_risk: true, always_confirm: false, confirm_secs: 60 }, &|_| Ok(())).unwrap();
    e.turn_seen(&Turn { network: "lan".into(), on: true }).unwrap();
    assert!(e.look_seen().unwrap(), "it notes the new ones all the same");
    let s = e.seen(&Asked { network: "lan".into() }).unwrap();
    assert!(s.days.len() == 1 && s.days[0].blind && s.lines.is_empty(), "{s:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}
