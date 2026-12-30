# The machines of `tricore`

Two boards for the processor of Infineon, with hardly more than memory. One processor, no interrupts, no serial port, no buses. No machine by default.

Public documents: "TriCore TC1.6.2 Core Architecture Manual", volumes 1 and 2 (and those of 1.3 and 1.6.1), and the "AURIX TC27x D-Step User's Manual". The first board and the device with which the tests end are also in [tcg-machines.md](tcg-machines.md).

| Machine | Text | Processor |
|---|---|---|
| `tricore_testboard` | a minimal TriCore board | `tc1796`; another with `-cpu` |
| `KIT_AURIX_TC277_TRB` | Infineon AURIX TriBoard TC277 (D-Step) | `tc27x`, whatever `-cpu` says; inside of the chip `tc277d-soc` |

`-kernel FILE`: only an ELF for TriCore, little-endian. It starts where the file says. If it cannot be read: `no kernel file 'NAME'`, and it ends with 1. Without it, it starts at 0.

`-m` changes nothing in either of them.

## Memory of the second board

All of it can be written, also what is flash in the real one, except the start-up ROM, that has zeros. Nothing else of the chip is there: neither its devices nor the other two processors.

| At | Size | Is |
|---:|---:|---|
| 0x50000000, 0x60000000 | 120 KiB, and 8 KiB more behind | Data of processors 2 and 1, and their data cache |
| 0x500C0000, 0x600C0000 | 0xC00 | Marks of that cache |
| 0x50100000, 0x60100000 | 32 KiB, and 16 KiB more behind | Program of processors 2 and 1, and their program cache |
| 0x501C0000, 0x601C0000 | 0x1800 | Marks of that cache |
| 0x70000000 | 112 KiB | Data of processor 0, also at 0xD0000000 |
| 0x70100000 | 24 KiB, and 8 KiB more behind | Program of processor 0, also at 0xC0000000 without those 8 KiB; and its cache |
| 0x701C0000 | 0xC00 | Marks of that cache |
| 0x80000000, 0x80200000 | 2 MiB each | Program flash, also at 0xA0000000 and 0xA0200000 |
| 0x8FE70000 | 32 KiB | On-line data (OLDA), also at 0xAFE70000 |
| 0x8FFF8000 | 32 KiB | Start-up ROM, also at 0xAFFF8000 |
| 0x90000000 | 32 KiB | LMU, also at 0xB0000000 |
| 0x9F000000 | 1 MiB | EMEM, also at 0xBF000000 |
| 0xAF000000 | 1 MiB + 16 KiB | Data flash 0 |
| 0xAF110000 | 64 KiB | Data flash 1 |

## The processor

| Model | Architecture |
|---|---|
| `tc1796` | 1.3 |
| `tc1797` | 1.3.1 |
| `tc27x` | 1.6.1 |
| `tc37x` | 1.6.2 |

Each has what the ones before have, 1.6 between the second and the third.

- On reset PSW is 0x00000B80 and the rest is 0. The original only does that when it starts: on a reset of the machine it leaves the processor as it was. Ours resets it and it starts again at the same place.
- Memory is seen as it is, without protection: the registers of protection and of the memory unit only keep what is written.
- A trap of class C and number T: T goes to D15; the upper context is kept, unless the list of contexts was empty (class 3, number 4); A11 is the address of the instruction, or the next one for a system call (class 6); A10 is ISP if the interrupt stack was not in use; PSW says supervisor, interrupt stack, set 0, count of calls on and at 0, and no writing of the global registers; the old enabling and priority go to PCXI, and interrupts are off; and it goes to BTV or'd with C × 32. With the last context (class 3, number 1) SYSCON says so.
- There are no interrupts: nobody asks for them. `wait` goes on at once.
- Floating point: rounding by PSW bits 25-24 (nearest, up, down, to zero); numbers that are not normal are zero, on both sides; what is no number is always 0x7FC00000.
- The registers of the processor are those of the manual for each architecture. One that does not exist reads 0, and writing it does nothing.

### The debugger

44 registers of 4 bytes, with the architecture `tricore` and no description: D0–D15, A0–A15, LCX, FCX, PCXI, PSW, PC, ICR, ISP, BTV, BIV, SYSCON, and two that read 0 (PMUCON0 and DMUCON0).

## When a machine is moved

The original does not send the registers of the processor, so it cannot be moved. Ours can keep them as a piece apart.

## What holds tests back

The 21 of the translator, on the first board; and those that go through every machine: `test-hmp`, `qom-test`, `machine-none`.

## What is not proved

That both boards are there, with those processors, agrees with Debian's program, 10.0.13. The rest was only read.
