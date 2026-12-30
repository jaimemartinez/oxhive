# Encrypted disks of machines

**Not finished.** A node can be told how it opens encrypted disks, and machines with them can be made, started, stopped, have snapshots, grow, be moved to another location, be copied whole and be imported, and one that exists can be encrypted, all of it
from the page, in *Storage* and in the page of each machine, and through the [API](API.md). What is missing: moving to another node, high availability, copies to another site, and exporting to a file or copying a machine while it runs.

A machine has all its disks encrypted, or none, the detached ones too. A disk that is added follows the others.

The machine says that its disks are encrypted, and each disk says it too. If they do not agree, the machine does not start: whoever can write in a location could have put an open disk in
the place of an encrypted one, to read what is written in it.

## What it protects from

| It protects from | It does not protect from |
|---|---|
| Somebody who takes a drive out, or finds one that was thrown away | Whoever is root in a node where the machine runs, or takes over Oxhive there |
| Somebody else who reads the NFS, SMB or iSCSI drive, or its copies | Somebody who takes the whole server, if it opens the disks by itself. A passphrase protects from that while it is off |
| | Somebody who can write in that drive: they can damage a disk or put an older one back, and it is not noticed |
| | Somebody inside the machine, or on its network |

Whoever has the drive still sees how large each disk is, which parts were ever written, how many snapshots it has and when it changes.

These stay open: the settings and names of machines, the first configuration of the guest (cloud-init, which can hold a password), its UEFI variables and the state of its TPM, with the keys that the guest sealed in it, its text
console, containers, and the swap of the node, where memory of any machine may end up.

## The keys

```
key of a disk          random, 256 bits, one for each disk
  wrapped with  key of the location      inside the disk
key of a location      random
  wrapped with  key of the node          in the node
  wrapped with  the recovery key         in the location
key of the node        random
  wrapped with  what opens the node      in the node
  wrapped with  the recovery key         in the node
```

- **A drive has nothing that opens it.** With the recovery key it can be read in another node, even if its own one burnt.
- What opens the node after a restart is chosen once, and can be changed without touching a disk: something outside that wraps its key (the TPM), a passphrase, or a file.
- The recovery key is typed back before anything is encrypted, and it is remembered when it was last tried. It is of the same kind as the one of the
  [backups](../crates/oxhive-backup/README.md), but another one: neither opens what the other does.
- **Without the recovery key, and without what opens the node, nobody can recover the disks.**

### Another recovery key

It can be made while the node opens its disks. Each location receives it the next time that it is there; until then what is in it still opens with the one of before, and the
node says which ones are behind. Copies that somebody made of a drive earlier open for ever with the one of then.

## Formats

They do not change without another number in `format`. What has a later number is refused, and never written over. Everything is wrapped with XChaCha20-Poly1305 and
the name of what it is, so that one key cannot be put in the place of another. Hexadecimal, in lowercase.

### In the disk

An extension of the header of the qcow2 file, of the kind `0x4f78486b`, with JSON of up to 4096 bytes. QEMU keeps the extensions that it does not know.

```json
{"format": 1, "by": "ID OF THE KEY OF THE LOCATION", "key": "WRAPPED KEY OF THE DISK"}
```

There is no file beside the disk that could be lost, be left behind or be of another one, and in a volume it needs no place of its own. It is written once, when the disk is made
and before anybody opens it. The header may come from a QEMU that a hostile guest controls, so nothing in it is believed: a key that was changed does not open.

QEMU receives the key as 64 characters. As it is random, LUKS uses few rounds to turn it into its own: the many that are usual are for passwords of people.

### In the location

`keys.json`, in a folder that only the node writes in:

```json
{"format": 1, "turn": 3, "keys": [{"id": "ID", "key": "KEY OF THE LOCATION, WITH THE RECOVERY KEY"}]}
```

There can be several, if several nodes had that location one after another. In LVM or ZFS, where there are no files, it goes in a small volume of 4 MiB: two copies of up
to 1 MiB, at 0 and at 1 MiB, that take turns, each one ending in zeros. The one that counts is the highest `turn` that can be read, so that a power cut leaves the one of before. The first time both are written before
anything uses them: if one is damaged and the other empty, that is a first time that was cut, and it is made again.

If the list is there and cannot be read, no other one is made.

### In the node

`node.json`, in a folder that only the user of Oxhive can read:

| | |
|---|---|
| `opens` | How it opens: `{"by": "sealed", "blob"}`, `{"by": "passphrase", "wrapped"}` with Argon2id, or `{"by": "file", "path", "key"}` |
| `recovery` | The key of the node, with the recovery key |
| `wrapping` | What the recovery key wraps with, with the key of the node: so a new location does not need the paper |
| `tried` | When the recovery key was last typed and was right, in seconds of Unix |
| `locations` | By the identity of each one, its key: `id`, `key`, and `behind` if it does not have the last recovery key yet |
| `others` | Keys of locations that were of other nodes, only to open what is there |

## Tried

With `cargo test -p oxhive-keys`: every way of opening, and from one to another; a drive opened in another node with only the recovery key, and refused without it; a power cut
while a volume is written; lists and headers that are damaged, changed or of a later version. And with the real `qemu-img` (8.2.2): the key inside the disk is still the same after checking, repairing, growing, making,
applying and deleting snapshots, and adding a bitmap.

## How a node opens them

| | After a restart | It does not protect from |
|---|---|---|
| `tpm` | Alone | Whoever takes the whole server: the key is not tied to how it started, because an update of the firmware would lock it |
| `passphrase` | When somebody writes it. Meanwhile the machines with encrypted disks wait, and the others start | Whoever takes the server while it is on |
| `file` | Alone, when the file is there | Whoever takes the file too. It is refused for a location in the same drive as the file |

The recovery key also opens a node, whatever it uses. What fails is tried again by itself, because the TPM or the drive with the file may come late. A TPM that was
cleared, or is another one, leaves the keys closed: they are opened with the recovery key, and then the node is told again how to open them.

The TPM is only touched by `oxhive-seal`, a service with root that has three questions (is there one, wrap, open) and keeps nothing. It runs `systemd-creds`, and
opens what it has just wrapped before anybody trusts it.

### A drive of another node

With the drive as a location here, and the recovery key of the node that encrypted it, this node learns the keys that are there (`POST /encryption/learn`). Nothing is written in the drive, which may still be of the
other node. From then on, the files of its disks can be imported like any other image, and the new machine is encrypted with keys of this node. In LVM or ZFS the disks are not files, and importing them from there is not done yet.

## How QEMU gets the key

It never is in the arguments of a program, in a file, or in its environment. A program that starts finds it in a pipe that it inherits, and reads it once. A machine that is running gets it
through its control connection when a disk is added, and it is taken away from there once the disk is open. The memory of the machine has the keys of its open disks for as long as it runs, so whatever writes that memory to a drive is refused for an encrypted machine.

## A machine that exists

`POST /vms/{id}/encrypt` encrypts its disks, on or off, one after another, each one in the location where it is. There has to be room for another copy of the largest one.

- **What was there is deleted, not erased.** In a drive that somebody takes later, parts of the open disk may still be there, and in an SSD nobody can be sure of erasing them. Who needs that
  should encrypt the machine, move its disks then to a drive that never had them open, and erase the old one completely or destroy it. The page says it before encrypting. The backups and copies that were made before stay as they were too.
- It is a new file, `disk-0.locked.qcow2` beside `disk-0.qcow2`, and the settings of the machine say which one is its disk. They change in one step, when both are equal: with the machine on, QEMU says so
  while it holds what the guest writes; with it off, both are read again and compared. If the power goes, the machine has one of them, whole, and the other one is deleted when Oxhive starts.
- **The open copy is never forgotten in silence.** It is written down in `open-copies.json` before anything is copied, apart from the list of files to delete. Until it is deleted, also after a restart, the page shows it as a problem with its
  path, `open_copies` in `GET /encryption` has it, and Oxhive tries again by itself. A location that answers cannot be removed while it has one; if its drive never comes back, the dialog
  that removes it says before which files stay there, and the log says it afterwards.
- If it is cut with several disks, some may be encrypted already. The machine works, and says that it is encrypted, so that nothing is done with it that an encrypted disk does not allow; asking
  for it again does the rest.
- Refused with its reason if it is a template or depends on one, is protected by high availability, is copied to another site, has snapshots, which the new disks would not have, or detached
  disks.

There is no way back in the page: a full copy without encryption would be one, and is not done yet.

An encrypted machine cannot be [copied while it runs](COPIES.md) or exported to a file yet: both are refused with the reason. It can be copied when it is off.

In a location [kept in several nodes](REPLICATED.md) disks cannot be encrypted yet, and an encrypted one cannot be moved there: both are refused.

An encrypted disk that moves to another location is copied as it is, if the machine is off, with the same key wrapped for the new location. With the machine on, it gets another key.

## Backups

They read the disk open, through QEMU, so what repeats is still stored only once. **So backups without encryption undo all this**: `open_backups` in `GET /encryption` says which of
the two repositories have none, and it is for the people who use them to decide; the machine is backed up all the same.

- What the guest overwrites while a backup reads is set aside in a file, as always. It is encrypted with a key that is only in memory: if Oxhive or the machine dies, nobody can read it, and nobody needs it.
- A machine restored from a backup has its disks encrypted if they were, with new keys of this node. If this node has not chosen how it opens them, or they are closed, it is refused and says so: nothing is
  restored open in silence.
- Restoring over a machine that is encrypted leaves it encrypted, even from a backup of before. Restoring only some encrypted disks over a machine that is not encrypted is refused.
- Trial restores work with encrypted disks too, with keys of the node that are deleted with them.
- It cannot be started directly from the backup, to have its disks arrive meanwhile: it was not tried, and it is refused.
- An older version of Oxhive says that such a backup is from an incompatible version, and does not restore it.

## Every place that opens a disk

One that is forgotten would fail with an encrypted disk, or write in the open what was encrypted. A test counts them in `crates/oxhive-vm/src`, and fails if one appears or goes without
changing this table. "Refused" is with its reason, before anything is touched.

| File | How many | What they do | With an encrypted disk |
|---|---|---|---|
| `confine/launcher.rs` | 1 | Opens the device of a volume for a program | Passes what is there, encrypted |
| `manager.rs` | 12 | New disk, start, snapshots, sizes | With its key. Sizes and lists of snapshots need none |
| `manager/android.rs` | 1 | The system of a new Android, written in its first disk | With the key of that disk |
| `manager/arrive.rs` | 5 | A machine that starts while its backup arrives | Refused |
| `manager/backup.rs` | 9 | Backups, and QEMU to read and write in them | With its key. What is set aside meanwhile has one that is only in memory |
| `manager/changes.rs` | 1 | What changed since a backup | Asks QEMU, which has it open already |
| `manager/copy_base.rs` | 5 | What the copies of a machine that runs share with it | Refused |
| `manager/copy_live.rs` | 2 | Copying a machine while it runs | Refused |
| `manager/export.rs` | 1 | A file with the disks of a machine | Refused |
| `manager/failed.rs` | 6 | Looks at the tables of a disk after its drive failed, and repairs them | With its key. The copy that is kept before repairing it is as it was, encrypted, and is compared byte by byte, without its key |
| `manager/hot.rs` | 5 | Adding, attaching and detaching while it runs; discs | With its key. A disc is never encrypted |
| `manager/import.rs` | 4 | Images that become disks, and the empty disks of a machine that starts while they arrive from VMware | One that Oxhive encrypted is opened with its key, and the new one has another. The rest are refused. Those that arrive from VMware are never encrypted, and one that is encrypted there is refused: they can be encrypted here once they are whole |
| `manager/keys.rs` | 3 | The volume with the keys of a pool | It has no disk |
| `manager/mend.rs` | 1 | Reads the disks again to repair a damaged backup of them | With its key |
| `manager/memory/moment.rs` | 2 | Returns to a snapshot with memory, or deletes one that was not finished | Refused before it begins |
| `manager/migrate.rs` | 11 | Moving to another node | Refused |
| `manager/move_disk.rs` | 10 | Moving to another location, and encrypting one that exists | With its key, or making one |
| `manager/put_back.rs` | 1 | Restoring over a machine | With new keys |
| `manager/queues.rs` | 1 | Asks QEMU for its version | It has no disk |
| `manager/replicas.rs` | 1 | A copy in another site | Refused |
| `manager/shared_copy.rs` | 2 | High availability | Refused |
| `manager/snap_rule.rs` | 2 | Which snapshots there are, and what they hold | Reads tables, which are not encrypted |
| `manager/storage.rs` | 11 | Finds what a disk needs, makes new ones, and makes them grow | Here the key is found, and it is seen whether the disk is the one that the machine says |
| `manager/storage/replicated.rs` | 1 | Counting the snapshots of a replicated disk before it grows or gets another | None there is encrypted: refused when it is created |
| `manager/storage/volumes.rs` | 4 | The volumes with the keys of others; how much of a volume is used, to move it | They have no disk; with its key |
| `manager/storage/safely.rs` | 1 | Makes a disk with all its blocks, where each write is kept | Never an encrypted one: it stays as it was, and it is said |
| `manager/template.rs` | 6 | Templates, clones and linked copies | A full copy has keys of its own, and is refused in a location kept in several nodes. Templates and linked copies are refused |
| `manager/trial.rs` | 1 | Starts a backup to try it | With new keys, for as long as it takes |
| `qemu.rs` | 5 | Runs `qemu-img`, with or without a key | Whoever calls it has its case here |
| `qmp/sockets.rs` | 4 | Hands files and sockets to QEMU | Passes what is there, encrypted. A disk kept in several nodes never is |
