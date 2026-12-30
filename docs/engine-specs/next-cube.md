# The machine `next-cube`

Behaviour only, in our own words. Public documents: NeXT "68030/68040 CPU board" hardware notes as gathered by its community, AMD "Am53C90A" and Zilog "Z8530" data sheets, Motorola "MC68HC68T1" clock data sheet. May be taken over, by their headers: the keyboard and mouse, the screen, the SCSI chip and the serial chip.

`qemu-system-m68k`, "NeXT Cube": processor `m68040`, memory 64 MiB by itself (`next.ram`), drives by default SCSI, no CD by itself. Everything is big-endian. The map was compared with what the original answers; the rest was only read.

It starts with `-bios`, or else with `Rev_2.5_v66.bin`, which is of NeXT and does not come with the program: `Failed to load firmware 'F'.`, and it goes on without it. The first address is the word at 4 of the image; if it is 0x01020000 or more: `'F' does not seem to be a valid firmware image.` and it ends. The processor starts with its state register at 0x2700.

| Address | Size | What |
|---|---|---|
| 0, and again at 0x01000000 | 128 KiB | ROM |
| 0x02000000 | 0x5000 | DMA |
| 0x02005000 | 0x9000 | Registers of the machine |
| 0x0200e000 | 0x1000 | Keyboard and mouse. Its line goes nowhere |
| 0x020c0000, and again at 0x820c0000 | 64 | Memory |
| 0x02106000 | 0x20 | Network that is not there: 0xff at the first byte, the rest 0 |
| 0x02114000 | 16 | SCSI chip, a register for each byte |
| 0x02114020, 0x02114021 | 1 each | Its two control bytes |
| 0x02114108 | 4 | Floppy that is not there: 0x47 at the first byte |
| 0x02118000 | 4 | Serial chip: 0 and 1 the control of B and A, 2 and 3 their data. Clock 3,686,400 Hz. `-serial` first is A, second B |
| 0x0211a000 | 4 | Counter |
| 0x04000000 | the memory | |
| 0x0b000000 | 0x1cb100 | Memory of the screen; it covers what the memory has there |

0x02110000, 0x02112000 (16 bytes each) and 0x02118004 (16) read 0 and drop writes, and are not a fault of the bus.

The counter gives microseconds of the processor's work, 32 bits, a piece of them for a narrower access; writes do nothing. Ours takes them from the clock of the machine.

## Registers of the machine

| Address | What | At reset |
|---|---|---|
| 0x02007000 | Interrupts that are up. It can be written | |
| 0x02007800 | Mask, kept; it stops nothing | |
| 0x0200c000 | Control 1, 4 bytes in any width | 0x00011102 |
| 0x0200d000 | Control 2, the same | 0x00ff0c80 |

The rest reads 0.

**Interrupts**, with their bit, the level at the processor and its vector:

| Level 3, vector 27 | Level 5, vector 29 | Level 6, vector 30 |
|---|---|---|
| 2 power, 3 keyboard, 5 clock, 7 floppy, 9 network receives, 10 sends, 12 SCSI | 17 serial | 21 DMA of the serial, 23 sound, 26 DMA of the SCSI, 27 and 28 of the network |

The processor sees the highest level of those whose line is up. What is written to the register changes the register and not the line.

**Control 2** speaks with the clock chip by three bits: 8 selected, 9 clock, 10 data. Each time bit 9 goes from 1 to 0 with bit 8 on, a bit passes, highest first: eight of order, and eight of data. For a read, each of those eight falls puts the bit of the answer in bit 10. With bit 8 off the talk ends and the next one begins from the order. After the sixteenth nothing more passes until then.

Orders:

- 0x00-0x1f read and 0x80-0x9f write its 32 bytes. At reset, by position in hexadecimal: 00 `94 0f 40 03`, 0a `fb 6d`, 0e `4b`, 10 `41`, 12 `20`, 1e `84 7e`; the rest 0.
- 0x20 seconds, 0x21 minutes, 0x22 hours, 0x24 day, 0x25 month, 0x26 years since 2000: two decimal digits. It is the clock of `-rtc`.
- 0x30 the state, 0x90 at reset; 0x31 the control, 0.
- 0xb1 writes: with bit 2 on, bits 3 and 4 of the state go off and the power interrupt goes down.
- Any other order of 0x2x gives 0; the rest repeats the last answer.

## DMA

Registers of 4 bytes, only of 4. Two channels are kept: the SCSI and the reception of the network.

| | SCSI | Network |
|---|---|---|
| State and orders | 0x02000010 | 0x02000150 |
| Next address | 0x02004010 | 0x02004150 |
| Limit | 0x02004014 | 0x02004154 |
| Start of the following block | 0x02004018 | |
| End of it | 0x0200401c | |
| Next address, with a start from zero | 0x02004210 | 0x02004350 |

State: 24 on, 25 there is a following block, 27 finished, 18 towards memory. Orders: 16 turns on, 17 there is a following block, 18 towards memory, 19 clears "finished", 20 clears the four.

When the SCSI chip has something for memory, it goes to the address of 0x02004210 if it is not 0, and otherwise to the next address; the length goes up to a multiple of 16, filled with zeros. Then 0x02004210 goes to 0; without bit 25, the next address and the limit take the start and end of the following block; "finished" is set and interrupt 26 goes up and down once. Whether the channel is on is not looked at. From memory to the SCSI chip it goes likewise, without filling up.

## SCSI control

First byte, kept as it was written: bit 1 resets the SCSI chip; bit 4 puts bit 26 in the interrupts that are up, and without it takes it away; the others do nothing. Second byte: kept.

## State for a move

Of the machine: the two controls, the mask and the interrupts; of the clock chip, the 32 bytes, state, control, and where the talk is; of the SCSI, the two bytes. Ours keeps the DMA channels too.
