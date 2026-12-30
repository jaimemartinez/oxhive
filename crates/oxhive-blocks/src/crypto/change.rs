// Spec: docs/engine-specs/LUKS.md
//! Changes of the passwords of a disk. The order of the writes is in `slots`.

use super::cipher::Key;
use super::luks::{Header, SLOTS};
use super::secret;
use super::course::Stop;
use super::slots::Place;
use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// A new password. No: one goes away.
    active: bool,
    slot: Option<usize>,
    old: Option<String>,
    new: Option<String>,
    milliseconds: Option<u64>,
}

/// What a person can ask for. The first one has to be there.
pub const OPTIONS: [&str; 5] = ["state", "keyslot", "old-secret", "new-secret", "iter-time"];

fn number(name: &str, text: Option<String>) -> Result<Option<u64>> {
    text.map(|t| t.parse().map_err(|_| Error::invalid(format!("Parameter '{name}' expects a number")))).transpose()
}

impl Change {
    /// `get` gives each option by its name.
    pub fn read(get: &dyn Fn(&str) -> Option<String>) -> Result<Self> {
        let active = match get("state").ok_or(Error::invalid("Parameter 'state' is missing"))?.as_str() {
            "active" => true,
            "inactive" => false,
            other => return Err(Error::invalid(format!("Parameter 'state' does not accept value '{other}'"))),
        };
        let (old, new, milliseconds) = (get("old-secret"), get("new-secret"), number("iter-time", get("iter-time"))?);
        let slot = number("keyslot", get("keyslot"))?;
        let no = |text: &str| Err(Error::invalid(text));
        match active {
            true if new.is_none() => return no("'new-secret' is required to activate a keyslot"),
            true if old.is_some() => return no("'old-secret' must not be given when activating keyslots"),
            false if new.is_some() => return no("'new-secret' must not be given when erasing keyslots"),
            false if milliseconds.is_some() => return no("'iter-time' must not be given when erasing keyslots"),
            _ => {}
        }
        if let Some(n) = slot
            && n >= SLOTS as u64
        {
            // -1 is shown as others show it.
            let n = if n > i64::MAX as u64 { u64::from(n as u32) } else { n };
            return Err(Error::invalid(format!("Invalid keyslot {n} specified, must be between 0 and {}", SLOTS - 1)));
        }
        Ok(Self { active, slot: slot.map(|n| n as usize), old, new, milliseconds })
    }

    /// `force`: also what leaves the disk without any password. Even so, one that is changed for another is never lost. If it is stopped, the disk is as after
    /// a power cut: some password opens it.
    pub(super) fn apply(&self, h: &mut Header, p: &Place, key: &Key, force: bool, stop: &Stop) -> Result<()> {
        if self.active { self.add(h, p, key, force, stop) } else { self.erase(h, p, force, stop) }
    }

    fn add(&self, h: &mut Header, p: &Place, key: &Key, force: bool, stop: &Stop) -> Result<()> {
        let password = secret::password(self.new.as_deref().unwrap_or_default())?;
        let time = self.milliseconds.unwrap_or(2000);
        let free = |h: &Header, not: Option<usize>| (0..SLOTS).find(|&i| !h.slots[i].active && Some(i) != not);
        let slot = match self.slot {
            Some(slot) => slot,
            None => free(h, None).ok_or(Error::invalid("Can't add a keyslot - all keyslots are in use"))?,
        };
        if !h.slots[slot].active || !force {
            return h.add(p, slot, key, &password, time, stop);
        }
        // Before anything goes away.
        h.takes(slot, time)?;
        // While that one is written, the new password is in another, or an old one is left.
        let alone = h.slots.iter().filter(|s| s.active).count() == 1;
        let other = free(h, Some(slot)).filter(|_| alone);
        if let Some(other) = other {
            h.add(p, other, key, &password, time, stop)?;
        }
        h.erase(p, slot)?;
        h.add(p, slot, key, &password, time, stop)?;
        other.map_or(Ok(()), |other| h.erase(p, other))
    }

    fn erase(&self, h: &mut Header, p: &Place, force: bool, stop: &Stop) -> Result<()> {
        let active = h.slots.iter().filter(|s| s.active).count();
        let old = self.old.as_deref().map(secret::password).transpose()?;
        let opened = old.map(|old| h.opens(p, self.slot, &old, stop)).transpose()?;
        let Some(slot) = self.slot else {
            let Some(all) = opened else {
                return Err(Error::invalid("To erase keyslot(s), either explicit keyslot index or the password currently contained in them must be given"));
            };
            if all.is_empty() {
                return Err(Error::invalid("No keyslots match given (old) password for erase operation"));
            }
            if all.len() == active && !force {
                return Err(Error::invalid(
                    "All the active keyslots match the (old) password that was given and erasing them will erase all the data in the image irreversibly - \
                     refusing operation",
                ));
            }
            return all.into_iter().try_for_each(|slot| h.erase(p, slot));
        };
        if opened.is_some_and(|all| all.is_empty()) {
            return Err(Error::invalid(format!("Given keyslot {slot} doesn't contain the given old password for erase operation")));
        }
        if !force && !h.slots[slot].active {
            return Err(Error::invalid(format!("Given keyslot {slot} is already erased (inactive) ")));
        }
        if !force && active == 1 {
            return Err(Error::invalid(format!(
                "Attempt to erase the only active keyslot {slot} which will erase all the data in the image irreversibly - refusing operation"
            )));
        }
        h.erase(p, slot)
    }
}
