# `pseries`: the interrupts of POWER9 and later (XIVE)

What a guest and a person see. Read, not seen running. Bits are numbered as PowerPC does, 0 the highest. The first half (states, tables, rings, delivery) is also that of `powernv9`.

Public: *Power ISA* 3.0 (external interrupts), *OPAL XIVE* in the documentation of skiboot, *XIVE interrupt controller* in that of Linux, and PAPR for the calls.

## The state of a source

Two bits, P and Q:

| | event | end of interrupt |
|---|---|---|
| 00 ready | becomes 10, and it goes on | stays, 0 |
| 10 sent | becomes 11 | becomes 00, 0 |
| 11 sent, another waits | stays | becomes 10, and it goes on, 1 |
| 01 off | stays | stays, 0 |

After a reset, 01. A line (LSI) also has whether it is up: going up gives an event only from 00, and never leaves 11; an end with the line still up is one more going up. Which ones are lines is not lost at a reset.

Each source has two pages of 64 KiB (from the base, number x 0x20000): the even one only sends, the odd one manages it. All is big endian, 1 to 8 bytes; it is the offset in 4 KiB that counts.

- Even page: any write is an event; a read, all ones.
- Odd page, read: 0 to 0x7ff end of interrupt, answers 1 if it was sent again; 0x800 to 0xbff the state; 0xc00, 0xd00, 0xe00, 0xf00 (256 bytes each) put 00, 01, 10, 11, and answer what there was.
- Odd page, write: 0 to 0x3ff an event; 0x400 to 0x7ff end of interrupt, only if the source has that ability (in `pseries` none has); 0x800 to 0xbff sends whatever the state; 0xc00 and on as in reading.

## The three tables

**Of a source** (64 bits): 0 valid; 4-7 block of the queue; 8-31 the queue; 32 masked; 33-63 the number that the guest gets.

**Of a queue** (8 words of 32 bits):

| Word | |
|---|---|
| 0 | 0 valid; 1 write in the queue; 2 notify always; 3 keep what could not be delivered; 5 escalate; 6 escalate always; 7 only escalate; 12-15 size (0 is 4 KiB, 4 is 64 KiB); 16 of the firmware |
| 1 | 0-1 PQ of the notice; 2-3 PQ of the escalation; 9 turn; 10-31 place |
| 2, 3 | address, 60 bits (from bit 4 of word 2) |
| 4, 5 | as the entry of a source: where it escalates |
| 6 | 8 kind; 9-12 block; 13-31 who receives |
| 7 | kind 0: 0 group, 8-15 priority. Kind 1: 1-31 number of a process |

**Of who receives**: word 0, bit 0 valid; word 4, bits 16-23 what waits.

## An event, step by step

1. The entry of the source. Not valid or masked: it is over.
2. The queue. Not valid: it is over.
3. If it writes: one word, big endian, turn in the highest bit and the number in the other 31, at address + 4 x place. The place goes on; at the end it goes back to 0 and the turn changes.
4. If it only escalates, to 8. Kind 0 with priority 0xff: it is over.
5. If it does not notify always, PQ of the notice is given an event: if it does not go on, it is over.
6. The processor that has that receiver in one of its rings, valid: physical first, then pool, then system; with kind 1, system with the same receiver and user with the same process. Two processors with the same: nobody gets it.
7. Found: the priority is noted there (below) and it is over. Not found and the queue keeps: the bit of the priority in what waits of the receiver.
8. If it escalates (always, or if PQ of the escalation, given an event, lets it): again from 2, with words 4 and 5.

## The rings of a processor

64 bytes, four rings of 16: user 0x00, system 0x10, pool 0x20, physical 0x30.

| Byte | | Byte | |
|---|---|---|---|
| 0 | what there is (NSR) | 5 | INC |
| 1 | current priority (CPPR) | 6 | AGE |
| 2 | what waits (IPB), one bit for each priority, 0 the highest bit | 7 | the best that waits (PIPR), 0xff if none |
| 3 | LSMFB | 8-11 | bit 0 valid, 8-31 who is there |
| 4 | ACK | | |

After a reset all is 0, but in the system LSMFB, ACK and AGE are 0xff, and PIPR 0xff in system and physical. CPPR 0: nothing goes in.

- **Something arrives** with a priority: its bit in IPB, PIPR anew. If PIPR is less than CPPR: NSR is 0x80 in the system; 0x40 for the pool and 0x80 for the physical, both in the physical ring, which also has their PIPR and CPPR; and the line of the processor goes up, that of the system, or that of the hypervisor for the other two.
- **CPPR is written**: more than 7 is 0xff. PIPR is worked out again (in the physical, the best of it and of a valid pool) and, if it is less, the same as above.
- **It is accepted** (read of 2 bytes): the line goes down. If NSR was not 0: CPPR takes PIPR, the bit of that priority leaves IPB (that of the pool, if it was of the pool), PIPR is worked out again and NSR is 0. The answer: the old NSR and the new CPPR.

It is seen in four pages of 64 KiB, the same for all the processors, each one seeing its own: 0 the hardware, 1 the hypervisor, 2 the system, 3 the user. What a page can do, those before it can too. Of the address count the page, and bits 0xc3f.

| Page | Offset | |
|---|---|---|
| 2 | 0x11, write 1 | CPPR of the system |
| 2 | 0x810, read 2 | accept, system |
| 2 | 0x812, write 1 | a priority arrives, system |
| 1 | 0x18, write 4 | put who is in the system ring; if valid, what waited for it is joined to IPB, and it is seen whether it goes in |
| 1 | 0x818, read 4 or 8 | take it out: it is no longer valid, the line goes down; answers what there was |
| 1 | 0x31, write 1 | CPPR of the physical |
| 1 | 0x38, write 1 and read 1 | the valid byte of the physical |
| 1 | 0x830, read 2 | accept, physical |
| 1 | 0x828, read 4 or 8 | take out the pool: answers it already without the valid bit |
| 1 | 0x838, read 1 | take out the physical: the same |

Another one from 0x800: a write does nothing, a read is all ones. Below it, reads and writes of 4 or 8 bytes in rings 0x10 to 0x30 reach the bytes themselves, if the page lets at least one; the others read 0. The bytes of each ring:

| Page | System | Pool | Physical |
|---|---|---|---|
| 0 | 0-5, 8-11; 7 only read | 2, 3, 5, 6, 8-11 | 0-3, 5, 8, 11-14; 7 only read |
| 1 | the same | 2, 3, 5, 6, 9-11 | 0-3, 5, 8, 11; 7 only read |
| 2 | 1; 0, 2-5 and 7 only read | none | none |
| 3 | none | none | none |

Anything else, and all the ring of the user: write nothing, read all ones.

## In `pseries`

One block, 0. The sources from 0x6010000000000, the pages of the queues after them, those of the processors in 0x6030203180000. They are there only while XIVE is the one that works; the pages of the queues, never.

Queue: number of the processor x 8 + priority. Receiver: 0x400 + number of the processor, always valid; at a reset it is put, valid, in the system ring. Priority 7 is of the hypervisor (`hv-prio`): the guest has 0 to 6.

After a reset, or the call that does it: each taken source valid and masked, the rest 0; each queue 0 but both Q at 1.

**Tree**, `interrupt-controller@` and the address of the page of the user: `device_type` `power-ivpe`; `compatible` `ibm,power-ivpe`; `reg` the page of the user and that of the system, 64 KiB each; `ibm,xive-eq-sizes` 16; `ibm,xive-lisn-ranges` 0 and how many processors; `interrupt-controller`; `#interrupt-cells` 2; `phandle` and `linux,phandle`. In the root, `ibm,plat-res-int-priorities`: 7 and 0xf8.

### The calls

Without XIVE agreed, all -2. A flag that is not in the table, -4. A source that is not there or not taken, -55. The priority is compared whole, 64 bits. R4 is the first argument, and the first result.

| Call | Arguments | Results and errors |
|---|---|---|
| 0x3a8 about a source | flags 0, source | flags (8 use 0x3c8, 4 a line, 2 one page for both, 1 end by writing); page to manage; page to send; 16. A line: 0xc, and both pages all ones |
| 0x3ac set a source | flags (2 with number, 1 masked), source, processor, priority, number | priority 0xff: valid, masked and nothing else, without looking at the rest. Reserved priority -57; no processor -56. Without flag 1, not masked; without flag 2 the number stays |
| 0x3b0 how is a source | flags 0, source | processor; priority, 0xff if masked; number |
| 0x3b4 about a queue | flags 0, processor, priority | its page (0x20000 each); power of its size, 0 without queue. Reserved -56, no processor -55 |
| 0x3b8 set a queue | flags (1 notify always), processor, priority, address, power of the size | 12, 16, 21 or 24, and 0 none; another -58. Address not a multiple of the size, or not whole in memory: -57. It begins with turn 1, place 0. The others as above |
| 0x3bc how is a queue | flags (1 also the place), processor, priority | flags (1 notify always and, if asked, turn in 2^62); address; power; place, 0 if not asked |
| 0x3c0, 0x3c4 line of report | | -2 |
| 0x3c8 pages of a source | flags (1 write), source, offset, value | what was read, all ones if written. It is the page to manage; offset out of it, -56 |
| 0x3cc wait for a source | flags 0, source | nothing to do |
| 0x3d0 reset | flags 0 | as above |

**`info pic`**: for each processor the four rings, then each taken source: number, `LSI` or `MSI`, P, Q and A (up), M if masked, its number; if not masked and with a valid queue, processor/priority, place/size, address, turn and the last six words.

**To move:** how many sources (they must be the same), their entries, their PQ and whether they are up, all the words of the queues, the 64 bytes of each processor.

**With KVM** the kernel does all of it, if it has the device: the calls that change something go to it too, its pages are put over ours, and what it cannot do is -1 with the reason in the errors.
