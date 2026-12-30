//! The connections that the cards of the machines and containers may have open at once.
//!
//! What was asked is only kept in memory: the kernel goes on counting whatever happens to this process, and the
//! program that runs the machines asks for it again at least once a minute.

#[path = "../../oxhive-supervisor/src/shared/connections.rs"]
mod wall;

use crate::engine::Engine;
use crate::host::Host;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Instant;
pub use wall::{Have, LEAST, MOST};

pub const TABLE: &str = "oxhive_count";
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const HOOKS: [&str; 2] = ["forward", "input"];

/// How it goes for a card.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Connections {
    /// At most, at once.
    pub limit: u32,
    /// Those that did not begin because of it, since the card was made.
    pub refused: u64,
    /// Seconds since the last one was seen. Nothing if there was none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ago: Option<u64>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Part {
    Networks,
    Outside,
}

#[derive(Default)]
struct Known {
    networks: BTreeMap<String, u32>,
    outside: BTreeMap<String, u32>,
    /// How many were refused, and when that number last grew.
    seen: BTreeMap<String, (u64, Option<Instant>)>,
    said: Option<String>,
}

impl Known {
    fn want(&self) -> BTreeMap<String, u32> {
        // On the bridges of the node nothing is followed until a network of ours needs it, and it is not begun for this.
        if self.networks.is_empty() { BTreeMap::new() } else { self.networks.iter().chain(&self.outside).map(|(c, l)| (c.clone(), *l)).collect() }
    }

    fn saw(&mut self, card: &str, refused: u64) -> Option<Instant> {
        let had = self.seen.entry(card.to_string()).or_insert((refused, None));
        // It starts again from nothing when somebody deletes the table.
        if refused > had.0 {
            had.1 = Some(Instant::now());
        }
        had.0 = refused;
        had.1
    }
}

static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

impl<H: Host> Engine<H> {
    /// `cards` are all those of that part, with the limit that was chosen for each one. Nothing is said of them if it cannot
    /// be done: they work all the same.
    pub(crate) fn count(&self, part: Part, cards: &[(String, Option<u32>)]) -> BTreeMap<String, Connections> {
        let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        let known = known.get_or_insert_default();
        let usual = wall::usual(wall::room());
        let all: BTreeMap<_, _> = cards.iter().map(|(c, l)| (c.clone(), l.unwrap_or(usual).clamp(LEAST, MOST))).collect();
        *(if part == Part::Networks { &mut known.networks } else { &mut known.outside }) = all.clone();
        let want = known.want();
        known.seen.retain(|c, _| want.contains_key(c));
        let have = match self.host.count(&want) {
            Ok(h) => h,
            Err(e) => {
                let e = e.to_string();
                if known.said.as_ref() != Some(&e) {
                    eprintln!("WARNING: the connections of the machines have no limit: {e}");
                }
                known.said = Some(e);
                return BTreeMap::new();
            }
        };
        known.said = None;
        all.into_iter().filter(|(c, _)| want.contains_key(c)).map(|(c, limit)| {
            let refused = have.refused(&c);
            let ago = known.saw(&c, refused).map(|t| t.elapsed().as_secs());
            (c, Connections { limit, refused, ago })
        }).collect()
    }

    /// Another program deleted the table.
    #[cfg(target_os = "linux")]
    pub(crate) fn count_again(&self) {
        let known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        let Some(want) = known.as_ref().map(Known::want).filter(|w| !w.is_empty()) else { return };
        if matches!(crate::tables::there(crate::tables::BRIDGE, TABLE), Ok(None))
            && let Err(e) = self.host.count(&want)
        {
            eprintln!("WARNING: the connections of the machines have no limit now: {e}");
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn settle(want: &BTreeMap<String, u32>) -> crate::error::Result<Have> {
    let nft = |args: &[&str], input: &str| crate::host::linux::exec("nft", args, input).map_err(|e| e.to_string());
    wall::settle(nft, "bridge", TABLE, want, &HOOKS).map_err(crate::error::Error::internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_told_when_the_limit_is_reached_and_not_before() {
        let mut k = Known { outside: [("oxe1".to_string(), 500)].into(), ..Known::default() };
        assert!(k.want().is_empty(), "nothing is followed only for this");
        k.networks.insert("oxt1".into(), 1000);
        assert_eq!(k.want().len(), 2);
        // What was refused before this process began is not of now.
        assert_eq!(k.saw("oxt1", 5), None);
        assert_eq!(k.saw("oxt1", 5), None);
        assert!(k.saw("oxt1", 6).is_some() && k.saw("oxt1", 6).is_some());
        assert!(k.saw("oxt1", 0).is_some(), "it is still known when it was");
    }
}
