// Own
// Spec: docs/engine-specs/command-line.md
//! The names of the models of processor of each architecture (`models.txt`). There is nothing here of what each one can do.
use crate::engine::Engine;
use crate::orders::architecture;
use oxhive_engine_talk::json::{Json, object};
use oxhive_engine_talk::qmp::{Order, orders};
use std::sync::OnceLock;

struct Model {
    name: &'static str,
    /// The one that it is another name of.
    of: Option<&'static str>,
    old: bool,
    /// Nothing of this computer nor of the version changes it.
    fixed: bool,
}
struct Models {
    ending: &'static str,
    told: bool,
    all: Vec<Model>,
}

fn read(text: &'static str, architecture: &str) -> Option<Models> {
    let mut lines = text.lines().filter(|l| !l.starts_with('#'));
    let mut head = lines.by_ref().filter(|l| !l.starts_with(' ')).find_map(|l| {
        let mut parts = l.split('|').map(str::trim);
        parts.next()?.split(' ').any(|a| a == architecture).then_some(parts)
    })?;
    let (ending, told) = (head.next()?, head.next() == Some("told"));
    let one = |word: &'static str| {
        let (word, fixed) = word.strip_suffix('*').map_or((word, false), |w| (w, true));
        let (word, old) = word.strip_suffix('!').map_or((word, false), |w| (w, true));
        let (name, of) = word.split_once('=').map_or((word, None), |(n, of)| (n, Some(of)));
        Model { name, of, old, fixed }
    };
    Some(Models { ending, told, all: lines.take_while(|l| l.starts_with(' ')).flat_map(str::split_whitespace).map(one).collect() })
}

fn here() -> Option<&'static Models> {
    static HERE: OnceLock<Option<Models>> = OnceLock::new();
    HERE.get_or_init(|| read(include_str!("models.txt"), architecture())).as_ref()
}

/// Whether there is one with the name that `-cpu` begins with. `None` in an architecture whose names are not of here.
pub fn has(name: &str) -> Option<bool> {
    // Some of these are written in capitals, and with blanks, by those who know them from their makers.
    let plain = |t: &str| t.replace(' ', "-").to_ascii_lowercase();
    let name = plain(name);
    here().map(|m| m.all.iter().any(|one| plain(one.name) == name))
}

pub const ORDERS: &[Order<Engine>] = &[Order::lacking(orders::QUERY_CPU_DEFINITIONS, "x86 refuses it, and s390x does not say what it cannot give", |_, _| {
    let m = here().filter(|m| m.told).ok_or("the models of this architecture are not told yet")?;
    Ok(Json::List(
        m.all
            .iter()
            .map(|one| {
                let kind = format!("{}{}", one.of.unwrap_or(one.name), m.ending);
                object([("name", one.name.into()), ("typename", kind.into()), ("static", one.fixed.into()), ("deprecated", one.old.into())])
            })
            .collect(),
    ))
})];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_read() {
        let of = |a: &str| read(include_str!("models.txt"), a);
        assert!(of("x86_64").is_none());
        let ppc = of("ppc").unwrap();
        let g4 = ppc.all.iter().find(|m| m.name == "7400").unwrap();
        assert_eq!((ppc.ending, ppc.told, g4.of, g4.old), ("-powerpc-cpu", true, Some("7400_v2.9"), false));
        assert!(of("s390x").unwrap().all.iter().any(|m| m.name == "z14-base" && m.fixed));
        let last = of("xtensaeb").unwrap();
        assert_eq!((last.told, last.all.len()), (false, 2));
        // Every name is there once, and one that is of another is of one that is there.
        for a in ["aarch64", "alpha", "arm", "avr", "hppa", "loongarch64", "m68k", "microblazeel", "mips", "mips64el", "or1k", "ppc", "ppc64", "riscv32", "riscv64", "rx", "s390x", "sh4eb", "sparc", "sparc64", "tricore", "xtensa"] {
            let m = of(a).unwrap();
            for one in &m.all {
                assert_eq!(m.all.iter().filter(|o| o.name == one.name).count(), 1, "{a} {}", one.name);
                assert!(one.of.is_none_or(|of| m.all.iter().any(|o| o.name == of)), "{a} {}", one.name);
            }
        }
    }
}
