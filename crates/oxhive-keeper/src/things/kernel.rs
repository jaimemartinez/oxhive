//! What Oxhive needs of the kernel, and what a site may choose. Only what it really uses is here.

use super::{MARK, Plan, Step1, runtime, fixed, listed, ours, point, told, unknown};
use crate::host::Host;
use crate::proto::{Point, Step, Want};

const KSM: &str = "/sys/kernel/mm/ksm/run";
const FILE: &str = "/etc/tmpfiles.d/oxhive-ksm.conf";

pub fn look(h: &Host, want: &Want) -> Vec<Point> {
    let p = point("kernel.kvm", "KVM", "Ready", "With it the processor runs the machines itself. Without it they are emulated, many times slower.");
    let can = h.text("/proc/cpuinfo").lines().filter(|l| l.starts_with("flags")).any(|l| l.split_whitespace().any(|w| w == "vmx" || w == "svm"));
    let kvm = if h.exists("/dev/kvm") { told(p, "Ready", true) } else {
        fixed(told(p, "Not there", false), Some(if can { "the processor can, but the kernel did not turn it on: look at whether it is off in the settings of the firmware" } else { "the processor does not offer it: it is off in the settings of the firmware or, in a machine, its host does not pass it on" }.into()))
    };
    let mut out = vec![kvm, faults(h), running(h), machines(h)];
    out.extend(runtime::look(h));
    let Some(on) = want.ksm else { return out };
    let say = |on| if on { "On" } else { "Off" };
    let p = point("kernel.ksm", "Equal memory kept once (KSM)", say(on), "It saves memory when machines are alike. In exchange it uses the processor, and one machine can find out what is in the memory of another: turn it off if you do not trust all of them.");
    let ksm = match h.text(KSM).trim() {
        "" => unknown(p, "this kernel does not have it"),
        "1" => fixed(told(p, "On", on), None),
        _ => fixed(told(p, "Off", !on), None),
    };
    let ksm = if ["ksm.service", "ksmtuned.service"].iter().any(|u| h.runs(u)) && ksm.fix { fixed(ksm, Some("ksmtuned turns it on and off by itself".into())) } else { ksm };
    out.push(ksm);
    out
}

const BOOT: &str = "/boot";
const FAULTS: &str = "/sys/devices/system/cpu/vulnerabilities";

/// The numbers of a version, in order, and the kind of kernel that it is: a node does not go from one kind to another by itself.
fn version(name: &str) -> (Vec<u64>, String) {
    let numbers = name.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
    let kind = name.split('-').skip(1).filter(|p| !p.starts_with(|c: char| c.is_ascii_digit())).collect::<Vec<_>>().join("-");
    // Of the kind, only the words: `amd64` has a number too.
    let of_kind: Vec<u64> = kind.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
    let mut numbers: Vec<u64> = numbers;
    if numbers.ends_with(&of_kind) {
        numbers.truncate(numbers.len() - of_kind.len());
    }
    (numbers, kind)
}

fn started(h: &Host) -> Option<i64> {
    h.text("/proc/stat").lines().find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok())
}

/// A fix of the kernel that was installed protects nobody until the node starts with it.
fn running(h: &Host) -> Point {
    let now = h.text("/proc/sys/kernel/osrelease").trim().to_string();
    let (numbers, kind) = version(&now);
    let all: Vec<String> = h.list(BOOT, &[""]).iter().filter_map(|f| f.strip_prefix("/boot/vmlinuz-").map(String::from)).filter(|v| version(v).1 == kind).collect();
    let newest = all.iter().max_by_key(|v| version(v).0).cloned();
    let p = point("kernel.running", "Kernel in use", newest.as_deref().unwrap_or("The newest that is installed"), "The fixes of the kernel only count from the next start of the node. Until then it runs with the faults that they correct, and the kernel is what keeps the machines apart.");
    let Some(newest) = newest.filter(|_| !now.is_empty()) else { return unknown(p, "the kernels that are installed are not where Debian puts them") };
    let again = "restart the node when it suits you: move its machines to another one first, or shut them down";
    if version(&newest).0 > numbers {
        return fixed(told(p, now, false), Some(again.into()));
    }
    // The same name with other contents, as some distributions do.
    match (h.placed(&format!("{BOOT}/vmlinuz-{now}")), started(h)) {
        (Some(at), Some(start)) if at > start => fixed(told(p, format!("{now}, as it was before its last update"), false), Some(again.into())),
        _ => told(p, now, true),
    }
}

/// What the QEMU of a machine is made of: the program, and what handles its network with NAT.
const PIECES: [&str; 2] = ["/usr/lib/x86_64-linux-gnu/libslirp.so.0", "/usr/lib/aarch64-linux-gnu/libslirp.so.0"];

/// A machine goes on with the QEMU that it started with, whatever is installed since.
fn machines(h: &Host) -> Point {
    let p = point("kernel.machines", "QEMU of the machines", "The one that is installed", "The fixes of QEMU only count for a machine from its next start. Restarting its system from inside is not enough: it goes on with the same QEMU.");
    let Some(start) = started(h) else { return unknown(p, "the kernel does not say when the node started") };
    let tick = rustix::param::clock_ticks_per_second() as i64;
    let mut old = vec![];
    for folder in h.list("/proc", &[""]).into_iter().filter(|f| f["/proc/".len()..].bytes().all(|b| b.is_ascii_digit())) {
        let words = h.text(&format!("{folder}/cmdline"));
        let words: Vec<&str> = words.split('\0').collect();
        let Some(program) = words[0].rsplit('/').next().filter(|n| n.starts_with("qemu-system-")) else { continue };
        let Some(name) = words.windows(2).find(|w| w[0] == "-name").and_then(|w| w[1].strip_prefix("oxhive-")) else { continue };
        // Its name may have anything inside, so what comes after its last bracket is what counts.
        let stat = h.text(&format!("{folder}/stat"));
        let Some(began) = stat.rsplit(')').next().and_then(|s| s.split_whitespace().nth(19)?.parse::<i64>().ok()) else { continue };
        let newer = |f: &str| h.placed(f).is_some_and(|at| at > start + began / tick);
        if newer(&format!("/usr/bin/{program}")) || PIECES.iter().any(|f| newer(f)) {
            old.push(name.split(',').next().unwrap_or_default().chars().take(20).collect::<String>());
        }
    }
    old.sort_by_key(|n| n.parse::<u64>().unwrap_or(u64::MAX));
    if old.is_empty() {
        return told(p, "The one that is installed", true);
    }
    let mut p = told(p, format!("{} with one from before", old.len()), false);
    p.notes.push(format!("Machines: {}", listed(&old)));
    fixed(p, Some("press Restart in the page of each machine, or move it to another node that is up to date".into()))
}

/// What the kernel says of the known faults of this processor, by which one machine could read what is of another.
fn faults(h: &Host) -> Point {
    let p = point("kernel.processor", "Known faults of the processor", "Each one closed, or not in this processor", "By some of them a machine can read what is in the memory of the node or of another machine. The kernel closes them, some only with a microcode that is new enough.");
    let all: Vec<(String, String)> = h.list(FAULTS, &[""]).into_iter().map(|f| (f.rsplit('/').next().unwrap_or_default().to_string(), h.text(&f).trim().to_string())).filter(|(_, t)| !t.is_empty()).collect();
    if all.is_empty() {
        return unknown(p, "this kernel does not say it");
    }
    let open: Vec<_> = all.iter().filter(|(_, t)| t.starts_with("Vulnerable") || t.contains("KVM: Vulnerable")).collect();
    let said = |l: &[&(String, String)]| l.iter().map(|(n, t)| format!("{n}: {t}")).collect::<Vec<_>>();
    let shared: Vec<_> = all.iter().filter(|(_, t)| t.contains("SMT vulnerable")).map(|(n, _)| n.clone()).collect();
    let mut p = if open.is_empty() { told(p, "None open", true) } else { told(p, format!("{} open", open.len()), false) };
    p.notes = said(&open);
    p.notes.extend(said(&all.iter().filter(|(_, t)| t.starts_with("Unknown")).collect::<Vec<_>>()));
    if !shared.is_empty() {
        p.notes.push(format!("Two machines that run on the two halves of one core could still find out something of each other ({}). If you do not trust all of them, turn off SMT, also called Hyper-Threading, in the settings of the firmware, or start Oxhive with --cores-apart: the node loses part of its speed", listed(&shared)));
    }
    fixed(p, Some("install the microcode of your processor (package intel-microcode or amd64-microcode) or the last firmware of the server, look at whether somebody turned the mitigations of the kernel off (mitigations=off), and restart the node".into()))
}

pub fn plan(h: &Host, want: &Want) -> Step1<Plan> {
    let mut p = Plan::default();
    // 2 also separates what was joined; 0 would leave it as it is.
    let to = if want.ksm == Some(true) { "1" } else { "2" };
    p.file(FILE, ours(h, FILE)?, format!("# {MARK}\nw {KSM} - - - - {to}\n"));
    let before = h.text(KSM).trim().to_string();
    p.steps.push(Step::Value { path: KSM.into(), before, after: to.into() });
    if to == "2" {
        p.warnings.push("What was kept once is separated again: that memory has to be free.".into());
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Node(Host);

    impl Node {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("oxhive-keeper-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            Self(Host { root, tools: None })
        }

        fn put(&self, path: &str, text: &str) {
            let at = self.0.at(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        }
    }

    impl Drop for Node {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0.root);
        }
    }

    /// Far from now, so that what is put here came before or after it.
    const LATER: i64 = 1 << 33;

    #[test]
    fn the_kernel_in_use_is_told_from_the_one_installed() {
        assert!(version("6.12.100+deb13-amd64") > version("6.12.57+deb13-amd64") && version("6.1.0-18-amd64").0 > version("6.1.0-9-amd64").0);
        assert_eq!(version("6.12.57+deb13-cloud-amd64"), (vec![6, 12, 57, 13], "cloud-amd64".into()));
        let n = Node::new("kernel");
        assert_eq!(running(&n.0).good, None);
        n.put("/proc/sys/kernel/osrelease", "6.12.57+deb13-amd64\n");
        n.put("/boot/vmlinuz-6.12.57+deb13-amd64", "");
        n.put("/boot/vmlinuz-6.12.90+deb13-cloud-amd64", "");
        n.put("/proc/stat", &format!("cpu 1\nbtime {LATER}\n"));
        assert_eq!((running(&n.0).good, running(&n.0).is), (Some(true), "6.12.57+deb13-amd64".into()));
        n.put("/boot/vmlinuz-6.12.100+deb13-amd64", "");
        let p = running(&n.0);
        assert!(p.good == Some(false) && p.should == "6.12.100+deb13-amd64" && !p.fix && p.unfixed.unwrap().contains("restart the node"));
        // The same name, installed again after the node started.
        std::fs::remove_file(n.0.at("/boot/vmlinuz-6.12.100+deb13-amd64")).unwrap();
        n.put("/proc/stat", "btime 1000\n");
        assert_eq!(running(&n.0).good, Some(false));
    }

    #[test]
    fn a_machine_with_the_qemu_of_before_is_named() {
        let n = Node::new("machines");
        assert_eq!(machines(&n.0).good, None);
        n.put("/usr/bin/qemu-system-x86_64", "");
        let tick = rustix::param::clock_ticks_per_second() as i64;
        let one = |pid: u32, name: &str, began: i64| {
            n.put(&format!("/proc/{pid}/cmdline"), &format!("/usr/bin/qemu-system-x86_64\0-name\0{name}\0-S\0"));
            n.put(&format!("/proc/{pid}/stat"), &format!("{pid} (qemu) x) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 {} 0 0", began * tick));
        };
        n.put("/proc/stat", "btime 1000\n");
        n.put("/proc/9/cmdline", "");
        one(10, "oxhive-101", LATER);
        assert_eq!(machines(&n.0).good, Some(true));
        one(11, "oxhive-100", 5);
        one(12, "of-somebody-else", 5);
        let p = machines(&n.0);
        assert_eq!((p.good, p.is.as_str(), p.notes), (Some(false), "1 with one from before", vec!["Machines: 100".to_string()]));
    }

    #[test]
    fn what_the_kernel_says_of_the_processor_is_told() {
        let n = Node::new("processor");
        assert_eq!(faults(&n.0).good, None);
        n.put(&format!("{FAULTS}/meltdown"), "Not affected\n");
        n.put(&format!("{FAULTS}/mds"), "Mitigation: Clear CPU buffers; SMT vulnerable\n");
        let p = faults(&n.0);
        assert!(p.good == Some(true) && p.notes.len() == 1 && p.notes[0].contains("(mds)"), "{:?}", p.notes);
        n.put(&format!("{FAULTS}/itlb_multihit"), "KVM: Vulnerable\n");
        n.put(&format!("{FAULTS}/retbleed"), "Vulnerable\n");
        let p = faults(&n.0);
        assert_eq!((p.good, p.is.as_str(), &p.notes[..2]), (Some(false), "2 open", &["itlb_multihit: KVM: Vulnerable".to_string(), "retbleed: Vulnerable".into()][..]));
    }
}
