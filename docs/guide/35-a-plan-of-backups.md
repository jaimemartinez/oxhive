# A plan of backups

[Español](es/35-a-plan-of-backups.md)

At the end of this chapter you will have a plan written on one sheet: what is copied, how often, where, how much space it takes, and who does what on the bad day. We work out one whole, with its figures, and you put yours in their place. You need
[Backups](30-backups.md), [Restore](31-restore.md) and [Copies far away](32-far-copies.md).

## Two questions

![From the last backup until it breaks is what you lose. From when it breaks until it works again is how long you are without it](img/35-two-questions.svg)

For each machine, before touching any button:

1. **How much work can I lose?** An hour of orders? A day? It decides how often you make backups.
2. **How long can I be without it?** It decides how you will restore, and whether you need something more than backups.

The people who use the machine have to answer, not whoever looks after it. "Nothing" and "never" are answers too, and they are expensive: tell them what each one costs.

## The example

Ana's shop has three machines on one node:

| Machine | What it is | It can lose | It can be off |
|---|---|---|---|
| `shop` | The web and its database | 4 hours of orders | 1 hour |
| `files` | Photos and documents | 1 day | 1 day |
| `test` | Where Ana tries things | All | A week |

### Step 1. How often

How often is the same for all the machines of a node. So the most demanding one decides: **every 4 hours**. It costs less than it seems, because only what changed is saved.

If the shop could only lose five minutes, a backup would not be the way. That is what [copying it to another site all the time](33-another-site.md) is for.

### Step 2. How much they change

You do not have to guess. Turn the backups on, wait for a week, and look at the column **Space added** in **Backups**. Ana saw this:

| | Data | In a day | In a week | In a month |
|---|---|---|---|---|
| `shop` | 40 GiB | 1 GiB | 4 GiB | 10 GiB |
| `files` | 200 GiB | 0.5 GiB | 2 GiB | 8 GiB |
| `test` | 20 GiB | 2 GiB | | |

A week of the shop is less than seven days of it, because a database writes many times in the same places. The month is an estimate until a month has gone by. Correct it then.

### Step 3. Which ones stay

- The **newest 12**: two whole days, one every 4 hours. For "I deleted it this morning".
- **One a day for 7** days, **one a week for 4** weeks, and **one a month for 6** months. For what is noticed late.
- For `test`, a rule of its own: the newest one. In the menu of one of its backups, **How long they stay…**.

It leaves some 24 backups of each machine and not 29, because the same one can be the last of its day and of its week.

### Step 4. How much space

Everything is saved whole once. After that, each older backup only needs what has changed between it and the next one that stays. The numbers are those of step 2, `shop` and `files` together:

| | The sum | GiB |
|---|---|---|
| Everything, once | 40 + 200 + 20 | 260 |
| The newest 12, which are 2 days | 2 × (1 + 0.5) | 3 |
| 5 more days | 5 × (1 + 0.5) | 7.5 |
| 3 more weeks | 3 × (4 + 2) | 18 |
| 5 more months | 5 × (10 + 8) | 90 |
| **Together** | | **379** |

![Everything once takes 260 GiB, and the months 90. The backups every four hours of two days take 3](img/35-where-it-goes.svg)

Look at the drawing. The backups every 4 hours are the cheapest of all. The months are what costs. And those 90 GiB come from the column that is an estimate, so they are the first figure to correct after a month.

Now add what is going to grow. The files grow 8 GiB each month, 96 in a year. And leave a fifth free, so that a bad week does not fill the drive:

```text
(379 + 96) / 0.8 = 594 GiB
```

A drive of 1 TB is enough, with room for another machine. The sum is on the safe side, because Oxhive also compresses, and saves only once what is equal in two machines. In the shop of this guide, some 3 GiB of data with a dozen backups took 1.8.

### Step 5. The second copy

It goes to the office of a friend, in another street, to an Oxhive server, with a key that only adds. There nothing is deleted by itself, so it is another sum:

```text
Each day:       1 + 0.5 + 2 (test)    =    3.5 GiB
In a year:      260 + 365 × 3.5       = 1537.5 GiB
```

Almost half of that is of `test`, which does not matter. That is a fact worth finding on paper. Every backup of the node is copied, so Ana moves `test` to another node, an old computer without a second copy:

```text
In a year:      240 + 365 × 1.5       =  787.5 GiB
```

In **It can take at most**, 1000 GiB. A note in the calendar for each January: delete the old ones there.

And will it fit through the line? It sends 20 Mbit/s, some 2.4 MiB each second:

```text
The first time:  240 × 1024 / 2.4  = 102 400 s = 28 hours
Each day:        1.5 × 1024 / 2.4  =     640 s = 11 minutes
```

The first one takes a weekend, and each day fits many times over.

### Step 6. What nobody can delete

**Protect new ones** for 14 days. If somebody enters on the first day of the holidays, there are backups that they cannot delete from Oxhive. The space does not change much: the rule would delete a part of those of the second week, and now they wait.

For the sum: 12 more days with 6 backups each, that at worst need the 1.5 GiB of their day. They are 18 GiB more, so the sum of step 4 changes:

```text
(379 + 18 + 96) / 0.8 = 616 GiB
```

They fit in the drive of 1 TB.

### Step 7. How long it takes to come back

| What happens | What Ana does | How long |
|---|---|---|
| A document is deleted | **Browse files** | Minutes |
| An update breaks the shop | **Restore over the machine…**, with **Start it now** | Minutes. She loses up to 4 hours of orders |
| The drive of the machines breaks | A new drive, and restore the machines, `shop` first with **Start from the backup…** | The shop, as soon as there is a drive. The rest arrives in hours |
| The node burns down | Another computer, and [bring it from the office](32-far-copies.md#when-the-node-is-lost) | 240 GiB with a line that receives 100 Mbit/s: 6 hours. Or go to the office with a drive |
| The files are encrypted | [After an attack](34-after-an-attack.md) | A day or more. Cleaning takes longer than restoring |

The shop has to be back in 1 hour, and with the node burnt it is not possible with this plan. Ana has three choices: accept it, and write it down; prepare the machine to [go on in the office](33-another-site.md); or have a second node. She accepts it for this year. A plan that says what it does not cover is worth more than one that says nothing.

## What does not come back with a backup

A backup has the machine: its disks, its settings, its firmware and its TPM. It does not have what is of the node:

- Users, roles and tokens of Oxhive.
- [Networks](40-network-ideas.md), addresses and [firewall](43-firewall.md) rules.
- Locations, and how each drive is mounted.
- The rules of the backups, and the alerts.
- The passphrase of the repository, and the recovery keys.
- The values of the secrets of the [containers](18-containers.md).

So write them down. This is the sheet. Print it filled in, one copy at home and another one in the office. It is worth as much as the backups.

```text
PLAN OF BACKUPS OF ______________________   Date: __________

Machines             Can lose     Can be off     Restored first
  ________________   __________   ____________   ____
  ________________   __________   ____________   ____

First copy
  Drive and folder:          ____________________
  Every:  ____ hours   Newest: ___  Days: ___  Weeks: ___  Months: ___
  Protected:                 ____ days
Second copy
  Where, and who opens it:   ____________________
  The key can delete:        yes / no
  Clean the old ones on:     ____________________

Recovery keys (the keys themselves go in an envelope, not here)
  First copy, envelope in:   ____________________
  Second copy, envelope in:  ____________________

The node
  Processor, memory, drives: ____________________
  Oxhive version:            ____________________
  Locations and /etc/fstab:  ____________________
  Networks and addresses:    ____________________
  Users and roles:           ____________________
  Port forwards of the router: __________________

Does not cover:              ____________________
Whom to call:                ____________________

Rehearsals
  Date         What was restored         From where    Took     Was it all right
  __________   _______________________   ___________   ______   ________________
```

## Rehearse

A backup that nobody has restored is a hope. It is what most people discover on the bad day.

- **By itself, each week**: turn on **Test restores**, in **Backups**. Each machine is started from its backup, without network, and it is looked at whether it starts. It does not know whether your data is right.
- **You, every three months**: one machine, with **Start without network…**. Enter, and look at something of yesterday. Write the time it took on the sheet.
- **Once a year, from the second copy**, with the key of the envelope. It is the only way of knowing that what is written on that paper is the key.

## What goes wrong

**The drive is filled before the sum said.** Somebody made backups by hand, and no rule deletes them, or one machine changes much more than it seemed. Sort the list by **Space added**.

**Nobody knew that the backups had been failing for a month.** Alerts were only on the page. Have them [sent to you](70-every-day.md): there is one for a machine without a recent backup.

**The person who knew is on holiday.** Ask somebody else to do the next rehearsal with the sheet, without help. What they ask you is what is missing in it.

**The recovery key was in the safe, and the safe was beside the node.** Look at each envelope and think of a fire.

## Try it

**1.** A machine has 80 GiB of data. It changes 3 GiB a day, 10 a week and 25 a month. With 7 days, 4 weeks and 3 months, and one backup a day, how much space does it need, without growing?

<details><summary>Answer</summary>

Once whole, 80. The other 6 days, 6 × 3 = 18. 3 more weeks, 3 × 10 = 30. 2 more months, 2 × 25 = 50. They are 178 GiB, and with a fifth free, 178 / 0.8 = 222.5 GiB.

</details>

**2.** Somebody asks you for a backup every hour instead of every 4 in the example, keeping the newest 48. How much more space does it take?

<details><summary>Answer</summary>

Almost nothing. The newest 48 are the same 2 days as the newest 12, and at most they change 1.5 GiB in each. What costs is that each hour the changes are read and written, and that a database is asked to stop for an instant 24 times a day instead of 6.

</details>

**3.** Fill in the sheet for one machine of yours, and give it to somebody. Can they restore it in front of you without asking?

<details><summary>Answer</summary>

Almost never the first time. Write down each question that they ask, correct the sheet, and do it again.

</details>

## To know more

- [Protection of data](../PROTECTION.md).
- Next: [The ideas of networks](40-network-ideas.md).
