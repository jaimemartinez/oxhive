# The machines `boston`, `fuloong2e` and `loongson3-virt` of MIPS

Public documents: "MIPS Coherence Manager", "MIPS64 I6400 Multiprocessing System Software User's Guide"; Xilinx PG055, "AXI Memory Mapped to PCI Express", chapter 2; the U-Boot description of the FIT format; "Unified Hosting Interface" (MD01069); Algorithmics, "Bonito64 - Companion Chip"; ST and ICT, "Loongson 2E", "Loongson 3A1000 / 3A4000" (volume of registers), "Goldfish RTC". For what there is in the board: VIA VT82C686B, `ati-vga`, `rtl8139` and GPEX in their own pages. The program that starts a kernel, the coherent system (GIC, CPC and GCR) and what an argument is are in [malta.md](malta.md).

All three are little-endian, only in `mips64el`. Their disks are of IDE.

| | `boston` | `fuloong2e` | `loongson3-virt` |
|---|---|---|---|
| Text | "MIPS Boston" | "Fuloong 2e mini pc" | "Loongson-3 Virtualization Platform" |
| Processor | `I6400` | `Loongson-2E` | `Loongson-3A1000`; with KVM, `Loongson-3A4000` |
| At most | 16 | 1 | 16 |
| Clock | 1 GHz | 533,080,000 Hz | 800 MHz; with KVM, double of that of its counter |
| Memory | 1 GiB, or 2 | 256 MiB, no other | 1600 MiB; at least 512 |
| Name of its memory | `boston.ddr` | `fuloong2e.ram` | `loongson3.highram` |
| Network | none | `rtl8139` | `virtio-net-pci` |

## `boston`

Refusals: "Memory size must be 1GB or 2GB"; "Boston requires CPUs which support CPS"; "Please provide either a -kernel or -bios argument" (not under `qtest`); "unable to load firmware image 'F'"; "unable to load kernel image".

| At | What |
|---:|---|
| 0 | The first 256 MiB of the memory, again |
| 0x10000000, 0x12000000, 0x14000000 | Configuration of the PCIe buses 0, 1 and 2, 32 MiB each |
| 0x40000000 (1 GiB), 0x20000000 (512 MiB), 0x16000000 (1 MiB) | Memory of those buses, the same address in each |
| 0x16100000, 0x16120000, 0x16200000 | Where the starting program puts the coherence manager, the GIC and the CPC |
| 0x17ffd000 | Registers of the board |
| 0x17ffe000 | A 16550, registers each 4 bytes, clock of 10 MHz |
| 0x17fff000 | Eight letters of the display |
| 0x18000000 | Flash memory, 128 MiB, only to read |
| 0x80000000 | The memory |

Inputs of the GIC: 0, 1 and 2, the buses 2, 1 and 0; 3, the serial port.

- Registers of the board, only by 4 bytes: 0x10, a write with bit 4 resets the machine; 0x14 reads 5; 0x30 reads 0x01010001 and the clock of the GIC in MHz in bits 15-8; 0x34 reads 0x0e; 0x38 reads 0xfff0 and the memory in GiB. The rest read 0 and lose what is written.
- The display goes to a character device of its own, `lcd`, that begins as a text screen of 320×240. When it opens, 8 spaces; at each write, a return and the 8 letters.
- In bus 2, behind its root, device 0: `ich9-ahci`, with the disks of `-drive if=ide`.

Start. `-bios`: the file at 0x1fc00000, 4 MiB at most. `-kernel`: an ELF of MIPS, or a FIT. In both, a small program at 0x1fc00000 that puts the three devices of the coherent system in their places, turned on, and jumps with the arguments −2, the address of the tree, 0 and 0.

- With an ELF, the tree is that of `-dtb`, or its own, in the first multiple of 64 KiB after the kernel.
- In the tree there are always put: `/chosen` with `rng-seed` (32 bytes by chance, new at each reset) and `bootargs` (a space if there is none), and `reg` of `/memory@0` with the two pieces: 0 and the first 256 MiB, and 0x90000000 and the rest.
- Its own tree: `model` and `compatible` `img,boston`; a processor each in `/cpus/cpu@N`, `img,mips`, `status` `okay`, clock 2; and in `/soc` (`simple-bus`, one cell each):

| Node | `compatible` | What else |
|---|---|---|
| `pci@10000000`, `pci@12000000`, `pci@14000000` | `xlnx,axi-pcie-host-1.00.a` | `ranges` of its memory, `bus-range` 0 to 0xff, input 2, 1 and 0; inside, `interrupt-controller`, with the lines A to D as 1 to 4 |
| `interrupt-controller@16120000` | `mti,gic` | three cells; inside, `timer`, `mti,gic-timer`, local interrupt 1, clock 2 |
| `cdmm@16140000` | `mti,mips-cdmm` | 0x8000 |
| `cpc@16200000` | `mti,mips-cpc` | 0x8000 |
| `system-controller@17ffd000` | `img,boston-platform-regs`, `syscon` | inside, `clock`, `img,boston-clock`, one cell: 1 system, 2 processor |
| `reboot` | `syscon-reboot` | that controller, `offset` 0x10, `mask` 0x10 |
| `uart@17ffe000` | `ns16550a` | `reg-shift` 2, input 3, clock 1; `/chosen` `stdout-path` is this at 115200 |
| `lcd@17fff000` | `img,boston-lcd` | 8 bytes |

### The PCIe bridge (`xilinx-pcie-host`)

Options: `bus_nr`, `cfg_base`, `cfg_size` (32 MiB), `mmio_base`, `mmio_size` (1 MiB), `link_up` (on). Its bus is `pcieN` and has four lines, turned by the number of the device. On it, only the root: device 0, `10ee:7021`, class 0x0600, a bridge with capability of PCI Express version 1 at 0x80, whose memory window is from the start that of the options. It has no ports.

In the configuration of the root, by 4 bytes:

| At | What |
|---:|---|
| 0x138 | Causes: 16 a line, 17 a message. Writing 1 clears; bit 16 comes back while the queue has something |
| 0x13c | Mask of them; the interrupt goes out while a cause and its mask are on |
| 0x144 | Bit 11: there is a link |
| 0x148 | Bit 0 opens the memory of the bus (closed at the start); bit 18 the queue is not empty; bit 19 it was full and something was lost, which writing 1 clears |
| 0x158, 0x15c | The first of the queue: bit 31 there is one, bit 29 the line goes on (off: goes off), bits 28-27 which line; the second word 0. A write to either takes it out |

The queue holds 16 changes of a line, of which 15 can wait.

### The FIT format

A tree with `/images` and `/configurations`. The configuration is the first whose tree is compatible with `img,boston`; if none, that of `default`. Of the kernel, `load` and `entry`, of 4 or 8 bytes; of the tree, `load`, or, if it has none, 10 MiB after the first multiple of 64 KiB over the kernel. The addresses are of the part of memory with a fixed translation. `compression`: none, `none`, or `gzip`, 64 MiB at most.

Texts: "can't find node /configurations"; "can't find configuration"; "no kernel specified by FIT configuration"; "unable to load kernel image from FIT: ", "unable to load FDT image from FIT: " and then "can't find node P", "can't get P/data", "unable to decompress N image", "unknown compression 'C'"; "unable to read kernel load address from FIT: ", "unable to read kernel entry address from FIT: ", "unable to read FDT load address from FIT: " and then "can't find N address", "invalid N address length L".

## `fuloong2e`

Refusals: "Invalid RAM size, should be 256MB"; "Could not load MIPS bios 'F'" (only if it was asked for by its name); "could not load kernel 'F': why"; "memory too small for initial ram disk 'F'"; "could not load initial ram disk 'F'".

| At | What |
|---:|---|
| 0 | Memory, 256 MiB |
| 0x10000000, 0x14000000, 0x18000000 | Memory of PCI from 0, 64 MiB each |
| 0x1fc00000 | Firmware, 512 KiB: `pmon_2e.bin`, or that of `-bios` |
| 0x1fd00000 | Ports of PCI, 64 KiB |
| 0x1fe00000 | Configuration of the bridge itself, only by 4 bytes |
| 0x1fe00100 | Registers of the bridge |
| 0x1fe00200, 0x1fe00300 | Four registers of each of its two copiers, that only keep what is written |
| 0x1fe80000 | Configuration of the other devices, 512 KiB |
| 0x1ff00000 | Ports of PCI, 256 KiB |
| 0x20000000 | Memory of PCI from 0, 1.5 GiB |

What is left of 0x1c000000 to 0x1fbfffff, of 0x1fd00000 to 0x1fe3ffff and of 0x1ff00000 to 0x1fffffff, and 2 GiB from 0x80000000: reads 0 and loses what is written, without an error. The rest is an error of the bus.

- PCI: device 0 the bridge; 5 the VT82C686B with its functions (its interrupt to input 5 of the processor); 6 `ati-vga` with 16 MiB and device number 0x5159, unless no screen is wanted; 7 the network card. In the bus of the south bridge's I2C, at 0x50, the data of the memory module (DDR, 256 MiB).
- The machine has `rtc-time`, that of its clock, and the option `audiodev`.
- `-kernel`: an ELF; the processor begins at a small program at 0x1fc00000 that goes on at 0x1fc00040 and jumps with the stack at 0x80001fc0 and the arguments 2, 0x80002000, 0x80002008 and the size of the memory. At 0x2000, 16 pointers of 32 bits and then 16 texts of 256 bytes: the name of the kernel, the command line (before it, `rd_start=0x` with the address of 64 bits and `rd_size=` in decimal, with an initial disk, which goes on the first 64 KiB after the kernel), `busclock=33000000`, `cpuclock=` in Hz, `memsize=` in MiB, and a null. Then the exception vectors are the normal ones and not those of the start.

### The bridge Bonito

`df53:00d5`, revision 1, class 0x0600, line A, least grant 0x3c, command 0. Its registers are of 4 bytes and keep what is written, with these exceptions:

| At, from 0x100 | At a reset | |
|---:|---:|---|
| 0x00 | 0xc40 | |
| 0x04 | 0x1384 | Bit 2, when it goes from 0 to 1, resets the machine |
| 0x08, 0x0c, 0x10 | 0x2bff8010, 0x255e0091, 0x6140 | |
| 0x18 | 0 | Choice of the configuration (below) |
| 0x1c, 0x20 | 0x1ff, 0x1ff | |
| 0x24, 0x2c | 0 | Which interrupts are by edge, and which by the high level |
| 0x30, 0x34 | 0 | Put and take away the ones written in 0x38 |
| 0x38, 0x3c | 0 | Which are on, and which are asked for; only to read |
| 0x68, 0x6c | 8, 0x10000000 | |

- Configuration of the others: with bit 16 of 0x18 off (it is always so with one bus), bits 31-16 are the low half of 0x18 and bits 15-0 those of the address from 0x1fe80000; the device is the lowest bit on from 11, the function bits 10-8, the register bits 7-0. With bit 16 on, or with no device chosen, reads are all ones and writes are lost. Each access clears in the state of the bridge the two bits of an access that nobody answered.
- Interrupts: device 5, its line A to D as 0 to 3; 6 as 4; 7 as 5; 8 to 12, the line plus the device less 2. The output goes to input 2 of the processor. A line that is on and whose bit of 0x38 is on shows in 0x3c and holds the output; one by edge, till it is taken away from 0x38. To be seen with a kernel: whether it leaves a bit of 0x2c off for a line of PCI, and expects it to ask all the same.

## `loongson3-virt`

Refusals: "Loongson-3/TCG needs a Loongson-3 series cpu"; "Loongson-3/KVM needs cpu type Loongson-3A4000"; "Loongson-3 machine needs at least 512MB memory"; those of the kernel as above; "Could not load MIPS bios 'F'".

| At | What |
|---:|---|
| 0 | The first 256 MiB of the memory, again |
| 0x10080000 | Power: a byte at + 0x10, 0 reset, 1 sleep, 0xff off |
| 0x10080100 | `fw_cfg`, only without a kernel: choice at + 8, data at 0, by 8 bytes |
| 0x10081000 | `goldfish_rtc` |
| 0x18000000 | Ports of PCI, 512 KiB |
| 0x1a000000 | Configuration of PCI (GPEX), 32 MiB: buses 0 to 31 |
| 0x1fc00000 | Firmware, 2 MiB: `bios_loongson3.bin`, or that of `-bios` |
| 0x1fe001e0 | A 16550, 115200 bauds of base |
| 0x3ff01000 | Messages between processors, 0x100 each of the four of a node |
| 0x3ff01400 | Interrupt controller |
| 0x40000000 | Memory of PCI, 1 GiB |
| 0x80000000 | The whole memory |

From 0x10000000 to 0x1fffffff and from 0x30000000 to 0x3fffffff, where nobody is: reads 0 and loses what is written.

- Processors go in nodes of four; those of node N have their messages at N × 2^44 + 0x3ff01000. The messages, with their registers 0 to 0x3f, are those of [loongarch-virt.md](loongarch-virt.md), and go to input 6 of the processor; also from 0x1000 of its own space of registers, for a model that has it. With KVM the kernel does them.
- PCI: the screen; `pci-ohci` with `usb-kbd` and `usb-tablet`, except with `-nodefaults`; the network cards. The lines A to D are inputs 2 to 5 of the controller; 0 is the serial port, 1 the clock.
- `fw_cfg`: number of processors, now and at most, memory, version of the machine 1, frequency (8 bytes), first letter of the boot order, and `etc/system-states`, six bytes: 128, 0, 0, 129, 128, 128.

### The interrupt controller (`loongson.liointc`)

32 inputs by level; 16 outputs: four processors by four of their inputs, 2 to 5. Only of node 0.

| At | Size | What |
|---:|---:|---|
| 0x00-0x1f | 1 | Of each input: bits 3-0 to which processors, bits 7-4 to which of their inputs |
| 0x20 | 4 | Those that are asked for and on, only to read |
| 0x24 | 4 | Those that are on, only to read |
| 0x28, 0x2c | 4 | Turn on, turn off |
| 0x40 + 8 × N | 4 | Those of processor N, only to read |

An output is on when some input that is asked for and on goes to that processor and to that input of it. Any other access: 0, and nothing.

### Start of a kernel

An ELF, and the initial disk from 0x04000000 or, if the kernel gets there, from the first 64 KiB after it. Processor 0 begins at the kernel with the arguments 2, the address of the command line and the address of the parameters, and with the exception vectors that are the normal ones. The command line is at 0x0ff00000: three pointers of 32 bits (`g`, the command line with its initial disk as in `fuloong2e`, and 0), then their texts. The room is 1 MiB, and the line may fill it.

At 0x1fc00000 there is a program that the kernel uses; its three entries are given in the parameters:

- The start: puts 64-bit addresses and the exception vectors of the start on, clears the cause, and waits till the box at + 0x20 of its own processor (0x90000000_3ff01000, + 0x100 for each of its node, + 2^44 for each node) has an address; then it loads the stack from + 0x28, the global pointer from + 0x30 and the second argument from + 0x38, and jumps.
- 0x1fc00080 writes 0 in the power byte and stays there; 0x1fc000a8 writes 0xff and stays; 0x1fc000d0 writes 1 and comes back.

The parameters are at 0x1fc01000, 64 KiB, little-endian, 0 what is not here:

| At | Size | What |
|---:|---:|---|
| 0x18 | 2 | 1 |
| 0x28 | 8 × 7 | From 0x28, where there are: memory 0x118, processor 0x98, system 0xb58, interrupts 0x2ed8, interface 0x2f58, special 0x5c58, board 0x2fd8 |
| 0x70, 0x78 | 8 | Reset, 0xffffffff_bfc00080, twice |
| 0x88, 0x90 | 8 | Off, 0xffffffff_bfc000a8; sleep, 0xffffffff_bfc000d0 |
| 0xc2 | 4 | Identifier of the processor |
| 0xc6 | 4 | 0x300 |
| 0xca | 4 | Number of nodes |
| 0xd2 | 4 | Frequency in Hz, at most all ones |
| 0xd6 | 4 | Number of processors |
| 0x142, 0x146 | 4 | 2 pieces of memory; 300,000,000 |
| 0x14a | 20 | First: node 0, kind 1, address 0 (8 bytes), 240 MiB |
| 0x15e | 20 | Second: node 0, kind 2, address 0x90000000, the memory in MiB less 256 |
| 0xb86, 0xb8a | 4 | 1; 1 serial port |
| 0xb8e | 20 | Its kind 2, clock 25,000,000, interrupt 2, address 0x1fe001e0 (8 bytes) |
| 0x2f28, 0x2f30, 0x2f38 | 8 | Memory of PCI, first and last, and its ports |
| 0x2f50 | 2 | 64, bits of the addresses of the cards |
| 0x2f80, 0x2f85 | 2, 64 | 1; `UEFI_Version_v1.0` |
| 0x3000 | 64 | `Loongson-3A-VIRT-1w-V1.00-demo` |
| 0x5c82 | 64 | `2018-05-01` |

## State

`Bonito` 1 (its configuration of PCI) and `loongson_ipi` 2. Also sent, each in a section of its own: the registers of the bridge and of its copiers, those of the interrupt controller, the queue and masks of the PCIe bridge, and the letters of the display.

## Not looked at yet

The three need a kernel or a firmware, so there are no recorded answers to compare with; all this is from reading. Images to try: a kernel of Debian `loongson-3` for the last two, `buildroot` for `boston`.
