//! The groups of the firewall only have machines that are there.
//!
//! A rule for one that does not exist does nothing, and one made later with that number would be let in without
//! anybody deciding it. So nobody writes one, and those of a machine that is gone are taken out. `oxhive-net` does
//! that when it is told which ones there are; here it is written down.

use super::*;
use crate::networks::Net;

/// Takes a machine, its name if it is known, and the groups where it was.
pub type Left = Arc<dyn Fn(u32, Option<String>, Vec<String>) + Send + Sync>;

#[derive(Default)]
pub(super) struct Known {
    /// Those there were the last time, with their names, because later nobody else knows them.
    names: BTreeMap<u32, Option<String>>,
    /// Those that end, also if there was no time to see them before.
    ended: BTreeMap<u32, String>,
    /// Whether the groups have not changed since.
    pub(super) settled: bool,
}

/// Each group with those that it has.
fn members(state: &Value) -> impl Iterator<Item = (&str, &str)> {
    let groups = state["intent"]["groups"].as_array().into_iter().flatten();
    groups.flat_map(|g| {
        let name = g["name"].as_str().unwrap_or_default();
        g["vms"].as_array().into_iter().flatten().filter_map(move |v| Some((name, v.as_str()?)))
    })
}

/// The number of `vm-100`, written in the only way that a card has it.
fn number(member: &str) -> Option<u32> {
    let id: u32 = member.strip_prefix("vm-")?.parse().ok()?;
    (format!("vm-{id}") == member).then_some(id)
}

/// Those that nobody has, except where they already were: they are about to be taken out, and meanwhile the rest of
/// the networks can be changed.
fn strangers(intent: &Value, here: &BTreeSet<u32>, state: &Value) -> Vec<String> {
    let new = json!({ "intent": intent });
    let by_hand = |vm: &str| !vm.starts_with("vm-") && state["ports"].as_array().into_iter().flatten().any(|p| p["vm"] == vm);
    let unknown = members(&new).filter(|(_, vm)| !number(vm).is_some_and(|id| here.contains(&id)) && !by_hand(vm));
    unknown.filter(|m| !members(state).any(|had| had == *m)).map(|(group, vm)| match number(vm) {
        Some(id) => format!("Group {group} has machine {id}, and there is none with that number on this node: make it first"),
        None => format!("Group {group} has {vm:?}, which is not a machine of this node. They are written like vm-100"),
    }).collect()
}

impl Manager {
    fn numbers(&self) -> BTreeSet<u32> {
        self.entries().iter().map(|e| e.vm().id).chain(self.arriving().iter().map(|v| v.id)).chain(self.box_ids()).collect()
    }

    /// Refuses networks where some group has a machine that is not here.
    pub(crate) async fn check_groups(&self, net: &Net, intent: &Value) -> Result<()> {
        if strangers(intent, &self.numbers(), &Value::Null).is_empty() {
            return Ok(());
        }
        let state = net.call("GET", "/v1/vm/state", &Value::Null, 15).await?;
        let wrong = strangers(intent, &self.numbers(), &state);
        if wrong.is_empty() { Ok(()) } else { Err(Error::bad(wrong.join(". "))) }
    }

    /// Only once, before anything starts.
    pub fn on_left(&self, f: Left) {
        let _ = self.ports.on_left.set(f);
    }

    /// The groups may be others: they are looked at again soon.
    pub(crate) fn networks_changed(&self) {
        self.ports.rewritten();
    }

    /// The machines that are about to be taken out of their groups, because they are not `here`.
    pub(super) async fn leaving(&self, net: &Net, here: &BTreeSet<u32>) -> Result<BTreeMap<u32, Vec<String>>> {
        {
            let known = self.ports.members.lock().unwrap();
            if known.settled && known.names.keys().chain(known.ended.keys()).all(|id| here.contains(id)) {
                return Ok(BTreeMap::new());
            }
        }
        let state = net.call("GET", "/v1/vm/state", &Value::Null, 15).await?;
        let mut out = BTreeMap::<u32, Vec<String>>::new();
        for (group, id) in members(&state).filter_map(|(g, vm)| Some((g, number(vm)?))).filter(|(_, id)| !here.contains(id)) {
            out.entry(id).or_default().push(group.into());
        }
        Ok(out)
    }

    /// Before it is taken off the list.
    pub(super) fn is_ending(&self, id: u32) {
        if let Some(name) = self.name_of(id) {
            self.ports.members.lock().unwrap().ended.insert(id, name);
        }
    }

    /// Once they are out.
    pub(super) async fn left_groups_told(&self, left: BTreeMap<u32, Vec<String>>, here: BTreeSet<u32>, asked: u64) {
        let names: BTreeMap<_, _> = here.iter().map(|id| (*id, self.name_of(*id))).collect();
        let before = {
            let mut known = self.ports.members.lock().unwrap();
            known.settled = self.ports.still(asked);
            let mut before = std::mem::replace(&mut known.names, names);
            let (still, gone): (BTreeMap<_, _>, BTreeMap<_, _>) = std::mem::take(&mut known.ended).into_iter().partition(|(id, _)| here.contains(id));
            known.ended = still;
            before.extend(gone.into_iter().map(|(id, name)| (id, Some(name))));
            before
        };
        let Some(tell) = self.ports.on_left.get().cloned().filter(|_| !left.is_empty()) else { return };
        let done = tokio::task::spawn_blocking(move || left.into_iter().for_each(|(id, groups)| tell(id, before.get(&id).cloned().flatten(), groups))).await;
        if let Err(e) = done {
            eprintln!("Warning: what machines were taken out of their groups could not be written down: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_machine_that_is_there_can_be_put_in_a_group() {
        let intent = |vms: &[&str]| json!({ "groups": [{ "name": "db", "vms": vms }] });
        let state = json!({ "intent": intent(&["vm-7"]), "ports": [{ "vm": "router" }, { "vm": "vm-9" }] });
        let here = [100, 101].into();
        let wrong = |vms: &[&str]| strangers(&intent(vms), &here, &state);
        assert_eq!(wrong(&["vm-100", "vm-101", "router"]), Vec::<String>::new());
        assert_eq!(wrong(&["vm-7"]), Vec::<String>::new(), "it was there already, and goes away by itself");
        assert_eq!(wrong(&["vm-100", "vm-555"]), ["Group db has machine 555, and there is none with that number on this node: make it first"]);
        assert_eq!(wrong(&["vm-9"]).len(), 1, "what is left of a card is not a machine");
        for bad in ["web", "vm-0100", "vm-+100", "vm-", "100"] {
            assert!(wrong(&[bad])[0].contains(&format!("{bad:?}")), "{bad}");
        }
        assert!(strangers(&json!({ "groups": [{ "name": "web", "vms": ["vm-7"] }] }), &here, &state).len() == 1, "in another group it is new");
        assert!(strangers(&json!({ "groups": 3 }), &here, &state).is_empty(), "the module says what is wrong with it");
    }
}
