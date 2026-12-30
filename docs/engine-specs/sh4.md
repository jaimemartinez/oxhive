# The machine of `sh4` and `sh4eb`

Public documents of Renesas (Hitachi): "SH-4 Software Manual"; "SH7751 Group, SH7751R Group User's Manual: Hardware" (also that of the SH7750); "SH7785 Hardware Manual". What follows is what is done of them, and what they leave open.

There is only one machine: `r2d`, "r2d-plus board"; it is not the default, so without `-machine` there is a refusal. One processor, `sh7751r`; memory of 64 MiB, whatever `-m` says; disks by IDE; network card `rtl8139`. `sh4` is little-endian and `sh4eb` big-endian; all the rest is the same.

The board, the chip SH7750 with its tables of interrupts, its serial ports and its bridge to PCI are in files with a permissive licence (see TAKE.tsv), so they are taken over with their notices. This page is for what is not: the timers, the interrupt controller and the processor. Of the board it gives only what is needed to look at it.

| At | What |
|---:|---|
| 0 | Flash memory, 16 MiB, blocks of 64 KiB, by 16 bits, identifiers 0x0001, 0x227e, 0x2220, 0x2200; the first `-drive if=pflash` |
| 0x04000000 | The board's own chip, 64 bytes, by 16 bits |
| 0x0c000000 | Memory, 64 MiB |
| 0x10000000 | Memory of the SM501, 8 MiB; its registers at 0x13e00000 |
| 0x1400080c, 0x14001000 | IDE of the CompactFlash |
| 0x1e080000, 0x1e080040, 0x1e080060 | Interrupts of PCI |
| 0x1e100000 | Timers 3 and 4 |
| 0x1e200000 | Bridge to PCI, `1054:350e`; the network card is in device 2 |
| 0x1f000000, 0x1f800000, 0x1fc00000 | Processor, bus and clocks |
| 0x1fd00004 | Priorities of interrupts |
| 0x1fd80000 | Timers 0 to 2 |
| 0x1fe00000, 0x1fe80000 | Serial ports: `-serial` first and second; the third is that of the SM501 |

What is from 0x1e000000 on is also at the same address with bits 31-29 on, and there are the arrays of the caches and of the translations, 0xf0000000 to 0xf7ffffff, and the ports of PCI, 0xfe240000.

`-kernel`: the file as it is at 0x0c800000, 16 MiB at most, and the processor begins at 0xac800000. `-initrd` at 0x0d800000. The parameters of Linux at 0x0c010000: from byte 0 six numbers of 32 bits (with an initial disk, the 4th is 1, the 5th 0x01800000 and the 6th its size), and at 256 the command line, 256 bytes. Texts: "qemu: could not load kernel 'F'", "qemu: could not load initrd 'F'".

## Timers

Two of them: channels 0 to 2 with their register of output, and channels 3 and 4 without it. The clock of the peripherals is of 60 MHz. Little or big-endian as the machine.

| At | What |
|---:|---|
| 0 | Output of the clock: bit 0 is kept (first block only) |
| 4 | Start: bit N, channel N of the block |
| 8, 20, 32 | A channel: reload, then + 4 the count, + 8 its control |
| 44 | Capture of the third channel: it keeps what is written |

- The count goes down with the clock divided by 4, 16, 64, 256 or 1024 as bits 2-0 of the control say (0 to 4); 5 (which the manual does not allow), 6 and 7 (the clocks of outside), the clock without division.
- Under 0 the count takes the reload and bit 8 of the control goes on; with bit 5 the interrupt is asked for while bit 8 is on. A write with bit 8 at 0 clears it; one with it at 1 leaves it.
- Bit 9 (capture) always reads 0. The other bits are kept.
- A write of the control while it counts keeps the count and goes on with the new speed. A stopped channel does not ask for more interrupts, and keeps the one it had.
- At a reset: reload and count all ones, control 0, stopped.
- The interrupt of the capture of channel 2 is never sent.

## Interrupts

Each source has a number (that of its vector), a group and a place in a register of priority of 4 bits or in a mask, as the tables of the manual say.

- A source can come in if its line is on, its priority is not 0 and its mask, if it has one, is open.
- The processor takes the one of the highest priority, if it is over the four mask bits of its state; between equals, the order of the table of the manual. With the state blocked (bit 28) none, except while it sleeps.
- The four lines of outside, IRL, are at the start one number from 0 to 15, inverted: 15 is none, and N asks for vector 0x200 + 0x20 × N with priority 15 − N. With bit 7 of the control of interrupts on (`IRLM`), they are four sources, 0x240, 0x2a0, 0x300 and 0x360, with the priorities of the fourth register.
- Registers of mask in pairs: a write of ones in the first closes, in the second opens; both read the same.
- They are read and written by 16 or 32 bits, as the manual says. Any other address: 0 and nothing.

Of the board, by its own chip: its lines go to these numbers of IRL, with its mask register at 0.

| Number | Line | Bit of the mask | Number | Line | Bit |
|---:|---|---:|---:|---|---:|
| 0 | PCI D | 11 | 7 | Clock, tick | 4 |
| 1 | CompactFlash | 9 | 8 | SD card | 7 |
| 2 | Its card put in | 8 | 9 | PCI A | 14 |
| 3 | PCI C | 12 | 10 | PCI B | 13 |
| 4 | SM501 | 10 | 11 | Outside | 0 |
| 5 | Key | 6 | 12 | Touch | 15 |
| 6 | Clock, alarm | 5 | | | |

Its other registers: 0x30, a write with bit 0 turns the machine off; 0x32 reads 0x10; 0x36 is kept.

## Processor

| Model | PVR | PRR | CVR | |
|---|---:|---:|---:|---|
| `sh7750r` (also `any`) | 0x00050000 | 0x00000100 | 0x00110000 | |
| `sh7751r` | 0x04050005 | 0x00000113 | 0x00110000 | |
| `sh7785` | 0x10300700 | 0x00000200 | 0x71440211 | with the instructions of SH-4A |

The names are taken in capitals or small letters.

- At a reset: address 0xa0000000; state privileged, second bank, blocked, mask 15; floating point with denormals as zero and rounding to zero. In user mode, floating point begins in double precision and to the nearest.
- No caches are modelled: their arrays keep nothing and an order on them does nothing, except that a line set aside with `movca.l` and thrown away with `ocbi` has to show again what was in memory: programs look at it.
- Not a number: the one that is made has the sign off and all the bits but the first of the fraction on; the first bit on says that it is of those that signal.
- `fsrra` is worked out as 1 / √x, and is always marked as not exact. `fipr` and `ftrv` work in steps of simple precision, one product and one sum at a time, from the first element.
- `mac.w` with saturation leaves in `MACH` a 1 when it goes over.

### Exceptions

`EXPEVT`: 0x040 no translation when reading or fetching, 0x060 when writing, 0x080 first write of a page, 0x0a0 not allowed when reading or fetching, 0x0c0 when writing, 0x0e0 bad address when reading or fetching, 0x100 when writing, 0x120 floating point, 0x140 more than one translation, 0x160 `trapa`, 0x180 illegal instruction, 0x1a0 the same in the slot of a branch, 0x800 and 0x820 without floating point.

- They go to `VBR` + 0x100; 0x040 and 0x060 to + 0x400, interrupts to + 0x600; 0, 0x020 and 0x140 to 0xa0000000 with the floating point on and mask 15.
- In the slot of a branch, the saved address is that of the branch; interrupts do not come in there. After `trapa`, that of the next one.
- An exception with the state blocked resets the whole machine.

### Translation

- 64 entries for all and 4 for instructions, with the replacement of the manual (`URC`, `URB`, `LRUI`), which programs can see; pages of 1 KiB, 4 KiB, 64 KiB and 1 MiB.
- 0x80000000 to 0xbfffffff, the address without its three highest bits; from 0xe0000000, as it is; both only with privilege, but 0xe0000000 to 0xe3ffffff. Without translation, the rest too loses its three highest bits.
- The arrays by memory are those of the manual, also the search by address when writing with bit 7.

`info tlb` gives "ITLB:" with its 4 and "UTLB:" with its 64, a line each: ` tlbN:`, a tab, `asid=` `vpn=` (hexadecimal), a tab, `ppn=` (hexadecimal), a tab, `sz=` `size=` (in bytes), a tab, `v=` `shared=` `cached=` `prot=` `dirty=` `writethrough=`.

`gdb`: 59 registers of 4 bytes: R0 to R15 (the first eight of the bank in use), PC, PR, GBR, VBR, MACH, MACL, SR, FPUL, FPSCR, FR0 to FR15 of the bank in use, SSR, SPC, and R0 to R7 of the first bank and of the second.

## State

The original refuses to save or to move this machine: its processor says it cannot be moved. Ours does the same till its state is written down, and says so by the name `cpu`.

## Not looked at yet

No guest was started to compare. The addresses, the names and PCI were compared with what the original answers with the machine started without a guest.
