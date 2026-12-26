# Rules between machines, and balance

`oxhive-balance` says which machines go together, apart or only on some nodes, and which move is worth it. It
runs on each node of a cluster. The rules live in the cluster and [high availability](HA.md) follows them
even if this module is off.

**State:** rules, advice, and doing by itself what it advises. The last one is off until an administrator chooses it: at any
time or only at certain hours ([below](#by-itself)).

## Nodes that were not needed

The page also says for how long each node could have been off in the last four weeks. **It is only told: Oxhive switches no node off and wakes none.**
It is to see whether that would be worth it. Each node writes in the cluster how busy it was, one figure for each two hours: the highest of its half-hour averages.

A node counts as not needed only if all of this is true. Whatever is not known counts as needed, and the page says why:

| Condition | How it is known |
|---|---|
| Without it, and with one more gone, there are three nodes left and a majority of all that vote | With four nodes or fewer it never happens |
| Every machine that runs on it fits in the others, with all the memory that it was assigned, without copying disks and meeting every rule, preferences too | The same engine that places machines, with what the nodes answered. If nobody has asked whether a machine can be moved, the page says which |
| The protected ones would still have where to start if any other failed | As high availability does it |
| Nothing lives there: containers, templates, machines that are off, or that use a device or a folder of the node | What the node says of itself |
| The others would be calm: under 55 % of their processor, and under the limit of work with the largest one gone | The work of all the nodes in those two hours. Two hours that some node did not measure do not count |
| For four hours in a row, and not again until twenty hours after | |

- It looks back with the machines where they are **today**. It does not know which ones there were then, nor would anybody have known beforehand when the work
  would come. So it is the most that could have been saved.
- The energy is what the node takes with nothing to do, as written in [Advice](ADVICE.md), for those hours. Its work would have been done by another one.
- It does not look at backups kept only in that node, shared folders, replicated copies nor what it does for another site.
- It needs a week of figures of all the nodes at once. A node with an earlier version tells none, and then nothing is said.

## Rules

| Kind | Meaning |
|---|---|
| Apart | No two of these machines on one node |
| Together | All of them on one node |
| Only | Each one on some of these nodes |
| Never | None of them on these nodes |

A rule is a preference unless it says `must`. A preference is met when it can be. One that must be met keeps a
machine off rather than start it where the rule says no, with one exception: **together never keeps a machine off**,
because two machines running apart are better than one that does not run.

- They name machines by identity, not by number. So a rule follows its machine when it is moved or started on another
  node, and when a backup is put back over it or it goes back to a snapshot. A clone, a machine made from a template, one
  restored as new and one started at another site are other machines, with no rules.
- **What cannot be is said when it is written**, not when a node dies. Rules that contradict each other are refused, with the
  fewest that clash. Those that need more nodes than there are, too. It also says what is not met now and which protected
  machines would stay off if each node failed.
- Writing a rule moves nothing and stops nothing.
- They bind high availability and the advice, not people. Whoever may start or move a machine can do it anywhere, and the page then
  shows the rule as not met. A machine that is not protected is started by a person or with its node, without looking at the rules.
- All of them are one record, replaced from the version that was read: two people never overwrite each other. A record
  holds up to 60 KiB, which is some 1,000 machines named.
- A new rule takes a moment to reach every node. What high availability decides in between follows the rules from before, and the
  page then shows the new one as not met.
- A record that cannot be read counts as no rules, and it is said. A machine that is off is worse than a rule that is not met.
- A node with a version of high availability from before the rules may place a machine against them. The page
  names those nodes until they are updated.

High availability asks the same functions (`oxhive_placement::rules`) in three places: where to start a machine whose
node is gone, the plan to empty a node, and what would have nowhere to start. When a preference cannot be
met it starts the machine anyway and says so in its record. While a machine is moving it counts on both
nodes. One whose node is gone counts nowhere, and whoever is placed next looks at the one placed before.

## What is worth moving

Other platforms move machines to make the bars equal. That moves a lot, gains little and often moves back. Here a move
needs a reason, in this order:

1. A protected machine is off because of a rule, and another one can make way for it.
2. A rule is not met.
3. A node has too much work: processor over the limit (80 %, can be changed) or memory over 90 %, **both** as the average
   of the last hour **and** in the last ten minutes. If only one is true, it is a peak or it is over.

And it has to pay:

| Condition | Value |
|---|---|
| Where it goes stays below the limit, counting the machine | by 15 points, except for rules that must be met |
| It removes the excess, or at least | 5 points |
| Copying takes at most | 15 minutes for work, 1 hour for a preference |
| Its declared memory and processors fit | as high availability counts them: each machine with what its QEMU takes besides, and without what the node keeps for itself |
| Nobody protected is left with fewer places to start | none |
| No rule is further from being met | none |
| The machine has been measured on that node | 45 of the last 60 minutes |
| Its disks are not in an NFS drive that both nodes use and whose server takes them for the same one, since each would take away the locks of the other | always |
| The drives where its disks would stay answer and have no problem | when it is asked |
| It was moved, by anybody | not in the last 24 hours |

Nothing is advised with a node in maintenance or being emptied, without a majority, or about a node with no news in twelve
minutes. A report that was already there when the module started counts as old until it changes.

A node tells the others at once when a machine arrives, leaves, starts or stops there (it looks every 10 s). While two nodes say
that they have the same machine, or for two minutes if none does, nothing is advised: the picture is half old, and moving
another machine by it could undo what has just been done.

Every piece of advice says what is wrong, what is gained, and what it costs: the least and the most time that is expected in all (see below), the pause (the longest of its last move and of the last five from that node to that one; or if there
is none, of the last five from that node; if nothing has moved from there, it says that it is not known) and, for a protected machine, that it has no protection
while it is copied. Both nodes are asked before it can be accepted. High availability moves the protected ones, and has the last word.
The time is the copy at 110 MiB/s, a network of 1 Gbit/s, and what the last five moves from that node to that one took besides their copy: with the one that took
least and the one that took most. If they took less than that copy, the network is faster and it counts so. The way back is learned apart, because two nodes are seldom alike, and each move counts for a week. Until one is seen, or if this copy is
much longer than those, it says "At least", with 12 s for preparing it and ending it. A protected machine takes 7 s more, until it is protected again. What is decided by the time is decided by the most.
It is what has been seen and not a promise: what its last move took is said too, and if the drive of either node takes 0.25 s or more for each write, that it may be longer. What is certain is
that if the disks and the memory are not all in the other node 15 s after stopping the machine, it goes on where it was. Starting it on the other node comes afterwards and has no such limit:
with disks that both nodes share, it waits for the server of that drive. When a node has too much work and nothing solves
it, the page says why for the machines that use the most.

**Why it ends.** Each move leaves the rules nearer to being met, or leaves them as they were and lowers the sum of the
excess of work, because where a machine goes never passes its limit. Neither can go down for ever.

## By itself

Only what is advised is done, with the same conditions and some more:

| Condition | Value |
|---|---|
| The same advice has stood | for 3 minutes |
| No machine has changed node, nobody has changed a rule and no move has ended | for 10 minutes, or an hour if the reason is too much work |
| Every node with news has told how it is since the last move | always |
| High availability is starting or moving something, or any machine is between two nodes | it waits |
| The machine is protected | only if that is chosen apart: while it moves, nobody would start it if its node died |
| Its last move stopped it for longer than 1 s (can be changed) | only for a rule that must be met, or for another machine to start |
| Somebody has access to it in its node and would not have it in the other one, or that is not known | never: it is only advised, and a person may accept it. It is asked again just before each move |
| The drive of either node takes 0.25 s or more for each write of the cluster | it waits, unless it is for a protected machine that is off to start |
| It has to end before the chosen hours do | by the most that is expected |
| Nobody knows whether the machine was moved in the last day (its node is new, or lost what it kept) | left alone for a day, unless somebody accepts the advice |
| A move of that machine failed | not tried again for a day |
| Three moves in a row failed | nothing else for a day, or until somebody saves again how it is done |

Turning it off lets the step that is under way end, and nothing else begins. Each move is kept with what was wrong, what was expected and
what was measured: the last 60.

### Only one decides

Each node writes what it uses in a record (`bal-node-N`) every five minutes, and every node judges the same records with the
same function, so all of them say the same. That is enough for advising, but two nodes may read at different moments. So
what is going to be done is one record for the whole cluster (`bal-work`), with the order under way and the last moves:

1. The node that has the machine writes the order **from the version that it read**. If another node has written meanwhile, it is refused. While
   there is an order nobody writes another one.
2. On its next round it looks again. If the advice is no longer the same, it deletes the order and nothing has happened.
3. It writes that it begins and, if that took less than a minute, it moves the machine like a person would: the VM manager asks both
   nodes again, and high availability does it with the protected ones and has the last word.
4. It writes how it ended. An order with several machines goes from one to the next, each by the node that has it.

If the service starts again halfway, it looks at where the machine is. If a node says nothing for twelve minutes, any other one
closes its order; that node could no longer begin it, because it had a minute. Nothing here can make two copies of a machine: that is
up to the VM manager and high availability, which do not trust this module.

It is a module of its own, and not a part of high availability, because that one ends machines when it fails. This one can be
wrong, slow or off without anything stopping: its node is left out of the advice after twelve minutes, and nothing else notices.

## What comes next

- **Nodes switched off when they are not needed.** Only a design:
  - It needs a way to switch them on again that has been **tried** with each node (Wake-on-LAN or its management card). One that has never
    woken up is never switched off.
  - It never takes away a vote: with three nodes, none can be off. Only nodes that do not vote, or those left over with five or more.
  - What is left has to hold everything with one more node failing, with the rules, for the busiest hour of the last weeks and not for
    the current one.
  - It is emptied like for maintenance, so it is never in a hurry, and whatever cannot leave cancels it.
  - It is switched on before it is needed: from 70 % of what is left, when a node fails, or at the hour when work usually comes.
  - It pays only if it is off for hours. One that would be switched on twice in a day stays on.

## How it is proven

`crates/oxhive-balance/tests/judge.rs` makes thousands of clusters by chance, with loads, rules, protected machines, nodes in
maintenance and missing figures, does what is advised until there is nothing more, and works out again by itself that each move leaves
the rules as a whole nearer to being met, no protected machine has fewer places to start, no node passes its limit because of a move, nothing moves without
measures, and it ends. `tests/auto.rs` has several nodes that decide at once, with lost answers, services and nodes that stop, moves
that fail, and people who move machines and change rules meanwhile: never two moves at once, no machine twice in a day, nothing with a node in
maintenance, and a broken rule costs no more moves than the fewest that there can be, found by trying every way of placing the machines: one, or more if meeting a rule
that must be met breaks a preference, and then the advice says so. The rules are compared with trying every way of placing the machines. High availability runs its stories of
cuts and crashes with rules that change meanwhile, and without looking at the rules those stories have to fail.
