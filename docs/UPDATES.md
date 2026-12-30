# Updates without stopping machines

*Nodes*, *Updates* changes the version of Oxhive on a node while its machines go on running. If the new
one does not work, the one before is put back by itself. `oxhive-update` does it: a small service with
root, in `crates/oxhive-update`.

## What goes wrong elsewhere

- **Everything is restarted at once**, so an error in one part leaves the node without any of them, and nobody
  knows which one it was.
- **There is no way back.** The version before is no longer anywhere, or it cannot read what the new one
  already wrote, and that is found out after returning.
- **A power cut in the middle** leaves files of two versions.
- **It says that it ended well because the installer did**, not because what it installed works.

## How it goes

1. **The package is uploaded** with its signature: the same `.deb` as always and the `.minisig` that
   [minisign](https://jedisct1.github.io/minisign/) makes for it. The service keeps its own copy, checks who
   signed it, that it is for this computer, that it is newer, that it can read the data, that there is space and that the
   system has what it needs. Nothing is installed.
2. **The installed version is kept** as a package. If it did not come through here, it is made again from what dpkg
   has written down.
3. **The files are changed** by dpkg, with the lock that apt takes. The processes go on with the old ones.
4. **Module by module**, each one is closed as with Ctrl-C and the supervisor starts it again, now with the
   new file. It has to say that it is healthy and stay so for five seconds before the next one is touched. The services with root
   go first, the one that has the machines goes after the other modules, and the supervisor goes last.
5. **All of them are watched for 20 seconds.** If none restarts, it is done.

A service that the version before did not have is started by the package itself, unless its unit comes disabled. One that somebody
stopped or disabled stays so. If the version before comes back, that service is stopped before its file goes, and it counts as new the
next time. The same goes for one that another service brings, such as `oxhive-front`, which `oxhive-net` starts. The package writes down in `/var/lib/oxhive-update/new-units` which version did not have each one.

With the first thing that fails, the files of the version before are put back and the modules that had changed
change back in the same way. If that does not work either, it stops there, says both reasons, and
asks for a person: the machines go on running.

A module that already did not work before is not asked to work after. A machine that ended meanwhile is named,
without saying that it was the update: it could have shut down by itself.

## Node by node

*Update several nodes* does the same on the nodes that are managed from this one, one after another, and on this one
last. It is written in `DATA/rollout.json` before each step, so it goes on after this node restarts.

1. All of them are looked at before touching the first: that they answer, that they trust a key and that no other update is under way.
2. The node gets the package and checks it by itself, as if it had been uploaded there.
   The versions up to `0.1.0+20261225.203127` fail when another node sends it to them. Update a node that has one of those
   once on its own page. After that it can be done from here.
3. With high availability, it is put in [maintenance](HA.md#maintenance) and its machines move away. If something
   cannot be moved without shutting it down, or there would be a risk, it stops: that is for a person to decide. Without high availability, or if it was not
   asked for, its machines go on running there.
   Before beginning, the page says [who would lose some machine](ACCESS.md#when-the-machine-goes-to-another-node) with the nodes as they are then,
   and beside each node who was going to when it was emptied. It does not stop for that.
4. It is updated as described above, and its maintenance ends.

Before 3, and again just before 4, it waits until every [replicated disk](REPLICATED.md) that the node knows of says **Complete**, and the page says which one it waits for.
While a node restarts, what is written does not reach its copies, and it gets them afterwards. If the next one restarted before that, the disks would stop, and with only two copies there may be none at hand with the latest.
What a node says of a disk can be a minute old, so it waits until each one was looked at again: some 30 seconds for each node, also when all is well. If what they say does not change in two
hours, it stops there. **Stop after this node** also ends the wait. After the last node, this one, nothing waits.

**With your own hands, wait for the same**: between one node and the next, also to restart it for a kernel, look in the page of the replicated location until all its disks say **Complete**. The
[plan of a maintenance](HA.md#maintenance) does not look at it.

**It stops at the first problem**: the nodes after it are not touched, those before keep the new version, and the one that failed stays in maintenance,
with its reason. A version works with the one before it in the same cluster only if whoever publishes it
tried it: that is not checked. It is done in the name of whoever asked for it, and stops if they may no longer do it.

## After a cut

Each step is on the disk before it is made. If the power goes, the service runs before all the others at
the next start, and leaves the files of **one** version whole:

- the one before, if it can read the data of the new one;
- the new one, if it cannot.

Then the rest starts, every module is checked, and only then is it said how it ended.

If the volume of `/var/lib/oxhive` is not mounted, it is not known which of the two can read the data. Then nothing is chosen: the service tries again every 10 seconds, and ends when somebody
mounts it. In a node installed with the image the order is written in the unit, because that volume does not hold the start of the node.

## The format of the data

Each package says a number, `Oxhive-Data`, in its control file. It goes up when the version before could not
read what the new one writes.

| New one | What happens |
|---|---|
| The same number | It can go back, by itself or from the page |
| A higher one | It has to be accepted that there is no way back. If something fails, it stops and asks for a person |
| A lower one | It is refused: it would not understand the data |

This is a promise of whoever makes the package. Nothing checks it when it is installed.

### The replicated disks

Only some nodes have them, so their format does not count in `Oxhive-Data`. The format is 1. A later version that
changes it has to write the new number in `/var/lib/oxhive/store/data-format` before it changes anything; without that
file it is 1. The package says in `Oxhive-Store-Data` the newest one that it reads (1 if it says nothing). A version that
does not read the one of the node is not installed: not by itself after a failure, not after a power cut, not from the
page. It is looked at when it is going to be done, because it can change at any time. If the file cannot be read, there
is no return either.

During an update it is the version before that decides, so one from before this field does not look at it. An older
package installed by hand with `dpkg` is not stopped by this either.

### A cluster half updated

Finish the update of all the nodes in the same day. While one of them has a version from before the cluster kept [who has access to
each protected machine](ACCESS.md#what-the-cluster-knows-of-a-protected-machine), a machine that starts on another node after a
failure can lose the access that its tags gave, and the groups of its networks. Tasks and an alert say it, and it is accepted
by hand. Nobody gains access by it.

### A machine that a version cannot read

The configuration of a machine may have a setting that an earlier version does not know: it is not in every
machine, so it does not change the number. The package says in `Oxhive-Machines` which settings and values its version
understands (the program writes that list itself, from the code that reads them), and the page tells, before
going back, which machines the earlier version would not read. Versions without that field cannot be known about, and
the page says so. **They do not open their page at all if they meet such a machine**, though the machines go on running;
it is cured by installing the newer version again.

It also names the [suspended machines](SNAPSHOTS.md) if the earlier version does not know what that is: it would
start them from their disks, so they have to be resumed first. The same with the [copies of a machine that was
running](COPIES.md) that still share its disks or pass for it.

The same field has `node:services` if the version gives [services of several machines](FRONT.md). The page says by name
which ones stop with a version that does not. They are kept, and the networks do not notice.

The [rules for what may leave a machine](../crates/oxhive-net/README.md#what-may-leave) are not of any machine, and are
told apart in the same list (`network-exits`). An earlier version does not apply them, and the page names them before going back.

The page also tells before going back which programs the [firewall of the node](SETUP.md#firewall) closes: a version without that module leaves them open again.

From the first version with that field on, only that machine waits, and it is shown with its reason and what can be
done. Meanwhile:

- Its number is not used again, and nothing in its folder is changed, deleted or cleaned.
- If it runs, it goes on running. It can be shut down or switched off, but not started again.
- Its automatic start and its backups fail with the reason, so that they are not missed in silence.
- High availability neither starts it here or elsewhere nor takes it for one that is gone. Its guard goes on being extended.
- Its disks count as in use. If it cannot be known which ones they are, no volume of a storage location is
  deleted, no location removed and no template deleted until it is.

Its files are looked at again every few seconds, and once they can be read it comes back by itself.

### What the server reads when it starts

| File | If it cannot be read |
|---|---|
| `vms/ID/config.json`, `swap.json`, `before/`, `runtime.json`; `protected/ID.json` | That machine waits, as above |
| `moves/*.json` | The machine of that migration waits, and the other node gets no answer about it. After repairing it, the server has to be started again. If not even the number of the machine can be known, the server does not start: it could be running on the other node |
| `leftovers.json` | It is put aside, and disks that were left over have to be deleted by hand |
| `open-copies.json` | It is put aside, and the log says so: if a machine was being encrypted, its copy without encryption may have to be looked for by hand |
| `tasks.jsonl`, `tasks.next`, `tasks.open` | The lines that can be read stay. Numbers go on from the clock, so that none is given twice |
| `reopened.json` | It starts again empty: the next moves are expected by what is measured just before them |
| `users.json`, `admin.hash`, passkeys | The server does not start: it would not know who may come in |
| `server-id.json`, `locations.json`, `shared.json`, `nodes.json`, `node.pem` | The server does not start: it would not know which disks are its own, nor which nodes it trusts |

In the last two rows the message names the file. They are written whole or not at all. Fields that are not
known do not matter there, except in `users.json`: what is not understood could be a limit of what somebody may do. So a
version that writes a new field in that file has to raise `Oxhive-Data`.

## Who can do it

Whoever administers the whole node, from the page or the API, and what they do goes to the audit log. But the VM manager
runs without privileges, and whoever took it over could ask for the same. So `oxhive-update` does not trust it:
it only installs what one of its keys signed, never an older version, and only
goes back to the one that was running just before.

The keys are public keys of minisign, in files `.pub` in `/etc/oxhive/update-keys` (of the node) or
`/usr/lib/oxhive/update-keys` (of the package). **There is none yet**: whoever publishes Oxhive has to make
one, keep its secret part away from the servers that build, and put the public one in the package. Until then the page takes no package,
and Oxhive is updated with `apt` or `dpkg`, which restart all of it at once.

## The system under Oxhive

`unattended-upgrades`, a program of Debian, installs the fixes of the system once a day. The image brings it on, and in any other node of Debian
[How the node should be](SETUP.md) says how it is and repairs it. It takes packages from two places, by the name of the installed version (`trixie`):

| From | What comes |
|---|---|
| `trixie-security` | The security fixes, on the day. Those of the kernel come here |
| `trixie` | The revisions of the same version (13.7, 13.8...), every few months. **Those of QEMU, of its firmware and of its network come mostly here**: the package of QEMU in `trixie-security` is older |

- **Never another version of Debian.** The names are those of the version. With `stable`, which its archive also has, one day it would be another one, so the page says that such a rule is wrong.
- Neither what Debian is still trying (`trixie-proposed-updates`) nor what it brings early (`trixie-updates`, which goes into the next revision).
- **The node is never restarted by it.** A new kernel waits until a person does it.
- **A machine that is on does not notice.** The packages of QEMU stop nothing when they are changed, and a machine goes on with the program that it started with. It takes the new one when it is shut down and started.
- Moves of running machines, and memory that was kept, need the same version of QEMU or a later one, by its first two numbers, and exactly the same one if the machine has [all that its node has](PROCESSORS.md). In Debian 13 all are 10.0, so a revision does not get in the way. To 11.1, that of its backports, no machine goes while it runs from the revision 10.0.13, by a [known fault of QEMU](PROCESSORS.md) that is said before.
- An update of Oxhive waits for it to end, up to 5 minutes.

## Limits

- If a change of the data has no way back, each node is updated from its own page.
- Only the Linux package, which is also what the image has. Not on Windows.
- It does not look for new versions: Oxhive asks nobody outside anything.
- QEMU and the system are updated by the packages of Debian, [by themselves](#the-system-under-oxhive) or with `apt`. The machines keep the QEMU with which they started.
- A machine that was [arriving from a backup](STORAGE.md) keeps the program that reads it, of the version before. If that program is of one that did not yet
  tell its own errors from those of the drive, a failure of the place of the backups is taken for one of the drive that the machine arrives to: it waits, that disk
  is never taken for whole, and the machine has to be made again from its backup. Let it finish arriving before updating, or stop it and start it again afterwards.

## Not proved yet

- **Several nodes**: only in tests that imitate them, never with real nodes and a real maintenance.
- **Signatures of the real minisign**: only those of our own signer, which writes the same format.
- **A power cut with a drive that has a memory of its own**. Until now the trial only killed the test machine: that loses what its system had not
  written yet, but what it had written and not flushed stayed, and a real cut can lose that too. The trial now has a drive that loses it, one block of 4 KiB by one and in any order
  (`packaging/trial/forgetful.py`), and it has not run yet.
- **Drives that lie**: one that says it has saved something and has not can leave files of two versions, or none. No program can prevent that.
- **Real machines at work**: the trial of an installed node changes the version with a real QEMU running, but with nothing
  inside. In the trial of the package a process with its name stands for one.
