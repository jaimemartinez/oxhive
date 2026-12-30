# oxhive-engine-user

Runs a program of Linux made for another processor. It is one program for all of them, that knows which one it is by the name with which it is called (`qemu-aarch64`, `qemu-x86_64`), or by its first argument.

Today: x86-64 and ARM64, that is, 64 bits with the lowest byte first. **There are no programs of 32 bits, and none with the highest byte first.** This page says where they would go.

## Where each thing is

| | |
|---|---|
| `arch.rs`, and a file for each architecture (`arm64.rs`) | The trait `Arch`: registers for the debugger, how a call is asked and answered, its numbers, how a signal enters and leaves, what the processor calls by a number of its own |
| `calls.rs` | The calls. `one` has those that change something of ours; `shapes`, those whose structures are others |
| `elf.rs`, `process.rs` | How a program is loaded and starts: stack, information for the C library, threads |
| `maps.rs` | What the guest has in memory, and which pages have code that was translated |
| `signals.rs` | Which signal is given, when, and in which stack |
| `sys.rs` | Memory of the guest read and written without failing, and the calls to the kernel of the node |
| `debug.rs`, `plugins.rs`, `log.rs`, `line.rs`, `semihost.rs` | The debugger, the plugins, the record, the options, and what ARM asks by an instruction |

The address of the guest is that of the node: nothing is added. It holds for 32 bits too, below 4 GiB, because this program and its libraries are far above.

## To add an architecture of 64 bits with the lowest byte first

Its crate (`oxhive-engine-cpu-NAME`), a file here with its `Arch`, and a line in `main.rs`. If the kernel gives it the same numbers and structures as to all the new ones, `GENERIC` is true and `calls.rs` does not change. If not (Alpha, PowerPC, MIPS), its own table of numbers goes in its file, and what differs in a structure needs a function of `Arch` that is not there yet.

## What 32 bits and the other order of bytes need

The word and the order are of the architecture, so they would be two constants of `Arch`: `WORD` (4 or 8) and `HIGH_FIRST`. What has 8 bytes and the lowest first written by hand today:

| Where | What |
|---|---|
| `elf.rs` | The headers of the file: those of 32 bits have other places, not only other sizes |
| `process.rs` | The words of the stack at the beginning, the information for the C library (`auxv`), the 4 bytes that say that a thread ended |
| `signals.rs` | What a signal says (`told`), the action, the alternative stack, the mask (two words in 32 bits, and each one in its order) |
| `sys.rs` | `read` and `write` give the bytes as they are. They have to go by a function of `Arch` that turns them: it is the one place where it should be done |
| `calls.rs` | All with a structure: times, `stat`, `iovec`, `msghdr`, `epoll_event`, `flock`, `rlimit`, `sigevent`, sockets, `ioctl`, `ipc`. In 32 bits also the calls with a number of 64 in two registers (`pread64`, `ftruncate64`, `fadvise64`...), that some architectures ask in an even one; `mmap2`; `_llseek`; `socketcall` and `ipc` of the old ones; and that no address given is above 4 GiB (`MAP_32BIT` is not enough: it has to be asked by address) |
| `maps.rs` | The highest address: today `1 << 47` in `calls.rs`. Pages of the guest larger than 4 KiB are not there either |
| `debug.rs`, `plugins.rs` | The registers have their size already. The information of the program and `auxv` go with the word |
| The translator | A load or a store in the other order is `Un::Bswap` beside it. The address of 32 bits has to be cut before the access: `Op::Ext` from 4 bytes |

A way that would leave the calls of 64 bits as they are, and as fast: `shapes` is already apart, and is only for those whose structures are others. Those of 32 bits or of the other order would go to a file of their own (`calls32.rs`), with each structure described once by its fields and sizes and a single function that turns it for any architecture, and it would call the same `plain`.

**Border.** Who writes that owns `elf.rs`, `calls32.rs`, `read` and `write` of `sys.rs`, and the words of `process.rs` and `signals.rs`. Who writes the translator owns `run` in `process.rs`, `plain` in `calls.rs`, `maps.rs`, `debug.rs` and `plugins.rs`. Each architecture owns its file.

## Not done

`clone3`, `rseq`, `ptrace` and `seccomp` (it answers that there are none), the list of robust locks, cores, `-B`, and `-strace` with names. `vfork` is a `fork`. A process that ends by a signal does not call the end of its plugins.
