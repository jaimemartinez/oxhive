// Own
use crate::*;

const MACHINE: Machine = Machine { version: (10, 0), small: false, chip: Chip::Kernel, places: Places::ONE, keeps_waiting: false };

fn make(text: &str, machine: &Machine) -> Result<Processor, String> {
    processor(text, machine, &Node::translated(None))
}
fn made(text: &str) -> Processor {
    make(text, &MACHINE).unwrap()
}

#[test]
fn a_model_and_its_versions() {
    let one = made("Skylake-Client");
    assert_eq!(one.kind, [6, 94, 3]);
    assert!(one.words.has("avx2") && !one.words.has("spec-ctrl"));
    assert_eq!(made("Skylake-Client-IBRS").id, made("Skylake-Client-v2").id);
    let small = Machine { small: true, ..MACHINE };
    assert_eq!(make("Skylake-Client", &small).unwrap().id, made("Skylake-Client-v4").id);
    assert_eq!(make("Nothing", &MACHINE).unwrap_err(), "unable to find CPU model 'Nothing'");
    assert_eq!(make("host", &MACHINE).unwrap_err(), "CPU model 'host' requires KVM or HVF");
    for n in names(&MACHINE).iter().filter(|n| n.name != "host") {
        made(&n.name);
    }
}

#[test]
fn every_model_can_be_in_every_machine() {
    let versions = (2..=10).flat_map(|a| (0..=12).map(move |b| (a, b)));
    for version in versions {
        for name in ["qemu64", "EPYC", "Skylake-Server", "max"] {
            assert_eq!(make(name, &Machine { version, ..MACHINE }).err(), None, "{version:?}");
        }
    }
}

#[test]
fn what_is_said_of_a_model() {
    let node = Node::translated(None);
    assert_eq!(unavailable("host", &MACHINE, &node), ["kvm"]);
    assert_eq!(unavailable("Nothing", &MACHINE, &node), ["type"]);
    assert!(unavailable("Skylake-Server", &MACHINE, &node).contains(&"avx512f"));
    let find = |all: Vec<(&str, Value)>, name| all.into_iter().find(|p| p.0 == name).map(|p| p.1);
    let all = full("Skylake-Server,hv-relaxed", &MACHINE, &node).unwrap();
    assert_eq!(find(all.clone(), "avx512f"), Some(Value::Yes(true)));
    assert_eq!(find(all.clone(), "hv-relaxed"), Some(Value::Yes(true)));
    assert_eq!(find(all, "family"), Some(Value::Number(6)));
    assert_eq!(find(fixed("486", &MACHINE, &node).unwrap(), "sse3"), None);
    assert!(is_model("host", &MACHINE) && !is_model("Nothing", &MACHINE));
}

#[test]
fn what_is_changed() {
    let p = made("base,avx2,sse3=on,+aes,-aes");
    assert!(p.words.has("avx2") && p.words.has("pni") && !p.words.has("aes"));
    assert_eq!(made("base,aes=on,-aes").warnings, ["Ambiguous CPU model string. Don't mix both \"-aes\" and \"aes=on\""]);
    assert_eq!(made("qemu64,tsc-freq=2.5G").tsc, Some(2_500_000_000));
    assert_eq!(made("qemu64,hv-relaxed").others, ["hv-relaxed=on"]);
    let bad = |s| make(s, &MACHINE).unwrap_err();
    assert_eq!(bad("qemu64,nothing=on"), "can't apply global qemu64-x86_64-cpu.nothing=on: Property 'qemu64-x86_64-cpu.nothing' not found");
    assert_eq!(bad("qemu64,vendor=x"), "can't apply global qemu64-x86_64-cpu.vendor=x: value of property 'vendor' must consist of exactly 12 characters");
    assert_eq!(bad("qemu64,phys-bits=60"), "phys-bits should be between 32 and 52  (but is 60)");
    assert!(bad("qemu64,legacy-cache=off").contains("doesn't support legacy-cache=off"));
}

#[test]
fn what_cannot_be_given_is_said() {
    let p = made("base,avx512f=on,npt=on");
    let leans = "This feature depends on other features that were not requested: CPUID.8000000AH:EDX.npt [bit 0]";
    assert_eq!(p.warnings, [leans, "TCG doesn't support requested feature: CPUID.07H:EBX.avx512f [bit 16]"]);
    assert!(!p.words.has("avx512f"));
    assert!(made("base,avx512f=on,check=off").warnings.is_empty());
    assert!(make("base,avx512f=on,enforce=on", &MACHINE).unwrap_err().starts_with("TCG doesn't support requested features\n"));
}

#[test]
fn whatever_is_asked_answers() {
    // Numbers that a person can write and that make no sense: none of them ends the program.
    let changes = ["level=4294967295", "xlevel=4294967295", "xlevel2=4294967295", "level-func7=4294967295", "family=4294967295", "model=4294967295", "stepping=99", "guest-phys-bits=255", "avx10-version=255"];
    let some = [Places::ONE, Places { threads: 2, cores: 128, modules: 4, dies: 8 }, Places { threads: 1, cores: 3, modules: 1, dies: 1 }, Places { threads: 1, cores: 65536, modules: 1, dies: 1 }];
    for change in changes {
        for places in some {
            let p = make(&format!("max,{change}"), &Machine { places, ..MACHINE }).unwrap();
            assert!(p.entries(u32::MAX).len() < 256);
            for leaf in [0, 1, 4, 0xb, 0xd, 0x1f, 0x4000_0000, 0x8000_0000, 0x8000_001d, 0x8000_001e, 0xc000_0000, u32::MAX] {
                for sub in (0..70).chain([u32::MAX]) {
                    p.answer(u32::MAX, &Now::FRESH, leaf, sub);
                }
            }
            p.registers();
        }
    }
    assert!(make("max", &Machine { places: Places { threads: 2, cores: 65536, modules: 1, dies: 1 }, ..MACHINE }).is_err());
}

#[test]
fn where_each_one_is() {
    let places = Places { threads: 2, cores: 3, modules: 1, dies: 1 };
    assert_eq!((0..8).map(|n| places.apic_id(n)).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 8, 9]);
    let p = make("qemu64", &Machine { places, ..MACHINE }).unwrap();
    assert_eq!(p.answer(9, &Now::FRESH, 0xb, 0), [1, 2, 0x100, 9]);
    assert_eq!(p.answer(9, &Now::FRESH, 0xb, 1), [3, 6, 0x201, 9]);
}

#[test]
fn an_old_machine_keeps_what_its_guests_saw() {
    let p = make("EPYC", &Machine { version: (2, 12), ..MACHINE }).unwrap();
    assert_eq!(p.levels[1], 0x8000_000a);
    assert_eq!(p.answer(0, &Now::FRESH, 2, 0), [1, 0, 0x4d, 0x2c_307d]);
    assert_eq!(made("EPYC").answer(0, &Now::FRESH, 2, 0), [0; 4]);
}

#[test]
fn with_kvm_the_maker_is_that_of_the_computer() {
    let leaf = |leaf, regs| Leaf { leaf, sub: 0, regs };
    let own = vec![leaf(0, [0xd, 0x6874_7541, 0x444d_4163, 0x6974_6e65]), leaf(1, [0x00b0_0f21, 0, 0, 0]), leaf(0x8000_0008, [0x3030, 0, 0, 0])];
    let offered = vec![own[0], leaf(1, [0, 0, 0x8000_0000, 0x078b_fbff]), leaf(0x4000_0001, [0x0100_7efb, 0, 0, 0]), leaf(0x8000_0001, [0, 0, 0, 1 << 29])];
    let node = Node::kvm(Kernel { offered, own, deadline: true, ..Kernel::default() }, Chip::Kernel);
    let p = processor("Skylake-Client", &MACHINE, &node).unwrap();
    assert_eq!(&p.vendor, b"AuthenticAMD");
    assert!(p.words.has("kvmclock") && !p.words.has("avx2"));
    let h = processor("host", &MACHINE, &node).unwrap();
    assert_eq!((h.kind, h.address_bits), ([0x1a, 2, 1], 48));
    assert!(h.words.has("tsc-deadline") && !h.words.has("ht"));
}
