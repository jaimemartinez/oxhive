//! Rules that go with a machine to another node. They are sent once the machine already works there,
//! and as many times as needed: until they are answered for, what they leave behind says so.
//!
//! With whose permission a rule works is decided by the node that receives it, which only knows
//! somebody of another node by their company account. The same name is not the same person.

use super::*;
use crate::nodes::Peer;

/// A machine that has gone, and whose rules have not been answered for yet.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Leaving {
    pub(super) id: u32,
    /// Of each rule, the moment up to which nothing is done any more to this machine.
    rules: BTreeMap<String, u64>,
}

/// Something that a rule here said when the machine was between the two nodes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Owed {
    pub(super) rule: String,
    pub(super) uid: String,
    pub(super) at: u64,
    pub(super) act: Act,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Person {
    issuer: String,
    subject: String,
}

/// A rule on its way, only for one machine. What it does not know could change what it does.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Carried {
    id: String,
    name: String,
    who: Person,
    when: When,
    zone: String,
    cut_minutes: Option<u32>,
    paused: bool,
    skip: Option<u64>,
    since: u64,
    /// What it last said about the machine.
    word: Option<(u64, Act)>,
}

/// What is asked to the other node, before and after the move.
#[derive(Debug, Serialize, Deserialize)]
pub(in crate::manager) struct Parcel {
    vm: u32,
    uid: String,
    /// Each one is read apart: one that is not understood does not take the others with it.
    rules: Vec<Value>,
    #[serde(default)]
    hand: Option<u64>,
    /// The machine is there, so they are to be kept.
    #[serde(default)]
    pub(in crate::manager) take: bool,
}

/// How it went for each rule: nothing if it goes, or why not.
type Verdicts = Vec<Option<String>>;

impl Parcel {
    pub(in crate::manager) fn is_of(&self, vm: &Vm) -> bool {
        self.vm == vm.id && vm.identity.as_ref() == Some(&self.uid)
    }
}

/// What is waiting for its turn, as long as this lives.
pub(super) struct Mark<'a>(&'a Actions, (String, String));

impl Drop for Mark<'_> {
    fn drop(&mut self) {
        self.0.waiting.lock().unwrap().remove(&self.1);
    }
}

impl Actions {
    pub(super) fn mark(&self, rule: &str, uid: &str, at: u64) -> Mark<'_> {
        let key = (rule.to_string(), uid.to_string());
        self.waiting.lock().unwrap().insert(key.clone(), at);
        Mark(self, key)
    }
}

impl Rule {
    fn is_like(&self, o: &Rule) -> bool {
        (&self.owner, &self.when, &self.zone, self.cut_minutes, self.paused, self.skip) == (&o.owner, &o.when, &o.zone, o.cut_minutes, o.paused, o.skip)
    }
}

impl Manager {
    /// The rules that work on this machine now.
    fn rules_over<'a>(&self, rules: &'a Rules, people: &People, uid: &str, vm: &Vm) -> Vec<(&'a String, &'a Rule)> {
        let over = |r: &Rule| match &r.on {
            Target::Machines(all) => all.contains_key(uid),
            Target::Tag(t) => vm.settings.tags.contains(t),
            Target::All => false,
        };
        // Those that wait for an event are of their node, and it is said that they stay.
        rules.iter().filter(|(_, r)| r.then.is_none()).filter(|(_, r)| over(r) && r.stopped(people).is_none() && r.rights(people).is_some_and(|x| handles(x, vm.id))).collect()
    }

    /// Of some rules, those that can be sent, and those that cannot because of who made them.
    fn wrap(&self, uid: &str, vm: u32, rules: Vec<(&String, &Rule, u64)>, done: &Done) -> (Parcel, Vec<String>, Vec<String>) {
        let (mut sent, mut ids, mut not) = (vec![], vec![], vec![]);
        for (id, r, since) in rules {
            if r.is_end() {
                not.push(id.clone());
                continue;
            }
            let person = r.owner.as_ref().and_then(|o| self.actions.people.get()?.company_of(o));
            let Some((issuer, subject)) = person else {
                not.push(id.clone());
                continue;
            };
            let word = done.words.get(uid).filter(|w| w.rule == *id).map(|w| (w.at, w.act));
            let c = Carried { id: id.clone(), name: r.name.clone(), who: Person { issuer, subject }, when: r.when.clone(), zone: r.zone.clone(), cut_minutes: r.cut_minutes, paused: r.paused, skip: r.skip, since, word };
            sent.push(json!(c));
            ids.push(id.clone());
        }
        (Parcel { vm, uid: uid.into(), rules: sent, hand: done.hands.get(uid).copied(), take: false }, ids, not)
    }

    /// What the move would take away from this machine, for whoever is about to move it.
    pub(in crate::manager) async fn actions_lost(&self, vm: &Vm, peer: &Peer) -> Vec<String> {
        const ALONE: &str = "whoever made them has no company account, and nodes do not know each other's users by another way";
        let Some(uid) = &vm.identity else { return vec![] };
        let (Ok(rules), Ok(done)) = (self.action_rules(), self.actions_done()) else { return vec![] };
        if rules.is_empty() {
            return vec![];
        }
        let people = self.people_of(&rules);
        let now = now();
        let over = self.rules_over(&rules, &people, uid, vm).into_iter().filter(|(_, r)| Zone::named(&r.zone).is_ok_and(|z| r.when.next(&z, now).is_some()));
        let (parcel, ids, not) = self.wrap(uid, vm.id, over.map(|(id, r)| (id, r, now)).collect(), &done);
        let say = |id: &String, why: &str| format!("These hours stop working, and nothing starts or stops it at them: {} ({}). The reason is that {why}", rules[id].when.words(), rules[id].zone);
        let mut lost: Vec<String> = not.iter().map(|id| say(id, if rules[id].is_end() { "the end of a machine stays in the node whose catalogue it came from" } else { ALONE })).collect();
        lost.extend(self.reactions_lost(&rules, uid, vm, &people));
        if !ids.is_empty() {
            match self.ask_about_actions(peer, &parcel).await {
                Ok(v) => lost.extend(ids.iter().zip(v).filter_map(|(id, no)| Some(say(id, &format!("on {} {}", peer.name, no?))))),
                Err(e) => lost.extend(ids.iter().map(|id| say(id, &format!("{e:#}")))),
            }
        }
        lost
    }

    /// The machine is already on the other node: what each rule still had to do goes with it.
    pub(in crate::manager) fn actions_leave(&self, vm: &Vm) {
        let Some(uid) = vm.identity.as_ref().filter(|_| self.data.join(RULES).exists()) else { return };
        let noted = self.action_rules().map_err(Error::from).and_then(|rules| {
            let people = self.people_of(&rules);
            let ids: Vec<String> = self.rules_over(&rules, &people, uid, vm).into_iter().map(|r| r.0.clone()).collect();
            self.change_actions(|_, done| {
                if ids.is_empty() || done.leaving.contains_key(uid) {
                    return Ok(());
                }
                let waiting = self.actions.waiting.lock().unwrap();
                let since = |id: &String| match waiting.get(&(id.clone(), uid.clone())) {
                    Some(at) => at - 1,
                    None => done.rules.get(id).map_or_else(now, |t| t.taken),
                };
                let rules = ids.iter().map(|id| (id.clone(), since(id))).collect();
                done.leaving.insert(uid.clone(), Leaving { id: vm.id, rules });
                Ok(())
            })
        });
        if let Err(e) = noted {
            eprintln!("Warning: the scheduled actions of machine {} do not go with it: {}", vm.id, e.message);
        }
    }

    /// Sends them. Fails only if it has to be tried again.
    pub(in crate::manager) async fn actions_follow(&self, vm: &Vm, peer: &Peer) -> anyhow::Result<()> {
        let Some(uid) = vm.identity.as_ref().filter(|_| self.data.join(DONE).exists()) else { return Ok(()) };
        // With a damaged file nothing is done here either, and the machine is no longer of this node.
        let (Ok(rules), Ok(done)) = (self.action_rules(), self.actions_done()) else { return Ok(()) };
        let Some(gone) = done.leaving.get(uid) else { return Ok(()) };
        // As they are now: somebody may have changed one or taken it away.
        let left = gone.rules.iter().filter_map(|(id, since)| Some((id, rules.get(id)?, *since))).collect();
        let (mut parcel, ids, _) = self.wrap(uid, vm.id, left, &done);
        parcel.take = true;
        let verdicts = if ids.is_empty() { vec![] } else {
            match self.ask_about_actions(peer, &parcel).await {
                Ok(v) => v,
                Err(e) if e.is::<Older>() => vec![Some(e.to_string()); ids.len()],
                Err(e) => return Err(e),
            }
        };
        let went: BTreeSet<&String> = ids.iter().zip(&verdicts).filter(|(_, no)| no.is_none()).map(|(id, _)| id).collect();
        self.actions.went.lock().unwrap().insert(uid.clone(), went.iter().map(|id| id.to_string()).collect());
        self.change_actions(|rules, done| {
            for id in went {
                let Some(r) = rules.get_mut(id) else { continue };
                if let Target::Machines(all) = &mut r.on {
                    all.remove(uid);
                    if all.is_empty() {
                        rules.remove(id);
                        done.rules.remove(id);
                    }
                }
            }
            done.leaving.remove(uid);
            done.words.remove(uid);
            done.hands.remove(uid);
            Ok(())
        }).map_err(|e| anyhow::anyhow!(e.message))
    }

    /// Whether a rule went with a machine that is not here any more; nothing if that is not known yet.
    pub(super) fn has_gone_with(&self, rule: &str, uid: &str) -> Option<bool> {
        if self.actions_done().is_ok_and(|d| d.leaving.contains_key(uid)) {
            return None;
        }
        Some(self.actions.went.lock().unwrap().get(uid).is_some_and(|w| w.contains(rule)))
    }

    // ---- At the node that receives them ----

    /// `here`: the machine came from whoever asks, and is ours already.
    pub(in crate::manager) fn receive_actions(&self, p: &Parcel, here: bool) -> Result<Vec<Option<String>>> {
        if p.take && !here {
            return Err(Error::conflict("That machine did not come from that node"));
        }
        if p.rules.len() > MOST_RULES {
            return Err(Error::bad("Those are too many rules"));
        }
        let known = self.action_rules()?.values().filter(|r| !r.is_end()).count();
        self.actions_done()?;
        let now = now();
        let read: Vec<(std::result::Result<Rule, String>, Option<Carried>)> = p.rules.iter().map(|v| match serde_json::from_value::<Carried>(v.clone()) {
            Ok(c) => (self.settle_owner(&c, p.vm).and_then(|owner| if known >= MOST_RULES { Err("there are too many rules already".into()) } else { Ok(owner) }).map(|owner| {
                let on = Target::Machines([(p.uid.clone(), Known { id: p.vm, name: String::new() })].into());
                Rule { name: c.name.clone(), owner: Some(owner), on, when: c.when.clone(), zone: c.zone.clone(), cut_minutes: c.cut_minutes, paused: c.paused, skip: c.skip, then: None }
            }), Some(c)),
            Err(_) => (Err("its Oxhive does not understand that rule".into()), None),
        }).collect();
        if p.take {
            let vm = self.entry(p.vm)?.vm();
            self.change_actions(|rules, done| {
                for (r, c) in &read {
                    let (Ok(r), Some(c)) = (r, c) else { continue };
                    let mut r = r.clone();
                    if let Target::Machines(all) = &mut r.on {
                        all.values_mut().for_each(|k| k.name = vm.settings.name.clone());
                    }
                    self.join_rule(rules, done, c, r, &vm, now);
                }
                if let Some(h) = p.hand {
                    let mine = done.hands.entry(p.uid.clone()).or_default();
                    *mine = h.min(now).max(*mine);
                }
                Ok(())
            })?;
        }
        Ok(read.into_iter().map(|(r, _)| r.err()).collect())
    }

    /// Who it is here, if they may do here what the rule does.
    fn settle_owner(&self, c: &Carried, vm: u32) -> std::result::Result<String, String> {
        c.when.check().map_err(|e| e.message)?;
        if matches!(c.when, When::End { .. }) {
            return Err("the end of a machine does not go to another node".into());
        }
        if c.when.event().is_some() {
            return Err("rules that wait for something to happen stay in their node".into());
        }
        if c.name.is_empty() || c.name.chars().count() > 60 || c.name.chars().any(char::is_control) || c.id.is_empty() || c.id.len() > 64 || c.cut_minutes.is_some_and(|m| !(1..=120).contains(&m)) {
            return Err("that rule is not valid".into());
        }
        Zone::named(&c.zone)?;
        let auth = self.actions.people.get().ok_or("there are no users")?;
        let name = auth.known_as(&c.who.issuer, &c.who.subject).ok_or("nobody has the company account of whoever made it")?;
        match auth.standing(&name) {
            Standing::Has(r) if handles(&r, vm) => Ok(name),
            Standing::Has(_) => Err("whoever made it may not start or stop this machine".into()),
            _ => Err("the user of whoever made it is disabled".into()),
        }
    }

    /// Asked again after a cut, it changes nothing.
    fn join_rule(&self, rules: &mut Rules, done: &mut Done, c: &Carried, r: Rule, vm: &Vm, now: u64) {
        let Target::Machines(mine) = &r.on else { return };
        let Some((uid, known)) = mine.first_key_value().map(|(u, k)| (u.clone(), k.clone())) else { return };
        let covers = |o: &Rule| match &o.on {
            Target::Machines(all) => all.contains_key(&uid),
            Target::Tag(t) => vm.settings.tags.contains(t),
            Target::All => false,
        };
        let since = c.since.min(now);
        let same = rules.iter().find(|(id, o)| o.is_like(&r) && (**id == c.id || covers(o)) && (covers(o) || matches!(o.on, Target::Machines(_)))).map(|(id, _)| id.clone());
        let id = match same {
            Some(id) => {
                let o = rules.get_mut(&id).expect("just found");
                let new = match &mut o.on {
                    Target::Machines(all) => all.insert(uid.clone(), known).is_none(),
                    // It may have been here for a moment already. A restart leaves no trace, so it is not risked twice.
                    _ => !done.words.contains_key(&uid) && !done.hands.contains_key(&uid),
                };
                // The rule may have said something while the machine was on its way.
                let taken = done.rules.entry(id.clone()).or_insert_with(|| Track { taken: now, ..Default::default() }).taken;
                let late = Zone::named(&r.zone).ok().and_then(|z| r.when.last(&z, now)).filter(|e| new && !r.paused && e.at > since && e.at <= taken && r.skip != Some(e.at) && !(e.act == Restart && matches!(o.on, Target::Tag(_))));
                if let Some(e) = late {
                    done.owed.push(Owed { rule: id.clone(), uid: uid.clone(), at: e.at, act: e.act });
                }
                id
            }
            None => {
                let id = if rules.contains_key(&c.id) { format!("{}-{}", c.id, &uid[..uid.len().min(8)]) } else { c.id.clone() };
                rules.insert(id.clone(), r);
                done.rules.insert(id.clone(), Track { taken: since, ..Default::default() });
                id
            }
        };
        if let Some((at, act)) = c.word {
            done.words.entry(uid).or_insert(Word { at: at.min(now), act, rule: id });
        }
    }
}

/// The other node has a version without scheduled actions.
#[derive(Debug)]
pub(in crate::manager) struct Older(pub(in crate::manager) String);

impl std::fmt::Display for Older {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "the Oxhive of {} is older and does not take them", self.0)
    }
}

impl std::error::Error for Older {}

pub(in crate::manager) type Answer = Verdicts;
