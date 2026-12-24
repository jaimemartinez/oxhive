# Moving a machine between nodes

A machine can be moved to another node while it runs, or stopped, without shared storage. The
code is in `crates/oxhive-vm/src/manager/migrate.rs` and the channel in `src/nodes.rs`.

## The rule

At every instant **at most one side may run the machine, and one complete copy exists**. Until the
hand-over, any failure leaves the machine at the source as it was. After it, the source does not
run the machine again unless the target says that it never started it. If the outcome is
unknown, neither side starts it by itself: a person decides.

## Steps

1. **Check.** Each side lists every reason why it cannot be done. Nothing is changed.
2. **Prepare.** The target creates the disks and, for a running machine, a QEMU that waits for its
   memory with the same machine type and processor. It is started with `-S`: it never runs by itself.
3. **Disks.** The QEMU of the source mirrors them over NBD while the guest goes on writing.
4. **Memory.** `migrate` with `pause-before-switchover`. If the guest changes it faster than the
   network copies it, QEMU slows it down (`auto-converge`).
5. **Stop.** The guest stops. The last writes are copied, the target puts its disks on disk and
   closes them, and the last of the memory arrives.
6. **Receive.** The target confirms that it has everything, and records it.
7. **Hand over.** The source records it, and only then tells the target to start.
8. **Finish.** The target records that the machine is its own, writes its configuration, starts it and
   records that it did. Then the source ends its QEMU and deletes its copy.

A stopped machine goes through the same steps with an auxiliary QEMU on each side and without 4.

## States

Each side has one record per move, in `moves/<id>.json`. It is replaced atomically and flushed to
disk **before** acting on it.

| Side | State | Who may run it | What a restarted server does |
|---|---|---|---|
| Source | `copying` | Source | Undoes the copy and resumes the guest if we had stopped it |
| Source | **`handed-over`** | Target | Asks the target, and waits as long as it takes |
| Source | `kept` | Source | Tells the target to forget its copy |
| Source | `moved` | Target | Ends its QEMU and deletes its copy |
| Source | `gone` | Target | Tells the target that it can forget the record |
| Target | `arriving` | Source | Deletes what arrived |
| Target | `received` | Source | Waits for the source. If the QEMU with the memory died: `refused` |
| Target | `owned` | Target | Starts it if its QEMU is still there |
| Target | `started` | Target | Nothing |
| Target | `refused` | Source | Nothing: it is there to answer the source |

```
source   copying ──► handed-over ──► moved ──► gone ──► (no record)
            │             │ target: "refused"
            └──► kept ◄───┘ ──► (no record)

target   arriving ──► received ──► owned ──► started ──► (no record)
            │             └──────────┴──► refused ──► (no record)
            └──► (no record)
```

**The point of no return is the write of `handed-over` to the disk of the source.** Before it, the
target has never been told to start. After it, the source repeats its question until it gets one of
these answers:

- `started`: it runs there (or it was stopped, and is safely there) and its configuration is on
  disk. Only now does the source delete its disks.
- `refused`: it never ran there and never will. The machine goes on at the source, with the memory
  it had if its QEMU is still alive.
- `off`: it belongs to the target, but its QEMU ended before anybody could confirm that it ran.
  A person decides. Starting it at the target also settles it.
- No answer, or a target that knows nothing about the move: a person decides.

## When a person decides

The page of the machine and *Paired nodes* offer it when the other node does not answer. Before
acting, the source asks once more, and an answer counts more than the decision. **Bringing the machine back
at the source is only safe if the other node is switched off or disconnected and its copy will not be
started**: nobody can check that from here. When the other node returns, each side learns
what was decided; if the machine was started on both, it says so and touches neither.

## The channel

- Each node has its own key and certificate (`node.pem`). Pairing means entering the fingerprint of the
  other node, on both. There is no authority, and the dates of the certificates are ignored so that
  nothing expires.
- Everything goes through one port (`--node-listen`), closed by default, with TLS 1.3 (rustls) and a
  certificate on both sides. Whoever is not paired does not get past the handshake.
- There is one connection for the conversation and another for each disk and for the memory, all
  authenticated in the same way. The NBD and migration ports of QEMU only exist on 127.0.0.1, or as
  sockets in the data folder on Linux.
- A paired node can create machines here. Pair only with nodes you manage.

## Limits

- Refused, with the reason: machines with snapshots (a mirror does not copy them) or with a TPM (its state
  is not moved), machines that others are linked to, unknown files
  in the folder of the machine, and running machines on WHPX, which QEMU cannot move; stopped, they can.
- With KVM both nodes need the same processor and the same version of QEMU, because machines use `-cpu max`.
- If the copy gets no closer to its end for 3 minutes, it is given up and the machine stays. The stop at the end is
  also limited: after 60 seconds the machine goes on at the source.
- If the server of the source dies during that stop, the guest stays stopped until the server starts again.
- Connections through NAT are cut, because the address of the node changes. Backups stay at the source.
- The disks arrive in the data folder of the target, wherever they were, or in one of its
  [storage locations](STORAGE.md) if its name is given. An older target ignores that name. A machine is not migrated while one of its disks is being moved.
- ISO images are compared by name and size only.
