//! Follows one real packet: whether it leaves, which rule drops it, whether it arrives and what is answered.

use crate::frame::{Said, has_it, read, who_has};
use crate::proto::{Card, Dropped, Fault, MAX_TRY, Pair, Reply, Result, Tried};
use crate::socket::{open, quiet, switch};
use crate::trace::{Follower, table};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(200);
/// What is still on its way when it is already clear.
const AFTER: Duration = Duration::from_millis(400);
/// Whoever is called and does not answer in this time says nothing.
const SILENT: Duration = Duration::from_secs(5);

enum Event {
    Dropped(Dropped),
    /// At the card of the one who calls, or at that of the other one.
    Said(bool, Said),
    HasIt,
}

/// It ends with this, whatever happens.
struct Tool(Child);

impl Drop for Tool {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn nft(args: &[&str], stdin: Stdio, stdout: Stdio) -> Result<Tool> {
    let mut c = Command::new("nft");
    c.args(args).env_clear().env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin").env("LC_ALL", "C").env("TERM", "dumb").env("HOME", "/nonexistent");
    c.stdin(stdin).stdout(stdout).stderr(Stdio::null());
    c.spawn().map(Tool).map_err(|e| Fault::Failed(format!("nft cannot be run: {e}")))
}

fn is_there(name: &str) -> bool {
    let mut text = String::new();
    let read = nft(&["list", "tables", "bridge"], Stdio::null(), Stdio::piped()).ok().and_then(|mut t| t.0.stdout.take()?.read_to_string(&mut text).ok());
    read.is_some() && text.lines().any(|l| l.trim() == format!("table bridge {name}"))
}

/// The table lives as long as this program, which holds it open.
fn mark(name: &str, text: &str) -> Result<Tool> {
    let mut t = nft(&["-i"], Stdio::piped(), Stdio::null())?;
    let pipe = t.0.stdin.as_mut().ok_or_else(|| Fault::Failed("nft took no question".into()))?;
    pipe.write_all(text.as_bytes()).and_then(|()| pipe.flush()).map_err(|e| Fault::Failed(format!("nft took no question: {e}")))?;
    let end = Instant::now() + Duration::from_secs(5);
    while !is_there(name) {
        if Instant::now() > end {
            return Err(Fault::Failed("this node cannot follow a packet: its nftables does not take the mark".into()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(t)
}

fn watch(card: &Card, calls: bool, pair: Arc<Pair>, over: Arc<AtomicBool>, tell: Sender<Event>) -> Result<()> {
    let mut s = open(card, TICK, Some(pair.service))?;
    let asked = pair.to.filter(|_| !calls);
    // Of nobody: the second bit says that it was not made by a factory.
    let me = [0x02, 0x6f, 0x78, 0, 0, 1];
    std::thread::spawn(move || {
        let (mut buf, mut last, mut known) = ([0; 256], None::<Instant>, false);
        while !over.load(Ordering::Relaxed) {
            if let Some(ip) = asked.filter(|_| !known && last.is_none_or(|t| t.elapsed() > Duration::from_secs(1))) {
                let _ = s.write_all(&who_has(me, ip));
                last = Some(Instant::now());
            }
            let n = match s.read(&mut buf) {
                Ok(n) => n,
                Err(e) if quiet(&e) => continue,
                // The machine was switched off.
                Err(_) => return,
            };
            if asked.is_some_and(|ip| !known && has_it(&buf[..n], ip)) {
                known = true;
                let _ = tell.send(Event::HasIt);
            }
            if let Some(said) = read(&buf[..n], &pair) {
                let _ = tell.send(Event::Said(calls, said));
            }
        }
    });
    Ok(())
}

fn settle(t: &mut Tried, events: &Receiver<Event>, limit: Duration, gone: impl Fn() -> bool) {
    let began = Instant::now();
    let mut end = began + limit;
    loop {
        if Instant::now() >= end || gone() {
            break;
        }
        let e = match events.recv_timeout(TICK) {
            Ok(e) => e,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        let now = Instant::now();
        match e {
            Event::Dropped(d) => {
                t.dropped.get_or_insert(d);
                end = end.min(now + AFTER);
            }
            Event::Said(true, Said::Call) => {
                // It may not be told which rule dropped it, so it is not waited for longer than an answer.
                if t.left != Some(true) {
                    end = end.min(now + SILENT);
                }
                t.left = Some(true);
            }
            Event::Said(false, Said::Call) => t.arrived = Some(true),
            Event::Said(_, Said::Answer(r)) => {
                // One that was refused at first and then taken, was taken.
                t.reply = Some(if t.reply == Some(Reply::Yes) { Reply::Yes } else { r });
                end = end.min(now + AFTER);
            }
            Event::HasIt => t.has_address = Some(true),
        }
    }
    t.seconds = began.elapsed().as_secs();
}

/// `gone`: nobody waits for the answer any more.
pub fn try_it(pair: Pair, seconds: u64, gone: impl Fn() -> bool) -> Result<Tried> {
    static TURN: AtomicU32 = AtomicU32::new(0);
    let Some(card) = pair.to_card.as_ref().or(pair.from_card.as_ref()) else { return Err(Fault::Refused("one of them has to be a machine of this node".into())) };
    let sw = switch(card)?;
    let name = format!("oxhive_try_{}_{}", std::process::id(), TURN.fetch_add(1, Ordering::Relaxed));
    let (tell, events) = channel();
    let over = Arc::new(AtomicBool::new(false));
    let mut t = Tried { left: pair.from_card.is_some().then_some(false), arrived: pair.to_card.is_some().then_some(false), has_address: (pair.to_card.is_some() && pair.to.is_some()).then_some(false), ..Tried::default() };

    let shared = Arc::new(pair);
    let result = (|| {
        let _marked = mark(&name, &table(&name, &shared, &sw))?;
        // After the mark: it only knows the rules that were there when it began, and has to know ours.
        let mut monitor = nft(&["monitor", "trace"], Stdio::null(), Stdio::piped())?;
        let lines = monitor.0.stdout.take().ok_or_else(|| Fault::Failed("nft tells nothing".into()))?;
        let (heard, mut follower) = (tell.clone(), Follower::new(&name));
        std::thread::spawn(move || {
            for l in BufReader::new(lines).lines().map_while(std::result::Result::ok) {
                if let Some(d) = follower.hear(&l) && heard.send(Event::Dropped(d)).is_err() {
                    return;
                }
            }
        });
        for (c, calls) in [(&shared.from_card, true), (&shared.to_card, false)] {
            if let Some(c) = c {
                watch(c, calls, shared.clone(), over.clone(), tell.clone())?;
            }
        }
        settle(&mut t, &events, Duration::from_secs(seconds.clamp(1, MAX_TRY)), gone);
        Ok(t)
    })();
    over.store(true, Ordering::Relaxed);
    result
}
