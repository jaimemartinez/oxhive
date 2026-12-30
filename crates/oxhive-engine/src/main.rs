// Spec: docs/engine-specs/command-line.md
// Spec: docs/engine-specs/qtest.md
//! The engine of the machines: one program for each one, asked for as QEMU is, so that whoever uses that one, its tests too, can use this one.
//!
//! What it does not do yet it refuses, and says so: nothing that was asked for is left out in silence.
#![forbid(unsafe_code)]
mod bitmaps;
mod boards;
mod boot;
mod chars;
mod clock;
mod config;
mod cpu;
mod drives;
mod jobs;
mod moments;
mod news;
mod engine;
mod exports;
mod filters;
mod flash;
mod fobs;
mod heard;
mod ide;
mod line;
mod linux;
mod moves;
mod nets;
mod orders;
mod people;
mod pieces;
mod absent;
mod models;
// The orders that use it are not there yet.
#[cfg(test)]
mod moving;
mod numa;
mod player;
mod things;
mod told;
mod tree;
mod usb;
#[cfg_attr(not(target_arch = "x86_64"), path = "no_processors.rs")]
mod processors;
mod roms;
mod sandbox;
mod smbios;
mod sgx;
mod small;
mod smp;
mod tpm;

use told::tell;
use boards::{BOARDS, Wanted};
use chars::Chars;
use drives::{Alone, Drives};
use engine::{Asked as Device, Engine, Global, Test};
use line::{Given, Values};
use oxhive_engine_talk::json::Object;
use oxhive_engine_talk::keys;
use oxhive_engine_talk::people::serve;
use oxhive_engine_talk::qmp::{self, Channel, Fault};
use oxhive_engine_talk::qtest::Qtest;
use oxhive_engine_boards::board::Firmware as Program;
use oxhive_engine_boot::fw_cfg::Item;
use oxhive_engine_boot::given::{Kernel, Shared};
use processors::Kvm;
use oxhive_engine_base::Order;
use std::io::{Read, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::thread;

/// What is spoken in a channel for orders.
enum Speaks {
    /// With its answers in several lines, or not.
    Qmp(bool),
    People,
}
type Monitor = (Arc<chars::Char>, Speaks);

struct Asked {
    engine: Engine,
    monitors: Vec<Monitor>,
    qtest: Option<Arc<chars::Char>>,
    log: Option<Box<dyn Write + Send>>,
    held: bool,
    preconfig: bool,
    /// The file with the number of the program, that goes away with it.
    pid: Option<String>,
    sandbox: Option<sandbox::Sandbox>,
}

/// The text of a fault has the option that it is of.
fn read(options: Vec<Given>) -> Result<Asked, String> {
    let (mut board, mut wanted, mut name) = (None, Wanted { cpus: 1, ..Wanted::default() }, None);
    let (chars, mut monitors, mut qtest) = (Chars::default(), Vec::new(), None);
    let mut log: Option<Box<dyn Write + Send>> = Some(Box::new(std::io::stderr()));
    let (mut stopped, mut preconfig, mut accels) = (false, false, Vec::<Values>::new());
    let (mut cpus, mut model, mut actions) = (None::<(String, Values)>, None, Vec::new());
    let (mut own, mut bios, mut nodes) = (Vec::new(), None, Vec::new());
    let (mut cables, mut serials, mut parallels, mut debug_port) = (Vec::new(), Vec::new(), Vec::new(), 0xe9);
    let (mut kernel, mut disk, mut line, mut tree, mut shim) = (None, None, None, None, None);
    let open = |path: &str| -> Result<Option<Shared>, String> { std::fs::File::open(path).map(|f| Some(Arc::new(f) as Shared)).map_err(|e| chars::plain(&e)) };
    let kind = |name: &str| Values(vec![("accel".into(), name.into())]);
    let (mut later, mut flashes) = (Vec::new(), Vec::<(u64, String)>::new());
    let (mut nics, mut folders) = (Vec::new(), Vec::new());
    let (drives, mut devices, mut netdevs, mut incoming) = (Arc::<Drives>::default(), Vec::new(), Vec::new(), None);
    let (mut objects, mut pid, mut globals, mut sandbox) = (Vec::new(), None, Vec::new(), None);
    // Before the disks, which look for them by their name.
    let mut kept = Vec::new();
    for o in options.iter().filter(|o| o.name == "object") {
        let bad = |f: Fault| format!("{}: {}", o.said(), f.text);
        let one = things::read(&o.value).map_err(bad)?;
        if things::is_kept(&one) {
            kept.push(things::Kept::make(&one).map_err(bad)?);
        }
    }
    // Without a screen, what is of nobody else goes to the terminal of the program.
    let given = |names: &[&str]| options.iter().any(|o| names.contains(&o.name));
    let terminal = (given(&["nographic"]) && !given(&["nodefaults"])).then(|| (!given(&["serial"]), !given(&["monitor", "qmp", "qmp-pretty", "mon"])));
    // Those of the controller of the board wait until it is known which one it is.
    let (mut ides, mut plugs) = (Vec::new(), Vec::new());
    let (mut tpmdev, mut tpm_registers) = (None, None);
    let mut cards = Vec::new();
    for o in options {
        let said = o.said();
        let mut one = || -> Result<(), String> {
            let all = |first: &'static str| Values::of(&o.value, Some(first));
            match o.name {
                "machine" | "M" => {
                    let mut v = all("type");
                    // How many processors may be said here too, one by one.
                    let its: Vec<_> = v.0.extract_if(.., |(k, _)| k.starts_with("smp.")).map(|(k, v)| (k["smp.".len()..].to_string(), v)).collect();
                    if !its.is_empty() {
                        cpus.get_or_insert_with(|| (said.clone(), Values::default())).1.0.extend(its);
                    }
                    if let Some(t) = v.get("type") {
                        board = Some(BOARDS.iter().find(|b| b.is(t) && b.is_here()).ok_or("unsupported machine type")?);
                    }
                    if let Some(a) = v.get("accel") {
                        accels.extend(a.split(':').map(kind));
                    }
                    // The rest are looked at when it is known which one it is.
                    own.extend(v.0.into_iter().filter(|(k, _)| !matches!(k.as_str(), "id" | "type" | "accel")).map(|one| (said.clone(), one)));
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
                "smp" => {
                    let one = cpus.get_or_insert_with(|| (said.clone(), Values::default()));
                    one.0 = said.clone();
                    one.1.0.extend(all("cpus").0);
                }
                "numa" => nodes.push((said.clone(), numa::read(&o.value)?)),
                "cpu" => match o.value.split(',').next() {
                    Some(name) if matches!(orders::architecture(), "x86_64" | "i386") => {
                        if !cpu::has(name) {
                            return Err(format!("unable to find CPU model '{name}'"));
                        }
                        wanted.cpu = Some(o.value.clone());
                    }
                    _ => model = Some(o.clone()),
                },
                "action" | "watchdog-action" => {
                    let v = if o.name == "action" { Values::of(&o.value, None) } else { Values(vec![("watchdog".into(), o.value.clone())]) };
                    let mut all: Object = v.0.iter().map(|(k, a)| (k.as_str(), a.as_str().into())).collect();
                    qmp::orders::SET_ACTION[0].takes.look(&mut all, true).map_err(|f| f.text)?;
                    orders::actions_are_there(&all).map_err(|f| f.text)?;
                    actions.extend(v.0);
                }
                "no-reboot" => actions.push(("reboot".into(), "shutdown".into())),
                "no-shutdown" => actions.push(("shutdown".into(), "pause".into())),
                "m" => {
                    let v = all("size");
                    v.of_group("memory")?;
                    let text = v.get("size").unwrap_or_default();
                    let size = line::size(text, 1 << 20).ok_or("Parameter 'size' expects size")?;
                    let most = v.get("maxmem").map(|t| line::size(t, 1).ok_or("Parameter 'maxmem' expects size")).transpose()?;
                    let slots = v.get("slots").map(|t| t.parse::<u64>().map_err(|_| "Parameter 'slots' expects a number")).transpose()?;
                    match (most, slots) {
                        (Some(most), _) if most < size => return Err(format!("invalid value of maxmem: maximum memory size (0x{most:x}) must be at least the initial memory size (0x{size:x})")),
                        (Some(most), Some(1..)) if most == size => {
                            return Err(format!("invalid value of maxmem: memory slots were specified but maximum memory size (0x{most:x}) is equal to the initial memory size (0x{size:x})"));
                        }
                        (None, Some(_)) => return Err("slots specified but no max-size".into()),
                        (Some(most), _) if most > size => return Err("memory that is put in while the machine runs is not there yet".into()),
                        _ => {}
                    }
                    wanted.memory = Some(size);
                }
                "name" => {
                    let v = all("guest");
                    v.of_group("name")?;
                    name = v.get("guest").map(String::from);
                    // The threads have their names always.
                    v.yes("debug-threads")?;
                    if let Some(process) = v.get("process") {
                        std::fs::write("/proc/self/comm", process).map_err(|e| chars::plain(&e))?;
                    }
                }
                "chardev" => {
                    let v = all("backend");
                    let id = v.get("id").ok_or("chardev: no id specified")?;
                    chars.open(id, &v)?;
                }
                "mon" => later.push(o.clone()),
                "qmp" | "qmp-pretty" => monitors.push((chars.short("monitor", &o.value)?, Speaks::Qmp(o.name == "qmp-pretty"))),
                "monitor" if o.value != "none" => monitors.push((chars.short("monitor", &o.value)?, Speaks::People)),
                "qtest" => qtest = Some(chars.short("qtest", &o.value)?),
                "qtest-log" => {
                    log = match o.value.as_str() {
                        "none" | "/dev/null" => None,
                        path => Some(Box::new(std::fs::File::create(path).map_err(|e| e.to_string())?)),
                    }
                }
                name @ ("serial" | "parallel") => {
                    let end = match o.value.as_str() {
                        "none" => None,
                        text => Some(match text.strip_prefix("chardev:") {
                            Some(id) => {
                                let c = chars.get(id).ok_or_else(|| format!("chardev \"{id}\" not found"))?;
                                c.of_user(false)?
                            }
                            None => {
                                let (own, monitor) = chars.short_and_monitor(name, text)?;
                                monitors.extend(monitor.map(|m| (m, Speaks::People)));
                                own
                            }
                        }),
                    };
                    if name == "serial" { serials.push(end) } else { parallels.push(end) }
                }
                "drive" => {
                    let v = Values::of(&o.value, None);
                    if Drives::is_ide(&v) {
                        ides.push(ide::Asked { said: o.said(), values: v, after: 0 });
                        return Ok(());
                    }
                    match drives.open(&v)? {
                        Some(Alone::Virtio(id)) => devices.push(of_virtio(&id)?),
                        Some(Alone::Flash(unit, id)) => flashes.push((unit.unwrap_or(flashes.len() as u64), id)),
                        None => {}
                    }
                }
                "incoming" => {
                    if o.value != "defer" {
                        moves::path(&o.value)?;
                    }
                    incoming = Some(o.value.clone());
                }
                "nic" if o.value != "none" => nics.push((said.clone(), nets::Nic::read(&o.value, nics.len())?)),
                "netdev" => netdevs.push((said.clone(), nets::read(&o.value)?)),
                "hda" | "hdb" | "hdc" | "hdd" | "cdrom" => ides.push(ide::Asked { said: o.said(), values: ide::short(o.name, &o.value), after: 0 }),
                "blockdev" => {
                    let one = keys::option(&o.value, Some("driver"), &qmp::orders::BLOCKDEV_ADD[0].takes).map_err(|f| f.text)?;
                    drives.add(&one)?;
                }
                "add-fd" => {
                    let v = Values::of(&o.value, None);
                    v.of_group("add-fd")?;
                    let number = |key: &str| v.get(key).map(|t| t.parse::<i32>().ok().filter(|n| *n >= 0).ok_or(format!("Parameter '{key}' expects a number"))).transpose();
                    let fd = number("fd")?.filter(|n| *n > 2).ok_or("fd option is required and must be non-negative, and not of the input or output of the program")?;
                    let set = number("set")?.ok_or("set option is required")?;
                    let file = chars::given(&fd.to_string())?.into();
                    oxhive_blocks::sets::add(file, Some(set.into()), v.get("opaque").map(String::from))?;
                }
                "object" => {
                    let one = things::read(&o.value).map_err(|f| f.text)?;
                    if !things::is_kept(&one) {
                        objects.push((said.clone(), one));
                    }
                }
                "pidfile" => pid = Some(o.value.clone()),
                "L" => folders.push(o.value.clone()),
                "device" => {
                    let v = all("driver");
                    if v.get("driver").is_some_and(tpm::is_one) {
                        if tpm_registers.is_some() {
                            return Err("at most one TPM device is permitted".into());
                        }
                        tpm_registers = Some((said.clone(), tpm::Registers::read(&v)?));
                        return Ok(());
                    }
                    if v.get("driver").is_some_and(|d| d.starts_with("ccid-card-")) {
                        cards.push(v);
                        return Ok(());
                    }
                    if ide::is_drive(&v) {
                        plugs.push(ide::Asked { said: o.said(), values: v, after: devices.len() });
                        return Ok(());
                    }
                    if v.get("driver") != Some("vmgenid") {
                        devices.push(Device::read(&v)?);
                        return Ok(());
                    }
                    v.only(&["driver", "id", "guid"])?;
                    if wanted.generation.is_some() {
                        return Err("at most one vmgenid device is permitted".into());
                    }
                    wanted.generation = Some(match v.get("guid") {
                        None => [0; 16],
                        Some("auto") => line::new_uuid().map_err(|e| e.to_string())?,
                        Some(id) => line::uuid(id).ok_or_else(|| format!("Property 'vmgenid.guid' doesn't take value '{id}'"))?,
                    });
                }
                "tpmdev" => {
                    if tpmdev.is_some() {
                        return Err("Only one TPM is allowed.".into());
                    }
                    tpmdev = Some((said.clone(), tpm::Wanted::read(&all("type"))?));
                }
                "bios" => bios = Some(o.clone()),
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
                "debugcon" => {
                    let (own, monitor) = chars.short_and_monitor("debugcon", &o.value)?;
                    monitors.extend(monitor.map(|m| (m, Speaks::People)));
                    cables.push(("debugcon".into(), own));
                }
                "echr" => {
                    let n = match o.value.strip_prefix("0x") {
                        Some(h) => u8::from_str_radix(h, 16),
                        None => o.value.parse(),
                    };
                    chars::KEY.store(n.map_err(|_| "it is the number of a key, from 0 to 255")?, std::sync::atomic::Ordering::SeqCst);
                }
                "global" => match o.value.strip_prefix("isa-debugcon.iobase=").map(|n| n.strip_prefix("0x").map_or_else(|| n.parse().ok(), |h| u16::from_str_radix(h, 16).ok())) {
                    Some(Some(port)) => debug_port = port,
                    None if o.value.starts_with("cfi.pflash01.secure=") || o.value.starts_with("driver=cfi.pflash01,property=secure,value=") => {
                        let v = Values(vec![("secure".into(), o.value.rsplit('=').next().unwrap_or_default().into())]);
                        wanted.firmware.secure = v.yes("secure")? == Some(true);
                    }
                    _ => {
                        let one = Global::read(&o.value)?;
                        if let Some(doubt) = one.doubt() {
                            // It is only a warning in the original, which has them all. Here it may be one that is not there yet, and a machine does not begin with less than it was told.
                            return Err(doubt);
                        }
                        globals.push(one);
                    }
                },
                "boot" => wanted.boot.read(&all("order"))?,
                "no-fd-bootchk" => wanted.boot.any_floppy = true,
                "uuid" => wanted.uuid = line::uuid(&o.value).ok_or("failed to parse UUID string: wrong format")?,
                "smbios" => wanted.smbios.read(&Values::of(&o.value, None))?,
                "rtc" => (wanted.clock, wanted.dates) = clock::read(&all("base")).map(|(clock, dates)| (Some(clock), dates))?,
                "S" => stopped = true,
                "sandbox" => sandbox = sandbox::Sandbox::read(&o.value)?,
                "preconfig" => preconfig = true,
                // There is no screen, no sound, no other file and no device that comes by itself.
                "nodefaults" | "no-user-config" | "nographic" => {}
                // It was read before the others, for what they may have to tell.
                "msg" => {}
                "display" | "audio" | "monitor" | "net" | "nic" | "vga" | "vnc" if o.value == "none" => {}
                _ => return Err("that is not there yet".into()),
            }
            Ok(())
        };
        one().map_err(|e| format!("{said}: {e}"))?;
    }
    // By the name with which QEMU is called, it is the one of QEMU.
    let board = board.or_else(boards::by_itself);
    let of_board = board.filter(|b| !b.is_bare() && !b.is_pc());
    for (said, (key, value)) in own {
        let is_its = |b: &boards::Board| b.options.iter().any(|o| o.name == key);
        if of_board.is_some_and(is_its) {
            wanted.options.0.push((key, value));
            continue;
        }
        let mut v = Values(vec![(key, value)]);
        let mut one = || -> Result<(), String> {
            v.of_group("machine")?;
            if let Some(b) = of_board.filter(|_| !["pflash0", "pflash1", "smbios-entry-point-type"].contains(&v.0[0].0.as_str())) {
                return Err(format!("Property '{}-machine.{}' not found", b.name, v.0[0].0));
            }
            let of_small = wanted.small.read(&mut v)?;
            if let Some(b) = board.filter(|b| !b.is_small()) {
                small::not_of(b.name, &of_small)?;
            }
            if let Some(yes) = v.yes("hmat")? {
                wanted.hmat = yes;
            }
            match v.get("smm") {
                None | Some("auto") => {}
                Some(_) => wanted.smm = v.yes("smm")?,
            }
            wanted.maker = v.get("x-oem-id").map(oxhive_engine_tables::own::maker).transpose()?.or(wanted.maker);
            wanted.model = v.get("x-oem-table-id").map(oxhive_engine_tables::own::model).transpose()?.or(wanted.model);
            v.get("smbios-entry-point-type").map_or(Ok(()), |t| wanted.smbios.entry(t))?;
            flashes.extend((0..).zip(["pflash0", "pflash1"]).filter_map(|(n, k)| Some((n, v.get(k)?.to_string()))));
            if let Some(on) = v.yes("fd-bootchk")? {
                wanted.boot.any_floppy = !on;
            }
            if let Some(on) = v.yes("hpet")? {
                wanted.hpet = Some(on);
            }
            Ok(())
        };
        one().map_err(|e| format!("{said}: {e}"))?;
    }
    let mut missing = None;
    let usual = of_board.and_then(|b| b.firmware(orders::architecture()));
    if let Some(name) = usual.filter(|_| bios.as_ref().is_none_or(|o| o.value == "default")) {
        match oxhive_engine_pci::rom::found(name) {
            Some(file) => wanted.bios = open(&file.to_string_lossy()).map_err(|e| format!("{name}: {e}"))?.map_or(Program::Usual, Program::Given),
            None => missing = Some(name),
        }
    } else if let Some(o) = bios {
        let read = if of_board.is_none() {
            wanted.firmware.rom(&o.value)
        } else if o.value == "none" {
            wanted.bios = Program::Nothing;
            Ok(())
        } else {
            let file = oxhive_engine_pci::rom::found(&o.value).unwrap_or_else(|| (&o.value).into());
            open(&file.to_string_lossy()).map(|file| wanted.bios = file.map_or(Program::Usual, Program::Given))
        };
        read.map_err(|e| format!("{}: {e}", o.said()))?;
    }
    if let Some(o) = model {
        let name = o.value.split(',').next().unwrap_or_default();
        if of_board.is_some() {
            wanted.cpu = Some(o.value);
        } else if models::has(name) != Some(true) {
            return Err(format!("{}: unable to find CPU model '{name}'", o.said()));
        }
    }
    flashes.sort();
    for (n, (unit, id)) in (0..).zip(&flashes) {
        if *unit != n || n > 1 {
            return Err(format!("the flash {unit}: there are two of them, 0 and 1, and none is there twice nor without the one before"));
        }
        let node = drives.flash(id)?;
        if of_board.is_some() { wanted.firmware.chip(id, &node) } else { wanted.firmware.flash(id, node) }?;
    }
    for o in later {
        let v = Values::of(&o.value, Some("chardev"));
        let bad = |e: &str| format!("{}: {e}", o.said());
        v.of_group("mon").map_err(|e| bad(&e))?;
        let pretty = v.yes("pretty").map_err(|e| bad(&e))?;
        let speaks = match v.get("mode") {
            Some("control") => Speaks::Qmp(pretty == Some(true)),
            None | Some("readline") if pretty.is_none() => Speaks::People,
            None | Some("readline") => return Err(bad("'pretty' is only for mode=control")),
            Some(m) => return Err(bad(&format!("unknown monitor mode \"{m}\""))),
        };
        let id = v.get("chardev").unwrap_or_default();
        let c = chars.get(id).ok_or_else(|| bad(&format!("chardev \"{id}\" not found")))?;
        let c = c.of_user(matches!(speaks, Speaks::People)).map_err(|e| bad(&e))?;
        monitors.push((c, speaks));
    }
    let bare = board.is_some_and(|b: &boards::Board| b.is_bare());
    if let Some((serial, monitor)) = terminal {
        let bad = |e: String| format!("-nographic: {e}");
        if serial && !bare {
            let (own, person) = chars.short_and_monitor("serial", if monitor { "mon:stdio" } else { "stdio" }).map_err(bad)?;
            serials.push(Some(own));
            monitors.extend(person.map(|m| (m, Speaks::People)));
        } else if monitor {
            monitors.push((chars.short("monitor", "stdio").map_err(bad)?, Speaks::People));
        }
    }
    // As many as were asked for, up to the last one that is there; with nothing said there is one, without a cable.
    if !serials.is_empty() {
        wanted.serials = Some(serials.iter().rposition(Option::is_some).map_or(0, |n| n + 1));
        cables.extend(serials.into_iter().enumerate().filter_map(|(n, c)| Some((format!("serial{n}"), c?))));
    }
    // Those that have somebody at the other end, and no others.
    if parallels.len() > boards::PARALLELS.len() {
        return Err(format!("Too many parallel ports: there are {} at most", boards::PARALLELS.len()));
    }
    wanted.parallels = parallels.iter().map(Option::is_some).collect();
    cables.extend(parallels.into_iter().enumerate().filter_map(|(n, c)| Some((format!("parallel{n}"), c?))));
    wanted.debug = cables.iter().any(|(n, _)| n == "debugcon").then_some(debug_port);
    match (kernel, &disk, &line) {
        (Some(kernel), ..) => wanted.kernel = Some(Kernel { kernel, disk, line: line.unwrap_or_default(), tree, shim }),
        (None, None, None) => {}
        (None, None, Some(_)) => return Err("-append only allowed with -kernel option".into()),
        (None, Some(_), _) => return Err("-initrd only allowed with -kernel option".into()),
    }
    if accels.is_empty() {
        // What is wrong in it is told first, as it is of who asked.
        if let Some(text) = wanted.cpu.as_deref() {
            cpu::still(Some(text), oxhive_engine_models::Places::ONE, false)?;
        }
        return Err("the processors need -accel kvm: there is no other way to run them yet".into());
    }
    // The first one that can be used is.
    let mut kvm = Err(String::new());
    for a in &accels {
        let name = a.get("accel").unwrap_or_default();
        let this = match name {
            "qtest" => Ok(None),
            "kvm" => Kvm::find(a.get("device")).map(Some),
            _ => Err("that is not there yet".into()),
        };
        kvm = this.map_err(|e: String| format!("-accel {name}: {e}"));
        match &kvm {
            Err(e) if accels.len() > 1 => tell!("{e}"),
            _ => break,
        }
    }
    let kvm = kvm?;
    let held = kvm.is_none();
    wanted.held = held;
    // A test needs none: it is itself who puts things there.
    if let Some(name) = missing.filter(|_| !held) {
        return Err(format!("Unable to find the firmware \"{name}\""));
    }
    let board = board.ok_or("No machine specified, and there is no default")?;
    wanted.cpus = board.cpus_usual;
    if let Some((said, v)) = cpus {
        (wanted.cpus, wanted.most, wanted.shape) = smp::read(&v, board.levels, board.sockets_first).map_err(|e| format!("{said}: {e}"))?;
    }
    if board.is_old() {
        wanted.cpu.get_or_insert_with(|| "486".into());
    }
    // With KVM it is known when the processors are made.
    if let Some(text) = wanted.cpu.as_deref().filter(|_| kvm.is_none() && of_board.is_none()) {
        cpu::still(Some(text), wanted.shape.places, board.is_small())?;
    }
    if board.is_bare() {
        // It has no controller, and a drive without a bus is only there.
        for a in ides.extract_if(.., |a| a.values.get("if").is_none()) {
            drives.open_as(&a.values, |n| format!("none{n}")).map_err(|e| format!("{}: {e}", a.said))?;
        }
    }
    if board.drives_by_virtio {
        for a in ides.extract_if(.., |a| a.values.get("if").is_none()) {
            let place = a.values.get("index").map(String::from);
            let id = drives.open_as(&a.values, |n| format!("virtio{}", place.unwrap_or(n.to_string()))).map_err(|e| format!("{}: {e}", a.said))?;
            devices.push(of_virtio(&id)?);
        }
    }
    let plugged = ide::plug(board.ide, &drives, ides, plugs, &devices)?;
    for (n, d) in devices.iter_mut().enumerate() {
        d.options.0.extend(ide::told(&plugged, n).map(|t| ("drives".into(), t)));
    }
    wanted.drives = ide::setups(&plugged);
    if let Some(turns) = ide::turns(board.ide, &plugged) {
        wanted.files.insert("bootorder".into(), Item::bytes(turns));
    }
    wanted.version = board.version;
    wanted.globals = globals.iter().map(Global::parts).collect();
    // After all that may be wrong in what was asked for, as this speaks with another program.
    let tpm = match (tpmdev, tpm_registers) {
        (Some((said, of)), Some((_, registers))) => Some(tpm::Tpm::open(of, registers, &chars, incoming.is_some()).map_err(|e| format!("{said}: {e}"))?),
        (None, Some((said, _))) => return Err(format!("{said}: there is no -tpmdev for it")),
        (Some((said, _)), None) => return Err(format!("{said}: there is no -device tpm-crb or tpm-tis that has it")),
        (None, None) => None,
    };
    if let Some(t) = &tpm {
        wanted.tpm = Some(t.about());
        wanted.files.extend(t.file());
    }
    let mut engine = Engine::new(board, wanted, name, stopped, kvm, actions);
    (engine.chars, engine.cables, engine.drives, engine.devices, engine.plugged) = (chars, cables, drives, devices, plugged);
    engine.tpm = tpm;
    engine.exports = exports::Exports::new(engine.events.clone(), engine.drives.clone());
    engine.devices.iter_mut().for_each(|d| d.with_before(&globals));
    engine.moves.from = incoming;
    engine.folders = roms::Folders::new(folders);
    if let Some(t) = &engine.tpm {
        engine.moves.add("tpm", t.worker.clone());
    }
    for one in kept {
        engine.tree.add("/objects", &one.id.clone(), Arc::new(one)).map_err(|f| f.text)?;
    }
    engine.cards = cards;
    for (said, a) in netdevs {
        engine.nets.add(&a, engine.heard()).map_err(|e| format!("{said}: {e}"))?;
    }
    // Their cards come before the others, as those of the board do.
    // What the drives say of their controllers is by its place among the devices.
    engine.plugged.iter_mut().filter_map(|p| p.on.as_mut()).for_each(|on| *on += if board.card.is_some() { nics.len() } else { 0 });
    for (n, (said, nic)) in nics.into_iter().enumerate() {
        let bad = |e| format!("{said}: {e}");
        let Some(card) = nic.open(&engine.nets, engine.heard(), board.card).map_err(bad)? else {
            tell!("{said}: this machine makes no card of its own, so nobody is at this net. -netdev and -device make one");
            continue;
        };
        let mut made = Device::read(&card).map_err(bad)?;
        made.with_before(&globals);
        made.nic = Some(n);
        engine.devices.insert(n, made);
    }
    for (said, one) in objects {
        things::add(&engine, &one).map_err(|f| format!("{said}: {}", f.text))?;
    }
    for (said, one) in nodes {
        engine.say_nodes(&one).map_err(|e| format!("{said}: {e}"))?;
    }
    Ok(Asked { engine, monitors, qtest, log, held, preconfig, pid, sandbox })
}

/// The device of a drive that asks for one of VirtIO, by the bus that this program has.
fn of_virtio(drive: &str) -> Result<Device, String> {
    Device::read(&Values::of(&format!("virtio-blk,drive={}", drive.replace(',', ",,")), Some("driver")))
}

/// Each test asks first for the order of the bytes, also with `-preconfig`, when there is no machine yet. What comes after that, and has to wait for it. `None` if it closed.
fn before(e: &Engine, from: &mut impl Read, to: &mut impl Write) -> Option<Vec<u8>> {
    const LONGEST: usize = 64;
    let mut line = Vec::new();
    while e.machine().is_none() && line.len() < LONGEST {
        let mut one = [0];
        if from.read(&mut one).ok()? == 0 {
            return None;
        }
        line.push(one[0]);
        if line == b"endianness\n" {
            to.write_all(if e.board.order_here() == Order::Big { b"OK big\n" } else { b"OK little\n" }).ok()?;
            line.clear();
        } else if one[0] == b'\n' {
            break;
        }
    }
    Some(line)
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

fn run() -> Result<u8, String> {
    let text = |e: std::io::Error| e.to_string();
    let options = line::options(std::env::args().skip(1))?;
    if options.iter().any(|o| o.name == "version") {
        println!("Oxhive engine {}, which answers as version 10.0.16 of QEMU", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    if options.iter().any(|o| matches!(o.name, "help" | "h")) {
        print!("The options that this program knows. Some are not there yet, and it says so.\n{}", line::all());
        return Ok(0);
    }
    // Those of a file go where the file was named.
    let mut all = Vec::new();
    for o in options {
        match o.name {
            "readconfig" => all.extend(config::read(&o.value)?),
            _ => all.push(o),
        }
    }
    if let Some(o) = all.iter().rev().find(|o| o.name == "msg") {
        let name = all.iter().rev().find(|o| o.name == "name").and_then(|o| Values::of(&o.value, Some("guest")).get("guest").map(String::from));
        told::How::read(&o.value, name.as_deref()).map_err(|e| format!("{}: {e}", o.said()))?.set();
    }
    // Before anything that somebody could wait for.
    let signals = signals().map_err(text)?;
    let Asked { engine, monitors, qtest, log, held, preconfig, pid, sandbox } = read(all)?;
    let engine = Arc::new(engine);
    // It goes away when this ends, well or not.
    let _pid = match pid {
        Some(path) => {
            std::fs::write(&path, format!("{}\n", std::process::id())).map_err(|e| format!("cannot create PID file: {}", chars::plain(&e)))?;
            Some(chars::Also(path))
        }
        None => None,
    };
    // Before anything of a guest or of an order.
    if let Some(s) = sandbox {
        // Every `-object` is there already. What one of `object-add` would need of the system is refused in one place, before it is tried.
        oxhive_blocks::nbd::tls::load_no_more();
        s.shut().map_err(|e| format!("-sandbox: {e}"))?;
    }
    let e = engine.clone();
    thread::spawn(move || e.hear());
    if !preconfig {
        engine.make().inspect_err(|_| engine.nets.close())?;
    }
    let e = engine.clone();
    thread::spawn(move || signals(e));
    let e = Arc::downgrade(&engine);
    engine.chars.begin(Arc::new(move || {
        if let Some(e) = e.upgrade() {
            e.end(false, "host-qmp-quit", true);
        }
    }));
    // Whoever is outside may close its channel, and the machine goes on.
    for (end, speaks) in monitors {
        let e = engine.clone();
        thread::spawn(move || {
            end.each(|from, to| {
                let _ = match speaks {
                    Speaks::Qmp(pretty) => Channel::serve(&*e, &e.events, from, to, pretty),
                    Speaks::People => serve(&*e, people::OWN, from, to),
                };
            })
        });
    }
    if let Some(end) = qtest {
        let (e, mut log) = (engine.clone(), log);
        thread::spawn(move || {
            end.each(|mut from, mut to| {
                let Some(first) = before(&e, &mut from, &mut to) else { return };
                let Some(machine) = e.made() else { return };
                let from = std::io::Cursor::new(first).chain(from);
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
    let code = engine.wait_for_the_end();
    drop(ended);
    Ok(code)
}

fn main() -> ExitCode {
    if std::env::args_os().nth(1).is_some_and(|a| a == "--absent") {
        absent::all(engine::ALL, orders::architecture()).iter().for_each(|l| println!("{l}"));
        return ExitCode::SUCCESS;
    }
    processors::few_heaps();
    let ended = run();
    chars::leave_terminal();
    match ended {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            let me = std::env::args().next().unwrap_or_default();
            tell!("{me}: {e}");
            ExitCode::FAILURE
        }
    }
}
