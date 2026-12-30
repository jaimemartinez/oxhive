# Machines inside a pseries machine

What a guest of [pseries](pseries-machine.md) has when it wants to run guests of its own. Two ways, and only one at a time. Read, not seen running.

Public: *Nested KVM on POWER* (`Documentation/arch/powerpc/kvm-nested.rst` in Linux), PAPR, and the Power ISA (radix tables). Below, L1 is our guest and L2 is the guest of our guest. Numbers of 64 bits, high byte first.

## Which one there is

| | |
|---|---|
| `cap-nested-hv=on` | The first way |
| `cap-nested-papr=on` | The second |

Both off if nothing is said. POWER9 or later. When it is translated: with both, an error that says that they exclude each other; the first needs `-smp threads=1`. With KVM: the first if the kernel has it, and with at least the compatibility of POWER9; the second never. A processor that cannot is an error when starting that names the option that turns it off. A call of the way that is not on answers -2, as any call that does not exist.

When it runs in KVM, the calls are the kernel's and nothing of this page is ours. What follows is for the translated one.

## What both do

- **Going in.** The processor of L1 is kept whole and takes the state of L2. In LPCR, only DPFD, ILE, AIL, LD and MER are what L1 says; HR, UPRT, GTSE, HVICE and HDICE are always on, LPES0 always off, and the model decides the rest. The time that L1 gives for L2 to end is put in HDEC: the hour it says less the present one.
- **Meanwhile**, a call, a fault of the outer tables, an instruction that has to be emulated or an interrupt for L1 goes out to L1. It never comes to us as if L1 had asked for it.
- **Coming back.** The state of L2 is given, that of L1 is as it was, and the reason is the address of the interrupt: 0xC00 a call, 0xE00 and 0xE20 a fault of data and of instructions, 0xE40 an instruction to emulate, 0xF80 something that is not allowed, 0x980 the time, 0x500 an interrupt.
- Where L2 goes on: SRR0 and SRR1 if it was a call, a machine check or a reset, and HSRR0 and HSRR1 in the others.
- In each change of side, translations that were kept are thrown away, and so is a reservation.

## The first way

| Call | |
|---|---|
| 0xF800 | The table of partitions: r4, bits 0–4 from the low one the size, 2^(12+N) bytes, N up to 4, and the rest the address. Over 4, -4 |
| 0xF804 | Go in: r4 the state, r5 the registers |
| 0xF808 | Forget translations: 0, there is nothing to do |
| 0xF80C | Copy to or from L2: -2 |

An entry of the table is 16 bytes, by the number of L2. The address has to be a multiple of the size and the number has to be inside; if not, it is a fault of the outer tables.

**The state**, all of 8 bytes but the second and third: version, *number of L2 (4), sign of the processor (4)*, LPCR, PCR, AMOR, DPDES, HFSCR, difference of the clock, DAWR0, DAWRX0, CIABR, the hour of HDEC, PURR, SPURR, IC, VTB, HDAR, HDSISR, HEIR, ASDR, SRR0, SRR1, SPRG0 to 3, PIDR, CFAR, PPR; and from version 2, DAWR1 and DAWRX1.

**The registers**, all of 8: r0 to r31, NIA, MSR, one that is not used, CTR, LR, XER, CR, and five that are not used.

- No table: 3. A state that cannot be read, a version over 2, or number 0: -4. Registers that cannot be read: -55. L1 goes on in its place.
- The sign of the processor, AMOR, DAWR, CIABR, PURR, SPURR, IC and VTB of the state are not used.
- Coming back, r3 is the reason. In the state are written CFAR, LPCR, PCR, DPDES, HFSCR, SRR0, SRR1, SPRG0 to 3, PIDR and PPR; HDAR, HDSISR and ASDR in 0xE00, and only ASDR in 0xE20. In the registers, r0 to r31, NIA, MSR, CTR, LR, XER and CR. If the state cannot be written, r3 is -4; if the registers cannot, -55.

Those two places are looked at again when it comes back: L1 may have changed what is there.

## The second way

We keep the state of L2, and L1 asks for pieces of it.

| Call | From r4 | Answers |
|---|---|---|
| 0x460 what there is | flags | r4: bit 1 POWER9, bit 2 POWER10, bit 3 POWER11, those that L1 could be |
| 0x464 choose | flags, which | See below |
| 0x470 make an L2 | flags, all ones | r4 its number, the lowest free one, from 1 to 4095 |
| 0x474 make a processor | flags, L2, number | One after another, from 0 to 2047 |
| 0x478, 0x47C ask for and give state | flags, L2, processor, address, length | |
| 0x480 run | flags, L2, processor | r3 0 and r4 the reason |
| 0x488 take away | flags, L2 | Bit 0 of the flags: all of them |

Errors:

| | |
|---|---|
| Flags that do not exist | -4 in 0x460, 0x464, 0x478, 0x47C and 0x480; -256 in the others |
| An L2 that is not there; a second argument of 0x470 that is not all ones | -55 |
| 0x470 without having chosen, or choosing twice | -75 |
| No room, or no number is free | -9 |
| A processor that is already there | -77 |
| A processor that is not the next one, or over 2047; one that is not there; one without its two buffers when it runs | -56 |
| It runs without a table | 3 |
| A list that is not right | -56, and nothing of it is taken |
| A value that cannot be | -81 |

**Choosing.** r4 is 0 if it went well. Asking to copy memory (bit 0): -55 and r4 1. Nothing, or a bit that does not exist: -55, r4 1, and r5 the number of a bit: in the first case that of the newest processor that there is, and in the second the last bit of what was given.

**Taking away** also ends what each processor kept, and a processor that is running that L2 comes back first. Without any L2, taking all away is 0.

**A list.** Four bytes with how many, and then each one: number (2), size (2), value. Its length, up to 1 MiB, has to hold the four bytes and each piece whole. Before anything is taken, all of it is looked at: each number has to exist, with its size, in the right kind of request, and only be given if it can be.

| Numbers | What | Flag of the request |
|---|---|---|
| 0x0000 | Nothing: any size, passed over | Any |
| 0x0002 | How large the way out has to be: 0x80 (8 bytes). Only read | Bit 0 |
| 0x0003 | Which processor it is, logical PVR (4) | Bit 0 |
| 0x0004 | Difference of the clock (8), the low 40 bits | Bit 0 |
| 0x0005 | Outer table: address, bits of address, size (8 each). Only given | Bit 0 |
| 0x0006 | Table of processes: address, size (8 each). Only given | Bit 0 |
| 0x0800–0x0804 | Counts of the host: memory of the L2 and its limit, tables and their limit, given back (8 each). Only read | Bit 1 |
| 0x0C00, 0x0C01 | Way in and way out: address, size (8 each). Only given | None |
| 0x1000–0x101F | r0 to r31 (8) | None |
| 0x1020 | When it has to come back (8) | None |
| 0x1021–0x1053 | In order (8): NIA, MSR, LR, XER, CTR, CFAR, SRR0, SRR1, DAR, the hour of DEC, VTB, LPCR, HFSCR, FSCR, FPSCR, DAWR0, DAWR1, CIABR, PURR, SPURR, IC, SPRG0 to 3, PPR, MMCR0 to 3, MMCRA, SIER, SIER2, SIER3, BESCR, EBBHR, EBBRR, AMR, IAMR, AMOR, UAMOR, SDAR, SIAR, DSCR, TAR, DEXCR, HDEXCR, HASHKEYR, HASHPKEYR, CTRL, DPDES | None |
| 0x2000–0x200E | In order (4): CR, PIDR, DSISR, VSCR, VRSAVE, DAWRX0, DAWRX1, PMC1 to 6, WORT, PSPB | None |
| 0x3000–0x303F | VSR0 to 63 (16) | None |
| 0xF000–0xF003 | HDAR (8), HDSISR (4), HEIR (4), ASDR (8). Only read | None |

0x0001 and 0x0C02 are in the public list and we do not have them. MMCR3, SIER2, SIER3 and WORT are taken and lost, and asking for them leaves the buffer as it was. Of the bits, only these are L1's to give: LPCR 0x0070000003820800, MSR 0xEBFFFFFFFFBFEFFF, HDEXCR the low 32. Both flags in one request: -4. With the flag of the host, no L2 is looked for.

Values that can be, and any other is -81:

- 0x0005: 52 bits of address, and a size that is a power of two, of 256 at least.
- 0x0006: 2^12 or 2^24 bytes.
- 0x0C00 and 0x0C01: an address that is not 0, and from 0x80 to 16384 bytes.
- 0x0003: 0, POWER9, POWER10 and POWER11 (0x0F000005, 0x0F000006 and 0x0F000007). It says which facilities the processors of L2 have, those that there are and those that are made later. So does 0x0004 with their clock.

**Running.** The list of the way in is given as 0x47C would. If it is not right, r3 has its error and L2 does not run. Coming back, the way out has the list of what goes with the reason:

| Reason | List |
|---|---|
| 0xC00 | r3 to r12 |
| 0xE00 | HDAR, HDSISR, ASDR, NIA, MSR |
| 0xE20 | HDAR, ASDR, NIA, MSR |
| 0xE40 | HEIR, NIA, MSR |
| 0xF80 | HFSCR, NIA, MSR |
| Another | Empty |

If it cannot be written, r4 is -55. The hour of DEC goes on by the clock of L1 while L2 does not run. HDAR and HDSISR change only in 0xE00, and ASDR in 0xE00 and 0xE20.

A processor of an L2 is in one processor of L1 at a time; for another that asks for it, -77.

A reset of the machine takes all away, and what was chosen too.

## What to try

Each row of the errors, and each limit of [LIMITS.md](LIMITS.md) for what L1 gives: a list with a piece that goes past its end; sizes of 0 and of more than 1 MiB; a processor with number 5 when there are none; a table with 51 bits; a way out in an address without memory; taking away an L2 that is running, and asking for it afterwards; and L1 that changes the state in memory while L2 runs.
