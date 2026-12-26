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
| The replicated store | No machine uses it yet. The one that writes promises its number to a majority of the copies, and they refuse any lower one |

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

The replicated disks are not used by any machine yet. When they are, one with a replica there has to have it elsewhere first.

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
