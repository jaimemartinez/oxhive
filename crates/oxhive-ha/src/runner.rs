//! Gives the decisions their clock, their disk and their network.

use crate::clock;
use crate::core::{Action, Core, Done, Reply};
use crate::driver::{Driver, Failure};
use crate::shared::{Say, Shared};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::mpsc;

pub struct Ha {
    core: Mutex<Core>,
    shared: Arc<dyn Shared>,
    driver: Arc<dyn Driver>,
}

impl Ha {
    pub fn new(core: Core, shared: Arc<dyn Shared>, driver: Arc<dyn Driver>) -> Arc<Self> {
        Arc::new(Self { core: Mutex::new(core), shared, driver })
    }

    pub fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().expect("a decision failed halfway: the process has to start again")
    }

    /// Never ends. Every question goes on its own, so a slow answer holds up nothing else.
    pub async fn run(self: Arc<Self>) {
        let (tx, mut rx) = mpsc::unbounded_channel::<Done>();
        loop {
            let done = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await.ok().flatten();
            let actions = self.core().step(clock::now(), done);
            for action in actions {
                let (this, tx) = (self.clone(), tx.clone());
                tokio::spawn(async move {
                    let sent = clock::now();
                    let reply = match &action {
                        Action::Shared(s) => Reply::Shared(this.shared.call(s).await),
                        Action::Driver(a) => Reply::Driver(this.driver.call(a).await),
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
