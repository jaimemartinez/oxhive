# oxhive-engine-ccw

The devices of `s390-ccw-virtio` that are behind a channel, and the interrupts of all of them.

| File | What is there |
| --- | --- |
| `subchannel.rs` | `Unit`, what is written for each device, and `Ccw<U>`, that gives it a subchannel |
| `program.rs` | The channel programs: how each word is read, checked and done |
| `css.rs` | What is of all: which interrupts wait, by class, and which subchannels have come or gone |
| `words.rs` | The bits of the words of the book |

## How a processor speaks with a subchannel

By `SPACE`, where each one has 128 bytes at `at(id)`; one that is not there answers nothing, which is condition 3 (its order register would say at least 0x100). The highest byte is the first one, as in the memory of its guest.

| From | |
|---|---|
| 0x00 | 96 bytes for the operand of the instruction: put there before the order, or read after it |
| 0x60 | Written: one of `order::`, that is done when the write returns. Read: 0x100 and the condition of the last one |
| 0x68 | Written: a notice for a queue, as the diagnose 0x500 gives it |

| Order | Before | After |
|---|---|---|
| `START` | the ORB | |
| `STORE` | | the SCHIB, 52 bytes |
| `MODIFY` | the SCHIB | |
| `TEST` | | the IRB, 96 bytes |
| `HALT`, `CLEAR`, `RESUME`, `CANCEL` | | |
| `COUNT` | the origin that `SCHM` gave, 8 bytes; only after a `START` or `RESUME` with condition 0, and with the measurement on | |
| `RESET` | | for each one of the path that `RCHP` says |

A processor does one instruction at a time on a subchannel: whoever runs them has to keep the others out from the first of these accesses to the last. Whether an operand is well formed is seen before by the instruction, with `words::orb_is_good` and `words::pmcw_is_good`.

A program that is long is not done whole in `START`: after some words it goes on by itself, so that a guest cannot stop its own machine.

## And with all of them

`Css` has at `isc * 8`, read as 8 bytes, the next interrupt of that class: subchannel, then parameter; 0 if there is none any more, and `ADAPTER` in the first half if it is of an adapter. Read once, it does not wait any more. Its lines out 0 to 7 are high while there is one of that class, and 8 while there is a report of a channel (CRW), that is read at 0x40. At 0x44 goes the number of sets that the guest turned on, less one.

`CHSC`, the order of the channels as a whole, is `chsc::ask`: who does the instruction gives it the page and writes its answer, and the sets that it says in `reg::SETS`.

Not made, and not hidden: Transport mode and modified indirect addresses end in a program check, as in the original.
