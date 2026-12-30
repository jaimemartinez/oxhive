# Exercises

[Español](es/92-exercises.md)

These are longer than those at the end of each chapter, and each one joins several. Whoever can do the six, and say why each step is there, can look after an Oxhive that others depend on.

Do them on nodes that can be erased, with invented data. Each exercise says what you have, what is asked, and how to know that it is done. The answer is folded: write yours first, also if it is only three lines.

The script of the fourth was run as it is here, with the two ways of making it fail. The trial that does the first three and the fifth in the way that the answers say is written, and it was not tried yet.

![Six exercises, from one node to three and a sheet of paper, with the chapters of each one](img/92-ladder.svg)

## 1. The file that was in no copy

**What you have.** One node, and a machine `shop` with a Linux inside. **Chapters:** [Snapshots](24-snapshots.md), [Backups](30-backups.md), [Restore](31-restore.md).

Prepare it. Inside `shop`, write a file of orders, and between one line and the next do what is said:

1. Write `order 1`. Take a snapshot, `before`.
2. Write `order 2`. Make a backup.
3. Write `order 3`. Then delete a second file, `invoices`, that was there from the beginning.

**What is asked.** Bring `invoices` back without losing any order. Then delete the whole machine, as if somebody had made a mistake, and bring it back with everything that can be brought back.

**It is done when** `shop` runs with `invoices` and with the most orders possible, and you can say which are missing and why.

<details><summary>A hint</summary>

Before you touch anything, ask what each way back would take away. There is one that takes nothing.

</details>

<details><summary>Answer</summary>

The snapshot has order 1. The backup has 1 and 2. Only the machine has the 3. So neither **Restore…** of the snapshot nor **Restore over the machine…** is good: each one brings the file and loses orders.

1. In the backup, **Browse files**, and download `invoices`. Nothing in the machine changes.
2. Copy it into the machine, with `scp` for example. Now it has everything.
3. Make another backup **now**. That is the step that people forget, and what makes the second half easy.
4. Delete the machine. Its snapshots go with it. Its backups stay.
5. In the last backup, **Restore…**. Start it. The three orders and the invoices are there.

If you skipped step 3, order 3 is lost for ever. It is not a fault of the tool: nobody had copied it.

</details>

## 2. A shop, its data and three people

**What you have.** One node. **Chapters:** [Networks of a node](41-networks-of-a-node.md), [The firewall](43-firewall.md), [People and roles](50-people-and-roles.md).

There are three machines: `web`, with the page of the shop on port 443; `db`, with a database on port 5432; and `desk`, the computer of somebody in the office.

**What is asked.**

- `desk` opens the page of `web`. It cannot reach `db` in any way, even with a rule written by mistake.
- `web` asks `db`. `db` begins no conversation with `web`.
- Marta sees `web` and can restart it, and cannot change it. She does not know that `db` exists.
- Ana manages `db` and nothing else.

**It is done when** you have seen each *no* with your own eyes, and not only each *yes*.

<details><summary>A hint</summary>

"Even with a rule written by mistake" is not solved with a rule. Think of what each machine is plugged into.

</details>

<details><summary>Answer</summary>

**Two networks.** `office`, where `desk` and `web` are, and `inside`, where `web` has a second card and `db` has its only one. `desk` and `db` share no network, so a rule between them would do nothing.

**Three groups and two rules.** `desks` may reach `webs` on `tcp/443`. `webs` may reach `data` on `tcp/5432`. There is no rule for the way back, and none is needed: answers go back by themselves.

**What *Why does this not arrive?* says:**

| From | to | on | It says |
|---|---|---|---|
| `desk` | `web` | `tcp/443` | *Not stopped by Oxhive* |
| `web` | `db` | `tcp/5432` | *Not stopped by Oxhive* |
| `desk` | `db` | `tcp/5432` | *It does not arrive*: *They share no network, and Oxhive does not take anything from one to another* |
| `db` | `web` | `tcp/443` | *It does not arrive*: *No rule allows it and inbound traffic is denied by default* |
| `desk` | `web` | `tcp/22` | *It does not arrive*: *No rule allows it and inbound traffic is denied by default* |

**Two users.** `marta`, **Operator** over `web` alone. Restarting needs that role, and it does not let her change the machine. `ana`, **Administrator** over `db` alone. Enter as each one: the other machine is not in the list.

If you gave Marta **Viewer**, she cannot restart it. If you did not like that an operator also reads the files inside the backups, you were right, and [a role of your own](50-people-and-roles.md#2-a-role-of-your-own) solves it.

</details>

## 3. Everything is slow on Mondays

**What you have.** One node with two machines, `shop` and `reports`, each with as many cores as the node. **Chapters:** [Priorities, guarantees and limits](13-priorities-and-limits.md), [Every day](70-every-day.md), [Find a fault](80-find-a-fault.md).

Prepare it. In both, run something that takes all the processor, as many times as cores the machine has. This is one:

```sh
sh -c 'while :; do :; done' &
```

**What is asked.** Say, with a figure and without entering the machines, that `shop` is slow because of the processor. Then make it go well, without stopping `reports`, and prove it with the same figure.

**It is done when** the figure of `shop` went down while both went on working, and you can say what `reports` pays for it.

<details><summary>Answer</summary>

The figure is **Waiting for the processor**, in **Priority, guarantees and limits** of the page of `shop`. With both working it is high: for a large part of the time it wanted the processor and did not have it.

There are two ways, and they are not the same:

- **Importance.** `shop` **Critical**, or `reports` **Background**. `reports` still uses the whole node when `shop` sleeps. It is what you want here.
- **A limit** to `reports`. It also works, and `reports` never goes over it, not even at night with the node empty. It is for a machine that must never take more than its part.

After the change the figure of `shop` goes down, and that of `reports` goes up. Nothing was made faster: you decided who waits. If both have to go well, what is missing is a processor, and [How to design it](82-design.md#processor) says how to count it.

When you finish, end those processes inside: `pkill -f 'while :'`.

</details>

## 4. Friday, by itself

**What you have.** A node with some machines on, and the files `oxhive.token`, `oxhive.curl` and `ox.sh` of [Automation](72-automation.md). **Chapters:** that one, and [Backups](30-backups.md).

**What is asked.** A script that, for every machine that is on, takes a snapshot with the date in its name and makes a backup. If one machine fails, it goes on with the others, and at the end it says that something failed.

**It is done when** you have made it fail in two ways and it said so in both: with a machine that cannot be copied, and with **a node that does not answer**.

<details><summary>A hint</summary>

Stop Oxhive and run your script. If it ends without a complaint, it would have done the same on the Friday that matters.

</details>

<details><summary>Answer</summary>

```sh
#!/bin/bash
# Before the weekend: a snapshot and a backup of every machine that is on. One that fails does not stop the others.
set -o pipefail
. ./ox.sh
ids=$(ox GET /vms | jq -r '.[] | select(.status == "running") | .id') || { echo "the machines could not be read" >&2; exit 2; }
name=friday-$(date +%F) bad=0
for id in $ids; do
  ox_do POST "/vms/$id/snapshots" "{\"name\": \"$name\"}" || bad=1
  ox_do POST "/vms/$id/backups" || bad=1
done
exit $bad
```

The line of `ids` is the exercise. If the list is asked inside the `for`, a node that does not answer gives an empty list, the loop has nothing to do, and the script says that all went well. `pipefail` is there because without it only `jq` counts, and `jq` is happy with nothing.

The second time on the same day the snapshots fail, because they already exist, and the backups are made. It is right that it says so.

Who takes those snapshots away? Nobody. Either the script deletes the one of last Friday, or you use [the rule of the node](24-snapshots.md#by-themselves), which also cleans. And its token needs the role of operator, and not more.

</details>

## 5. The day of the electrician

**What you have.** Three nodes in a cluster, `north`, `south` and `east`, with a location that all see. `web` is [protected](62-high-availability.md) and runs in `north`. Next to it, `tests` is not protected. **Chapters:** [Move machines](61-moving-machines.md), [High availability](62-high-availability.md), [Maintenance](63-maintenance.md), [Disasters](81-disasters.md).

**What is asked.** Write first what will happen in each step, and for how long `web` will not answer. Then do it, and compare.

1. Someone comes to change the plug of `north`. It has to be off for an hour, and nobody may notice.
2. `north` comes back. At that moment, the power of the node where `web` is fails, without warning.
3. Before you repair it, another node fails too.
4. Power comes back to both.

**It is done when** what you wrote is what happened, or you know why it is not.

<details><summary>A hint</summary>

In step 3 one node is left, and it is well. Ask yourself what it knows of the other two.

</details>

<details><summary>Answer</summary>

| Step | `web` | `tests` |
|---|---|---|
| 1. [Empty for maintenance…](63-maintenance.md) in `north`, and wait for **Empty: it can be switched off** | Moves while it runs. It stops for an instant | Moves too, if its disk is in the shared location |
| 2. The node with `web` loses its power | It is off for about two minutes with its disk in an NFS drive, because the server keeps it locked for 90 seconds for the node that died. Without that lock it is half a minute. Then it starts in another one, as after a power cut | If it was in that node, it is off until the node comes back |
| 3. One of three is left | It is off. The node ends it by itself within 20 seconds, because one is not a majority | If it was in the node that is left, it goes on |
| 4. Two or more are back | It starts by itself, once, in one node | It starts with its node if it was told to |

Step 3 is the one that surprises. The node that is left does not know if the others are dead or only cut off, and if they were alive, there would be two `web` on one disk. The machine that nobody protects goes on, because nobody else would start it.

It also says how much a third node is worth: with it you had one failure for free, and not two. And if those two nodes never came back, [Disasters](81-disasters.md) begins there.

</details>

## 6. On paper: the office of a bookkeeper

**What you have.** A sheet of paper, and an hour. **Chapters:** [A plan of backups](35-a-plan-of-backups.md), [How to design it](82-design.md), [Hardening](55-hardening.md).

Vera has an office with 12 people. They work from eight to six with a program of accounts, on a Windows of 16 GiB and 4 cores, with a database of 200 GiB in a Linux of 24 GiB and 4 cores. There are also a small file server of 8 GiB with 1 TiB, and a mail server of 8 GiB. She says: "If the accounts stop for a morning, I can bear it once a year. If we lose the invoices of a day, I cannot. I have nobody for computers: my nephew comes on Saturdays". Power is cut some two times each year.

**What is asked.** The shape, the memory of each node, where the backups go and how often, and the three things that you would tell her in writing before she signs.

<details><summary>Answer</summary>

**Shape: two nodes, paired, without a cluster.** A morning off can be borne, and nobody there would understand a cluster at three in the morning. Two nodes *with* high availability and no [third vote](62-high-availability.md#with-two-nodes-a-third-vote) would be worse than without: if one is lost, the other stops what it protects.

**Memory.** 16 + 24 + 8 + 8 = 56 GiB. One node has to hold all four on a bad day, with 4 GiB for itself: 60. That is 64 GiB **in each one**. On normal days, the accounts in one, and the files and the mail in the other.

**Backups.** The accounts and the database, every hour while they work, because what cannot be lost is a day, and an hour is cheap: only what changed is written. The files and the mail, every day. The first repository on another drive, never on that of the machines, and the second copy in another building or in S3, with [a key that cannot delete](32-far-copies.md#what-the-key-can-do). Protected for 30 days. The recovery key on paper, in two places, neither of them the office alone.

**Every hour is of the database too**, so its system must put its files at rest: the [guest agent](10-machines.md#the-guest-agent), or a copy made by the database itself.

**A battery** for the two nodes, that asks them to shut down in order. Two cuts each year are two chances of learning what a drive had not written yet.

**In writing:**

1. If a node dies, somebody has to start the machines in the other one, following a sheet. It takes as long as that person takes to arrive, and up to one hour of work is lost.
2. Oxhive is at an early stage, and says itself not to use it in production. Until that changes, this design is an exercise and not an offer. If she signs with another platform, the sums are the same.
3. The rehearsal of a restore is once every three months, on a Saturday, with the nephew doing it and nobody helping.

If you chose three nodes, ask yourself who will be there when it fails. If you chose one, ask how long it takes to buy a server in August.

</details>

## Are you there?

You do not need to know it by heart. You need to know where to look, and what not to do in a hurry. Mark the ones that you have **done**, not read:

| | Chapter |
|---|---|
| I restored a machine from the copy that is outside the building | [32](32-far-copies.md) |
| I know where the recovery key is, and somebody else does too | [30](30-backups.md) |
| I cut the power of a node on purpose | [62](62-high-availability.md) |
| I saw an alert arrive on my phone | [70](70-every-day.md) |
| I entered as another person, and saw only what they should see | [50](50-people-and-roles.md) |
| I moved a machine while somebody used it | [61](61-moving-machines.md) |
| I updated a node, and went back | [71](71-updates.md) |
| I found a fault by the order of the layers, and not by restarting things | [80](80-find-a-fault.md) |
| I have written on paper what my design does not cover | [82](82-design.md) |

## To know more

- [Known limits](../LIMITS.md), once more. After these exercises you will read it with other eyes.
- [The plan](../PLAN.md) says what was tried, and with what. If you try something that is not there, tell it.
- [The beginning of the guide](README.md).
