# oxhive-engine-translate

Runs the instructions of another processor in this one. Why it is as it is, and what it is measured against, is in [docs/TRANSLATION.md](../../docs/TRANSLATION.md). Here is how an architecture is written.

| File | What is there |
|---|---|
| `src/ir.rs` | The language: what an instruction does, said with `Op`. `Build` writes it |
| `src/table.rs` | Finds an instruction of 32 bits in a table of patterns written as in the manuals |
| `src/x64/` | From the language to the code of a node with x86-64 |
| `src/engine.rs` | Regions, their jumps, what is thrown away when code changes, how all the threads come out |
| `src/places.rs` | Which instruction each place of the code is, for a handler: it is read without a lock |
| `src/signal.rs` | A fault or a signal in the middle of a region: which instruction it was, and its registers |
| `src/watch.rs` | For plugins: what is put in a block besides what the program does |

## An architecture

It is a crate `oxhive-engine-cpu-NAME` with a type that is a `Guest`. `oxhive-engine-cpu-arm64` is the one to look at for instructions of a fixed size, and `oxhive-engine-cpu-x86` for the others.

1. **Give a number to each register.** 0 to 60 are of 64 bits, 64 to 127 are vectors of 128. What is not a register of the manual but has to be kept (the address of a reservation, a state that changes what instructions mean) is one more.
2. **Say which ones live in the node** (`HOMES`): the 11 and 13 that programs use most, the first ones being the best places.
3. **Write the table**: a `row` for each group of instructions, with its pattern and the function that does it. The function reads its registers with `b.get`, says what is done, and writes them with `b.set`.
4. **What can fail goes first.** In each instruction, all that touches memory goes before any `set` and before what changes the flags. With that, faults are exact, and nothing else is needed for them.
5. **Flags are those of x86.** An architecture whose C is the opposite after a subtraction keeps it always turned (`Op::Carry`). One without flags, as MIPS or RISC-V, does not touch them.
6. **What is rare or long is a function in Rust** (`b.call`), that finds the registers in the state. It may not touch the memory of the guest: loads and stores are always of the language.
7. **An instruction that repeats** ends its block with a jump to itself. If it has to know that it is in the middle, it jumps to its address plus `INSIDE`.
8. **What the node does in another way only in rare cases** is done by the node, and those cases by hand: `Why::Exact` leaves the region at that instruction, and `Guest::exact` does it with the registers in the state. `Op::MustBe` asks for it when a number is zero, and `Op::Must` when a condition is not so; `BY_HAND` has to be true. A guest without flags says so in `Homes::flags`: then a comparison costs nothing but itself. With `POSITIVE`, what is not a number comes out of an operation without sign.
9. **For programs of Linux**, `oxhive-engine-user/src/arm64.rs` is all that an architecture has of its own there: its numbers of calls, its frame of signals, and its name.

## How it is proved

`packaging/engine/translated/right.sh OURS [THEIRS]` runs each program of that folder by itself, or with QEMU of Debian, and with ours, and shows what differs. `arm64.c` and `x86.c` have a line for each instruction, with many operands and the sum of all that it gives: a new architecture has one as those. If a line differs, it is run again alone and the first operands that give something else are shown.
