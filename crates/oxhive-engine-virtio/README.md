# oxhive-engine-virtio

The devices of VirtIO, and what they have in common. Each device is written once, and is joined to a machine by its memory (`Mmio<D>`) or by PCI.

| File | What is there |
| --- | --- |
| `queue.rs` | The queues: split and packed, tables apart, event index |
| `work.rs` | The requests that somebody else has, so that they go on in another process |
| `agree.rs` | What a device is (`Virtio`), and what all have in common: features, status, configuration, reset |
| `mmio.rs` | A device in 512 bytes of memory with one line, with the old interface and the new one |
| `pci.rs` | A device in a PCI bus, with either interface or both |
| `blk/` | The disk |
| `rng/` | Random numbers |
| `net/` | The network card |
| `balloon/` | The memory that the guest leaves to the node, and how much it uses |
| `input.rs`, `keyboard/`, `mouse/`, `tablet/`, `multitouch/` | What a person does: the four are one, with a number |
| `vhost_*/` | Devices whose queues another process serves: [lent.rs](src/lent.rs) |
| `share/` | The messages of 9P of a folder of the host. Who reads them is [oxhive-engine-share](../oxhive-engine-share) |
| `iommu/` | What stands between the cards and the memory, with its domains |
| `serial/` | Serial ports: a console, and those of the agents of the guest |

## A new device

`src/NAME/mod.rs` with an `impl Virtio`, `pub static KIND` and `pub static PCI`: its three names, or one if it has only the new interface. `build.rs` puts it in the list of all of them, with which the laws, the fuzzers and the machines find it.

- `rung` is called when there may be something in a queue. `cx.take` gives one chain at a time, already copied and checked, and `cx.give` puts it back.
- What somebody outside has to do is kept in a `Work` in the state, with everything that its end needs: the guest may change its descriptors as soon as they were read. `Work::resume` asks for it again in another process.
- An `Err(Fault)` is a driver that breaks the rules: the device stops until it is reset, as the standard says. What is wrong inside a request is answered to that request.
- Nothing waits. An outside that never answers stops only its own request. A reset asked by the guest is not told as done until nobody can touch its memory any more; until then the status reads as 0x40.

## What a guest can do

Every address and length is read once, into memory of ours, and checked against the memory of the guest before a device sees it. A chain has a limit of places and a table of its own cannot have another one, so none goes on without end. With many buffers waiting, a device does as many as there are places in the queue and lets the rest of the machine go before the next ones.

## Why not `virtio-queue`

It does not serve here for what it does not have and for how it is joined:

- it has no packed queue;
- it reads the memory through the trait of `vm-memory`, whose map is not ours: the engine would have two, and only one would know what a move has to copy;
- it gives the descriptors one by one as they are read, and each device has to check that they are in order and in the memory; here that is done once, before the device;
- its state is only that of the split queue.

Nor is it faster. The same split queue, with requests of three pieces as those of a disk, taken, checked and given back; nanoseconds for each request, the median of 9 turns (least to most):

| | Ours | `virtio-queue` 0.18 |
| --- | --- | --- |
| 1 at once, in the table of the queue | 116.7 (116.4 to 125.0) | 189.7 (189.0 to 193.5) |
| 1 at once, a table for each one | 129.7 (129.0 to 130.9) | 205.7 (204.3 to 208.1) |
| 32 at once, in the table of the queue | 79.3 (79.0 to 87.3) | 135.1 (134.7 to 151.0) |
| 32 at once, a table for each one | 92.9 (92.6 to 113.9) | 151.2 (150.7 to 152.2) |
| 64 at once, a table for each one | 91.8 (91.2 to 111.2) | 150.7 (149.9 to 155.0) |

It was measured once, in one computer of GitHub (2026-12-30), with `cargo run --release --manifest-path packaging/engine/queues/Cargo.toml`. It is the queue alone: a request to a drive takes a hundred times as much.

## What they ask outside

| Device | Requests |
| --- | --- |
| Disk | `Fill`, `Drain`, `Zero`, `GiveBack`, `Flush`, `Medium` |
| Random numbers | `Fill` with place 0 |
| Balloon | `Leave`. It says `Left` and `Figures` |
| Network | Inside `Of`, with the pair of queues as the number: `Hear`, `Transmit`. By itself: `Link` |
| Keyboard, mouse, tablet, touch screen | `Input`, only while the guest works and nothing waits for its buffers. The keyboard says `Lights` |
| Serial ports | Inside `Of`, with the number of the port: `Drain` with place 0, that arrives in the order in which it was asked; `Receive`; `Link`, for whether somebody is at the other end; `Send`, for the emergency register |
| Those of another process | `Lend`, and `Write` for the cache of a disk. They say `Rang` when the bell comes to them |

A request that was forgotten writes nothing more in the memory of the guest.

## Not done

- Of the network: receive side scaling, reports of the hash, and filters in the kernel.
- Of the serial ports: more of them while the machine runs.
- Of the keyboard and the pointers: a device of the node given as it is (`virtio-input-host`), more than one finger, the horizontal wheel, and `display`, that is of whoever joins the screens. After a move
  the program has to ring the line `input::LET_GO` if nobody holds the keys any more: it does not do it yet.
- Of the balloon: the hints of free memory for a move.
