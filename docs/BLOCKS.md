# The disks of the engine

The crate `oxhive-blocks` reads and writes the images of the disks, and brings the tools for them: `oxhive-img`, `oxhive-io` and `oxhive-nbd`.
Nothing of the product uses it yet. What this page says of the design is what is wanted; what is proved is said in "What is proved", and only there.

## What counts as finished

A piece is finished when all of this holds, and all of it weighs the same:

1. The iotests of QEMU for it pass, run as they are. The count is said of all of them (338 tests, 2857 with each format and protocol), never only of those that were begun.
2. It uses less than QEMU 10.0 for the same work: peak memory, processor time and calls to the system.
3. It is faster than QEMU 10.0: small and large, one and many at once, and also to create, convert, check and take snapshots. Where the drive is the limit and both reach it, that is said, and the processor is compared.
4. No code of it comes from a GPL or LGPL source.

None of the four is ever bought by dropping a check, a flush or the order of the writes.

## Whose is each folder

| What | Where | Branch |
|---|---|---|
| Interfaces: `bytes.rs`, `node.rs`, `error.rs`, `memory.rs`, `qcow2/format.rs` | `src` | `own-blocks` |
| qcow2: tables, refcounts, reading, writing and the order of the writes | `src/qcow2/{tables,refs,cache,image}.rs` | `own-blocks` |
| qcow2: check and repair, snapshots, bitmaps, resizing, creating | `src/qcow2/{check,snapshot,bitmaps,resize,create}.rs` | `own-blocks` |
| Files and drives, raw, opening a chain | `src/{file,raw,open,debug}.rs` | `own-blocks` |
| `oxhive-img` | `src/img`, `src/bin/oxhive-img.rs` | `own-blocks` |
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
- **Zones.** They will come as `Node::zones()`, which says "none" unless a driver has them. Adding it changes nobody's code.
- **Names of files** are `OsString` from the arguments on. A name that is not UTF-8 is never a panic.

Written so far: the interfaces, files and drives. The rest of this list is what will be there, not what is.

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

## Replicated disks

They are in `oxhive-store`. The engine will use them as one more `Node`, in the same process, without NBD in between. Not written yet.

## What is proved

Nothing yet, but the drive in memory (`memory.rs`) with which the power cuts will be tried.
