# The machines `pegasos2` and `amigaone`

Behaviour only, in our own words. Public documents: Marvell "MV64360/1/2 System Controller for PowerPC Processors", VIA "VT8231 South Bridge" and "VT82C686B" data sheets, Freescale "MPC7450 RISC Microprocessor Family Reference Manual", IEEE 1275 (Open Firmware) and its binding for PowerPC, "PowerPC Microprocessor Common Hardware Reference Platform" (RTAS), U-Boot's documents on how it hands over to a system. May be taken over, by its header: the memory of a module's description on the I2C bus.

| | `pegasos2` | `amigaone` |
|---|---|---|
| Text | "Genesi/bPlan Pegasos II" | "Eyetech AmigaOne/Mai Logic Teron" |
| Processor by default | `7457_v1.2` | `7457_v1.2` |
| Bus, and time base | 133,333,333 Hz, a quarter of it | 100 MHz, a quarter of it |
| Memory, by default 512 MiB | `pegasos2.ram` | `ram` |
| Bridge | Marvell MV64361, two PCI buses | Mai Logic Articia S, one bus |
| South bridge | VT8231 at slot 12 of the second bus | VT82C686B at slot 7 |
| Drives by default | IDE | IDE |
| Screen by default | `std` | `std` |

One processor, which must be one with the bus of the 6xx: "Incompatible CPU, only 6xx bus supported". No more than 2 GiB: "RAM size more than 2 GiB is not supported". The memory has to be a power of two, as the description of its module cannot say another; any other size is refused with an error of ours.

In both: the property `rtc-time` of the machine is the date of the clock of the south bridge; the IDE drives go to the IDE function of the south bridge; the graphics card is an ordinary PCI one.

Other refusals: "Could not find firmware 'F'", "Could not load firmware 'F'", "Could not load kernel 'F'", "Could not load initrd 'F'".

# `pegasos2`

## Map after a start without `-bios`

| Address | What |
|---|---|
| 0 | memory |
| 0x80000000, 1 GiB | memory of PCI bus 1, at the same address of the bus |
| 0xc0000000, 512 MiB | memory of PCI bus 0, at the same address of the bus |
| 0xf1000000, 64 KiB | registers of the bridge |
| 0xf8000000, 16 MiB, 64 KiB used | ports of bus 0 |
| 0xf9000000, 16 MiB | the first 16 MiB of the memory of bus 0 |
| 0xfd000000, 16 MiB | the first 16 MiB of the memory of bus 1 |
| 0xfe000000, 16 MiB, 64 KiB used | ports of bus 1 |
| 0xff800000, 8 MiB | memory of bus 1, at the same address of the bus; it covers the firmware |
| 0xfff00000, 512 KiB | firmware, while the window above is closed |

The description of the memory module (DDR) is at 0x57 of the I2C bus of the south bridge.

## Interrupts

The lines A to D of both buses are joined, letter by letter; pin P of slot S is line (S + P) mod 4. Each joined line goes to two places: the general inputs 12 to 15 of the bridge, and the four PCI lines of the south bridge. The output of the south bridge goes to the general input 31, and the output of the bridge to the processor.

## The bridge

The registers are little-endian, of 1 to 4 bytes, 64 KiB in all. Those that are not here read 0, keep nothing and are told to the log.

Each bus has at slot 0 a bridge, maker 0x11ab, device 0x6460; its cards may be from slot 0 on.

### Windows

A window is a base in units of 64 KiB (its low 20 bits; the high ones say how bytes are swapped), a size, in units of 64 KiB less one (16 bits), and the address in PCI where it begins.

| Window | Bus | Bit | Base | Size | Address in PCI, low and high |
|---|---|---|---|---|---|
| Ports | 0 | 9 | 0x048 | 0x050 | 0x0f0 |
| Memory 0 | 0 | 10 | 0x058 | 0x060 | 0x0f8, 0x320 |
| Memory 1 | 0 | 11 | 0x080 | 0x088 | 0x100, 0x328 |
| Memory 2 | 0 | 12 | 0x258 | 0x260 | 0x2f8, 0x330 |
| Memory 3 | 0 | 13 | 0x280 | 0x288 | 0x300, 0x338 |
| Ports | 1 | 14 | 0x090 | 0x098 | 0x108 |
| Memory 0 | 1 | 15 | 0x0a0 | 0x0a8 | 0x110, 0x340 |
| Memory 1 | 1 | 16 | 0x0b0 | 0x0b8 | 0x118, 0x348 |
| Memory 2 | 1 | 17 | 0x2a0 | 0x2a8 | 0x310, 0x350 |
| Memory 3 | 1 | 18 | 0x2b0 | 0x2b8 | 0x318, 0x358 |
| Registers | | 20 | 0x068 | | |

- The base of ports is kept with the mask 0x30fffff, that of memory with 0x70fffff, that of the registers with 0xfffff.
- The low half of the address in PCI is written and read in units of 64 KiB, 16 bits; the high half is bits 32 and above, and writing it leaves the low half as it is.
- Writing a base puts the same number in the low half of the address in PCI, unless bit 27 of register 0x000 is 1.
- 0x278 says which windows are closed: a bit at 1 closes. 21 bits are kept. A window takes its numbers when its bit goes from 1 to 0; changing them while it is open is seen the next time it opens. Bits 0 to 3 (memory), 4 to 7 (devices), 8 (firmware) and 19 (memory inside the chip) are kept and move nothing: the memory and the firmware are always there. A window that opens covers what was at its place.
- Two bits of the base say how bytes are swapped. Only the value 1 (none) is made; others are told to the log.
- Register 0x000 is kept with the mask 0xe4e3bff and bit 23 always at 1.

At reset: register 0x000 is 0x28000ff, the windows are these, and 0x278 is 0x000fbfff, so only ports of bus 1 and the registers are open.

| Window | Base | Size | In PCI |
|---|---|---|---|
| Ports, memory 0 to 3 of bus 0 | 0xf800, 0xc000, 0xf900, 0xf400, 0xf600 | 0xff, 0x1fff, 0xff, 0x1ff, 0x1ff | 0; the base; 0; the base; the base |
| Ports, memory 0 to 3 of bus 1 | 0xfe00, 0x8000, 0xfd00, 0x2600, 0xff80 | 0xff, 0x3fff, 0xff, 0x1ff, 0x7f | the same |
| Registers | 0xf100 | | |

All the bases have 0x1000000 added: bytes not swapped.

### Configuration of PCI

Bus 0: address at 0xcf8 and datum at 0xcfc. Bus 1: 0xc78 and 0xc7c. As in every PC, little-endian, with bit 31 to allow it.

Reading 0xcb4 asks the south bridge's interrupt controllers which one it is, and takes it; it does so only while the general input 31 is up and works by level. If not, 0.

### Interrupts of the bridge

There is a cause of 64 bits, 0x004 the low half and 0x00c the high one, and a mask for the processor, 0x014 and 0x01c. Its output is up while any bit is at 1 in both, and it is looked at again at each change of either. The cause is only read.

Register 0x024 gives one half of the cause: the low one if something there is allowed by the mask or nothing is; otherwise the high one with bit 30 at 1. Bit 31 is at 1 with the low half when the high one has something allowed too.

Bits 56 to 59 are the general inputs in groups of eight, 0 to 7, 8 to 15, 16 to 23 and 24 to 31. The other causes are never up.

General inputs, 32:

| Register | What |
|---|---|
| 0xf100 | which are outputs |
| 0xf104 | the value; a write changes only the outputs |
| 0xf118, 0xf11c | write: outputs to 1, outputs to 0. Read 0 |
| 0xf110 | which inputs are turned over |
| 0xf108 | cause |
| 0xf10c, 0xf114 | the mask, one and the same |
| 0xf300 | bit 10: work by level. Reads 0x11ff0000 and that bit |

- An input that goes up (after being turned over, if it is) puts its value and its cause at 1. If the mask allows it, the bit of its group goes up.
- By level: the bit of a group goes down when none of its inputs is up.
- By edge: the bit of a group goes down when the guest writes the cause and none of the group is left in it.
- A write to the cause replaces it.

0x2000 reads 0x98 and 0x2004 reads 0x08000000 (network cards inside the chip, not made: enough for a guest to go on).

## Start with a firmware of the board (`-bios`)

The file is a big-endian ELF, or goes as it is to 0xfff00000, up to 512 KiB. The processor starts as it does by itself, with HID1 at 7 shifted by 28. The kernel, if given, is loaded, and the machine warns: "Option -kernel may be ineffective with -bios." and, for its text, "Option -append may be ineffective with -bios.".

## Start without it

The machine does what the firmware of the board would do and gives a small Open Firmware: a program of a few instructions in the guest, `vof.bin`, that hands each order to the machine. (That firmware is used by `pseries` too and has its own page to come. The program has to be ours.) Without a kernel: "Using Virtual OpenFirmware but no -kernel option.", not said under the tests.

The kernel is a big-endian ELF. The initial disk goes 64 KiB after its end, a multiple of 4, and never below 0x600000. The processor begins at 0x100 with R1 = 0xffe0. The pile is claimed from 0x8000, 32 KiB.

At each reset, before the guest runs, these are written, in this order.

Bridge, words: 0x000 = 0x28020ff; 0x278 = 0xa31fc; 0xf300 = 0x11ff0400; 0xf10c = 0x80000000; 0x01c = 0x08000000.

PCI configuration (bus, slot.function, place, bytes, value):

| Bus | Card | Place | Bytes | Value |
|---|---|---|---|---|
| 0 and 1 | 0.0 | 0x04 | 2 | 7 |
| 1 | 12.0 | 0x3c | 2 | 0x9 |
| 1 | 12.0 | 0x50 | 1 | 6 |
| | then the super I/O chip: 0xf4 = 0xbe, 0xf6 = 0xef, 0xf7 = 0xfc, 0xf2 = 0x14 (index at port 0x3f0 of bus 1, datum at 0x3f1) | | | |
| 1 | 12.0 | 0x50 | 1 | 2 |
| 1 | 12.0 | 0x55, 0x56, 0x57 | 1 | 0x90, 0x99, 0x90 |
| 1 | 12.1 | 0x3c | 2 | 0x109 |
| 1 | 12.1 | 0x09 | 1 | 0xf |
| 1 | 12.1 | 0x40 | 1 | 0xb |
| 1 | 12.1 | 0x50 | 4 | 0x17171717 |
| 1 | 12.1 | 0x04 | 2 | 0x87 |
| 1 | 12.2, 12.3 | 0x3c | 2 | 0x409 |
| 1 | 12.2, 12.3 | 0x04 | 2 | 7 |
| 1 | 12.4 | 0x3c | 2 | 9 |
| 1 | 12.4 | 0x48 | 4 | 0xf00 |
| 1 | 12.4 | 0x40 | 4 | 0x558020 |
| 1 | 12.4 | 0x90 | 4 | 0xd00 |
| 1 | 12.5, 12.6 | 0x3c | 2 | 0x309 |

Then Open Firmware claims the pile, the kernel and the initial disk ("Memory allocation for stack failed", "Memory for kernel is in use", "Memory for initrd is in use"), and the tree is made.

### The tree

Made at each reset. In every node `name` is its name without the address, except where another is given. Numbers are cells of 32 bits.

| Node | Properties |
|---|---|
| `/` | `CODEGEN,description` "Pegasos CHRP PowerPC System"; `CODEGEN,board` "Pegasos2"; `CODEGEN,vendor` "bplan GmbH"; `revision` "2B"; `model` "Pegasos2"; `device_type` "chrp"; `#address-cells` 1; `name` "bplan,Pegasos2" |
| `/pci@c0000000`, `/pci@80000000` | `bus-range` 0 0; `pci-bridge-number` 1, and 0 in the second; `reg` address and size of the memory of the bus; `ranges` for ports (0x01000000 0 0, address, 0, size) and for memory (0x02000000 0, address, address, 0, size); `#address-cells` 3; `#size-cells` 2; `device_type` "pci"; and in the second `8259-interrupt-acknowledge` 0xf1000cb4 |
| `/failsafe` | `device_type` "serial" |
| `/rtas` | the numbers of the orders, below; `rtas-version` 1; `rtas-size` 20; `rtas-display-device`, `rtas-event-scan-rate`, `rtas-error-log-max` 0 |
| `/cpus` | `#cpus` 1; `#address-cells` 1; `#size-cells` 0 |
| `/cpus/PowerPC,G4` | `device_type` "cpu"; `reg` 0 0; `cpu-version` the PVR; `clock-frequency` 7.5 times the bus; `bus-frequency`; `timebase-frequency`; `reservation-granule-size` 4; `state` "running"; `l2cr` 0; `d-cache-size` and `i-cache-size` 0x8000; block and line sizes of both, those of the processor; `tlb-size`, `tlb-sets`; if its table is in two, `tlb-split` and the size and sets of each, `i-` and `d-`; empty texts `external-control` and `performance-monitor` always, `altivec` and `data-streams` with AltiVec, `general-purpose` with a square root order, `graphics` with the estimate of the inverse |
| `/memory@0` | `device_type` "memory"; `reg` 0 and the size |
| `/chosen` | `bootargs`; `linux,initrd-start` and `linux,initrd-end` with an initial disk; `qemu,boot-kernel`, two numbers of 64 bits, the entry and what there is of the kernel from there; `stdout` opened on `/failsafe` |
| `/openprom` | `model` "Pegasos2,1.1" |

Each card, below its bus, is `NAME@SLOT`, with `,FUNCTION` if it is not 0. NAME is, by maker and device: 11ab:6460 `host`, 1106:8231 `isa`, 1106:0571 `ide`, 1106:3044 `firewire`, 1106:3038 `usb`, 1106:8235 `other`, 1106:3058 `sound`; if not, `ethernet` for a network card and `display` for any graphics card; if not, `pciVVVV,DDDD` in hexadecimal without zeros in front. Properties:

- `reg`: five cells for the configuration (function shifted by 8, then zeros), and five for each region that there is: the function shifted by 8 with the place of its register, and above it 0x01000000 for ports, 0x02000000 for memory, 0x03000000 for memory of 64 bits, and 0x40000000 if it can be read ahead; two zeros; and the size, high and low. The expansion memory has the place 0x30.
- `interrupts`, the pin, if it has one; `class-code`; `revision-id`; `device-id`; `vendor-id`; and `subsystem-id` and `subsystem-vendor-id` changed one for the other, as the firmware of the board has them and the systems expect.
- `ide`: `device_type` "spi". `usb`: `device_type` "usb", `#address-cells` 1, `#size-cells` 0. `isa`: `device_type` "isa", `#address-cells` 2, `#size-cells` 1, and below it:

| Node | `reg` | `interrupts` | `device_type` | Other |
|---|---|---|---|---|
| `lpt@i3bc` | 1 0x3bc 8 | 7 0 | "lpt" | `clock-frequency` 0 |
| `fdc@i3f0` | 1 0x3f0 8 | 6 0 | "fdc" | the same |
| `timer@i40` | 1 0x40 8 | | "timer" | the same |
| `rtc@i70` | 1 0x70 2 | 8 0 | "rtc" | the same; `compatible` "ds1385-rtc" |
| `keyboard@i60` | 1 0x60 5 | 1 0 | "keyboard" | |
| `8042@i60` | 1 0x60 5 | | "" | the same; `interrupt-controller`, `#interrupt-cells` 2, `#address-cells` 1, `#size-cells` 0 |
| `serial@i2f8` | 1 0x2f8 8 | 3 0 | "serial" | the same |

The order in the tree is that of the slots.

### Orders to the machine

With the order for a hypervisor, R3 the number, only from the kernel: from a program, −3 and a line to the log. 0xf000 is RTAS, with R4 the address of its table; 0xf005 the Open Firmware, the same, that gives 0 or −4. Another number gives −1.

The table of RTAS, big-endian words: order, how many go in (N), how many come out (M), then the ones that go in and those that come out. The first that comes out is the state. With M = 0 the answer is −4. With another N or M than the one below, the state is −1 and the answer −4.

| Name | Number | N, M | What |
|---|---|---|---|
| `restart-rtas` | 0 | | |
| `nvram-fetch` | 1 | | |
| `nvram-store` | 2 | | |
| `get-time-of-day` | 3 | 0, 8 | year, month, day, hour, minute, second, 0, of the clock of the machine |
| `set-time-of-day` | 4 | | |
| `event-scan` | 6 | | |
| `check-execption` | 7 | | spelled so: the firmware of the board does, and systems look for that |
| `read-pci-config` | 8 | 2, 2 | address and bytes (1, 2 or 4): the value |
| `write-pci-config` | 9 | 3, 1 | address, bytes, value |
| `display-character` | 10 | 1, 1 | to the log |
| `set-indicator` | 11 | | |
| `power-off` | 17 | 2, 1 | turns the machine off |
| `suspend` | 18 | | |
| `hibernate` | 19 | | |
| `system-reboot` | 20 | | |

Those without N and M are not made: state 0, and a line to the log. In an address of configuration the top byte says the bus, 0 for the bus 1 and another for the bus 0, and the low 28 bits are the address. A number of bytes that is not 1, 2 or 4 reads all ones and writes nothing.

# `amigaone`

## Map

| Address | What |
|---|---|
| 0 | memory |
| 0x40000000, 32 KiB | memory for the firmware to begin, only when the memory of the machine does not reach its end |
| 0x80000000, 2,000 MiB | memory of PCI, at the same address of the bus |
| 0xfd000000, 0xe0000 | the first 896 KiB of the memory of PCI |
| 0xfd0e0000, 4 KiB | memory that lasts |
| 0xfe000000, 12 MiB | ports of PCI |
| 0xfec00cf8 | PCI configuration, address |
| 0xfee00cfc, 4 | PCI configuration, datum |
| 0xfef00000 | a read asks the south bridge which interrupt it is, and takes it |
| 0xfff00000, 512 KiB | firmware |

Between 0xfec00000 and 0xfeffffff the rest reads all ones and is told to the log.

## The bridge

Little-endian. At slot 0 of the bus, function 0 is maker 0x10cc, device 0x0660, and function 1 device 0x0661, both of the class of host bridges. The first slot given to a card is 8.

Pins: the slot 6 always line D; the south bridge at 7, each pin its line; the others line (S + P) mod 4. The four go to the PCI lines of the south bridge, whose output goes to the processor.

Function 0 has in its configuration 0x40, a port, and 0x44: writing 0x11 there puts at that port plus 0x38 four registers of a byte (and takes them from where they were):

| Port | What |
|---|---|
| +0 | the inputs; writes do nothing |
| +1 | the outputs |
| +2 | which are outputs, by a 1 |
| +3 | kept |

Line 0 is the datum and line 1 the clock of an I2C bus moved by hand. A line that is not an output is let go, that is, at 1. The input 0 reads the datum of the bus after each change; the other inputs read 0. On that bus, the description of the memory module (SDR) is at 0x51. With more than 512 MiB there are two modules of half, the other at 0x52.

In that description the number of bits of the row (byte 3) is worked out for the firmware: the base 2 logarithm of the size of a bank, in bytes, divided by the width (byte 13) and by the banks of a chip (byte 17), less the bits of the column (byte 4). The size of a bank is byte 31 times 4 MiB.

## The memory that lasts (`a1-nvram`)

4 KiB; it can be read as memory and each byte written goes at once to its drive, if it has one: the first one of the kind `mtd`, or its option `drive`. A drive that is not of 4 KiB is refused: "NVRAM backing file size must be 4096bytes"; one that cannot be read, "Cannot read NVRAM contents from backing file"; a write that fails, "nvram_write: could not write D".

It holds the variables of U-Boot: a big-endian CRC-32 of the last 4,092 bytes, and then `name=value` texts ended by a zero, with one more at the end. When it is made:

- if those 4,092 bytes are all zero, it gets the variables below, and its CRC;
- if the CRC is 0, it gets the right one;
- if it does not agree, a warning: "NVRAM checksum mismatch".

`baudrate=115200`, `stdout=vga`, `stdin=ps2kbd`, `bootcmd=boota; menu; run menuboot_cmd`, `boot1=ide`, `boot2=cdrom`, `boota_timeout=3`, `ide_doreset=on`, `pci_irqa=9`, `pci_irqa_select=level`, `pci_irqb=10`, `pci_irqb_select=level`, `pci_irqc=11`, `pci_irqc_select=level`, `pci_irqd=7`, `pci_irqd_select=level`, `a1ide_irq=1111`, `a1ide_xfer=FFFF`.

## Start

With `-bios`, the file goes to 0xfff00000, up to 512 KiB. Without it, the firmware is empty but for a function that a system calls at 0x80 bytes from its end: it returns in R3 its argument shifted 8 bits to the right (without sign) and turned over.

With a kernel, a big-endian ELF or a U-Boot image, the machine hands over as U-Boot does. T is the smaller of the memory and 256 MiB.

| Register | What |
|---|---|
| R1 | the pile: R3 − 64 KiB − 8 |
| R2 | 1024 |
| R3 | the table of the board, at T − 8 MiB |
| R4, R5 | the initial disk, where it begins and ends, or 0 |
| R6, R7 | the text of the kernel, 1 MiB above the table, and its end with the zero; or 0 |

The initial disk goes 4 MiB after the kernel, a multiple of 4 KiB, never below 0x600000, and has to end below the table. A memory where the table does not fit is refused with an error of ours.

The table, big-endian words: 0 where memory begins, 0; 4 its size; 8 the firmware, 0xfff00000; 12 its size, 1; 16, 20 and 24, zero; 28 the flags of the start, 1; 32 the network address, 0; 36 six bytes of the network card and two of its speed, 0; 44 the clock of the processor, 1,150,000,000; 48 the bus, 100,000,000; 52 the speed of the serial port, 115,200.

## Compared

Nothing yet: the recorded answers of the original have neither of these two machines (it did not get to start them the way they were asked for). All of this is read, not measured.
