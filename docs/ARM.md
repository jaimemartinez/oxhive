# ARM

Oxhive runs systems and programs for ARM in three ways. Which one is right depends on the node and on what for.

| To | On a node with Intel or AMD | On a node with ARM |
|---|---|---|
| Have a Linux server for ARM | **Linux for ARM**: a machine whose kernel is of the node's kind and whose programs are for ARM | An ordinary machine from the disc for ARM, at full speed |
| Compile for ARM | The same one, **with the compilers of the kind of this node** | An ordinary machine |
| Try an image of a container | A [container](CONTAINERS.md#images-for-arm) with *Platform* `linux/arm64` | A container |
| Have a desktop, or a system that is not Linux | A machine from the disc for ARM. It is slow | An ordinary machine |

## How fast on a node with Intel or AMD

How many times slower than a machine of the node's own kind on the same computer. Less is better, and 1 is the same.

| | *Linux for ARM*, `arm64` | *Linux for ARM*, `armhf` | Container `linux/arm64` | Whole machine from a disc |
|---|---|---|---|---|
| Compile one big file of C, **with the compilers of the kind of this node** | **1.2** | **1.1** | | |
| Compile a project of 60 small files of C, with them | **1.3 to 1.4** | **1.2 to 1.3** | | |
| Compile C++, with them | **1.2 to 1.3** | **1.2 to 1.3** | | |
| Compile one big file of C, with the compiler for ARM | 15 to 16 | 15 to 17 | | 17 |
| Compile a project of 60 small files of C, with it | 25 to 28 | 26 to 27 | | |
| Compile C++, with it | 12 to 13 | 12 to 14 | 9 | |
| Drive, reading and writing | 1 | 1 | 1 | |
| Download by the network | 1.1 | 1.0 to 1.1 | | |
| Serve small web pages | 2.3 to 3.2 | 2.1 to 2.7 | | |
| Start the system | 1.3 to 1.6 | 1.1 to 1.2 | 1 | |
| Compress | 3.2 to 3.6 | 1.7 to 1.9 | | |
| Sums with whole numbers | 6 to 8 | 5 to 6 | 12 | |
| A database (SQLite) from Python | 16 to 17 | 11 to 13 | | |
| Python | 21 | 12 to 15 | | |
| Start a program | 17 to 19 | 17 to 24 | 28 | 12 |
| SHA-256 | 20 to 31 | 13 | | 17 |
| AES-128-GCM | 36 to 100 | 88 to 93 | | 72 |
| Sums with vectors of floating point | 50 to 61 | 41 to 42 | | 62 |

An empty place was not measured. Where there are two figures, they are the least and the most of two or three trials on different computers. The columns come from different systems and computers (Debian 13 the first two, Alpine Linux the last), so compare each figure with 1 and not with that of its side.

What is translated costs, and what is not does not: that is all the difference between the ways. A program that only computes is not faster in *Linux for ARM* than in a whole
machine; what goes through the kernel is, and so is compiling with the compilers of the kind of the node. In the last column everything is translated: kernel, drives,
network and interrupts.

What the compiler of the node's kind wrote for ARM was the same, byte by byte, as what the compiler for ARM wrote, with the big file of the table.

The computers were servers of GitHub: on another one the figures will be others.

## Linux for ARM

**New machine**, **Linux for ARM, fast**. It has Debian 13 or Ubuntu 24.04, with programs for ARM of 64 bits (`arm64`) or of 32 (`armhf`).

How it is made: Oxhive brings the official image of the distribution for the node's own kind. In its first start the machine brings by itself the official image for
ARM, checks its sum, changes there what has to be of the node's kind, puts it in the place of the other and restarts. It took between 3 and 5 minutes on the servers where it was tried, its console says how it goes, and it
needs a way to the Internet. For `armhf` Debian publishes no such image, so it is made from its packages, and it took between 6 and 8.

What is of the node's kind in it: the kernel, systemd, and what brings modules, mounts and sets networks up. All of it comes from the same distribution, and is updated with the
rest. Everything else is for ARM: `uname -m` says `aarch64`, or `armv7l`, and `apt` installs packages for ARM.

In a system of 64 bits with Debian 13, programs of 32 also run: `sudo dpkg --add-architecture armhf`, `sudo apt update` and `sudo apt install NAME:armhf`.

For the node it is one more machine: snapshots, copies, backups, moves while it runs, confinement and limits are the same as in any other.

### With compilers of the kind of this node

The compiler is what suffers most from being translated. With this option `gcc`, `g++` and `cc` are programs of the node's kind that write programs for ARM. The assembler and the linker
go on being those for ARM, so what comes out is the same. It is chosen when the machine is created, and later with:

```
sudo oxhive-arm-compiler on
sudo oxhive-arm-compiler status
sudo oxhive-arm-compiler off
```

It serves C and C++ from the packages of the distribution. Rust, Go, Java or a compiler that somebody brings go on being translated. Go and Rust can also make programs for ARM
by themselves on a machine of the node's own kind, at its full speed.

### Containers inside it

Podman comes as usual, `sudo apt install podman`, and is used with `sudo`. Docker has to be that of the node's kind, `sudo apt install docker.io:amd64`: its daemon for ARM does not work translated. Both take the
images for ARM by themselves, and what is inside them is translated. Both were seen working with
Debian 13 of 64 and of 32 bits and with Ubuntu 24.04 of 64. With Ubuntu 24.04 of 32 bits only Docker was.

### Ubuntu 24.04 for ARM of 64 bits

Its QEMU is older and its programs sign their pointers, which that QEMU does slowly. Oxhive asks it for a cheaper way of signing. That does not reach what runs inside containers, whose programs may be
several times slower if they sign. Programs for ARM of 32 bits do not run beside those of 64 there, and the system started about twice as slow as the one for the node, against 1.3 to 1.6 with Debian. With Debian 13 none of this happens: choose it if either will do.

### What does not work in it

- Programs for ARM that change user by their file (setuid). They run with the rights of whoever calls them. A translator with the rights of `root` obeys what its caller writes in the
  environment, and any user would become `root`: Debian and Ubuntu closed that in 2025, and it stays closed here. `sudo`, `su`, `passwd` and `mount` are of the node's kind
  and work. For another one install that of the node's kind, `sudo apt install NAME:amd64`, where Debian lets both live together.
- Programs for ARM that begin another one apart from the rest of the system, in one step: Podman without `sudo` and the inner walls of a browser do it.
- Another kernel than that of the distribution for the node's kind, and modules of the kernel for ARM.
- Debuggers over programs for ARM: `gdb` and `strace` cannot follow them, because what they ask of the kernel is not translated. QEMU can serve `gdb` by itself: `qemu-aarch64 -g PORT PROGRAM`.
- What asks which processor there is in `/proc/cpuinfo` may be told of one that is not exactly like any that is sold.
- Programs for ARM that make other programs while they run (Java, JavaScript, browsers) work, and are translated twice: they lose more than the rest.
- Systems that are not Linux.

For all of that there is the machine from the disc for ARM.

## A machine from a disc for ARM

Oxhive reads from each disc the processors it starts on, and chooses. If it starts on several, or does not say, the new machine has a field to choose. In the API it is
`settings.arch`: `aarch64`, `arm`, or nothing for Intel and AMD. It cannot change later. An imported disk does not say what it is for: there it is always chosen.

| | |
|---|---|
| Installing | Tried with Alpine Linux 3.25, of 64 and of 32 bits: from the disc to a system that starts from its own disk. The installer of Debian 13 for 32 bits starts |
| Importing a disk | Tried with a raw image |
| Firmware | Only UEFI. Each machine keeps 64 MiB for its variables. Its wait of 5 seconds for a key is taken away; *Start in its boot menu* still waits |
| Disks | Only VirtIO: these machines have no SATA |
| Screen | VirtIO, with keyboard and pointer by USB. The text console works too |
| Secure Boot and TPM | Not yet: refused |
| Shutting down when asked | With the power button or the agent of its system. The live disc of Alpine only listens to the button with its service `acpid` started |
| Snapshots, copies, backups, restoring, starting from a backup, test restores | The same as in any machine. Tried |
| Moving to another node | The same. While it runs, both need the same version of QEMU, and the same way: one that is translated does not go on in a node that runs it by itself, nor back. Switched off it goes anywhere |
| High availability | It starts again on a node that runs it by itself, and only if there is none, on one that translates. Nodes without the packages are left out |
| Confinement | The same as in any machine. Tried, with all its parts |
| Of 32 bits | Up to 3 GiB of memory and 8 processors |
| Windows for ARM | Not yet, and not tried. Its installer has no drivers for these disks or this screen |

It has no signing of pointers nor the longest vectors (SVE and SME) where it is translated: they cost much, and some systems use the first one as one more
defence against flaws in their own programs.

### What a node needs for them

The packages `qemu-system-arm` and `qemu-efi-aarch64`, and `qemu-efi-arm` for those of 32 bits. On a node with Intel or AMD they are not installed with Oxhive, which only suggests them. Without them, the page of a
new machine says so, and a machine for ARM cannot be created, started or moved there. To install them, `apt update && apt install qemu-system-arm qemu-efi-aarch64` in a terminal of the node, as root, and then restart Oxhive. *Linux for ARM* and containers do not need them.
In a node of our image `apt` takes `qemu-system-arm` from the node itself, because it has to be of the version of [its QEMU](ISO.md), and the firmware from Debian.

QEMU is GPL-2.0 and the firmware (EDK II) BSD-2-Clause-Patent. Both stay packages of their own.

### A faster QEMU

The optional package `oxhive-qemu-arm` has the QEMU of the node with changes of ours that make a whole machine about 1.4 times faster, and between 3 and 4.5 with encryption. Oxhive uses it by itself,
also for the programs of *Linux for ARM* and of containers, while it is of exactly the version of `qemu-system-arm`, or of `qemu-user`, that is installed. Made for our image, it is not used for programs in a node where `qemu-user` of Debian is installed too. [What it changes, how it is proved and how it is made](../packaging/qemu/README.md).

## Nodes with an ARM processor

There machines and containers for ARM are not translated, and those for Intel and AMD are, by the same QEMU in the opposite direction.
They are refused unless `qemu-system-x86` is installed.

- The page says which nodes of the cluster have the processor of a machine and would run it at full speed.
- Placing a new machine, starting again after a failure and moving choose those first.
- Programs of 32 bits depend on the processor. Many recent ones have none, others run programs of 32 bits but not a whole system of them. Oxhive asks each node,
  says it in the page and does not offer what it cannot do.

What was tried, on servers of GitHub with that processor and Debian 13: the package goes in and Oxhive starts; with only the QEMU for ARM there, a machine is installed from its disc, copied,
backed up, brought back and started from its backup. On the Ubuntu 24.04 of the same servers containers and named networks work. Some of them ran programs of 32 bits, where an image for `linux/arm/v7` ran as it is, and others did not. Those servers do not lend KVM, so that part was seen on a computer for ARM that was translated whole: there Oxhive runs its machines with KVM and
the processor of the node. **No figure of speed was measured on such a node**, nor was a cluster with both kinds tried with real computers.


### Which computer

Oxhive was not tried on any of these: what follows is from their makers and from Debian.

| | What is known |
|---|---|
| Raspberry Pi 5, 8 or 16 GiB | [Four Cortex-A76 at 2.4 GHz](https://www.raspberrypi.com/documentation/computers/processors.html), which run programs of 32 bits and not a whole system of them. [Debian says](https://wiki.debian.org/RaspberryPiImages) that it supports it after version 13, and Oxhive is made for Debian 13. So today it is not a node to count on |
| A server with ARM, whole | What to look for: that it starts with UEFI, that Debian 13 has its drivers, and that `/dev/kvm` is there |
| A virtual server with ARM, rented | It only serves as a node if whoever rents it lets machines run inside, which many do not. Without `/dev/kvm` all its machines are translated, those for ARM too. Look before paying |

An image to install Oxhive on such a computer does not exist yet. It would take: building it for `arm64`, with the kernel, the firmware and the boot loader of that kind;
trying it from start to end on a computer that starts with UEFI, which servers do; and for a Raspberry Pi, which does not, an image already made for its card or its drive.
