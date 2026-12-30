# oxhive-engine-virtio

The devices of VirtIO, and what they have in common. Each device is written once, and is joined to a machine by its memory (`Mmio<D>`), by PCI, or behind a channel of s390x.

| File | What is there |
| --- | --- |
| `queue.rs` | The queues: split and packed, tables apart, event index |
| `work.rs` | The requests that somebody else has, so that they go on in another process |
| `agree.rs` | What a device is (`Virtio`), and what all have in common: features, status, configuration, reset |
| `mmio.rs` | A device in 512 bytes of memory with one line, with the old interface and the new one |
| `pci.rs` | A device in a PCI bus, with either interface or both |
| `ccw/` | A device behind a channel of s390x: its orders, its indicators and its revisions. The channel itself is in `oxhive-engine-ccw` |
| `blk/` | The disk |
| `rng/` | Random numbers |
| `net/` | The network card |
| `balloon/` | The memory that the guest leaves to the node, and how much it uses |
| `serial/` | Serial ports: a console, and those of the agents of the guest |

## A new device

`src/NAME/mod.rs` with an `impl Virtio` and `pub static KIND`, and `pub static CCW: Kind = ccw::kind::<NAME>();` for that of s390x. `build.rs` puts it in the list of all of them, with which the laws, the fuzzers and the machines find it.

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

## What they ask outside

| Device | Requests |
| --- | --- |
| Disk | `Fill`, `Drain`, `Zero`, `GiveBack`, `Flush`, `Medium` |
| Random numbers | `Fill` with place 0 |
| Balloon | `Leave`. It says `Left` and `Figures` |
| Network | Inside `Of`, with the pair of queues as the number: `Hear`, `Transmit`. By itself: `Link` |
| Serial ports | Inside `Of`, with the number of the port: `Drain` with place 0, that arrives in the order in which it was asked; `Receive`; `Link`, for whether somebody is at the other end; `Send`, for the emergency register |

A request that was forgotten writes nothing more in the memory of the guest.

## Not done

- Of the network: receive side scaling, reports of the hash, and filters in the kernel.
- Of the serial ports: more of them while the machine runs.
- Of the balloon: the hints of free memory for a move.
