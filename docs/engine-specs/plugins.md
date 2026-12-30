# Plugins of the translator

A library of another (`.so`) that is told of what the guest executes. **4,879 of the 19,237 tests load one**: seven of them with each of 27 small programs, on 25 architectures, and a few more. Oxhive uses none. What is here is how such a library, that was built for QEMU 10.0 and is not changed, finds what it needs in our program.

## Public documents

"QEMU TCG Plugins", in the manual of QEMU (<https://www.qemu.org/docs/master/devel/tcg-plugins.html>): what they are for and the interface, function by function. The layouts below are those of the C interface of System V for each host.

## How it is asked for

`-plugin [file=]PATH[,NAME=VALUE…]`, once or several times; for programs of Linux also `QEMU_PLUGIN`. What follows the path goes to the plugin, in order, as texts `NAME=VALUE`. The same path twice is one plugin, with the options of both.

| Refused | Text |
|---|---|
| Empty path | `requires a non-empty argument` |
| Options before any path | `missing earlier '-plugin file=' option` |
| It cannot be opened, or it lacks a function | `Could not load plugin PATH: ` and what the system says |
| It does not say its version | `Could not load plugin PATH: plugin does not declare API version ` and what the system says |
| Version less than 2 | `Could not load plugin PATH: plugin requires API version N, but this QEMU supports only a minimum version of 2` |
| Greater than 4 | `Could not load plugin PATH: plugin requires API version N, but this QEMU supports only up to version 4` |
| It says no | `Could not load plugin PATH: qemu_plugin_install returned error code N` |

`arg=X` (old) is taken as `X`, or `X=on` if it has no `=`, with a warning. `help` as the path lists the two options and ends.

What a plugin writes goes to the log, only with `-d plugin`, and to the file of `-D` if there is one: **exactly its bytes**, without a date or an end of line.

## What the library has

- `qemu_plugin_version`: an `int`. Those of the tests have 4.
- `qemu_plugin_install(id, info, argc, argv)`: it is called once, before any processor exists; 0 is that all went well. `id`: 64 bits, never the same for two of them. `info` is only there during the call; `argv`, while the plugin is.

`info`: the name of the architecture (a pointer: `x86_64`, `aarch64`…), two `int` (2 and 4: the least and the greatest version), a `bool` (whether it is a whole machine), and two `int` (processors at the beginning, and the most): these last two only in a whole machine.

## What it finds in our program

**Our program has to export these names**, for the library is opened after it and looks for them there. It also needs GLib in the process: the library brings it by itself, and three functions give or take its `GArray` and `GByteArray`, **that have to be of that same GLib**. (GLib is LGPL: it is opened from the system at the moment when a plugin is asked for,
and ours does not carry it nor need it for anything else.)

Kinds: `id` and addresses, 64 bits; a processor, `unsigned int`; flags, conditions and operations, `int`; `entry`, a pair (pointer to a board, `size_t` offset) that is passed by value.

| When it is called | Function that asks for it, with the `qemu_plugin_` left out | What the plugin gets |
|---|---|---|
| A processor begins, or ends | `register_vcpu_init_cb(id, f)`, `register_vcpu_exit_cb(id, f)` | `f(id, processor)` |
| It has nothing to do, or goes on | `register_vcpu_idle_cb`, `register_vcpu_resume_cb` | the same |
| A block is translated | `register_vcpu_tb_trans_cb(id, f)` | `f(id, block)` |
| The translations are thrown away | `register_flush_cb(id, f)` | `f(id)` |
| Before, and after, a call to the system | `register_vcpu_syscall_cb`, `register_vcpu_syscall_ret_cb` | `f(id, processor, number, a1 … a8)`; `f(id, processor, number, result)`. Numbers and results signed, of the guest's own list |
| The end | `register_atexit_cb(id, f, data)` | `f(id, data)` |

One of each for each plugin: a second one replaces the first; none (0) takes it away.

**While a block is being translated**, about it and its instructions:

| Function | |
|---|---|
| `tb_n_insns(block)`, `tb_vaddr(block)`, `tb_get_insn(block, n)` | How many; where; the instruction *n*, or 0 beyond the last |
| `insn_data(insn, where, most)`, `insn_size`, `insn_vaddr` | Its bytes as they are in memory, and how many were copied; how long; where |
| `insn_haddr` | A pointer that is the same for the same memory; it is not read. 0 if it is not memory |
| `insn_disas` | Its text, that the plugin frees with `g_free` |
| `insn_symbol` | The name of the function that it is in, or 0 |

**What is put in a block, for each time that it runs**, in the order in which it was asked for:

| Function | |
|---|---|
| `register_vcpu_tb_exec_cb(block, f, flags, data)`, `register_vcpu_insn_exec_cb(insn, …)` | `f(processor, data)`, before the block, or before the instruction |
| `register_vcpu_tb_exec_cond_cb(block, f, flags, condition, entry, number, data)`, `register_vcpu_insn_exec_cond_cb` | The same, if what the entry of that processor has fulfils the condition with that number, both without sign. `never` puts nothing |
| `register_vcpu_tb_exec_inline_per_vcpu(block, operation, entry, number)`, `register_vcpu_insn_exec_inline_per_vcpu` | Adds to, or changes, the entry of that processor, without calling anybody |
| `register_vcpu_mem_cb(insn, f, flags, which, data)` | `f(processor, access, address, data)`, **after** each access to memory of that instruction |
| `register_vcpu_mem_inline_per_vcpu(insn, which, operation, entry, number)` | The operation, for each access |

Flags: 0 does not look at registers, 1 reads them, 2 writes them (nobody). Conditions: 0 never, 1 always, 2 equal, 3 different, 4 less, 5 less or equal, 6 greater, 7 greater or equal. Operations: 0 add, 1 put. Which: 1 reads, 2 writes, 3 both.

**An instruction that is done again does not count twice.** When an access of a block has to be done again by itself (a device, a clock by instructions), only what is about memory is put in it.

**About an access**, during its call: `mem_size_shift` (0 one byte … 4 sixteen), `mem_is_sign_extended`, `mem_is_big_endian`, `mem_is_store`, and `mem_get_value`, that gives by value an `int` with the size (0 to 4) and, at 8, the datum in 16 bytes: the low half first, whatever the order of the guest is. It is what was read, or written. One that
reads and writes at once gives two calls, the read first.
`get_hwaddr(access, address)`: for a program of Linux, 0. In a machine, something to ask `hwaddr_is_io`, `hwaddr_phys_addr` and `hwaddr_device_name` (`RAM`, or the name of the region).

**The boards**: `scoreboard_new(size)`, `scoreboard_free`, `scoreboard_find(board, processor)`; zeros at the beginning, one entry for each processor. More processors may make it move: whoever keeps an address loses it, and all that is translated with the old one has to be thrown away. `u64_add(entry, processor, number)`, `u64_get`, `u64_set`, `u64_sum` (of all).

**The rest**

| Function | |
|---|---|
| `num_vcpus()` | One more than the greatest number that a processor has had |
| `vcpu_for_each(id, f)` | `f(id, processor)` for those that there are |
| `get_registers()` | A `GArray` of (handle, name, group) of three pointers, that are those of the debugger; those without a name are not there |
| `read_register(handle, bytes)` | Adds it to that `GByteArray`, in the order of the guest; its size, or -1 |
| `read_memory_vaddr(address, bytes, size)` | Whether it could. The array is left with that size |
| `outs(text)` | To the log |
| `bool_parse(name, value, where)` | `on`, `yes`, `true`, `y`, or their opposites; whether it is one of them |
| `path_to_binary()`, `start_code()`, `end_code()`, `entry_code()` | Of a program of Linux; 0 in a machine |
| `reset(id, f)`, `uninstall(id, f)` | All that it had asked for is taken away and then `f(id)` is called: **not at once**, but when no processor runs translated code. Until then its calls go on arriving. After `uninstall`, and after `f`, the library is closed: what it does when it is closed may still call `outs` |
| `request_time_control()`, `update_ns(handle, time)` | The first one that asks for it rules the clock of the machine; the others get 0. From then on the machine cannot be moved: `TCG plugin time control does not support migration`. For programs of Linux it changes nothing |

## Order

- Install, then "a processor begins" for each one, in its own thread and before its first instruction. For a program of Linux each thread is a processor, and a number is used again when its thread has ended.
- At the end of a program of Linux: all the others stop, everything is taken away but the last call, and that one is made **once**, whatever thread ended it.
- After `fork`, the child has the same plugins and what they had.
- Several plugins may be called at the same time by several processors: it is them who take care.

## What the tests ask

Seven libraries, that the tests build by themselves:

| | What it uses, and what it checks |
|---|---|
| `empty` | Nothing: only that a block is translated |
| `bb` | Counts blocks and instructions, by calls or in the boards; with an option, the times that a processor was idle |
| `insn` | Counts each instruction; with options, how many of each size, or those whose text begins in some way. **When each processor begins it reads all its registers, and each one has to give more than 0 bytes, or it aborts**: the list of registers of an architecture cannot have one that is not there |
| `inline` | **The hardest.** For blocks, instructions and accesses it counts by four ways: a call, a board without a call, a call with a condition, and its own counters. At the end all have to be the same, for each processor and for all together, or it aborts. The condition has to be looked at after the addition that was asked for before it. `num_vcpus` has to be one more than the greatest number that ran a block |
| `mem` | Accesses, with a call or in a board (`inline=true` in all but one test). With `print-accesses=true` a line for each one, with its size, its value and whether it was written |
| `reset` | At the first block asks for `reset`; when it is done, asks to be told of blocks again, and at the first one asks for `uninstall`. Between asking and being told nothing of the old may be missing, and after it nothing of the old may come. Both have to have happened before the program ends |
| `syscall` | Each call and its result. With an option, what `write` was given, that it finds by its number in each architecture, reading the memory |

They run as `qemu-ARCH -plugin ../plugins/libNAME.so[,options] -d plugin -D FILE PROGRAM`. The program has to end with 0 and as without a plugin, in 120 s. **Of what the plugin writes, only `mem` with `test-plugin-mem-access` is compared**: each line that the program says that it expects has to be in the file, for every size and sign, atomic ones too.

Six more, that the same families give with a whole machine (`-monitor none -display none -chardev file,…`), are the same thing.

## Cost

Without a plugin, nothing: no test for each block. With one, only what it asked for. An addition in a board is two or three instructions of the host, and no call. Everything that is put in a block has to be seen by the translator as something that may read the registers, or not, as the flag says: with 0 nothing has to be put back in its place before the call.

Described from: 2026-12-30, QEMU 10.0.16. Opened: `include/qemu/qemu-plugin.h`, `plugins/{loader,api,api-system,core}.c`, `tests/tcg/Makefile.target`, `tests/tcg/multiarch/Makefile.target`, `tests/tcg/plugins/*.c` (only which functions each one calls), `tests/tcg/multiarch/check-plugin-output.sh`.
