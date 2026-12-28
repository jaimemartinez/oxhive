//! What Oxhive needs of the kernel, and what a site may choose. Only what it really uses is here.

use super::{MARK, Plan, Step1, fixed, ours, point, told, unknown};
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
    let Some(on) = want.ksm else { return vec![kvm] };
    let say = |on| if on { "On" } else { "Off" };
    let p = point("kernel.ksm", "Equal memory kept once (KSM)", say(on), "It saves memory when machines are alike. In exchange it uses the processor, and one machine can find out what is in the memory of another: turn it off if you do not trust all of them.");
    let ksm = match h.text(KSM).trim() {
        "" => unknown(p, "this kernel does not have it"),
        "1" => fixed(told(p, "On", on), None),
        _ => fixed(told(p, "Off", !on), None),
    };
    let ksm = if ["ksm.service", "ksmtuned.service"].iter().any(|u| h.runs(u)) && ksm.fix { fixed(ksm, Some("ksmtuned turns it on and off by itself".into())) } else { ksm };
    vec![kvm, ksm]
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
