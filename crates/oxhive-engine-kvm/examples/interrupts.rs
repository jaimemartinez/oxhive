// Public: the interface of KVM (KVM_SIGNAL_MSI, KVM_IRQFD) as its documentation describes it
//! What it costs to give an interrupt that is a message in the two ways that the kernel has: a call for each one, and a file whose writes are interrupts.
use kvm_bindings::{KVM_IRQ_ROUTING_MSI, KvmIrqRouting, kvm_irq_routing_entry, kvm_irq_routing_msi, kvm_msi};
use kvm_ioctls::Kvm;
use std::time::Instant;
use vmm_sys_util::eventfd::EventFd;

const TIMES: u32 = 1_000_000;

fn main() {
    let vm = Kvm::new().unwrap().create_vm().unwrap();
    vm.create_irq_chip().unwrap();
    let _cpu = vm.create_vcpu(0).unwrap();
    let (at, data) = (0xfee0_0000, 0x41);
    let mut one = kvm_irq_routing_entry { gsi: 24, type_: KVM_IRQ_ROUTING_MSI, ..Default::default() };
    one.u.msi = kvm_irq_routing_msi { address_lo: at, data, ..Default::default() };
    vm.set_gsi_routing(&KvmIrqRouting::from_entries(&[one]).unwrap()).unwrap();
    let file = EventFd::new(libc::EFD_NONBLOCK).unwrap();
    vm.register_irqfd(&file, 24).unwrap();
    for turn in 0..7 {
        let t = Instant::now();
        for _ in 0..TIMES {
            let _ = vm.signal_msi(kvm_msi { address_lo: at, data, ..Default::default() });
        }
        let call = t.elapsed();
        let t = Instant::now();
        for _ in 0..TIMES {
            file.write(1).unwrap();
        }
        println!("turn {turn}: {:.0} ns by a call, {:.0} ns by a file", call.as_nanos() as f64 / f64::from(TIMES), t.elapsed().as_nanos() as f64 / f64::from(TIMES));
    }
}
