// Spec: docs/engine-specs/interrupts.md
// Public: Documentation/virt/kvm/api.rst of Linux
//! The lines of a PC and the interrupts that are messages, joined to the kernel.
//!
//! Lines 0 to 23 go to the chips of the kernel, each one of 0 to 15 to the 8259 and to the I/O APIC at once. The numbers after them are messages, for whoever signals from a file (`irqfd`). The kernel takes all the
//! routes together, so they are kept here.
use crate::{lock, refused};
use kvm_bindings::*;
use kvm_ioctls::VmFd;
use oxhive_engine_base::{Refused, Sink};
use std::sync::{Arc, Mutex};

pub(crate) const LINES: u32 = 24;

/// Where a message goes: what is written, and at what address.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Route {
    pub at: u64,
    pub data: u32,
}

#[derive(Default)]
pub(crate) struct Routes {
    /// Whether the chips are those of the kernel, or only its local APICs.
    pub chips: bool,
    /// From line `LINES` on, or from 0 if the chips are ours: there they are its pins.
    pub messages: Vec<Option<Route>>,
    /// Those that have been given and nobody uses.
    pub taken: Vec<bool>,
}

impl Routes {
    pub fn first(&self) -> u32 {
        if self.chips { LINES } else { 0 }
    }
    fn entries(&self) -> Vec<kvm_irq_routing_entry> {
        let chip = |gsi, irqchip, pin| kvm_irq_routing_entry { gsi, type_: KVM_IRQ_ROUTING_IRQCHIP, u: kvm_irq_routing_entry__bindgen_ty_1 { irqchip: kvm_irq_routing_irqchip { irqchip, pin } }, ..Default::default() };
        let mut out = Vec::new();
        if self.chips {
            for n in 0..LINES {
                match n {
                    // The second 8259 comes in by this one, and no device.
                    2 => continue,
                    0..8 => out.push(chip(n, KVM_IRQCHIP_PIC_MASTER, n)),
                    8..16 => out.push(chip(n, KVM_IRQCHIP_PIC_SLAVE, n - 8)),
                    _ => {}
                }
                out.push(chip(n, KVM_IRQCHIP_IOAPIC, if n == 0 { 2 } else { n }));
            }
        }
        for (n, r) in self.messages.iter().enumerate() {
            if let Some(r) = r {
                let msi = kvm_irq_routing_msi { address_lo: r.at as u32, address_hi: (r.at >> 32) as u32, data: r.data, ..Default::default() };
                out.push(kvm_irq_routing_entry { gsi: self.first() + n as u32, type_: KVM_IRQ_ROUTING_MSI, u: kvm_irq_routing_entry__bindgen_ty_1 { msi }, ..Default::default() });
            }
        }
        out
    }
    pub fn give(&self, vm: &VmFd) -> Result<(), Refused> {
        let all = KvmIrqRouting::from_entries(&self.entries()).map_err(|_| Refused::new("KVM: there are too many interrupts"))?;
        vm.set_gsi_routing(&all).map_err(refused("it does not take where the interrupts go"))
    }
}

/// The lines 0 to 23 of the kernel, for `Machine::join_sink`. Those that several devices move are high while any of them has it high.
pub(crate) struct Pins {
    pub vm: Arc<VmFd>,
    /// How many have each one high. Its lock goes around what the kernel is told, so that it hears of them in their order.
    pub high: [Mutex<u32>; LINES as usize],
}

impl Sink for Pins {
    fn line(&self, line: u16, high: bool) {
        let Some(count) = self.high.get(usize::from(line)) else { return };
        let mut count = lock(count);
        let before = *count > 0;
        *count = if high { *count + 1 } else { count.saturating_sub(1) };
        if before != (*count > 0) {
            // It only fails if there is no such line, and there are 24.
            let _ = self.vm.set_irq_line(line.into(), !before);
        }
    }
}

pub(crate) fn message(vm: &VmFd, r: Route) {
    // One that nobody waits for is lost, as in the bus.
    let _ = vm.signal_msi(kvm_msi { address_lo: r.at as u32, address_hi: (r.at >> 32) as u32, data: r.data, ..Default::default() });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pc_has_these_routes() {
        let r = Routes { chips: true, messages: vec![None, Some(Route { at: 0xfee0_0000, data: 0x4021 })], taken: vec![true, true] };
        let e = r.entries();
        let of = |gsi: u32| e.iter().filter(|e| e.gsi == gsi).map(|e| e.type_).collect::<Vec<_>>();
        assert_eq!((of(0).len(), of(2).len(), of(4).len(), of(15).len(), of(16).len(), of(23).len()), (2, 0, 2, 2, 1, 1));
        assert_eq!((of(24), of(25)), (vec![], vec![KVM_IRQ_ROUTING_MSI]));
        assert_eq!(Routes::default().entries().len(), 0);
    }
}
