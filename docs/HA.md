# High availability and maintenance

`oxhive-ha` decides on which node each protected machine runs, starts it on another one when its
node is lost, and empties a node before maintenance. The rule above all others: **a machine never
runs in two places at once**. When it cannot be sure, it starts nothing and says why.

## What is really protected today

Nothing yet. The decisions are written and tested, but `oxhive-vm` does not have the API they
need ([below](#what-the-vm-manager-has-to-provide)). Once it does, there will still be no shared or
replicated storage for the disks of machines, and that decides who can be saved:

| Situation | What happens |
|---|---|
| The disk is only on the node that failed | It is not started anywhere. It says so from the first day, not on the day of the failure: "If that node failed, it could not start anywhere else" |
| The disk is within reach of another node (for example, a network file system mounted on both by the administrator) | It starts there |
| The machine stops by itself and its node is fine | It starts again on the same node, with or without shared disks |
| Maintenance, with all nodes well | It can be moved live with its disk ([how](MIGRATION.md)), so shared storage is not needed |

This module never assumes that a disk is reachable. It asks each VM manager "could you start this
machine here?" every 30 seconds, and again just before starting it, and anything other than a clear
yes is a no.

## How it works

`oxhive-cluster` stores, by consensus, *leases* and small *records* that only change if nobody has
changed them since they were read.

- **Lease of a machine** (`ha-vm-7`): held by one node, 20 s, renewed every 5 s. Each time it is
  granted it gets an *epoch*, higher than any previous one.
- **Record of a machine** (`ha-vm-7`): which node has to run it (`target`), whether everything that
  may be running has a deadline (`armed`), and the epoch with which it is being started (`claim`).
- **Lease of a node** (`ha-node-2`): renewed only while its VM manager answers. When it stops being
  renewed, the node is considered gone.
- **Lease of the coordinator**: one node decides where machines go. It is only there to avoid useless
  work: with two coordinators, the records would still allow only one decision.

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
   elsewhere.
5. To remove the deadline (when unprotecting it or moving it live), first `armed` is removed for
   everyone, and only then the deadline.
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

No node trusts the time of another: only durations are compared, each one with its own clock. If all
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

If a whole cluster loses quorum, all protected machines stop. Whoever prefers a machine to go on
whatever happens should not protect it. With two nodes, the loss of either one leaves no majority, so
protecting machines makes things worse: three are needed.

Pausing the machine instead of killing it was discarded: a paused QEMU still holds its disks and
pending writes, and when it is resumed nobody knows whether another copy has already used them.

## What happens when something fails

| Failure | On the node that has it | On the others |
|---|---|---|
| The host dies | | After 22 s, those of its machines that can start elsewhere do so |
| The network is cut | Protected machines killed at 17 s; the others go on | The majority starts them after 22 s |
| The network comes back | It sees that they belong to others. Nothing comes back by itself | It is given nothing until it has been present for 60 s, doubled each time it has disappeared in the last hour |
| `oxhive-ha` dies | They go on. If it is back in less than about 15 s, it continues with the same epochs | Otherwise, as if the node were gone |
| `oxhive-cluster` dies on one node | As with `oxhive-ha` | The same |
| The VM manager dies | The same: without it nobody can extend deadlines | The same |
| Very slow disk | Renewals arrive late. If they do not arrive in time, as with a cut | The same |
| The guest hangs | Nothing: it is running, and this module does not look inside | |
| The guest or a person switches it off | It is respected: it stays off until a person asks | |
| QEMU crashes | It is started again, after 10 s, 20 s, 40 s… up to 5 min | After three failures, on another node |
| It cannot start | Another node is tried | After five attempts it gives up until a person asks |
| QEMU does not die when killed (blocked on a disk that does not answer) | **Not covered**: the guard cannot end it in time | It could write if the disk came back. It needs storage that rejects old epochs |

There are no avalanches: each node starts two machines at a time, in the order asked for (one that
goes later waits up to a minute for those before it), and only where memory and processors allow, as
decided by `oxhive-placement`. Attempts are forgotten after five minutes running well.

## Maintenance

1. **Plan.** It says which machines would go where, in which order and how: live, or stopped and
   started again if they cannot move live but another node can start them. Also what cannot move and why
   (*blockers*), what would be left in danger (*risks*, such as losing the majority) and which machines
   would have nowhere to go if another node failed (*warnings*). Nothing is touched.
2. **Start.** It needs the identifier of the plan that was seen: if anything has changed since, it is
   refused. With blockers it is always refused; with risks, unless they are accepted.
3. **Execution**, one machine at a time. Before each step the plan is made again with what is there at
   that moment. If something no longer fits, it waits, says why and tries again. The state is in the
   cluster, so it goes on after restarting the module or the node.
4. **Ready**: nothing runs on the node. Nothing new arrives while it lasts.
5. **End**, or cancel halfway: whatever is moving is allowed to finish, and what was already moved
   stays where it is.

A machine that is being moved live is not protected meanwhile. If its node dies in that moment, it is
not started by itself elsewhere: a person has to look.

## What the VM manager has to provide

HTTP on loopback, with `Authorization: Bearer` and the token that `oxhive-ha` leaves in
`DATA/ha/api.token`. Bodies and answers are JSON. `200` means done; `4xx` with `{"message"}`, that it
was not done **and never will be**; anything else, that it is not known.

| Request | Body | What it has to guarantee |
|---|---|---|
| `GET /ha/machines` | | `{"now", "machines": [...]}`. `now`: its clock in ms, `CLOCK_BOOTTIME` |
| `POST /ha/machines/{id}/can-start` | `{"identity"}` | `{"yes", "why"}`: disk and configuration within reach, with current data and the same identity |
| `POST …/can-move` | `{"to":{"id","name"}}` | `{"yes", "why"}`: the prior check of a live migration |
| `POST …/start` | `{"identity","epoch","until"}` | Starts it with a deadline. Refused if `epoch` is not above the last one, or if `until` has passed, which is checked last |
| `POST …/extend` | `{"epoch","until"}` | Moves the deadline forward, or gives one to a machine that has none, and marks it. Refused if that epoch is closed or if it is being moved |
| `POST …/shutdown` | `{}` | Asks the guest to shut down and returns |
| `POST …/stop` | `{"epoch"}` | Ends it and closes every epoch up to that one. It answers when it is off. Also for machines it does not know. Refused if it has a higher epoch |
| `POST …/free` | `{"epoch"}` | Removes the deadline and the mark, and closes the epochs up to that one. The trace of a machine that was moved is only erased if `epoch` is above its own |
| `POST …/migrate` | `{"to":{"id","name"}}` | Moves it live and returns. Refused while it has a deadline |

Each machine of the list has `id`, `identity`, `name`, `cpu`, `memory_mib`, `marked`, `epoch`, `note`
(why the last start or move failed) and `state`: `running` with `until` (or `null` without a
deadline), `off` with `why` (`idle`, `asked`, `crashed`, `ended`), `moving`, or `moved` with `to` (the
identifier of the node in the cluster).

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

`crates/oxhive-ha/src/simulated.rs` is a reference that keeps this contract in memory, also over HTTP.

## Limits

- Each protected machine costs a write by consensus every 5 s. It has not been measured with many;
  about a hundred is a prudent limit.
- The consensus needs its share of processor. On a test server with six times more work than
  processors, the cluster kept losing its quorum for tens of seconds: protected machines would have
  stopped. Leave some processor for the host.
- Only a machine that is running can be protected, and from the node where it runs. Of one that is off,
  nobody could tell whether another node has it running without protection.
- `can-start` says whether the disk is within reach, not whether another program is using it. If
  somebody starts by hand, outside Oxhive, a machine with the same disk, this does not see it.
- All nodes need the same version of `oxhive-cluster`: the records are a new type of entry in its log.
- An order to set maintenance that arrives after it ended may leave the node marked. The interface
  says so, and ending maintenance again clears it.

## How it is tested

`crates/oxhive-ha/src/sim.rs` runs whole clusters of three and five nodes in virtual time, with the real
decisions and the real replicated state of `oxhive-cluster`. The consensus is reduced to its
guarantee: only a majority writes, in order. In each story there are network cuts, hosts that crash
or are suspended, modules that die and come back, slow disks, lost answers, repeated requests, orders
that arrive up to 16 s late, clocks up to 1 % off, machines that crash, moves that fail and people who
ask for things at any moment. After every event it checks that no machine runs twice. Then everything
is repaired, and each protected machine has to end up running exactly once.

A second test breaks one rule at a time and requires that two copies appear: without each of the
rules of the module, without a deadline that is independent, without checking epochs, with clocks
30 % off and with a clock that stops while suspended.

```sh
cargo test -p oxhive-ha                              # 2000 stories, and the broken rules
OXHIVE_HA_SEEDS=50000 cargo test -p oxhive-ha never_two
OXHIVE_HA_SEED=940 OXHIVE_HA_SEEDS=1 cargo test -p oxhive-ha never_two   # repeat one
```

If it fails, it prints the seed and what happened. Another test uses real processes: three nodes with
their consensus over encrypted connections, `oxhive-ha` as it is started in production, and the
simulated VM manager over HTTP.

The last version went through 120,000 stories (1.1 million starts, 87,000 live moves) without a failure.
Earlier ones did not: the simulator found two ways of running a machine twice and several of getting
stuck, which are now corrected.

It has not been tried with real machines, nor cutting the power of a server.
