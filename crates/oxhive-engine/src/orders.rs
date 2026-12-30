// Spec: docs/engine-specs/qmp.md
//! What a machine answers when it is asked for something or how it is. The drives, the character devices and the tree have theirs in their own files; what each order takes and gives is in the tables of
//! `oxhive-engine-talk`.
//!
//! **An answer is true, or it is an error.** What is not there yet is an empty list only when an empty list is what there is.
use crate::boards::{self, BOARDS, Board, MEMORY};
use crate::chars;
use crate::engine::Engine;
use crate::line::{self, GROUPS, What};
use crate::processors::Processors;
use oxhive_engine_base::Memory;
use oxhive_engine_talk::json::{self, Json, Object, nothing, object, whole, yes};
use oxhive_engine_talk::qmp::{Event, Fault, Kind, Order, events, orders};
use std::io::Write;
use std::sync::OnceLock;

type Answer = Result<Json, Fault>;

/// The one whose machines this program makes, by its own name: `qemu-system-aarch64`. With another name, that of this computer.
pub fn architecture() -> &'static str {
    static IS: OnceLock<&str> = OnceLock::new();
    IS.get_or_init(|| {
        let name = std::env::args_os().next().and_then(|p| std::path::Path::new(&p).file_name()?.to_str().map(String::from)).unwrap_or_default();
        known(name.strip_prefix("qemu-system-").unwrap_or_default()).unwrap_or(std::env::consts::ARCH)
    })
}
/// One of those that `query-target` may answer.
fn known(name: &str) -> Option<&'static str> {
    let Kind::Object(fields) = orders::QUERY_TARGET[0].gives else { return None };
    let Kind::Word(all) = fields.members.first()?.kind else { return None };
    all.iter().find(|w| w.name == name).map(|w| w.name.text())
}

/// The version of QEMU whose orders and tests are answered.
pub fn version() -> Json {
    let of = object([("major", 10.into()), ("minor", 0.into()), ("micro", 16.into())]);
    object([("qemu", of), ("package", concat!("Oxhive ", env!("CARGO_PKG_VERSION")).into())])
}

fn empty(_: &Engine, _: &Object) -> Answer {
    Ok(Json::List(Vec::new()))
}
/// The node of a processor, if there are nodes.
fn node_of(e: &Engine, n: u32) -> Option<u32> {
    e.nodes()?.of.get(n as usize).copied()
}
/// What `info` prints.
fn text(of: impl Into<String>) -> Json {
    object([("human-readable-text", of.into().into())])
}
/// The parts of a piece of the memory that are in one piece each, as it can be read at once only so.
fn parts(all: &Memory, from: u64, len: u64) -> Result<Vec<(u64, u64)>, String> {
    let end = from.checked_add(len).ok_or("that is more than there may be")?;
    let (mut at, mut parts) = (from, Vec::new());
    while at < end {
        let next = all.pieces().filter(|(start, ..)| *start <= at).map(|(start, piece, _)| start + piece.len() as u64).filter(|e| *e > at).max();
        let next = next.ok_or_else(|| format!("there is no memory at {at:#x}"))?.min(end);
        parts.push((at, next));
        at = next;
    }
    Ok(parts)
}
/// Writes pieces of the memory in a file. They were looked for before, so that the file is not touched if one is not there.
fn save(all: &Memory, parts: &[(u64, u64)], path: &str) -> Result<(), String> {
    let bad = |e: std::io::Error| format!("Could not write '{path}': {}", chars::plain(&e));
    let mut file = std::fs::File::create(path).map_err(bad)?;
    let mut bytes = vec![0; parts.iter().map(|(at, end)| end - at).max().unwrap_or(0).min(1 << 20) as usize];
    for &(mut at, end) in parts {
        while at < end {
            let n = (end - at).min(bytes.len() as u64) as usize;
            all.read(at, &mut bytes[..n]).map_err(|_| format!("there is no memory at {at:#x}"))?;
            file.write_all(&bytes[..n]).map_err(bad)?;
            at += n as u64;
        }
    }
    Ok(())
}
/// How many processors a machine has, also when nobody runs them.
pub fn processors(e: &Engine) -> usize {
    if e.board.is_bare() || e.machine().is_none() { 0 } else { e.processors.get().map_or(e.wanted.cpus as usize, |p| p.list().len()) }
}
/// Where in the memory of the machine is what a processor sees from an address on: the beginning and the end of each part, one behind the other. `None`: it does not see all of it.
/// One that nobody runs is as it was turned on, and sees the memory as it is.
pub fn seen(e: &Engine, cpu: usize, from: u64, len: u64) -> Result<Option<Vec<(u64, u64)>>, String> {
    /// How many it is asked for at once.
    const PAGES: u64 = 512;
    let Some(end) = from.checked_add(len) else { return Ok(None) };
    let Some(all) = e.processors.get() else { return Ok(Some(vec![(from, end)])) };
    let (mut at, mut parts) = (from, Vec::<(u64, u64)>::new());
    while at < end {
        let pages = ((end - 1) / 4096 - at / 4096 + 1).min(PAGES) as usize;
        for page in all.sees(cpu, at, pages).map_err(|r| r.to_string())? {
            let Some(page) = page else { return Ok(None) };
            let n = (4096 - at % 4096).min(end - at);
            let start = page + at % 4096;
            match parts.last_mut() {
                Some(last) if last.1 == start => last.1 += n,
                _ => parts.push((start, start + n)),
            }
            at += n;
        }
    }
    Ok(Some(parts))
}
/// Writes in a file what a processor sees.
pub fn keep(e: &Engine, cpu: i64, from: u64, len: u64, path: &str) -> Result<(), Fault> {
    let cpu = usize::try_from(cpu).ok().filter(|n| *n < processors(e)).ok_or("Parameter 'cpu-index' expects a CPU number")?;
    // The words are those of the original.
    let bad = || format!("Invalid addr {from:#018x}/size {len} specified");
    let all = e.machine().ok_or("there is no machine yet")?.memory();
    let mut pieces = Vec::new();
    for (at, end) in seen(e, cpu, from, len)?.ok_or_else(bad)? {
        pieces.extend(parts(&all, at, end - at).map_err(|_| bad())?);
    }
    Ok(save(&all, &pieces, path)?)
}
/// In the other architectures it is another thing, that is not there yet.
fn takes_nmi() -> bool {
    matches!(architecture(), "x86_64" | "i386")
}
/// What a watchdog may be told to do.
fn is_done(action: &str) -> Result<(), Fault> {
    if action == "inject-nmi" && !takes_nmi() { Err(format!("watchdog={action} is not there yet").into()) } else { Ok(()) }
}
/// What a machine is told to do when something happens to it has to be something that it can do.
pub fn actions_are_there(a: &Object) -> Result<(), Fault> {
    a.get("watchdog").and_then(Json::text).map_or(Ok(()), is_done)
}
/// A board with chips has something to tell, and they do not tell it yet.
fn of_chips(e: &Engine, _: &Object) -> Answer {
    if e.board.is_bare() { Ok(text("")) } else { Err("the controllers of this machine do not tell how they are yet".into()) }
}

pub const ORDERS: &[Order<Engine>] = &[
    // The program.
    Order::new(orders::QUERY_VERSION, |_, _| Ok(version())),
    Order::new(orders::QUERY_TARGET, |_, _| Ok(object([("arch", architecture().into())]))),
    Order::new(orders::QUERY_COMMAND_LINE_OPTIONS, |_, a| {
        let one = a.get("option").and_then(Json::text);
        let all: Vec<Json> = GROUPS.iter().filter(|g| one.is_none_or(|n| n == g.name)).map(|g| {
            let keys = g.keys.iter().map(|(name, what)| {
                let what = match what {
                    What::Text => "string",
                    What::Yes => "boolean",
                    What::Number => "number",
                    What::Size => "size",
                };
                object([("name", (*name).into()), ("type", what.into())])
            });
            object([("option", g.name.into()), ("parameters", Json::List(keys.collect()))])
        }).collect();
        if all.is_empty() { Err("there is no such option, or it is not there yet".into()) } else { Ok(Json::List(all)) }
    }),
    Order::new(orders::QUERY_YANK, empty),
    Order::new(orders::QUERY_STATS_SCHEMAS, empty),
    Order::new(orders::QUERY_MACHINES, |_, a| {
        let more = yes(a, "compat-props") == Some(true);
        Ok(Json::List(BOARDS.iter().filter(|b| b.is_here()).map(|b| machine(b, more)).collect()))
    }),
    // The machine and its life.
    Order::new(orders::QUERY_NAME, |e, _| Ok(object(e.name.iter().map(|n| ("name", n.as_str().into()))))),
    Order::new(orders::QUERY_UUID, |e, _| Ok(object([("UUID", line::uuid_text(&e.wanted.uuid).into())]))),
    Order::new(orders::QUERY_STATUS, |e, _| {
        let status = e.now().status;
        Ok(object([("running", (status == "running").into()), ("status", status.into())]))
    }),
    Order::new(orders::QUERY_CURRENT_MACHINE, |_, _| Ok(object([("wakeup-suspend-support", false.into())]))),
    Order::new(orders::QUERY_KVM, |e, _| Ok(object([("enabled", e.has_kvm().into()), ("present", (architecture() == std::env::consts::ARCH && cfg!(target_arch = "x86_64")).into())]))),
    Order::new(orders::QUERY_REPLAY, |_, _| Ok(object([("mode", "none".into()), ("icount", 0.into())]))),
    Order::new(orders::QUERY_ACPI_OSPM_STATUS, |_, _| Err("this machine has no ACPI device that takes others while it runs".into())),
    Order::new(orders::QUERY_VM_GENERATION_ID, |e, _| match &e.wanted.generation {
        Some(id) => Ok(object([("guid", line::uuid_text(id).into())])),
        None => Err("VM Generation ID device not found".into()),
    }),
    Order::new(orders::STOP, |e, _| {
        e.go(false)?;
        Ok(nothing())
    }),
    Order::new(orders::CONT, |e, _| {
        e.go(true)?;
        Ok(nothing())
    }),
    Order::new(orders::SYSTEM_RESET, |e, _| {
        e.restart(e.now(), false, "host-qmp-system-reset")?;
        Ok(nothing())
    }),
    Order::new(orders::SYSTEM_POWERDOWN, |e, _| {
        e.press();
        Ok(nothing())
    }),
    Order::lacking(orders::SET_ACTION, "not watchdog=inject-nmi outside of x86", |e, a| {
        actions_are_there(a)?;
        e.now().actions.extend(a.iter().filter_map(|(k, v)| Some((k.to_string(), v.text()?.to_string()))));
        Ok(nothing())
    }),
    Order::lacking(orders::WATCHDOG_SET_ACTION, "not inject-nmi outside of x86", |e, a| {
        let action = a.get("action").and_then(Json::text).unwrap_or("reset");
        is_done(action)?;
        e.now().actions.push(("watchdog".into(), action.into()));
        Ok(nothing())
    }),
    Order::lacking(orders::SYSTEM_WAKEUP, "no machine sleeps yet", |_, _| Err("Unable to wake up: guest is not in suspended state".into())),
    Order::lacking(orders::INJECT_NMI, "outside of x86 it is refused", |e, _| {
        if !takes_nmi() {
            return Err("the processors of this architecture have no such interrupt here yet".into());
        }
        if e.board.is_bare() {
            return Err("this machine has nobody to interrupt".into());
        }
        // In a test nobody runs them.
        if let Some(all) = e.processors.get() {
            all.nmi().map_err(|r| r.to_string())?;
        }
        Ok(nothing())
    }),
    Order::new(orders::X_EXIT_PRECONFIG, |e, _| {
        if e.machine().is_some() {
            return Err("The command is permitted only before machine initialization".into());
        }
        e.make()?;
        Ok(nothing())
    }),
    Order::new(orders::QUIT, |e, _| {
        e.end(false, "host-qmp-quit", false);
        Ok(nothing())
    }),
    // Its processors.
    Order::new(orders::QUERY_CPUS_FAST, |e, _| {
        // In a test nobody runs them, and they are there.
        let still = || if e.board.is_bare() || e.machine().is_none() { Vec::new() } else { vec![std::process::id(); e.wanted.cpus as usize] };
        let all = e.processors.get().map_or_else(still, Processors::list);
        Ok(Json::List(all.into_iter().zip(0u32..).map(|(thread, n)| {
            object([
                ("cpu-index", n.into()),
                ("qom-path", format!("/machine/unattached/device[{n}]").into()),
                ("thread-id", thread.into()),
                ("props", e.wanted.shape.props(n, node_of(e, n))),
                ("target", architecture().into()),
            ])
        }).collect()))
    }),
    Order::new(orders::QUERY_HOTPLUGGABLE_CPUS, |_, _| Err("machine does not support hot-plugging CPUs".into())),
    Order::new(orders::QUERY_IOTHREADS, empty),
    Order::new(orders::X_QUERY_JIT, |_, _| Err("this program does not translate: its processors are those of KVM".into())),
    Order::new(orders::X_QUERY_OPCOUNT, |_, _| Err("this program does not translate: its processors are those of KVM".into())),
    Order::new(orders::SET_NUMA_NODE, |e, a| {
        e.say_nodes(a)?;
        Ok(nothing())
    }),
    Order::new(orders::X_QUERY_NUMA, |e, _| {
        let Some(all) = e.nodes() else { return Ok(text("no nodes\n")) };
        let its = |n: usize| all.of.iter().take(e.wanted.cpus as usize).enumerate().filter(move |(_, node)| **node as usize == n).map(|(cpu, _)| format!(" {cpu}")).collect::<String>();
        let one = |(n, memory): (usize, &u64)| format!("node {n} cpus:{}\nnode {n} size: {} MB\nnode {n} plugged: 0 MB\n", its(n), memory >> 20);
        Ok(text(format!("{} nodes\n{}", all.memory.len(), all.memory.iter().enumerate().map(one).collect::<String>())))
    }),
    Order::lacking(orders::X_QUERY_IRQ, "a machine with chips refuses it", of_chips),
    Order::lacking(orders::X_QUERY_INTERRUPT_CONTROLLERS, "a machine with chips refuses it", of_chips),
    // Its memory.
    Order::new(orders::QUERY_MEMORY_SIZE_SUMMARY, |e, _| {
        let given = e.wanted.memory.unwrap_or(if e.board.is_bare() { 0 } else { MEMORY });
        // Only where memory can be put while it runs is it said how much was.
        let more = matches!(architecture(), "aarch64" | "arm" | "i386" | "loongarch64" | "ppc64" | "s390x" | "x86_64").then(|| ("plugged-memory", 0.into()));
        Ok(object([("base-memory", given.into())].into_iter().chain(more)))
    }),
    Order::new(orders::PMEMSAVE, |e, a| {
        let number = |key| whole::<u64>(a, key).unwrap_or(0);
        let all = e.machine().ok_or("there is no machine yet")?.memory();
        save(&all, &parts(&all, number("val"), number("size"))?, json::text(a, "filename"))?;
        Ok(nothing())
    }),
    Order::new(orders::MEMSAVE, |e, a| {
        let number = |key| whole::<u64>(a, key).unwrap_or(0);
        keep(e, whole(a, "cpu-index").unwrap_or(0), number("val"), number("size"), json::text(a, "filename"))?;
        Ok(nothing())
    }),
    Order::new(orders::QUERY_MEMORY_DEVICES, empty),
    Order::new(orders::QUERY_BALLOON, |_, _| Err(Fault::new("DeviceNotActive", "No balloon device has been activated"))),
    Order::new(orders::QUERY_HV_BALLOON_STATUS_REPORT, |_, _| Err("there is no balloon of Hyper-V".into())),
    Order::new(orders::QUERY_DUMP, |_, _| Ok(object([("status", "none".into()), ("completed", 0.into()), ("total", 0.into())]))),
    // None of them is written yet.
    Order::new(orders::QUERY_DUMP_GUEST_MEMORY_CAPABILITY, |_, _| Ok(object([("formats", Json::List(Vec::new()))]))),
    Order::new(orders::X_QUERY_RAMBLOCK, |e, _| {
        let all = e.machine().map(|m| m.memory()).unwrap_or_default();
        Ok(text(all.pieces().map(|(at, piece, read_only)| format!("{at:#018x}  {:#x} bytes{}\n", piece.len(), if read_only { ", only to read" } else { "" })).collect::<String>()))
    }),
    Order::new(orders::X_QUERY_ROMS, |e, _| Ok(text(if e.wanted.firmware.is_empty() { String::new() } else { format!("the firmware: {} bytes\n", e.wanted.firmware.len()) }))),
    // Its devices.
    Order::new(orders::QUERY_CRYPTODEV, empty),
    Order::new(orders::QUERY_AUDIODEVS, empty),
    Order::new(orders::QUERY_PR_MANAGERS, empty),
    Order::new(orders::QUERY_RX_FILTER, empty),
    Order::new(orders::X_QUERY_USB, |_, _| Err("this machine has no USB".into())),
    Order::new(orders::XEN_EVENT_LIST, |_, _| Err("this machine has no event channels of Xen".into())),
    // What is seen of it.
    Order::new(orders::QUERY_MICE, |e, _| {
        // That of the controller of the keyboard, which every PC has.
        let one = object([("name", "PS/2 mouse".into()), ("index", 0.into()), ("current", true.into()), ("absolute", false.into())]);
        Ok(Json::List(if e.board.is_bare() { Vec::new() } else { vec![one] }))
    }),
    Order::new(orders::QUERY_DISPLAY_OPTIONS, |_, _| Ok(object([("type", "none".into())]))),
    Order::new(orders::QUERY_VNC, |_, _| Ok(object([("enabled", false.into())]))),
    Order::new(orders::QUERY_VNC_SERVERS, empty),
    Order::new(orders::QUERY_SPICE, |_, _| Ok(object([("enabled", false.into()), ("migrated", false.into()), ("mouse-mode", "client".into())]))),
    // Moving it to another node.
    Order::new(orders::MIGRATE_PAUSE, |_, _| Err("this machine is not being moved with its memory behind it".into())),
    Order::new(orders::QUERY_MIGRATE_CAPABILITIES, |_, _| {
        let Kind::List(of) = orders::QUERY_MIGRATE_CAPABILITIES[0].gives else { return Err("the table is another".into()) };
        let Kind::Object(of) = of.kind() else { return Err("the table is another".into()) };
        let all = of.members.iter().find_map(|m| if let Kind::Word(all) = m.kind { Some(all.all()) } else { None }).unwrap_or_default();
        Ok(Json::List(all.iter().map(|w| object([("capability", w.name.into()), ("state", false.into())])).collect()))
    }),
    Order::new(orders::QUERY_MIGRATE_PARAMETERS, |_, _| Ok(moving())),
    Order::new(orders::QUERY_MIGRATIONTHREADS, empty),
    Order::new(orders::QUERY_DIRTY_RATE, |_, a| {
        Ok(object([
            ("status", "unstarted".into()),
            ("start-time", 0.into()),
            ("calc-time", 0.into()),
            ("calc-time-unit", a.get("calc-time-unit").and_then(Json::text).unwrap_or("second").into()),
            ("sample-pages", 0.into()),
            ("mode", "page-sampling".into()),
        ]))
    }),
    Order::new(orders::QUERY_COLO_STATUS, |_, _| Ok(object([("mode", "none".into()), ("last-mode", "none".into()), ("reason", "none".into())]))),
    Order::new(orders::QUERY_XEN_REPLICATION_STATUS, |_, _| Ok(object([("error", false.into())]))),
];

fn machine(b: &Board, more: bool) -> Json {
    let of = [
        ("name", b.name.into()),
        ("cpu-max", b.cpus.into()),
        ("hotpluggable-cpus", false.into()),
        ("numa-mem-supported", false.into()),
        ("deprecated", b.deprecated.into()),
        ("acpi", (!b.is_bare()).into()),
    ];
    let one = boards::by_itself().is_some_and(|d| d.name == b.name).then(|| ("is-default", true.into()));
    let more_of = b.alias.map(|a| ("alias", a.into())).into_iter().chain(one).chain((!b.is_bare()).then(|| ("default-ram-id", if b.is_small() { "microvm.ram" } else { "pc.ram" }.into())));
    object(of.into_iter().chain(more_of).chain(more.then(|| ("compat-props", Json::List(Vec::new())))))
}

/// How a machine would be moved if nobody says otherwise. The times are in thousandths of a second, the amounts in bytes, and what is throttled in hundredths.
fn moving() -> Json {
    object([
        ("mode", "normal".into()),
        ("max-bandwidth", (128u64 << 20).into()),
        ("max-postcopy-bandwidth", 0.into()),
        ("avail-switchover-bandwidth", 0.into()),
        ("downtime-limit", 300.into()),
        ("xbzrle-cache-size", (64u64 << 20).into()),
        ("direct-io", false.into()),
        ("zero-page-detection", "multifd".into()),
        ("multifd-channels", 2.into()),
        ("multifd-compression", "none".into()),
        ("multifd-zlib-level", 1.into()),
        ("multifd-zstd-level", 1.into()),
        ("multifd-qatzip-level", 1.into()),
        ("tls-creds", "".into()),
        ("tls-hostname", "".into()),
        ("tls-authz", "".into()),
        ("announce-initial", 50.into()),
        ("announce-step", 100.into()),
        ("announce-max", 550.into()),
        ("announce-rounds", 5.into()),
        ("throttle-trigger-threshold", 50.into()),
        ("cpu-throttle-initial", 20.into()),
        ("cpu-throttle-increment", 10.into()),
        ("cpu-throttle-tailslow", false.into()),
        ("max-cpu-throttle", 99.into()),
        ("vcpu-dirty-limit", 1.into()),
        ("x-vcpu-dirty-limit-period", 1000.into()),
        ("x-checkpoint-delay", 20000.into()),
    ])
}

/// Those that are told.
pub static EVENTS: &[Event] = &[events::RESUME, events::STOP, events::RESET, events::POWERDOWN, events::SHUTDOWN, events::GUEST_PANICKED, events::GUEST_CRASHLOADED, events::GUEST_PVSHUTDOWN, events::WATCHDOG, events::BLOCK_IO_ERROR, events::DEVICE_DELETED, events::NETDEV_STREAM_CONNECTED, events::NETDEV_STREAM_DISCONNECTED];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boards::Wanted;
    use oxhive_engine_talk::json::parse;
    use oxhive_engine_talk::qmp::Channel;
    use std::collections::HashMap;
    use std::io;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Said(Arc<Mutex<Vec<u8>>>);
    impl io::Write for Said {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// The answers of a machine without anything to these orders, one after another.
    fn ask(all: &str) -> Vec<Json> {
        let e = Engine::new(BOARDS.iter().find(|b| b.is_bare()).unwrap(), Wanted { cpus: 1, held: true, ..Wanted::default() }, None, true, None, Vec::new());
        e.make().unwrap();
        let said = Said::default();
        Channel::serve(&e, &e.events, format!("{{'execute': 'qmp_capabilities'}}{all}").as_bytes(), said.clone(), false).unwrap();
        let text = String::from_utf8(said.0.lock().unwrap().clone()).unwrap();
        text.lines().skip(2).map(|l| parse(l.as_bytes()).unwrap()).collect()
    }

    /// Each one that needs nothing, with the class of its fault: what its table says that it gives is looked at by the channel, as this is not a program for use.
    #[test]
    fn all_that_can_be_asked_of_an_empty_machine() {
        let schema = ask("{'execute': 'query-qmp-schema'}").remove(0);
        let list = schema.get("return").and_then(Json::list).unwrap();
        let text = |o: &Json, k: &str| o.get(k).and_then(Json::text).unwrap_or_default().to_string();
        let types: HashMap<String, &Json> = list.iter().map(|o| (text(o, "name"), o)).collect();
        let free = |o: &Json, k: &str| types[&text(o, k)].get("members").and_then(Json::list).is_some_and(|m| m.iter().all(|m| m.get("default").is_some()));
        let names: Vec<String> = list.iter().filter(|o| text(o, "meta-type") == "command" && free(o, "arg-type") && !free(o, "ret-type")).map(|o| text(o, "name")).collect();
        assert!(names.len() > 40, "{names:?}");
        let answers = ask(&names.iter().map(|n| format!("{{'execute': '{n}', 'id': '{n}'}}")).collect::<String>());
        assert_eq!(answers.len(), names.len());
        let faults = [
            ("add-fd", "GenericError"),
            ("query-acpi-ospm-status", "GenericError"),
            ("query-balloon", "DeviceNotActive"),
            ("query-hotpluggable-cpus", "GenericError"),
            ("query-hv-balloon-status-report", "GenericError"),
            ("query-sgx", "GenericError"),
            ("query-vm-generation-id", "GenericError"),
            ("x-query-jit", "GenericError"),
            ("x-query-opcount", "GenericError"),
            ("x-query-usb", "GenericError"),
            ("xen-event-list", "GenericError"),
        ];
        // What this node has of SGX is of the node.
        let others: Vec<_> = names.iter().zip(&answers).filter(|(name, _)| *name != "query-sgx-capabilities").filter(|(name, a)| a.get("error").map(|f| text(f, "class")).as_deref() != faults.iter().find(|(n, _)| n == name).map(|(_, c)| *c)).collect();
        assert!(others.is_empty(), "{others:?}");
    }

    #[test]
    fn its_architecture() {
        assert_eq!((known("x86_64"), known("rx"), known("x86")), (Some("x86_64"), Some("rx"), None));
        assert_eq!(known(architecture()), Some(architecture()));
    }
}
