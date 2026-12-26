//! Gives the decisions their clock, their disk and their network.

use crate::clock;
use crate::core::{Action, Core, Done, Reply};
use crate::driver::{Ask, Driver, Failure};
use crate::past::Past;
use crate::shared::{Say, Shared};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

pub struct Ha {
    core: Mutex<Core>,
    /// When they stopped, and where it is kept.
    pub past: Mutex<Past>,
    kept: Option<PathBuf>,
    shared: Arc<dyn Shared>,
    driver: Arc<dyn Driver>,
}

/// As people see it. No deadline is measured with it.
pub fn unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Ha {
    pub fn new(core: Core, shared: Arc<dyn Shared>, driver: Arc<dyn Driver>) -> Arc<Self> {
        Self::with_past(core, shared, driver, None)
    }

    pub fn with_past(core: Core, shared: Arc<dyn Shared>, driver: Arc<dyn Driver>, kept: Option<PathBuf>) -> Arc<Self> {
        let past = kept.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| Past::read(&t)).unwrap_or_default();
        Arc::new(Self { core: Mutex::new(core), past: Mutex::new(past), kept, shared, driver })
    }

    /// It never holds up the decisions: if it cannot be saved, it is only forgotten sooner.
    fn remember(&self) {
        let all = self.core().glance(clock::now());
        let new = self.past.lock().unwrap_or_else(|e| e.into_inner()).look(all, unix());
        if let Some((text, file)) = new.zip(self.kept.clone()) {
            tokio::task::spawn_blocking(move || {
                let tmp = file.with_extension("tmp");
                let _ = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &file));
            });
        }
    }

    pub fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().expect("a decision failed halfway: the process has to start again")
    }

    /// Never ends. Every question goes on its own, so a slow answer holds up nothing else.
    pub async fn run(self: Arc<Self>) {
        let (tx, mut rx) = mpsc::unbounded_channel::<Done>();
        let mut looked = 0;
        loop {
            if clock::now() >= looked + 1_000 {
                looked = clock::now();
                self.remember();
            }
            let done = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await.ok().flatten();
            let (actions, said) = {
                let mut core = self.core();
                (core.step(clock::now(), done), std::mem::take(&mut core.said))
            };
            said.iter().for_each(|line| eprintln!("{line}"));
            let (renewals, actions): (Vec<_>, Vec<_>) = actions.into_iter().partition(|a| matches!(a, Action::Shared(Say::Renew { .. })));
            if !renewals.is_empty() {
                let (this, tx) = (self.clone(), tx.clone());
                tokio::spawn(async move {
                    let leases: Vec<_> = renewals.iter().filter_map(|a| if let Action::Shared(Say::Renew { lease, epoch }) = a { Some((lease.clone(), *epoch)) } else { None }).collect();
                    let sent = clock::now();
                    for (action, r) in renewals.into_iter().zip(this.shared.renew(&leases).await) {
                        let _ = tx.send(Done { action, sent, reply: Reply::Shared(r) });
                    }
                });
            }
            for action in actions {
                let why = if let Action::Driver(Ask::Stop { id, .. }) = &action { self.core().why_it_ends(*id, clock::now()) } else { String::new() };
                let (this, tx) = (self.clone(), tx.clone());
                tokio::spawn(async move {
                    let sent = clock::now();
                    let reply = match &action {
                        Action::Shared(s) => Reply::Shared(this.shared.call(s).await),
                        Action::Driver(a) => Reply::Driver(this.driver.call_because(a, &why).await),
                    };
                    let _ = tx.send(Done { action, sent, reply });
                });
            }
        }
    }

    /// Sends a change that a person asked for.
    pub async fn write(&self, say: Say) -> Result<(), Failure> {
        self.shared.call(&say).await.map(|_| ())
    }
}
