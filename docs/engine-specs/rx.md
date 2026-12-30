# The machines of `rx`

Two boards that do not exist: the simulator that GDB has for the RX of Renesas, with a chip of the family RX62N and memory outside of it. One processor, no buses, no disks, no network, no firmware of its own.

Public documents: "RX62N Group, RX621 Group User's Manual: Hardware", and "RX Family RXv1 Instruction Set Architecture, User's Manual: Software". What follows is what is done of them, and where it is different.

| Machine | Text | Chip | Memory inside | Program | Data |
|---|---|---|---:|---:|---:|
| `gdbsim-r5f562n7` | gdb simulator (R5F562N7 MCU and external RAM) | `r5f562n7-mcu` | 64 KiB | 384 KiB | 32 KiB |
| `gdbsim-r5f562n8` | gdb simulator (R5F562N8 MCU and external RAM) | `r5f562n8-mcu` | 96 KiB | 512 KiB | 32 KiB |

One processor, `rx62n-rx-cpu`. There is no machine by default. Memory by default 16 MiB, and with less it does not start; its name is `ext-sdram`. The crystal is of 12 MHz (`xtal-frequency-hz` of the chip, that accepts 8 to 14 MHz and has to be given), and the devices go at four times that, 48 MHz.

## Memory

| At | Is |
|---:|---|
| 0x00000000 | Memory inside |
| 0x00087000 | Interrupts, 0x600 bytes |
| 0x00088000, 0x00088010 | Clocks of 16 bits (CMT), two units |
| 0x00088200, 0x00088210 | Clocks of 8 bits (TMR), two units |
| 0x00088240 | Serial port (SCI), only the first |
| 0x00100000 | Data that is kept, only read |
| 0x01000000 | The memory of the machine |
| 0xfff80000 | Program, only read. In the small chip it also begins here, and so its end is not that of the memory: 0xfffffffc is only there if something is loaded in it |

Nothing else is there. All is little-endian.

## Giving it a program

- `-bios FILE`: the file as it is, at 0xfff80000. The processor starts where the word at 0xfffffffc says, if the file arrives there; if not, at 0.
- `-kernel FILE`: the file as it is, at the half of the memory of the machine, and it starts there. It does not fit if it is longer than the other half. The 32 words from 0xffffff80, that are the vectors of exceptions, say 0x10, 0x14… 0x8c. With `-kernel`, `-bios` is not looked at.
- `-dtb FILE`, only with `-kernel`: it goes at the end of the memory, at a multiple of 16, and register 1 has its address. `-append` is put in `/chosen/bootargs`, and 32 bytes by chance in `/chosen/rng-seed`, new after each reset.
- **On a reset of the machine the original does not reset the processor**, only the devices. Ours resets it, and it starts again at the same place. The tests use `-no-reboot`.

## The processor

- On reset: all registers 0, floating point control 0, supervisor, interrupts off, level 0.
- Memory is seen as it is. There is no protection.
- **An exception** keeps the state word and then the program counter in the interrupt stack, turns off interrupts, goes to supervisor and to that stack, and takes the address from 0xffffff80 + 4 × number: 20 not allowed, 21 access, 23 not an instruction, 25 floating point, 30 the one that cannot be silenced. Traps by instruction take it from the table of INTB.
- **An interrupt** is taken if I is 1 and its level is over that of the processor. It does the same, takes the address from INTB + 4 × number, and the level is now its own.
- **The fast one** is taken if I is 1 and the level is under 15. It writes nothing in memory: the state in BPSW, the counter in BPC, it goes to FINTV, and the level is 15.
- `wait` ends with any interrupt that is asked for.
- Floating point: numbers that are not normal are taken as zero, and given as zero; what is no number is 0x7fc00000 when it is made. Which of two is given when both are no number: the manual says that a signalling one before a quiet one, and then the destination. Do that; the original does another thing and says that it is wrong.

### The debugger

26 registers of 4 bytes: the 16, the user stack, the interrupt stack, the state word, the program counter, INTB, BPSW, BPC, FINTV, the floating point control, and the accumulator (8), that the original does not give. The description is that of GDB for RX.

## Interrupts

Requests are numbered 0 to 255, as the vectors.

| Request | Of |
|---:|---|
| 27 | By program |
| 28 to 31 | Clocks CMT: unit 0, channels 0 and 1; unit 1, the same |
| 174 to 185 | Clocks TMR: for each channel, A, B and overflow; two channels in each unit |
| 214 to 217 | Serial 0: error, arrived, empty, all sent |

| At | Is | Notes |
|---:|---|---|
| 0x000 + N | Asked for | Bit 0. Writing 0 clears it, if it is not by level |
| 0x100 + N | For the DTC | Kept; there is no DTC |
| 0x200–0x21f | Accepted | One bit for each |
| 0x2e0 | By program | Bit 0 at 1 asks for number 27. Reads 0 |
| 0x2f0 | The fast one | 16 bits: number in 7-0, on in 15 |
| 0x300–0x38f | Priority | 4 bits. Which number uses which, below |
| 0x400, 4, 8, c | For the DMA | Kept; there is no DMA |
| 0x500–0x51f | How the outer ones are felt | Requests 64 and following, bits 3-2: 0 level, 1 falling, 2 rising, 3 both |
| 0x580–0x583 | The one that cannot be silenced | Nothing here asks for it. The second one only takes bits 2-0 and never clears them; the fourth keeps bit 3 only while bit 0 of the second is 0; the other two read 0 |

Only bytes, except the fast one, only 16 bits. With another size, or in another place, it reads all ones and writes nothing.

- By level: 16, 21, 32, 44, 47, 48, 51, 64–79, 90, 91, 170–173, 214, 217, 218, 221, 222, 225, 226, 229, 234, 237, 238, 241, 246, 249, 250, 253. The rest, by rising edge. The options `ipr-map` and `trigger-level` of the device `rx-icu` say both things.
- Priority register of each request, in hexadecimal (those that are not here have none, and are never taken after another): 16: 00, 21: 01, 23: 02, 27–43: 03–13, 44–47: 14, 48–51: 15, 56–60: 18, 61–79: 1D–2F, 90–92: 3A–3C, 96: 40, 98–99: 44–45, 102: 48, 114–117: 51, 118–120: 52, 121–122: 53, 123–124: 54, 125–126: 55, 127–128: 56, 129–132: 57, 133: 58, 134–137: 59, 138: 5A, 139–141: 5B, 142–145: 5C, 146–148: 5D, 149–150: 5E, 151–152: 5F, 153–154: 60, 155–156: 61, 157–160: 62, 161: 63, 162–165: 64, 166: 65, 167–169: 66, 170–173: 67, 174–176: 68, 177–179: 69, 180–182: 6A, 183–185: 6B, 198–203: 70–75, 214–217: 80, 218–221: 81, 222–225: 82, 226–229: 83, 234–237: 85, 238–241: 86, 246–255: 88–91.
- One by level is no longer asked for when its line goes down. One by edge, when it is taken.
- **One goes to the processor at a time.** In the original, once a request is given to the processor another with more priority waits until that is taken, and a request that arrived while it was not accepted is only looked at again after the next one is taken. In the manual the one with most priority always goes. Ours does as the manual; with the same priority, the lowest number.
- The fast one goes by its own line, if its number is that of 0x2f0.

## Clocks of 16 bits (CMT)

Two channels in each unit; only accesses of 16 bits. 0: bits 0 and 1 make each one go. Then, for each channel (at 2 and at 8): control (bits 1-0 divide by 8, 32, 128, 512; bit 6 asks for the interrupt), count, and top. On reset the top is 0xffff and the rest 0.

- It counts up to the top; then it is 0 again and asks for its interrupt, a pulse.
- Writing any of the three works out again when that is.
- Reading the control gives in the original other bits (those of the first register), and the count does not move while it is read. Ours gives what was written, and the count that there is.

## Clocks of 8 bits (TMR)

Two channels in each unit, one byte each, side by side: 0 control, 2 state, 4 A, 6 B, 8 count, 10 what it counts. Those from 4 on can also be read and written by two at a time, the first channel being the high byte; 0 and 2, or an odd address, not. On reset A and B are 0xff, the state of the second 0x10, and the rest 0.

- Control: bits 4-3 what clears the count (1 A, 2 B), 5 asks for the overflow, 6 for A, 7 for B. State: bits 3-0 and 5-4 are kept with no effect; in the second channel, bits 5-4 always read 1.
- What it counts: bits 4-3: 0 a pin (it does not move), 1 the clock, 2 not allowed, 3 joined; bits 2-0 divide by: stopped, 1, 2, 8, 32, 64, 1024, 8192. Bit 7 is kept.
- Joined in the first channel: both are one of 16 bits, that uses the control of the first and counts with the clock of the second. Joined in the second: it counts the A of the first.
- Interrupts are pulses.
- **The original counts wrong** in several things: joined, only 8 bits of the 16 are looked at; the time gone by is worked out with a wrong unit. What is said here is what the manual says, and that is what ours has to do. No test looks at them.

## Serial port (SCI)

Eight registers of a byte: 0 format, 1 speed, 2 control, 3 to send, 4 state, 5 received, 6 and 7 kept. On reset: speed 0xff, to send 0xff, state 0x84, the rest 0.

- The time of a character: (8, less 1 if format bit 6, plus 1 if bit 5, plus 1 or 2 by bit 3) × 32 × speed × 4^(format bits 1-0) / 48 MHz. Only the times are of the format: the byte goes whole. Format and speed can only be written with sending and receiving off.
- Control: 7 tell when empty, 6 when received or wrong, 5 sending on, 4 receiving on, 2 when all is sent. Writing it with bit 5 puts state bits 7 and 2, and asks for "empty" if bit 7 is on. With bit 2 off, the line "all sent" goes down; with bit 6 off, that of errors.
- **Sending**: if nothing goes, the byte goes out at once, state bit 2 goes off, bit 7 on, and "empty" is asked for; after its time, the next one if there is, or bit 2 on and the line "all sent". If one is going, bit 7 goes off until it is its turn. Sending does not look at whether it is on.
- **Receiving**: it takes one byte, and none until its time has gone by, or while bit 4 is off. State bit 6 goes on and "arrived" is asked for; reading 5 clears it. If one was waiting, the new one is lost, state bit 5 goes on and the line of errors goes up. A break puts bit 4 and the same line.
- State: only bits 0 and 5-3 can be written. The line of errors goes down when the three are off, if the state was read before with any of them on.
- "Arrived" and "empty" are pulses; the other two, lines.

The device is `renesas-sci`, with `chardev` and `input-freq`. The clocks are `renesas-tmr` and `renesas-cmt`, with `input-freq`.

## When a machine is moved

`rx-icu` 1: asked for (256), DTC (256), accepted (32), priorities (142), DMA (4), the fast one (16 bits), the four of the one that cannot be silenced, and which one is with the processor (16 bits with sign, −1 none). `rx-tmr` 1: when it was last looked at (64 bits); for the two channels, each in turn: count, A, B, control, what it counts, a byte that nobody uses, state; what is left over of the division (64 bits), what comes next (0 A, 1 B, 2 overflow, 3 nothing); and two alarms. `rx-cmt` 1: the first register; control, count, top, when it was last looked at; and two alarms. `renesas-sci` 1: the time of a character, when it takes the next (64 bits each), the eight registers in the order format, speed, control, to send, state, received, 6, 7, the state as it was last read, and an alarm.

**The original does not send the registers of the processor**, so a machine of `rx` cannot be moved with it. Ours can keep them as a piece apart.

## What holds tests back

- `rx_gdbsim` of the functional ones: U-Boot with `-bios` on the second board has to write its version; and Linux with `-kernel` and `-dtb` on the first, up to a shell that answers. The second is marked by its authors as one that fails at times.
- All those that go through every machine: `test-hmp`, `qom-test`, `machine-none`.

## What is not proved

The addresses of the devices agree with what Debian's program, 10.0.13, answers. The rest was only read.
