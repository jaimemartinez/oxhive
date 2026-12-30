# The TPM of a machine, beside its disks

A design, before its code. Today the state of a TPM is a file in the folder of its node, so nobody else can start the machine.

## What `swtpm` gives, from its documents (0.7.1, that of Debian 13)

- `--tpmstate backend-uri=file://` takes one file or a block device. The documents promise nothing about a cut in the middle of a write. And a disk
  [kept on several nodes](../REPLICATED.md) is a socket: making a block device of it needs root.
- `--tpmstate dir=` keeps it in a folder. The option `fsync`, to wait for the drive, came in a later version.

So `swtpm` does not write in the shared place. Something of ours does, and waits for it.

## The keeper

A process for each machine with a TPM, `oxhive-vm tpm`, between QEMU and its `swtpm`. Like both, it outlives the server.

```
QEMU  <── commands and control ──>  keeper  <──>  swtpm, with its folder in memory (/run)
                                      │
                                      └── volume of the TPM, beside disk 0
```

After each answer of `swtpm`, and **before QEMU gets it**, the keeper writes the state in the volume and flushes, if it changed. So whatever the guest was told is
kept is kept. If it cannot be written, there is no answer: the TPM never says yes to what is not there.

**How it knows that it changed**: it reads the state after each command, from memory, and compares it whole with the last one written. Not by the list of commands of the
specification: many write only sometimes, and one left out would lose keys in silence. Nor by the date of the file, which can be the same for two writes. Reading PCR, extending them and asking
for random numbers come by hundreds at a start, and must not bring a flush each. How many writes a start of Linux and of Windows brings, and what the comparison costs,
is measured and written here before this is finished.

**If it fails**, the machine goes on and its TPM is late for a moment. It is two processes. The first one passes what QEMU and `swtpm` say, as it comes and without
understanding it, and before each answer asks the second one whether the state is kept. The second one compares and writes. If it ends, another one is started and
asked again: to ask twice changes nothing, so no command is lost nor given twice. `swtpm` writes its state before it answers, so what changed is there when it is looked at.
If the first one ends, or `swtpm`, whose PCR end with it, the TPM stops answering until the machine starts again, as today.

**What it can reach**: it reads what a guest writes, so it is confined like `swtpm`: no network, only its volume, its folder in memory and its connections.

## The volume

Beside disk 0: a file in its folder, or a disk of the store with the same copies. It has two places of 2 MiB. Each one: format, identity of the machine,
number of the state, version of `swtpm`, the state, and a SHA-256 of all of it.

A change is written in the first place and flushed, then the guest gets its answer, and then it is written in the second one. The next change waits for that. So:

| What happens | What is read |
|---|---|
| Cut while the first is written | The second: the state of before. The guest had not been told of the new one |
| Cut while the second is written | The first: the new one |
| One of the two is damaged later | The other, which has the same state. A state is never read that is older than what the guest was told, except if both the first is damaged and the cut came before the second was written |
| Neither is right, or it is of another machine | The machine does not start and says so. It never gets an empty TPM, which would look like lost keys |

**The number always goes up**, and the highest that is whole is taken. An old state is an attack on a TPM, whose counter of wrong passwords goes back with it. A crash never does
it. Restoring a backup or a snapshot does, on purpose, and is written as a new state with the next number.

It knows nothing of `swtpm`: it keeps bytes, with who wrote them. Another TPM can use it as it is.

## Who writes

1. The keeper takes the volume as QEMU takes the disks: from the store with the session of this start, which no older one gets back, or with a lock on the file.
2. It hangs from the [guard](../HA.md) with a pipe of its own, so it dies at the deadline as QEMU does, also if it was frozen in the middle of a write.
3. `shared_copy.rs` carries only **where** the volume is, never the state.
4. In a live move without copying the disks, QEMU carries the state. The keeper of the target holds it in memory until the disks are its own, and writes it before the
   guest runs. Until then the one of the source is the owner, so it can take it back. With an Oxhive of before at either side, the disks are copied, as today.

## Secrets

- If disk 0 is encrypted, the state is too, with XChaCha20-Poly1305 and a key wrapped by that of the location, as in [ENCRYPTION.md](../ENCRYPTION.md). That improves on today, when it stays open.
  Such a machine still cannot start on another node, because of its disks.
- If not, before protecting it the page says, and the guide too: "Whoever can read the shared drive can also open what this machine encrypts with its TPM, such as BitLocker."
  **This is new**: today those keys are only in the node.
- `swtpm` works in a memory folder that only its user opens. It is never in a log, an error or the consensus.
- A backup has it, as today, and says so. A copy or a template gets an empty one, as today. Snapshots keep theirs.

## Machines that have one already

At the next start, turned off: the state is written to a new volume, flushed and read back; only then does the definition of the machine say where it is, in one rename.
Before that rename the old file is the good one, and after it, the volume. The old file is deleted once the machine has started with the new one. Cut at any point, it is done again.
Running machines wait for their next start, and until then the page says why they are not protected. Going back to an earlier Oxhive afterwards: that version does not know the volume, so
the definition gets a format that it refuses, instead of starting with an empty TPM.

## What another node needs

`swtpm` no older than the version in the volume, or it says no when it is asked whether it could start the machine. The same UEFI firmware: with
another one the measurements change, and BitLocker may ask for the recovery key although nothing was lost. The digest goes with the shared
configuration, and a node with another one is said as a risk.

## How it is proved

| What | How |
|---|---|
| A cut in the middle | Every length of a cut write, in both places: the state of before or the new one, never another |
| Nothing is said to be kept that is not | The keeper is killed before and after each flush: what the guest was told is there |
| The keeper fails | It is killed at each step of an answer, with a guest that counts in its TPM: the count skips nothing and repeats nothing, and the machine goes on |
| An old node comes back | Its keeper, frozen while it writes and woken after another node started the machine, changes nothing |
| Taking over | Cut at each step, with a state that has a value: the value is there |
| **The one that counts** | A Linux with its disk sealed in the TPM, Secure Boot and no other key: its node dies, it starts on another and opens its disk alone. With a shared folder and with a replicated location |
| Windows 11 with BitLocker | The same, with an evaluation copy, on a temporary computer of GitHub |
| As before | Live moves with and without copying, backups, snapshots, restoring, copies |
