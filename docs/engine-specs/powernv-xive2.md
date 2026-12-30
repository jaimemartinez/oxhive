# The interrupts of powernv10 (XIVE, second generation)

One controller for each chip of [powernv-machine.md](powernv-machine.md). Read, not seen running. What is the same as before is in [pseries-xive.md](pseries-xive.md) (P and Q, the pages of a source, the rings) and [powernv-xive.md](powernv-xive.md) (tables in memory). Bits from the high one, of 64 in registers and of 32 in the words of a table. Everything a guest writes here is measured before it is used: [LIMITS.md](LIMITS.md).

Public: *OPAL XIVE* in the documentation of skiboot, and the Power ISA.

## Where things are

| | Address, first chip | Size | Register that opens it |
|---|---|---|---|
| Controller | 0x6030200000000 | 0x2000000 | 0x040 |
| Rings of the one that looks | 0x6030203180000 | 0x40000 | 0x048 |
| Pages of the sources | 0x6050000000000 | 0x10000000000 | 0x050 |
| Pages of the queues | 0x6060000000000 | 0x20000000000 | 0x058 |
| Receivers and groups | 0x6040000000000 | 0x10000000000 | 0x060 |
| Crowds | 0x6030208000000 | 0x8000000 | 0x068 |

Closed until the firmware opens them. In each register: bit 0 opens, bit 1 pages of 64 KiB (or 4), the rest the address; in the last four the address is in bits 8–39 and the size is 2^(N+24), N in 59–63. A reset: pages of 64 KiB.

The controller has 512 pages: 0 general registers, 1 those of sources and queues, 2 those of receivers, 3 those of threads, 4 notices, 6 and 7 waits, 8 and 9 lines (nothing), 256 to 383 the rings of each of the 128 threads of the chip. The registers are of 8 bytes. By the service bus, at 0x2010800, the same four pages of registers, 0x100 of them each, at offset / 8. Tree: `xive@2010800`, `ibm,power10-xive-x`, `reg` the base and 0x400.

A register that is not here is ignored; it reads 0 in pages 0 and 1, all ones in 2 and 3.

## General registers (page 0)

| | |
|---|---|
| 0x010 | What it can do: 0x2000120076F000FC. Only read |
| 0x018 | How it works: 0x0030000033000000, and the number of the chip in 17–23 |
| 0x070, 0x078 | A table of places. Bit 0 goes on after each one; 12–15 which (0 sources, 2 queues, 3 receivers and groups, 5 crowds; another, nothing); 28–31 the place. 0x078 gives it. Kept |
| 0x080 | Reads 0xFFFFFFFF00000000 |
| 0x090, 0x1A8 | Written without effect |
| 0x0A0 | Reads bit 45 |

In 0x018: 14–15, 1 threads of 8 bits and otherwise 7; 16, the number of the block is that of 17–23 and not that of the chip; 24, the ring of the system as in the first generation; 38, receivers are saved and brought back.

The registers that open the rooms, 0x070 and 0x078 read 0.

## Tables

Of 16 blocks each: 0 states of the sources, 1 sources (8 bytes), 2 queues (32), 3 receivers (32), 4 groups (32), 5 crowds (32), 6 the controller, 7 waits (512), 8 overflow, which has only 7 blocks. Given in page 1 or in page 2, the same in both: 0x000 says which, 12–15 the table and 28–31 the block; 0x008 gives it. The value is as in powernv9 (kind in 0–1, address in 8–51, two steps in 56, size in 59–63) and needs no leave for the two steps. An address of 0, a table over 8, a block that is not there, another kind or an address that is not a multiple of the size: nothing changes.

Kind 3: the table is in the controller whose room of that kind begins at the address; if none does, there is no entry. Following from one to another ends when it comes back to one that was already looked at.

The number of a group is shifted to the right by what bits 32–35 of register 0x450 of page 2 say, that of a crowd by 36–39; over 8 counts as 0.

Table 0 given in one step: the pages of the sources are 4 for each byte; table 2: as many queues as entries. Never more than there is room for: 0x800000 sources, 0x1000000 queues. In two steps, all of the room.

## Entries

**A source** (8 bytes): 0 valid; 4–7 and 8–31 its queue; 32 masked; 33–63 the number for the guest.

**A queue:**

| Word | |
|---|---|
| 0 | 0 valid, 5 it writes in memory, 6 it always tells, 7 it only escalates, 8 it is kept if nobody takes it, 9 P, 10 it always escalates, 11 it escalates, 12 A, 13 N |
| 1 | 0–1 P and Q of the notice, 2–3 those of the escalation, 8 the turn has changed, 9 the turn, 10–31 the place |
| 2, 3 | Address: 8–31 of word 2, and 0–24 of word 3. 27 small: units of 128 bytes; 28–31 size, 2^N of 4 KiB, or of 128 bytes |
| 4, 5 | Where it escalates: block 4–7, number 8–31, and in word 5, 1–31, the number for the guest |
| 6 | 0 the kind, 1 a group, 2 a crowd, 4–7 and 8–31 who |
| 7 | Kind 0: 8–15 the priority. Kind 1: 4–31 the process |

Sizes: small up to 4, the rest up to 12. A larger one: the queue is not written and nobody is told. A crowd that is not a group is not valid: nothing.

**A receiver:**

| Word | |
|---|---|
| 0 | 0 valid, 7 the hardware saves it, 8 to 10 whether LSMFB, LGS and T are saved, 25 N, 26–31 its first group |
| 1 | 13 it is in a thread, 14–15 in which ring, 16 the thread is valid, 17–31 which |
| 2 | 0–7 CPPR, 8–15 IPB, 16–23 LSMFB, 27 T, 28–31 LGS |
| 5 | 4–7 and 8–31 its queue |
| 6, 7 | Address of its report: 4–31 of word 6 and 0–23 of word 7, × 256 |

**A group or a crowd:** word 0: 0 valid, 26–31 the next one. From word 2, eight counters of 24 bits, one for each priority. They stop at 0xFFFFFF and at 0.

## An event

1. The source: not valid or masked, nothing. It has its queue and number.
2. The queue: not valid, nothing. If it writes, the four bytes are the turn in the high bit and the number; the place goes on, and at the end the turn changes and bit 8 is set. If it only escalates, go to 6.
3. If it does not always tell, its P and Q say whether somebody is told.
4. Who. Kind 0, the rings in the order physical, pool, system, by block and number. Kind 1, the system and the process of the user's ring. In a group, some low bits are not looked at: as many as the ones the number ends with, plus one; in a crowd, the same in the block, where three bits count as four. Threads with LGS 0 are not of any group.
5. One that is found and has no better priority is told. In a group, one with a better priority notes the event's in LSMFB, if it is better than what is there.
6. Nobody took it and it is kept. One receiver: the bit of the priority in its IPB, and in a thread if it came meanwhile. A group: 1 more in its counter; if it was 0, all of its threads note the priority in LSMFB. It ends here, unless it always escalates. If it escalates: by the P and Q of the escalation, unless it always does, and with where it says: a source again if N is 0, a queue if it is 1.

An escalation, and a chain of groups, that comes back to where it has been ends there. Ours follows each queue and each group once.

**Looking for the best of the groups.** From the receiver's first group: priorities from 0, and in each one, all of the chain. The level of six bits says the next group: two for the crowd (1, 2 and 3 are 2, 4 and 16) and four for the group. Its number is that of the receiver with those low bits put as ones but for the highest of them, which is 0.

## The rings

As in the first generation with these changes.

- LSMFB (byte 3), LGS (byte 5) and T are new. A thread's own number as a receiver is its block, and in the number a 1 followed by the 7 or 8 bits of the thread.
- **CPPR.** Over 7 counts as 0xFF. PIPR is made again from IPB, and never over CPPR; that of the physical ring counts with that of the pool. If LGS is not 0 and LSMFB is better than PIPR and than CPPR, the groups are looked through: 1 is taken from the counter that is found, PIPR is its priority, and the level goes with the notice.
- **Taking a ring out.** It and those under it are not valid any more and their lines go down. With bit 38 of 0x018 and bit 1 of the word of the ring, if the receiver is saved by the hardware and is in this very thread: IPB, CPPR and, when it says so, LSMFB, LGS and T go to its word 2, and it is in no thread.
- **Putting a ring in.** Under the same conditions: CPPR, LSMFB, LGS and T come from word 2, and word 1 says this thread. IPB comes always, and it is left at 0 in the table. Then what is waiting is told.
- **Taking out to memory.** The report is written at its address + 0x80, of the receiver of the thread. In the form of the first generation, 16 bytes: NSR, CPPR and IPB of the physical, IPB of the pool, the answer to the system, LGS of the physical, 0xFF, the bits that say which rings are valid; then NSR, CPPR, IPB and LGS of the system, and the word of the user. In that of the second, the 64 bytes of the rings, with 12 to 15 as ones. If it cannot be written, it is not written, and the guest is told nothing.

## The room of receivers, groups and crowds

Receivers and groups: even pages the receiver page / 2, odd ones its group. Crowds: a page each. The low 12 bits of the address: 52–53 what to do, 0 add, 1 take away, 2 and 3 only look; 57–59 the priority. By reads of 2 bytes, for 1, or writes of 1 byte, which say how many. The answer is what there was: the counter, or for a receiver whether its bit was set. Another size, or an entry that is not there: all ones and no change.

## The pages of the queues

Even, P and Q of the notice; odd, of the escalation. Reading: 0 to 0x7FF it ends, 0x800 to 0xBFF what there is, from 0xC00 it sets 0 to 3, one for each 0x100. Writing: 0 to 0x3FF an event, 0x400 to 0x7FF it ends, 0x800 to 0xBFF an event put in by hand, which the odd ones do not have.

## Registers of sources and queues (page 1) and of receivers (page 2)

| Page 1 | |
|---|---|
| 0x010, 0x018, 0x0B8–0x0E8, 0x240, 0x440 | Kept. 0x010 reads without bit 0 |
| 0x200, 0x300, 0x400 | Bit 0 is set by writing 0x208, 0x308, 0x408, and reading takes it away: it is done |
| 0x210, 0x310, 0x410 | The same, and a byte in memory says so: below, 9, 0x0A and 8 |
| 0x420 | Reads bits 0–6: all is up to date |
| 0x430 | Asks for a window |
| 0x500 + 0x40 × window | Which queue: 28–31, 40–63. Its four words of 64 bits from 0x520 |

| Page 2 | |
|---|---|
| 0x010, 0x018, 0x450 | Kept. 0x010 reads without bit 0 |
| 0x400, 0x408, 0x410 | As above; the byte is 0x18 |
| 0x430, 0x500, 0x520 | As above, for what bits 26–27 say: 0 receivers, 2 groups, 3 crowds. 1 is nothing: no entry is read or stored |

**Windows.** Four. Which ones are given is in bits 32–35 of 0x440 in page 1 and in 0–3 of 0x450 in page 2; after a reset the last three bits are set. Reading 0x430 gives the lowest number of one that is free and can be given, the highest bit being window 0, and it is taken; none, 0xFF. Reading which entry it is of (0x500...) frees it, and reads without bits 0 and 8. Reading its first word brings the whole entry, in page 1 with bit 8 of word 1 at 0; writing the first word stores it. An entry that is not there reads 0.

## Threads (page 3)

0x000 and 0x020, a bit for each thread that is on, by the low 6 bits of its number: the first register for the first 64, the other for the rest; 0x10 more sets, 0x18 more clears, and those read the same. 0x140 is kept. A thread that is not on is not found. The pages of the rings of a thread are as its own with all leave; one that does not exist reads all ones.

## Notices and waits

Page 4, only written, 8 bytes: bit 0 for a queue, not taken; bit 1, P and Q were looked at; 32–35 and 36–63 the source.

Pages 6 and 7, only written: 0, 0x80, 0x100, 0x180, 0x200, 0x280, 0x300 are queues 0 to 6; 0x800, 0x880, 0x900, 0x980, 0xA00, 0xA80 are 0x10 to 0x15. Ours has nothing waiting, so page 6 does nothing. Page 7 writes a byte 0xFF in memory: table 7, block the chip of the thread that asks, entry its thread, at 32 × the chip of the controller + that number. An address that is not there: nothing is written.

## What to try

Each limit of LIMITS.md, and besides: every size of a queue, small and not; a type of window 1; an escalation to itself, and of two that point at each other; a group that says itself as the next; two controllers whose tables send to each other; a report and a byte of a wait at an address with no memory.
