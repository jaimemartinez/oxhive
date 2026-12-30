// Spec: docs/engine-specs/command-line.md
//! `-smp`: how many processors, and in which shape.
use crate::line::Values;
use oxhive_engine_boards::board;

const LEVELS: [&str; 8] = ["drawers", "books", "sockets", "dies", "clusters", "modules", "cores", "threads"];

#[derive(Debug, PartialEq)]
struct Shape {
    cpus: u32,
    most: u32,
    sockets: u32,
    cores: u32,
    threads: u32,
}

fn shape(v: &Values) -> Result<Shape, String> {
    v.of_group("smp-opts")?;
    let get = |key: &str| match v.get(key).map(str::parse::<u32>) {
        None => Ok(None),
        Some(Ok(0)) => Err("Invalid CPU topology: CPU topology parameters must be greater than zero".to_string()),
        Some(Ok(n)) => Ok(Some(n)),
        Some(Err(_)) => Err(format!("Parameter '{key}' expects a number")),
    };
    let (cpus, most) = (get("cpus")?, get("maxcpus")?);
    let mut levels = [None; 8];
    for (level, name) in levels.iter_mut().zip(LEVELS) {
        *level = get(name)?;
    }
    for (level, name) in levels.iter().zip(LEVELS) {
        if level.is_some_and(|n| n > 1) && !matches!(name, "sockets" | "cores" | "threads") {
            return Err(format!("{name} > 1 not supported by this machine's CPU topology"));
        }
    }
    let [_, _, sockets, _, _, _, cores, threads] = levels;
    let one = |n: Option<u32>| u64::from(n.unwrap_or(1));
    let all = |s: u64, c: u64, t: u64| s.saturating_mul(c).saturating_mul(t);
    let most = most.or(cpus).map(u64::from);
    let (sockets, cores, threads) = match (most, sockets, cores, threads) {
        (None, ..) => (one(sockets), one(cores), one(threads)),
        (Some(m), _, None, _) => (one(sockets), m / all(one(sockets), 1, one(threads)), one(threads)),
        (Some(m), None, ..) => (m / all(1, one(cores), one(threads)), one(cores), one(threads)),
        (Some(m), _, _, None) => (one(sockets), one(cores), m / all(one(sockets), one(cores), 1)),
        _ => (one(sockets), one(cores), one(threads)),
    };
    let product = all(sockets, cores, threads);
    let most = most.unwrap_or(product);
    let cpus = cpus.map_or(most, u64::from);
    let said = format!("sockets ({sockets}) * cores ({cores}) * threads ({threads})");
    if product != most {
        return Err(format!("Invalid CPU topology: product of the hierarchy must match maxcpus: {said} != maxcpus ({most})"));
    }
    if most < cpus {
        return Err(format!("Invalid CPU topology: maxcpus must be equal to or greater than smp: {said} == maxcpus ({most}) < smp_cpus ({cpus})"));
    }
    let short = |n: u64| u32::try_from(n).map_err(|_| "there are too many processors".to_string());
    Ok(Shape { cpus: short(cpus)?, most: short(most)?, sockets: short(sockets)?, cores: short(cores)?, threads: short(threads)? })
}

/// How many, and how they are put together. Whether the machine can be so is for [`fits`], once it is known which one it is.
pub fn read(v: &Values) -> Result<(u32, board::Shape), String> {
    let s = shape(v)?;
    Ok((s.cpus, board::Shape { sockets: s.sockets, cores: s.cores, threads: s.threads, most: s.most }))
}
/// Only a board that takes processors while it runs looks at the shape yet.
pub fn fits((cpus, s): (u32, board::Shape), looks: bool) -> Result<(), String> {
    if looks {
        return Ok(());
    }
    if s.most != cpus {
        return Err("processors that come later are not there yet".into());
    }
    if (s.sockets, s.threads) != (1, 1) {
        return Err("only one socket is there yet, with one thread in each core".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_some_boards_look_at_the_shape() {
        let get = |text: &str| read(&Values::of(text, Some("cpus"))).unwrap();
        for (text, all) in [("4", true), ("2,maxcpus=6", false), ("4,sockets=2", false), ("4,threads=2", false)] {
            assert!(fits(get(text), true).is_ok());
            assert_eq!(fits(get(text), false).is_ok(), all, "{text}");
        }
    }

    #[test]
    fn what_is_missing_comes_from_the_rest() {
        let get = |text: &str| shape(&Values::of(text, Some("cpus")));
        for (text, cpus, most, sockets, cores, threads) in [
            ("4", 4, 4, 1, 4, 1),
            ("8,sockets=2", 8, 8, 2, 4, 1),
            ("8,cores=2,threads=2", 8, 8, 2, 2, 2),
            ("8,sockets=2,cores=2", 8, 8, 2, 2, 2),
            ("2,maxcpus=6", 2, 6, 1, 6, 1),
            ("sockets=2,cores=3", 6, 6, 2, 3, 1),
            ("maxcpus=4,dies=1", 4, 4, 1, 4, 1),
        ] {
            assert_eq!(get(text), Ok(Shape { cpus, most, sockets, cores, threads }), "{text}");
        }
        for (text, why) in [
            ("0", "greater than zero"),
            ("4,dies=2", "dies > 1 not supported by this machine's CPU topology"),
            ("5,sockets=2,cores=2,threads=1", "sockets (2) * cores (2) * threads (1) != maxcpus (5)"),
            ("2,maxcpus=1", "sockets (1) * cores (1) * threads (1) == maxcpus (1) < smp_cpus (2)"),
            ("sockets=4294967295,cores=4294967295,threads=4294967295", "too many"),
            ("x", "'cpus' expects a number"),
            ("2,rooms=2", "Invalid parameter 'rooms'"),
        ] {
            let said = get(text).unwrap_err();
            assert!(said.contains(why), "{text}: {said}");
        }
    }
}
