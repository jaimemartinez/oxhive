//! Our tables of the firewall stay there whatever another program does with its own.
//!
//! Restarting the service `nftables`, or loading another firewall, empties all of it. Where the kernel can
//! (Linux 6.9, and nftables 1.1 to write it), the filter of the networks belongs to this process: nobody else
//! can change it, emptying the rest passes over it, and it stays when this process ends. Everywhere, the kernel
//! tells at once when something is deleted, and it is put back.

use crate::rules::TABLE;
use std::collections::BTreeSet;
use std::fmt::Write;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

const FAMILIES: [&str; 2] = ["bridge", "inet"];

/// The same rules, written for a kernel that keeps tables. One that is already kept cannot be added again as
/// one that is not, so it is deleted without that. `keep`: it has to stay when its owner ends.
pub fn dress(text: &str, keep: bool) -> String {
    let mut out = String::new();
    'line: for l in text.lines() {
        for f in FAMILIES {
            if l == format!("add table {f} {TABLE}") {
                continue 'line;
            }
            if l == format!("delete table {f} {TABLE}") {
                let _ = writeln!(out, "destroy table {f} {TABLE}");
                continue 'line;
            }
        }
        out.push_str(l);
        out.push('\n');
        if keep && FAMILIES.iter().any(|f| l == format!("table {f} {TABLE} {{")) {
            out.push_str("\tflags persist;\n");
        }
    }
    out
}

/// What `nft list table` writes, without whose the table is: that is decided again each time.
pub fn plain(dump: &str) -> String {
    let (mut out, mut first) = (String::new(), false);
    for l in dump.lines() {
        if std::mem::take(&mut first) && l.trim_start().starts_with("flags ") {
            continue;
        }
        let head = l.starts_with("table ").then(|| l.split_once('{')).flatten();
        first = head.is_some();
        match head {
            Some((h, _)) => out.push_str(&format!("{h}{{\n")),
            None => out.push_str(&format!("{l}\n")),
        }
    }
    out
}

/// The other tables that there have to be now, and how many times one of them was missed.
static OTHERS: Mutex<(BTreeSet<&'static str>, u64)> = Mutex::new((BTreeSet::new(), 0));
static MISSED: Condvar = Condvar::new();

/// Whether that table has to be there from now on.
pub(crate) fn expect(table: &'static str, there: bool) {
    let mut o = OTHERS.lock().unwrap_or_else(|e| e.into_inner());
    if there { o.0.insert(table) } else { o.0.remove(table) };
}

pub(crate) fn missed() -> u64 {
    OTHERS.lock().unwrap_or_else(|e| e.into_inner()).1
}

/// Waits that long, or until a table is missed again.
pub(crate) fn nap(known: u64, most: Duration) {
    let o = OTHERS.lock().unwrap_or_else(|e| e.into_inner());
    drop(MISSED.wait_timeout_while(o, most, |o| o.1 == known));
}

#[cfg(target_os = "linux")]
pub use linux::{let_go, watch};
#[cfg(target_os = "linux")]
pub(crate) use linux::load;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::compile::compile;
    use crate::engine::Engine;
    use crate::error::Result;
    use crate::host::Host;
    use crate::host::linux::{exec, filter};
    use crate::plan::{Filter, Step};
    use crate::tables::{self, BRIDGE, Heard, Hold, INET, Notices, OWNED, PERSISTS};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, OnceLock};
    use std::time::Instant;

    /// How often it looks whether somebody else wants to change the filter.
    const TICK: Duration = Duration::from_millis(250);
    /// What another process waits for this one to let go of the filter.
    const LETS_GO: Duration = Duration::from_secs(5);

    static HELD: Mutex<Option<Hold>> = Mutex::new(None);
    static ENDING: AtomicBool = AtomicBool::new(false);

    /// nftables and the kernel know of tables that stay when their owner ends.
    fn can_keep() -> bool {
        static CAN: OnceLock<bool> = OnceLock::new();
        *CAN.get_or_init(|| exec("nft", &["-c", "-f", "-"], "destroy table inet oxhive_try\ntable inet oxhive_try {\n\tflags persist;\n}\n").is_ok())
    }

    fn held() -> bool {
        HELD.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    fn release() {
        HELD.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    fn families() -> [(u8, &'static str); 2] {
        [(BRIDGE, TABLE), (INET, TABLE)]
    }

    /// Loads the filter, whoever has it now.
    pub(crate) fn load(text: &str) -> Result<()> {
        release();
        let text = if can_keep() { dress(text, !ENDING.load(Ordering::SeqCst)) } else { text.to_string() };
        // Of the service, if this is another process: it sees that somebody changes the networks, and lets go of it.
        let owned = || families().iter().any(|(f, n)| matches!(tables::there(*f, n), Ok(Some(x)) if x & OWNED != 0));
        once_free(owned, || exec("nft", &["-f", "-"], &text).map(drop))
    }

    /// Does it, again and again while it belongs to somebody. That is asked before each try: whoever has it may let go of it just after one.
    fn once_free(owned: impl Fn() -> bool, mut change: impl FnMut() -> Result<()>) -> Result<()> {
        let start = Instant::now();
        loop {
            let was = owned();
            let done = change();
            if done.is_ok() || !was || start.elapsed() > LETS_GO {
                return done;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_change_waits_until_the_filter_is_let_go_of() {
        let (has, tries) = (std::cell::Cell::new(true), std::cell::Cell::new(0));
        let no = || Err(crate::error::Error::Unsupported("no".into()));
        // It is let go of right after the first try, which could not.
        let change = || {
            tries.set(tries.get() + 1);
            if has.replace(false) { no() } else { Ok(()) }
        };
        assert!(once_free(|| has.get(), change).is_ok());
        assert_eq!(tries.get(), 2);
        // What fails for another reason is not tried again.
        tries.set(0);
        assert!(once_free(|| false, || { tries.set(tries.get() + 1); no() }).is_err());
        assert_eq!(tries.get(), 1);
    }

    /// The tables of a filter.
    fn of(f: &Filter) -> Vec<(u8, &'static str)> {
        let has = |family: &str| f.counts.keys().any(|k| k.starts_with(family));
        [has("bridge/").then_some((BRIDGE, TABLE)), has("inet/").then_some((INET, TABLE))].into_iter().flatten().collect()
    }

    struct Guard<H> {
        engine: Arc<Engine<H>>,
        /// Something was deleted from it, and it is not known yet whether it is right.
        look: bool,
        said: Option<Instant>,
        could: bool,
        /// Another program changed it: it is not touched nor taken, until something is deleted from it again.
        theirs: bool,
    }

    impl<H: Host> Guard<H> {
        fn say(&mut self, what: &str) {
            // Whoever deletes it again and again is told of once a minute.
            if self.said.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                self.said = Some(Instant::now());
                eprintln!("WARNING: {what}");
            }
        }

        fn step(&mut self) -> Result<()> {
            let _lock = if self.look {
                release();
                self.engine.lock()?
            } else {
                match self.engine.lock_now()? {
                    Some(l) => l,
                    None => {
                        // Whoever changes the networks has to be able to.
                        release();
                        return Ok(());
                    }
                }
            };
            if ENDING.load(Ordering::SeqCst) {
                return Ok(());
            }
            let pending = self.engine.changing();
            if !self.look && (held() || pending || self.theirs || !can_keep() || !self.could) {
                if pending {
                    // Another process may undo it.
                    release();
                }
                return Ok(());
            }
            if pending && self.engine.halfway()? {
                return Ok(());
            }
            let Some(saved) = self.engine.in_effect()? else {
                self.look = false;
                return Ok(());
            };
            let Some(want) = compile(&saved.desired, &self.engine.node)?.state.filter else {
                self.look = false;
                return Ok(());
            };
            let tables = of(&want);
            let mut flags = vec![];
            for (f, n) in &tables {
                flags.push(tables::there(*f, n)?);
            }
            let gone = flags.contains(&None);
            if gone && !self.look {
                // It was never put: that is not for this one to do.
                return Ok(());
            }
            let wrong = gone || self.look && {
                let (now, foreign) = filter()?;
                self.theirs = foreign;
                if foreign {
                    self.look = false;
                    self.say("the filter of the networks was changed by another program, and is not touched");
                    return Ok(());
                }
                now.is_none_or(|n| n != want)
            };
            if wrong {
                self.theirs = false;
                self.engine.host.run(&[Step::LoadFilter(want.clone())])?;
                self.say("another program deleted the filter of the networks. It is there again");
            }
            self.look = false;
            if pending || !self.could || !can_keep() {
                return Ok(());
            }
            // Made by an earlier version, or by another process that could not.
            if !wrong && flags.iter().any(|f| f.is_some_and(|f| f & PERSISTS == 0)) {
                self.engine.host.run(&[Step::LoadFilter(want)])?;
            }
            match Hold::take(&tables) {
                Ok(h) => *HELD.lock().unwrap_or_else(|e| e.into_inner()) = Some(h),
                Err(e) => {
                    self.could = false;
                    eprintln!("WARNING: this kernel does not let the filter of the networks belong to Oxhive ({e}). If another program deletes it, it is put back at once");
                }
            }
            Ok(())
        }
    }

    fn miss() {
        let mut o = OTHERS.lock().unwrap_or_else(|e| e.into_inner());
        if o.0.iter().any(|t| matches!(tables::there(INET, t), Ok(None))) {
            o.1 += 1;
            MISSED.notify_all();
        }
    }

    pub fn watch<H: Host + 'static>(engine: Arc<Engine<H>>) {
        std::thread::spawn(move || {
            let mut notices = None;
            let mut g = Guard { engine, look: false, said: None, could: true, theirs: false };
            let mut trouble = String::new();
            loop {
                if notices.is_none() {
                    notices = Notices::open(TICK).inspect_err(|e| g.say(&format!("the kernel does not tell when the filter of the networks is deleted: {e}"))).ok();
                }
                let heard = match notices.as_mut().map(Notices::next) {
                    Some(Ok(h)) => h,
                    other => {
                        if other.is_some() {
                            notices = None;
                        }
                        std::thread::sleep(TICK);
                        Heard::Nothing
                    }
                };
                if ENDING.load(Ordering::SeqCst) {
                    return;
                }
                let about = |t: &str| match &heard {
                    Heard::Nothing => false,
                    Heard::Lost => true,
                    Heard::Less(all) => all.contains(t),
                };
                g.look |= about(TABLE);
                if let Err(e) = g.step() {
                    let e = e.to_string();
                    if e != trouble {
                        eprintln!("WARNING: could not look after the filter of the networks: {e}");
                    }
                    trouble = e;
                    std::thread::sleep(TICK);
                } else {
                    trouble.clear();
                }
                if heard != Heard::Nothing {
                    miss();
                    g.engine.count_again();
                }
            }
        });
    }

    /// At the end of the service, leaves the filter as every version writes it, so that an earlier one can
    /// follow. It is changed in one step and nothing is let through meanwhile.
    pub fn let_go<H: Host>(engine: &Engine<H>) {
        let done = (|| {
            let _lock = engine.lock()?;
            ENDING.store(true, Ordering::SeqCst);
            release();
            let kept = families().iter().any(|(f, n)| matches!(tables::there(*f, n), Ok(Some(x)) if x & PERSISTS != 0));
            if kept
                && let Some(s) = engine.in_effect()?
                && let Some(f) = compile(&s.desired, &engine.node)?.state.filter
            {
                engine.host.run(&[Step::LoadFilter(f)])?;
            }
            Result::Ok(())
        })();
        if let Err(e) = done {
            eprintln!("WARNING: the filter of the networks stays as this version writes it: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::RESET;

    #[test]
    fn the_same_rules_for_a_kernel_that_keeps_them() {
        let body = "table bridge oxhive_net {\n\tchain h_1 {\n\t}\n}\ntable inet oxhive_net {\n\tchain in {\n\t\ttype filter hook input priority 0; policy accept;\n\t}\n}\n";
        let t = dress(&format!("{RESET}{body}"), true);
        assert!(t.starts_with("destroy table bridge oxhive_net\ndestroy table inet oxhive_net\ntable bridge oxhive_net {\n\tflags persist;\n\tchain h_1 {"), "{t}");
        assert_eq!(t.matches("flags persist;").count(), 2);
        assert_eq!(dress(&format!("{RESET}{body}"), false), format!("destroy table bridge oxhive_net\ndestroy table inet oxhive_net\n{body}"));
        assert_eq!(dress(RESET, true), "destroy table bridge oxhive_net\ndestroy table inet oxhive_net\n");
    }

    #[test]
    fn whose_it_is_is_not_part_of_what_is_put_back() {
        let set = "\tset s {\n\t\ttype ct_id\n\t\tflags dynamic\n\t}\n";
        assert_eq!(plain(&format!("table inet oxhive_net {{ # progname oxhive-net\n\tflags owner,persist\n\n{set}}}\n")), format!("table inet oxhive_net {{\n\n{set}}}\n"));
        let same = format!("table inet oxhive_net {{\n{set}}}\n");
        assert_eq!(plain(&same), same);
    }

    #[test]
    fn who_waits_is_told_of_what_is_missed() {
        let start = std::time::Instant::now();
        nap(missed().wrapping_sub(1), Duration::from_secs(5));
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
