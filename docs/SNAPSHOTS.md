# Snapshots

A snapshot is of all the disks of a machine at the same instant, and is on the same drive as the
machine. It is a way back after a mistake, not a backup: if the drive is lost, both are. How backups
are kept is in [PROTECTION.md](PROTECTION.md).

## On a schedule

There is a rule for the node, off until somebody turns it on, and any machine can have its own. It says
how often one is made and which ones stay, with the same words as the rule of the backups: the last
ones, and the newest of each of the last days, weeks, months and years.

| Usual problem | Here |
|---|---|
| Snapshots are left behind until the drive is full, and then every machine on it stops | Before it fills up no more are made, and it is said since when, which ones could be deleted and about how much that would free |
| Making room deletes what somebody was counting on | Lack of space deletes nothing that the rule was not going to delete. The rest is one button, with its dates before pressing it |
| A rule deletes what somebody made on purpose | Those made by hand are only deleted by hand, and nobody can make one that looks automatic |
| Nobody knows what "7 daily and 4 weekly" leaves until months later | The dialog shows what would go now, why each of the others stays, the space it frees, and what there will be in time |
| Snapshots of a machine that is off pile up, all the same | Only machines that are running get one. One whose time came while it was off gets it within a minute of starting |
| An attack from inside the guest waits until the good ones are gone | While its backups look like an attack, the rule deletes none, and says why |
| Machine 103 is deleted and the next 103 gets its rule | The rule belongs to the identity of the machine, which is never used again |

**Which ones are automatic.** It is in the name, `auto-TIME-SEAL`, where the seal comes from the
identity of the machine and the time. Nothing else is written down, so it cannot disagree with the
disks: it is still known after a restart, a move without copying the disks or a start on another node by high
availability, and an earlier version just sees snapshots. The seal is not a secret. It is there so
that a name chosen by a person is not taken for an automatic one; names that match are refused.

**What does it take up.** A snapshot takes up nothing when it is made, and grows with what changes
later. The tables of each qcow2 are read to know what only the old ones hold; what the current disk or
a newer snapshot also uses is not counted. While a machine runs they may be some seconds behind, so
the figure says "about". On volumes, where the space may not go back to the pool, it is what is free
again inside the disk.

**When the drive is filling up.** Less than a tenth free, and never less than 2 GiB nor more than 50.
The rule is applied first, because one that does not fit now may fit after it. If that is not enough,
the page of the machine, the storage page and the alerts of the node say it, and it is tried again
every ten minutes.

**What it costs.** QEMU goes over the tables of the whole disk to take or delete a snapshot, and the
machine stops meanwhile. How long is measured each time, and said in the task and in its page. With QEMU
8.2.2 and KVM, on a virtual server that was very busy with other work, with one disk whose tables are all in
use (allocated beforehand, without data):

| Allocated | Taken | Deleted |
|---|---|---|
| 20 GiB | 0.6 to 0.7 s | 1.2 to 1.9 s |
| 100 GiB | 2.6 to 3.6 s | 5.3 to 5.5 s |
| 400 GiB | 10 to 11 s, and 167 s once | 22 to 35 s |

It grows in proportion, so for a machine with several TiB one per day is better than
one per hour.

**What happens with the rest.**

| | |
|---|---|
| Moving to another node | Without copying the disks they go along. If the disks are copied it is refused while there are snapshots, as before, so the dialog says so before turning the rule on |
| High availability | The node that runs the machine makes them, with its own general rule |
| Rule of one machine | Goes with it, as the one of its backups does: see [PROTECTION.md](PROTECTION.md#a-machine-that-changes-node) |
| Backup, restore, copy, clone | They are of the current disks: snapshots are not in them. Restoring over a machine keeps its identity, so its rule goes on. A new machine gets the rule of the original: see [PROTECTION.md](PROTECTION.md#what-the-original-had) |
| Template | It does not run, so it gets none |
| Disk added later | The earlier snapshots are not of all the disks. They do not count for the rule and are not deleted by it |
| Containers | Not yet: the rule is for machines |

If the file with the rules is damaged none are made or deleted, and it is not written over.

## Suspending a machine

The machine stops, its memory goes to a file of the node and it goes off. When it is started it goes
on where it was, also if the node was restarted in the meantime.

| Usual problem | Here |
|---|---|
| The memory is written inside one of the disks, which grows and never shrinks | It is a file of its own, which goes as soon as the machine runs |
| A cut while it is written or read leaves a machine that neither runs nor starts | One small file says whether the machine is its memory or its process, and it changes in one step |
| After an update of QEMU it no longer goes on, and that is found out when starting it | It is looked at before anything is started, the reason is said, and it can start from its disks |
| The disks are changed meanwhile, and the memory of before destroys them | Whatever would change them is refused. If they changed all the same, that memory is not used |
| Anybody who reads the folder has the passwords of the guest | Only the account of Oxhive can read the file, and QEMU never opens it: it gets its contents through a private socket, so its confinement does not change |

**One side or the other.** The memory is in `memory/ram` of the folder of the machine. While
`memory/state.json` is there, the machine is that file, and a QEMU that is still alive has nothing that
is not in it: after a cut it is ended. Without it the machine is its QEMU: after a cut its guest goes on
and what was written is deleted. When it goes on, `state.json` is deleted after its memory was read
whole and its SHA-256 is right, and before its guest runs. So the same memory is never used twice, which
would damage the file systems.

**What is kept until when.**

| When it goes on | Oxhive is cut there | The node loses its power there | It fails there |
|---|---|---|---|
| Its memory is being read | It is still suspended | It is still suspended | It is still suspended |
| `state.json` is deleted, and its guest is told to run | Its QEMU has the memory, and is told again | **The memory is lost**: it starts from its disks, as after a power cut | If QEMU says that the guest has not run, `state.json` is written again and it is still suspended. If not, it starts from its disks, and it is said |
| Its guest runs | It goes on running | As any machine that was running | As any machine that runs |

The second line lasts as long as QEMU takes to answer, and at most 20 seconds if it refuses at first. Deleting
`state.json` only once the guest runs would close it and open a worse one: a power cut after the guest wrote to
its disks would leave a memory of before them that looks good. Files say when they changed, but that may not have
got to the drive, and volumes say nothing. A memory that is lost is a power cut; one used twice damages the disks.

The third column was tried by cutting the power of a server, itself a virtual machine with Debian 13 and QEMU 10.0.13, at five moments:
suspended, its QEMU started, its memory read, `state.json` deleted, and its guest running. Four times each, twice with a drive that lost
about half of what it had not been told to keep and twice with one that lost all of it. In the first three it was still suspended; in the
last two it started from its disks. What the guest had saved was there every time. A cut while a machine returns to a snapshot was not tried.

**With Windows inside.** Windows Server 2025 with 3 GiB and the guest agent, on a virtual server whose drive others were using too, so the times are approximate:

| | Suspended 30 s | Suspended 10 minutes, and Oxhive killed and started meanwhile | Snapshot with memory, and back to it |
|---|---|---|---|
| Written | 2141 MiB in 5.8 s | 2384 MiB in 5.9 s | 2229 MiB in 6.5 s, stopped for 292 ms |
| To go on | | 6.5 s | 5.3 s off |
| What its clock lost, put right afterwards | 42 s | 613 s, and within 0.02 s a minute later | 9 s |
| A program that writes numbered lines | None missing, one wait of 41.5 s | None missing, one wait of 612.6 s | |

In all of them it was the same start of Windows with the same processes, what a program had only in its memory was there, the network was back and its log had no error of disks.
The same was seen with [the six Windows installed from their disc](WINDOWS.md#from-their-disc), among them Windows 11 with Secure Boot and a TPM, suspended for one minute.
Not tried: BitLocker, and going on in another node.

**When its memory is of no use.** If the version of QEMU, the processor or the way of running it are not the
same. Then it can only start from its disks, as after a power cut, or wait until what changed is put back.

**The clock.** The one of the guest stopped with it. If its agent answers it is put right when it goes on,
and read again to see that it is. Without an agent nobody can: it falls behind by as long as it was suspended
until its own system asks the time, and meanwhile logins with tickets, certificates and databases may fail.
It is said before suspending, and after going on the page of the machine says how much its clock lost.

## Snapshots with memory

One action keeps the memory and all the disks of the same instant, with the TPM and the variables of the
firmware. Returning leaves the machine running from there.

The machine goes on while its memory is written. What it changes meanwhile is written again, and when
little is left QEMU stops it: there the snapshot of its disks is taken and the rest is written. If it
changes its memory faster than the drive takes it in, it is not left to go on for ever: once as much as
its memory has been written, it stops for as long as the rest takes. The task says for how long it
stopped, counted from when QEMU stops it, and in what.

Nothing of ours waits for the drive while it is stopped: the memory, the TPM and the variables are made sure
after it goes on, and the snapshot does not exist until they are. What stays inside is what QEMU has to have on
the drive for the disks to be of that instant. Measured with 2 GiB, 1.2 of them in use, a guest that writes
files all the time, QEMU 8.2.2, KVM, and a node with 6 cores and a load of 7 to 18:

| In ms | Drive up to 30 % busy | Drive that others keep busy, nearly always at 98 % |
|---|---|---|
| What it was writing to its disks | 19 to 64 | 160 to 4,042 |
| The snapshot of its disks | 84 to 130 | 407 to 3,024 |
| The last of its memory | 77 to 114 | 54 to 281 |
| To go on | 60 to 119 | 228 to 870 |
| **Stopped** | **303 to 402** (4 times) | **1,021 to 8,218** (8 times) |
| Until the snapshot is done | 14 to 20 s | 34 to 80 s |

They are two different drives, and these are measures, not promises. The worst seen was 9,572 ms, with another
6,326: a disk with 10 GiB written and five snapshots, on a drive that was itself a file on the busy one. With 8 GiB, 4 in use, it did not
stop for longer on the busy drive. What counts is the drive, and how fast the guest changes its memory if
that is faster than the drive takes it in.

QEMU has another way, which stops the machine at the beginning and writes each page before it is
changed. It needs `userfaultfd` for faults of the kernel, and with the usual settings of Ubuntu 24.04 only
root has it. Giving it to every QEMU makes attacks on the kernel easier, so it is not used. This way
was tried with 8.2.2, 10.0.13 and 11.1.4.

Returning turns the machine into a suspended one, with the disks and the memory of the snapshot, and
starts it. The file of the memory is read whole first, with the machine still running, and if it is damaged
nothing is changed. Nor if a disk is missing, its own or the one of the template to which it is linked. Then it is read again to load it, and only that and its disks have the machine off:
the task says both times. Reading it once would end the machine before knowing whether it can return. What is
to be done is noted before touching anything, so after a cut it is finished, and the
machine stays suspended at that instant until somebody starts it. Restoring only the disks is noted in the
same way. The settings go back too, because the memory only fits in the same machine: those it had
wait for the next time that it starts from zero.

**What was taken away does not come back by itself.** The settings of that instant may have a card in a network, a card without its
protection, a published port, a disc, a folder of the node, more processors or more memory than the machine has now. Then only whoever could
give it that today may return to that memory, and it is said before asking for the yes. Anybody else is told what it is and which permission it
takes, and nothing is changed. The disks can always be restored, because they bring no settings.

## Tried with a real system

Debian 13 with PostgreSQL 17, 2 processors and 1 GiB, on KVM, with UEFI and with BIOS. One program changes the database all the time,
and another writes numbers in order, each one saved before the next (`crates/oxhive-vm/tests/real/living.py`).

| | What was seen, each time |
|---|---|
| Suspended for 1, 5 and 45 s, and once with Oxhive restarted meanwhile | The same system and the same programs went on, without losing the connection to the database nor a number. It was written in 2 s, and the machine answered from 2.1 to 2.4 s after it was told to go on. Its clock was within 3 s of the right time |
| A snapshot with memory, while it worked | The machine stopped for 104 and 135 ms |
| Returning to it 20 s later | The same system and programs, with what there was before the snapshot and nothing of after it. It was off for 1.6 and 1.7 s |
| At the end | No complaint of the database nor of the kernel, and every table and index right |

The node itself was not restarted there, and the machine was suspended for no longer than those 45 s.

## What its system is told

A system that is put back in time does not know it. It repeats the random numbers that it already used, and a domain controller
gives again identifiers that others already have. So its machine has a number, in a device of ACPI that Microsoft describes
(VM Generation ID) and Windows and Linux look at. While the number is the same nothing happened; when it changes, the disks went
back or are a copy. There is nothing to choose and nothing to ask: Oxhive changes it.

| It keeps its number | It gets another |
|---|---|
| Switched off and on, or restarted | Returning to a snapshot of its disks |
| [Suspended](#suspending-a-machine) and resumed | Returning to a snapshot with memory: it is told while it runs, as soon as it goes on |
| Its settings change | A backup restored over it, all of it or some disks, and going back to what it had before. Also if it starts while its disks arrive |
| [Moved](MIGRATION.md) to another node, running or off, with or without its disks | A backup restored as another machine, or started from the backup |
| Started on another node by [high availability](HA.md) | A [copy](COPIES.md), of a machine that is off or running, whole or linked, and a machine made from a template |
| Taking a snapshot or a backup: the machine itself only goes on | One imported from a file or brought from another platform |
| | Its copy in another site, started there to go on or to rehearse |
| | A backup that is started to check it |

Whoever puts disks back leaves the machine without a number, and it gets a new one before it runs. So after a cut halfway it is told
once too often, and not once too few. A single disk that is taken out of a machine and put in again later does not change it.

- **Only machines of x86.** QEMU has no such device for ARM.
- **A machine from an earlier version** gets the device the next time that it starts from zero, and not before: a kept memory
  only fits in the machine that it was of. If it returns to a memory from before, it goes on without the device until it starts from zero.
- **In a cluster** it comes when every node has a version that knows it, so that machines can go on moving while they run. One
  that already has it does not move, while it runs, to a node with an earlier version: it is refused, and switched off it can go, after
  accepting what is lost.
- **Returning to an earlier version of Oxhive**: it does not know the device, so a memory kept with it cannot be used there. It is
  not lost.
- **Windows** has the driver since Windows 8 and Windows Server 2012. If its [system](SYSTEMS.md) is an earlier one it does not get the
  device, which it would show as unknown. If nobody chose the system of an old Windows, choose it.
- **A domain controller older than Windows Server 2012 does not understand it**: do not put one back in time by a snapshot. A newer one
  keeps the number in its directory. In a first trial, with a snapshot taken as soon as it was a
  controller and answered, returning to its disks was not noticed, probably because the number was not in its disk yet. So do not count on a
  snapshot of its first minutes.

Tried once with each, on QEMU 10.0.13:

| | What it did |
|---|---|
| Debian 13 (Linux 6.12) | It read its number in its memory. After a new start, a suspension and a snapshot it was the same, and nothing was said. Back to a memory, twice, its kernel said each time that it began its random numbers again, with the same programs running. Back to its disks, copied and restored from a backup, another number |
| Windows Server 2022 | It has its driver, "Microsoft Hyper-V Generation Counter", and shows nothing without one. The same number after a suspension and a new start, another after each return, to its memory and to its disks |
| The same, as the only controller of a domain, started again once before its snapshot | After returning to its memory, and to its disks, it changed the identity of its database (`invocationId`) and wrote events 1109 and 2170 in its log |

Not tried: a domain with several controllers, which is where it matters most, nor a controller of any other version.

## What happens with both

| | |
|---|---|
| Settings | Those of the hardware wait until the machine starts from zero |
| Moving to another node | Refused, with the reason: the memory is on this node |
| High availability | A protected machine cannot be suspended, nor return to a memory: it would be only on this node. A suspended one cannot be protected. A snapshot with memory can be taken, and on another node it only has its disks |
| Backup | Of the disks, and it says that they are as after a power cut. The memory is not in it |
| Clone | Of the disks, as after a power cut |
| [Export](EXPORT.md) | A suspended machine is not exported, and it says to resume it first. While one is being exported it is not suspended, nor is a snapshot with memory taken or returned to |
| Restoring over it, snapshots, new disks | Refused while it is suspended |
| Automatic start | A suspended machine goes on where it was. If it cannot, it stays suspended and says why |
| Devices of the node | A machine that has one cannot be suspended, nor keep its memory in a snapshot or return to one, and it says which. Nobody can put a real device back as it was. Snapshots of the disks go on working. A suspended machine is given none |
| Files that cannot be read | Of the machine: nothing of it is done nor cleaned, its memory included, and it goes on from there once they can be read. Of its memory: only that machine waits, with the reason. It can start from its disks if a person says so. Of a snapshot: its disks can still be restored. Of a return that was cut: it goes back to any of its snapshots |
| Returning to an earlier version of Oxhive | One that does not know what a suspended machine is would start it from its disks. The page of the updates names those machines before returning, so that they are resumed first |
| [Folders of the node](FOLDERS.md) | A machine that sees one cannot be suspended, nor keep its memory in a snapshot, and it says which and what to do. Given to a suspended machine, they wait until it starts from zero |
| Deleting | The memory goes with the machine, and with its snapshot |
| Room | It is asked for before beginning: the memory of the machine, and twice as much for a snapshot |
