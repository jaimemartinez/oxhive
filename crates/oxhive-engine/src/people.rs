// Spec: docs/engine-specs/hmp.md
//! The orders of the monitor for people that QMP does not have, and the way to that monitor from QMP.
use crate::engine::Engine;
use crate::line::Values;
use crate::orders::{keep, processors, seen};
use crate::{chars, things};
use oxhive_engine_base::{Order as Ends, Space};
use oxhive_engine_talk::json::{Json, Object, text, whole};
use oxhive_engine_talk::people::{Look, Own, memory, number, port, run};
use oxhive_engine_talk::qmp::{Fault, Order, orders};

pub const ORDERS: &[Order<Engine>] = &[Order::new(orders::HUMAN_MONITOR_COMMAND, |e, a| {
    let cpu = match whole(a, "cpu-index") {
        Some(n) => has_processor(e, n).map(|()| n)?,
        None => 0,
    };
    Ok(run(e, OWN, text(a, "command-line"), &mut Look::at(cpu)).replace('\n', "\r\n").into())
})];

fn has_processor(e: &Engine, n: i64) -> Result<(), Fault> {
    let all = processors(e);
    if usize::try_from(n).is_ok_and(|n| n < all) { Ok(()) } else { Err(format!("there is no processor {n}: this machine has {all}").into()) }
}
fn address(a: &Object, key: &str) -> u64 {
    whole::<i64>(a, key).unwrap_or(0) as u64
}
/// The port, of 16 bits, and how many bytes.
fn door(e: &Engine, a: &Object, look: &Look) -> Result<(u64, usize), Fault> {
    if e.board.is_bare() {
        return Err("this machine has no ports".into());
    }
    if a.has("index") {
        return Err("an index is not there yet".into());
    }
    Ok((address(a, "addr") & 0xffff, port(look)))
}
fn on_machine(e: &Engine) -> Result<&std::sync::Arc<oxhive_engine_base::Machine>, Fault> {
    e.machine().ok_or_else(|| "there is no machine yet".into())
}

pub const OWN: &[Own<Engine>] = &[
    ("cpu", |e, a, look| {
        let n = whole(a, "index").unwrap_or(0);
        has_processor(e, n)?;
        look.cpu = n;
        Ok(String::new())
    }),
    // Only memory is read: a device could take it for something that the guest does.
    ("xp", |e, a, look| {
        let all = on_machine(e)?.memory();
        memory(look, whole(a, "format").unwrap_or(1), address(a, "addr"), e.board.order == Ends::Little, |at, bytes| all.read(at, bytes).is_ok())
    }),
    ("x", |e, a, look| {
        let all = on_machine(e)?.memory();
        has_processor(e, look.cpu)?;
        let cpu = look.cpu as usize;
        memory(look, whole(a, "format").unwrap_or(1), address(a, "addr"), e.board.order == Ends::Little, |at, bytes| {
            let Ok(Some(parts)) = seen(e, cpu, at, bytes.len() as u64) else { return false };
            let mut left = bytes;
            parts.into_iter().all(|(at, end)| {
                let (now, rest) = std::mem::take(&mut left).split_at_mut((end - at) as usize);
                left = rest;
                all.read(at, now).is_ok()
            })
        })
    }),
    ("gva2gpa", |e, a, look| {
        has_processor(e, look.cpu)?;
        let at = seen(e, look.cpu as usize, address(a, "addr"), 1)?.and_then(|p| p.first().copied()).ok_or("the processor sees nothing there")?.0;
        Ok(format!("gpa: {at:#x}\n"))
    }),
    ("memsave", |e, a, look| {
        keep(e, look.cpu, address(a, "val"), address(a, "size"), text(a, "filename")).map(|()| String::new())
    }),
    ("sum", |e, a, _| {
        let all = on_machine(e)?.memory();
        let (from, len) = (address(a, "start") & 0xffff_ffff, address(a, "size") & 0xffff_ffff);
        // Each byte is added after turning what there is one bit to the right.
        let (mut sum, mut bytes) = (0u16, vec![0; 1 << 16]);
        for at in (0..len).step_by(bytes.len()) {
            let n = (len - at).min(bytes.len() as u64) as usize;
            all.read(from + at, &mut bytes[..n]).map_err(|_| "there is no memory in all of it")?;
            sum = bytes[..n].iter().fold(sum, |sum, b| sum.rotate_right(1).wrapping_add((*b).into()));
        }
        Ok(format!("{sum:05}\n"))
    }),
    ("i", |e, a, look| {
        let (at, size) = door(e, a, look)?;
        let mut bytes = [0; 8];
        on_machine(e)?.door().read(Space::PORTS, at, &mut bytes[..size]);
        Ok(format!("{at:#06x}: {}\n", number(look, u64::from_le_bytes(bytes))))
    }),
    ("o", |e, a, look| {
        let (at, size) = door(e, a, look)?;
        on_machine(e)?.door().write(Space::PORTS, at, &address(a, "val").to_le_bytes()[..size]);
        Ok(String::new())
    }),
    ("device_add", |e, a, _| {
        let all = Values::of(text(a, "device"), Some("driver")).0;
        things::plug(e, all).map(|()| String::new())
    }),
    ("device_del", |e, a, _| {
        e.take_out(text(a, "id")).map(|()| String::new())
    }),
    // Where it goes is said by the device that takes it, and the first argument means nothing any more.
    ("drive_add", |e, a, _| {
        if a.has("n") {
            return Err("a node alone is not there yet: blockdev-add makes it".into());
        }
        let v = Values::of(text(a, "opts"), None);
        if v.get("if") != Some("none") {
            return Err("only one with if=none can be added while the machine runs".into());
        }
        e.drives.open(&v)?;
        Ok("OK\n".into())
    }),
    ("drive_del", |e, a, _| {
        let id = text(a, "id");
        e.take_drive(id)?;
        Ok(String::new())
    }),
    ("chardev-add", |e, a, _| {
        let v = Values::of(text(a, "args"), Some("backend"));
        chars::add(e, v.get("id").ok_or("the character device needs an id")?, &v)?;
        Ok(String::new())
    }),
    ("object_add", |e, a, _| {
        things::add(e, &things::read(text(a, "object"))?).map(|()| String::new())
    }),
    ("info qdm", |_, _, _| Ok(lines(things::names("device")))),
    ("info qom-tree", |e, a, _| {
        let of = a.get("path").and_then(Json::text).unwrap_or("/");
        let top = e.tree.whole(of).ok_or_else(|| format!("Path '{of}' could not be resolved."))?;
        let under = format!("{}/", top.trim_end_matches('/'));
        let all = e.tree.all();
        Ok(lines(all.iter().filter(|(path, _)| *path == top || path.starts_with(&under)).map(|(path, what)| format!("{path} ({})", what.kind()))))
    }),
    ("info qtree", |e, _, _| Ok(lines(on_machine(e)?.slots().iter().map(|s| s.name().to_string())))),
];

fn lines(all: impl IntoIterator<Item = String>) -> String {
    all.into_iter().fold(String::new(), |out, l| out + &l + "\n")
}
