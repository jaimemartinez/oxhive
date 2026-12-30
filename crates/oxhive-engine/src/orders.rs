// Spec: docs/engine-specs/qmp.md
//! What a machine answers when it is asked for something or how it is. The drives, the character devices and the tree have theirs in their own files; what each order takes and gives is in the tables of
//! `oxhive-engine-talk`.
//!
//! **An answer is true, or it is an error.** What is not there yet is an empty list only when an empty list is what there is.
use crate::boards::{self, BOARDS, Board};
use crate::chars;
use crate::engine::Engine;
use crate::line::{self, GROUPS, What};
use crate::processors::Processors;
use oxhive_engine_base::Memory;
use oxhive_engine_boards::board::CorePlace;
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
/// Writes a piece of the memory in a file. All of it has to be there before the file is touched.
fn save(all: &Memory, from: u64, len: u64, path: &str) -> Result<(), String> {
    let end = from.checked_add(len).ok_or("that is more than there may be")?;
    // Each part is in one piece, as it can be read at once only so.
    let (mut at, mut parts) = (from, Vec::new());
    while at < end {
        let next = all.pieces().filter(|(start, ..)| *start <= at).map(|(start, piece, _)| start + piece.len() as u64).filter(|e| *e > at).max();
        let next = next.ok_or_else(|| format!("there is no memory at {at:#x}"))?.min(end);
        parts.push((at, next));
        at = next;
    }
    let bad = |e: std::io::Error| format!("Could not write '{path}': {}", chars::plain(&e));
    let mut file = std::fs::File::create(path).map_err(bad)?;
    let mut bytes = vec![0; len.min(1 << 20) as usize];
    for (mut at, end) in parts {
        while at < end {
            let n = (end - at).min(bytes.len() as u64) as usize;
            all.read(at, &mut bytes[..n]).map_err(|_| format!("there is no memory at {at:#x}"))?;
            file.write_all(&bytes[..n]).map_err(bad)?;
            at += n as u64;
        }
    }
    Ok(())
}
/// What a machine is told to do when something happens to it has to be something that it can do.
pub fn actions_are_there(a: &Object) -> Result<(), Fault> {
    match a.get("watchdog").and_then(Json::text) {
        Some(what @ "inject-nmi") => Err(format!("watchdog={what} is not there yet").into()),
        _ => Ok(()),
    }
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
    Order::lacking(orders::SET_ACTION, "not watchdog=inject-nmi", |e, a| {
        actions_are_there(a)?;
        e.now().actions.extend(a.iter().filter_map(|(k, v)| Some((k.to_string(), v.text()?.to_string()))));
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
        // Those that a board says itself, with their paths.
        let places: Vec<String> = e.places.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|p| p.path.clone()).collect();
        let cores = e.cores().unwrap_or_default();
        let of_core = |path: &str| cores.iter().find(|c| c.path.as_ref().is_some_and(|c| path.strip_prefix(c.as_str()).is_some_and(|rest| rest.starts_with('/')))).map(props);
        let all = if places.is_empty() { e.processors.get().map_or_else(still, Processors::list) } else { vec![std::process::id(); places.len()] };
        Ok(Json::List(all.into_iter().zip(0u32..).map(|(thread, n)| {
            let path = places.get(n as usize).cloned().unwrap_or_else(|| format!("/machine/unattached/device[{n}]"));
            let props = of_core(&path).unwrap_or_else(|| e.wanted.shape.props(n, node_of(e, n)));
            object([
                ("cpu-index", n.into()),
                ("qom-path", path.into()),
                ("thread-id", thread.into()),
                ("props", props),
                ("target", architecture().into()),
            ])
        }).collect()))
    }),
    Order::new(orders::QUERY_HOTPLUGGABLE_CPUS, |e, _| {
        let all = e.cores().ok_or("machine does not support hot-plugging CPUs")?;
        Ok(Json::List(all.iter().map(|c| {
            let path = c.path.as_ref().map(|p| ("qom-path", p.as_str().into()));
            object([("props", props(c)), ("vcpus-count", c.processors.into())].into_iter().chain(path).chain([("type", c.kind.as_str().into())]))
        }).collect()))
    }),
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
        let given = e.board.memory_of(&e.wanted);
        // Only where memory can be put while it runs is it said how much was.
        let more = matches!(architecture(), "aarch64" | "arm" | "i386" | "loongarch64" | "ppc64" | "s390x" | "x86_64").then(|| ("plugged-memory", 0.into()));
        Ok(object([("base-memory", given.into())].into_iter().chain(more)))
    }),
    Order::new(orders::PMEMSAVE, |e, a| {
        let number = |key| whole::<u64>(a, key).unwrap_or(0);
        save(&e.machine().ok_or("there is no machine yet")?.memory(), number("val"), number("size"), json::text(a, "filename"))?;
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
    Order::new(orders::X_QUERY_USB, |e, _| match (e.machine(), e.usb()) {
        (Some(machine), Some(usb)) => Ok(text(usb.told(machine)?)),
        _ => Err("USB support not enabled".into()),
    }),
    Order::new(orders::XEN_EVENT_LIST, |_, _| Err("this machine has no event channels of Xen".into())),
    // What is seen of it.
    Order::new(orders::QUERY_MICE, |e, _| {
        // That of the controller of the keyboard, which every PC has.
        let one = object([("name", "PS/2 mouse".into()), ("index", 0.into()), ("current", true.into()), ("absolute", false.into())]);
        Ok(Json::List(if e.board.is_pc() { vec![one] } else { Vec::new() }))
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

/// What says which one a core is.
fn props(of: &CorePlace) -> Json {
    object(of.props.iter().map(|(name, n)| (*name, (*n).into())))
}

fn machine(b: &Board, more: bool) -> Json {
    let of = [
        ("name", b.name.into()),
        ("cpu-max", b.cpus.into()),
        ("hotpluggable-cpus", b.hotplugs_cpus.into()),
        ("numa-mem-supported", b.numa.into()),
        ("deprecated", b.deprecated.into()),
        ("acpi", b.acpi.into()),
    ];
    let cpu = b.on(architecture()).map(|o| o.cpu).filter(|c| !c.is_empty());
    let some = [("alias", b.aliases.first().copied()), ("default-cpu-type", cpu), ("default-ram-id", b.ram)].into_iter().filter_map(|(k, v)| Some((k, v?.into())));
    let one = boards::by_itself().is_some_and(|d| d.name == b.name).then(|| ("is-default", true.into()));
    object(of.into_iter().chain(one).chain(some).chain(more.then(|| ("compat-props", Json::List(Vec::new())))))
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
pub static EVENTS: &[Event] = &[events::RESUME, events::STOP, events::RESET, events::POWERDOWN, events::SHUTDOWN, events::GUEST_PANICKED, events::GUEST_CRASHLOADED, events::GUEST_PVSHUTDOWN, events::WATCHDOG, events::BLOCK_IO_ERROR, events::DEVICE_DELETED, events::NETDEV_STREAM_CONNECTED, events::NETDEV_STREAM_DISCONNECTED, events::RTC_CHANGE];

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
