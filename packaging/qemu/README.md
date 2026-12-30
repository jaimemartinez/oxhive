# QEMU for ARM on Intel and AMD nodes

Changes to the QEMU 10.0 of Debian 13 that make machines and programs for ARM faster there, and right where it is not.
`build-deb.sh` makes of them **an optional package, `oxhive-qemu-arm`**, which goes beside the QEMU of Debian and never in its
place. They are kept as small edits in `edits.py`, not as the source of QEMU, and have the licence of each file they
change: GPL-2.0-or-later or LGPL-2.1-or-later. They never mix with the crates, which are Apache-2.0.

## The package

| | |
|---|---|
| What it brings | `qemu-system-aarch64` for whole machines, in `/usr/lib/oxhive-qemu`, and `programs.tgz` with `qemu-aarch64` and `qemu-arm`, for [Linux for ARM](../../docs/ARM.md) and for containers |
| Where its source comes from | `apt-get source qemu`, whose signature and sums apt checks against the keys of Debian |
| Its licence | GPL-2.0 as a whole. `build-deb.sh` leaves beside the package a `.tar` with all the source: that of Debian and these changes. Whoever gives out one gives out both |
| When it is used | By itself, for machines that start from then on, while it is made from **exactly the version of the QEMU of Debian that is installed** |
| When Debian corrects its QEMU | From that moment Oxhive uses that of Debian, and so do the machines with Linux for ARM. A correction goes before being fast. The package has to be made again from the new version, which nobody does by itself |
| Moves while it runs | It is the same version with the same devices, so a machine moves between a node that has it and one that does not. Tried between two servers of Oxhive that had it; between one with it and one without, not tried |
| Confinement | The same as with the QEMU of Debian |

QEMU says that translating is not a wall of security in itself: the wall of a machine that is translated is its confinement, as
[Security](../../SECURITY.md) tells of all of them.

## What is proposed

`edits.py SOURCE OUT proposal` applies those of whole machines, in this order. They are built with `-O3` and `--enable-lto`.

| change | lines | what for |
|---|---|---|
| large-page-code | 23 | a fix of QEMU itself, by Richard Henderson (commit c885271538b4), which 10.0 does not have |
| large-page-range | 3 | another fault with large pages, still in QEMU on 24 December 2026 |
| large-page-less | 10 | the two above without dropping code that is still good |
| next-block-plain | 89 | the next block of code is looked up without leaving the translated code |
| system-registers | 19 | the last descriptions of system registers at hand |
| crypto | 133 | AES and SHA-256 with the instructions of the node |
| crypto-inside | 199 | AES and the products of GCM within the translated code, without a call for each one |
| float | 112 | vectors of floating point with those of the node |
| whole-page | 36 | old code in a page that is filled again goes all at once |

`programs` is for programs alone: next-block-plain, crypto, crypto-inside and float.

## What it gives

Against the same QEMU as Debian builds it, each column in one computer, taking turns. Machines have
`-cpu max,pauth=off,sve=off,sme=off`. More is better. ~: the extremes overlap.

| | whole machine, Intel 8573C | programs alone, Intel 6975P-C |
|---|---|---|
| integer | 1.44 | 1.61 |
| float | 1.28 | 1.22 |
| calls | 1.44 | 1.56 |
| system calls | 1.42 | 1.17 |
| fork | 1.07 ~ | 0.89 |
| exec | 1.11 | 0.89 |
| SHA-256 | 3.25 | 3.78 |
| AES-128-GCM | 4.54 | 4.39 |
| compile | 1.13 | 1.11 |
| start of a kernel alone | 1.00 ~ | |
| mean of all | **1.39** | **1.38** |

On an AMD EPYC 7763 the mean of a whole machine was 1.47. The ISO of Alpine asked who is there 1.20 times sooner, without the wait
of the firmware.

So it does not make a whole machine twice as fast. What is left is the price of translating memory and faults one by
one, and nothing we tried takes much of it away.

## How it is known to be right

- `exact.py`: 984 forms of instructions give the same as before, all of them, in whole machines and in programs alone. They are of
  64 bits: those of 32 use much of the same code, and have no trial like this one.
- `addresses.py`: a machine that changes its page tables without rest. The QEMU of Debian was wrong 280,675 times of
  93,305,416, always with large pages; this one, 0 of 93,305,416. Copies broken on purpose are caught.

Not tried: Windows or Android for ARM, days without rest, and a node with much other work. It is not known whether an
ordinary Linux ever meets the two faults.

## To keep it

- `arm-engine.yml` builds it, proves it, measures it and makes the package. `fits.sh` says on which versions of Debian it fits. It fits on
  10.0.2 and 10.0.13. On 11.1.4 four of the changes that existed when it was tried have to be written again, and a
  file that two of them need has moved.
- Each update of QEMU in Debian has to be built and proved again. Until then nodes go back to that of Debian by themselves.
- large-page-code goes away when the QEMU of Debian has that commit.

## Tried and left out

| | why |
|---|---|
| a bigger table for the next block | it gave nothing to the start of an ISO |
| finding the next block by a call, or a mixture of both | not better, but for some hundredths in the start of a kernel alone |
| keeping translations between two starts | translating is 1.25 s of some 20 |
| keeping the addresses of the kernel when the process changes | at most 4 or 5 % expected in the ISO, for much risk |
| another place for each address in the table of addresses | the time it could save is some 1 % in the ISO |
| QEMU 11.1.4 | no faster by itself |
