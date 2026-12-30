// Own
// Spec: docs/engine-specs/virtio-net.md
//! Tells the networks where the cards of the machine are, so that their switches learn it: after a move, and with `announce-self`. It is said several times, each one later than the one before, because some may be lost.
use crate::nets::Nets;
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

/// How long until the second time, how much longer each one after it is, up to how much, and how many times in all.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Times {
    pub initial: Duration,
    pub step: Duration,
    pub max: Duration,
    pub rounds: u64,
}
impl Default for Times {
    fn default() -> Self {
        let ms = Duration::from_millis;
        Times { initial: ms(50), step: ms(100), max: ms(550), rounds: 5 }
    }
}
impl Times {
    /// What is waited after having said it so many times. Never nothing: it would be a loop without rest.
    fn after(&self, said: u64) -> Duration {
        let more = self.step.saturating_mul(u32::try_from(said.saturating_sub(1)).unwrap_or(u32::MAX));
        self.initial.saturating_add(more).min(self.max).max(Duration::from_millis(1))
    }
}

/// Those that are being told, by the name that they were given, and which one it is of those with that name.
#[derive(Default)]
struct Now {
    all: BTreeMap<String, u64>,
    next: u64,
}
#[derive(Clone, Default)]
pub struct Announces(Arc<(Mutex<Now>, Condvar)>);

impl Announces {
    /// Another one with the same name takes the place of the one before, and with no rounds it only ends it. `who`: only these cards.
    pub fn begin(&self, nets: &Nets, name: &str, times: Times, who: Option<Vec<String>>) -> Result<(), String> {
        let (now, changed) = &*self.0;
        let mut n = now.lock().unwrap_or_else(PoisonError::into_inner);
        n.all.remove(name);
        changed.notify_all();
        if times.rounds == 0 {
            return Ok(());
        }
        n.next += 1;
        let mine = n.next;
        let (all, nets, key) = (self.0.clone(), nets.weak(), name.to_string());
        let does = move || {
            for said in 1..=times.rounds {
                // Without the lock: the cards have theirs.
                let Some(nets) = nets.upgrade() else { break };
                Nets::of(nets).say_where(who.as_deref());
                if said == times.rounds {
                    break;
                }
                let n = all.0.lock().unwrap_or_else(PoisonError::into_inner);
                let (n, _) = all.1.wait_timeout_while(n, times.after(said), |n| n.all.get(&key) == Some(&mine)).unwrap_or_else(PoisonError::into_inner);
                if n.all.get(&key) != Some(&mine) {
                    return;
                }
            }
            let mut n = all.0.lock().unwrap_or_else(PoisonError::into_inner);
            if n.all.get(&key) == Some(&mine) {
                n.all.remove(&key);
            }
        };
        std::thread::Builder::new().name("announce".into()).spawn(does).map_err(|e| format!("could not begin to announce: {e}"))?;
        n.all.insert(name.into(), mine);
        Ok(())
    }
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.0.0.lock().unwrap().all.len()
    }
}

/// A question of RARP to all about its own address, of 60 bytes.
pub fn whereabouts(own: [u8; 6]) -> [u8; 60] {
    let mut b = [0; 60];
    b[..6].fill(0xff);
    b[6..12].copy_from_slice(&own);
    b[12..22].copy_from_slice(&[0x80, 0x35, 0, 1, 8, 0, 6, 4, 0, 3]);
    b[22..28].copy_from_slice(&own);
    b[32..38].copy_from_slice(&own);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_time_later_up_to_a_limit() {
        let all: Vec<u128> = (1..8).map(|n| Times::default().after(n).as_millis()).collect();
        assert_eq!(all, [50, 150, 250, 350, 450, 550, 550]);
        let none = Times { initial: Duration::ZERO, step: Duration::ZERO, max: Duration::ZERO, rounds: 1 };
        assert_eq!(none.after(u64::MAX), Duration::from_millis(1));
    }
}
