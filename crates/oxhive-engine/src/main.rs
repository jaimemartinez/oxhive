// Spec: docs/engine-specs/command-line.md
// Spec: docs/engine-specs/qtest.md
//! The engine of the machines: one program for each one, asked for as QEMU is, so that whoever uses that one, its tests too, can use this one.
//!
//! What it does not do yet it refuses, and says so: nothing that was asked for is left out in silence.
#![forbid(unsafe_code)]
mod boards;
mod ends;
mod engine;
mod line;

use boards::{BOARDS, Wanted};
use ends::End;
use engine::{Engine, Test};
use line::{Given, Values};
use oxhive_engine_talk::qmp::Channel;
use oxhive_engine_talk::qtest::Qtest;
use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::thread;

/// A channel for orders, and whether it is written for people.
type Monitor = (End, bool);

struct Asked {
    engine: Engine,
    monitors: Vec<Monitor>,
    qtest: Option<End>,
    log: Option<Box<dyn Write + Send>>,
    held: bool,
    preconfig: bool,
}

/// The text of a fault has the option that it is of.
fn read(options: Vec<Given>) -> Result<Asked, String> {
    let (mut board, mut wanted, mut name) = (None, Wanted { cpus: 1, ..Wanted::default() }, None);
    let (mut ends, mut monitors, mut qtest) = (Vec::<(String, Option<End>)>::new(), Vec::new(), None);
    let mut log: Option<Box<dyn Write + Send>> = Some(Box::new(std::io::stderr()));
    let (mut stopped, mut preconfig, mut accel) = (false, false, None);
    let mut later = Vec::new();
    for o in options {
        let said = o.said();
        let mut one = || -> Result<(), String> {
            let all = |first: &'static str| Values::of(&o.value, Some(first));
            match o.name {
                "machine" | "M" => {
                    let v = all("type");
                    v.only(&["type", "accel"])?;
                    if let Some(t) = v.get("type") {
                        board = Some(BOARDS.iter().find(|b| b.name == t).ok_or("unsupported machine type")?);
                    }
                    if let Some(a) = v.get("accel") {
                        accel.get_or_insert_with(|| a.to_string());
                    }
                }
                "accel" => {
                    let v = all("accel");
                    v.only(&["accel"])?;
                    // The first one that can be used is.
                    accel.get_or_insert_with(|| v.get("accel").unwrap_or_default().to_string());
                }
                "m" => {
                    let v = all("size");
                    v.only(&["size"])?;
                    let text = v.get("size").unwrap_or_default();
                    wanted.memory = Some(line::size(text, 1 << 20).ok_or("Parameter 'size' expects size")?);
                }
                "name" => {
                    let v = all("guest");
                    v.only(&["guest"])?;
                    name = v.get("guest").map(String::from);
                }
                "chardev" => {
                    let v = all("backend");
                    let id = v.get("id").ok_or("Parameter 'id' is missing")?.to_string();
                    ends.push((id, Some(End::open(v.get("backend").unwrap_or_default(), &v)?)));
                }
                "mon" => later.push(o.clone()),
                "qmp" | "qmp-pretty" => monitors.push((End::short(&o.value)?, o.name == "qmp-pretty")),
                "qtest" => qtest = Some(End::short(&o.value)?),
                "qtest-log" => {
                    log = match o.value.as_str() {
                        "none" | "/dev/null" => None,
                        path => Some(Box::new(std::fs::File::create(path).map_err(|e| e.to_string())?)),
                    }
                }
                "S" => stopped = true,
                "preconfig" => preconfig = true,
                // There is no screen, no sound, no other file and no device that comes by itself.
                "nodefaults" | "no-user-config" => {}
                "display" | "audio" | "serial" | "parallel" | "monitor" | "net" | "nic" | "vga" if o.value == "none" => {}
                _ => return Err("that is not there yet".into()),
            }
            Ok(())
        };
        one().map_err(|e| format!("{said}: {e}"))?;
    }
    for o in later {
        let v = Values::of(&o.value, Some("chardev"));
        let bad = |e: &str| format!("{}: {e}", o.said());
        v.only(&["chardev", "mode", "pretty"]).map_err(|e| bad(&e))?;
        if v.get("mode") != Some("control") {
            return Err(bad("a monitor for people is not there yet"));
        }
        let id = v.get("chardev").unwrap_or_default();
        let end = ends.iter_mut().find(|(n, _)| n == id).ok_or_else(|| bad(&format!("chardev \"{id}\" not found")))?;
        monitors.push((end.1.take().ok_or_else(|| bad("it already has another use"))?, v.yes("pretty").map_err(|e| bad(&e))? == Some(true)));
    }
    let held = match accel.as_deref() {
        Some("qtest") => true,
        Some(other) => return Err(format!("-accel {other}: that is not there yet")),
        None => return Err("processors are not there yet: only -accel qtest".into()),
    };
    wanted.held = held;
    let board = board.ok_or("No machine specified, and there is no default")?;
    Ok(Asked { engine: Engine::new(board, wanted, name, stopped), monitors, qtest, log, held, preconfig })
}

/// Tells of each signal that asks for the end. It is ready when this returns.
fn signals() -> std::io::Result<impl FnOnce(Arc<Engine>) + Send> {
    use tokio::signal::unix::{SignalKind, signal};
    let runtime = tokio::runtime::Builder::new_current_thread().enable_io().build()?;
    let all = {
        let _in = runtime.enter();
        [signal(SignalKind::terminate())?, signal(SignalKind::interrupt())?, signal(SignalKind::hangup())?]
    };
    Ok(move |engine: Arc<Engine>| {
        let [mut a, mut b, mut c] = all;
        runtime.block_on(std::future::poll_fn(|cx| {
            let any = [&mut a, &mut b, &mut c].into_iter().any(|s| s.poll_recv(cx).is_ready());
            if any { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
        }));
        engine.end(false, "host-signal", true);
    })
}

fn run() -> Result<(), String> {
    let text = |e: std::io::Error| e.to_string();
    let options = line::options(std::env::args().skip(1))?;
    if options.iter().any(|o| o.name == "version") {
        println!("Oxhive engine {}, which answers as version 10.0.16 of QEMU", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    // Before anything that somebody could wait for.
    let signals = signals().map_err(text)?;
    let Asked { engine, monitors, qtest, log, held, preconfig } = read(options)?;
    let engine = Arc::new(engine);
    if !preconfig {
        engine.make()?;
    }
    let e = engine.clone();
    thread::spawn(move || signals(e));
    // Whoever is outside may close its channel, and the machine goes on.
    for (end, pretty) in monitors {
        let (from, to) = end.halves().map_err(text)?;
        let e = engine.clone();
        thread::spawn(move || Channel::serve(&*e, &e.events, from, to, pretty));
    }
    if let Some(end) = qtest {
        let (from, to) = end.halves().map_err(text)?;
        let (e, mut log) = (engine.clone(), log);
        thread::spawn(move || {
            let machine = e.made()?;
            let log = log.as_mut().map(|l| &mut **l as &mut dyn Write);
            Qtest::new(machine, Test(e.clone())).serve(from, to, log).ok()
        });
    }
    if !held {
        let e = engine.clone();
        thread::spawn(move || e.made().map(|m| m.serve()));
    }
    let (ended, late) = channel::<()>();
    let e = engine.clone();
    // The events that wait for their second.
    thread::spawn(move || {
        while late.recv_timeout(std::time::Duration::from_millis(250)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            e.events.late();
        }
    });
    engine.wait_for_the_end();
    drop(ended);
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let me = std::env::args().next().unwrap_or_default();
            eprintln!("{me}: {e}");
            ExitCode::FAILURE
        }
    }
}
