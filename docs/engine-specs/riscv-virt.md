# RISC-V: `virt`, and the watchdog of `sifive_e`

`virt` of 32 and 64 bits carries some 220 cases of qtest (most of them the tests of the devices of virtio and PCI, that also run here) and 8 functional ones. **Nothing of `hw/riscv` can be taken over.** The processor is in another page.

Public documents: the RISC-V privileged specification, the "Advanced Interrupt Architecture" (AIA), "Platform-Level Interrupt Controller", "ACLINT" and "Supervisor Binary Interface" specifications, the manual of OpenSBI for how a firmware is started, the devicetree specification with the bindings of Linux, and the manual of the FE310 of SiFive.

## The map

| Address | Size | Is | Inputs |
|---:|---:|---|---|
| 0x1000 | 0xf000 | Memory that is only read, where the processors start | |
| 0x100000 | 0x1000 | End and restart | |
| 0x101000 | 0x1000 | Clock (goldfish) | 11 |
| 0x2000000 | 0x10000 for each socket | Software interrupts and timer | |
| 0x2f00000 | 0x4000 for each socket | Software interrupts of supervisor, with `aclint=on` | |
| 0x3000000 | 0x10000 | Ports of PCI | |
| 0x3010000 | 0x1000 | IOMMU, with `iommu-sys=on` | 36 to 39 |
| 0x4000000 | 0x2000000 | Devices that are added with `-device` without a bus | 64 to 95 |
| 0xc000000 | 0x600000 for each socket: 0x200000, and 0x1000 for each of 1,024 contexts | The PLIC | |
| 0xc000000, 0xd000000 | 0x8000 for each socket | The two APLIC, of machine and supervisor, in place of the PLIC | |
| 0x10000000 | 0x100 | Serial port 16550, clock of 3,686,400 Hz | 10 |
| 0x10001000 + 0x1000 n | 0x1000 | Eight places of virtio | 1 + n |
| 0x10100000 | 0x18 | fw_cfg: data at 0, choice at 8, DMA at 16 | |
| 0x20000000 | 2 × 0x2000000 | Two flash memories: sectors of 256 KiB, 32 bits wide made of two of 16; `pflash0`, `pflash1`. Numbers 0x89, 0x18 | |
| 0x24000000, 0x28000000 | | The IMSIC of machine and of supervisor | |
| 0x30000000 | 0x10000000 | Configuration of PCI Express, 256 buses | |
| 0x40000000 | 0x40000000 | Memory of PCI | |
| 0x80000000 | | Memory | |

- Memory of PCI above: in 64 bits, 16 GiB, at the first multiple of 16 GiB after the end of the memory; in 32 bits, 4 GiB at 0x300000000. The bridge is the generic one of `pcie-more.md`, with inputs 32 to 35, and they turn with the number of the device.
- An address of 0 is good for a PCI device here.
- 32 bits: more than 10 GiB of memory is cut to 10, and it says so.
- Up to 512 processors, and up to 4 sockets, that are the nodes of NUMA. Each socket has its own interrupt controller and timers. With two, virtio and PCI are on the second; with three, PCI is on the third. Default processor: `rv32` or `rv64`.
- The processors of a socket have to be numbered one after another; if not, it ends with 1.

Options of the machine: `aclint` (off; only with the translator or in the tests), `aia` (`none`, `aplic`, `aplic-imsic`), `aia-guests` (0 to 7), `acpi` (it is on unless it is `off`), `iommu-sys` (off; an IOMMU of PCI added with `-device` turns it off).

**The tests of devices start it with `aclint=on,aia=aplic-imsic`**, so the usual PLIC is not what they need first.

## Its chips

**End and restart**: a write of 32 bits at 0. The low half 0x5555, end; 0x3333, end as a panic; both with the high half as the code with which the program ends. 0x7777, restart. It reads 0.

**Timer**: 10 MHz. The value of each processor at 0x4000 + 8n, the count at 0xbff8. With `aplic-imsic` there are no software interrupts here: the values are at 8n, the count at 0x7ff8, and each socket takes 0x8000. They are read and written in 32 or 64 bits. The timer interrupt of machine is a level: up while the count is not below the value. To write the count moves it, and all the values are looked at again. The count is that which the `time` register of the processors shows. A reset puts it at 0. A value so far away that it does not fit is never.

**Software interrupts**: a word for each processor, only its bit 0. That of machine is read back, and is put up and down. That of supervisor always reads 0, a write of 1 puts it up, and it is the processor that takes it down.

**PLIC**: 96 inputs with input 0 never used, 3 bits of priority. For each processor two contexts, machine and then supervisor. Words of 32 bits, and no other size: priority at 4n; what waits at 0x1000; what is on at 0x2000 + 0x80 for each context; threshold at 0x200000 + 0x1000 for each context, and claim 4 after it.

- An input that goes up marks it as waiting; when it goes down nothing changes.
- A context asks while there is an input that waits, is on, is not claimed, and has a priority above the threshold. Claim gives the one of most priority, and of these the lowest; it stops waiting, and does not ask again until its number is written back in the same place. A number that is not of an input does nothing.
- Priorities and thresholds keep their 3 low bits. What waits cannot be written.

**APLIC and IMSIC**: as the AIA specification says, with 96 inputs, 3 bits of priority and 255 messages. The APLIC of supervisor hangs from that of machine. With `aplic-imsic` they send messages, and with `aplic` they are wired to the processors. The IMSIC of a processor has 4 KiB for machine, and for supervisor 4 KiB and 4 more for each guest, rounded up to a power of 2. Between sockets there are 16 MiB.

**Clock**: 64 bits of nanoseconds since 1970, from the same clock as `-rtc`. Words of 32 bits: 0x00 low half of the time (to read it keeps the high half for the next word), 0x04 high half; 0x08 and 0x0c the alarm, that is set when the low half is written; 0x10 interrupt on; 0x14 any write takes the alarm away; 0x18 whether there is one; 0x1c any write takes the interrupt down. An alarm of the past goes off at once.

## What is given to the guest

The device tree describes all of the above, with the usual names of the bindings of Linux: `riscv-virtio` for the machine; `riscv,clint0` or `riscv,aclint-mswi`, `-mtimer` and `-sswi`; `riscv,plic0`, or `riscv,aplic` and `riscv,imsics`; `pci-host-ecam-generic`; `virtio,mmio`; `ns16550a`; `google,goldfish-rtc`; `cfi-flash` with a width of 4; `qemu,fw-cfg-mmio`; `sifive,test0` with `syscon`, and with it `syscon-reboot` and `syscon-poweroff`; and for each processor its instructions, its kind of table and its blocks of cache, in groups by socket. In `/chosen` are the serial port, the arguments of the kernel, where the initial disk is, and 32 random bytes that change at each reset. `-dtb` puts another in its place, and `-machine dumpdtb=FILE` writes this one.

There are also tables of SMBIOS, and of ACPI unless it is off, given by fw_cfg. The two cases of `bios-tables-test` compare the second ones byte for byte: they are data to be taken from a run of the original, not yet asked.

## How it starts

- `-bios`: without it, or `default`, the OpenSBI that comes with it (`opensbi-riscv32-generic-fw_dynamic.bin`, and `64`); `none`, nothing; if not, a file. An ELF goes where it says, and any other thing at the beginning of memory. In a test (`-accel qtest`) it is no error that the file is not there.
- `-kernel`: an ELF where it says, and it **starts at its lowest address and not at its entry**; an image of U-Boot; or any other thing, at the first multiple of 2 MiB (4 in 32 bits) after the firmware.
- `-initrd`: at the beginning of the kernel and half of the memory, or 512 MiB if this is less.
- The device tree: as high as it can be in the memory, at a multiple of 2 MiB; in 32 bits also below 3 GiB. If it does not fit after the kernel and the disk, it ends with 1.
- A disk in `pflash0`: with `-bios none` the processors start in it; if not, it takes the place of the kernel, after the firmware.
- All the processors start at 0x1000, in machine mode, with a few instructions that load `a0` with the number of the processor, `a1` with the address of the device tree and `a2` with that of a small table, and jump to the firmware. The table is that of the dynamic firmware of OpenSBI: its mark (0x4942534f), version 2, address of the kernel, mode 1 (supervisor), options 0, processor 0; in words of the size of a register. As in [malta.md](malta.md), only the effect counts.
- With KVM there is no firmware: `none`, or it ends with 1. The processor starts in the kernel, in supervisor mode.

## `riscv-csr-test`

Two cases with two orders of the test channel, `csr get_csr PROCESSOR NUMBER VALUE` and `set_csr`, that read and write a register of the processor. The answer is `OK 0 ` and the value in hexadecimal, with all its digits and no `0x`. `veyron-v1` has 0x61f as its maker, and keeps 0xff in `miselect`. In `tt-ascalon` the register `seed` gives in its two high bits (of 32) that there is a random number, or that it is broken, and no bit above.

## The watchdog of `sifive_e`

10 cases. `sifive_e` has it at 0x10000000, with input 1 of its PLIC. Its count goes at 32,768 Hz and has 31 bits.

| Address | Is |
|---:|---|
| 0x00 | Setting: bits 0 to 3, how much the count is shifted; 8, restart when it ends; 9, back to 0 when it ends; 12, counts always; 13, counts while the processor is awake (here, the same); 28, it has ended |
| 0x08 | The count |
| 0x10 | The count shifted, to be read |
| 0x18 | Write 0xd09f00d: the count goes to 0 |
| 0x1c | Key. Write 0x51f15e and **the next write to another register is taken, and only that one**; it reads 1 while it is open |
| 0x20 | Value to compare, 16 bits; at first 0xbeef |

- With no key, a write does nothing. The write that it lets through closes it, also a wrong one to 0x18.
- It ends when the low 16 bits of the shifted count are not below the value: bit 28 goes up and with it the interrupt, until the setting is written without that bit; and the count begins again if bit 9 says so. With bit 8 it does what `-action watchdog=` says.
- A reset clears bits 8, 12 and 13, and puts the value back. The rest of the setting stays.
- The rest of that part, up to 0x150, reads 0.

## In what order

The machine with `aclint=on,aia=aplic-imsic` and no processor that runs: it gives the 216 cases of the devices and the common ones. Then the watchdog and the two registers. Then, with the translator, OpenSBI as far as its first screen (`virt`, and with their own boards `spike` and `sifive_u`), and Linux with a disk (5 cases).

Nothing of this page was run.

Described from: 2026-12-30, QEMU 10.0.16. Opened: `hw/riscv/{virt,boot}.c`, `hw/intc/{riscv_aclint,sifive_plic}.c`, `hw/misc/{sifive_test,sifive_e_aon}.c`, `hw/rtc/goldfish_rtc.c` and their headers; `tests/qtest/riscv-csr-test.c`, `tests/qtest/libqos/riscv-virt-machine.c`, `tests/functional/test_riscv*.py`.
