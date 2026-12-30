// Spec: docs/engine-specs/command-line.md
//! `-smp`: how many processors, and in which places.
use crate::cpu::Shape;
use crate::line::Values;
use oxhive_engine_models::Places;

const LEVELS: [&str; 8] = ["drawers", "books", "sockets", "dies", "clusters", "modules", "cores", "threads"];
/// Those of a PC.
pub const PC: &[&str] = &["sockets", "dies", "modules", "cores", "threads"];

/// How many, the most that there may be, and their places.
fn shape(v: &Values, has: &[&str], sockets_first: bool) -> Result<(u32, u32, Shape), String> {
    v.of_group("smp-opts")?;
    let get = |key: &str| match v.get(key).map(str::parse::<u32>) {
        None => Ok(None),
        Some(Ok(0)) => Err("Invalid CPU topology: CPU topology parameters must be greater than zero".to_string()),
        Some(Ok(n)) => Ok(Some(u64::from(n))),
        Some(Err(_)) => Err(format!("Parameter '{key}' expects a number")),
    };
    let (cpus, most) = (get("cpus")?, get("maxcpus")?);
    let mut given = [None; 8];
    for (one, name) in given.iter_mut().zip(LEVELS) {
        *one = get(name)?;
        if one.is_some_and(|n| n > 1) && !has.contains(&name) {
            return Err(format!("{name} > 1 not supported by this machine's CPU topology"));
        }
    }
    let mut all = given.map(|n| n.unwrap_or(1));
    let product = |all: &[u64; 8]| all.iter().fold(1u64, |a, b| a.saturating_mul(*b));
    let most = most.or(cpus);
    // The first of these that nobody gives has what is left.
    let turns = if sockets_first { [2, 6, 7] } else { [6, 2, 7] };
    if let (Some(most), Some(n)) = (most, turns.into_iter().find(|n| given[*n].is_none())) {
        all[n] = most / product(&all);
    }
    let most = most.unwrap_or(product(&all));
    let cpus = cpus.unwrap_or(most);
    let said = LEVELS.iter().zip(all).filter(|(name, _)| has.contains(name)).map(|(name, n)| format!("{name} ({n})")).collect::<Vec<_>>().join(" * ");
    if product(&all) != most {
        return Err(format!("Invalid CPU topology: product of the hierarchy must match maxcpus: {said} != maxcpus ({most})"));
    }
    if most < cpus {
        return Err(format!("Invalid CPU topology: maxcpus must be equal to or greater than smp: {said} == maxcpus ({most}) < smp_cpus ({cpus})"));
    }
    let short = |n: u64| u32::try_from(n).map_err(|_| "there are too many processors".to_string());
    let places = Places { threads: short(all[7])?, cores: short(all[6])?, modules: short(all[5])?, dies: short(all[3])? };
    let clusters = given[4].map(short).transpose()?;
    Ok((short(cpus)?, short(most)?, Shape { sockets: short(all[2])?, clusters, places }))
}

/// How many, the most that there may be, and where, in a machine that has those levels.
pub fn read(v: &Values, has: &[&str], sockets_first: bool) -> Result<(u32, u32, Shape), String> {
    shape(v, has, sockets_first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_missing_comes_from_the_rest() {
        let get = |text: &str| shape(&Values::of(text, Some("cpus")), PC, false);
        for (text, cpus, most, sockets, [dies, modules, cores, threads]) in [
            ("4", 4, 4, 1, [1, 1, 4, 1]),
            ("8,sockets=2", 8, 8, 2, [1, 1, 4, 1]),
            ("8,cores=2,threads=2", 8, 8, 2, [1, 1, 2, 2]),
            ("8,sockets=2,cores=2", 8, 8, 2, [1, 1, 2, 2]),
            ("2,maxcpus=6", 2, 6, 1, [1, 1, 6, 1]),
            ("sockets=2,cores=3", 6, 6, 2, [1, 1, 3, 1]),
            ("maxcpus=4,dies=1", 4, 4, 1, [1, 1, 4, 1]),
            ("16,dies=2,modules=2", 16, 16, 1, [2, 2, 4, 1]),
        ] {
            assert_eq!(get(text), Ok((cpus, most, Shape { sockets, clusters: None, places: Places { threads, cores, modules, dies } })), "{text}");
        }
        for (text, why) in [
            ("0", "greater than zero"),
            ("4,clusters=2", "clusters > 1 not supported by this machine's CPU topology"),
            ("5,sockets=2,cores=2,threads=1", "sockets (2) * dies (1) * modules (1) * cores (2) * threads (1) != maxcpus (5)"),
            ("2,maxcpus=1", "sockets (1) * dies (1) * modules (1) * cores (1) * threads (1) == maxcpus (1) < smp_cpus (2)"),
            ("sockets=4294967295,cores=4294967295,threads=4294967295", "too many"),
            ("x", "'cpus' expects a number"),
            ("2,rooms=2", "Invalid parameter 'rooms'"),
        ] {
            let said = get(text).unwrap_err();
            assert!(said.contains(why), "{text}: {said}");
        }
        let clusters = ["sockets", "clusters", "cores", "threads"];
        let of = |text: &str, first| shape(&Values::of(text, Some("cpus")), &clusters, first).map(|(_, _, s)| (s.sockets, s.clusters, s.places.cores)).unwrap();
        assert_eq!([of("4", true), of("4", false), of("8,sockets=2,clusters=2", false), of("8,clusters=2", true)], [(4, None, 1), (1, None, 4), (2, Some(2), 2), (4, Some(2), 1)]);
        assert!(shape(&Values::of("4,dies=2", Some("cpus")), &clusters, false).unwrap_err().starts_with("dies > 1 not supported"));
    }
}
