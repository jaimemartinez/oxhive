# LoongArch: `virt`

The only machine of LoongArch. It carries 157 cases of qtest (149 are the tests of the devices of virtio and PCI, that also run here, 5 of NUMA) and one functional. All but one ask for no instruction of the processor. **Nothing of `hw/loongarch` nor of its interrupt chips can be taken over.** Read, not run.

Public documents: volume 1 of the LoongArch reference manual (control registers, IOCSR), the user manual of the Loongson 3A5000 (interrupts between processors, extended interrupt controller), that of the 7A1000 (its interrupt controller and its clock), "Booting Linux/LoongArch" of the kernel, the bindings of Linux and ACPI 6.5.

Names: `virt`, the default one. Up to 256 processors; `la464` by default, that is also what `max` is, and `la132`. Memory `loongarch.ram`. Network card `virtio-net-pci`. Disks virtio, no CD of its own.

## The map

| Address | Size | Is | Input |
|---:|---:|---|---|
| 0 | first 256 MiB | Memory | |
| 0x10000000 | 0x400 | Interrupt controller of the bridge (7A) | |
| 0x1001041c | 4 | Nothing; Linux touches it | |
| 0x100d0100 | 0x100 | Clock of the 7A | 6 |
| 0x100e0000 | 4 | Events of ACPI: which | 7 |
| 0x100e0004 | 24 | Memory that is plugged | |
| 0x100e001c | 3 | Sleep, state, reset | |
| 0x100e001f | 12 | Processors that are plugged | |
| 0x16000000 | 0x2000000 | Devices that are added with `-device` without a bus | 8, 9 |
| 0x18004000 | 0xc000 | Ports of PCI from 0x4000 to 0xffff | |
| 0x1c000000, 0x1d000000 | 16 MiB each | Two flash memories: sectors of 256 KiB, 32 bits wide made of two of 16, numbers 0x89, 0x18; `pflash0`, `pflash1`. With an image, as big as the image | |
| 0x1e020000 | 0x18 | fw_cfg: data at 0, choice at 8, DMA at 16 | |
| 0x1fe001e0 + 0x100 n | 0x100 | Four serial ports 16550 | 2 + n |
| 0x20000000 | 0x8000000 | Configuration of PCI Express, 128 buses | |
| 0x2ff00000 | 8 | Messages of interrupt | |
| 0x40000000 | 0x40000000 | Memory of PCI | |
| 0x80000000 | | The rest of the memory, and after it the one that can be plugged | |

- PCI: the generic bridge of `pcie-more.md`, inputs 16 to 19, and they turn with the number of the device.
- The inputs are those of the controller of the bridge. In ACPI they are counted from 64.
- Devices without a bus: `ramfb`, `uefi-vars-sysbus`, `tpm-tis-device`.
- Events and plugged memory and processors, as in `arm-virt.md`: power button always, processors always, memory if there are slots. NVDIMM is not plugged here.

Options: `acpi` (on unless `off`) and `v-eiointc` (on unless `off`; when it is translated, off unless it is asked for; with the accelerator of the tests, on).

## The other space: IOCSR

A space of addresses apart, that the processor reaches with its own instructions. Each access carries the number of the processor that makes it.

| Address | Is |
|---:|---|
| 0x0 | Version, 0x11 |
| 0x8 | Features: bits 2 (messages), 3 (extended controller), 4 (interrupts between processors by control register); with KVM also 11 |
| 0x10 | `Loongson` |
| 0x20 | `3A5000` |
| 0x420 | Bit 48, extended controller on; bit 49, the number of the input goes encoded. Without `v-eiointc`: it reads bit 48 and writes do nothing. With it, they are bits 1 and 2 of its configuration, and the second never stays |
| 0x1000 | Interrupts between processors |
| 0x1400 | Extended controller, 0x900 bytes |
| 0x40000000 | Extension of that controller, only with `v-eiointc` |

Accesses of 4 and of 8 bytes in all of them, save the two noted below.

### Interrupts between processors, `loongarch_ipi`

For the processor that asks: 0x1000 state (only read), 0x1004 enable, 0x1008 set and 0x100c clear (they read 0), 0x1020 to 0x103f four boxes of 64 bits. Setting a bit that is enabled raises input 12 of the processor. It falls when the last bit is cleared and the enable is not 0.

- 0x1040: sends. Bits 0 to 4, which bit to set; bits 16 to 25, to whom.
- 0x1048, only 8 bytes: writes in a box. Bits 2 to 4, which half; 16 to 25, whose; 27 to 30, the bytes that **stay as they were**; 32 to 63, the datum.
- 0x1158, only 8 bytes: the same for any address of the IOCSR of another processor, in bits 0 to 15.
- To a processor that there is not: error of decoding.

### Extended controller, `loongarch_extioi`

256 inputs, in groups of 32. Offsets are of the IOCSR space.

| Address | Is |
|---:|---|
| 0x14a0, 32 bytes | Kind of node; kept, no effect |
| 0x14c0, 8 bytes | For each group, a byte: the output of the processor, by the lowest bit set. From 4 on, or 0, it is output 0 |
| 0x1600, 32 bytes | Enable, a bit for each input |
| 0x1680, 32 bytes | Bounce; kept, no effect |
| 0x1800, 32 bytes | Pending for the processor that asks; writing 1 clears. After those 32 bytes it reads 0 and writes do nothing |
| 0x1c00, 256 bytes | For each input, a byte: the processor. By the lowest of its first four bits (none: the first), or the number itself when the encoding of processors is on. One that there is not changes nothing |

- An input that rises and is enabled becomes pending in its processor. The output is up while something is pending in it. The outputs 0 to 7 go to inputs 2 to 9 of the processor.
- Enabling an input that is up makes it pending; disabling it takes it away. Moving it to another processor while it is up takes the pending along.
- A reset only puts the configuration to 0.

Extension: 0, features, 0xb: bits 0 (extension), 1 (it can be turned on and off) and 3 (encoded processor), but not 2 (encoded input); 4, configuration, of which only the bits that are in the features stay. While bit 1 is set, only 0 can be written; anything else, and writing the features, is an error of access.

## Controller of the bridge, `loongarch_pic`

32 inputs (`pch_pic_irq_num`, 1 to 32), in registers of 64 bits, that are read and written in 32.

| Offset | Is |
|---:|---|
| 0x0 | 0x07000000 |
| 0x4 | Version 1, and in bits 16 to 31 the number of inputs less one |
| 0x20 | Mask; 1 closes. All ones after a reset |
| 0x40 | Messages on; kept |
| 0x60 | By edge |
| 0x80 | Clears those that go by edge |
| 0xc0, 0xe0 | Automatic; they read 0 |
| 0x100, 64 bytes, one by one | Route; 1 after a reset, no effect |
| 0x200, 64 bytes, one by one | Input of the extended controller that each one takes; 0 after a reset. From 32 on it goes nowhere |
| 0x3a0 | In service and not masked; it can be written |
| 0x3e0 | Polarity; kept |

By level, it follows the input. By edge, a rise marks it and only 0x80 clears it. Opening the mask of one that is waiting passes it, and closing it takes it away. When one write opens several, the original passes only the lowest one; **ours passes them all**.

Messages, `loongarch_pch_msi` (`msi_irq_base`, `msi_irq_num`; here 32 and 224): the low byte of what is written is the input of the extended controller. One outside its range: ours does nothing and notes it. It reads 0.

## Clock, `ls7a_rtc`

Accesses of 4 bytes. Two counters: the calendar and one of 32,768 Hz. Neither moves nor takes writes until it is on; off, they read 0.

| Offset | Is |
|---:|---|
| 0x24, 0x2c | Calendar, written and read: month in 26 to 31 (from 1), day 21 to 25, hour 16 to 20, minute 10 to 15, second 4 to 9; tenths, 0 |
| 0x28, 0x30 | Year, less 1900 |
| 0x34, 0x38, 0x3c | Three alarms of the calendar: year (its six low bits) 26 to 31, month 22 to 25, day 17 to 21, hour 12 to 16, minute 6 to 11, second 0 to 5 |
| 0x40 | Bits 13 (counter), 11 (calendar) and 8 (oscillator, that both need) |
| 0x64, 0x68 | Counter, written and read |
| 0x6c, 0x70, 0x74 | Three alarms of the counter |

An alarm that is reached raises the input, and in the original nothing lowers it ever again, though the device tree says that it goes by level. Turning a counter on starts its three alarms, also those that are 0, that are already past. A reset takes the alarms and the control away; the time that was set stays.

## How it starts

Order: without firmware, with `-kernel`; with firmware (`-bios` or the first flash), always from the firmware. Both at once, the flash and `-bios`: error, 1.

- **With firmware**: the processors start at 0x1c000000. The kernel goes whole by fw_cfg, with the initial disk and the command line.
- **Without firmware**: the first processor starts in the entry of the kernel, with register 4 = 1, register 5 = the address of the command line and register 6 = that of a system table of EFI. The kernel is ELF, or an EFI image of Linux, also compressed ("zboot"): `MZ`, entry in 8, where it loads in 24, and 0x818223cd in 56. Addresses, their 48 low bits.
- The initial disk goes after the kernel and four times its size more, rounded up to 64 KiB. If it does not fit, error, 1.
- Command line in 0, 511 bytes. System table in 0x200, with its list of tables: that of the initial disk (`5568e427-68fc-4f3d-ac74-ca555231cc68`: address and size, 0 without one) and the device tree (`b1b621d5-f19c-41a5-830b-d9152c69aae0`). The original also sets out to put the map of memory, but one table falls upon another and no guest can find it. Linux takes the memory from the device tree. **Ours leaves it out.**
- Device tree at 0x100000, always, also with firmware.
- The other processors start in 0x1c000000, in a small program of ours. It turns interrupts off, empties its box, enables all interrupts between processors and sleeps until the low half of its first box is not 0. Then it clears what is pending, closes that input and jumps to the 64 bits of the box. The rest of the flash memory reads 0.
- Neither kernel nor firmware: it starts in 0x1c000000, with a warning except in the tests.

A reset does all this again.

fw_cfg has, besides the usual: number of processors and the most there can be, memory, `etc/memmap` (for each piece: address and length of 64 bits, kind of 32, 1, and 32 of zeros; the pieces of node 0 first), the tables of SMBIOS (3.0; `QEMU`, `QEMU Virtual Machine`, `virt`) and those of ACPI.

## Processors

The number of a processor is its thread, core and socket, each in as many bits as it needs; with more than 256 in all, error, 1. Node of NUMA by default: the socket, going round the nodes. A processor that is plugged says `socket-id`, `core-id` and `thread-id`; one that is out of range or taken is an error. The first cannot be taken away.

The words of configuration (CPUCFG) that are not 0:

| Word | `la464`, `max` | `la132` |
|---:|---:|---:|
| 0 | 0x14c010 | 0x148042 |
| 1 | 0x3f2f2fe (with KVM, 47 bits of address: 0x3f2f2ee) | 0x311f1fd |
| 2 | 0x60c0cf | |
| 4 | 100000000 | |
| 5 | 0x10001 | |
| 16 | 0x2c3d | |
| 17, 18 | 0x6080003 | |
| 19 | 0x608000f | |
| 20 | 0x60e000f | |

Control registers of `la464` that say what it is: ASID 0xa0000, PRCFG1 0x72f8, PRCFG2 0x3ffff000, PRCFG3 0x8073f2. Options `lsx` and `lasx`. Inputs: 11 the timer, 12 those between processors.

## Device tree

Root `linux,dummy-loongson3`, two cells and two. `/chosen` with `rng-seed` (32 bytes, new at each reset) and `stdout-path`, the first serial.

- `/cpus/cpu@N`: `loongarch,Loongson-3A5000` or `loongarch,Loongson-1C103`, `reg` N, node of NUMA; `/cpus/cpu-map/socketS/coreC[/threadT]`.
- `/memory@A`, one for each piece of each node.
- `/fw_cfg@1e020000`, `qemu,fw-cfg-mmio`, coherent; `/flash@1c000000`, `cfi-flash`, the two, width 4.
- `/cpuic`, `loongson,cpu-interrupt-controller`, one cell; `/eiointc@1400`, `loongson,ls2k2000-eiointc`, 0x800 bytes, one cell, input 3 of the former.
- `/platic@10000000`, `loongson,pch-pic-1.0`, two cells, `loongson,pic-base-vec` 0; `/msi@2ff00000`, `loongson,pch-msi-1.0`, `loongson,msi-base-vec` 32, `loongson,msi-num-vecs` 224.
- `/pcie@20000000`, `pci-host-ecam-generic`, buses 0 to 127, coherent, `msi-map` of everything.
- `/serial@…`, `ns16550a`, 100 MHz; `/rtc@100d0100`, `loongson,ls7a-rtc`; all by level, high.
- `/ged@100e001c`, `syscon` of 8 bits; `/reboot` writes 0x42 in 2 and `/poweroff` 0x34 in 0.

## ACPI

Tables: DSDT, FADT 5 (hardware-reduced, with reset), MADT 1, PPTT, SRAT, SPCR 2, SLIT and HMAT if NUMA asks for them, MCFG, TPM2, and those of `-acpitable`; RSDT, not XSDT. Makers `BOCHS ` and `BXPC    `.

- MADT: for each possible processor, structure 17 (place, number, whether it is there); 20, extended controller, input 3, node 0, map 0xffff; 21, messages, from 0x40, 0xc0 of them; 22, bridge, 0x1000 bytes, from 0x40.
- DSDT, in `\_SB`: `COM0` to `COM3`, `PNP0501`, coherent, with the frequency in a `_DSD`; PCI; the device of events with input 71, and the power button; `FLS0` and `FLS1`, `LNRO0015`; `TPM0`. `\_S5` is 5. The original misspells the name of the frequency; **ours writes `clock-frequency`**. No test looks at it.

## State that is moved

| Section | Version | Holds, in order |
|---|---:|---|
| `loongson_ipi` | 2 | For each processor (`ipi-single`, 2): state, enable, two unused words, eight words of the boxes |
| `loongarch.extioi` | 3 | Bounce 8, kind of node 8, enable 8, level of the inputs 8, outputs 2, processors 64, all of 32 bits; for each processor (`extioi-core`, 1) 8 of pending; features, configuration |
| `loongarch_pch_pic` | 1 | Mask, messages, edge, clear, two automatic, all of 64; 64 bytes of route, 64 of input; last level, asked, in service, polarity, of 64 |
| `ls7a_rtc` | 1 | Distances of the calendar and of the counter, of 64 with sign; three alarms of each; control |
| `acpi_build` | 1 | A byte: whether the tables were given |

## The tests

- Devices: `-cpu la464`. They use memory from 0x100000 to 0x10000000, the ports from 0x18000000 plus the port (from 0x4000 on), configuration at 0x20000000 and memory of PCI at 0x40000000.
- NUMA: two sockets of one core, each put in the node of the other with `-numa cpu`; `query-cpus-fast` has to give `node-id`, `socket-id`, `core-id` and `thread-id`.
- Serial: `-cpu max` and a firmware of 20 bytes that writes in 0x1fe001e0 for ever. This one runs instructions: five of them.
- Functional: `-smp 4 -m 1024 -cpu la464`, with firmware, kernel and initial disk; the four processors have to be there.

An order to write it in: map with memory, bridge and PCI (all the cases of devices); processors with their numbers (NUMA); then the interrupt chips, that only the kernel uses.
