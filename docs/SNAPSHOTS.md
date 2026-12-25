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
