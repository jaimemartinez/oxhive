# What a guest gives is measured first

For every part of the engine, whatever its page says.

**An address, a place, a length or a number that the guest gives is compared with the size of what it reaches before it is used.** The registers it writes, what its descriptors say in memory, the orders to a service processor and what comes from the disk or the network are all given by the guest.

1. **First the whole range, then the first byte.** Beginning and length are both looked at, and the sum is made so that it cannot go round: length first, and then beginning against size less length. Units too: a block of 4 KiB is multiplied in a type that holds the result.
2. **What is compared is the size of this one**, not the largest there can be. If a small and a large model share the registers, each has its own limit; if the size changes while it runs, the size of now.
3. **Two that are added are looked at after adding.** A base that the guest writes plus a number of ours, as the pins of a bridge after the base of its interrupts.
4. **All of an order or nothing.** If a part is outside, nothing of it is done, and the answer is the error that the device has. Where it has none: a write does nothing, a read gives what the page says for what is not there, and the machine goes on.
5. **No guest ends the engine.** No `panic`, no index that can fail, no assertion reached by what it gives. What cannot happen is an error with a name.
6. **Shifts and sizes have an end.** A shift is less than the width of its type. A size of 0 is said. Nothing is reserved by a length of the guest without a limit first.
7. **All that goes round ends.** A list or a program in memory that points at itself has a most of turns, and each turn goes forward.

## A test for each limit

In ours, with the part itself, no need of a guest. For each number that the guest gives and each size of model:

| It gives | What has to be |
|---|---|
| The last one that fits | It is done, up to the last byte |
| One more | Nothing changes, inside nor beside; the error of the page |
| Begins inside and ends outside | The same: no part is done |
| The highest of its register, in both beginning and length | The same, and nothing goes round |
| Length 0 | What the page says |

What is beside is filled with a known value before and looked at after. Two that every writer of these parts has to have:

- **Flash of a service processor**: read, write, erase and the window, each with the table, on the smallest flash of the board and on the largest.
- **Pins and messages of a bridge**: each base that can be written, on each size of bridge; with a base outside, a pin that goes up and down gives nothing, and with a good one again it works.

A fuzzer goes over the same doors afterwards; it does not take the place of these.
