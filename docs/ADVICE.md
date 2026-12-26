# Advice, forecasts and costs

`oxhive-advice` reads what the platform already knows and answers four questions: is anything going
to run out, what is wasted, what if, and what does each machine cost. The code is in
`crates/oxhive-advice`, and the page is `crates/oxhive-vm/ui/advice.js`.

**It never does anything.** Its token opens nine routes to read and none that changes something. What
it advises is done by a person with the button beside it, which first shows what will be done, step
by step, and goes through the same routes, permissions and audit log as if it had been done by hand.

## What others get wrong, and what we do instead

| Usual | Here |
|---|---|
| Hundreds of recommendations, which nobody reads | Few, ordered by what they matter on this node: memory that nobody lacks is hardly worth stopping a machine. Below a minimum they are not said |
| A health score of 73 | No score. Something runs out or it does not, with the figures |
| "Time remaining: 41 days" | From this day to that one, how fast it grows and over how many weeks. If the history does not support it, it says that it is not known yet, and since when it will be |
| Machines made smaller by their average | By their busiest ten minutes and the most memory they ever took, in the whole history |
| What is dismissed comes back next week | It stays away, with who did it and why, until it gets a quarter worse or a date a quarter closer |
| Costs with prices from a table of the vendor | Only what a person wrote. What is missing is said, and nothing is invented |

## When something runs out

It looks at the drive of the data folder, each storage location, and the memory and processor of the
node at its busiest two hours of each day.

1. How much it grew each week, from the middle of one week to the next. Weekdays and weekends weigh
   the same in every week, so a weekly rhythm is not growth.
2. Only the last weeks that go at the pace of now count. If they are clearly different from as many
   before them (a leak that began, a project that ended), what came before is left out.
3. A jump that happened once is an event and not growth. It is set aside, and the text says so.
4. The next weeks are drawn 400 times from those weeks. The range has 90 % of the draws in it. It
   begins where the highest day of a usual week is, because that one fills it first. If somebody has
   just made room, it begins at what is used today.
5. It is said if 80 % of the draws reach the limit, at most 26 weeks ahead and at most twice as far
   as the history goes back. Once said, it takes less than 60 % to stop saying it, so that it does
   not come and go.

It needs four weeks. The same history always gives the same answer.

### How often it is right

Ten kinds of made-up drives, 60 of each, over two years, asked once a week. These are histories that
nothing was adjusted with (`SEED=1`); the ones it was adjusted with, and a third set, give the same totals within 3 points.

| | Filled | Announced | Times it was said | Wrong | Error | Inside the range |
|---|---|---|---|---|---|---|
| Steady growth | 47 | 100 % | 403 | 0 % | 5 % | 88 % |
| Weekdays and weekends | 42 | 100 % | 362 | 0 % | 5 % | 88 % |
| Grows once a month | 46 | 100 % | 252 | 0 % | **37 %** | 81 % |
| Fills all week, cleaned on Sundays | 26 | 100 % | 250 | 0 % | 12 % | 76 % |
| One large copy | 0 | | 0 | | | |
| A leak that begins | 36 | 100 % | 325 | 0 % | 4 % | 88 % |
| Growth that stops | 9 | 100 % | 135 | **46 %** | 4 % | 88 % |
| Nothing grows | 0 | | 0 | | | |
| Weeks without data | 33 | 100 % | 234 | 0 % | 5 % | 85 % |
| Random walk | 10 | 90 % | 86 | **52 %** | 59 % | 82 % |
| **All** | 249 | **100 %** | 2047 | **5 %** | 6 % | **85 %** |
| Straight line of 14 days | 249 | 100 % | 2514 | 31 % | 14 % | |
| Straight line of 30 days | 249 | 94 % | 2088 | 19 % | 6 % | |
| Straight line of 90 days | 249 | 96 % | 1889 | 12 % | 5 % | |

- *Filled*: how many of the 60 did fill while they were followed.
- *Announced*: of the drives that did fill, those of which it was said at least two weeks before.
- *Wrong*: of the times that it said "within eight weeks", those in which it took more than double,
  or never happened.
- *Error*: how far the date was, of the time that was left. Half of them were closer.

The straight line is what most dashboards draw. Its dates are as good as ours when it is right. What
is won is being wrong half as often or less, not missing any, and a range that can be believed.

Where it does badly:

- **Growth that stops** cannot be foreseen: it goes on saying it until enough weeks show that it stopped.
- **A random walk** has no pace. When a few weeks look like one, it is wrong more than half of the times.
- **What grows once a month** has a date that is off by a third, because within a month it does not move.

## Machines too large or too small

The year keeps the average and the highest of every two hours. The average hides a peak, and the
highest is a look of two seconds, which any start takes to 100 %. Between both there is a limit: with
that average, and never resting more than usual, its busiest ten minutes *cannot have been above*
this. That is what counts, for each two hours of the year, and it errs on the side of too much. The
last month is kept in more detail, so when an old record looks like the same hours of the last month, the
month is believed.

What is advised leaves the processor at 70 % at its worst ten minutes and a quarter more memory than
it ever took. If it grows, what it would grow in another year is added. Less than half of the cores
or 40 % of the memory is not worth stopping it for. **It takes 95 days with the machine on**, so
that the end of a quarter is in them.

Machines of 8 cores and 32 GiB, asked with 100 days, half a year and a year of history (`SEED=1`):

| | Advised | Cores freed, on average | Too small afterwards | By the average of 30 days |
|---|---|---|---|---|
| Web of an office | 60 of 60 | 3.7 | 0 | 42 |
| Backup every night | 39 of 60 | 0, only memory | 0 | 60 |
| Monthly closing | 41 of 60 | 0, only memory | 0 | 60 |
| Quarterly closing | 44 of 60 | 0, only memory | 0 | 60 |
| Yearly closing | 56 of 60 | 1.0 | **20** | 60 |
| Grows slowly | 42 of 60 | 0, only memory | 0 | 60 |
| Always busy | 0 of 60 | | 0 | 0 |

*Too small* is that at any time of the following year it asked for more than what was left to it.
The last column is what sizing by the average of 30 days does, with the same 70 %.

It is careful, and that has a price: a machine that works ten minutes a day keeps the cores of those
ten minutes. At first 35 days of history were enough, and 9 of the 43 machines with a quarterly closing were left
too small; that is why it waits for a whole quarter.

The **yearly closing** is the limit of all this: with less than a year of history nobody can know
it. The advice says so beside the button, and it can be undone with the same dialog.

The server does the change, so the page can be closed: the new size is kept for the next start of the
machine, and then it is asked to restart. If its system does not shut down within two minutes, it stays
on with its old size, the new one goes on waiting, and the page says so until it is applied or forgotten.

A machine is short of processor if it was above 90 % for half an hour or more, 5 % of the time and on
five days or more of the last 28. If it never rests, it says that something may be stuck, and does not
offer more cores. **Whether a machine is short of memory is not known**: from outside only what QEMU
takes can be seen, which never goes down. For the same reason, what a machine "ever took" may be
memory that its system only used to keep files at hand.

## Forgotten, and leftovers

| | When | What the button does |
|---|---|---|
| Off | 60 days, and it does not start with the node | A backup if you want it, on by default when there is none that was verified; only if it goes well, deletes the machine |
| On but unused | 60 days sending less than 100 bytes a second, with the processor resting. If nobody can count its traffic, nothing is said | Shuts it down |
| Snapshots | 30 days | Deletes those that you leave ticked |
| Volumes and ISO images that no machine has | 30 days | The same. It warns that a volume may be the only copy |

How much a snapshot holds is not measured: it says how much the disks grew since then, as "up to".

## What if

A node fails, some machines more, a node changed for another, or a machine taken elsewhere. It is
answered by `oxhive-placement`, with the rules of high availability: what counts is the memory that
each machine has assigned, and four virtual cores go on each real one. Of the memory of each node only what is for its machines
counts, as in *Guarantees* of RESOURCES.md: not what it keeps for itself, nor the least that the cache of ZFS keeps. A new node is counted without ZFS. It says where each one would go,
which ones do not fit and what they lack, and what the answer does not count: that the disks of a
node that fails are lost with it, or that a node does not answer now.

## What each machine costs

With the price of the node and its years, that of the kWh and that of a TiB, all optional:

- The hardware, and the energy that the node uses at rest, are shared by the memory of each machine
  while it is on, because memory is what limits how many fit.
- The rest of the energy, by the processor that each one used in the last 30 days.
- The space, by what its disks take.
- What no machine uses is shown apart. The sum is always the cost of the node.

If the node measures its power (`power_meter` of Linux, once a minute), that is used. Otherwise it
is an estimate between the power at rest and with all its cores busy, if you give them, and it is marked so.

What a machine used of the processor before its cores were changed is not compared with the new ones:
until it is measured again, that part of its energy is said to be missing.

## Reports

Two spreadsheets (CSV: the machines with their use and cost, and the advice), a page made to be
printed, and a weekly summary, **off by default**: on Mondays from 7:00 UTC, through the channels of the
[alerts](../crates/oxhive-watch/README.md). It has what needs somebody and the three best savings.

## What it costs to run

With 1000 machines and a year of history of each, on a desktop computer, with 3 threads at most:

| | |
|---|---|
| Reading all the histories, once a day | 50 s, of them 11 s of processor |
| Each round of ten minutes | 0.13 s, 0.09 s of processor |
| Memory | 49 MiB |
| What the page asks for | 124 KiB, 4 ms |
| "What if" with 200 machines more | 65 ms |

On a slower server with other work, reading took four times as long. What `oxhive-vm` spends in giving those histories is not in the table: here they came from a stand-in.

It goes round every ten minutes, and also when somebody opens Capacity or asks What if: then it looks again at the
nodes and the machines, and at the drives and the backups if anything changed or a minute has gone by. It does not
take more than 10 s. If it cannot, it answers with what it had and says that it is old. The history of each machine is read once a day, one at a time, and
it rests three times as long as each one took. After a restart, the first answers come at once and
the histories bit by bit; the page says how many are left.

## If it fails

- It is a process of its own. If it dies, the page says that it is not there and nothing else notices.
- If `oxhive-vm` does not answer, what was known stays, with its date and what went wrong.
- A damaged `state.json` is set aside and it starts again: what was put away may come back.
- A history of a clock that went ahead is ignored until that day comes.
- A machine that came from another node left its history there. It says when it will be known again.

## What is missing

- The storage locations have history only from the day this module first ran.
- A machine that takes longer than two minutes to shut down for its new size, and then does it, stays
  off until somebody starts it. The new size is used then.
- If `oxhive-vm` itself dies while a machine restarts, the machine stays off, with its new size waiting.
- Each node advises about itself. Only "what if" looks at several.
- The histories of these tables are made up. No real year of a real node was available.
