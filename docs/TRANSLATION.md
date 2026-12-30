# Translation: how a program of another processor runs, and why it should be faster than in QEMU

For the machines whose processor is not that of the node, and for programs of Linux of another architecture (`oxhive-engine-user`), which is how 5,875 of the tests of QEMU run. Being faster than QEMU here is one of the four requirements
of [ENGINE.md](ENGINE.md), and the only one without a known way to the end. So each idea of this page has its measure beside it, and one that does not win is taken out.

What is done and what is not is said at the end. A figure without a measure is not in this page.

## The way of an instruction

`oxhive-engine-cpu-NAME` reads the guest's instructions, from a table, and says what they do in a small language (`ir.rs`). `oxhive-engine-translate` turns a **region**, that is, all the blocks that are reached from an address without a
call or an indirect jump, up to a limit, into instructions of the node. Nothing is interpreted.

## What should make it faster

| | What QEMU does | What this does | Measured with |
|---|---|---|---|
| **1. Pieces longer than a block** | One basic block; the next one is reached by a jump, and nothing is known of it | A region with its loops inside. What a loop needs is known in the whole loop | `loop`, `sort`, `switch` |
| **2. Registers kept between pieces** | The guest's registers are written to memory at the end of each block, and before each access to memory, and read again | Each architecture says which of its registers live always in a register of the node, **the same in every region**: 11 whole ones and 13 of vectors. Going from one region to another moves nothing. Each fault finds them where they are | `call` (many short functions) and all the others |
| **3. Flags** | Their operands are kept, and worked out when read | Most processors give the flags of a sum as that of the node does. They stay **in the flags of the node** while nothing destroys them; what does not need them is written with instructions that do not touch them; they are saved only if somebody can still see them | `loop`, `sort`, `hash` |
| **4. Memory of the guest** | A base added to each address; in a machine, a table looked up by program for each access | In a program, the address of the guest is that of the node: one instruction, with the whole way of addressing of the guest folded in it. In a machine, later, the tables of the node: a process whose addresses are those of the guest, and a fault when something is missing | `memory` |
| **5. Direct jumps** | The jump is written over in the code | The jump goes through a word of a page that is never executed. Changing it never touches code, so it needs no stop. Returns and calls by pointer look in a table of the thread, in the code itself and without a call | `call`, `switch` |
| **6. Nothing asks whether to stop** | Each block begins by looking at a number, to know whether somebody wants it to stop | A signal finds the thread where it is, and goes forward by single steps of the node until the next whole instruction of the guest. It costs microseconds, and only when there is a signal | `loop` |
| **7. Floating point and vectors** | Mostly by program, exact | By the node, with its rounding and its flags, which are read only when the guest reads them. The odd cases go to the exact program (`oxhive-engine-float`) | `point`, `vector`, `text` |
| **8. Translating ahead.** Not done | No | A region that is translated names those that it jumps to: other threads can have them ready | `start`, and the first letter of a big program |
| **9. Kept between starts.** Not done | No | The regions, with the sum of the bytes that they came from. The file is the same as a program: only its owner may write it, and it is not trusted if it is not so | The same, the second time |
| **10. Again, with time.** Not done | No | A region that runs often is translated again with what is known by then: the way that it takes, and registers of its own | All |

`packaging/engine/translated.sh` measures: each program with QEMU of Debian, with ours and, if it can, by the node itself, by turns in the same computer, and gives the middle one and the spread. The figures are in the table at the end.

## What has to stay right

**Exact faults.** An instruction of the guest that fails has to leave everything as it was before it. The rule for who writes an architecture: *in each instruction, what can fail goes first and what changes registers or flags goes after*. The
node's own fault says the address and the reason. As the registers are always in the same place, the place of the fault gives the instruction (a table of each region) and that is all that is needed: nothing is written beforehand, and an
access has no cost for it. The table also says where the flags are at that point.

**Signals.** One that arrives in the middle of a region is as above. In a function of ours, it waits until that ends. Just before a call to the system, the few instructions between looking and calling are known by their address: if the signal comes there the
call is not begun.

**The handler of signals takes no lock, asks for no memory and writes nothing**, because it may have stopped its thread with any lock in its hand. The table of places of the code (`places.rs`) is read without one and never moves. A write to a page that is watched only takes the thread out: what has
to be thrown away, and the permission that has to be given back, are done after, where any thread may wait. A fault of this program itself is told by a call to the system, not by the output of Rust.

**Code that changes.** The pages from which something was translated are kept without permission to write. A write to them fails, exactly at its instruction; the thread comes out, the regions of that page are thrown away, the permission is given back, and that one instruction is
translated by itself and done, without watching its page: so one that writes in its own page goes forward. A page that is changed over and over is slow: to leave it without protection and compare its bytes is not done.

**Order of memory between processors.** The node with x86 already keeps more order than ARM asks for: ordinary accesses need nothing; an exclusive release, that must not be passed by a later acquire, is written with an instruction that waits
(`xchg`). The other way, x86 over ARM64, each read is one with acquire (`ldapr`) and each write one with release (`stlr`), or barriers where the node lacks them; that is what costs most there and it has no cure in a program with threads. A program with a single thread does not need them until it makes the
second one, and then what is translated is thrown away. Atomic operations are those of the node. The pairs of ARM (load exclusive, store exclusive) compare the value: another thread that writes the same value again is not seen, as in QEMU.

**Plugins.** They are told of a "block" and its instructions, and count each one. With a plugin a region is told block by block as it is built, and what the plugin asks for goes in the region at its place, as operations of the language: an addition to a board is three instructions of the node, and
a call saves only what that call may see. Without a plugin there is nothing of it in the code. Taking a plugin away throws all regions away and waits until nobody runs them.

**Generated code cannot be written.** The code lives in a file without a name. It is mapped once, to be read and executed; **there is no mapping that can write it**. The translator writes by a call to the system (`pwrite`), and what changes later (the jumps) is data, in pages that cannot be executed. Only fresh, never executed places are written.

**Time to translate.** A region costs more than a block of QEMU, and part of it may never run. The translator goes through each one a fixed number of times, and it asks for no memory once it is warm. Short programs are measured too (`start`).

## What is not solved

- **Many registers.** ARM64 has 31, and 11 fit. The others are in memory, one access away. The cure is 10: a region with a loop chooses its own, and changes them at its door.
- **The last details of floating point** between different processors. Which NaN is given, and what is told of it, is that of the guest: where the node would choose another, it stops by itself and the instruction is done by hand, so ordinary numbers pay nothing or, in products with a sum, one comparison. What is left: a result that rounds up to the smallest ordinary number is told as tiny by ARM and not by x86.
- **A machine** and not a program: its tables of memory, its interrupts and its privileged instructions. The language and what is under it are the same.
- **Nodes with ARM64**: what writes for them is not begun. The language has nothing of x86 in it but its flags.

## The figures

Milliseconds, the middle one of five, on 2026-12-30, in a node with an AMD EPYC 7763, against `qemu-user` 10.0.13 of Debian 13. In other nodes (Xeon 6975P-C, EPYC 9V45) the order is the same and the numbers move by up to a half.

| | x86-64: node | ours | QEMU | times faster | ARM64: ours | QEMU | times faster |
|---|---|---|---|---|---|---|---|
| `start` | 2.1 | 9.1 | 15.1 | 1.7 | 7.8 | 14.3 | 1.8 |
| `loop` | 314.1 | 322.3 | 639.2 | 2.0 | 382.4 | 514.4 | 1.3 |
| `sort` | 248.1 | 279.5 | 578.6 | 2.1 | 283.0 | 607.5 | 2.1 |
| `call` | 102.2 | 180.6 | 1191.9 | 6.6 | 276.2 | 1344.7 | 4.9 |
| `hash` | 78.7 | 94.1 | 369.7 | 3.9 | 119.1 | 284.0 | 2.4 |
| `memory` | 150.2 | 163.0 | 429.1 | 2.6 | 154.7 | 184.1 | 1.2 |
| `point` | 75.5 | 98.2 | 1354.8 | 13.8 | 334.3 | 1457.8 | 4.4 |
| `vector` | 38.9 | 58.9 | 2395.1 | 40.7 | 96.6 | 2076.8 | 21.5 |
| `text` | 322.2 | 579.4 | 5100.3 | 8.8 | 756.8 | 7143.2 | 9.4 |
| `switch` | 201.7 | 625.7 | 2383.5 | 3.8 | 363.5 | 5629.6 | 15.5 |

The worst are the copies of ARM64 (`memory`) and what takes to begin (`start`). Compiling a program, or anything else that runs much new code, is not measured yet, and it is where a translator with large regions may lose.
