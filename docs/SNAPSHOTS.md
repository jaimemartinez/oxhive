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
| Rule of one machine | Stays in its node, as the one of its backups does. Where it moves to, the general one counts |
| Backup, restore, copy, clone | They are of the current disks: snapshots are not in them. Restoring over a machine keeps its identity, so its rule goes on |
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

**When its memory is of no use.** If the version of QEMU, the processor or the way of running it are not the
same. Then it can only start from its disks, as after a power cut, or wait until what changed is put back.

**The clock.** The one of the guest stopped with it. If its agent answers it is put right when it goes on,
and read again to see that it is. Without an agent nobody can: it is late by as long as it was suspended
until its own system asks the time, and meanwhile logins with tickets, certificates and databases may fail.
It is said before suspending, and after going on the page of the machine says how late it was left.

## Snapshots with memory

One action keeps the memory and all the disks of the same instant, with the TPM and the variables of the
firmware. Returning leaves the machine running from there.

The machine goes on while its memory is written. What it changes meanwhile is written again, and when
little is left QEMU stops it: there the snapshot of its disks is taken and the rest is written. If it
changes its memory faster than the drive takes it in, it is not left to go on for ever: once as much as
its memory has been written, it stops for as long as the rest takes. The task says for how long it
stopped.

QEMU has another way, which stops the machine at the beginning and writes each page before it is
changed. It needs `userfaultfd` for faults of the kernel, and with the usual settings of Ubuntu 24.04 only
root has it. Giving it to every QEMU makes attacks on the kernel easier, so it is not used. This way
works the same with 8.2 and 10.0.

Returning turns the machine into a suspended one, with the disks and the memory of the snapshot, and
starts it. The file of the memory is read whole first, and if it is damaged nothing is changed. What is
to be done is noted before touching anything, so after a cut it is finished, and the
machine stays suspended at that instant until somebody starts it. Restoring only the disks is noted in the
same way. The settings go back too, because the memory only fits in the same machine: those it had
wait for the next time that it starts from zero.

## What happens with both

| | |
|---|---|
| Settings | Those of the hardware wait until the machine starts from zero |
| Moving to another node | Refused, with the reason: the memory is on this node |
| High availability | A protected machine cannot be suspended, nor return to a memory: it would be only on this node. A suspended one cannot be protected. A snapshot with memory can be taken, and on another node it only has its disks |
| Backup | Of the disks, and it says that they are as after a power cut. The memory is not in it |
| Clone | Of the disks, as after a power cut |
| Restoring over it, snapshots, new disks | Refused while it is suspended |
| Automatic start | A suspended machine goes on where it was. If it cannot, it stays suspended and says why |
| Devices of the node | A machine that has one cannot be suspended, nor keep its memory in a snapshot or return to one, and it says which. Nobody can put a real device back as it was. Snapshots of the disks go on working. A suspended machine is given none |
| Deleting | The memory goes with the machine, and with its snapshot |
| Room | It is asked for before beginning: the memory of the machine, and twice as much for a snapshot |
