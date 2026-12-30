# High availability and maintenance

`oxhive-ha` decides on which node each protected machine runs, starts it on another one when its
node is lost, and empties a node before maintenance. The rule above all others: **a machine never
runs in two places at once**. When it cannot be sure, it starts nothing and says why.

## What is really protected today

A machine that is protected **and** whose disks are all in a [storage location](STORAGE.md) that
another node also has, on Linux, in a cluster of three nodes or more, or of two with a [third vote](MEMBERS.md#a-third-vote-for-two-nodes).
Everything else is said in the
page *Availability* before anything else, with its reason:

| Situation | What happens |
|---|---|
| All its disks are in a location that another node sees now, or [kept on several nodes](REPLICATED.md) with enough of them left | It starts there |
| Any of its disks is in the data folder of its node, on a volume of LVM or ZFS, or depends on a template | It is not started anywhere else. It says so from the first day, not on the day of the failure |
| It has a TPM | It starts there with all that the guest was told that its TPM keeps: the state is [beside its disks](STORAGE.md#the-tpm-of-a-machine) and follows their turn. Not if the `swtpm` of that node is older than the one that wrote it. One that is running when its protection is asked for has to be shut down and started once, for the state to go there: until then it is not protected, and the page says so. Whoever can read that drive can then open what the machine sealed. It can also be [moved](MIGRATION.md#machines-with-a-tpm) by hand, off or running |
| The machine stops by itself and its node is fine | It starts again on the same node, wherever its disks are |
| Maintenance, with all nodes well | It is moved live ([how](MIGRATION.md)) if its node and the target are paired **with the same names as in the cluster**; if it is known that it cannot be, it is shut down and started there, but only if a person accepted that apart, in the plan or later. Its power is cut only if that was accepted too |
| The node runs Windows | Nothing can be protected there: deadlines are only available on Linux |
| It is not protected | Nothing. It is not ended if the node is cut off, and it is not started elsewhere |

What the guest had not written to its disk is lost, as in a power cut. This is not a second running
copy of the machine.

When maintenance moves a machine whose disks are in a shared location, **the disks stay there** and only
its memory travels, so it is as protected on its new node as before
([how](MIGRATION.md#without-copying-the-disks)). A machine that was only on the disk of its node takes
its disks along, as in any migration, and goes on being able to start only where it is.

This module never assumes that a disk is reachable. It asks each VM manager "could you start this
machine here?" every 30 seconds, every 5 while the machine has no node, and again just before starting it, and anything other than a clear
yes is a no.

## How it works

`oxhive-cluster` stores, by consensus, *leases* and small *records* that only change if nobody has
changed them since they were read.

- **Lease of a machine** (`ha-vm-7`): held by one node, 20 s, renewed every 5 s. Each time it is
  granted it gets an *epoch*, higher than any previous one. A renewal without an answer does not hold up
  the next: each counts from before it was sent, and the lease is not given back until all have ended.
  While the cluster answers within 1 s, the next goes 3 s later and three may be on their way, so two in a
  row can be lost and nothing stops. When it is slower, the next goes 5 s later and only two may be on
  their way, because more writes would make a slow disk slower: then only one can be lost.
- **Record of a machine** (`ha-vm-7`): which node has to run it (`target`), whether everything that
  may be running has a deadline (`armed`), and the epoch with which it is being started (`claim`).
- **Lease of a node** (`ha-node-2`): renewed only while its VM manager answers. When it stops being
  renewed, the node is considered gone.
- **Lease of the coordinator**: one node decides where machines go. It is only there to avoid useless
  work: with two coordinators, the records would still allow only one decision. It decides nothing until
  it has read all that was written before it got the lease: a node that has just come back would take the
  others for gone. If it does not manage to, or later stops seeing its own renewals in what it reads, it
  lets the lease lapse and another node takes it. What a node is given and does not begin with in 100 s,
  although it renews its lease, goes to another: its disk may hang, and then it reads nothing new. That
  node is given nothing more until it writes something, or for 3 minutes. A slow
  start is not cut short, because the lease of the machine is held meanwhile. A node that reads nothing for
  15 s goes on with the machines that run on it and lets the leases of the others lapse, so one that stops
  there starts on another node some 40 s after its last renewal. It says so to the others with a lease of
  its own (`ha-deaf-2`), and is given nothing while it lasts.

Each running protected machine has a **deadline** that its host enforces: if nobody extends it, the
machine is killed, even if the VM manager and this module are dead. This is what makes it possible
to know, from another node and without talking to it, that a machine is no longer running.

### What has to happen on the side that loses, and when

Time counted from the moment in which the losing node *sent* its last successful renewal:

| Time | Losing node | The others |
|---|---|---|
| 0 s | Sends the renewal | The leader writes it down a little later, and starts to count then |
| 17 s | The host kills the machine | |
| 20 s | At most, it is dead. The lease ends by its own clock | |
| 22 s | | At the earliest, the leader may give the lease to another |

The losing side counts from *before* asking, however long the answer took. The winning side counts
from *after* seeing it. So network delays, a slow disk or a paused process only add margin.

### The rules

1. A lease counts from before it was asked for.
2. A node starts a machine only with a valid lease and after writing its `claim`. The write is only
   accepted if the record that names this node is still the current one, and it happens after the
   lease was granted. Each epoch starts it at most once.
3. A lease is given back only when the VM manager confirms that the machine is off and that no order
   with that epoch, or a lower one, can start it any more.
4. A machine is `armed` only after its deadline is in place. Only armed machines can be started
   elsewhere. If it is off, its mark is enough: nobody starts it there without a later lease. That is how
   a node with the flag of maintenance, which gets no lease, lets others start what a failed move left off on it.
5. To remove the deadline (when unprotecting it or moving it live), first `armed` is removed for
   everyone, and only then the deadline. The VM manager writes that the machine is not protected once its guard has let go
   of it, and not before: from then on nobody can move the deadline. If the guard does not answer in 2 s, the move is
   refused and the machine goes on, protected as it was. It is only asked with at least 7 s of the deadline left.
   A guard that did not answer may still let go later. So a refused move leaves the machine without `armed`, and nobody else may
   start it, until its guard has moved the deadline for a **new** lease. A guard attends what it is asked in order, also what the server before
   asked it: if it answers, it had not been asked to let go, and if it had, it is gone and the machine gets another one first. The VM manager writes the
   number of the new lease only after that answer, and only that number arms it. The deadline that its list told before is never enough.
6. To unprotect a machine on behalf of a node that is gone, its lease has to be obtained first.
7. While it is being moved live it is not protected; the VM managers guarantee a single copy. The
   target protects it again on arrival.

### Why this is enough

Suppose that a machine runs on A and that B wants to start it. B has a current lease of epoch `e`,
and has written its claim after being granted it, over a record that was armed and named B.

- If A started it, it did so with a lease of an epoch `a`. Consensus orders both grants. If `a < e`,
  the lease of A was given back or expired before `e`. *Given back*: the VM manager of A had
  confirmed that it was off and that no order up to `a` could start it (rule 3). *Expired*: the
  leader waited for the duration plus 10 % since it saw the last renewal, and the host of A killed it
  before, because its deadline comes from that renewal or an earlier one (rule 1).
- If `a > e`, the lease of B was already lost in the same way when A got its own, and the argument is
  the same with the names changed.
- If it ran on A without a deadline, it was not armed (rules 4 and 5), and the claim of B would have
  been refused because the record had changed.
- A request to the cluster that is repeated or arrives late changes nothing: it names the version it
  was based on, and a deleted record is not created again by an old request.
- An order that was delayed on its way carries its epoch and its deadline: it is refused if either has
  passed.

This is a sketch, not a mechanical proof. What supports it in practice is the simulator below.

### Clocks

No node trusts the time of another: only durations are compared, each one with its own clock. The hour of the day is not used, so a node
whose hour is wrong is protected all the same. The page of each node [tells it](SETUP.md) for the rest. If all
clocks run within a fraction ρ of real time, it is enough that (1+ρ)/(1−ρ) ≤ 1.1, that is, 4.7 %,
without counting the 3 s reserved to kill the machine. A normal clock is off by less than 0.01 %.
`chrony` may correct a big error by running the clock up to 8.3 % faster or slower for a while
(`maxslewrate`). With one node doing that, the 3 s still fit; with two at once in opposite directions,
1.8 s are left to kill the machine. Limiting `maxslewrate` to 40000 removes the doubt.

The clock has to go on while the host is suspended (`CLOCK_BOOTTIME` on Linux). When it wakes up, the
deadline has passed and the machine is killed, but its processors may run for an instant before
that. **A host with protected machines must not be suspended.** The same happens if a hypervisor
freezes a virtual host and resumes it. Closing that gap needs storage that rejects the old epoch.

## Quorum

Losing quorum never restarts a host. On the nodes that cannot reach a majority:

- **Protected machines** stop when their deadline comes, because from the other side nobody can tell a
  cut from a failure. They start again by themselves when there is quorum.
- **The others** go on as if nothing had happened, and can be started and stopped.

With a node missing, a cluster of three still decides, but **the next failure stops every protected machine**. The page of the
cluster says how many failures it stands now and, apart, with all its nodes. The alert `cluster_margin` tells it after one minute. If the only
ones that are off are in maintenance it waits for 30 minutes, so updating the nodes one by one does not raise it, and it says since when they are.

If a whole cluster loses quorum, all protected machines stop. Whoever prefers a machine to go on
whatever happens should not protect it.

**With two nodes**, the loss of either one leaves no majority, so protecting machines makes things worse. The page says so, and offers
what solves it: a [third vote](MEMBERS.md#a-third-vote-for-two-nodes), in the shared drive that the machines already need or in a small computer
that does nothing else. With it, all of this page is the same as with three nodes: the deadlines, the 22 s and what is refused. It never
counts for more than what it is: *Availability* asks whether the third vote answers before it says that a machine could start elsewhere.

There is one more wait. The third vote cannot be asked how long ago it last helped the other node to renew a lease. So a leader that was chosen with
that vote, and without the vote of the other node, gives no new lease in its first 22 s, whatever it knows.

Pausing the machine instead of killing it was discarded: a paused QEMU still holds its disks and
pending writes, and when it is resumed nobody knows whether another copy has already used them.

## What happens when something fails

| Failure | On the node that has it | On the others |
|---|---|---|
| The host dies | | After 22 s, those of its machines that can start elsewhere do so |
| The network is cut | Protected machines killed at 17 s; the others go on | The majority starts them after 22 s |
| The network comes back | It sees that they belong to others. Nothing comes back by itself | It is given nothing until it has been present for 60 s, doubled each time it has disappeared in the last hour if there is another node that has not |
| The leader takes the node for gone, but the lease of a machine never ended | If no other node has begun to start it, it goes on running and the node takes it back in the record. If one has, or the node still has no lease of its own, it is shut down there | The node it was given to cannot start it without that lease |
| It is to be shut down to start on another node, and before that the other node says that it cannot, or stops answering | It goes on running where it is, and *Availability* gives the reason | It starts nothing |
| `oxhive-ha` dies | They go on. If it is back in less than about 15 s, it continues with the same epochs | Otherwise, as if the node were gone |
| `oxhive-cluster` dies on one node | As with `oxhive-ha` | The same |
| The VM manager dies | The same: without it nobody can extend deadlines | The same |
| Very slow disk | Renewals arrive late. The limits for elections and for writes grow with what the disk takes, up to about 8 s. If they do not arrive in time, as with a cut. The status of the cluster says that the disk is slow, and whether there is a majority that answers but does not save. While that lasts no machine is said to be able to start elsewhere, and no maintenance begins; what was under way goes on trying | The same |
| The guest hangs | Nothing: it is running, and this module does not look inside | |
| The guest or a person switches it off | It is respected: it stays off until a person asks | |
| QEMU crashes | It is started again, after 10 s, 20 s, 40 s… up to 5 min | After three failures, on another node, also if it ran well for a while between them, with less than an hour from one to the next. If it does the same on all that can have it, it stays on the last one, with waits that grow up to 5 min. The record says so, and there is an alert on the node where it happened |
| The system ends QEMU because the node has no memory left | It is not started there for an hour, also if it ran well for a while in between | It is started on another node, 10 s later. If for 30 s none can have it, or they had no memory left either, it starts where there was none, after waits that grow up to 5 min with each time in that hour, and the record says so |
| It cannot start | Another node is tried | After five attempts it gives up until a person asks |
| Its node dies again and again | Each time it starts on another node. The attempt is not counted if it had been running there for `--stable-secs` (60 s), or if it had been moved since it started | If its nodes always die sooner than that, it may be the cause: after five attempts it gives up |
| A move fails while a node is emptied | The machine goes on running there and is protected again within seconds. Another node is tried at once, and the same one after 10 s, 20 s, 40 s… up to 5 min | If that node dies once it is protected again, it starts on another node. Before that, it is as in the next row |
| The node being emptied dies while it moves a machine, and comes back | The machine is off there, and does not start with its node even if it is set to: it would run without protection until it could leave. It is marked and left to the others | One of them starts it, protected from the beginning |
| The same, and it comes back without the storage of the machine | It cannot write there that the machine is no longer its own, so **nobody starts it**. *Availability* says so on every node, with the reason. A person has to make that storage reachable from that node again; then it starts by itself. If that node does not come back at all, nobody starts it either until it does | It may have been running, so they wait |
| QEMU does not die when killed (blocked on a disk that does not answer) | **Not covered**: the guard cannot end it in time | It could write if the disk came back. It needs storage that rejects old epochs |

There are no avalanches: each node starts two machines at a time, in the order asked for (one that
goes later waits up to a minute for the first attempt of those before it, and no longer once that has
failed), and only where memory and processors allow, as decided by `oxhive-placement`. A node with memory for it goes before
one that would have to use what it keeps for itself (see *Guarantees* in RESOURCES.md). If there is no other, it starts all the same, and *Availability* and the plan of the maintenance say it. A start that gets
no answer is asked for once more on the same node before it counts as failed. Attempts are forgotten after five minutes running well.

A person can also move one protected machine, from any node. It is written in its record as a wish, and its own node carries
it out once: it is not tried again by itself. Until it begins, it goes on protected where it is, its record says what it waits for, and anybody
who may move it can cancel it. If it could not begin within five minutes, it is given up with that reason. The machine has no protection while it moves. If it cannot move while it runs, it
stays, unless that person accepted that it is shut down and started on the other node. If it does not shut down, it also stays,
unless that person accepted that its power is cut.

The [rules between machines](BALANCE.md) count here too. One that must be met keeps a machine off where it says no,
except being together, which never does. A preference that no node can meet does not stop anything: the machine
starts, and its record says which rule is not met. Emptying a node never breaks a rule that must be met: the plan says
which machine cannot leave and why. A new rule stops and moves nothing that already runs.

## Maintenance

1. **Plan.** It says which machines would go where, in which order and how: live, or stopped and
   started again if they cannot move live but another node can start them. Also what cannot move and why
   (*blockers*), what would be left in danger (*risks*, such as losing the majority) and which machines
   would have nowhere to go if another node failed (*warnings*). Nothing is touched. The machines that would be shut
   down come first, with their number and names (*stops*). An answer that is late or missing is never a no, however many times: what is
   not known goes in *undecided*, with since when, and is asked again. A move that failed is tried again and
   counts the same. Only a clear no of the other node offers to shut a machine down.
2. **Start.** It needs the identifier of the plan that was seen: if anything has changed since, it is
   refused. With blockers it is always refused; with risks, unless they are accepted (`accept_risk`). For each machine that is
   undecided there are three ways: wait, leave it running here (`leave`), or shut it down although it is not known whether it could be
   moved (`stop`). If the plan shuts machines
   down, that is accepted apart (`accept_stops`), and so is cutting the power of each one that has not shut down after 90 s
   (`accept_power_cut`, with their numbers). Without this last one, a machine that does not shut down goes on running, the maintenance stops there
   and says which one it is, and a person decides: shut it down from inside, accept that its power is cut, or end the maintenance.
   [Updating all the nodes](UPDATES.md) accepts none of these: it stops before a node that could only be emptied so.
3. **Execution**, one machine at a time. Before each step the plan is made again with what is there at
   that moment. If something no longer fits, it waits, says why and tries again. A node that could not
   receive a machine is asked again after 5 s. What was accepted is
   the limit: a machine that was to move live and now cannot is **not shut down**. It goes on running,
   the others that can leave do, and *Availability* offers to wait, to shut that one down and start it
   elsewhere, or to end the maintenance. The state is in the cluster, so it goes on after restarting
   the module or the node.
   Nothing new arrives or starts there from the first moment, because its record in the cluster says so. The node still gets
   leases, so what it has not moved yet keeps its protection.
4. **Ready**: nothing runs on the node. Only now does it get the flag of maintenance of the cluster, with which
   it gets no lease. If something runs on it again, the flag goes away until it leaves. While a node of the cluster has an
   earlier version of this module, which only looks at the flag, the flag comes first, and a machine whose move fails goes on without protection.
   **[Containers](CONTAINERS.md) do not move.** They are not stopped either: the plan names those that run, it has
   to be accepted, and while one runs the node does not say that it can be switched off.
5. **End**, or cancel halfway: whatever is moving is allowed to finish, and what was already moved
   stays where it is.

A node can also be emptied **to leave the cluster for ever**, with the same steps. Machines that nobody protects stay on it and
go on running, and once nothing protected is left it is taken out. See [Taking a node out of the cluster](MEMBERS.md).

A machine that [cannot be read](UPDATES.md), or whose move could not end, waits for a person and holds back nothing
else: the plan names it with the reason, the others leave, and the maintenance can be ended. While it is
there the node does not say that it can be switched off.

A machine that is being moved live is not protected meanwhile, nor is one in the first moments after protecting it. If
its node dies in that moment, it is not started by itself elsewhere, because it may still run there: a person has to look.
Every node says so, in the machine and in the warnings, also after that node is removed from the cluster. If the node
comes back, the machine goes on there. If it is not coming back, somebody says in Availability that the machine no longer
runs on it, and it starts on another node, once the lease that it may have had has ended. Check it before: if it still
runs and the storage does not keep its disk locked, two copies write on the same disk until its node is back in the cluster with a
majority. Then that node finds it out by itself, in a few seconds:

- If no node has got to start the machine since, the copy there is the good one. It goes on, protected again, and nobody starts another.
- If one has, or it is not known, the copy there is **paused, and not ended**: it writes nothing more, not even what QEMU had in its
  memory for the disk, and what its guest had in memory is still there if the other copy turns out to be the damaged one. Before that, the node
  writes in the record that it has it, with the version that it read. If that write is refused, the record was old, as when
  a live move has just arrived, and nothing is paused.
- While the node has no majority it does not know whether it has the only copy, so it goes on.

Nothing lets a paused one go on by itself, nor after its node or the manager starts again. The machine, *Availability* on every node and an
alert say it. A person looks at the disk of the copy that runs, restores a backup if it is damaged, and stops the paused one by force. *Resume* is refused
while the machine is protected, and also afterwards if another node has written on its disk: QEMU would go on with a disk that is no longer as it remembers it.

A node that answers is not removed while it has one of these.

## What the VM manager has to provide

HTTP on loopback, with `Authorization: Bearer` and the token that `oxhive-ha` leaves in
`DATA/ha/api.token`. Bodies and answers are JSON. `200` means done; `4xx` with `{"message"}`, that it
was not done **and never will be**; anything else, that it is not known.

| Request | Body | What it has to guarantee |
|---|---|---|
| `GET /ha/machines` | | `{"now", "machines": [...], "drives": {...}}`. One that is off and whose files cannot be read is told as `moving` with the reason in `note`, and never as `off`: nobody starts it while its node answers. `now`: its clock in ms, `CLOCK_BOOTTIME`. `drives`: who the node is for the server of each location on NFS |
| `POST /ha/machines/{id}/can-start` | `{"identity","seen"}` | `{"yes", "why"}`: disk and configuration within reach, with current data and the same identity. It is asked every 30 s, every 5 s while the machine has no node, and before each start. `seen` is what the list of the node that has it says, or empty if it is not known: with the same one, the answer may come from the last time that it looked. `start` checks everything again, and what it refuses goes to another node. After a start that found a disk locked it also has `free`: whether nobody holds the disks now. It is asked every 2 s then, it is not told to the other nodes, and without it the next try waits for its time |
| `POST …/can-move` | `{"to":{"id","name"}}` | `{"yes", "why", "late"}`: the prior check of a live migration. With `late` it was not known in time, which is never a no: it is asked again |
| `POST …/start` | `{"identity","epoch","until"}` | Starts it with a deadline. Refused if `epoch` is not above the last one, or if `until` has passed, which is checked last. If it takes more than 5 s and it can be seen to advance, it answers `{"starting":true}`, and the list tells the rest |
| `POST …/extend` | `{"identity","epoch","until"}` | Moves the deadline forward, or gives one to a machine that has none, and marks it. Refused if that epoch is closed or if it is being moved |
| `POST …/mark` | `{"identity","epoch"}` | Marks a machine that is off and closes that epoch, without a deadline. Refused if it runs, if it is being moved or if that epoch is closed |
| `POST …/shutdown` | `{"identity"}` | Asks the guest to shut down and returns |
| `POST …/stop` | `{"identity","epoch"}` | Ends it and closes every epoch up to that one. It answers when it is off. Also for machines it does not know. Refused if it has a higher epoch |
| `POST …/free` | `{"identity","epoch","to"}` | Removes the deadline and the mark, and closes the epochs up to that one. The trace of a machine that was moved is only erased if `epoch` is above its own. `to` is the node that it is to be moved to: if its guard does not let go, the refused move is left in the list of tasks |
| `POST …/hold` | `{"identity"}` | Pauses one that runs without a deadline because another node has it too, without a single write more, and keeps it so until a person decides. The list says it with `held`. Refused if it has a deadline or is being moved. A manager of an earlier version does not know it (`404`), and there the two go on |
| `POST …/migrate` | `{"identity","to":{"id","name"}}` | Moves it live and returns. Refused while it has a deadline |

Somebody may have made another machine with the same number on a node, so every order says whose it is. If the
number is another machine's, nothing is done to that one: `stop` and `free` close the epochs and answer that it
is done, and the rest are refused. The protected machine then starts on another node.

Every order may also say `log`, which cluster gives it, and `applied`, how far its log goes. The answer of the list
has `highest`: the highest number with which another cluster is known to have started a machine, so that this one goes above it. An order
without `log`, as those of an earlier version, is obeyed without looking for other clusters. While one that is not this one may be running the
machine, `start` answers `423` and `can-start` says which node has it: see [Two clusters with the same disks](MEMBERS.md#two-clusters-with-the-same-disks).

Each machine of the list has `id`, `identity`, `name`, `cpu`, `memory_mib`, `marked`, `epoch`, `note`
(why the last start or move failed) and `state`: `running` with `until` (or `null` without a
deadline), `held` (`hold` paused it) and `starting` (its guest does not run yet, but its deadline is moved as if it did), `off` with `why` (`idle`, `asked`, `crashed`, `ended`) and, with a crash that has [proof](RESOURCES.md) of being because the node had no
memory left, `starved` (that proof may come some seconds after the crash), `moving`, or `moved` with `to` (the
identifier of the node in the cluster). It may have `seen`: a text that changes when the shared copy of its files does.
Beside the list goes `for_machines`, the memory of the node for its machines (`mib`) and why it is not all (`rest`).
The question says in `given_mib` the memory with which the node is in the cluster.

Besides, and the safety of everything depends on it:

- **The deadline does not depend on the manager.** A process of its own for each machine watches the
  clock, and if that process dies QEMU dies too. A timer inside the manager is not enough: without
  this, the simulator finds two copies in a few seeds. If it cannot be done on a system, `extend` has
  to refuse, and the machine is shown as "not protected yet".
- Killing it takes less than 3 s (`--kill-secs`).
- **A marked machine is only started by `start`**: not at boot, nor from the web interface, nor by the
  scheduler. The mark and the epoch are saved with its configuration before starting it.
- A machine that arrives by live migration is not listed until the source has given it up, and the
  source lists it as `moved` from then on.
- A failed live move leaves the machine running at the source, without a deadline.
- A machine that was being moved when its host died does not start with it: this module marks it and
  leaves it to another node.

`crates/oxhive-ha/src/simulated.rs` is a reference that keeps this contract in memory, also over HTTP.

## How the VM manager does it

### The guard

`oxhive-vm guard` is a process for each running protected machine. It is not the one that has to be on
time: it only gives two orders to the kernel, which carries them out even if every process of Oxhive
is dead or stopped.

1. A timer on `CLOCK_BOOTTIME` that sends SIGKILL **to the guard** at the deadline. A stopped
   process also dies of it.
2. A pipe whose writing end only the guard has. The reading end is given to QEMU through its control
   socket, with the order of sending it SIGKILL when something happens there (`O_ASYNC`, `F_SETSIG`,
   `F_SETOWN`). When the guard ends, for whatever reason, the pipe closes and QEMU is killed.

`PR_SET_PDEATHSIG`, the usual way of dying with a parent, is no good here. It follows the *thread* that
started the process; it cannot be given to a machine that already runs, which is how they are
protected; and when the server is restarted the parent of its machines becomes `init`, which never
ends. With the pipe it does not matter who the parent is: a new server finds the guard at its socket
and goes on extending the deadline.

A machine that is started protected does so paused, and its guest runs only once the guard has
confirmed both orders. If a server that starts finds a marked machine without a guard, it ends it, unless
the guard left written (`guard.released`) that it let go of that same QEMU because it was asked: that is only asked when nobody
else may start the machine, so it goes on, without protection until it gets another guard. If
the guard cannot be confirmed, `extend` refuses and the machine is not armed.

A guard writes in `guard.log`, in the folder of the machine, when it begins, when it is asked to let go and when it has done it,
when nobody has moved its deadline and it is about to pass (0.2 s before, because at the deadline the kernel ends the guard too), and
when QEMU ended for another reason. One that was stopped cannot write that its deadline passes. The log of `oxhive-vm` says when a guard let go, how
long it took, and when it did not.

An order to `stop` with the epoch that `free` closed is refused: it is from before, and the machine may be about to move.

### The copy of the configuration

Next to the disks, in `oxhive-machines/ID-IDENTITY/`, there is a file for each epoch with the
configuration, who owns it, and the UEFI variables. An epoch belongs to a single node, so nobody writes
over what another one wrote: the highest counts, and a node that wakes up late writes in a file that
nobody reads any more. It is written before the machine is armed, and brought up to date when
something changes: up to 5 seconds of changes of UEFI variables may be lost.

If its disks are [kept on several nodes](REPLICATED.md) there is no folder. Then more than half of the nodes of the location keep
that configuration, with its epoch, and a node reads it by asking more than half: the highest counts too. It is one text, whole or
not at all, of up to 2 MiB. The UEFI variables go in it compressed (in a Debian 13 that had started, all of it took 4 KiB, and 16 with Secure Boot), and without the firmware that follows
them in the file of the machine: the other node adds its own. If it does not fit, the machine is not protected, and that is said with what it takes.

If the last changes of a protected machine cannot be written there, the others would start it as it was before. It is tried again every
few seconds. Meanwhile the page says so beside the machine, and after a minute there is the alert `copy_changed`. The node that
starts it from that old configuration has the same alert.

When a node that lost a machine sees there a higher epoch of another, it removes its own old
description of it, without touching the disks. Until it can read it, it lets nobody start that machine
or change anything of it.

"Yes, it could start here" needs all of this at that moment: the location answers and has its mark, it
has the configuration, each disk can be opened to write, and the node has the same ISO, networks, free
ports, kind of firmware and that number free.

[Networks between nodes](NETWORKS.md) are compared by their identity, not by their name, and the node must
have been told already of the card of the machine, so that it keeps its address. The other networks of
`oxhive-net` and the bridges are compared **by name**: that the network `lan` of two nodes is the same one is
something that only people know.

Its card moves with it. The rest of the nodes keep a card with whoever had it until that node is silent for
35 seconds, but a protected machine says with its card the epoch of its last start. A higher epoch is only
given once the previous one is over, so it wins at once. This trusts the nodes of that network: one that lied
about the epoch could take the traffic of a protected machine, though not that of one that is not protected.
All of them need a version that knows this before a machine on such a network is protected.

The nodes hear the first epoch before the machine counts as protected, so that a node that fails right
after that does not leave its card in doubt. One that does not answer within two seconds is not waited
for: it is told in the next round, 10 seconds later at most if it answers by then. If the node of the
machine fails before that, whoever was not told keeps the card for it until the 35 seconds of silence have
passed. If that is the node that has to start it, it refuses until then, and it is tried again after a wait
or on another node. If it is a third one, the machine starts, but that node does not reach it meanwhile.

This was seen before it was put right: with six copies of the same test at once, the node of the machine
failed just after it was protected, and in 9 of 60 tries its card stayed with that node, 8 times for the one
that had to start it and once for the third. Now it has not happened in 60. A test that asks what the other
nodes know at that moment fails 59 times of 60 without this, and never with it.

### Two nodes with the same disk

For disks [kept on several nodes](REPLICATED.md#starting-on-another-node) the second barrier does not depend on any lock: the start writes
its epoch in the copies, which refuse anyone with an older one. What follows is about network drives.

What keeps two copies apart is the deadline. **The lock that QEMU puts on its images is only a second
barrier**, and how much it is worth depends on where they are:

- **A folder of the same computer**, which is where the tests try it. Two managers fought for the disk of one machine, the first with
  6 s left and then with 20 s, looking from outside at which process had it open and locked: 36 times of 36 the one that kept it opened
  it after the other had closed it, and whoever came before was refused (Debian 13, QEMU 10.0.13, AMD EPYC 9V45, the node being a
  virtual machine). It says nothing of the locks of a server of network drives, which were not tried in this way.
- **NFS 4**: the server holds the lock. If a node dies, it keeps it until its lease ends, 90 s by
  default: the other node cannot start the machine before. It looks every 2 s at whether the lock is free, and tries again when it is, or after 10 s. So after a power cut
  **a machine on NFS is back after about a minute and three quarters, and not in the 20 to 23 s of one without that wait**. Another node could
  open the disk 103 s after the first one was cut off, measured once, with NFS 4.2 and the server of Linux as it comes.
  If the node was only cut off and its network comes back before that, the node itself gives the lock back:
  see [below](#a-node-that-is-cut-off-and-comes-back).
  If the server forgot the locks of a node that goes on, the ones of its machines are not taken for granted: each one is held back
  [until they are seen again or it starts again](STORAGE.md#when-it-fills-up-or-fails). Its shared configuration says it, so no other node starts it meanwhile.
- **NFS 3**: the lock of a node that dies is not released until that node boots again or somebody
  removes it on the server. The machine **may not start by itself**. And some servers do not tell one node that another one has the
  disk ([trial](STORAGE.md#two-computers-and-the-same-disk)). So Oxhive does not start on another node a machine with a disk there: it can
  only start again on its own. Use NFS 4.
- **NFS with `nolock` or `local_lock`**, or a file system without locks: there is no second barrier. As with NFS 3, Oxhive does not start
  on another node a machine with a disk there, nor moves it without its disks: it can only start again on its own. The pages of *Storage* and of
  high availability say why. In a single node it works, with a warning.
  - A machine that an earlier version already protected there **goes on being protected**: the deadline still keeps two copies apart. The
    page says it next to the machine, and there is an alert (`locks`) while it lasts. So it is too if a location is mounted again without locks later on.
  - What Oxhive sees is a folder that refuses a lock, and the options `nolock` and `local_lock` of NFS. It **cannot see** a file system that accepts
    locks and does not tell them to the other nodes, such as SMB mounted by hand with `nobrl` or some of FUSE. Do not use those.
- **Two nodes with the same host name** are one computer for an NFS 4 server, and each takes away the
  locks of the other: there is no second barrier. A machine with its disks there cannot be protected, and
  one that already is does not start on the other node, and maintenance does not move it there: each says
  it, with the two names. That does not prevent the first harm: in a trial with two kernels, the machine of
  one node could not write any more as soon as the other one mounted the drive, before opening any disk.
  Give each node a host name of its own **before it mounts the drive** for the first time, or restart it
  afterwards. If only `/sys/fs/nfs/net/nfs_client/identifier` is changed, what was mounted before goes on
  with the old one, and Oxhive cannot see that. Nor does it refuse anything while one of the two does not say
  who it is, as with an earlier version.
- With `soft` mounts, a write that takes too long is given to the guest as an error. With `hard`, QEMU
  may not die while the server does not answer: see the last row of the table above.

Oxhive has to run as the same user number on all nodes that share a location, or they could not open
each other's disks; "could start here" checks it.

### Who may start or change a protected machine

Only `start`. The button and the API pass the wish on to `oxhive-ha`, which decides where. The
automatic start and the return after a restart leave it to `oxhive-ha`. While it is off, its
configuration, disks and snapshots cannot be touched, nor can it be deleted, because another node may
be starting it. To change it, stop protecting it first. Migrating it by hand is refused: maintenance
does it. A restored backup or a copy is another machine, without protection.

The orders of `oxhive-ha` are only accepted from this computer and with its own token. No user, API
token or paired node can give them.

What `oxhive-ha` starts, stops or moves is in the [audit log](AUDIT.md) as done by *High availability*, and so
is a machine that reached its deadline, or that another node took over.

**Closing `oxhive-ha` for longer than about 12 seconds ends the protected machines of the node**, since
nobody extends their deadlines: they have between 12 and 17 left. A module that starts renews them with the
first answers of the other two, before anything else. When a node is shut down, its protected machines are asked to shut down like
the others, but they have those seconds and not the usual 90: those that take longer are cut off, and
start on another node. **Use maintenance before shutting a node down.** Restarting the service, as an
upgrade does, takes much less.

## Limits

- Each protected machine costs a write by consensus every 5 s. It has not been measured with many;
  about a hundred is a prudent limit.
- The consensus needs its share of processor. On a test server with six times more work than
  processors, the cluster kept losing its quorum for tens of seconds: protected machines would have
  stopped. With the package, `oxhive-cluster` and `oxhive-ha` go before the machines when there is not enough
  processor for everybody (`Nice=-10` in `oxhive.service`). The VM manager does not, because the machines
  would start with its priority and because it also makes backups; it has seconds to spare for each
  deadline. For the disk there is no such order, except with the `bfq` scheduler, and what other programs
  do in the same drive counts too. Measured with `crates/oxhive-ha/tests/real/share.py`: three nodes on
  a computer with 4 processors, two turns of 120 s each way. With 20 busy guests per processor, far
  beyond what is reasonable for a node, it had no leader that answered in time for 97 and 117 s without the
  priority, in one stretch until the end of the turn, and 0 s with it. With 6 per processor it was 0 s
  both ways, so there it proves nothing. Leave some processor for the host all the same.
- The disk that keeps the data of the cluster has to finish each write in 0.4 s or less. Up to there,
  the failure of the leader leaves time to renew every lease. The node warns, and there is an alert, from
  0.25 s for one minute. Somewhere between 0.4 and 1 s protected machines begin to be stopped although nothing is wrong with
  them; see [the measure](#with-a-slow-disk). *Availability* says it too, of every node that is managed from there.
- When a protected machine stopped without anybody asking for it and runs again, *Availability* and its own page say for
  a day when it stopped, why, and when and where it started again. Each node remembers what it saw, in `DIR/ha/stops.json`:
  nothing is decided with it. A stop that nobody asked for and that happened while this module did not run on a node is only
  known by the others. The time is that of the node that is asked, and may be some 20 s late if the node that had it was silent.
- Only a machine that is running can be protected, and from the node where it runs. Of one that is off,
  nobody could tell whether another node has it running without protection.
- **Open, and its cause not known:** in one trial with three servers the QEMU of a protected machine ended while it was being moved because a person had
  asked for it. High availability started it again on the same node, 8 s after noticing it, as after any other failure; for the machine it was a power
  cut. It has been seen once, with the programs without optimizing and on a slow computer, and 80 more tries of that move alone did not repeat it. The
  trials with several servers keep now what would tell why: the log of each guard and of each QEMU, who sent each signal that ends a program, and the
  journal of every node.
- `can-start` says whether the disk is within reach, not whether another program is using it. If
  somebody starts by hand, outside Oxhive, a machine with the same disk, this does not see it.
- All nodes need the same version of `oxhive-cluster`: the records are a new type of entry in its log.
- A server of network drives keeps the locks of a node that failed for a while: the one of Linux, 90 s with NFS 4
  unless it is set otherwise, and a node cannot see how long. A start that is refused for that is not a failed
  attempt: it is tried on the other nodes, and then as soon as the lock is seen free or every 10 s, without an end. After 5 minutes there is a warning
  and an alert, because another program may have the disk open. On a disk of the node itself it is a failure like
  any other, and it says so.
- Starting may take long: all the memory of the machine is set aside before its guest runs, and a node under load is
  slow. While QEMU advances (it takes more memory, or it works, for up to 2 minutes without taking more) it is
  waited for without an end, and it is one attempt. Meanwhile it has a deadline that is renewed like that of one
  that runs, so if its node is cut off it is ended and another one starts it. It counts among those that start at
  the same time on its node, and the ones that come after it in the order wait for it, up to a minute.
  Whoever switches it off meanwhile does not wait, and it stays off.
- If the drive does not answer at all, QEMU hangs before it runs a single instruction of the machine. After 12 s without advancing it
  is told to end and the start counts as one that found the disk locked: it is no failed attempt, the other nodes
  go first, it is tried again every 10 s and there is an alert after 5 minutes. A server that has just started gives
  no locks for a while either, also 90 s in Linux.
- A QEMU that waits for its drive does not end when it is killed, but when the drive answers, and what it had sent
  to be written may still arrive then. A node that starts the machine of another one does not know whether that is
  so: the epoch keeps the old one from being started again, and it is the lock of the disk that keeps two from
  writing. With drives whose locks do not reach the other nodes, nothing does.
- A node asks for its flag of maintenance only once the cluster has taken its record again, so one that
  returns with an old record does not set it after somebody ended the maintenance. If the flag is there
  without a record, because it was set from outside this module, *Availability* says so, and ending
  maintenance clears it.

## How it is tested

`crates/oxhive-ha/src/sim.rs` runs whole clusters of three and five nodes, and of two with a [third vote](MEMBERS.md#a-third-vote-for-two-nodes), in virtual time, with the real
decisions and the real replicated state of `oxhive-cluster`. The consensus is reduced to its guarantee: only
a majority writes, in order. In each story there are network cuts, hosts that crash or are suspended,
modules that die and come back, slow disks, lost answers, repeated requests, orders that arrive up to 16 s
late, clocks up to 1 % off, machines that crash, moves that fail and people who ask for things at any
moment, or make machines of their own with the numbers of the protected ones. After every event it checks
that no machine runs twice, and that nobody else touches what those people made. Then everything is
repaired, and each protected machine has to end up running exactly once.

A second test breaks one rule at a time and requires that it is noticed: without each of the rules of the
module, without a deadline that is independent, without checking epochs, with orders that look only at the
number, with clocks 30 % off and with a clock that stops while suspended. Chance hardly ever reaches what
some rules are for: the claim, the mark, checking epochs, stopping a machine before giving back its lease, and
the flag of maintenance. Each of those has a story written for it, which has to go wrong without the rule.

```sh
cargo test -p oxhive-ha                              # 2000 stories, and the broken rules
OXHIVE_HA_SEEDS=50000 cargo test -p oxhive-ha never_two
OXHIVE_HA_SEED=940 OXHIVE_HA_SEEDS=1 cargo test -p oxhive-ha never_two   # repeat one
```

Another test runs the same stories with rules between machines, by chance, that somebody rewrites
meanwhile. Nothing may be assigned or moved where a rule that must be met says no, and nothing may stay off if
some node could have it with the rules. Without looking at the rules, it has to fail.

With two nodes and a third vote the drive may also lose the last things that it had confirmed, when only it and the node that failed knew of them. In 30,000 stories a node led with the
drive alone 106,531 times, and the drive forgot 3495 times. No machine ran twice, and with each broken rule one did.

If it fails, it prints the seed and what happened. Another test uses real processes: three nodes with
their consensus over encrypted connections, `oxhive-ha` as it is started in production, and the
simulated VM manager over HTTP.

The last version went through 30,000 stories without a failure, and 30,000 more of two nodes.
Earlier ones did not: the simulator found two ways of running a machine twice and several of getting
stuck, which are now corrected.

### With real machines

[`crates/oxhive-ha/tests/real/run.py`](../crates/oxhive-ha/tests/real/run.py) starts three nodes as in
production, on one Linux computer, with a folder that they share. The guest writes all the time to its
disk and notices if somebody else does; from outside, its processes are counted. Before the cases, two
guests are put on one disk on purpose, to check that they would notice.

The thirteen cases passed in the last run, with KVM. In all of them each machine ran once:

| What happens | What became of the machine |
|---|---|
| A node dies whole, or it or only its servers freeze | Started on another node after 20 to 23 s; the host had ended the frozen one after 12.6 s |
| Only the servers of a node die | Ended by its guard, started on another node after 20.5 s |
| Its VM manager restarts, or all the servers of the node at once, as in an upgrade | It does not notice. All renewed within 5.2 s, with 11.9 s left |
| Its node shuts down in order | Off after 13 s, started on another node after 21 s |
| Two nodes of three disappear | It ends, and starts again when they return. One without protection goes on |
| A person switches it off, it crashes, or its guard dies | It stays off; it comes back; it comes back |
| Its disk is only on its node | It says so, and it is not started elsewhere |
| Maintenance | Moved live, its disk stays where it was, and it can still start on a third node |
| Maintenance, if it cannot move while it runs | Shut down and started on another node in 9 s |
| **Power is cut everywhere at once** and returns, with three machines | Each one starts by itself, once: after 7 to 21 s. If one node stays off, its machine is on another after 35 to 45 s |

After the power cut each node wakes up in another boot, with its clock near zero. What it had not yet put
on disk is not lost in this trial, as it could be in a real cut.

The guard was tried twelve more times on its own, on a computer with several times more work than
processors: it ended the machine between 3 and 137 ms after its deadline, never before. A machine that
ends sooner than usual after its servers die had a renewal that came late.

On that computer the consensus lost its quorum for up to 54 s at a time, from lack of processor, and the
protected machines stopped, as the limits above say. The nodes of these trials keep their data in memory,
because its disk was as busy.

These thirteen cases have not been tried on a network drive, with separate servers, cutting the power of a real one, nor
suspending it.

### A node that is cut off and comes back

This is `slow` in `packaging/trial/way_cluster.py`: three servers, with the disks of two protected machines in an NFS drive of the third one. The
first one loses its network for 30 seconds. The machines ran on the others after 59 to 67 seconds, in eleven runs. This is where they go, counted from the
beginning of the case, with the cut in its first 7 seconds:

| Seconds | What happens | Can it be shorter |
|---|---|---|
| Up to 18 to 26 | The deadline of the machines passes, and their own node ends them | No: before that they may be writing |
| Up to 26 to 31 | The lease ends for the others too, with its margin, they agree on a node, and that one tries | No: it is what makes sure that they have ended |
| Up to 37 | The server keeps the disks locked for the node that is cut off. Each start is refused, and its process lasts less than a second | No: that node may still have something on its way to the disk, and only it can say that it does not. If it never comes back, the server waits for its 90 seconds |
| Up to 58 to 63 | The network is back, and the kernel of that node is still silent. It sends again what nobody answered after twice as long each time, and the last wait was of 25 seconds. What gives the locks back is there | Not safely: see below |
| Up to 59 to 67 | The locks are free, and the others see it | It was up to 10 seconds, and now they look every 2 |

**The silence of the kernel was not cured.** Closing that connection as soon as the server is reached makes the kernel open another one and send everything at once, and the
machines then ran after 36 to 47 seconds when it went well. But the server also uses the connection to ask a node to let go of a file (its delegations), and with a new one it
did not reach the node: in 11 of 22 runs the drive stopped answering to the others, and a machine stayed off for longer than without it, in most of them for more than two minutes. With
the delegations turned off in the server it did not happen in three runs, but that server is usually not ours. So Oxhive leaves the connection alone.

**A move waits for a drive like that.** After several cuts, the server of Debian 13 may ask a node for a file back through a connection that is already gone. It was seen in the trial: that request
is lost, and it is not made again, although the server reaches the node a quarter of a second later. Whoever writes on that file is told "later" until the server takes it away by force, some 90 s after asking, and its kernel notices up to
15 s after that. Until then that kernel holds the folder closed for everything else of its node, and the drive looks well, because reading it goes on. The file was the shared configuration of the machine, which the other node reads. So before a
move, the node that has the machine tries in its drives what the move is going to do there, for up to 2 seconds: a new file in the folder of the disks and, if the machine is
protected, a change in the folder with its shared configuration and opening that file to write. If it does not end, the move waits and says so, and the look goes on: there is never more than one for each machine.

Why a start was refused is in *Tasks* of the node that tried it, in the page of the machine while it waits, and in `logs/ha.log`, which also says when it runs at last.

### With a slow disk

Three nodes with only `oxhive-cluster`, on one computer with 4 processors and nothing else to do, where each
`fsync` and `fdatasync` takes some time more. One lease is renewed as `oxhive-ha` does. After 15 s
the leader is killed. Four turns for each delay; the table has the worst and the best of them. The last
column is the least time that was left before a machine under that lease would have been ended: below zero,
it was ended. In the first row up to three renewals were on their way, and in the others two, as
`oxhive-ha` does with what a change takes in each.

| Each write to disk | A change takes | A majority again after the leader dies | Time left |
|---|---|---|---|
| 0 s more | 0.0 s | 4.1 to 3.6 s | 8.4 to 8.8 s |
| 0.4 s more | 1.6 to 1.2 s | 7.9 to 6.9 s | 4.4 to 5.0 s |
| 1 s more | 4.6 to 4.0 s | 13.0 to 11.9 s | -1.6 to -0.1 s |
| 1.5 s more | most not in time, also without killing the leader | 17.1 to 6.2 s | -18.1 to -11.1 s |
| 2 s more | almost none in time | 21.6 to 7.6 s | -49.2 to -18.2 s |

So **with 1 s for each write, a healthy machine is ended when the leader dies**, and with 0.4 s it is not.
Where it begins is somewhere between the two, and was not measured: 0.4 s is what is promised. The alert
`cluster_disk` comes before that, from 0.25 s for one minute.

With three on their way also when the disk is slow, it went worse: -3.9 s in the worst turn with 1 s
more, and -38.7 s with 1.5 s more. With 0.4 s more it gave nothing (4.3 to 4.7 s).

The limits are not made longer to win there: they would also lengthen the time that the machines of a node
that dies are off.
