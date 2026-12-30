//! Who has one machine because it was given to them, and not because they have all of them: that is of
//! each node and does not travel, so a machine that goes to another one may leave them behind.

use super::*;
use crate::access::{CATALOGUE, Of, What};
use serde::{Deserialize, Serialize};

/// What is told to another node of each one. Their name means nothing there: another person may have it. In the shared
/// copy of a machine it is `sealed`, because a user name is often an address and others read that folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Holder {
    pub name: String,
    /// Made from their company account, the only thing that is the same on every node. `None` without one.
    pub who: Option<String>,
    /// Only what they would not have without it being given to them.
    pub may: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Holders {
    pub people: Vec<Holder>,
    /// Whose access tokens name it. A token is only good on its node.
    pub tokens: Vec<String>,
    /// How many rules of the company accounts and of the directory name it.
    pub rules: usize,
}

/// What the folder says instead of a name. Whoever has the name can tell that it is of that one.
pub fn sealed(uid: &str, name: &str) -> String {
    digest(&json!([uid, name]).to_string())[..32].into()
}

impl Holders {
    pub fn sealed(mut self, uid: &str) -> Self {
        self.people.iter_mut().map(|p| &mut p.name).chain(&mut self.tokens).for_each(|n| *n = sealed(uid, n));
        self
    }

    pub fn some(self) -> Option<Self> {
        (!self.is_empty()).then_some(self)
    }

    pub fn is_empty(&self) -> bool {
        self.people.is_empty() && self.tokens.is_empty() && self.rules == 0
    }
}

fn who(u: &User) -> Option<String> {
    u.company.as_ref().map(|c| digest(&json!([c.issuer, c.subject]).to_string()))
}

fn may(r: &Rights, vm: u32) -> BTreeSet<String> {
    let has = CATALOGUE.iter().filter(|a| a.of == Of::Machine && r.may(a.permission, What::Machine(vm)));
    has.filter_map(|a| json!(a.permission).as_str().map(Into::into)).collect()
}

fn without(a: &Access, vm: u32) -> Access {
    let mut a = a.clone();
    a.forget(vm);
    a
}

impl Auth {
    pub fn holders(&self, vm: u32) -> Holders {
        let rules = self.oidc.listing(vm) + self.directory.listing(vm);
        let s = self.state();
        let table = s.table.clone().unwrap_or_default();
        let mut none = table.clone();
        none.forget_vm(vm);
        let mut out = Holders { rules, ..Default::default() };
        for (name, u) in s.users.iter().filter(|(_, u)| !u.disabled) {
            let all = may(&none.rights(name, &without(&u.access, vm)), vm);
            let given: BTreeSet<_> = may(&table.rights(name, &u.access), vm).difference(&all).cloned().collect();
            if !given.is_empty() {
                out.people.push(Holder { name: name.clone(), who: who(u), may: given });
            }
            if u.tokens.iter().any(|t| t.expires.is_none_or(|e| e > now()) && t.access.vms.as_ref().is_some_and(|l| l.contains(&vm))) {
                out.tokens.push(name.clone());
            }
        }
        out
    }

    /// The name that somebody of another node has in this one.
    pub fn named_here(&self, h: &Holder) -> Option<String> {
        let s = self.state();
        s.users.iter().find(|(_, u)| h.who.is_some() && who(u) == h.who).map(|(n, _)| n.clone())
    }

    /// Which of those of another node lose something of what they had. With `tags`, on the day that the machine comes
    /// as a new one that is accepted for them; without it, as things are now.
    pub fn left_behind(&self, those: &[Holder], vm: u32, tags: Option<&[String]>) -> Vec<String> {
        let s = self.state();
        let mut table = s.table.clone().unwrap_or_default();
        if let Some(tags) = tags {
            table.forget_vm(vm);
            table.accept(vm, tags);
        }
        let has = |h: &Holder| {
            let Some((name, u)) = h.who.as_ref().and_then(|w| s.users.iter().find(|(_, u)| !u.disabled && who(u).as_ref() == Some(w))) else { return false };
            let access = if tags.is_some() { without(&u.access, vm) } else { u.access.clone() };
            h.may.is_subset(&may(&table.rights(name, &access), vm))
        };
        those.iter().filter(|h| !has(h)).map(|h| h.name.clone()).collect()
    }
}
