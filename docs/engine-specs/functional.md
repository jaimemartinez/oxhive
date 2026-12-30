# The functional tests: what they ask for, and in which order

408 cases of QEMU start a whole machine and watch it from outside, with a program in Python for each. The judge runs them with `func/ARCHITECTURE` or `func/ARCHITECTURE/PROGRAM`.

## What is common

- The program is started with a QMP socket, `-display none -vga none`, and a console in a socket when the test looks at it: [command-line.md](command-line.md), [qmp.md](qmp.md). The test reads the console a byte at a time and waits for a text **of the guest**, with a limit for the whole of it.
- Some of them read what the program itself says when it ends. These texts have to be there, word for word: `-cpu option cannot be empty` and `phys-bits too low`, and both end with 1.
- Before each one, `-M help`, `-device help` or `-netdev help` may be asked for. What is not in the list makes the test pass the case over, and it counts as **not run**, not as passed: `MACHINE` has to be in the text, `user` alone in its line.
- 16 of the 130 programs download nothing. The others download a kernel, a firmware or a disk, that is checked by its hash. If the place is gone, the case is not run: that is not a fault of the engine, and is told apart.

## By what they need

### Without any guest: 154, and the first to do

| Cases | What | What it needs |
|---:|---|---|
| 58 | Of 29 architectures: `info version`, and `info usernet` with a port that is forwarded | `-machine none`; that the first text begins with three numbers with dots; `hostfwd=:127.0.0.1:0-:22`, where the port 0 is one that is free and is told |
| 29 | Of the same: `-cpu ''` | It ends with 1, and says so |
| 33 | A migration with nothing running, by TCP, by a Unix socket and through `ncat` with `exec:` | The state of all the devices of: `quanta-gsj` (AArch64), `clipper`, `npcm750-evb` (ARM), `isapc` (i386), `sam460ex`, `mac99`, `spike` (32 bits), `virt` (RISC-V of 64), `SS-4`, `sun4u`, `microvm`. In 10 s each side. After it, `completed` in both, `postmigrate` in the first and `running` in the second |
| 15 | x86-64: the memory that fits in the addresses of the processor | [pc-machines.md](pc-machines.md) and [cpu-models.md](cpu-models.md): the end of the hotplug memory and the hole of PCI of 64 bits, against 32, 36, 40 bits or `phys-bits` |
| 11 | x86-64: versions and aliases of the processors, by machine | [cpu-models.md](cpu-models.md): `pc-i440fx-4.0` has no alias, `4.1` and later do |
| 1 | x86-64: each processor, expanded in full | `query-cpu-model-expansion` |
| 1 | x86-64: a processor plugged at the start without saying its die | `query-cpus-fast` says 2 |
| 4 | x86-64: VNC, its password, and changing where it listens | `Could not set password` as the text of the error; `display-update` with two addresses |
| 2 | x86-64: virtio of PCI, old, new and both | The same device in `query-pci` by its option and by its name; which interfaces each type has |

### With a firmware that comes with the engine: some 20

12 of `g3beige` with one processor of the 74xx family each, 6 of RISC-V with OpenSBI, 2 of HPPA with SeaBIOS. All need the translator, and the firmware: these are the ones that QEMU brings in `pc-bios`. **Which of them ours may bring, by their licences, is not looked at here.**

### With a guest that is downloaded: the rest

The commonest are those of TuxRun: a kernel of Linux, a disk with virtio, a login on the console, four orders and `halt`. They are the best measure of whether an architecture works. The replay ones record the start of a kernel with `-icount` and play it again: [plugins.md](plugins.md) says how instructions are counted.

## By machine

Cases, without those of the first table. A case that chooses its machine in another way is under "others".

| Architecture | Machines |
|---|---|
| AArch64 | `virt` 22; `raspi4b` 2; `raspi3b`, `sbsa-ref`, `xlnx-versal-virt`, `ast2700-evb`, `ast2700a1-evb` 1 each; others 12, nearly all `sbsa-ref` |
| ARM | `orangepi-pc` 5; `bpim2u`, `cubieboard`, `virt` 4; `ast2600-evb`, `sx1` 3; `ast1030-evb`, `ast2500-evb`, `rainier-bmc`, `integratorcp`, `quanta-gsj`, `raspi2b`, `vexpress-a9` 2; `canon-a1100`, `collie`, `emcraft-sf2`, `microbit`, `smdkc210`, `versatilepb` 1; others 5 |
| x86-64 and i386 | `q35` 12, `pc` 7 less the 2 of virtio |
| PowerPC of 64 | `pseries` 12; `powernv` and its versions 11; `ppce500` 2; `mac99` 1 |
| PowerPC of 32 | `g3beige` 14; `40p` 4; `mac99` 2; `amigaone`, `bamboo`, `mpc8544ds`, `sam460ex`, `ppce500`, `virtex-ml507` 1 |
| MIPS, all | `malta` 25, and one more by its own way; `fuloong2e` 2; `loongson3-virt` 1 |
| s390x | `s390-ccw-virtio` 14 |
| RISC-V | `virt` 7; `sifive_u`, `spike` 2 |
| m68k | `mcf5208evb`, `next-cube`, `q800` 2; `virt` 1 |
| The rest | `lx60`, `or1k-sim`, `clipper`, `gdbsim` 2; `r2d` 3; `petalogix-s3adsp1800` 3; `B160L`, `C3700`, `SS-10`, `SS-20`, `sun4u`, `arduino-mega-2560-v3`, `virt` of LoongArch 1; `sun4u` or another of SPARC64 1 |

**A single machine for each architecture gives most of it**: `virt` of AArch64, `malta`, `pseries` and `s390-ccw-virtio` are 73 cases.

## Those that run programs of strangers

QEMU itself passes over 8 cases unless it is asked for them, because what they download comes from people that nobody vouches for: `arm_bflt` 1, `arm_integratorcp` 2, `mips64el_fuloong2e` 1, `mips64el_loongson3v` 1, `mips64el_malta` 1, `mips64el_replay` 1, `ppc_40p` 1. The judge leaves them off, and they count as not run. They are turned on only when the user of this project says so.

Described from: 2026-12-30, QEMU 10.0.16. Opened: `tests/functional/meson.build`, `qemu_test/{testcase,asset,decorators,config,tuxruntest}.py`, and the ten programs of the first table; of the others, which machine and which files they name. Nothing of this page was run.
