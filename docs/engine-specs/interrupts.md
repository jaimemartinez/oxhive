# Interrupts of a PC: how they are joined, I/O APIC and local APIC

**What it is.** The way of an interrupt from a device to a processor of x86. With KVM, as Oxhive starts it, the 8259, the I/O APIC and the local APIC are of the kernel and the engine only hands them the lines, saves them and puts them back. Without KVM, or with `kernel-irqchip=split` or `off`, the engine has its own.

## Public documents

Intel SDM volume 3, chapter of the APIC; the data sheet 82093AA of the I/O APIC, and that of ICH9 for its version 0x20 and its register of EOI; the document of the API of KVM. The 8259 and the 8254 are not here: their files are MIT and are in the clean tree. The HPET: [hpet.md](hpet.md).

## Who has what

| `kernel-irqchip` | 8259 | I/O APIC | Local APIC |
|---|---|---|---|
| `on`, as it is by itself with KVM (but see below) | kernel | kernel | kernel |
| `split` | engine | engine | kernel |
| `off` with KVM | | | `KVM does not support userspace APIC` |
| Without KVM | engine | engine | engine |

When nothing is said, `q35` and `pc` take `on`, but `pc-q35-4.0`, `split`. What each machine does with an IOMMU is in the page of IOMMUs.
Types: `ioapic` and `kvm-ioapic`; `apic` and `kvm-apic`; `isa-i8259` and `kvm-i8259`.

## The lines

- A PC has 24 lines, 0 to 23. **Each one of 0 to 15 goes to the 8259 and to the I/O APIC at once**; 16 to 23 only to the I/O APIC. Lines 24 to 47 are those of a second I/O APIC, which only `microvm` has.
- **Line 0 comes into the I/O APIC by its pin 2.** Nothing comes in by the line 2, which is the second 8259.
- With KVM the engine gives the kernel that same table of routes, with one number for each line and both destinations.
- A line is raised and lowered. Two devices on one line are joined with OR before it: it goes down when the last one lets it go.

## I/O APIC

One page of memory at 0xFEC00000 (4 KiB). Property `version`, 0x20 by itself; 0x11 too, and no other: `IOAPIC only supports version 0x11 or 0x20 (default: 0x20).` That of the kernel is always 0x11. No more than two: `Only 2 ioapics allowed`.

| Offset (the low 8 bits) | |
|---|---|
| 0x00 | Which register is seen in the window |
| 0x10 | The window. Only whole, 4 bytes: anything else is not written and is read as 0 |
| 0x40 | EOI, only version 0x20 and 4 bytes: the vector that ends |

Registers: 0, the id, in bits 27 to 24; 1, the version, with 23 in bits 23 to 16; 2, the same id again; from 0x10, two for each pin, first the low half. The rest are 0, and writing in them does nothing.

**A pin**, 64 bits as in the document. Bits 12 (delivery status) and 14 (remote IRR) cannot be written. **Written as edge, its remote IRR goes off**: Linux ends an interrupt that way when there is no register of EOI, by turning it to edge and back. After every write whatever is waiting is looked at again.

**When a line comes:**
- Of level: up, it is noted and served; down, the note goes. While its remote IRR is on it waits.
- Of edge: only when it goes up and if it is not masked; masked, it is lost.
- **The polarity bit is kept and not obeyed**: a line that is up is a line that asks.

**Serving** a pin that is noted and not masked: of edge, the note goes; of level, remote IRR goes on, and if it was already on nothing is sent. What is sent is a write of 4 bytes at 0xFEE00000, as an MSI: bits 63 to 48 of the pin at bit 4 of the address (so the destination is at 12), the way of the destination at bit 2, and in the data the vector, the
trigger at bit 15 and the delivery at bit 8. If the delivery is ExtINT, the vector is asked of the 8259. **With an IOMMU that remaps interrupts, that write goes through it.**

**End of an interrupt**, from the local APIC or from the register: for each pin of level with that vector whose remote IRR is on, it goes off, and if it is still noted and not masked it is served again. **If one pin is served that way 10,000 times in a row, the next one waits 10 ms**: a guest that does not quieten its device goes on, slowly. Writing in the pin
begins the count again.

With `split`: the kernel gets one route for each pin that is not masked, renewed at every write of any pin, after a move, and when the IOMMU forgets what it knew; the interrupts are then given by the number of the pin, and the devices that signal in the kernel are told of the end of theirs too.

At reset: id 0, register 0, nothing noted, every pin masked and all else 0.

## Local APIC

One for each processor, at 0xFEE00000 for all: each one sees its own. Property `id`; `version` 0x14; `vapic` on. An id of 255 or more needs x2APIC: `APIC ID N requires x2APIC feature in CPU`.

What the SDM says, with this:

- **Registers** every 16 bytes, of 4 bytes. Smaller: they read 0 and do not write. One that does not exist reads 0 and leaves bit 7 in the register of errors. Version: 0x14 and 5 in bits 23 to 16. Writing in the register of errors does nothing, so it is never emptied but by a reset; none of the other errors is told.
- Six local vectors: timer, thermal, performance, LINT0, LINT1, error. All masked at reset. Performance and thermal keep what is written and nothing sets them off.
- **Priority**: that of the processor is the larger of the task's and of the vector in service. One that waits is given if its class, the high four bits, is above. If the task changed its priority in between, the spurious vector is given.
- **ExtINT goes before** any other: if the 8259 asks and LINT0 lets it through, the vector is that of the 8259. Also when the APIC is off.
- **To the least busy**: to the first of the destinations, by order of id. The hint of the MSI is not looked at.
- **Destination.** Physical: an APIC in xAPIC mode compares the low 8 bits, and takes 0xFF as all; in x2APIC, the 32 bits, and all is 0xFFFFFFFF, which is also for those in xAPIC mode if it is physical. Logical in xAPIC: flat, any bit in common; cluster, the same high four bits, or 0xF, and a bit in common of the low ones. Logical in
  x2APIC: the same high half and a bit in common of the low one; its own is the id without its low four bits, one half up, and the bit of those four. Each APIC of a machine is asked in its own way, whatever the way of the others.
- **INIT** with the level at 0 and trigger 1 only copies the id to that of arbitration. **SIPI** is heeded only by one that waits for it, after INIT; the first processor does not wait at the beginning.
- **Timer**: it counts 1 every nanosecond divided by the divisor, that is 1 GHz; periodic, or once. It counts from the write of the initial count; changing the divisor does not begin it again. TSC deadline is not there without KVM.
- **x2APIC**: from the registers 0x800 to 0x8FF of the processor. ICR is one of 64 bits; 0x83F sends to itself. Reading what is not there, or writing in id, LDR, DFR or the high half of ICR, is a #GP. In xAPIC all of them are.
- **Register IA32_APIC_BASE**: these are a #GP: x2APIC in a processor that does not have it; x2APIC without the bit of on; from off to x2APIC; and from x2APIC to xAPIC. Off, the bit of the APIC in CPUID goes off too. That of the first processor cannot be changed. The address is kept and the page does not move.
- **MSI**: a write of 4 bytes in the page, at its first 16 bytes, or from its second page on. Destination in bits 19 to 12, and its high part from bit 32 up; way at bit 2. With `kvm-msi-ext-dest-id`, bits 11 to 5 are 7 more of the destination, for more than 255 processors without an IOMMU.

At reset: priority 0, spurious 0xFF and off, LDR 0, DFR flat, all masked, all else 0; the base 0xFEE00000, on; the id as it was given.

**With KVM** the engine only holds the page for the writes that come from devices, which it hands over as MSI, and reads of it are all ones; an NMI from outside goes in only if LINT1 is an NMI and is not masked.

`vapic`: an aid for old Windows of 32 bits, which change the priority of the task without stop. It needs a program inside the guest, that of the kernel's, `kvmvapic.bin`. It is of another page; without it all works, slower for them.

## State

The three kinds have the same state whoever has them, so that a machine can move between them: it is asked of the kernel before it is saved and given after.

- I/O APIC: id, register, notes, 24 pins. **The counts of the storm are not saved.**
- Local APIC: base, id, arbitration, priority, spurious, LDR, DFR, the three tables of 256 bits, six vectors, errors, ICR, divisor, initial count, when it was loaded, when it is next due (or that it is not); if it waits for SIPI, and its vector.
- 8259: see its file.

The names and versions with which QEMU sends them go in [moves.md](moves.md) when it is written.

## Orders of QMP

`x-query-irq`, how many times each line went up, and `x-query-interrupt-controllers`, their state: both are text for people, that nobody has to keep the same. `inject-nmi`: to every processor, by its LINT1.

## What the tests ask

- `ide-test`, `fdc-test`, `ipmi-bt-test`, `ipmi-kcs-test` and `rtc-test` see the interrupts by the lines, with `irq_intercept_in ioapic`: **the short name `ioapic` must find one object, and only one, whose lines can be watched**; see [qtest.md](qtest.md). Where it hangs is in the answers (`boards`, `qom-tree`).
- `ioapic`, `apic`, `eventinj`, `vmexit` of kvm-unit-tests are not of QEMU, but they are the best judges of this page: they are run besides, with ours and with QEMU.
- Functional: starting Linux with `kernel-irqchip` in its three ways, and with more than 255 processors.

## Known faults, which ours does not have

- A guest may see an error of an address in the register of errors for ever, as writing in it does not empty it. Ours does what the SDM says, and `alike.py` has it as an allowed difference.
- The logical destination is told as the SDM says even when APICs of both ways are together.

## Cost

An interrupt of a device with KVM must not come into the engine's program at all when the device is worked by the kernel, and otherwise be one call. With MSI-X, one file of event for each vector and its route; routes are changed all together, once, and not one by one.

Described from: 2026-12-29, QEMU 10.0.16. Opened: `hw/intc/ioapic.c`, `hw/intc/ioapic_common.c`, `hw/intc/apic.c`, `hw/intc/apic_common.c`, `hw/i386/kvm/{apic,i8259,ioapic}.c`, `target/i386/cpu-apic.c` (MIT), parts of `hw/i386/x86-common.c` and `hw/i386/pc.c`, and headers.

## Compared

`packaging/engine/pages.py` asked this of a QEMU 10.0.16 that runs, and it is as this page says:

- the I/O APIC at the start
- the id is seen in registers 0 and 2; bits 12 and 14 of a pin cannot be written
- the window is only whole
- a level that asks sets remote IRR, writing the pin as edge clears it, and the EOI register too
- kernel-irqchip=off with KVM is refused
- the types: ioapic and apic translated, kvm-ioapic and kvm-apic with KVM; pc-q35-4.0 is split

The rest was only read. Of weight: what the local APIC does (it needs processors that run), the priorities, the messages with KVM, and the levels that ask over and over.
