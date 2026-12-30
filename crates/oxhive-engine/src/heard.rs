// Own
//! What is heard of the guest, of its processors and of its devices, on its way to whoever does something about it.
use oxhive_engine_net::socket::Address;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::Sender;

/// What the guest asks for, or what happened to it.
#[derive(Debug)]
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub enum What {
    Restart,
    PowerOff,
    /// The guest has put its clock so many seconds ahead of that of the machine.
    Date(i64),
    /// The guest did not say in time that it goes on.
    Watchdog,
    /// It starts again too, but hardly any guest does it on purpose. With the registers.
    TripleFault(String),
    /// With what it left written, as in Hyper-V.
    Crashed(Option<[u64; 5]>),
    /// It has crashed, and it looks after it itself.
    CrashLoaded,
    /// It has turned itself off and says so.
    Down,
    /// It is over, and this is the number with which the program ends.
    End(u8),
    /// It cannot go on, and why.
    Broken(String),
    /// The same, and of no processor: a restart does not mend it.
    NoMemory(String),
    /// An error of a drive: which one, whether it was writing, whether it has no room left and what the system said. It waits for somebody to say what to do.
    Drive(Trouble),
    /// Somebody came to a net, or nobody is there any more: which net, and who.
    Net(String, Option<Address>),
    /// The guest let go what is in some places, or a device is gone and its drive has not ended yet: `Engine` knows which.
    Gone,
}

#[derive(Debug)]
pub struct Trouble {
    pub drive: String,
    pub writing: bool,
    pub full: bool,
    pub text: String,
}

/// The way to whoever does what is asked for.
#[derive(Clone)]
pub struct Heard {
    to: Sender<(u64, What)>,
    /// How many times the machine has started again. Each thing goes with the one that it was said in.
    pub at: Arc<AtomicU64>,
    waiting: Arc<AtomicUsize>,
}

/// How many may wait. A guest says things quicker than they are done.
const MOST: usize = 1000;

impl Heard {
    pub fn new(to: Sender<(u64, What)>) -> Heard {
        Heard { to, at: Arc::default(), waiting: Arc::default() }
    }
    /// It never waits: it is called by the processors, and with the locks of the devices held. What a guest can say without rest is lost if there are too many before it.
    pub fn say(&self, what: What) {
        let before = self.waiting.fetch_add(1, SeqCst);
        let again = matches!(what, What::Restart | What::PowerOff | What::Watchdog | What::Crashed(_) | What::CrashLoaded | What::Down | What::End(_));
        if again && before >= MOST || self.to.send((self.at.load(SeqCst), what)).is_err() {
            self.waiting.fetch_sub(1, SeqCst);
        }
    }
    /// Something was said and is not done yet. If the machine is stopped nothing more comes from its processors.
    pub fn waits(&self) -> bool {
        self.waiting.load(SeqCst) != 0
    }
    /// Whoever takes one from the other end has this until it is done with it.
    pub fn one(&self) -> One {
        One(self.waiting.clone())
    }
}

pub struct One(Arc<AtomicUsize>);
impl Drop for One {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guest_that_says_things_without_rest_fills_nothing() {
        let (to, said) = std::sync::mpsc::channel();
        let heard = Heard::new(to);
        for _ in 0..5 * MOST {
            heard.say(What::CrashLoaded);
            heard.say(What::Watchdog);
        }
        // What nobody says twice is not lost.
        heard.say(What::Broken("it".into()));
        let all: Vec<_> = said.try_iter().inspect(|_| drop(heard.one())).collect();
        assert!(all.len() == MOST + 1 && matches!(all.last(), Some((0, What::Broken(_)))));
        assert!(!heard.waits());
        heard.say(What::Watchdog);
        assert!(heard.waits());
        assert!(matches!(said.try_recv(), Ok((0, What::Watchdog))));
    }
}
