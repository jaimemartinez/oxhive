# oxhive-engine-lend

The queues of a device of VirtIO given to another process, with the protocol vhost-user: a folder served by `virtiofsd`, a disk of SPDK. This is the side of the machine. What the guest sees is in [oxhive-engine-virtio](../oxhive-engine-virtio) (`lent.rs`), and the request between both is `Request::Lend` of the base.

| File | What it has |
| --- | --- |
| `wire.rs` | The messages, with their files. What comes is looked at: head, length, how many files |
| `front.rs` | What is said and in which order: the features, the memory, the queues, and how they come back |
| `end.rs` | The thread of a device. It connects, lends, brings back, hears, and connects again |
| `log.rs` | The pages that the other process writes. The only file with `unsafe`: it maps that memory |

## Whom it trusts

Not the other process. It has the memory of the guest, so it can do with that guest what it wants; it can do nothing to this program nor to other machines.

- Only the memory of the guest is shared, never the firmware, nor what a device brings, and it is not told where that memory is in this program.
- The guest says where the queues are: they have to be whole in one piece of what is shared, or they are lent to nobody.
- Each answer has its time. A number, a length or a place that cannot be ends the connection, or stops the device until its guest begins it again.

## When it stops

The machine may be moved, begin again or lose the device only when nobody else writes in its memory. `Lender::hold` ends well in two cases: the other one said how far it got, or it closed its end. If it does neither in its time there is an error, and the machine must not go on as if nothing had happened.

If it goes away in the middle of its work, the next one goes on only if what was under way was noted in the memory that the protocol has for that. If not, the device tells its guest that it needs to begin again: nobody guesses, because a write could be lost or done twice.

## Different from the original on purpose

- A server that does not answer has a limit of time.
- One that ends without having noted what it had under way is not followed by another one as if it had ended everything.
- The addresses that it is given are those of the guest, and not those of this program.

## Not done

- The kernel does not ring by itself yet: `Lender::bells` has the files for it.
- The state of a server that has one of its own (a folder), so that it can be moved with the machine.
- Which memory of the machine can be shared, and the connection of `-chardev`: whoever makes the machine gives them (`Room`, `Door`).
