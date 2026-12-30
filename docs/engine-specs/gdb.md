# The debugger's door

What GDB finds when it joins a machine (`-gdb`, `-s`), and what is the same for a program ([linux-user.md](linux-user.md) has what is only of programs). Read, not seen running.

Public: GDB's manual, "Remote Protocol", "Host I/O Packets", "File-I/O Remote Protocol Extension" and "Target Descriptions". Here is only what is chosen.

## Opening it

`-gdb PLACE` takes what `-chardev` does, and `-s` is `tcp::1234`; `gdbserver [PLACE]` in the human monitor does it while running, closes the one that there was, and with `none` leaves only that. A `tcp:` gets `server=on,wait=off,nodelay=on`. **Ours listens only on this computer when no address is given**, because whoever joins can do all with the guest.

Errors: `gdbstub: meaningless to attach gdb to a machine without any CPU.`, `gdbstub: current accelerator doesn't support guest debugging`, `gdbstub: missing connection string`, `gdbstub: couldn't create chardev`. With `stdio`, Ctrl-C stops the machine instead of ending us.

**When somebody joins, the machine stops** (state `paused`), with the first process joined and the others not. If it goes away without a word, the machine stays as it was.

## Processors

They are threads, numbered from 1. They are grouped in processes: one for each cluster of the board (its number + 1), and one more after the last for those of none, which in most machines is process 1 and the only one. Without `multiprocess+` from GDB a thread is written `01`; with it, `p01.01`: hexadecimal, two digits at least.

`qfThreadInfo` gives one, and each `qsThreadInfo` the next, only of the processes that are joined; `l` at the end. `qC` gives the first of the process, not the chosen one. `qThreadExtraInfo` gives, in hexadecimal, `CPU#0 [running]` or `CPU#0 [halted ]`; with several processes, `MODEL NAME [running]`.

## Packets

Up to 4,096 bytes. A bad sum gets `-` and is dropped; a good one `+` and is done. What comes repeated with `*` is undone. One of ours stays until `+` comes: with `-` it is sent again, and a new `$` counts as `+`. What is not known gets an empty packet; what is ill made `E22`.

**While the machine runs, any byte stops it**, and only 0x03 is answered with the stop: a stop is only told if something that waits for it was asked (`?`, `c`, `C`, `s`, `vCont`, `b`, `vAttach`, 0x03), and once.

| | |
|---|---|
| `qSupported` | `PacketSize=1000`; `qXfer:features:read+` if the architecture has a description; `ReverseStep+;ReverseContinue+` when a recording is being played; `vContSupported+;multiprocess+`; and what the architecture adds |
| `?` | `T05thread:N;`, and **all breakpoints are taken out** |
| `!` | `OK` |
| `g`, `G` | The registers of the main part; `G` takes what has come, though it is less |
| `p`, `P` | One, by its number; of one that is not there, `E14`; `P` always `OK` |
| `m`, `M` | By the address that the processor chosen sees; `E14` if it cannot. The most that is read is 2,048 bytes; `M` with fewer digits than it says is `E22` |
| `Z`, `z` 0–4 | Of program, of hardware, of writing, of reading, of both. What the accelerator does not have is an empty packet. They are for all the processors |
| `c`, `s` with an address | Goes on from there |
| `C` | The signal: 2 and 5 are known; another is none |
| `vCont?` | `vCont;c;C;s;S` |
| `vCont` | Each processor does the first that names it; one that nobody names stays stopped while the others go on. Without a thread, all of them |
| `Hc`, `Hg` | Which one goes on and which one is looked at; "all" is `OK` and changes nothing |
| `T` | `OK` if that thread is there, or `E22` |
| `vAttach;N` | Joins that process: `T05thread:…;` |
| `D`, `D;N` | Leaves it, and its breakpoints go. With none left, the machine goes on |
| `k`, `vKill` | Ends us, with number 0, after saying `QEMU: Terminated via GDBstub` |
| `qAttached` | `1` |
| `bs`, `bc` | One back, or back to the last breakpoint, only with a recording: if not, `E22` |
| `qRcmd,HEX` | An order to the human monitor. What it says comes as `O` and hexadecimal; then `OK` |
| `qXfer:features:read:NAME:FROM,HOW` | `m` and a piece, `l` and the last, at most 2,045 bytes; `E00` if it is not there. `target.xml` has the architecture and, one by one, the parts that this processor has |
| `qqemu.sstepbits` | `ENABLE=1,NOIRQ=2,NOTIMER=4`, without what the accelerator does not have |
| `qqemu.sstep`, `Qqemu.sstep=N` | How a step is made; at the start with all: neither interrupts nor time while one instruction is done. A bit that is not there, `E22` |
| `qqemu.PhyMemMode`, `Qqemu.PhyMemMode:N` | 1: the addresses of `m` and `M` are physical |
| `qqemu.Supported` | `sstepbits;sstep;PhyMemMode` |

## Steps, breakpoints and memory, more closely

**A step whose instruction makes an exception** stops with the exception already taken: at the first instruction of its handler, which is not done yet, with `T05`. An interrupt that enters while a step is made (only if NOIRQ was taken off) ends the step in the same way: at the first instruction of its handler, not done.

**A processor that goes on (`c`) from an address with a breakpoint stops there at once**, with `T05`, and does not do the instruction. It is GDB that takes the breakpoint out, makes a step and puts it back. A step (`s`) does not look at breakpoints: it does the instruction and stops at the next.

**Memory** is reached as the processor chosen would, though the page is only to be read. In a device, it is an access like any other: the device answers what it has, and what reading changes in it is changed. It is `E14` when no page has that address, when there is nobody there or when the one that is there refuses; a piece that was written before that stays written. Writing where there is only ROM is `E14`.

## What a stop says

| Why | |
|---|---|
| A breakpoint or a step | `T05thread:N;` |
| A watched place | `T05thread:N;watch:ADDRESS;`, with `rwatch` or `awatch` if it was of reading or of both |
| `stop`, or 0x03 | `T02` |
| Powered off | `T03` |
| A fault of a disk | `T11` |
| The watchdog | `T0e` |
| A fault of ours | `T06` |
| It is moving to another place | `T18` |
| Saving or loading the machine | Nothing |
| Another reason | `T8f` |
| We end | `W` and the number |

The numbers are those of GDB, in hexadecimal. The processor that stopped becomes the chosen one, if its process is joined. A step is for once.

## Files by the debugger

Semihosting can have the files on the side of GDB (`target=gdb`, or `auto` if it is there the first time that they are asked for). The machine stops first, and only when it has stopped the request `F…` is sent. The answer is `FRESULT,ERROR,C`: the errors of GDB are changed for those of the guest, one that is not known is `EINVAL`; with `C`, `T02` and it stays stopped; if not, it goes on.

## Registers

Those of the main part come first, in the order of the description of that architecture; the other parts after, each as this processor has it (vectors, floating point, system). The numbers have to be the same always, because GDB without the description counts on them. A name is not repeated.

44 of the descriptions in the folder `gdb-xml` of QEMU are in [TAKE.tsv](TAKE.tsv): they may be copied and changed if the notice of copyright and that of the licence stay in each file. `s390-cr`, `s390-gs`, `s390-virt`, `s390-virt-kvm`, `hexagon-core` and `hexagon-hvx` are GPL: ours are written from the manual of the architecture, and from what the program answers when it runs.

## Rules of ours

What comes from the debugger is not to be believed: a process, a thread or a register that is not there, a length or a place over what there is, are `E22`, `E14` or `E01`, and the machine goes on. An answer is never cut in the middle of an escaped byte.

Known, with KVM: a `0xCC` that the guest or a device writes exactly at a program breakpoint is taken for ours, and goes away with it.

## What the tests ask

In a whole machine: stops of program and of hardware in memory and the three of watching, that the registers are all there and with one name, two processors that stop at an order, and a packet that comes while it runs, which is not answered. Each one with a real GDB of that architecture.
