// Spec: docs/engine-specs/command-line.md
// Spec: docs/engine-specs/qtest.md
//! The engine of the machines: one program for each one, asked for as QEMU is, so that whoever uses that one, its tests too, can use this one.
//!
//! What it does not do yet it refuses, and says so: nothing that was asked for is left out in silence.
#![forbid(unsafe_code)]
mod boards;
mod chars;
mod clock;
mod config;
mod drives;
mod engine;
mod ide;
mod line;
mod linux;
mod orders;
mod things;
mod tree;
#[cfg_attr(not(target_arch = "x86_64"), path = "no_processors.rs")]
mod processors;
mod smp;

use boards::{BOARDS, Wanted};
use chars::{Char, Chars};
use drives::{Alone, Drives};
use engine::{Asked as Device, Engine, Test};
use line::{Given, Values};
use oxhive_engine_talk::json::Object;
use oxhive_engine_talk::qmp::{self, Channel};
use oxhive_engine_talk::qtest::Qtest;
use oxhive_engine_boot::fw_cfg::Item;
use oxhive_engine_boot::given::{Kernel, Shared};
use processors::Kvm;
use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::thread;

/// A channel for orders, and whether it is written for people.
type Monitor = (Arc<Char>, bool);

struct Asked {
    engine: Engine,
    monitors: Vec<Monitor>,
    qtest: Option<Arc<Char>>,
    log: Option<Box<dyn Write + Send>>,
    held: bool,
    preconfig: bool,
}

/// The text of a fault has the option that it is of.
fn read(options: Vec<Given>) -> Result<Asked, String> {
    let (mut board, mut wanted, mut name) = (None, Wanted { cpus: 1, ..Wanted::default() }, None);
    let (chars, mut monitors, mut qtest) = (Chars::default(), Vec::new(), None);
    let mut log: Option<Box<dyn Write + Send>> = Some(Box::new(std::io::stderr()));
    let (mut stopped, mut preconfig, mut accels) = (false, false, Vec::<Values>::new());
    let (mut cpu, mut actions) = (None, Vec::new());
    let (mut cables, mut serials, mut debug_port) = (Vec::new(), Vec::new(), 0xe9);
    let (mut kernel, mut disk, mut line, mut tree, mut shim) = (None, None, None, None, None);
    let open = |path: &str| -> Result<Option<Shared>, String> { std::fs::File::open(path).map(|f| Some(Arc::new(f) as Shared)).map_err(|e| chars::plain(&e)) };
    let kind = |name: &str| Values(vec![("accel".into(), name.into())]);
    let mut later = Vec::new();
    let (drives, mut devices) = (Drives::default(), Vec::new());
    // Those of the controller of the board wait until it is known which one it is.
    let (mut ides, mut plugs) = (Vec::new(), Vec::new());
    for o in options {
        let said = o.said();
        let mut one = || -> Result<(), String> {
            let all = |first: &'static str| Values::of(&o.value, Some(first));
            match o.name {
                "machine" | "M" => {
                    let v = all("type");
                    v.of_group("machine")?;
                    match v.get("smm") {
                        None | Some("auto") => {}
                        Some(_) => wanted.smm = v.yes("smm")?,
                    }
                    if let Some(t) = v.get("type") {
                        board = Some(BOARDS.iter().find(|b| b.name == t && b.is_here()).ok_or("unsupported machine type")?);
                    }
                    if let Some(a) = v.get("accel") {
                        accels.extend(a.split(':').map(kind));
                    }
                }
                "accel" => {
                    let v = all("accel");
                    match v.get("accel") {
                        Some("kvm") => v.of_group("accel")?,
                        _ => v.only(&["accel"])?,
                    }
                    if !matches!(v.get("kernel-irqchip"), None | Some("on")) {
                        return Err("only kernel-irqchip=on is there yet".into());
                    }
                    accels.push(v);
                }
                "enable-kvm" => accels.push(kind("kvm")),
                "smp" => wanted.cpus = smp::read(&all("cpus"))?,
                "cpu" => match o.value.split(',').next() {
                    Some("host") => cpu = Some(o.value.clone()),
                    _ => return Err("only the model host is there yet".into()),
                },
                "action" => {
                    let v = Values::of(&o.value, None);
                    let mut all: Object = v.0.iter().map(|(k, a)| (k.as_str(), a.as_str().into())).collect();
                    qmp::orders::SET_ACTION[0].takes.look(&mut all, true).map_err(|f| f.text)?;
                    actions.extend(v.0);
                }
                "no-reboot" => actions.push(("reboot".into(), "shutdown".into())),
                "no-shutdown" => actions.push(("shutdown".into(), "pause".into())),
                "m" => {
                    let v = all("size");
                    v.of_group("memory")?;
                    let text = v.get("size").unwrap_or_default();
                    wanted.memory = Some(line::size(text, 1 << 20).ok_or("Parameter 'size' expects size")?);
                }
                "name" => {
                    let v = all("guest");
                    v.of_group("name")?;
                    name = v.get("guest").map(String::from);
                }
                "chardev" => {
                    let v = all("backend");
                    let id = v.get("id").ok_or("chardev: no id specified")?;
                    chars.add(Char::open(id, &v)?)?;
                }
                "mon" => later.push(o.clone()),
                "qmp" | "qmp-pretty" => monitors.push((chars.short("monitor", &o.value)?, o.name == "qmp-pretty")),
                "qtest" => qtest = Some(chars.short("qtest", &o.value)?),
                "qtest-log" => {
                    log = match o.value.as_str() {
                        "none" | "/dev/null" => None,
                        path => Some(Box::new(std::fs::File::create(path).map_err(|e| e.to_string())?)),
                    }
                }
                "serial" => serials.push(match o.value.as_str() {
                    "none" => None,
                    text => Some(match text.strip_prefix("chardev:") {
                        Some(id) => {
                            let c = chars.get(id).ok_or_else(|| format!("chardev \"{id}\" not found"))?;
                            c.take()?;
                            c
                        }
                        None => chars.short("serial", text)?,
                    }),
                }),
                "drive" => {
                    let v = Values::of(&o.value, None);
                    if Drives::is_ide(&v) {
                        ides.push(ide::Asked { said: o.said(), values: v });
                    } else if let Some(Alone(id)) = drives.open(&v)? {
                        devices.push(Device::read(&Values::of(&format!("virtio-blk-pci,drive={}", id.replace(',', ",,")), Some("driver")))?);
                    }
                }
                "hda" | "hdb" | "hdc" | "hdd" | "cdrom" => ides.push(ide::Asked { said: o.said(), values: ide::short(o.name, &o.value) }),
                "device" => {
                    let v = all("driver");
                    if ide::is_drive(&v) {
                        plugs.push(ide::Asked { said: o.said(), values: v });
                    } else {
                        devices.push(Device::read(&v)?);
                    }
                }
                "bios" => wanted.firmware = std::fs::read(&o.value).map_err(|e| chars::plain(&e))?,
                "kernel" => kernel = open(&o.value)?,
                "initrd" => disk = open(&o.value)?,
                "dtb" => tree = open(&o.value)?,
                "shim" => shim = open(&o.value)?,
                "append" => line = Some(o.value.clone()),
                "fw_cfg" => {
                    let v = all("name");
                    v.of_group("fw_cfg")?;
                    let name = v.get("name").filter(|n| !n.is_empty() && n.len() < 56).ok_or("it needs a name of 55 letters at most")?;
                    let item = match (v.get("file"), v.get("string")) {
                        (Some(f), None) => Item::Fixed(open(f)?.ok_or("nothing")?),
                        (None, Some(s)) => Item::bytes(s),
                        _ => return Err("it needs a file or a string, one of the two".into()),
                    };
                    wanted.files.insert(name.into(), item);
                }
                "debugcon" => cables.push(("debugcon".into(), chars.short("debugcon", &o.value)?)),
                "global" => match o.value.strip_prefix("isa-debugcon.iobase=").map(|n| n.strip_prefix("0x").map_or_else(|| n.parse().ok(), |h| u16::from_str_radix(h, 16).ok())) {
                    Some(Some(port)) => debug_port = port,
                    _ => return Err("that is not there yet".into()),
                },
                "rtc" => wanted.clock = Some(clock::read(&all("base"))?),
                "S" => stopped = true,
                "preconfig" => preconfig = true,
                // There is no screen, no sound, no other file and no device that comes by itself.
                "nodefaults" | "no-user-config" => {}
                "display" | "audio" | "parallel" | "monitor" | "net" | "nic" | "vga" if o.value == "none" => {}
                _ => return Err("that is not there yet".into()),
            }
            Ok(())
        };
        one().map_err(|e| format!("{said}: {e}"))?;
    }
    for o in later {
        let v = Values::of(&o.value, Some("chardev"));
        let bad = |e: &str| format!("{}: {e}", o.said());
        v.of_group("mon").map_err(|e| bad(&e))?;
        if v.get("mode") != Some("control") {
            return Err(bad("a monitor for people is not there yet"));
        }
        let id = v.get("chardev").unwrap_or_default();
        let c = chars.get(id).ok_or_else(|| bad(&format!("chardev \"{id}\" not found")))?;
        c.take().map_err(|e| bad(&e))?;
        monitors.push((c, v.yes("pretty").map_err(|e| bad(&e))? == Some(true)));
    }
    // As many as were asked for, up to the last one that is there; with nothing said there is one, without a cable.
    if !serials.is_empty() {
        wanted.serials = Some(serials.iter().rposition(Option::is_some).map_or(0, |n| n + 1));
        cables.extend(serials.into_iter().enumerate().filter_map(|(n, c)| Some((format!("serial{n}"), c?))));
    }
    wanted.debug = cables.iter().any(|(n, _)| n == "debugcon").then_some(debug_port);
    match (kernel, &disk, &line) {
        (Some(kernel), ..) => wanted.kernel = Some(Kernel { kernel, disk, line: line.unwrap_or_default(), tree, shim }),
        (None, None, None) => {}
        (None, None, Some(_)) => return Err("-append only allowed with -kernel option".into()),
        (None, Some(_), _) => return Err("-initrd only allowed with -kernel option".into()),
    }
    if accels.is_empty() {
        return Err("the processors need -accel kvm: there is no other way to run them yet".into());
    }
    // The first one that can be used is.
    let mut kvm = Err(String::new());
    for a in &accels {
        let name = a.get("accel").unwrap_or_default();
        let this = match name {
            "qtest" => Ok(None),
            "kvm" => Kvm::find(a.get("device"), cpu.clone()).map(Some),
            _ => Err("that is not there yet".into()),
        };
        kvm = this.map_err(|e: String| format!("-accel {name}: {e}"));
        match &kvm {
            Err(e) if accels.len() > 1 => eprintln!("{e}"),
            _ => break,
        }
    }
    let kvm = kvm?;
    let held = kvm.is_none();
    wanted.held = held;
    // By the name with which QEMU starts a PC, it is the one of QEMU.
    let of_name = || std::env::args().next().filter(|me| me.ends_with("qemu-system-x86_64") || me.ends_with("qemu-system-i386")).and_then(|_| BOARDS.iter().find(|b| b.name == "pc"));
    let board = board.or_else(of_name).ok_or("No machine specified, and there is no default")?;
    if board.is_bare() {
        // It has no controller, and a drive without a bus is only there.
        for a in ides.extract_if(.., |a| a.values.get("if").is_none()) {
            drives.open_as(&a.values, |n| format!("none{n}")).map_err(|e| format!("{}: {e}", a.said))?;
        }
    }
    let plugged = ide::plug(board.ide, &drives, ides, plugs, devices.iter().filter(|d: &&Device| d.id.is_none()).count())?;
    wanted.drives = ide::setups(&plugged);
    if let Some(turns) = ide::turns(board.ide, &plugged) {
        wanted.files.insert("bootorder".into(), Item::bytes(turns));
    }
    let mut engine = Engine::new(board, wanted, name, stopped, kvm, actions);
    (engine.chars, engine.cables, engine.drives, engine.devices, engine.plugged) = (chars, cables, drives, devices, plugged);
    Ok(Asked { engine, monitors, qtest, log, held, preconfig })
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

fn run() -> Result<bool, String> {
    let text = |e: std::io::Error| e.to_string();
    let options = line::options(std::env::args().skip(1))?;
    if options.iter().any(|o| o.name == "version") {
        println!("Oxhive engine {}, which answers as version 10.0.16 of QEMU", env!("CARGO_PKG_VERSION"));
        return Ok(true);
    }
    // Those of a file go where the file was named.
    let mut all = Vec::new();
    for o in options {
        match o.name {
            "readconfig" => all.extend(config::read(&o.value)?),
            _ => all.push(o),
        }
    }
    // Before anything that somebody could wait for.
    let signals = signals().map_err(text)?;
    let Asked { engine, monitors, qtest, log, held, preconfig } = read(all)?;
    let engine = Arc::new(engine);
    let e = engine.clone();
    thread::spawn(move || e.hear());
    if !preconfig {
        engine.make()?;
    }
    let e = engine.clone();
    thread::spawn(move || signals(e));
    // Whoever is outside may close its channel, and the machine goes on.
    for (end, pretty) in monitors {
        let e = engine.clone();
        thread::spawn(move || {
            end.each(|from, to| {
                let _ = Channel::serve(&*e, &e.events, from, to, pretty);
            })
        });
    }
    if let Some(end) = qtest {
        let (e, mut log) = (engine.clone(), log);
        thread::spawn(move || {
            let Some(machine) = e.made() else { return };
            end.each(|from, to| {
                let log = log.as_mut().map(|l| &mut **l as &mut dyn Write);
                let _ = Qtest::new(machine, Test(e.clone())).serve(from, to, log);
            });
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
    let well = engine.wait_for_the_end();
    drop(ended);
    Ok(well)
}

fn main() -> ExitCode {
    processors::few_heaps();
    let ended = run();
    chars::leave_terminal();
    match ended {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            let me = std::env::args().next().unwrap_or_default();
            eprintln!("{me}: {e}");
            ExitCode::FAILURE
        }
    }
}
