# The interrupts of powernv9 (XIVE)

One controller for each chip of [powernv-machine.md](powernv-machine.md). Read, not seen running. The states P and Q, the pages of a source, the tables, how an event goes and the rings are those of [pseries-xive.md](pseries-xive.md); here is what the chip puts around them. Bits from the high one of 64.

Public: *OPAL XIVE* in the documentation of skiboot.

## Where things are

Everything is closed until the firmware says where it goes. The registers can also be reached by the service bus: the register at offset X is there at X / 8 from the base, 0x300 of them. Tree: `xive@5013000`, `ibm,power9-xive-x`, `reg` the base and 0x300.

| Register | Opens (bit 0) |
|---|---|
| 0x080 | The controller, 8 pages, of 64 KiB with bit 1 or of 4: 0 the registers, 1 notices, 2 and 3 lines (nothing), 4–7 the rings of another processor |
| 0x090, 0x0A0 | The rings of the one that looks, 4 pages, bit 1 as above. Only from chip 0; the others keep it |
| 0x0B0, size 0x0B8 (26–38) | The receivers |
| 0x0C0, size 0x0C8 (21–37) | The sources and the queues |

The size is the complement of the mask, plus 1. In 0x100, bits 5 and 6 put pages of 64 KiB in the receivers and in the sources. A reset: pages of 4 KiB and the parts of the sources closed.

**Registers.** Of 8 bytes. One that is not here is ignored and reads 0.

| | |
|---|---|
| 0x050, 0x400, 0x408, 0x420–0x438, 0x480, 0x4B8, 0x718, 0x800, 0x840–0x868, 0x890, 0x8B8, 0x918, 0x998, 0xA20 | Kept |
| 0x058 | Reads 0xFFFFFF0000000000 |
| 0x118, 0x1A8 | Written without effect; read 0 |
| 0x400 | Bit 9: the number of the block is in 12–15, and not that of the chip |
| 0x440, 0x460 | Which threads are on, a bit for each one, by the low 6 bits of its number: the first register for 0 to 63, the other for the next. 8 more sets, 0x10 more clears; those read the same |
| 0x920 | Reads bits 32–36: all is up to date |
| 0xA20 | Bit 44 or 45: a source can end with a store |
| 0x4B0, 0x710, 0x8B0, 0x910, 0x990 | Kept; read without bit 0: it is done |

A thread that is not on is not found when a receiver is looked for.

## The tables

They are in memory. 0x808 says which, 13–15 the table (0 sources, 1 their states, 2 queues, 3 receivers, 4 overflow) and 27–31 the block (16, and 32 of receivers, 6 of overflow); 0x810 gives it. The pair 0x488 and 0x490 is taken and changes nothing.

What is given: bits 0–1, 2 it is of here, 3 it is in another controller; 4–51 the address; 56 in two steps; 59–63 size, 2^(N+12). Address 0, another kind, or an address that is not a multiple of the size: nothing changes. In two steps, bit 32 of 0x800 has to be set, and the size is 4 KiB, 64 KiB, 2 MiB or 16 MiB. It can be given again.

An entry of a source is 8 bytes, of a queue 32, of a receiver 64. In two steps the address is of a list of pages, each one said in the same way, all of the same size as the first. Out of the size, or a page that is not there: there is no entry. In another controller, only of receivers: 8 bytes are read there, at the address plus number × page, and they are the address of the entry.

The states of the sources are not looked at in memory: the controller has its own. The size of table 1, four sources for each byte, says how many there are, and that of table 2 how many queues have pages.

**By registers.** 0x928, which queue: 28–31 block, 40–63 number; its four words of 64 bits in 0x930 to 0x948. 0x738, which receiver: 27–31 and 45–63; its eight in 0x740 to 0x778. Reading the first word brings the whole entry; writing the first word, after the others, stores it. Reading 0x928 or 0x738 gives all ones but bits 0 and 8, and that stays in it.

## The room of the sources and queues

Cut in 64 equal pieces. 0x0F0 chooses a table and its place: bit 0 goes on after each one, 12–15 the table (bit 15 that of the pieces; 12 blocks, 13 moves, 14 receivers, kept), 26–31 the place. 0x0F8 gives it: bits 0–1, 1 sources, 2 queues. The pieces of sources, one after another, are the pages of the sources, and so the ones of queues. Whatever is in no piece reads all ones. By 8 bytes.

## The room of the receivers

A read of 8 bytes gives the address in memory of the entry, by its page. Writes do nothing.

## Notices

Page 1 of the controller, only written, 8 bytes, high one first; reading gives all ones.

- 0 to 0x7FF: bits 0 a queue, 1 P and Q were looked at. Without bit 0, the source of bits 32–35 block and 36–63 number has an event; one that is not there, nothing. With it, bits 4–7 and 8–31 are the queue and 33–63 the number for the guest: it goes on from the queue.
- 0x800 to 0xFFF: nothing to do.

A queue whose table is in another controller: the entry of the source with bits 0 and 1 set is written in the address of that table.

An event of a source of here has the number of the block before its own.

## The rings

Pages 4 to 7 of the controller are the four pages of the rings of the thread in 0x420: bit 0 valid, 9–15 the number in the chip. Without it, or if it is not there: writes do nothing, reads give all ones.

`info pic`: `XIVE[C] #B Source`, the sources; `EAT`, those not masked; `ENDT`, the queues; `END Escalation EAT`; `NVTT`, the receivers. A table with pages that are not there is passed over, and it ends.
