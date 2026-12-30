# Whole machines with a processor that is translated

Design. **Nothing of it is written yet.** What is common with programs is in [TRANSLATION.md](TRANSLATION.md); the border with the board of ARM is in `ARM-PROCESSOR.md`. The first goal is the kernel of Debian for ARM64 up to its login, on `virt` with a `cortex-a57`, beside QEMU on the same computer.

## Who does what

| `oxhive-engine-translate` | Each architecture (`oxhive-engine-cpu-NAME`) | The program that joins them |
|---|---|---|
| The table of known pages and the code that looks in it, what is slow, devices, code that changes, stopping the others | How its tables are walked, its levels, its registers, its exceptions, which interrupt counts | The machine: memory, the `Door`, the threads, `-accel tcg` |

## What an architecture gives

```rust
pub trait Machine: Guest {
    /// The page of `address` for this access, in the space `space` (see below). On `Err` the exception is noted in the state.
    /// `memory` reads and changes the tables of the guest, that are in physical addresses, and says if it could: that is another exception, of the same address.
    fn walk(&self, s: &mut State, memory: &dyn Physical, address: u64, space: Space, what: Access) -> Result<Page, ()>;
    /// A device or a hole refused the access, that was at this address of the guest: notes the exception.
    fn refused(&self, s: &mut State, address: u64, what: Access);
    /// The exception that was noted, or an interrupt: leaves in the state where it goes on.
    fn enter(&self, s: &mut State, why: Event);
    /// Whether one of the interrupts that are high counts now.
    fn wanted(&self, s: &State, high: u64) -> Option<Event>;
    /// All that changes what is translated from the same bytes: the level, the size of the registers... Up to 32 bits.
    fn way(&self, s: &State) -> u32;
}
pub struct Page { physical: u64, bits: u8, read: bool, write: bool, execute: bool, global: bool }
```

`Space` is a number of up to 3 bits for the table to use, for example the level with its permissions, and the number that the guest gives to each of its processes (ASID). What changes often (SUM of RISC-V, twice in each copy between the kernel and a program) is a space, and does not make anything be forgotten. Loads and stores say theirs when they are translated: `LDTR` of ARM and `MPRV` of RISC-V are only another number.

`Page`: with `bits` below 12 the access is good, but the page is not kept (protection of pieces smaller than a page). `write: false` is not for ever: the first write asks again, and there the architecture notes that the page was written. `global` is of all the processes.

To forget, also from `Guest::exact`: by address or all; of one process or of all; with the global ones or without them; or a whole space.

## Loads and stores

The operations of the language stay the same: whoever writes an architecture changes nothing in them. In a machine they are written so:

1. The page of the address chooses a place of the table of the thread. It has the page that can be read, the page that can be written, and what has to be added to have the address in this process.
2. The page of the **last** byte of the access is compared. So one that is not aligned costs nothing more, and one that crosses two pages is not equal and goes the slow way.
3. If it is equal, the access is done. If not, a call to the slow way, out of the way of the code, that keeps all registers. It walks, fills the place and does the access; or asks a device; or leaves the region with the exception, exact, by the same table of places as in programs.

That is what QEMU does as well, and by itself it wins nothing. What should make it faster, in the order in which it will be tried, each one measured alone:

- **A process that comes back finds its pages.** A thread keeps a table for each of the last spaces (8 to begin with), and the state points to that in use. Changing process is changing a pointer.
- **One look for several accesses.** In a region, accesses with the same base and small differences (the stack, the fields of a structure, pairs) look once, if all fall in the same page.
- **The tables of the node.** Where there is `/dev/kvm`, the translated code can run inside of a small machine of its own, whose tables of pages we write: an access is one instruction, as in programs. It should be the largest gain and the largest work; it comes after the login. The first way stays, for the nodes without KVM.

## Translated code

- A region is of one page of 4 KiB of the guest, and is kept by its **physical** address and its `way`. So two processes with the same library share it.
- An instruction that crosses two pages is in a region of its own, that is not kept: the second page may be another one the next time. If its second half cannot be read, the instruction is that of the first page and the address of the exception that of the second.
- A jump by a register to an address that looks like a part of an instruction is an exception with that address: only the translator says parts.
- Jumps in the same page are direct. Those to another page look in the table of the thread, that is of the space, like that of pages.
- A page with translated code is not marked as writable in any table of pages: the first write goes the slow way, that throws away what was translated of there. Devices that write do the same when they give the page back; ARM and RISC-V also say it themselves (`IC IVAU`, `FENCE.I`).

## Several processors

- A thread for each. What an instruction asks of the others (to forget pages, to forget code) is put in their list, they are taken out of the code with a signal, as in programs, and the barrier that the guest gives afterwards waits until they have done it.
- Order of memory: x86 already keeps more than ARM and RISC-V ask for, but that a store may be passed by a later load. The barriers that forbid it are `mfence` or an instruction with `lock`. The same as in programs.
- Exclusive accesses compare the value, by physical address. As in programs.
- An interrupt is a bit that any thread may put, and the signal that takes the processor out if it is running. The bits are looked at when it comes out, and when the guest unmasks them.
- `WFI` says that it sleeps, looks again, and sleeps.
- Memory that goes away stays until no thread uses it: each one holds its `Lent` until it has forgotten its pages.

## What has to stay right, and how it is tried

| | |
|---|---|
| The exception is of the right instruction, with its registers as they were before it | Small programs without a system: an access of each size and kind to a page that is missing, that cannot be written, and across two pages with the second one missing |
| A page that changes is not seen any more after the barrier, by any processor | Two processors: one changes the table and asks for it to be forgotten, the other reads without rest |
| Code that changes, also by another virtual address | The same page at two addresses: it is written by one and executed by the other |
| An instruction across two pages, with the second one missing, and with another one in each process | By hand, in both architectures that have them |
| A device sees each access once, with its size | A made-up device that writes down what it is asked |
| A signal of the node at any place | The same programs with a timer of the node each 100 microseconds |

Measured beside QEMU of Debian, by turns: from the start to the login, compiling in the guest, and the ten programs of TRANSLATION.md in the guest.

## In what order

1. The table of pages and the slow way, with a made-up architecture in the tests.
2. ARM64: its tables (4 KiB pages first), levels 0 and 1, exceptions, the registers of identity of the `cortex-a57`, the counter. Programs without a system.
3. The board `virt`: the kernel with a serial port, one processor; then four.
4. The first two gains. RISC-V can begin with its side when 1 is green.
5. Levels 2 and 3, pages of 16 and 64 KiB, `max`. The tables of the node.

## A debugger

Not written yet. Agreed on 30 December 2026 with who writes the server (`oxhive-engine-gdb`, its trait `Machine`); what the original does was read by who describes and is not measured yet.

- A breakpoint is by virtual address, in any process, and stops before the instruction. Nothing is written in the memory of the guest. When the list changes, with the processors stopped, what was translated is thrown away.
- To go on from an address with a breakpoint stops there at once, and does not do the instruction. A step does not look at breakpoints.
- A step is a region of one instruction, for each processor, because others may run meanwhile. If the instruction makes an exception, it stops before the first instruction of the handler. A step can leave interrupts out; not time, that is of the base.
- The page of a place that is watched goes by the slow way: the processor comes out, does that instruction alone, and stops after it. Accesses that read and write at once cannot go that way yet.
- Reading memory goes by the tables of the guest and leaves no exception. Over a device it is an access like any other, with what it changes there. It is refused if nobody is at some of it; a write that cannot be done whole leaves what it had written.
