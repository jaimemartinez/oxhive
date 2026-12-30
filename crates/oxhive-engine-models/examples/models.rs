// Own
//! Answers CPUID for processors described in words, as `packaging/engine/cpuid.S` asks for it, to compare it with another program: `models NODE <CASES`.
//! NODE is a file with what this computer says, or `tcg:` and that file for one that translates; each case is a line `MACHINE<tab>THREADS,CORES,MODULES,DIES<tab>MODEL`. With `told` after NODE, what is said of each model to who manages it. `packaging/engine/models-same.py` writes both.

use oxhive_engine_models::*;
use std::error::Error;
use std::io::{BufRead, Write};

/// Lines `offered|own LEAF SUB EAX EBX ECX EDX`, `msr NUMBER VALUE`, `khz N` and `lmce 1`, all in hexadecimal.
fn node(file: &str) -> Result<Node, Box<dyn Error>> {
    let (translated, file) = file.strip_prefix("tcg:").map_or((false, file), |f| (true, f));
    let mut kernel = Kernel { deadline: true, ..Kernel::default() };
    for line in std::fs::read_to_string(file)?.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        let n = words[1..].iter().map(|w| u64::from_str_radix(w, 16)).collect::<Result<Vec<_>, _>>()?;
        match words[0] {
            "msr" => kernel.msrs.push((n[0] as u32, n[1])),
            "khz" => kernel.tsc_khz = Some(n[0] as u32),
            "lmce" => kernel.lmce = n[0] != 0,
            _ => {}
        }
        if n.len() < 6 {
            continue;
        }
        let leaf = Leaf { leaf: n[0] as u32, sub: n[1] as u32, regs: [n[2], n[3], n[4], n[5]].map(|n| n as u32) };
        if words[0] == "own" { kernel.own.push(leaf) } else { kernel.offered.push(leaf) }
    }
    if translated {
        return Ok(Node::translated(None).knowing(kernel.own));
    }
    Ok(Node::kvm(kernel, Chip::Kernel))
}

/// What the kernel answers with those entries: it looks for the leaf, and for its subleaf if it matters. One above the limit is not there in a processor of AMD, and in another it is the highest one.
fn kernel(p: &Processor, entries: &[Entry], leaf: u32, sub: u32) -> [u32; 4] {
    let find = |leaf, sub| entries.iter().find(|e| e.leaf.leaf == leaf && (!e.indexed || e.leaf.sub == sub)).map(|e| e.leaf.regs);
    let highest = find(if leaf >= 0x4000_0000 { leaf & 0xffff_0000 } else { 0 }, 0).map_or(0, |r| r[0]);
    let mut leaf = leaf;
    if leaf > highest {
        if matches!(&p.vendor, b"AuthenticAMD" | b"HygonGenuine") {
            return [0; 4];
        }
        leaf = p.levels[0];
    }
    // The steps after the last one have their number and the id.
    let after = if matches!(leaf, 0xb | 0x1f) && find(leaf, 1).is_some() { [0, 0, sub & 0xff, 0] } else { [0; 4] };
    let mut out = find(leaf, sub).unwrap_or(after);
    // The size of what is in use is written by the kernel, and on starting it is that of the first two components.
    if leaf == 0xd && out[1] != 0 && (sub == 0 || sub == 1 && out[0] & 0xa != 0) {
        out[1] = 576;
    }
    out
}

fn main() -> Result<(), Box<dyn Error>> {
    let file = std::env::args().nth(1).ok_or("which node?")?;
    let node = node(&file)?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    if std::env::args().nth(2).is_some_and(|a| a == "told") {
        let machine = Machine { version: (255, 255), small: false, chip: Chip::Kernel, places: Places::ONE, keeps_waiting: false };
        for n in names(&machine) {
            writeln!(out, "name\t{}\t{}\t{}\t{}", n.name, n.is.as_deref().unwrap_or(""), n.deprecated, unavailable(&n.name, &machine, &node).join(" "))?;
            for (how, all) in [("full", full(&n.name, &machine, &node)?), ("static", fixed(&n.name, &machine, &node)?)] {
                for (name, value) in all {
                    let value = match value {
                        Value::Yes(v) => v.to_string(),
                        Value::Number(v) => v.to_string(),
                        Value::Text(v) => v,
                    };
                    writeln!(out, "{how}\t{}\t{name}\t{value}", n.name)?;
                }
            }
        }
        return Ok(());
    }
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let mut parts = line.split('\t');
        let (a, b) = parts.next().and_then(|v| v.split_once('.')).ok_or("a version is A.B")?;
        let places = parts.next().ok_or("places")?.split(',').map(str::parse).collect::<Result<Vec<u32>, _>>()?;
        let places = Places { threads: places[0], cores: places[1], modules: places[2], dies: places[3] };
        let machine = Machine { version: (a.parse()?, b.parse()?), small: false, chip: Chip::Kernel, places, keeps_waiting: false };
        writeln!(out, "== {line}")?;
        let p = match processor(parts.next().ok_or("a model")?, &machine, &node) {
            Ok(p) => p,
            Err(e) => {
                writeln!(out, "wrong {}", e.replace('\n', " / "))?;
                continue;
            }
        };
        for w in &p.warnings {
            writeln!(out, "said {w}")?;
        }
        let entries = p.entries(0);
        for (first, last, subs) in [(0, 0xc, 8), (0xd, 0xd, 64), (0xe, 0x24, 16), (0x4000_0000, 0x4000_0010, 1), (0x8000_0000, 0x8000_0026, 8), (0xc000_0000u32, 0xc000_0004u32, 1u32)] {
            for (leaf, sub) in (first..=last).flat_map(|l| (0..subs).map(move |s| (l, s))) {
                let r = if file.starts_with("tcg:") { p.answer(0, &Now::FRESH, leaf, sub) } else { kernel(&p, &entries, leaf, sub) };
                if r != [0; 4] {
                    writeln!(out, "{leaf:08x}.{sub:x} {:08x} {:08x} {:08x} {:08x}", r[0], r[1], r[2], r[3])?;
                }
            }
        }
    }
    Ok(())
}
