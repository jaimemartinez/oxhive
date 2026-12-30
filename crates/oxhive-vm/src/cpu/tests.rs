use super::*;
use serde_json::json;

/// What real processors gave with the QEMU of Debian 13 and with a later one (`packaging/trial/processors.py`), in computers rented
/// from a cloud, which hides some of the protections.
fn real(name: &str, qemu: u64) -> Offered {
    let all: Vec<Value> = serde_json::from_str(include_str!("offered.json")).unwrap();
    let v = all.iter().find(|v| v["name"].as_str().unwrap().contains(name) && v["qemu"][0] == qemu).unwrap();
    Offered::heard(v).unwrap()
}

/// The same, with all the protections, as in a computer of one's own with its microcode up to date.
fn guarded(name: &str, qemu: u64) -> Offered {
    let mut o = real(name, qemu);
    let more: &[&str] = if o.maker == INTEL { &["spec-ctrl", "stibp", "ssbd", "md-clear", "arch-capabilities"] } else { &["ibpb", "ibrs", "amd-stibp", "amd-ssbd"] };
    o.has.extend(more.iter().map(|m| m.to_string()));
    o.models.values_mut().for_each(|l| l.retain(|f| !more.contains(&f.as_str())));
    o
}

fn level(all: &[&Offered]) -> Level {
    Level::new(best(all).unwrap(), all, false).unwrap()
}

fn has(l: &Level, what: &str) -> bool {
    l.with.iter().any(|w| w == what)
}

#[test]
fn each_real_processor_has_the_level_of_its_generation_and_can_give_it() {
    for (name, id) in [("7763", "epyc-milan"), ("9V74", "epyc-genoa"), ("9V45", "epyc-genoa"), ("8370C", "icelake"), ("6973P", "graniterapids"), ("6975P", "graniterapids")] {
        for qemu in [10, 11] {
            let o = real(name, qemu);
            // The one of 2024 of AMD is only known by the later QEMU.
            let id = if (name, qemu) == ("9V45", 11) { "epyc-turin" } else { id };
            let l = level(&[&o]);
            assert_eq!(l.id, id, "{name} {qemu}");
            assert_eq!(misfit(&l.model, &l.with, &o), None, "{name} {qemu}");
            // Nothing is said twice nor both ways.
            let names: BTreeSet<&str> = l.with.iter().map(|w| w.split('=').next().unwrap()).collect();
            assert_eq!(names.len(), l.with.len(), "{:?}", l.with);
            assert!(check(&l.with, false).is_ok() && l.option().ends_with(",enforce"));
            assert!(NEVER.iter().all(|n| has(&l, &format!("{n}=off"))));
        }
    }
}

/// The reason for all of this: the same node after an update of QEMU, with a machine that was started before it.
#[test]
fn a_machine_goes_on_with_a_later_qemu_in_the_same_processor() {
    for name in ["7763", "9V74", "9V45", "8370C", "6973P", "6975P"] {
        let (before, after) = (real(name, 10), real(name, 11));
        let l = level(&[&before]);
        assert_eq!(misfit(&l.model, &l.with, &after), None, "{name}");
        // What `max` has is not the same, so with it this could not be said.
        assert_ne!(before.has, after.has, "{name}");
        // And started once both of them are known, it is the same.
        assert_eq!(level(&[&before, &after]).with, level(&[&after, &before]).with, "{name}");
    }
}

#[test]
fn nodes_of_different_years_share_the_level_of_the_oldest() {
    for (new, old, id) in [("9V74", "7763", "epyc-milan"), ("9V45", "7763", "epyc-milan"), ("9V45", "9V74", "epyc-genoa"), ("6973P", "8370C", "icelake")] {
        let (new, old) = (real(new, 11), real(old, 10));
        let l = level(&[&new, &old]);
        assert_eq!(l.id, id);
        for o in [&new, &old] {
            assert_eq!(misfit(&l.model, &l.with, o), None, "{id}");
        }
        // One started alone in the newest one does not go to the oldest one, and it is told why and what to do.
        let alone = level(&[&new]);
        let why = misfit(&alone.model, &alone.with, &old).unwrap();
        assert!(why.contains("Switch the machine off and start it again") || why.contains("does not know"), "{why}");
        let said = holds(&[&new, &old], 1).unwrap();
        assert!(said.starts_with("Without it, the machines would have a processor of AMD") || said.starts_with("Without it, the machines would have a processor of Intel"), "{said}");
    }
}

#[test]
fn the_protections_of_a_node_reach_its_machines() {
    let bare = real("8370C", 10);
    assert_eq!(bare.unprotected().len(), 3, "{:?}", bare.unprotected());
    let good = guarded("8370C", 10);
    assert!(good.unprotected().is_empty());
    let l = level(&[&good]);
    for p in ["spec-ctrl", "stibp", "ssbd", "md-clear"] {
        assert!(has(&l, &format!("{p}=on")), "{p}: {:?}", l.with);
    }
    // One that comes from where they are not goes on without them, and it is said.
    assert!(super::bare(&l, &good).is_empty() && super::bare(&l, &bare).is_empty());
    assert_eq!(super::bare(&level(&[&bare]), &good).len(), 3);
    let amd = guarded("7763", 10);
    assert!(amd.unprotected().is_empty());
    let l = level(&[&amd]);
    assert!(["ibpb", "ibrs", "amd-ssbd", "amd-stibp"].iter().all(|p| !has(&l, &format!("{p}=off"))), "{:?}", l.with);
    // That of Intel is not told in one of AMD.
    assert!(!l.with.iter().any(|w| w.starts_with("arch-capabilities")));
}

/// One node without them would leave all the machines of the cluster open, and nobody would know.
#[test]
fn a_node_without_protections_does_not_take_them_from_the_others() {
    let (good, bare) = (guarded("8370C", 10), real("8370C", 10));
    let amd = real("7763", 10);
    let (all, parts) = together(&good, &[Some(&bare), None, Some(&amd), Some(&good)]);
    assert_eq!(parts, [Part::Unprotected, Part::Unknown, Part::Maker, Part::Counts]);
    assert_eq!(all.len(), 2);
    let l = level(&all);
    let why = misfit(&l.model, &l.with, &bare).unwrap();
    assert!(why.contains("protections") && why.contains("update its BIOS"), "{why}");
    assert!(!why.contains("avx") && !why.contains(" bits"), "only the faults: {why}");
    // The other way there is nothing to lose.
    let (all, parts) = together(&bare, &[Some(&good)]);
    assert_eq!((all.len(), parts), (2, vec![Part::Counts]));
    let l = level(&all);
    assert_eq!(misfit(&l.model, &l.with, &good), None);
}

/// Linux looks for some faults only in the processors that it knows by their names.
#[test]
fn what_a_system_does_not_see_with_an_older_level_is_said() {
    let faults = |l: &[&str]| l.iter().map(|f| f.to_string()).collect::<BTreeSet<_>>();
    let (rome, milan) = (faults(&["retbleed", "spec_rstack_overflow"]), faults(&["tsa", "spec_rstack_overflow"]));
    let of = |id: &str, with: &[&str]| Level { id: id.into(), model: String::new(), with: with.iter().map(|w| w.to_string()).collect() };
    assert_eq!(super::unseen(&of("epyc-rome", &[]), [&rome, &milan]), ["TSA"]);
    assert_eq!(super::unseen(&of("epyc-milan", &[]), [&milan]), [] as [&str; 0]);
    let retbleed = faults(&["retbleed", "made up"]);
    assert_eq!(super::unseen(&of("broadwell", &[]), [&retbleed]), ["Retbleed"]);
    assert_eq!(super::unseen(&of("broadwell", &["rsba=on"]), [&retbleed]), [] as [&str; 0]);
    // Every kind that is named exists, and all of them are of the names that the system has for them.
    assert!(BY_NAME.iter().flat_map(|(_, _, seen)| *seen).all(|id| generation(id).is_some()));
}

/// A system that believed that it is not open to a fault would not protect itself.
#[test]
fn a_machine_only_hears_that_it_is_safe_if_it_is_so_in_every_node() {
    let one = guarded("8370C", 10);
    let mut other = one.clone();
    assert!(one.has.contains("mds-no") && !has(&level(&[&one]), "mds-no=off"));
    other.has.remove("mds-no");
    other.models.values_mut().for_each(|l| { l.insert("mds-no".into()); });
    let l = level(&[&one, &other]);
    assert!(has(&l, "mds-no=off") && !has(&l, "mds-no=on"), "{:?}", l.with);
}

#[test]
fn intel_and_amd_do_not_mix() {
    let (intel, amd) = (real("8370C", 10), real("7763", 10));
    assert!(best(&[&intel, &amd]).is_none());
    let (all, parts) = together(&intel, &[Some(&amd)]);
    assert_eq!((all.len(), parts), (1, vec![Part::Maker]));
    let l = level(&[&intel]);
    let why = misfit(&l.model, &l.with, &amd).unwrap();
    assert!(why.contains("of AMD") && why.contains("one of Intel") && why.contains("switched off"), "{why}");
    let l = level(&[&amd]);
    assert!(misfit(&l.model, &l.with, &intel).unwrap().contains("one of AMD"));
}

#[test]
fn virtual_machines_run_inside_only_if_it_was_asked() {
    for name in ["8370C", "7763"] {
        let o = real(name, 10);
        let g = best(&[&o]).unwrap();
        let (no, yes) = (Level::new(g, &[&o], false).unwrap(), Level::new(g, &[&o], true).unwrap());
        assert!(!no.with.iter().any(|w| w.starts_with("vmx") || w.starts_with("svm")));
        let inside = if o.maker == INTEL { "vmx=on" } else { "svm=on" };
        assert!(has(&yes, inside), "{:?}", yes.with);
        assert!(check(&yes.with, true).is_ok() && check(&yes.with, false).is_err());
        let mut args = ["-cpu".to_string(), crate::qemu::processor("max", false, &["hv-time"])];
        apply(&mut args, &no);
        assert!(args[1].starts_with(&no.model) && args[1].ends_with(",enforce,vmx=off,svm=off,hv-time"), "{}", args[1]);
    }
    // Without a processor in its options there is nothing to change.
    let mut args = ["-smp".to_string(), "2".into()];
    apply(&mut args, &level(&[&real("7763", 10)]));
    assert_eq!(args, ["-smp", "2"]);
}

#[test]
fn what_comes_from_another_node_says_only_what_a_processor_has() {
    let ok = |w: &[&str]| check(&w.iter().map(|w| w.to_string()).collect::<Vec<_>>(), false).is_ok();
    assert!(ok(&["ssbd=on", "avx512-vp2intersect=off", "phys-bits=46"]));
    for bad in ["ssbd", "ssbd=on,kvm=off", "ssbd=1", "phys-bits=99", "phys-bits=on", "kvm=off", "enforce=off", "migratable=off", "a b=on", "=on", "hypervisor=off", "vmx=on"] {
        assert!(!ok(&[bad]), "{bad}");
    }
    let good = json!(real("7763", 10));
    assert!(Offered::heard(&good).is_some());
    for (key, value) in [("maker", json!("")), ("name", json!("a\nb")), ("bits", json!(200)), ("has", json!(["a,b"])), ("models", json!({ "x": ["a b"] }))] {
        let mut v = good.clone();
        v[key] = value;
        assert!(Offered::heard(&v).is_none(), "{key}");
    }
    // What a later version adds does not matter.
    let mut v = good;
    v["more"] = json!(1);
    assert!(Offered::heard(&v).is_some());
}

#[test]
fn what_is_lost_is_said_in_plain_words() {
    let (new, old) = (real("9V74", 10), real("7763", 10));
    let l = level(&[&new, &old]);
    let lost = loss(&new, &l, None);
    assert!(lost.words.iter().any(|w| w.contains("AVX-512")), "{:?}", lost.words);
    // One that keeps them and lacks what came later is not told that it loses them.
    let words = |has: &[&str]| super::words(&has.iter().map(|n| n.to_string()).collect()).0;
    assert_eq!(words(&["avx512vbmi2", "avx-vnni"]), [super::LATER]);
    assert!(words(&["avx512f", "avx512vbmi2"]).iter().all(|w| w.contains("AVX-512")));
    let l = Level { id: "skylake-server".into(), model: "Skylake-Server-v5".into(), with: vec![] };
    let content = ["avx", "avx2", "avx512f", "avx512bw", "avx512dq", "avx512vl", "avx512cd", "fma", "f16c", "bmi1", "bmi2", "movbe"].iter().map(|n| n.to_string()).collect();
    let lost = loss(&real("6975P-C", 10), &l, Some(&content));
    assert!(lost.words.contains(&super::LATER) && !lost.words.iter().any(|w| w.contains("(AVX")), "{:?}", lost.words);
    // Alone, a processor only misses what is never given.
    let whole: BTreeSet<String> = new.has.difference(&new.models["EPYC-Genoa-v1"]).cloned().collect();
    let lost = loss(&new, &level(&[&new]), Some(&whole));
    assert!(!lost.words.iter().any(|w| w.contains("AVX")) && lost.protections.is_empty(), "{:?} {:?}", lost.words, lost.names);
    for g in &GENERATIONS {
        assert_eq!(generation(g.id).unwrap().model, g.model, "each once");
        assert!(crate::model::is_safe_name(g.model, 64));
    }
}

#[test]
fn it_is_read_from_what_the_system_and_qemu_say() {
    let info = "processor\t: 0\nvendor_id\t: GenuineIntel\nmodel name\t: Some Xeon\nflags\t\t: fpu aes tsc_scaling\naddress sizes\t: 39 bits physical, 48 bits virtual\n";
    let definitions = json!([
        { "name": "Westmere-v1", "unavailable-features": ["type", "pcid"] },
        { "name": "Westmere", "unavailable-features": [] },
        { "name": "EPYC-v4", "unavailable-features": ["svm"] },
    ]);
    let most = json!({ "sse4.2": true, "sse4_2": true, "popcnt": true, "aes": true, "pclmulqdq": true, "ssbd": false, "family": 6, "x-force": true, "phys-bits": 39 });
    let of = [("Westmere-v1".to_string(), json!({ "vmx-ept": true, "aes": true }))].into();
    let o = Offered::read(info, (10, 0), &definitions, &most, &of);
    assert_eq!((o.maker.as_str(), o.name.as_str(), o.bits, o.scales), (INTEL, "Some Xeon", 39, true));
    assert!(!o.inside && Offered::read(&info.replace("aes tsc", "hypervisor tsc"), (10, 0), &definitions, &most, &of).inside);
    assert_eq!(o.has.iter().collect::<Vec<_>>(), ["aes", "pclmulqdq", "popcnt", "sse4.2"]);
    assert_eq!(o.models["Westmere-v1"].iter().collect::<Vec<_>>(), ["pcid", "vmx-ept"]);
    let l = level(&[&o]);
    assert_eq!((l.id.as_str(), l.model.as_str()), ("westmere", "Westmere-v1"));
    assert!(has(&l, "pcid=off") && has(&l, "phys-bits=39") && !has(&l, "vmx-ept=off"), "{:?}", l.with);
    assert!(has(&Level::new(generation("westmere").unwrap(), &[&o], true).unwrap(), "vmx-ept=off"));
    // One of a maker without levels, or that QEMU does not know, has none: its machines have all that it has.
    let strange = Offered { maker: "Other".into(), ..o };
    assert!(best(&[&strange]).is_none() && strange.unprotected().is_empty());
}
