# `powernv`: the machine and its small chips

A POWER8, POWER9 or POWER10 without a hypervisor. What qtest touches (the bridge of registers, I2C) is in [ppc64-first.md](ppc64-first.md); here is the rest but the interrupts of POWER9 and POWER10 and the bridges of PCI, which have a page of their own. Read, not seen running.

Public: the user manuals of POWER8, POWER9 and POWER10 of OpenPOWER, *OCC OpenPOWER firmware interfaces*, the *hiomap* protocol of OpenBMC, and skiboot (Apache-2.0), which is the firmware that starts here and says what each register is for.

Bits are counted from the high one of 64, as IBM does. **R** is the number of a register of the chip; the places of each chip are relative to a base.

## The machines

| | `powernv8` | `powernv9` | `powernv10` (alias `powernv`), `powernv10-rainier` |
|---|---|---|---|
| Processor | `power8_v2.0` | `power9_v2.2` | `power10_v2.0` |
| Threads of a core, at most | 8 | 4 | 4 |
| Root `compatible` | `qemu,powernv8`, `qemu,powernv`, `ibm,powernv` | `qemu,powernv9`, `ibm,powernv` | `qemu,powernv10`, `ibm,powernv` |
| Version of the bridge of PCI | 3 | 4 | 5 |
| Options | `hb-mode` | and `big-core`, `lpar-per-core` | the same |

- Not with KVM. 1 GiB if it is not said, and no less. 2048 processors at most. Disks without a kind are IDE. `pnv-phb` can be added with `-device`. Its bridges are in [powernv-pci.md](powernv-pci.md). The interrupts of POWER9 are in [powernv-xive.md](powernv-xive.md), and those of POWER10 in [powernv-xive2.md](powernv-xive2.md).
- Another processor must be of the same family and have its chip: `power8e_v2.1`, `power8nvl_v1.0` in the first.
- **Chips**: greatest number of processors / (cores × threads); a power of two, 16 at most. Threads a power of two. With `big-core`, twice as many threads for a core, and an even number: inside there are two cores of half of them.
- **Memory**: in equal parts, each a multiple of 1 MiB, one after another; if a part would be less than 1 GiB, 1 GiB for the first chip and the rest in equal parts.
- **Cores of a chip**: the lowest numbers of POWER8E 4, 5, 6, 12, 13, 14; POWER8 1 to 6 and 9 to 14; POWER9 and 10, 0 to 55. The option of the chip `cores-mask` chooses others among them.
- **Number of a processor**, chip C, core N, thread T: POWER8 C×128 + N×8 + T. POWER9 and 10: C×256 + N×4 + T; with `big-core` C×256 + (N/2)×8 + T×2 + (N modulo 2), and its number of thread is the low three bits.
- **Loaded**: the firmware, `skiboot.lid` or `-bios`, at 0 (`hb-mode=on`: at 0x8000000), 16 MiB at most; the kernel, as it is, at 0x20000000; the initrd at 0x28000000, 128 MiB each. The tree at 0x1000000 in each reset.
- **Each thread starts** in 0x10, as a hypervisor, R3 with the address of the tree, and HRMOR with that of the firmware. Its clock, 512 MHz. With `big-core`, bit 51 of its PVR is 0.
- `-dtb` puts another tree, and does not go with `-append`.
- ISA bus on the first chip: serial ports, clock with year 2000 as its base, and, unless `-nodefaults`, a controller of the board `ipmi-bmc-sim` with an `isa-ipmi-bt` in the interrupt 10. With `-nodefaults` one may be given with `-device`; more than one is an error.
- `system_powerdown`: the controller of the board sends the guest an event that is not kept: 0x55 0x55 0xC0, seven of 0, 0x3A 0x04 0x00 0xFF 0xFF 0xFF.
- `nmi`: a system reset in all of them. In SRR1, bits 42 to 45 are 0100 if it wakes the thread up, or bit 44 is put if it did not sleep.
- `powernv10-rainier` has in each chip the two chips of I2C of the other page.

## Places

| | POWER8, chip C | POWER9, + C × 2^42 | POWER10, + C × 2^44 |
|---|---|---|---|
| Registers | 0x3FC0000000000 + C × 32 GiB | 0x603FC00000000, 16 GiB | the same as POWER9 |
| LPC | through the registers | 0x6030000000000, 4 GiB | the same |
| Service interface, 1 MiB | 0x3FFFE80000000 + C × 1 MiB | 0x6030203000000 | the same |
| Interrupts of the processors | 0x3FFFF80000000 + C × 1 MiB, 4 KiB each, by the number of the processor | their page | their page |
| Memory of the power controller, 4 MiB | 0x7FFD800000 + C × 4 MiB | 0x203FFD800000 + C × 4 MiB | 0x300FFD800000 + C × 4 MiB |
| Its sensors, 0x25800 bytes | 0x7FFF800000 + 0x580000 + C × 0x25800 | 0x203FFF800000 + the same | 0x300FFF800000 + the same |

| Registers of the chip | POWER8 | POWER9 | POWER10 |
|---|---|---|---|
| Core N | 0x10000000 + N × 2^24 | (N + 0x20) × 2^24 | (N/4 + 0x20) × 2^24 + 0x20000 + (8 >> (N modulo 4)) × 0x1000 |
| Four cores, from N | | (N + 0x40) × 2^22 | (N/4 + 0x20) × 2^24, and 0xE0000 more |
| LPC | 0xB0020, 4 | | |
| Access from outside | | 0x90000, 0x55 | the same |
| Service interface | 0x2010900, 0x20 | 0x5012900, 0x100 | 0x3011D00, 0x100 |
| Clock of the chips | | 0x40000, 0x31 | the same |
| Power controller | 0x66000, 0x6000 | 0x66000, 0x8000 | the same |
| Places of its memory | 0x2013F00, 0x40 | 0x5012B00 | 0x1010CDA |
| Starting engine | | 0x50008, 1; 0xD0050, 0x16 | the same |
| I2C | | 0xA0000 + 0x1000 each | the same |
| Serial bus | | | 0xC0000 + 0x20 each, 6 |
| Interrupts | | 0x5013000, 0x300 | 0x2010800, 0x400 |
| Unit 1 of the nest | | | 0x3000000, 0x400; 0x3011000, 0x200; 0x3011300, 0x100 |

All in words of 64 bits, big endian; another size fails. When a processor reads or writes one, its HMER says that it is finished, and also that it failed if there is nothing there; that reads 0. These are 0 and ignore what is written, in all: 0x1010C00 to 5, 0x1020013, 0x1020014, 0xF0033, 0xF0034, 0x2020007, 0x2020009, 0x202000F, 0x2013F01, 0x2013F05 (reading), 0x2013028, 0x201302A, 0x2013801, 0x2013802, and 0x2010828, 0x201082A, 0x2010841, 0x2010842 with their pairs at 0x4010828...

## Cores

POWER9, besides the temperatures: 0xF010A, 0xF010D and 0x10AB3 read 0. Four cores: 0x11010 and 0x11410 read 0; others, all ones.

POWER10:

| Register | |
|---|---|
| 0x412 | bit 56 + T if thread T is stopped; bit 62 with `lpar-per-core` |
| 0x413 | 0 |
| 0x449, written | for each T, 8 bits from 8 × T: 3 and 6 start, 4 a system reset and starts, 7 stops |
| 0x454 | bits 8 × T and 8 × T + 1 if T was stopped through 0x449 |
| Four cores, 0xE083C and with a bit for each core in 0xF000 | bit 0: wakes them up |
| 0xE082C, the same | bits 1 and 4 if they were woken up |

SPRC and SPRD: SPRC chooses, in bits 0x3E0, 0, eight words of the core that keep what is written, by its bits 3 to 5; 0x1E0 in POWER9 gives 1 with `big-core`. With `big-core` the words are those of the even core.

## LPC

A bus of 32 bits of address: ports at 0xD0010000, 64 KiB; memory 0xE0000000, 256 MiB; firmware 0xF0000000, 256 MiB of the 4 GiB there are; and its registers. In POWER9 and 10 it is seen as it is, in 1 and 4 bytes.

POWER8 reaches it with four registers: 0, an order: bit 15 reads, 4 to 7 how many bytes, low 32 the address; 1, nothing; 2, the state: bit 52 finished, 6 to 37 what was read, high byte first, all ones if there was nothing; it is 0 after reading it; 3, in its high half, what is to be written. Orders of 1, 2 and 4 bytes; others do nothing.

| 0xC0012000 + | Of 4 bytes |
|---|---|
| 0x24 | Which 256 MiB of the firmware are seen, 0 to 15 |
| 0x28 | Size of the readings, 0x2000000 at the start |
| 0x30 | High bit: the interrupts of the devices are on. 0x800000: those that go down are taken away by themselves (POWER9 and later) |
| 0x34 | Mask |
| 0x38 | State: bit N from the high one, interrupt N; 0x40, nobody answered. Written with ones, they are taken away, but not those that are still up |
| 0x40 | 0 |

| 0xC0010000 + | |
|---|---|
| 8, 0xC | Where each interrupt goes, 2 bits: in 0xC, bits 4 + 2×N and the next (of 32, from the high one), N 0 to 13; in 8, 14 and 15 from bit 8 |
| 0x50 | State, that is kept: 0x800 LPC. Ones take away |
| 0x54, 0x58 | Mask, polarity (kept, without effect) |
| 0x5C | What there is now |

- An interrupt of a device puts its bit in the state. If it is in the mask, and the high bit of 0x30 is on: in POWER9 and later it goes up in one of the four lines of the service interface, as 8 and 0xC say; in the others, together with the errors, to 0x5C and, by its mask, to 0x50, and that is the line LPC. The errors go that way in all.
- `power8` and `power8e`: a chip of the board puts all together in the line EXT; the state does not keep them. `power8nvl`: as above, in LPC-I2C.

**Access from outside**, from 0x90000: 0x41 the order: bit 0 reads, 5 to 11 how many bytes (1, 2, 4, 8), low 32 the address in the LPC; 0x42 the data, in the place of the 8 bytes that its address says; 0x43 bit 0, always finished. An order that reads does it when it is written; one that writes, when the data are written. 0x12, 0x13, 0x18 and 0x40 read 0.

## The flash, and hiomap

`-drive if=mtd`, or `pnv-pnor.bin` if there are defaults; without either, 128 MiB of 0xFF. It is at 0 in the firmware of the LPC of the first chip, big endian, 1 to 4 bytes. What is written goes to the file, if it can be written, in sectors of 512. For what follows its size must be a multiple of 4 KiB, and 256 MiB at most.

The guest asks the controller of the board with IPMI, function 0x3A, order 0x5A. Data: which, a number, and arguments of 16 bits, low byte first, in blocks of 4 KiB. The answer has the first two, and:

| | In | Out |
|---|---|---|
| 2 | | 2 (version), 12, 0, 0 |
| 3 | | size of the flash, 1 |
| 4, 6 | | where it is, its size, 0. After 4 it is read only; after 6 it can be written |
| 5 | | the flash is not seen |
| 10 | first, how many | those blocks, that are inside the flash, filled with ones; if not, error 0xFF |
| 1, 7, 8, 9, 11, 12, others | | |

## The service interface

**POWER8**, registers from its base; in memory, register N is at (N - 0xA) × 8.

| N | |
|---|---|
| 0, 1, 2 | Errors: read and write, and, or |
| 6, 7, 0xF, 0x14 | Kept |
| 0xA | Where it is in memory, multiple of 1 MiB; bit 63 on. Only from the registers |
| 0xB | That of the service processor, multiple of 4 GiB |
| 0xE, 0x12, 0x13 | Control: write, put, take away |
| 0x15 | State, only read: 0x1000000000 power controller, 0x800000000 FSI, 0x400000000 LPC-I2C, 0x200000000 error, 0x100000000 EXT |
| 0x10, 0x16 to 0x1A | For the service processor and those five: processor × 4 in bits 8 to 23, priority 24 to 31 (0xFF at the start, none), source 32 to 34 (0 to 5), bit 39 waiting, only read |
| 0x1B | Number of the first interrupt, bits 0 to 18 |

Others read all ones. The service processor's own state is 0x400000000000 of 0xE. Six interrupts by level, those of XICS.

**POWER9 and 10**, places in memory; in the registers, place/8 + 0xA, and 0xA the same as above:

| | |
|---|---|
| 0x20 | Bit 12: writing can finish an interrupt. Reads what was there at the start |
| 0x58 | Bit 0: by another way, and no line does anything. Bit 1: the sources start again |
| 0x60 | Pages of the sources, bit 63 on; bit 1, of 64 KiB instead of 4. To move them they have to be off first |
| 0x68 | Where to tell, bit 63 on |
| 0x70 | High half: number of the first |

Fourteen sources of XIVE by level, that begin off: 0 service, 1 power controller, 2 FSI, 3 LPC, 4 and 5 errors, 6 TPM, 7 to 10 the lines of the LPC, 11 I2C, 12 DIO, 13 starting engine. To tell: a word of 64 bits, big endian, in the address of 0x68, with first or source, and bit 1 if it was already looked at. `info pic`: `PSIHB Source %08x .. %08x`, and each.

## Clock of the chips

From 0x40000, POWER9 and 10. State: error at the start.

| Register | |
|---|---|
| 7 | High half kept; bit 1 only in the first chip, bit 2 always |
| 8 | Bits 6 to 10, 12, 21, 26; 20 if it runs; 23 the first chip, 24 the second, 25 the others |
| 0x15 | To the other chips: those not set, run |
| 0x16 | To the other chips: not set |
| 0x17 | Bit 0: gives the hour to the core of 0x27, if it runs and the core waits for it |
| 0x18 | Bit 0: not set |
| 0x21 | If not set: runs, or with bit 63 stops |
| 0x22 | If stopped, runs |
| 0x24 | Bit 4 if it runs |
| 0x27 | Which core: bit 35 on, in the high half the address of its register 0x4A3; if not, only POWER9, its number in bits 27 to 31 |
| 0x30 | Errors, that ones take away |

## Power controller

A register with interrupts: POWER8 at 0x4020, and at 0x4021, 0x4022 more; POWER9 and 10 at 0x6080, at 0x6081 any value puts it to 0, at 0x6082 or. Bits 0 to 18 are kept; bit 0 is its line.

Its registers of places: 0 where its memory is, 4 0x300000; 2 (POWER8: 3) the common area, that is the place of its sensors less 0x580000 of the first chip, and 6 (POWER8: 7) 0x700000.

**Sensors**: each place gives a value whatever the size: 0, 1, 2, 4, 8, 0xC, 0x10, 0x14 and 0x23, 1; 0xD, 0x30; 0x22, 0x40; 3, 0x80; 5, 0x1000; 0x1E and 0x20, 0x8E00; others 0.

**In its memory**, at 0x1F8000 in POWER8 and 0xE2000 in the others, the table that *OCC OpenPOWER firmware interfaces* describes, of version 2, 0x90 and 0xA0, written when the machine is made. All valid; the first chip is the master:

| | States: number, kHz | Least, nominal, turbo, ultra |
|---|---|---|
| 2 | 0 4000000, -1 3000000, -2 2000000 | -2, -1, -1, 0 |
| 0x90 | 0 4000000, 1 3000000, 2 2000000 | 2, 1, 1, 0 |
| 0xA0 | 0 4200000, 1 4000000, 2 3800000, 3 3000000, 4 2000000 | least 4, fixed 3, base 2, ultra 0, greatest 1; minor 1 |

For any number of cores of the chip, state 1.

At 0xB80 from there, what changes: state 3, version 0 and 1 (POWER8: 0), in 0xA0 bit of frequency 1; limits of power in watts: least 10, greatest 100, now 100, soft 20. Then, 128 bytes after its beginning, the order, 4096 bytes, and the answer. Every 100 ms of the machine it is looked at: with 0x80 in the order, first the answer says 2, in progress; the next time, it answers: number, order, result, length, data, 1, ready; the order is 0, and bits 0 and 3 of its register are put. Order 0xD1, two bytes: the limit, between 10 and 100, with kind 2; 0 takes it away, 100 with kind 0; answers the limit; 0x12 if they are not two bytes. Another: 0x11. If the answer was not as it should: 0x15.

## Starting engine

From 0xD0050: 0 to 7 kept; 0x10, 0x11, 0x12 its bell: write, and, or; 0x13, 0x14, 0x15 that of the processor, of which bits 0 to 4 and 14 stay; its line is up while there is any.

Bit 0 in its bell: it takes the order of 0 to 3 at once, and the bell is 0. In 0: the order in the low 16 bits, a number, and flags from bit 16 to 31. Flag 0x200: bit 1 in the bell of the processor. Order 0xD401: flag 1, a timer of as many microseconds as register 1 says, then bit 14; flag 2, stops it. The others do nothing. 0x50008 reads 0.

## Unit 1 of the nest, POWER10

From 0x3000000, and the same for the units of PCI: 0 to 5, 8, 9 are kept; + 0x10 puts bits and + 0x20 takes them away, and both read all ones; 0x100, 0x101, 0x3FE, 0x3FF are kept. 0x3011000 + 0xE and 0x3011300 + 0x8A are kept; others all ones.

## The tree

- Root: `model` `IBM PowerNV (emulated by qemu)`, 2 and 2 cells, `vm,uuid`, `system-id` if it was given. An empty node `qemu`. `chosen`: `bootargs`, `linux,initrd-start`, `linux,initrd-end` of 32 bits. `ibm,opal/power-mgt` `ibm,enabled-stop-levels` 0xC0000000, not in POWER8.
- `memory@PLACE` for each chip, with `ibm,chip-id`.
- `cpus`: a node for each core, with `big-core` for each two, `@` its number: as in [pseries-machine.md](pseries-machine.md) `device_type`, `status`, `reg`, `cpu-version`, the caches, both frequencies, `64-bit`, `ibm,slb-size`, `ibm,processor-segment-sizes`, `ibm,vmx`, `ibm,dfp`, `ibm,segment-page-sizes`; `ibm,purr` empty; `ibm,pir`, `ibm,chip-id`; `ibm,ppc-interrupt-server#s` the threads; `ibm,pa-features` those of 2.07, 3.0 and 3.1 there, with byte 1 0x3F and byte 22 0x80 but in 3.1.
- POWER8: `interrupt-controller@PLACE` for each core: `compatible` `IBM,power8-icp`, `IBM,ppc-xicp`; `reg` 4 KiB for each thread; `device_type` `PowerPC-External-Interrupt-Presentation`; `ibm,interrupt-server-ranges`; 1 cell of interrupt.
- `xscom@PLACE` for each chip: `ibm,chip-id`, `ibm,primary-topology-index`, 1 and 1 cells, `reg`, `compatible` `ibm,powerN-xscom`, `ibm,xscom`, `scom-controller`, `primary` in the first. Inside, with `reg` register and how many: `psihb@` (`ibm,powerN-psihb-x`, `ibm,psihb-x`; 2 and 1 cells); `chiptod@40000` (`ibm,power-chiptod`, `ibm,powerN-chiptod`; `primary` or `secondary`); in POWER8 `isa@b0020` (`ibm,power8-lpc`, `ibm,lpc`; 2 and 1 cells); I2C, the serial bus and PCI, theirs.
- POWER9 and 10: `lpcm-opb@PLACE`: `ibm,power9-lpcm-opb`, `simple-bus`; 1 and 1 cells; `reg`, `ibm,chip-id`; `ranges`: 0 to the place, 2 GiB, and 0x80000000 to the place + 2 GiB, 2 GiB. Inside, `opb-master@c0010000` (0x60, `ibm,power9-lpcm-opb-master`), `opb-arbitrer@c0011000` (8, `ibm,power9-lpcm-opb-arbiter`), `lpc-controller@c0012000` (0x100, `ibm,power9-lpc-controller`), and `lpc@0` (`ibm,power9-lpc`, `ibm,lpc`; 2 and 1 cells; `ranges`: 0 memory, 1 ports, 3 firmware).
- In the LPC of the first chip, `primary`, a `phandle`, and the devices, `reg` 1, port, how many: `rtc@i70` (`pnpPNP,b00`); `serial@i3f8`... (`ns16550`, `pnpPNP,501`; `device_type` `serial`, `clock-frequency` 1843200, `current-speed` 115200, interrupt); the BT (`bt`, `ipmi-bt`, `status` `reserved`, interrupt).
- With `ipmi-bmc-sim`, `bmc` (`name` `bmc`; 1 and 0 cells) and in it `sensors`, with a `sensor@N` for each one: `name` `sensor`, `compatible` `ibm,ipmi-sensor`, `reg` N, `ipmi-sensor-reading-type`, `ipmi-entity-id`, `ipmi-entity-instance`, `ipmi-sensor-type`.
