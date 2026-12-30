// Spec: docs/engine-specs/arm-mpcore.md
//! What each Cortex-A9 has beside its processors, the same in all the boards that have one: the control of the coherence, the controller of interrupts and the timers.
//!
//! **Not done**: the pieces that each processor sees by itself (its interface, its timers). They are in the devices, but nobody can say yet that a processor sees something else than the rest; all see those of processor 0.
use crate::board::Value;
use crate::small::Build;
use oxhive_engine_base::{Made, Refused, Slot};
use oxhive_engine_chips::arm_gic::{Gic, GicSetup, Out};
use oxhive_engine_chips::{a9_gtimer, a9_scu, arm_mptimer};
use std::sync::Arc;

pub const LEN: u64 = 0x2000;

pub struct Block {
    pub gic: Arc<Slot>,
    pub setup: GicSetup,
    path: String,
}
impl Block {
    /// A line of a device to a common interrupt, that is counted without those of each processor.
    pub fn hears(&self, b: &mut Build, from: &Arc<Slot>, line: u16, irq: u16) {
        b.join(from, line, &self.gic, self.setup.line(32 + irq, 0));
        // It is seen that they go through the whole of it.
        b.points(from, line, format!("{}/unnamed-gpio-in[{irq}]", self.path));
    }
}

/// At `at`, for the processors that `b` has already. `irqs`: with the 32 of each one.
pub fn block(b: &mut Build, path: &str, at: u64, irqs: u16, security: bool) -> Result<Block, Refused> {
    let cpus = u8::try_from(b.made.processors.len()).map_err(|_| Refused::new("num-cpu must be between 1 and 4"))?;
    let number = |n: u64| Value::Number("uint32", n);
    let mut values = Build::device([("num-cpu", number(cpus.into())), ("num-irq", number(irqs.into()))]);
    // The interrupts of its controller, and those of the virtual ones, that it has not.
    for n in 0..4 * cpus {
        let to = if n < 2 * cpus { format!("{}/unnamed-gpio-in[{}]", b.made.processors[usize::from(n % cpus)].path, n / cpus) } else { String::new() };
        values.push((format!("sysbus-irq[{n}]"), Value::Link("irq", to)));
    }
    b.on_bus(path, "a9mpcore_priv", values);
    (0..irqs - 32).for_each(|n| b.thing(format!("{path}/unnamed-gpio-in[{n}]"), "irq", Vec::new()));
    b.region(path, "a9mp-priv-container", at, LEN, 0);
    let before = b.under(format!("{path}/a9mp-priv-container[0]"), at);
    let setup = GicSetup { cpus, irqs, revision: 1, security, priority_bits: 5, ..GicSetup::default() };
    let values = [
        ("num-cpu", number(cpus.into())),
        ("num-irq", number(irqs.into())),
        ("revision", number(1)),
        ("has-security-extensions", Value::Yes(security)),
        ("has-virtualization-extensions", Value::Yes(false)),
        ("num-priority-bits", number(5)),
    ];
    let gic = b.chip(&format!("{path}/gic"), Made::of::<Gic>(setup)?, "arm_gic", &[Some(at + 0x1000), Some(at + 0x100)], values)?;
    for cpu in 0..cpus {
        b.interrupt(&gic, setup.out(Out::Irq) + u16::from(cpu), cpu.into(), 0);
        b.interrupt(&gic, setup.out(Out::Fiq) + u16::from(cpu), cpu.into(), 1);
    }
    let of = |cpus: u8| [("num-cpu", Value::Number("uint32", cpus.into()))];
    b.chip(&format!("{path}/scu"), Made::of::<a9_scu::Scu>(a9_scu::Setup { cpus })?, "a9-scu", &[Some(at)], of(cpus))?;
    let count = b.chip(&format!("{path}/gtimer"), Made::of::<a9_gtimer::Count>(a9_gtimer::Setup { cpus })?, "arm.cortex-a9-global-timer", &[Some(at + 0x200)], of(cpus))?;
    let timers = |b: &mut Build, name: &str, from: u64| b.chip(&format!("{path}/{name}"), Made::of::<arm_mptimer::Timers>(arm_mptimer::Setup { cpus })?, "arm_mptimer", &[Some(at + from)], of(cpus));
    let own = timers(b, "mptimer", 0x600)?;
    let dog = timers(b, "wdt", 0x620)?;
    for cpu in 0..cpus {
        for (from, irq) in [(&count, 27), (&own, 29), (&dog, 30)] {
            b.join(from, cpu.into(), &gic, setup.line(irq, cpu));
        }
        // What only it sees has no place.
        for (of, name, size) in [("gic", "gic_cpu", 0x100), ("gtimer", "a9gtimer per cpu", 0x20), ("mptimer", "arm_mptimer_timerblock", 0x20), ("wdt", "arm_mptimer_timerblock", 0x20)] {
            b.region_in("", &format!("{path}/{of}"), name, (0, size), 0);
        }
    }
    b.under(before.0, before.1);
    Ok(Block { gic, setup, path: path.into() })
}
