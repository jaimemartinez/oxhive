# The disks of the engine

The crate `oxhive-blocks` reads and writes the images of the disks, and brings the tools for them: `oxhive-img`, `oxhive-io` and `oxhive-nbd`.
Nothing of the product uses it yet. What this page says of the design is what is wanted; what is proved is said in "What is proved", and only there.

## What counts as finished

A piece is finished when all of this holds, and all of it weighs the same:

1. The iotests of QEMU for it pass, run as they are. The count is said of all of them (338 tests, 2851 with each format and protocol), never only of those that were begun.
2. It uses less than QEMU 10.0 for the same work: peak memory, processor time and calls to the system.
3. It is faster than QEMU 10.0: small and large, one and many at once, and also to create, convert, check and take snapshots. Where the drive is the limit and both reach it, that is said, and the processor is compared.
4. No code of it comes from a GPL or LGPL source.

None of the four is ever bought by dropping a check, a flush or the order of the writes.

## Different on purpose

Tests that do not pass because ours is better, each one decided by the owner of Oxhive. They are counted apart as "different on purpose", never as passed.

| Test | What the original does | What ours does, and why |
|---|---|---|
| 112 (qcow2) | A snapshot that cannot be made, because the refcounts are too narrow, leaves the cluster of its table in use for ever | It gives the cluster back: a failure takes no room. `a_snapshot_that_fails_leaves_nothing_over` proves it |
| qemu-img-bitmaps (qcow2) | Marks the bitmaps of an image as in use when it is opened to write. If the program dies before it writes anything, they are lost | Marks them, with a flush, before the first change reaches the drive. Until then they are still right, so a program that dies without having written loses none. `a_bitmap_is_marked_before_any_change_reaches_the_drive` cuts the power at every write in 13 ways of changing a disk, and `tests/bitmaps-cross.sh` has the original read what is left |
| qemu-img-close-errors (qcow2) | On a device that is nearly full, has no room to store the bitmaps again, and says that they are lost | Needs less room for it, so they are kept. If there is really no room, it says so and ends with an error. `tests/bitmaps-room.sh` tries both programs on devices of many sizes: none is lost without a word |
| 303 (qcow2) | Writes every bitmap again in a new place at each close, also those that did not change | Leaves in their place those that did not change, so the places that the test prints are others. `bitmaps_that_did_not_change_stay_in_their_place` closes with some changed and others not, and cuts the power at every write; `tests/bitmaps-stay.sh` has the original read what is left: which can be trusted, what they have, and that no place has two owners |

## Whose is each folder

| What | Where | Branch |
|---|---|---|
| Interfaces: `bytes.rs`, `node.rs`, `error.rs`, `memory.rs`, `qcow2/format.rs` | `src` | `own-blocks` |
| qcow2: tables, refcounts, reading, writing and the order of the writes | `src/qcow2/{tables,refs,cache,image}.rs` | `own-blocks` |
| qcow2: check and repair, snapshots, bitmaps, resizing, creating | `src/qcow2/{check,snapshot,bitmaps,resize,create}.rs` | `own-blocks` |
| Files and drives, raw, opening a chain | `src/{file,raw,open,debug}.rs` | `own-blocks` |
| `oxhive-img` | `src/img`, `src/bin/oxhive-img.rs` | `own-blocks` |
| Limits of speed, also shared by several disks | `src/limits` | `blocks-options` |
| Options and `json:` as text | `src/options` | `blocks-options` |
| `oxhive-io` | `src/io` and its binary | `blocks-io` |
| `oxhive-nbd` | `src/nbd` and its binary | `blocks-nbd` |

Each one changes only what is its own. Whoever lacks something in an interface asks `own-blocks` for it.

## What the others can count on

- **Opening from options.** `src/options` reads the text (`driver=raw,file.filename=x`, `json:`) into a tree of names and values. `open::from_options` takes
  that tree, already read, and gives the disk with all that is behind it. A plain name goes the same way, so there is one path and not two.
- **Faults on purpose.** `src/debug.rs` is a place for the bytes that sits between a format and its file. The formats say where they are (`Bytes::event`), and it
  fails, stops or goes on there: break, wait, resume, remove, inject an error.
- **Zeros.** `Node::zero` takes `Zeros { unmap, fast }`. With `fast` it answers ENOTSUP, with nothing done, if it would have to write them one by one.
- **Writing through.** The cache modes writethrough and directsync are not a matter of the file. Whoever is above the format calls `Node::write_through`, in one
  place, so a format can order its own tables. `FileBytes` syncs only when it is told to.
- **Opening again.** `Node::reopen` changes how a disk is used, whole or not at all.
- **The state of a machine.** `Node::{read_state, write_state, state_at}`, at an offset of its own that begins at 0.
- **"Format specific information".** One function in `src/img`, for every program that prints it.
- **Check and repair.** `Node::check`, for every format that has something to check; the tools ask no format by its name. A repair ends with a second look, see below.
- **Zones.** They will come as `Node::zones()`, which says "none" unless a driver has them. Adding it changes nobody's code.
- **Names of files** are `OsString` from the arguments on. A name that is not UTF-8 is never a panic.

Zones, and disks under a machine, are not written yet.


## The table says where, and whoever asked moves the bytes

The lock of the tables is held only to look up or change entries, never while data is read or written. So many queues can read at once without copies between
buffers: the bytes go from the file to the memory of whoever asked.

- Reads hold the stretch of the disk that they read, shared. Whatever takes a cluster away from its place (a discard, zeros, a compressed cluster that is written again) waits for them.
- A write to part of a new cluster holds that cluster alone, so that two of them cannot each fill the rest with what was there before.
- A cluster that is freed is not given to anybody else until what pointed to it is gone from the drive, and the reads that had begun have ended.

## The order of the writes

What a power cut leaves has to be an image where nothing that was flushed is missing, and where the worst fault is a leaked cluster.

- **R1.** A cluster has its refcount on the drive before anything on the drive points to it.
- **R2.** What a pointer shows (data, a copy, a table) is on the drive before the pointer.
- **R3.** A refcount goes down only once the pointer is gone from the drive.
- **R4.** A freed cluster is not used again until R3 is done for it.
- **R5.** "Nobody else uses it" (COPIED) is set only when the refcount is 1, and is taken off before the refcount goes up.
- **R6.** After an error of a flush, every later flush and write fails: what the drive kept is not known.

Between flushes the tables stay in memory. A flush writes refcounts and new tables, waits for the drive, writes the pointers, and waits again. Flushes that come
together are done as one.

A drive that says that it kept what it did not (a cache without battery that ignores flushes) breaks these rules for any program. No order of writes cures
that: it shows in the next check.

## The end of a repair

A repair does not say that an image is right because it wrote what it meant to write. When it has ended, it forgets what it has in memory, reads the header and the
tables from the file again, and counts all of it once more. Only if nothing is wrong then, the image is marked as closed well and as not corrupt. If something is, or
if it cannot be read, that is told, and the marks stay. `a_repair_looks_at_what_it_wrote` loses each write of a repair without a word, one after another: no repair
says that the image is right when it is not.

## Encrypted disks

LUKS version 1, as a format of its own and inside of qcow2, in `src/crypto`. The old encryption of qcow2 is there only to read what there is and to try that it is read.

- Every primitive comes from a library. AES-256-XTS and AES-CBC, from AWS-LC with the instructions of the processor; the rest, from RustCrypto, which is slower.
- Keys and passwords are in pages of their own, that do not go to swap or to a dump if the system allows it, and are wiped when they are let go. No error, log or name has them: a disk is named with the id of its secret.
- What is decrypted is never in the file, and what is encrypted is never in the memory of a machine.
- A new disk reads as noise where nobody wrote. In qcow2, what has no cluster reads as zeros, and so does what is set apart when an image grows.
- A write of less than a sector reads it first, and no other write goes on meanwhile. Whole sectors go at once.
- To add a password: its material, a flush, the header, a flush. To take one away: the header, a flush, noise over its material, a flush. One in use is never written over: with `--force` the new one goes first to a free slot. So whenever the power goes, a password that opened the disk
  and was not going away opens it.
- Erasing cannot promise that an SSD, or a copy or a snapshot made before, does not keep the old material. If a password was known to somebody else, the disk has to be copied to a new one.
- Not made nor opened: `ecb` and `ctr`, that show what is equal in the disk; `sm4`; and more than 2^30 rounds, that would only keep the processor busy.

## Disks over the net

`src/nbd` has a server, a client (a place for bytes like a file, so a format can be over it) and `oxhive-nbd`, with the options of `qemu-nbd`.

- **Whoever is at the other end is not believed.** Each length has a limit before it is used. The greeting has ten seconds in all, however slowly it comes.
  The memory for data is counted for all the connections together, and whoever asks and does not read is cut when others need it.
- **What fails, fails alone.** An error of the disk is the answer of its request, and the connection goes on.
- **A flush is of the whole disk.** It covers what every connection had been told was written, and one that failed is never forgotten.
- **TLS with certificates** is of rustls. With shared keys (`tls-creds-psk`) or with nothing (`tls-creds-anon`) it is of OpenSSL 3, that of the system, which is
  only loaded if one of the two is asked for. `tls-creds-anon` hides from who listens and not from who sits in between: Oxhive does not use it.
- **A device of the kernel** (`-c`): the program lets the terminal go when the device can be used, with its size. `-d`, or the end of the program, sends first
  what the kernel still kept.

`tests/nbd-cross.sh` puts each client against each server, ours and those of Debian, and compares what they print and what is left in the disk;
`tests/nbd-kernel.sh` puts a file system on a real device; `tests/nbd-measure.py` measures ours and theirs by turns. `fuzz` has three targets: `nbd_greeting`,
`nbd_requests` and `nbd_answers`.

## Replicated disks

They are in `oxhive-store`. The engine will use them as one more `Node`, in the same process, without NBD in between. Not written yet.

## What is proved

Each round on GitHub says what passes, and only that counts. What is tried there:

- The iotests of QEMU that need no machine, as they are, with these programs in the place of its own. How many pass is always said out of all of them.
- The power cut at every write, and each write, flush and discard failing once: `src/qcow2/tests/cuts.rs`.
- Images from somebody hostile, by hand and by a fuzzer with a ceiling of memory. What it finds stays as a test.
- The same orders given to Debian's programs and to these, and each reading what the other left: `compare`, `tests`.
- Time, processor, memory and calls to the system against Debian's programs, by turns and with the spread: `compare/against.py`.

Nobody from outside has reviewed any of it.
