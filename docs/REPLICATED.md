# Disks replicated across nodes

A **replicated location** keeps each disk on several nodes at once. If the node of a machine dies, the
machine can start on another one with everything that it had been told was written. It is the work
of a process of its own, `oxhive-store`, one on each node.

**Experimental.** It has been tested by breaking it on purpose: in a simulator, with real processes on one
computer, cutting the power of a virtual machine with three nodes inside, and cutting it at once in three
virtual servers, each with its own drive that loses what it was not told to keep, while a database writes, while its disk
grows, and again while they start (`crates/oxhive-store/tests/real/three_servers.py`). Never with the power of
real drives, nor for months. Keep [backups](../packaging/README.md) of
what is in it: copies are not backups, because what is deleted is deleted in all of them.

## What it promises

Each disk says how many **copies** it has and how many **failures** it survives.

| Copies/failures | Nodes that it needs | If one node fails | Space |
|---|---|---|---|
| `3/1` | 3 with data | It goes on, and still has two copies | x3 |
| `2/1` | 2 with data and one that votes | It goes on, with one copy until the node returns | x2 |
| `5/2` | 5 with data | It goes on, also with two fewer | x5 |
| `2/0` | 2 with data | **It stops** until the node returns. Nothing is lost | x2 |
| `1/0` | 1 | It stops. If its drive is lost, so is the disk | x1 |

- A write that the guest was told is safe is in all the copies that count, on the drive and not only in
  memory. That is so for every write, not only when the guest asks for it.
- Only one node can use a disk at a time. The others refuse the writes of one that lost it, even if
  that one does not know yet.
- What is read is the last thing written or an error, never something old or damaged.
- When it cannot be sure of that, it stops and says why. The machine waits; it does not get errors.

### Two nodes are not enough to go on alone

When two nodes stop hearing each other, neither can tell whether the other one died or only the
cable did. If both went on, there would be two different disks. So with only two nodes a disk is `2/0`: it
survives the loss of a drive, but stops when either node is away.

A third node that only votes (a **witness**) solves it. It keeps no data, so any small computer
paired with the other two is enough, but it has to be a third computer: inside one of the two it
would be worth nothing.

**The witness of a cluster of two nodes is not that one.** [That one](MEMBERS.md#a-third-vote-for-two-nodes) keeps blocks that it cannot read, and does
not understand what it is asked. Here the third node has to decide: it keeps for each disk the highest use that it promised, and refuses lower ones. So a computer with
`oxhive-witness` makes high availability possible with two nodes, but not `2/1`. What it would take to use one for both:

- Keep what the third node knows of each disk (its promise, its guard and whether it is healthy) in a file of the witness with a half for each node, by the same rules as
  the third vote: write, wait, and only then read the other half. `crates/oxhive-cluster/src/third` does that for one log, and it would be one small file for each disk.
- A `Transport` in `oxhive-store` that answers for that third node from such a file, and a `Member` without a paired node, which the versions of today refuse.
- The simulator of the store with that third node instead of a real one, with the same faults as for the third vote. This is most of the work: what is confirmed
  with one copy alone depends on that answer.

Until then, two nodes that keep their machines in a replicated location need a third computer with Oxhive for `2/1`, and that one also votes in the cluster.

## Setting it up

1. Pair every node with all the others, in "Paired nodes", and let this one administer them.
2. In "Storage", "New replicated location": which nodes and on which drive of each, how much space
   each one gives, and how many nodes can fail. Which node votes, the number of copies and the
   addresses come from that.

If the nodes have a firewall between them, open TCP port 14793.

It is then one more location: for new machines, copies, restored backups, and to move a disk to and
from it, also while the machine runs. A disk can ask for something other than what the location says:
the page offers what its nodes allow, and in the API it is `"location": "safe:2/0"`. Moving a disk to the
same location with other numbers changes them.

Creating the location tells each node separately, with the permissions that each one grants. If one
of them refuses, it is said by name, and trying again does no harm. If the page was closed or the power went
before all of them had it, the location is in the list with the nodes that lack it as "Not reachable": "Finish adding"
in the menu of each one ends it.

**What is written first.** A node prepares an empty folder for the copies, writes the location down
(`store/pools.json` in the data folder) and only then opens that folder, and this order has to stay. A folder that was
opened once cannot be prepared again, because it may have the only copy of something. With the other order, a power cut between the two left a folder in use by a
location that the node did not know, and every new try was refused. In this order a cut leaves
either an empty folder that can be prepared again when it is asked again, or a location written down, whose folder the
service opens when it starts.

## What the page says

| State | Meaning |
|---|---|
| Complete | Every copy has everything |
| Rebuilding | The machine works and a copy is being completed, with what is left. One more failure than usual may stop it |
| At risk | It works, but one more failure would stop it or lose data |
| Stopped | It cannot be used now, and why |
| Checking | Not known yet. It is never shown as well when it is not known |

## Failures

| What happens | What the machine sees | What Oxhive does |
|---|---|---|
| Another node dies, or its cable is cut | A pause until it is given up, of some seconds at most | Goes on without it. When it returns, only what it missed is copied |
| `oxhive-store` of this node dies or restarts | A pause until it is back | QEMU connects again and repeats what was not answered. Up to 5 minutes; after that, the machine is paused, and [goes on where it was](#away-for-more-than-5-minutes) when a person resumes it |
| `oxhive-store` of another node hangs without dying | The same as if it had died: a pause of a second or two at most | Goes on without it. When it wakes up, it gets what it missed |
| `oxhive-store` of this node hangs | A pause of 7 to 9 seconds (measured in a virtual machine with other work: 6.6 to 8.8) | It tells systemd that it works once a second. After 5 seconds without a word, systemd kills it and starts it again. If another node took the disk meanwhile, the one that wakes up finds that it is no longer its owner |
| The manager dies or is upgraded | Nothing | Nothing: the disks do not depend on it |
| Too many nodes away | It waits | Goes on by itself when enough of them return |
| The node of the machine dies | It is off | It can start on another one ([below](#starting-on-another-node)) |
| A node returns with old data | Nothing | It does not count until it is up to date |
| A damaged block | Nothing | It is read from another copy, and written again |
| All the copies of a block are damaged | An error in that block | Says so. It never makes up the contents |
| The last version of a block is damaged in every copy, and one node still has other data there, such as a write that was cut short | An error in that block | That data is [put aside](#what-is-put-aside), not written over |
| A node is full | The machine is paused, as with any other drive that is full | Goes on after there is space |
| Most nodes lost something that they had confirmed, as with drives that say that they keep what they do not, and the one that remembers is away | It is started from an earlier moment | If the disk was not used without it, that node brings everything when it returns, so **wait for it before starting the machine**. If it was used, the disk stops when that node returns and waits for a person: "Go on with what there is" gives up what only that node has. Nothing writes over it until then. Nothing takes its data instead. Some cases [are not covered](#when-more-than-half-forget) |
| A node will never return | Nothing | "Replace" puts another one in its place, which gets its copies from the rest |

The page and the [alerts](../crates/oxhive-watch/README.md) say that a copy is missing from the first
moment. With nobody using the disk, completing it is left to the node that had it last, whose machine may be
about to come back; if that one does not do it, another one does after two minutes.

A copy is completed at up to 100 MiB/s, and all that is stored is read and checked at 8 MiB/s
continuously. `--repair` and `--scrub` change it.

A node that was replaced can never come back. If it does, the others do not listen to it.

#### Away for more than 5 minutes

QEMU waits 5 minutes for `oxhive-store`, and then pauses the machine. With any other drive it could only be stopped by force and started, because
a drive may forget what it had said that it kept. Here everything that was confirmed is in the drives of the nodes, whatever ends afterwards, and QEMU keeps what was not answered and asks for it again.
So once the storage page says that the location works, **Resume** has the machine go on where it was, with its memory. It is the same after an error that `oxhive-store` gave, such as a damaged block: if it is still damaged, the machine pauses again.

Oxhive does not resume it by itself. When a person asks, it looks first, and refuses:

- if `oxhive-store` does not answer yet, or the disk is stopped or waits for a decision. Nothing is lost by that: try again later.
- if, since the machine started, somebody chose "Go on with what there is" for that disk. Its system may believe saved something that was given up, so it has to be stopped by force and started.
- if another node took the disk meanwhile. The machine pauses again, and has to be stopped by force.

A machine protected by high availability does not wait for anybody: it is stopped by force and started again.

If the machine was still arriving from a backup or from another platform, and the copy of what it lacked was stopped by such an error, that disk is taken for incomplete, as with any other drive.

#### What is put aside

When the last confirmed version of a block is lost in every node at hand, but one of them still has other data there, that
data may be the only thing left. Oxhive does not write over it, and does not give it to the machine either, as it may not be what the machine last
read. It keeps it apart, in at least two nodes, and the storage page says of which disk and how much.

"What was put aside…", in the menu of the disk, says where each piece was, which node had it and since when. **Save to a file** gives a
tar with the pieces and a list that explains how to try them on a copy of the disk. **Discard** deletes them for good, asks for its own
confirmation, and goes to the audit log. Nothing else deletes them while the disk exists, and only an administrator can do any of the three.

There is room for up to 1024 pieces of 4 KiB in each disk, and for fewer if they are close together. When there is no room, or no second node to keep them, the
node that has the data is left as it is and does not count as a copy, and the page says so. If the machine itself writes that part of the disk again
before that node is back, what was there is replaced, as in any drive.

#### When every copy that confirmed a block loses it

A write is confirmed when more than half of the copies have it (with a witness, all the copies in use). If all of those lose that block, or are away, the declared
failures have been exceeded. There may still be another copy that was being completed just then, that stored the block, and whose answer was lost on the way.

**Guaranteed:**

- **Old data is never returned** in place of what was confirmed. The machine gets an error in that block, or waits if a copy that is away may have it.
- Before a block is given up as lost, every copy at hand that was sent it and did not answer is asked. If it has it, it is read from there and written again to the rest.
- The other blocks of the disk go on as usual, and writing the whole block again corrects it.

**Not guaranteed:**

- That there is such a copy. If the block did not get there, only a backup has it.
- That it is there before the machine reads. The machine may have already received an error, or a pause, when the block is found.

#### When more than half forget

More than half of the nodes of a disk may go back to an earlier moment without noticing, because their drives said that they
had kept what they had not, and the power went. An honest drive does not do it. If a node that remembers is there, or
comes back later, the disk stops and says so, and a person decides whether to go on with what the others have. That is
so also if the disk was used without that node meanwhile, and that use has ended: each disk keeps with it
[the uses that it has had](../crates/oxhive-store/README.md#every-use-of-the-disk-is-known), and one that the others do not know is noticed.

**In these cases it is still not seen, and data that was confirmed can be lost without a word:**

- Nobody remembers: all the nodes went back at once, or the one that remembers never returns.
- They forget everything since before the disk had that list: its first use, or the first one after updating from a version without it.
- More than half of the nodes still have that earlier version. The page says so in each disk.

So use drives with protection against power cuts, and keep backups. After a power cut of several nodes at once it is
better to **switch them all on before starting the machines**: what was forgotten is noticed before anything new is written.

## Starting on another node

A machine that starts takes its disks. If another node has them in use, it is refused. If the
node that had them does not answer, it is refused as well: its machine may still be running, with
people using it. Whoever knows that it is not is [high availability](HA.md), which gives an epoch
when it orders the start. That epoch is also written in the copies, and from then on none of them accepts anyone
with an older one. So even if everything else were wrong, two machines cannot write to one disk.

### Moving a running machine

All the nodes of the location can have the disk, so moving a machine to one of them does not copy it. Until the
machine is handed over, the QEMU that waits at the target reads the disk through the node that has it, and cannot write.
Then the target takes it, and the source is refused from that moment. If the machine is handed over but the
target never answers again, a person decides, as [always](MIGRATION.md#when-a-person-decides); if it had taken the
disk, the old one cannot write any more, and it has to be started again.

If the target gives the machine back because it could not run it there, or because the nodes did not let it have one of
the disks, the source takes its disks again before the machine goes on, whichever the target had taken. If it cannot, the
machine waits there, stopped and with its memory, and it is tried again every few seconds.

If the machine is off, only its settings go. The page says that the disks stay, and offers to copy them to another
location of the target instead. The longest pause can be [chosen](MIGRATION.md), as in any other move.

## How it works

**QEMU and the disk.** The service gives each disk as a socket that speaks NBD, in the data folder.
QEMU knows how to connect again and repeat what was not answered. As every write is on the drives
before it is answered, nothing that was confirmed depends on the process that dies, and repeating a
write that was already done changes nothing: QEMU never has two under way on the same place whose
order matters. Each start of a machine has a name of its own for the connection. A machine whose disk was
taken by another node cannot connect again, not even if that one has already finished. That is so also if the other
node was cut off while it was taking it, whenever it could have had it: the price is a machine that has to be
started again, never its data.

**Snapshots** are the ones of qcow2, inside the replicated disk. That way snapshots, backups
and moves are exactly the same as on any other location, with the same tests, and a disk that is
moved out keeps them. The price is a map inside another one. What there is not is linked copies: a disk that depends on
another could not start where the other is in use, so it has to be complete. Moving a linked disk here with its machine
running completes it.

**Where the copies go.** One is on the node that creates the disk, where the machine will probably run,
so that it reads without using the network. The rest, on the nodes with the most free space, and in other places if
it is known where each node is: a word (a room, a rack, a building) that the location keeps for each one. They do not
move by themselves.

**Between nodes** everything goes through TLS 1.3 with the same identity with which the nodes are
paired. A node that is not paired, or is not in that location, gets nothing. Nothing else is needed, and
taking away the pairing ends the connections.

**Nodes of different versions** can be together while they are updated one by one, unless a later version says that it cannot be. Then those that
differ do not connect, as if the other one was off, and the page says why. If a node is put back to an earlier version that cannot read what
the later one wrote, it does not touch it, and says that it has to be updated.

**The rest**, such as why no confirmed write is lost, is in the
[README of the crate](../crates/oxhive-store/README.md).

## Limits

What it costs, against a qcow2 file on the same drive. Middle of three rounds of `qemu-img bench`, each in
one computer that was doing other work, with its three nodes on a single fast drive and no real network
between them:

| | Local file | 1 copy | 2 copies | 3 copies |
|---|---|---|---|---|
| 4 KiB write, one at a time, each flushed | 8.3 ms | 1.1 ms | 0.9 ms | 1.1 ms |
| 4 KiB write, 32 at once | 8000/s | 8500/s | 10700/s | 9600/s |
| 1 MiB write, 8 at once, flushed | 363 MiB/s | 263 MiB/s | 286 MiB/s | 284 MiB/s |
| 4 KiB read, one at a time | 0.5 ms | 0.7 ms | 1.6 ms | 1.7 ms |
| 4 KiB read, 32 at once | 13200/s | 12900/s | 5000/s | 4200/s |
| 1 MiB read, 8 at once | 4300 MiB/s | 543 MiB/s | 368 MiB/s | 270 MiB/s |

The rounds differ a lot: the flushed write of the local file went from 3.7 to 17 ms, and that of three
copies from 0.6 to 206 ms, so read the table as an order of magnitude. Two things are clear:

- **Big reads are several times slower than from a local file.** Each node reads and checks its blocks in
  a single thread, and every read asks the other nodes whether the disk still belongs to whoever reads.
  The table is from before blocks that are together on the drive were read at once. In six rounds each of
  before and after, taking turns, in the same computer with less other work, 1 MiB reads went from 1080 to
  1370 MiB/s with one copy, from 810 to 900 with two and from 740 to 960 with three; the local file gave
  between 5800 and 7500. In a second computer they went from 1100 to 1280, from 820 to 990 and from 770 to
  800, where a local file gives 2100 to 2200. 4 KiB reads did not change.
- **On a slow drive a flushed write costs several times more**, because each batch is flushed twice. On a
  busy drive where a local one took 409 ms, it took 642 ms with one copy, 1668 with two and 1976 with three.

The table is also from before a node wrote down what it had confirmed, which is how it notices that its drive forgot
something. That did not make it slower: in one of the computers that GitHub lends for tests, with one copy and no
network, three rounds of each taking turns, writes of 4 KiB confirmed one after another went from 3700 to 4300 each
second before, and from 4900 to 5600 after.

With real nodes, add to each write a trip through the network.

Moving a running machine without copying its disks stopped it for 201 to 279 ms in six moves in a row, with
128 MiB of memory, an idle guest and the three nodes in one computer; the last three, with one node dead. Of
that, taking its disk was 30 to 95 ms.

How long it takes depends on the drives of the nodes, so before stopping the machine, and again just before
doing it, the other node does the same work without taking anything. If the slowest of the last five times
does not fit in the longest pause, with 150 ms for the rest, the machine goes on running, the page says what it is waiting for and how long it
takes, and after three minutes the move ends without having stopped it, with the pause that would do. The page proposes 300 ms
and what the disks take besides, measured then. If nobody chose a pause, as when a node is emptied for maintenance, that is
also what it may last, but not more than a second in all. If it needs more, the plan to empty the node says which machine and for how long,
and only after having said so may it be stopped for that. On a drive where
taking a disk needs more than a second, none of six moves stopped the machine, and none was done. A drive that becomes slow just after it was measured can still make a pause longer.

- Give each node about 2.5 times what is going to be written: a change is written in a new place, and
  the old one is recovered later.
- The size of the part of a node is fixed when it joins.
- **How far a disk can grow is fixed when it is created here**: its image and its snapshots have 16 times the size that it had then, and 16 GiB more.
  One made with 10 GiB can grow up to 175 GiB without snapshots. Each snapshot may come to take as much as the whole disk, so what the ones that there are may need is
  taken from that, and to grow past it is refused before anything is changed, with the largest size that it can have. The way to more is to move the disk to another location, make
  it larger there and move it back. To move it there and back without making it larger gives it the room of the size that it has now.
  Taking a snapshot does not look at this: a disk that grew to many times its first size has room for few whole ones, and if they fill it, its
  machine can no longer write. Before taking many, move it to another location and back.
- A node that leaves a location first tells the others which disks were deleted, and it does not leave until one of them confirms it. If none of
  them is on, it leaves all the same. A disk that it had deleted just before may then be seen again in the others when they
  come back, and to delete it there another node has to take the place of the one that left.
- A disk stays in the nodes where it was created. To spread the disks after adding a node, move them to
  another location and back.
- A backup can be restored to these disks, over its machine too, but the machine cannot run from the backup
  while they arrive. To have it at once, start it from the backup in another location and move its disks
  here while it runs.
- A disk can be connected to a running machine only from another kind of location. Once connected, it can be moved here.
- Disks here cannot be [encrypted](ENCRYPTION.md) yet: what opens them is kept in a folder beside the disks, and this kind of location
  has none. It is refused before anything is written, and a machine with a disk here cannot be encrypted until that disk is elsewhere.
- The store takes only whole blocks of 4 KiB, so QEMU reads a block before it writes a part of it: two trips instead of one. The store
  could put the part in by itself. That would be faster for systems that write 512 bytes at a time, and has not been done.
- Only on Linux. The rest of Oxhive works the same without this module.
- Deleting a machine deletes its disks only if this node was the last to use them: another one may have
  the machine now. Deleting a disk by hand on the page is possible even if a machine of another node has
  it, when that machine is off and its node says so. If that node does not answer, or cannot say it, nothing is deleted, and the page
  says which one it is. While it is being deleted no machine can take it. The page warns about it, because a node only knows
  its own machines.
