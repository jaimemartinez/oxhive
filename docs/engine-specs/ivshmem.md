# `ivshmem`: memory shared between machines

A PCI card that puts a piece of memory of this computer in the guest. Several machines that are given the same piece see it at once. With a server beside them, they can also interrupt each other. 16 cases of `ivshmem-test` in `i386`, `x86_64` and `ppc64`.

## The two kinds

| | `ivshmem-plain` | `ivshmem-doorbell` |
|---|---|---|
| The memory comes from | `memdev=`, an object of memory of the machine | a server, by `chardev=` |
| Interrupts | none | MSI-X, `vectors=` (1) |
| Other options | `master=` (off) | `master=` (off), `ioeventfd=` (on) |
| Without what it needs | `You must specify a 'memdev'` | `You must specify a 'chardev'` |

A memory that another device already has is refused: `can't use already busy memdev: ID`. Both hang from an abstract type `ivshmem-common`, of the class of memory, and go in a slot of conventional PCI.

## What the guest sees

Vendor 0x1af4, device 0x1110, revision 1, class 0x0500. In the order register, input and output and memory are on from the start.

| Window | Holds |
|---|---|
| 0 | The registers: 256 bytes of memory |
| 1 | The table of MSI-X; only `doorbell` |
| 2 | The shared memory, prefetchable, of 64 bits. Its size is that of the memory |

Registers of 32 bits, little-endian. Smaller accesses are made of whole ones.

| At | Is | On reset | |
|---:|---|---:|---|
| 0x0 | Mask | 0 | It keeps what is written. Nothing else depends on it |
| 0x4 | State | 0 | It keeps what is written; **reading it clears it** |
| 0x8 | Who I am | | Only read. 0 in `plain`; in `doorbell`, the number that the server gave |
| 0xc | Bell | | Only written: bits 31-16 whom, bits 7-0 which vector |

- The rest reads 0 and ignores writes. Reading the bell gives 0.
- The bell to a machine that is not there, or to a vector that it does not have, does nothing. In `plain` it never does anything.
- The vector is in bits 15-0, as the published description says. The original looks only at the lowest 8, so a guest that puts something in the others would see a difference.
- Ringing writes a 1, of 8 bytes and in the order of this computer, in the descriptor of that machine and vector. With `ioeventfd=on` the kernel does it when the exact value is written, without leaving the guest.
- When one of its own descriptors rings, the vector is raised if MSI-X is on; if not, it is lost. While a vector is masked it stays pending, and it has to be seen in the table of pending ones when the guest reads it. With KVM the descriptor goes straight to the guest, and is taken off while the vector is masked.
- Two rings before the first is served are one interrupt.

## The server

A Unix socket where only the server speaks. Each message is a number of 64 bits with sign, little-endian, and may bring one descriptor.

When the machine starts, and before the guest runs, it reads:

1. The version, 0, without descriptor. Another: `server sent version N, expecting 0`.
2. Its own number, from 0 to 65,535, without descriptor.
3. More messages, in any order, until a -1 comes with the descriptor of the shared memory. Its size is that of what the descriptor opens.

Then, at any time:

| Message | Means |
|---|---|
| Number of another, with descriptor | One more vector of that machine: the first is vector 0, the next 1... |
| Its own number, with descriptor | One more vector of its own, to be listened to |
| Number of another, without descriptor | That machine went away: its descriptors are closed. If it comes again it begins at vector 0 |

What is wrong is refused with a message and the machine goes on, once it has started; while it starts, it does not start:

| When | Text |
|---|---|
| A number below -1 or above 65,535 | `server sent invalid message N` |
| A second -1 | `server sent unexpected shared memory message` |
| More vectors than `vectors=` | `Too many eventfd received, device has N vectors`; that descriptor is closed |
| Somebody goes who was not there, or itself | `invalid peer N` |
| A descriptor with the version, or a wrong number of its own | `server sent invalid version message`, `server sent invalid ID message` |
| The socket fails | `read from server failed: ...` |

- A message may arrive in pieces.
- If the server ends, the machines go on ringing each other.
- What comes with the second message onwards is of another program: every number and size is to be checked before it is used.

## Reset, moves and taking it out

- Reset sets the mask and the state to 0. The memory, the number and the other machines stay.
- `master` says who may be moved. `auto` is on for number 0 and off for the rest. With `master=on` and another number: `master must connect to the server before any peers`. Without it, moving is refused: `Migration is disabled when using feature 'peer mode' in device 'ivshmem'`.
- What moves, under the name of the kind and version 0: the PCI device; in `doorbell`, MSI-X; the state; the mask. The shared memory moves as memory of the machine.
- When it is taken out, the socket, the memory and every descriptor are let go.

## What the tests do

| Case | Needs |
|---|---|
| `single` | `plain` over a file of 1 MiB in /dev/shm: the registers start at 0; the mask gives back 0xffffffff; a 1 in the state is read once and then is 0; writing "who I am" and reading the bell are harmless; what the guest writes is seen in the file |
| `memdev` | `plain` over ordinary memory of the machine |
| `hotplug` | Put in while it runs, in slot 6 of a `pc` or of the machine of `ppc64`; in the PC it is also taken out through ACPI |
| `hotplug-q35` | Put in behind a bridge from PCI Express to PCI, which hangs from a root port, and asked to go |
| `pair` | Two machines with the same file: each one sees what the other writes |
| `server` | Two machines with a server that is in the test itself, two vectors: they get different numbers, the table has 2 entries, and each rings the other's and **it is seen as pending**, with MSI-X on and the vectors masked |

`single`, `memdev` and `pair` find the card by its vendor and device in the first bus.

The server of QEMU is an example that its tests link in, not one of the programs that the engine has to give.

## What is not proved

This was read in the original and in its published description; nothing was run.
