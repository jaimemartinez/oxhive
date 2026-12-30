// From: block/blkdebug.c
// Copyright (C) 2016-2017 Red Hat, Inc.
// Copyright (c) 2010 Kevin Wolf
// The whole notices are in NOTICES.md.
//! Faults on purpose, between a format and its file: errors at a moment that is chosen, and requests that stop until somebody lets them go.

use crate::again::Again;
use crate::bytes::{Bytes, Stretch, Zeros};
use crate::error::code::*;
use crate::options::{Child, Flat, Object};
use crate::{Error, Result};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// The moments that have a name. A format may never come to some of them.
const EVENTS: [&str; 48] = [
    "l1_update",
    "l1_grow_alloc_table",
    "l1_grow_write_table",
    "l1_grow_activate_table",
    "l2_load",
    "l2_update",
    "l2_update_compressed",
    "l2_alloc_cow_read",
    "l2_alloc_write",
    "read_aio",
    "read_backing_aio",
    "read_compressed",
    "write_aio",
    "write_compressed",
    "vmstate_load",
    "vmstate_save",
    "cow_read",
    "cow_write",
    "reftable_load",
    "reftable_grow",
    "reftable_update",
    "refblock_load",
    "refblock_update",
    "refblock_update_part",
    "refblock_alloc",
    "refblock_alloc_hookup",
    "refblock_alloc_write",
    "refblock_alloc_write_blocks",
    "refblock_alloc_write_table",
    "refblock_alloc_switch_table",
    "cluster_alloc",
    "cluster_alloc_bytes",
    "cluster_free",
    "flush_to_os",
    "flush_to_disk",
    "pwritev_rmw_head",
    "pwritev_rmw_after_head",
    "pwritev_rmw_tail",
    "pwritev_rmw_after_tail",
    "pwritev",
    "pwritev_zero",
    "pwritev_done",
    "empty_image_prepare",
    "l1_shrink_write_table",
    "l1_shrink_free_l2_clusters",
    "cor_write",
    "cluster_alloc_space",
    "none",
];

/// Kinds of requests, each one a bit.
const KINDS: [&str; 6] = ["read", "write", "write-zeroes", "discard", "flush", "block-status"];
pub(crate) const READ: u8 = 1;
pub(crate) const WRITE: u8 = 2;
pub(crate) const ZERO: u8 = 4;
pub(crate) const DISCARD: u8 = 8;
pub(crate) const FLUSH: u8 = 16;
pub(crate) const STATUS: u8 = 32;

#[derive(Clone, Debug)]
enum Action {
    Inject { kinds: u8, code: i32, once: bool, at: Option<u64>, delay: Duration },
    SetState(u64),
    Stop(String),
}

#[derive(Clone, Debug)]
struct Rule {
    id: u64,
    event: &'static str,
    /// 0: in any.
    state: u64,
    action: Action,
}

type Say = Box<dyn Fn(&str) + Send>;

#[derive(Default)]
struct State {
    state: u64,
    next: u64,
    /// The newest first.
    rules: Vec<Rule>,
    /// Those that give errors now, by their number, the newest first.
    active: Vec<u64>,
    /// Requests that are stopped: their number and the name of what stopped them.
    stopped: Vec<(u64, String)>,
    say: Option<Say>,
}

/// What the requests have to be like, for whoever divides them. 0: any.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Limits {
    pub align: u64,
    pub zero_align: u64,
    pub most_zeros: u64,
    pub discard_align: u64,
    pub most_discard: u64,
}

pub struct Debug {
    /// The options that it was made with.
    pub(crate) own: Object,
    pub(crate) limits: Limits,
    file: Arc<dyn Bytes>,
    state: Mutex<State>,
    changed: Condvar,
    /// Something was written through here, so that a flush has something to do.
    wrote: AtomicBool,
    /// Whoever opened it wants to wait for the drive.
    flushed: bool,
}

fn known(name: &str) -> Option<&'static str> {
    EVENTS.into_iter().find(|e| *e == name)
}

/// The options of one rule.
fn rule(mut o: Flat, inject: bool) -> Result<Rule> {
    let name = o.text("event")?.ok_or(Error::invalid("Missing event name for rule"))?;
    let bad = |v: &str| Error::invalid(format!("invalid parameter value: {v}"));
    let event = known(&name).ok_or_else(|| bad(&name))?;
    let state = o.number("state")?.unwrap_or(0);
    let action = if inject {
        let code = o.number("errno")?.map_or(EIO, |n| n as i32);
        let once = o.switch("once")?.unwrap_or(false);
        // An error always comes after the call here, so there is nothing to choose.
        o.switch("immediately")?;
        let delay = Duration::from_nanos(o.number("delay-ns")?.unwrap_or(0));
        let at = o.number("sector")?.filter(|&s| s != u64::MAX).map(|s| s.wrapping_mul(512));
        let kinds = match o.text("iotype")? {
            Some(k) => 1 << KINDS.iter().position(|n| *n == k).ok_or_else(|| bad(&k))?,
            None => READ | WRITE | ZERO | DISCARD | FLUSH,
        };
        Action::Inject { kinds, code, once, at, delay }
    } else {
        Action::SetState(o.number("new_state")?.unwrap_or(0))
    };
    match o.iter().next() {
        Some((key, _)) => Err(Error::invalid(format!("Invalid parameter '{key}'"))),
        None => Ok(Rule { id: 0, event, state, action }),
    }
}

/// Files with `[inject-error]`, and lines `key = "value"` below it.
fn read_config(text: &str, name: &str, out: &mut Vec<(bool, Flat)>) -> Result<()> {
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        let wrong = |what: &str| Error::invalid(format!("{name}:{}: {what}", n + 1));
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(group) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let kind = group.split_whitespace().next().unwrap_or_default();
            match kind {
                "inject-error" => out.push((true, Flat::new())),
                "set-state" => out.push((false, Flat::new())),
                _ => return Err(Error::invalid(format!("There is no option group '{kind}'"))),
            }
            continue;
        }
        let (key, value) = line.split_once('=').ok_or_else(|| wrong("parse error"))?;
        let value = value.trim().strip_prefix('"').and_then(|v| v.strip_suffix('"')).ok_or_else(|| wrong("parse error"))?;
        let (_, group) = out.last_mut().ok_or_else(|| wrong("no group defined"))?;
        group.set(key.trim(), value);
    }
    Ok(())
}

impl Debug {
    /// No: nobody asks it to wait for the drive, so that does not fail either.
    pub(crate) fn flushed(mut self, yes: bool) -> Self {
        self.flushed = yes;
        self
    }

    /// Something was written, or would have been by now in the original.
    pub(crate) fn wrote(&self) {
        self.wrote.store(true, Release);
    }

    /// Takes its own options out of `o`; the rest is what the caller does not know either.
    pub fn new(file: Arc<dyn Bytes>, o: &mut Flat) -> Result<Self> {
        let own = o.iter().map(|(k, v)| (k, v.clone())).collect();
        let mut found = Vec::new();
        if let Some(config) = o.text("config")? {
            let text = std::fs::read_to_string(&config).map_err(|e| Error::from(e).at("Could not read blkdebug config file"))?;
            read_config(&text, &config, &mut found)?;
        }
        for (key, inject) in [("inject-error", true), ("set-state", false)] {
            for child in o.children(key)? {
                match child {
                    Child::Options(one) => found.push((inject, one)),
                    _ => return Err(Error::invalid(format!("Invalid parameter '{key}'"))),
                }
            }
            // If there is only one, it may have no number.
            let one = o.group(key);
            if !one.is_empty() {
                found.push((inject, one));
            }
        }
        let align = o.size("align")?.unwrap_or(0);
        if align != 0 && (align >= i32::MAX as u64 || !align.is_power_of_two()) {
            return Err(Error::invalid(format!("Cannot meet constraints with align {align}")));
        }
        let mut limits = Limits { align, ..Limits::default() };
        let mut transfer = 0;
        for (key, limit) in [
            ("max-transfer", &mut transfer),
            ("opt-write-zero", &mut limits.zero_align),
            ("max-write-zero", &mut limits.most_zeros),
            ("opt-discard", &mut limits.discard_align),
            ("max-discard", &mut limits.most_discard),
        ] {
            let n = o.size(key)?.unwrap_or(0);
            if n != 0 && (n >= i32::MAX as u64 || !n.is_multiple_of(align.max(1))) {
                return Err(Error::invalid(format!("Cannot meet constraints with {key} {n}")));
            }
            *limit = n;
        }
        for key in ["take-child-perms", "unshare-child-perms"] {
            if !o.children(key)?.is_empty() {
                return Err(Error::new(ENOTSUP, format!("'{key}' is not supported yet")));
            }
        }
        let d = Self { own, limits, file, state: Mutex::new(State { state: 1, ..State::default() }), changed: Condvar::new(), wrote: AtomicBool::new(false), flushed: true };
        // Those that give errors first, and then the others.
        for wanted in [true, false] {
            for (inject, one) in found.iter().filter(|f| f.0 == wanted) {
                d.add(rule(one.clone(), *inject)?);
            }
        }
        // Those of no event hold from the beginning.
        d.event("none")?;
        Ok(d)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn add(&self, mut rule: Rule) {
        let mut s = self.lock();
        s.next += 1;
        rule.id = s.next;
        s.rules.insert(0, rule);
    }

    /// Who is told that a request stops or goes on.
    pub fn tell(&self, say: Say) {
        self.lock().say = Some(say);
    }

    /// The next request that comes to that moment stops there.
    pub fn stop_at(&self, event: &str, tag: &str) -> Result<()> {
        let event = known(event).ok_or(Error::code(ENOENT))?;
        self.add(Rule { id: 0, event, state: 0, action: Action::Stop(tag.to_string()) });
        Ok(())
    }

    fn let_go(&self, s: &mut State, tag: &str, all: bool) -> bool {
        let mut any = false;
        while let Some(i) = s.stopped.iter().rposition(|r| r.1 == tag) {
            s.stopped.remove(i);
            any = true;
            if let Some(say) = &s.say {
                say(&format!("blkdebug: Resuming request '{tag}'"));
            }
            if !all {
                break;
            }
        }
        self.changed.notify_all();
        any
    }

    pub fn resume(&self, tag: &str) -> Result<()> {
        if self.let_go(&mut self.lock(), tag, false) { Ok(()) } else { Err(Error::code(ENOENT)) }
    }

    pub fn remove_stop(&self, tag: &str) -> Result<()> {
        let mut s = self.lock();
        let before = s.rules.len();
        s.rules.retain(|r| !matches!(&r.action, Action::Stop(t) if t == tag));
        let removed = s.rules.len() != before;
        // A request that goes on because of it is not told, only a stop that is no longer there.
        self.let_go(&mut s, tag, true);
        if removed { Ok(()) } else { Err(Error::code(ENOENT)) }
    }

    pub fn is_stopped(&self, tag: &str) -> bool {
        self.lock().stopped.iter().any(|r| r.1 == tag)
    }

    /// Until a request stops there.
    pub fn wait_stopped(&self, tag: &str) {
        let mut s = self.lock();
        while !s.stopped.iter().any(|r| r.1 == tag) {
            s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Before a request goes on to the file.
    pub(crate) fn check(&self, at: u64, len: u64, kind: u8) -> Result<()> {
        let mut s = self.lock();
        if s.active.is_empty() {
            return Ok(());
        }
        let hit = s.active.iter().find_map(|id| {
            let r = s.rules.iter().find(|r| r.id == *id)?;
            match r.action {
                Action::Inject { kinds, code, once, at: place, delay }
                    if kinds & kind != 0 && place.is_none_or(|p| len != 0 && p >= at && p - at < len) =>
                {
                    Some((*id, code, once, delay))
                }
                _ => None,
            }
        });
        let Some((id, code, once, delay)) = hit else { return Ok(()) };
        if once {
            s.active.retain(|a| *a != id);
            s.rules.retain(|r| r.id != id);
        }
        drop(s);
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        // With code 0 it only waits.
        if code == 0 { Ok(()) } else { Err(Error::code(code)) }
    }
}

impl Bytes for Debug {
    fn len(&self) -> Result<u64> {
        self.file.len()
    }

    fn protocol(&self) -> &'static str {
        self.file.protocol()
    }

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.check(at, into.len() as u64, READ)?;
        self.file.read(at, into)
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.wrote.store(true, Release);
        self.event("pwritev")?;
        self.check(at, from.len() as u64, WRITE)?;
        self.file.write(at, from)?;
        self.event("pwritev_done")
    }

    fn write_all(&self, at: u64, from: &[&[u8]]) -> Result<()> {
        self.wrote.store(true, Release);
        self.event("pwritev")?;
        self.check(at, from.iter().map(|b| b.len() as u64).sum(), WRITE)?;
        self.file.write_all(at, from)?;
        self.event("pwritev_done")
    }

    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.wrote.store(true, Release);
        self.event("pwritev_zero")?;
        self.check(at, len, ZERO)?;
        self.file.zero(at, len, how)?;
        self.event("pwritev_done")
    }

    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.wrote.store(true, Release);
        self.check(at, len, DISCARD)?;
        self.file.discard(at, len)
    }

    fn set_len(&self, len: u64) -> Result<()> {
        self.wrote.store(true, Release);
        self.file.set_len(len)
    }

    fn reserve(&self, from: u64, len: u64, written: bool) -> Result<()> {
        self.wrote.store(true, Release);
        self.file.reserve(from, len, written)
    }

    /// Its own error is not of the drive, so it is not for ever.
    fn sync(&self) -> Result<()> {
        // With nothing written there is no moment in which it could fail, but the drive is told all the same.
        if self.flushed && self.wrote.load(Acquire) {
            self.check(0, 0, FLUSH)?;
        }
        self.file.sync()
    }

    fn stretch(&self, at: u64, len: u64) -> Result<(Stretch, u64)> {
        self.check(at, len, STATUS)?;
        self.file.stretch(at, len)
    }

    fn reopen(&self, how: crate::file::Access, tables: bool) -> Result<()> {
        self.file.reopen(how, tables)
    }

    fn alone(&self, yes: bool) -> Result<()> {
        self.file.alone(yes)
    }
    fn locks_reach(&self) -> Option<bool> {
        self.file.locks_reach()
    }
    fn lost(&self) -> bool {
        self.file.lost()
    }

    fn let_go(&self, how: crate::door::Leave) -> Result<()> {
        self.file.let_go(how)
    }

    fn stored(&self) -> Option<u64> {
        self.file.stored()
    }

    fn name(&self) -> &str {
        self.file.name()
    }

    fn again(&self) -> Again {
        Again::of_faults(self.own.clone(), &self.file.again())
    }

    fn image(&self) -> Option<&Arc<dyn Bytes>> {
        Some(&self.file)
    }

    fn event(&self, what: &'static str) -> Result<()> {
        if what == "flush_to_disk" && !self.flushed {
            return Ok(());
        }
        let mut s = self.lock();
        let now = s.state;
        let (mut new, mut fresh, mut stops) = (now, None::<Vec<u64>>, Vec::new());
        for r in s.rules.iter().filter(|r| r.event == what && (r.state == 0 || r.state == now)) {
            match &r.action {
                // The last that is looked at goes first.
                Action::Inject { .. } => fresh.get_or_insert_default().insert(0, r.id),
                Action::SetState(n) => new = *n,
                Action::Stop(tag) => stops.push((r.id, tag.clone())),
            }
        }
        if let Some(fresh) = fresh {
            s.active = fresh;
        }
        s.state = new;
        for (id, tag) in &stops {
            s.rules.retain(|r| r.id != *id);
            if let Some(say) = &s.say {
                say(&format!("blkdebug: Suspended request '{tag}'"));
            }
            s.stopped.push((*id, tag.clone()));
        }
        if !stops.is_empty() {
            self.changed.notify_all();
        }
        while stops.iter().any(|(id, _)| s.stopped.iter().any(|r| r.0 == *id)) {
            s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        Ok(())
    }

    fn debug(&self) -> Option<&Debug> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;

    fn with(options: &[(&str, &str)]) -> Debug {
        let mut o = Flat::new();
        for (k, v) in options {
            o.set(k, *v);
        }
        let d = Debug::new(Arc::new(Memory::new()), &mut o).unwrap();
        assert!(o.is_empty());
        d
    }

    #[test]
    fn errors_when_they_are_asked_for() {
        let d = with(&[("inject-error.0.event", "write_aio"), ("inject-error.0.errno", "28"), ("inject-error.0.once", "on"), ("inject-error.0.sector", "2")]);
        d.write(1024, &[1; 512]).unwrap();
        d.event("write_aio").unwrap();
        d.write(0, &[1; 1024]).unwrap();
        assert_eq!(d.write(512, &[1; 1024]).unwrap_err().code, ENOSPC);
        d.write(512, &[1; 1024]).unwrap();
        d.event("write_aio").unwrap();
        d.write(1024, &[1; 512]).unwrap();
    }

    #[test]
    fn without_an_event_from_the_beginning() {
        let d = with(&[("inject-error.0.event", "none"), ("inject-error.0.iotype", "read"), ("inject-error.0.sector", "1")]);
        d.read(0, &mut [0; 512]).unwrap();
        for _ in 0..2 {
            assert!(d.read(512, &mut [0; 512]).is_err());
        }
        d.write(512, &[0; 512]).unwrap();
    }

    #[test]
    fn errors_only_in_their_state() {
        let d = with(&[
            ("set-state.0.event", "l2_load"),
            ("set-state.0.new_state", "2"),
            ("inject-error.0.event", "flush_to_disk"),
            ("inject-error.0.state", "2"),
            ("inject-error.0.iotype", "flush"),
        ]);
        d.event("flush_to_disk").unwrap();
        d.sync().unwrap();
        d.event("l2_load").unwrap();
        // Nothing was written, so there is nothing that could be lost.
        d.event("flush_to_disk").unwrap();
        d.sync().unwrap();
        d.write(0, &[0; 512]).unwrap();
        d.event("flush_to_disk").unwrap();
        assert!(d.sync().is_err());
        d.read(0, &mut [0; 512]).unwrap();
    }

    #[test]
    fn a_request_stops_and_goes_on() {
        let d = with(&[]);
        d.stop_at("write_aio", "A").unwrap();
        assert_eq!(d.stop_at("nothing", "A").unwrap_err().code, ENOENT);
        std::thread::scope(|s| {
            let t = s.spawn(|| d.event("write_aio"));
            d.wait_stopped("A");
            assert!(!t.is_finished());
            d.resume("A").unwrap();
            t.join().unwrap().unwrap();
        });
        assert!(d.resume("A").is_err());
    }
}
