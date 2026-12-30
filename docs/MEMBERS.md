# Taking a node out of the cluster

This says how a node leaves for ever, how the cluster stops counting one that burnt, and
how to go on when most of them are lost. What protects the machines meanwhile is in [HA.md](HA.md).

A registered node counts in the majority until it is removed. With three nodes and one lost for ever, the next failure stops
every protected machine, although two nodes were fine.

## What is agreed

There is **no new entry in the log**. A version that did not know it could not apply it, and going back to an earlier version
would stop that node. Everything is made of entries that all versions have:

| Step | Entry | If the leader fails just after it |
|---|---|---|
| 1. The node gets no more leases | `Maintenance`, as today | It is a node in maintenance, and a person can undo it |
| 2. **It is removed.** This is the decision | The record `cluster-removed`, with a list: number, name, key, who and when | The next leader reads it and goes on |
| 3. It does not vote | Change of members | The same |
| 4. It is not a member | The same change, or another one | Nothing is left to do |

- Step 2 is written only over the version of the record that was read. Of two removals at once, the second is refused, looks
  again at who is left and decides with that. So the check of the majority always counts the ones removed before.
- The entry of the node stays in the list of the nodes inside, because no entry of today deletes it, and everything that is shown
  or decided leaves out the ones in the record. It takes one of the 64 places until another node comes with its name or address.
  The page says how many places are taken like that.
- What other modules wrote about it in records of its own (`ha-maint-N`, `ha-node-N`, `memory-N`) is deleted by the leader once it is out.
- Its number is never used again. A computer that comes back in is another node.

### When it is refused

The leader decides, with what it sees at that moment. *After* means with all the removed ones out.

- The ones that would be left and answer now are not a majority of the ones left. With three nodes and one dead, the dead one
  can be removed and none of the others can.
- It is the last one.
- A node that answers has a version that does not know this. It is asked right then, so a node that went back to an
  earlier version counts as what it is. One that is off cannot be asked: it is named before confirming, and it does not
  prevent the removal. See below what it does if it comes back.
- It answers, and still has a lease of a machine: it is emptied first.

### An earlier version that comes back

If one that was off returns with an earlier version and is made leader, it sees the removed node in the list and takes it in again
as a member without a vote. A dead one never catches up, so it never votes and the majority does not change. **One that is alive
catches up, and that leader gives it its vote again.** Meanwhile:

- It has the flag of maintenance, which every version applies, so no leader gives it a lease.
- One that knows that it was removed takes no entries and gives no votes, also if the leader asks. So it does not catch up.
- One that does not know it yet may vote. It counts then on both sides, among the ones that vote and in the majority, and that is
  safe: it is only a member more.

The next leader with this version takes it out again.

## One that answers

It is emptied as for maintenance, with the same plan, and leaves when it is ready. That it is going to leave is written in the
record of its maintenance, so it goes on if the page is closed or the node restarts, and it can be cancelled until step 2.
A machine that would be shut down is said by its name, that is accepted apart, and its power is only cut with a yes for that machine: without
it, it goes on running and the node does not leave.
There is one difference: **machines that are not protected stay on it and go on running**. They are its own, and they are not
lost with it. They are listed before confirming.

When it reads that it was removed, it stops taking part and keeps a note, `raft.removed.json`, beside its data.

## One that does not

The name has to be written. The page says since when it does not answer, and that if it is only cut off, its protected machines
stop by themselves as in any cut. **Nothing is started sooner**: its leases stay until they end as today, 22 s after the last
renewal that the leader saw. A leader that has just been elected counts from the beginning.

A protected machine that only the removed node could start waits, and its reason says so. Its protection can be taken away without
that node once the lease is over.

## One that comes back

It asks the others for votes, as always. They recognise its key, which is in the record, and answer only that it was
removed, when and by whom. They take nothing else from it. It notes it in `raft.removed.json`, and from then on:

- It has no majority, so it gets no lease and starts no protected machine. The marks in `protected/` stay.
- The machines that are not protected are as they were.
- Its page says "This node was removed from the cluster on DATE by NAME", and how to come in again.

To come in again: an invitation, as for a new one. `join` puts the old data of the cluster aside when it finds that note, and only
then. In the cluster it has a new number. Its old machines are looked at as after a cut: what runs elsewhere is given up
without touching the disks, and what nobody protects any more is freed.

**If it is not going to come in again**, its protected machines do not start, and there is no order to start them all the same: nobody there can know
what the others did with them. The way out is to begin a cluster of one on it, with `oxhive-cluster init`, which puts the old data
aside in the same way. There, once the wait below is over, its machines are not protected any more and
can be started, and protected again, also the ones whose disks only it has.

## When most of them are lost for ever

Two of three do not come back. Nothing can be agreed, and nobody but a person can know that they are lost and not cut off. On
the node that is left, with its service stopped:

    oxhive-cluster go-on-alone

It says which nodes would be left out, when this node last agreed something with the others, and that whatever they agreed
later is lost: machines protected, moved or changed since then. To do it, the names of the lost nodes are written. It is never done
by itself nor from another node, and the page only shows the command. It also asks for this sentence to be written, because
it is what everything depends on: `the others are switched off`.

- Its log goes on from a number far above any that the lost ones may have used, and it is the only member. What it had in
  its log and did not know whether it was agreed counts as agreed.
- The rest are written as removed. If they were only cut off, they stop taking part as soon as they reach this node. **Until they do,
  there are two clusters**. What keeps a machine from running twice is below.
- The leases of the lost ones are waited for as always.

## Two clusters with the same disks

The number of a start says which cluster is newer. It does not say that the other one is dead: if it was only cut off, it may
be running the machine on the shared location right now, and the new one, with higher numbers, would go over it. So a machine that
another log had needs more.

**Signs.** In the shared location, beside the copy of its settings, each machine that runs there has a small file for each log. The node that runs it
writes in it again every 5 s: which log, which node, which start and a count. The sign stays there when the machine stops: it does not change any more, and that is what is
looked at. When a machine that already runs is protected, its sign is there before its settings can be seen. So another cluster waits its 30 s also for a machine that was off. Before starting a machine, a node looks for the signs of *other* logs:

1. One that is there has to stay the same for 30 s, seen by this node: a lease (20 s), its margin (2 s) and what a sign may be late.
2. Then this node leaves its own sign, and looks again at the others. If any of them has changed, or there is a new one, it takes its own away and does
   not start. Without this, two that wait at the same time would both start.
3. If they change, the machine waits, and its reason says which node still has it.

It is not counted as a failed start. Within one cluster nothing changes: there the lease decides.

| Where the disks are | What protects them from another cluster |
|---|---|
| A shared location | The signs. Then, the lock of QEMU, if the server of the drive keeps it |
| Only one node | Only the service of that node starts QEMU on them, and it is in one cluster at a time. It also knows its own machines that are still running |
| A replicated location | The one that writes promises its number to a majority of the copies, and they refuse any lower one. A start from another node is refused while the node that has the disk answers, or if it does not answer and nobody says that it is off: see [REPLICATED.md](REPLICATED.md#starting-on-another-node) |

What it does not cover:

- **A node with an earlier version leaves no signs.** Only the lock is left. That is another reason for the sentence that has to be written.
- **A node that is cut off from the shared location, while its own cluster still has a majority.** It writes no sign, and its lease does
  not stop the machine, because its cluster still answers. Its writes wait until the drive is back, and by then another cluster may have started the machine.
  Only the lock of the drive is left: an NFS server gives it to the new one when the old client has been away for its own lease, and
  then the old one gets errors instead of writing.
- If its cluster has no majority either, its protected machines are stopped by the lease, within 17 s, whatever happens with the
  drive. The ones that are not protected have only the lock.

## The number of a start in a new cluster

An epoch is the number of an entry in the log. A new cluster began at 1, below what the nodes and the shared locations have from the
one before, so its machines waited until the log had passed those numbers.

A new log now begins at the number of milliseconds since 1970. A cluster would have to agree a thousand entries per second since then to
get ahead of that, so any new one is above any older one without looking for what the older one wrote.

A clock with a dead battery is just what comes with a disaster, so it is not trusted alone:

- `init` refuses a clock that is before the day on which the program was built.
- `init` begins above every epoch in `protected/` of its node. A node that comes in says its highest one, and is refused with both numbers if it is
  above the log.
- The shared locations are looked at too. A machine whose copy there has a higher number says so with those words, with both numbers. If it is known that another
  cluster wrote it and the difference is small, up to 20 000, this one rises above it by itself, through entries that change nothing.
  If it is larger, or it is not known who wrote it, an administrator decides, and it is done on one node with `go-on-alone --above NUMBER`, after which the others come in again.

It is done by writing the first state as one received from another node, so any version reads it.

## What is shown before removing

Votes and failures tolerated, before and after. Its machines: which leave, which stay, and which only it could start. Its copies: the
other sites and the backups that were made there. Its place in the networks between nodes. Being paired and being
in the cluster are different things, so it stays paired, and the page says how to undo that.

A [replicated location](REPLICATED.md) does not go with the cluster. The node that leaves goes on being paired, so what it keeps of the disks of others still counts, and nothing is copied.
**What is shown before removing does not say which disks have a copy there**: the page of the location does. If the node is to be switched off for ever, first put another one in its place there with
**Replace**, and wait until the location is complete. A node cannot take itself out of a replicated location while it has a part of a disk.

## A third vote for two nodes

With two nodes, neither can tell whether the other one died or only the cable did. Somebody else has to say which one goes on, and it has to be the
same answer for both. It is one more vote of the consensus, kept in one of two places:

| | A shared drive | A witness |
|---|---|---|
| What it is | A file of 130 MB, almost all of it empty, in a location that both nodes have | A program, `oxhive-witness`, in any other computer with Linux |
| What it needs | NFS 4 | Its TCP port 7443 reached from both nodes |
| If it fails | Nothing stops, if the nodes hear each other. The machines whose disks are there are another matter | Nothing stops, if the nodes hear each other |
| When it does not help | If the drive is inside one of the two nodes, it dies with it | The same |

One of the two is enough, and there is never more than one. Without any, a cluster of two says that it has no protection. The page
of the cluster offers what there is, and `PUT /cluster/vote` does the same.

### How it is safe

The third vote is a voter like the others for the consensus. It has no process: what it promised and accepted is in a file with **a half for each node**, and
each node writes only in its own. This is Disk Paxos, by Gafni and Lamport.

1. A node that wants the third vote for something writes that in its half.
2. It waits until the drive confirms that it is kept.
3. Only then it reads the other half. If the other node has a higher term there, it lost, and nothing was agreed.

Of two that ask at once, at least one sees the other, whatever the order. Nothing else is needed, so:

- **It does not lean on locks**, neither of NFS nor of SMB. A server that restarts and forgets them changes nothing.
- **It does not lean on clocks.** A node that was frozen for an hour in the middle writes late, in its own half, and then reads that it lost. Hours are only used to
  leave a leader that is alive in peace.
- **What arrives late** in the half of a node that has restarted falls on a place that the new process does not use, or is known by its number. There are four such places. If a drive still holds what was written in one of them, the node waits for it before it uses that place again.
- **A torn write** does not pass its check, and the one before it is still there.
- **A drive that gives back something old**, because it lied about a flush or because it was restored: each node remembers, in its own drive, the last number that it saw in each
  half. If the file has a lower one, the third vote is not used any more, the page says so and another one has to be chosen.
- **Another cluster, or two nodes with the same name**, have other keys. What is written is encrypted and signed with the key of the cluster and a number that is new for each file.
- **A drive that hangs** hangs only a process apart, `oxhive-cluster keep-vote`, which is given up after 20 s. There are never more than three of those.

The leader that was chosen with that vote, and without the one of the other node, waits 22 s before it gives a lease. A node that loses ends its machines at 17 s, as always.

What it cannot cover, and is refused or has to be known:

- **A drive split in two halves that each serve one node**, as a cluster of storage that lost its own majority may do. Neither node can see it. Use a witness.
- **A drive that loses what it had confirmed at the very moment when the nodes are cut from one another.** It is noticed in the next look of a node that had seen it, but one that had not cannot know.
- **Somebody who takes over the computer of the witness, and at the same time cuts the nodes from one another**, can give an old copy to each one. With the nodes hearing each other,
  the worst that they can do is to deny the vote.

| Kind of drive | Third vote |
|---|---|
| NFS 4 (4.0, 4.1, 4.2) | Yes |
| NFS 3 | No: it has to be connected with NFS 4 |
| NFS with `nolock` or `local_lock` | No: it is connected as if no other node used it |
| SMB | No: it was never tried |
| iSCSI and NVMe with ext4 or XFS | No: only one node can have it at a time |
| iSCSI and NVMe with OCFS2 | No. In a trial with two nodes, Debian 13 and a real iSCSI server, a lock as those of QEMU could be taken in both nodes at once. With the cable between them cut, one node could still write in the drive and the other one hung |
| iSCSI and NVMe with GFS2, Ceph, GlusterFS | No: it was never tried |
| A replicated location | No: the nodes themselves keep it |

### The witness

It keeps, for each cluster, some blocks that it cannot read, and gives them only to the two nodes that are in its list, by their keys and over an encrypted connection. It knows nothing else: neither machines,
nor names, nor passwords. One is enough for several clusters. It is in `packaging/witness` as a service of systemd, with a user of its own and no permissions, and as a container.

To install it on a computer with a Debian as new as that of the nodes, or newer, and the same kind of processor, both files are in any node:

    scp NODE:/usr/lib/oxhive/oxhive-witness /usr/local/bin/
    scp NODE:/usr/share/doc/oxhive/oxhive-witness.service /etc/systemd/system/
    systemctl enable --now oxhive-witness

For any other one there is the container, which `packaging/witness/Containerfile` makes for the processor where it is built, and which needs nothing from the system. Its orders:

    oxhive-witness serve
    oxhive-witness code --address HOST:7443     # valid for one cluster and some minutes
    oxhive-witness list

The code has the address, the key of the witness and a secret that works once. Who takes over that computer can switch it off, and see how often it is written. They can neither read
the state of the cluster nor write one that a node would believe.

**How far away it can be.** The surviving node has to get that vote before its own machines run out of time, at 17 s. Measured five times, with the delay only on the way to the witness and the node that led without power:

| There and back | The other node decides alone after |
|---|---|
| Less than 1 ms | 3.7 to 6.1 s |
| 50 ms | 4.3 to 6.7 s |
| 250 ms | 9.2 to 10.8 s |
| 500 ms | 15.6 to 16.7 s |
| 1000 ms | 30.4 to 33.9 s |

So up to 250 ms it is well, which is more than between two continents. From 500 ms on, the loss of a node may also stop the machines of the other one for a while.

### When the nodes change

- **From two to three.** The third node votes in the same change in which the third vote stops: there are never four. It rests, and the page says so.
- **From three to two.** It votes again, in a new file if they are not the same two nodes.
- **Another drive or a witness instead.** The new one is tried by both nodes first. Then it is changed, and the old one is deleted.
- **Taking a node away.** With only one left it rests too.
- **Maintenance of one of the two.** The other one goes on with the third vote. One failure is all that there is, so meanwhile the next one stops the protected machines, and it is said.
- **A node with an earlier version** cannot have it: it is refused until both are updated. After that, updating one by one is as always.
  One that goes back to an earlier version does not know how to ask for that vote, so it counts as one that does not answer: while that lasts, the loss of the other node stops the protected machines.

## How it is checked

First in the simulator of `oxhive-ha`, where the members change with the same steps. Each of these runs with seeds, with
the check that a machine never runs twice, and with its weakened variant, which has to fail:

| Story | Weakened variant |
|---|---|
| A removal while the network is cut | The leases of the removed one do not have to end |
| A removed one that comes back with machines running | It is still given leases |
| Two removals at once, from different nodes | The second does not look again at who is left |
| A leader that removes itself, and fails after each step | The next leader does not go on |
| An earlier version leads while the removed one is alive, and then the leader changes | The next leader does not go on |
| The one that is left goes on alone, and the lost ones come back | Its log goes on from where it was |
| Two clusters alive that see the same shared location | Nobody looks at the signs, or they are not looked at again after leaving its own |

Then with the real consensus and a network that can be cut, and at last on separate servers.

### The third vote

- **The rules of the file**, in `crates/oxhive-cluster/src/third/sim.rs`: the real code with a pretended drive and a small consensus. The drive writes half of a block, writes late, answers that it failed when it did not, stops,
  gives back an old copy; the nodes freeze, die and come back, and the cable goes and comes. Nothing that was agreed may be lost, and whoever is left has to go on. Without each one of its rules, it goes wrong. Three of them seldom matter by chance, and have a story of their own.
- **Two nodes and the third vote in the simulator of high availability**, with the same faults as with three and also a drive that loses the last things that it had confirmed.
- **Four virtual machines**, `packaging/trial/two_nodes.py`: two nodes with the kernel of Debian 13, a server of NFS and a third node. The guest writes a number after another in its disk, with a mark of each start. The disk is read at the end from the
  server: every start has to follow the one before, and nobody may have written in the middle. So it was in all of them.

| What happens | What became of the protected machine |
|---|---|
| Without a third vote, the other node loses its power | It is ended after 15 to 17 s, and is off until both nodes are back |
| The node that has it loses its power | It runs in the other one after 92 to 114 s. It waits for the NFS server to let go of its disk, 90 s |
| The one that does not have it loses its power | It goes on in the same process |
| The cable between the nodes is cut, and it is in the one that decides | It goes on in the same process |
| The same, and it is in the other one | It is ended after 12 to 17 s, and it runs in the one that decides after 21 to 43 s. If that one had also been cut off a moment before, it is given nothing for two minutes, and it was 131 s |
| All the cables are cut | It is ended after 12 to 16 s, and it runs again 22 to 63 s after they are back |
| Its node is frozen, as a virtual machine that is stopped | It runs in the other one after 93 to 95 s. When the first one wakes up, what it had is ended within 1.3 s, and nothing of it was written |
| The NFS server restarts, or loses its power | It goes on. The vote is back after 11 to 16 s. If a node is lost just after that, 113 to 140 s |
| The NFS server restarts and loses its power half a minute later | It goes on, and the vote is good. 2 to 5 s after the drive answered to both, neither node had anything to say of it, and the machine moved to the other node and back without stopping. Nine times in three rounds |
| A node, or both, do not reach the drive for 70 s, three times in a row | The same. A move that is asked for just after it may have to wait for the server of the drive, 84 to 103 s in the trial. It says so, the machine goes on protected where it is, and it moves by itself: [why](HA.md#a-node-that-is-cut-off-and-comes-back). Asked for once, it was done eight times of eight |
| A node does not reach the drive for more than two minutes, and the server gives its locks to another | If that node had no machine, nothing happens to the machine. If it had it, the machine finds the error, is stopped by force and starts again there. The node takes its own lock again within 75 s, and then the machine moves and comes back without stopping. The same with a node that is frozen for two minutes, but then its machine runs in the other one. After several cuts in an hour, high availability gives a node some minutes before it receives machines, and says so |
| The same, and the machine writes nothing | It goes on in the same process, or QEMU pauses it, and its disk has no lock. It is held back and named in the page: it does not move without its disks and no other node starts it, until it is stopped by force and started. The rest of the drive works. See [Storage](STORAGE.md#when-it-fills-up-or-fails) |
| The drive does not answer to one node or to both, for a minute | It goes on, if its own disk can wait. The vote is back 11 to 23 s after the drive |
| The node that has it goes into maintenance, and is switched off for a while | It moves to the other one and goes on there without a new start, and that one decides with the drive |
| The witness is stopped | It goes on |
| A third node comes in, and then it is lost and removed | It goes on. There were never more than three votes |
