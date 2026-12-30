//! Changes that are only made if the machine is still as whoever asks for them saw it. For those
//! who decide first and ask later, such as `oxhive apply` and the settings in the page.

use super::{Entry, Manager};
use crate::error::{Error, Result};
use crate::model::{Settings, Vm};
use axum::{extract::Request, middleware::Next, response::Response};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::sync::Arc;

pub const CHANGED_SINCE: &str = "The machine was changed in the meantime: look at it again";

tokio::task_local! {
    static SEEN: Cell<Option<String>>;
    static LOOKED: Cell<Option<String>>;
}

pub const SOMEBODY: &str = "Somebody changed this in the meantime: look at it again";

/// Keeps the `?revision=` of a request for what is replaced whole and is not a machine. Whoever writes it asks `still`.
pub async fn looked(req: Request, next: Next) -> Response {
    let revision = req.uri().query().and_then(|q| q.split('&').find_map(|p| p.strip_prefix("revision="))).map(str::to_owned);
    LOOKED.scope(Cell::new(revision), next.run(req)).await
}

fn taken() -> Cell<Option<String>> {
    Cell::new(LOOKED.try_with(Cell::take).ok().flatten())
}

/// What goes on in another task, or in another thread, takes it along.
pub fn along<F: Future>(work: F) -> impl Future<Output = F::Output> {
    LOOKED.scope(taken(), work)
}

pub fn along_here<T>(work: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let revision = taken();
    move || LOOKED.sync_scope(revision, work)
}

/// As if `work` came in a request with that revision.
#[cfg(test)]
pub async fn with<F: Future>(revision: &str, work: F) -> F::Output {
    LOOKED.scope(Cell::new(Some(revision.into())), work).await
}

/// Whether whoever asks said what they had in front.
pub fn has_looked() -> bool {
    LOOKED.try_with(|r| {
        let said = r.take();
        let yes = said.is_some();
        r.set(said);
        yes
    }).unwrap_or(false)
}

/// Fails if whoever asks had something else in front. To be called where nobody else can write it any more, with what
/// its revision was made of.
pub fn still(now: &impl Serialize) -> Result<()> {
    match LOOKED.try_with(Cell::take).ok().flatten() {
        Some(seen) if seen != mark(now) => Err(Error::conflict(SOMEBODY)),
        _ => Ok(()),
    }
}

/// Runs `work` with the revision that it expects, if any. It is checked where nobody else can
/// change the machine any more, and not only when the request arrives.
pub async fn seen<T>(revision: Option<String>, work: impl Future<Output = T>) -> T {
    SEEN.scope(Cell::new(revision), work).await
}

/// Changes whenever the configuration does; not with the state or the use of the machine.
pub(super) fn revision(vm: &Vm) -> String {
    // It gets another by itself when it starts, and nobody has it in front.
    mark(&Vm { generation: None, ..vm.clone() })
}

/// The same of anything else.
pub(crate) fn mark(what: &impl Serialize) -> String {
    let hash = Sha256::digest(serde_json::to_vec(what).expect("a configuration is always serialisable"));
    hash[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// The settings that somebody who changes them has in front: with `waits`, those that it will have from its
/// next start, if some wait for it. The name and what counts at once are always those of now.
pub(super) fn in_front(vm: &Vm, waits: bool) -> Settings {
    match &vm.next {
        Some(next) if waits => next.with_labels_of(&vm.settings),
        _ => vm.settings.clone(),
    }
}

impl Entry {
    /// To be called with `op` held. Only the first time: from then on it is what is being done that changes it.
    pub(super) fn require_seen(&self) -> Result<()> {
        match SEEN.try_with(Cell::take).ok().flatten() {
            Some(seen) if seen != revision(&self.vm()) => Err(Error::conflict(CHANGED_SINCE)),
            _ => Ok(()),
        }
    }
}

/// While it exists, nobody else can ask for a machine that is the only one with that name.
pub struct NameHeld(Arc<Manager>, String);

impl Drop for NameHeld {
    fn drop(&mut self) {
        self.0.names.lock().unwrap().remove(&self.1);
    }
}

impl Manager {
    /// What there is now for whoever changes its settings, and its revision. `waits`: what cannot change while
    /// it runs may wait for its next start.
    pub fn in_front(&self, id: u32, waits: bool) -> Result<(Settings, String)> {
        let e = self.entry(id)?;
        let vm = e.vm();
        let on = e.runtime().is_some() || e.is_suspended();
        Ok((in_front(&vm, waits && on), revision(&vm)))
    }

    /// Names may be repeated; this is for those who tell machines apart by them.
    pub fn hold_name(self: &Arc<Self>, name: &str) -> Result<NameHeld> {
        let mut names = self.names.lock().unwrap();
        if names.contains(name) {
            return Err(Error::conflict(format!("A machine called {name} is being created")));
        }
        if self.entries().iter().any(|e| e.vm.read().unwrap().settings.name == name) {
            return Err(Error::conflict(format!("There is already a machine called {name}")));
        }
        names.insert(name.into());
        Ok(NameHeld(self.clone(), name.into()))
    }
}
