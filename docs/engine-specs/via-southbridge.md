# The south bridges of VIA: VT82C686B and VT8231

Behaviour only, in our own words. They are in `fuloong2e` ([mips-boards.md](mips-boards.md)) and in `amigaone` and `pegasos2` ([ppc-amiga.md](ppc-amiga.md)). Public documents: VIA "VT82C686B" and "VT8231" data sheets, "AC'97 Component Specification" 2.3, SigmaTel STAC9766 data sheet, ACPI. May be taken over, by its header: the IDE function. Common parts, elsewhere: the interrupt controllers 8259, the timer 8254, the DMA 8237, the clock (with 2000 as its first year), the serial and parallel ports, the floppy, the UHCI controller, the I2C bus of the PIIX4 kind, and the registers of ACPI.

One card with seven functions that cannot be added by hand. All of maker 0x1106.

| Function | What | Device | Revision | Class |
|---|---|---|---|---|
| 0 | bridge to ISA | 0x0686, or 0x8231 | 0x40, or 0x10 | 0x0601 |
| 1 | IDE, `via-ide` | 0x0571 | 0x06 | 0x0101 |
| 2, 3 | USB 1.1, `vt82c686b-usb-uhci` | 0x3038 | 0x01 | 0x0c03 |
| 4 | power | 0x3057, or 0x8235 | 0x40 | 0x0680 |
| 5 | sound, `via-ac97` | 0x3058 | 0x50 | 0x0401 |
| 6 | modem, `via-mc97`, only its configuration | 0x3068 | 0x30 | 0x0780 |

## Function 0

Configuration at reset; the rest of the places from 0x40 can be written and are kept.

| Place | VT82C686B | VT8231 |
|---|---|---|
| 0x04 | 0x000f, state 0x0200 | the same |
| 0x34 | 0xc0 | the same |
| others | 0x48 = 01, 0x4a = 04, 0x4f = 03, 0x50 = 2d, 0x59 = 04, 0x5a = 04, 0x5f = 04, 0x77 = 10 | 0x4c = 04, 0x58 = 40, 0x67 = 08, 0x6b = 01 |

Of the first 64 places only the order and the state (4 to 7) can be written.

The configuration of the super I/O chip is at the ports 0x3f0 and 0x3f1 while bit 1 of 0x85 (VT82C686B) or bit 2 of 0x50 (VT8231) is 1, over the floppy that is there too; closed at reset.

### Interrupts

Every function asks for an ISA interrupt, whose number is in its configuration, and the four PCI lines come in here too. The interrupt of the 8259 pair goes out of the chip to the processor or to the bridge.

| Source | Where its number is |
|---|---|
| line A | 0x55, high half |
| line B | 0x56, low half |
| line C | 0x56, high half |
| line D | 0x57, high half |
| functions 2, 3, 4, 5 | the interrupt line of its own configuration, 0x3c |
| function 1 | always 14 for the first channel and 15 for the second |

- 0 and 0xff mean none. 2, a number over 15, and over 14 for functions 2, 3 and 5, are not used, and are told to the log as a mistake of the guest.
- An ISA interrupt is up while any of the sources that are sent to it is up. If a source is sent elsewhere while it is up, it leaves the old one and goes up in the new one.

## Super I/O

An index at the first port and a datum at the second one. Reading the index 0 gives 0. Places that are only read take no writes; those that are not in the table but can be written are kept and told to the log.

| | VT82C686B | VT8231 |
|---|---|---|
| Number of the chip | 0xe0 = 0x3c | 0xf0 = 0x3c, 0xf1 = 0x01 |
| What is on | 0xe2, mask 0x1f, at reset 0x0f | 0xf2, mask 0x17, at reset 0x03 |
| Floppy, port | 0xe3, mask 0xfc, 0xfc | 0xf7, mask 0xfc, 0xfc |
| Parallel, port | 0xe6, 0xde | 0xf6, 0xde |
| First serial, port | 0xe7, mask 0xfe, 0xfe | 0xf4, mask 0xfe, 0xfe |
| Second serial, port | 0xe8, mask 0xfe, 0xbe | there is none |
| Only read | 0x00 to 0xdf, 0xe4, 0xe5, 0xe9 to 0xed, 0xf3, 0xf5, 0xf7, 0xf9 to 0xfb, 0xfd to 0xff | 0x00 to 0xdf, 0xe7 to 0xf1, 0xf5, 0xf8, 0xfd |

- A port is the value multiplied by 4.
- What is on: bits 0 and 1, the parallel port, off when both are 1; bit 2 the first serial port; bit 3 the second; bit 4 the floppy.
- The number of the chip can be written in the VT82C686B, not in the other.

## Function 1, IDE

Two channels with two drives each.

- Regions 0 to 3: the registers of each channel (8 ports) and its control (4). Region 4: direct access, 16 ports: for each channel its order at +0, its state at +2 and its table at +4; +1 and +3 read 0xff. The first four of each only by bytes: wider, a read gives all ones and a write does nothing.
- The way of working is the byte 0x09: at reset 0x8a, both channels at the ports of always (0x1f0 and 0x3f6, 0x170 and 0x376); bits 0 and 2, that can be written, send each one to its regions. In the first way the regions 0 to 3 read as 0, and region 4, if it was not given yet, as 0xcc01.
- At reset: 0x04 = 0x0081; 0x06 = 0x0280; 0x3c = 0x0e, that cannot be written; 0x40 = 0x0a090600; 0x44 = 0x00c00068; 0x48 = 0xa8a8a8a8; 0x4c = 0x000000ff; 0x50 = 0x07070707; 0x54 = 0x00000004; 0x60 and 0x68 = 0x00000200; 0xc0 = 0x00020001. 0x34 = 0xc0.
- Bit 7 of 0x70 and of 0x78 says whether the first and the second channel ask for an interrupt.

## Functions 2 and 3, USB

The ordinary UHCI with two ports, pin D, with 0x40 = 0x00001000, 0x80 = 0x00020001 and 0xc0 = 0x00002000. Its interrupt goes by the number in 0x3c and not by the pin.

## Function 4, power

- 0x48: where its 128 ports are, in bits 7 to 15; bit 0 reads 1. They are there while bit 7 of 0x41 is 1. In them: at 0 the events of ACPI, at 4 its control (S3 is not there; to turn off is the type 2), at 8 its timer. The others read 0.
- 0x90: where the 16 ports of the I2C bus are, in bits 4 to 15; bit 0 reads 1. They are there while bit 0 of 0xd2 is 1, of which only 4 bits are kept.
- A write to any of the four moves, opens or closes at once.
- Order of APM at the ports 0xb2 and 0xb3: only kept.
- The state is 0x0280. At reset all from 0x40 is 0, but for 0x48 and 0x90, that are 1, and all is closed.
- It asks for its interrupt (when it has a pin; it has none by itself) while an event of these is there and allowed: timer, global lock, power button, clock.

## Function 5, sound

One way out, to the sound of the host (option `audiodev`), and no way in.

Configuration: bit 0 of the order is the only one that can be written, and direct access is always allowed; state 0x0210; pin C; 0x40 = 1 (the codec is ready). Region 0, 256 ports; regions 1 and 2, 4 ports each, read 0 and are told to the log.

Region 0, little-endian:

| Port | Read | Write |
|---|---|---|
| 0x00 | state | bit 0 or 1 clears it; bits 0, 1 and 2 let it go on from a wait |
| 0x01 | bit 3 when it waits | control |
| 0x02 | kind | kind |
| 0x04 | the entry of the table in use | the table, from bit 1; it begins there |
| 0x0c | bytes left of the entry in use | |
| 0x80 | the last order to the codec | order to the codec |
| 0x84 | all states: bit 0 mark, 4 end, 8 stop, 12 active | |

State: bit 7 active, 6 waits, 3 it begins again by itself (bit 7 of the kind), 2 stop, 1 end of the table, 0 mark.

Kind: bit 7 begins again at the end of the table; bit 5 samples of 16 bits (with sign, little-endian; if not, 8 bits with sign); bit 4 two channels; bit 1 interrupt at the end; bit 0 interrupt at a mark.

Control: bit 7 begins; bit 6 ends, and forgets the entry in use; bit 3 waits, and without it one that waits goes on.

The table has entries of 8 bytes, little-endian: an address, and a length (24 bits) with bit 31 the last one, bit 30 a mark, bit 29 stop. When an entry is finished it goes to the next, and:

- the last one: the state of end; with bit 7 of the kind it goes back to the first and waits for the guest to clear the state; without it, it ends. If the kind asks for it, an interrupt.
- a mark: the state of mark, it waits, and an interrupt if the kind asks for it.
- stop: its state, and it waits.

The interrupt goes down when the guest clears the state that made it and no other that asks is left. An entry that cannot be read is told to the log and nothing sounds.

The order to the codec: bits 30 and 31 which one, and only 0 is there: for another nothing happens; bit 23 read; bits 16 to 22 which register; bits 0 to 15 the datum. Reading leaves the datum there with bit 25 (it is good) set.

Registers of the codec at reset:

| Register | Value | Write |
|---|---|---|
| 0x00 | 0x6a90 | any: all as at reset |
| 0x02 general volume | 0x8000 | mask 0x9f1f; bit 13 or 5 puts all ones in the left or right volume |
| 0x18 volume of the sound | 0x8808 | mask 0x9f1f |
| 0x04, 0x06 | 0x8000 | kept |
| 0x0c, 0x0e | 0x8008 | kept |
| 0x10, 0x12, 0x14, 0x16 | 0x8808 | kept |
| 0x1c | 0x8000 | kept |
| 0x26 | 0x000f | the high byte |
| 0x28 | 0x0a05 | |
| 0x2a | 0x0400 | bit 0; at 0 both speeds are 48,000 |
| 0x2c, 0x32 speeds | 48,000 | only with bit 0 of 0x2a: the nearest of 8,000, 11,025, 16,000, 22,050, 32,000, 44,100 and 48,000 |
| 0x7c, 0x7e | 0x8384, 0x7666 | |
| others | 0 | kept, and told to the log |

Volume: each side is (31 − V) of 31 for each of both registers, multiplied; bit 15 of either is silence.

## Function 6

Its order reads 0x0030 and its state 0x0200; pin C. No region.

## State that moves

All the configuration of the seven functions, the registers of the super I/O chip, which sources of interrupts are up, the ACPI registers, the I2C bus, and the sound with its codec and its place in the table. A reset puts all of it as at the start.

## Compared

Nothing measured: read only.
