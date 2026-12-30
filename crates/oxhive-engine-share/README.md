# oxhive-engine-share

A folder of the host inside a guest, with the 9P protocol: `9P2000.L`, and the older `9P2000.u`. The device that carries its messages is `virtio-9p` of [oxhive-engine-virtio](../oxhive-engine-virtio); this is who reads them.

| File | What it has |
|---|---|
| `server.rs` | Who reads the messages of a guest, and what that guest has open |
| `server/unix.rs` | The messages that only the older one has |
| `tree.rs` | `Files`: what a share can do, whatever is behind it |
| `local.rs` | A folder of the host, with its four models of owners and permissions |
| `synth.rs` | Files only in memory, for the tests |
| `end.rs` | Joins a server to a device of the engine, with its threads |
| `options.rs` | What a person says of a share |
| `wire.rs` | The bytes of the messages |

## What it holds to

- **Nothing outside the folder is ever reached.** The kernel itself looks for each name from the folder of the share on, with `openat2` told not to leave it and to follow no link. What others change in the folder meanwhile makes no difference.
- A message is copied out of the memory of the guest once, and only the copy is read.
- Whoever runs the guest never waits for a file. Up to eight requests are done at once, each in a thread, and one more thread is there for those that cancel another.
- What a guest had open before it began again is closed, and a request of before that is late opens nothing for the one that comes after.
- A device or a pipe that a guest made is never opened by the host.
- Each guest has 524,288 things open at the most.

## What it does not do

- Limits of speed for a folder (`throttling.*`): they are refused with that sentence.
- Locks are only of each guest: they do not hold between two guests, nor against the host.
- While a guest has the folder mounted its machine is not moved to another node.
