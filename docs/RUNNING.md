# Changing a machine while it runs

What can change without shutting a machine down, what waits for its next start, and why nothing that
is written on a disk is lost on the way.

## What usually goes wrong elsewhere

- The settings are saved and the running machine keeps the old ones, or half of them. A mark says
  that something is pending, after the fact.
- A disk or a card is taken out of the configuration although the system inside never let go of it.
  From then on the page and the machine say different things.
- Places on the PCI bus are given again at each start, so after removing one disk the network card
  has another name inside and the machine comes back without a network.
- A detached disk is an "unused" file with a number, easy to delete by mistake, and it cannot be
  given to another machine without the command line.

## What changes now

| | While it runs | Needs the system inside |
|---|---|---|
| Disc in the drive | Yes | Only if it has the disc locked; it can be forced after it refuses |
| New network card (VirtIO) | Yes; a NAT card, only if it started with another one | No |
| A card of [another model](NETWORKS.md#the-card-that-a-machine-sees), new, taken out or to another network; or the model of a card | With the machine off | It has to have the driver |
| Published ports of a NAT card | Yes, without cutting anything; new ones may have to wait | No |
| Addresses and rules of a card in the same network | Yes, without cutting anything | No |
| Card to another network, or taken out, if it was added after the machine was made | Yes; what uses it is cut off | Yes |
| New disk (VirtIO), or attach a detached one | Yes | No |
| Grow a disk | Yes; its partition is grown inside | No |
| Detach a disk (VirtIO, added after the machine was made) | Yes | Yes |
| SATA disks, and the disks and cards that it was made with | No | |
| A disk [from SATA to VirtIO](#virtio-or-sata), or back | With the machine off | It has to have the driver |
| More processors, up to 4 times those it started with | On Linux nodes | It has to turn them on |
| More memory, up to 4 times what it started with (or 8 GiB more), and back down to that | On Linux nodes | Yes |
| Fewer processors, less memory than it started with | At its next start | |
| Priority, guarantees and limits ([how](RESOURCES.md)) | Yes | No |
| Firmware, order of start, virtual machines inside it | At its next start | |

The settings dialog asks the node (`POST /vms/{id}/changes/check`) and shows two lists, "Now" and
"From its next start", with the reason beside each thing that waits. It is the same code that then
makes the change, so they cannot disagree. `PUT /vms/{id}?at=now` first writes everything down as
waiting for the next start, and then moves each thing to the present as it succeeds. What fails, or
what is interrupted, is still waiting.

## Two people at once

The page sends the settings with those that it showed (`seen`), and the node compares three things: what
you were shown, what there is now, and what you want.

- What only you changed is saved. What only somebody else changed stays, and the page says what it was,
  who changed it and when.
- What both of you changed, each in another way, is asked about: "Keep theirs" or "Put mine". Until you
  answer nothing is saved, not even the rest, so a change is never left half made. What you wrote stays
  in the form.
- Network cards, tags and folders of the node are compared one by one. Two people can change two cards
  of the same machine. If both change the network or the address of one card, it is asked about.
- It is the same for a machine that is off and for what waits for its next start, for a container, and
  for a scheduled rule or a reaction. The value of a secret variable is never shown, so if two people
  write it, the last one stays and nobody is told.

Who and when come from the audit log, so they are only said to whoever may read it, and to you about your
own changes. If the log does not say it for sure, for example after going back to a snapshot, the page
says "somebody else".

A script gets a `409` with the same things: `clashes`, `theirs`, `now` and `joined`. To go on, send
`joined` with your choices put in it, and `now` as `seen`. A program that has decided from what it saw and
does not want anything joined sends `?revision=` instead, which refuses at any change. One that sends
neither replaces everything, as before.

Other settings are saved whole and are not joined: the rules of backups, snapshots and copies to another
site, the first configuration of a machine, its firmware security, the plans, the catalogue, the access of
a user, the company account, the directory, remote access and the prices of the costs. If somebody changed
them since you opened the window, nothing is saved and the page says "Somebody changed it in the
meantime". What you wrote stays in the window. Saving again puts it in the place of theirs; closing it and
opening it again shows what there is now.

## Confined machines

A confined QEMU ([how](CONFINEMENT.md)) only reaches the files it started with. A disk or a disc that is
added is opened by the server and handed over through the control socket. The disks of templates that a
linked one is made from are handed only to be read. They are given back when the disk or the disc goes.
The same is done with the interface of a card in a bridge or in a network of the node.

NAT is different, because QEMU itself connects to the network. If the machine started without a NAT
card, it has no permission to, and nobody can give it later. Since Landlock 4 (Linux 6.7) it can only
publish the ports it started with. Both wait for the next start, and it is said before saving.

## Machines from a disc for ARM

They have no empty ports yet: disks, cards, processors and memory change with the machine off. The disc
changes while it runs if it started with one.

## Places that do not move

Each machine starts with PCIe ports, some of them empty, and a CD drive even without a disc. A new one has 4. If less
than two would be free when it starts, or it is given devices of the node, it has 16 from then on: when it says that
it has no place left for another device, shutting it down and starting it gives it more. The machines of the versions
that gave 16 to all keep them. The port of each
disk and card is written in its configuration (`seats`), and so is the number of each disk, which
names its file, its device and the disk that people see. When one goes, the others keep theirs, also
after shutting down, in a copy, in a restored backup and on another node.

What a machine is made with goes on the root bus, and its ports start empty (`rooted` in its shape). A port is what lets a
device come out while the machine runs, and its system can do that too, at any moment and without asking: what is on the
root bus has no such switch. So the disks and cards that it was made with change places, networks or owners only with it off,
and what is added later goes to a port and can come out. With more than 21 between disks and cards, the last ones go to
ports from the beginning. In a copy, a backup that is restored, a snapshot with memory and another node, everything stays
where it was. A machine that is imported from an export of Oxhive with its cards in ports has them in ports.

Such a machine has nothing else that QEMU would add by itself (`-nodefaults`), nor the port that QEMU opens for the tools of
VMware (`vmport=off`). The ones from before keep what their systems have already seen.

Machines made before this keep every device where it was: their places are computed as QEMU used to
do it, and written down at their first start. New disks and cards go to ports. Because of that, the
cards that such a machine already had can only be changed for others at its next start.

Why not 16 always: Linux says some ten lines on its serial console of each port, also of the empty ones, and QEMU takes them
letter by letter. In a server that is itself virtual that is seconds at each start. On a real server it has not been measured.

A node with an older version would build the machine in another way, so it is asked first, and the
move is refused with that reason.

Devices in ports speak only the modern form of VirtIO. A guest with a Linux older than 4.0, or
with VirtIO drivers as old as that, does not see them: SATA is there for its disks.

## Processors and memory

A machine starts with room to grow: free places for processors, and a `virtio-mem` device that holds
nothing until it is asked for. Neither goes over what the node has. It is only a place: a machine
moves with it to a node with less memory than that, and there it can be given what is free. Memory
given later can be taken back; what it started with cannot.

On a node set to never promise more memory than it has (`vm.overcommit_memory=2`), that room would be
taken from the other machines before anybody used it. There machines start without it, and more memory
waits for the next start. A machine that already had it and moves there needs that much to be free.

The guest decides. Linux takes memory since 5.8 if it has the `virtio_mem` driver. If nothing is taken
in 10 seconds the request is withdrawn, the operation says so, and the change waits for the next start.
If only a part is, the page shows how much it has. A Linux from before 5.16, as that of Ubuntu 22.04,
does not know a rule that QEMU asks for by default, and refused the whole device: it is not asked for
in machines that started with this version or a later one.

Some systems leave what is new off, Debian 12 also the memory: QEMU counts it as taken, and nobody can
use it. With the guest agent the node turns on the processors and the memory that it gave, nothing else,
and says how much is in use if it could not. It does it again after the system restarts by itself.
Without the agent it cannot know, and the operation says that it may have to be done inside.

A machine that grew moves to another node, which starts it with everything from the beginning. Its
processors are always added in the same order, so both sides agree on which ones they are, and its disks
keep the queues they had: QEMU would give them one for each processor, and refuse the move.

## Taking something out

The guest is asked, and it is only out when QEMU says so. If the guest does not answer in 10 seconds
the operation fails and says it, the disk is still in the machine, and the page shows that it is
waiting. If the guest lets go later, or restarts, the node notices and writes it down by itself.
Meanwhile the machine cannot move to another node, because both would have to agree on what it has.

Linux lets go of a disk even if a file system is mounted on it. If the machine has the guest agent,
the node asks it first and refuses while the disk is in use, unless the person insists. Some agents, as
that of Gentoo, do not say on which disk each file system is. Unless its place shows that it is another
disk, that is not known, and it is refused in the same way, with the file systems in doubt; so is it if there is an agent
that does not answer. Without an agent it cannot know, and the dialog says to unmount it first. No agent
tells of what uses a disk without a file system of its own on it: swap, a volume group, ZFS or a database.

## Detached disks

They stay in the page of the machine, with their size, their location and since when. They count as
used space in their location, and they are never cleaned: only "Delete", with its confirmation,
deletes one. A machine that has them can neither be deleted nor move to another node nor be
protected by high availability until they are attached, given or deleted. Copies and backups do not
include them.

Given to another machine of the node, the file changes owner in steps written in a journal
(`handing.json`), which is finished before the next change of disks, or when the server starts again.
Until then neither machine can be deleted or moved, and nothing cleans the file. A disk with snapshots has to be
attached back first, because they belong to moments of its machine.

## VirtIO or SATA

VirtIO is faster, and SATA works with systems that have no driver for it. With the machine off, a disk
changes from one to the other in its menu, "Change to VirtIO", or with `POST /vms/{id}/disks/{index}/bus`.

- Nothing in the disk is touched and it keeps its number, so its file, its turn to start, its snapshots, its
  backups and its alerts are the same. The other devices do not move.
- A machine brought from VMware or Proxmox VE may have its disks on [the controller that it had there](BRING.md#the-controller-of-its-disks). They go to VirtIO, or to SATA, in the same way, and can go back to it.
- The system inside needs the driver when it starts, and Oxhive cannot know if it does. For Windows
  there are [some steps first](WINDOWS.md#its-disk-to-virtio). If it does not start, the disk goes back
  to SATA and is as it was.
- SATA has room for disks 0 to 4. One with a higher number was made as VirtIO and stays so: with another
  number its backups and snapshots would be those of another disk.
- A VirtIO disk goes to a port, like a new one. If it is the first disk it goes where the oldest systems
  start from, unless another VirtIO disk of the machine is in a port: then it goes to a port too, so that its
  system sees the same model of disk that it already has a driver for.
- Settings that wait for the next start go on waiting. If they would not allow it, it is refused.
- Going back to a snapshot does not change how the disks are connected. If the snapshot is from before the
  system had the driver, change the disk back to SATA. Restoring the whole machine from a backup brings
  the disks connected as they were in it.
- A protected machine has to leave high availability first, as for any change of its disks.
- An earlier version of Oxhive reads it as any other machine, and starts it as it is.

## Discs

The new disc is opened before the old one is taken out. If the guest has it locked, it is asked for it,
and only after it refuses does the page offer to take it out by force. In a Linux that does not watch
its drive, the first read after a change can fail once; the next one is right.

## If the server dies

A disk file that QEMU may have open is always in the configuration: a new disk is first detached,
then plugged, then a disk of the machine. After a restart the node compares with QEMU and settles
the difference. The tests end the server after plugging, after unplugging, and at each step of giving
a disk to another machine, and then the one that starts again also at each step; after each start there
is one file for each disk, whole, and one machine that has it.

What those tests do not show is a power cut. In them the server stops at a step and another one starts
on the same data, so everything written before is there. After a power cut the drive may have lost what
it had not finished writing. The configuration, the journal and the folders are written through to the
drive in order for that reason.

It was tried by cutting the power of a server, itself a virtual machine with Debian 13 and QEMU 10.0.13, at ten steps of adding a
disk, plugging and unplugging it, detaching it and giving it to another machine. Eight times each: with the disk in the data folder or in
another storage location, and with a drive that lost about half of what it had not been told to keep, or all of it. Each time every disk was in one machine, and only one.

## Backups

A restored machine keeps the numbers of its disks. A backup is not restored over a machine with
detached disks: they are not in it, and one of them could have the number of one that is. Disks are
chosen by their number, not by their order. If a disk of the backup would be where a card is now, the
disk goes to another port. While what the machine had before is still kept, or its disks are arriving
from the backup, its disks do not change.

## High availability

Other nodes may start a protected machine from the copy of its configuration that they have. Its
disks, its settings and the disc that it gets are not changed while it is protected; the disc can be
taken out.
