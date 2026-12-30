# Memory and ports: who answers

**What it is.** What a processor or a device gets when it reads or writes an address. This first part is what every device needs; the memory of the guest itself (`-object memory-backend-*`, slots of KVM, hot plug) comes after.

## Where nobody is

| | Read | Write |
|---|---|---|
| Ports, all machines with them | All ones, of the size asked | Nothing |
| Memory | **Zeros** | Nothing |
| Configuration of a PCI function that is not there | All ones | Nothing |

A real PC gives ones in memory too. QEMU gives zeros, and so does ours. `readb` and the others of qtest get the same, with `OK`. A processor that is not of x86 may get an error of the bus, which is the machine's to say.

## Sizes

A device says two things of each of its zones: **which sizes it accepts**, and **which it works with**. If it says nothing it accepts 1, 2 and 4 bytes, aligned, and works with the same.

1. An access is first cut at what the device accepts at most, and at the alignment of its place **inside the zone**: 2 bytes at an odd one are two of 1; 4 at one that is only a multiple of 2, two of 2. A device can say that it takes them whole without being aligned.
2. If a piece is smaller than what it accepts, or is not accepted for another reason, it is as if nobody were there, but **always zeros, also in the ports**.
3. Each piece is cut again in those that the device works with, from the low address up, and they are joined in the order of its bytes. If it works with larger ones, it is given a larger one: a read gives the part that was asked, and a write has zeros in the rest.

So 2 bytes at port 0x3F8 are a read of 0x3F8 and then one of 0x3F9, with what each one does to the port; and 4 bytes at 0x3FC, four.

**Zones may be one over another, and the size does not move an access to its neighbour**: 4 bytes at port 0xCF8 go to PCI and 1 byte at 0xCF9 to the restart, although the second is inside the first. Who answers is found by the address where it begins.

## A device that calls itself

While a device answers, an access to its own zones from what it is doing is refused, as if it had failed, and there is one warning. This stops a guest that points a device at itself. The local APIC is let through.

Described from: 2026-12-29, QEMU 10.0.16. Opened: parts of `system/memory.c`, `system/physmem.c`, `system/ioport.c`, `hw/pci/pci_host.c`.

## Compared

`packaging/engine/pages.py` asked this of a QEMU 10.0.16 that runs, and it is as this page says:

- nobody there: ones in the ports, zeros in memory, and writes do nothing
- two bytes at a port of the serial line are its two registers
- 4 bytes at 0xCF8 are PCI's, 1 at 0xCF9 is not
- a size that is not accepted gives zeros, also in the ports

The rest was only read. Of weight: the count of what is written while a move runs, the order between regions that overlap, and what a device does when it is asked again from inside.
