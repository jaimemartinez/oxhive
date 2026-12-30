# Moving a machine between nodes

A machine can be moved to another node while it runs, or stopped, with or without shared storage. The
code is in `crates/oxhive-vm/src/manager/migrate.rs` and the channel in `src/nodes.rs`.

## The rule

At every instant **at most one side may run the machine, and one complete copy exists**. Until the
hand-over, any failure leaves the machine at the source as it was. After it, the source does not
run the machine again unless the target says that it never started it. If the outcome is
unknown, neither side starts it by itself: a person decides.

## Steps

1. **Check.** Each side lists every reason why it cannot be done. Nothing is changed.
2. **Prepare.** The target creates the disks and, for a running machine, a QEMU that waits for its
   memory with the same machine type and processor. It is started with `-S`: it never runs by itself.
   The source keeps in touch from here on, however long it takes to open its side.
3. **Disks.** The QEMU of the source mirrors them over NBD while the guest goes on writing.
4. **Memory.** QEMU copies it while the guest changes it. If the guest is faster than the network,
   QEMU slows it down (`auto-converge`).
5. **Arm.** With the guest still running, the target records `armed`, next to a *seal*. The mirrors go on as
   they were, without `write-blocking`: see *The copy mode that is not used*.
6. **Wait for a good moment.** The disks of both sides are flushed again and again until little is left
   and the guest is not writing. With the first of those flushes the source records `promised`, next to a
   seal of its own. See *The pause*.
7. **Stop.** The guest stops. The target closes the disks, already flushed, and the last of the memory arrives.
8. **Hand over.** The target confirms that it has everything. Only then the source breaks its seal and tells
   it to start. The target breaks its own, starts the machine, and answers. The disks get both seals
   meanwhile, and nobody waits for them.
9. **Finish.** With the machine running, the target writes its configuration and records that it started.
   Then the source ends its QEMU and deletes its copy.

A stopped machine goes through the same steps with an auxiliary QEMU on each side and without 4, 5 and 6.
Nobody waits for it, or for a paused one, so there each side writes its record when it changes state: the
target `received`, the source `handed-over`, the target `owned`.

## Without copying the disks

When all its disks are in a [location](STORAGE.md) that both nodes see, or that is
[kept on several nodes](REPLICATED.md#moving-a-running-machine), they stay where they are, whether a person
or high availability moves the machine. The page says before starting whether they stay or are copied and, if they have
to be, why; whoever moves it can still ask for a copy. What the page said is what is done: if the disks cannot stay any more, nothing
moves. No disk is copied or flushed at the target, and:

- The target finds the disks by the identity of the location, whatever each node calls it, and checks
  that it could write in them. A copy of the folder has the same identity, so the source also makes a file with a random name in
  each location, and the target has to see it. A source of an earlier version does not make it, and then the identity is enough,
  as it always is for a location kept on several nodes.
- Both QEMU have the disks open and only one uses them. The one that waits does not touch them until it is
  told to run (`late-block-activate`), after the hand-over. The source writes everything and lets go of them
  before it sends the end of the memory, so whoever has all of the memory also has complete disks.
- If the target does not start it, the source takes the disks back and goes on.
- The locks of QEMU are the second barrier, as in [high availability](HA.md#two-nodes-with-the-same-disk). Two nodes with
  the same host name do not have it on NFS 4, and the first one stops writing as soon as the second one mounts the drive: see
  [the storage page](STORAGE.md). The source asks the other node who it is for the server, and if it is the same one the disks
  do not stay. If one of the two does not know, as when the
  target has an earlier version, the page says so and the move is possible. Only the source asks: one of an earlier version
  moves the machine without comparing anything, whatever version the target has.
- There is only one copy, so **neither side deletes the disks**, however it ends.
- The disks do not tell whose the machine is. Only the records and the seals do, as below, with these differences:
  - **The memory that the source still has is worth nothing once the machine may have run at the target**, because the
    disks went on without it: a guest that woke up with it would destroy them. If the machine comes back after that, because
    the target says so (`stale`) or a person does, its QEMU is ended and the machine stays off, to be started from its disks.
  - If both nodes lose their power and neither knows, no person is needed: it runs nowhere, and what it did is in the
    disks. It stays at the source, off.
  - If the machine goes off at the target, or the target restarts, before the source confirms that it knows, the target neither
    starts it again nor lets anybody delete it until then, because a person may have kept it at the source meanwhile. If it was so, the target lets go of it by itself, unless it runs. Without an
    answer, a person decides.
- If it is off, only its configuration moves, with the same records and seals, and nobody opens the disks until it is started. A paused
  one has to be resumed or shut down first, or its disks are copied.
- With high availability the machine has no deadline nor protection while it moves, and the epoch of its last start is closed.
  So nobody else can start it, and these records are all there is. A node to which it is on its way does not say that it
  is off. The target cannot give back a machine that is already protected there.

Its snapshots go too, because they are in the disks.

Without high availability there is no lease, and none is needed for the move: the records say whose the machine is.
What they cannot do is bring it back by itself. If the source dies after handing the machine over, there are two cases:

- The target was told: the machine runs there and goes on. It cannot be deleted there, nor started again if it is switched off, until
  the source returns and lets go of it, or a person decides. The disks are not touched when the source returns.
- The target was not told, which lasts a few milliseconds: the machine runs nowhere. The page of the target shows it as arrived and
  not settled. It starts when the source returns, or when a person who knows that the source is off says so.

## States

Each side has one record per move, in `moves/<id>.json`. It is replaced atomically and flushed to
disk **before** acting on it.

| Side | State | Who may run it | What a restarted server does |
|---|---|---|---|
| Source | `copying` | Source | Undoes the copy and resumes the guest if we had stopped it |
| Source | `promised`, seal whole | Source | Undoes the copy, as in `copying` |
| Source | `promised`, seal broken | Target | It is `handed-over` |
| Source | `promised`, not known | Source, unless the target says that it was told | Asks for it **back**, and waits as long as it takes |
| Source | **`handed-over`** | Target | Asks the target, and waits as long as it takes |
| Source | `kept` | Source | Tells the target to forget its copy |
| Source | `moved` | Target | Ends its QEMU and deletes its copy |
| Source | `gone` | Target | Tells the target that it can forget the record |
| Target | `arriving` | Source | Deletes what arrived |
| Target | `armed`, seal whole | Source | Waits for the source. If the QEMU with the memory died: `refused` |
| Target | `armed`, seal broken | Target | It is `owned` |
| Target | `armed`, not known | Whoever the source says | Waits for the source |
| Target | `received` | Source | Waits for the source. If the QEMU with the memory died: `refused` |
| Target | `owned` | Target | Starts it if its QEMU is still there |
| Target | `started` | Target | Nothing |
| Target | `refused` | Source | Nothing: it is there to answer the source |

```
source   copying ──► promised ──► moved ──► gone ──► (no record)
            │            │ target: "refused"
            └──► kept ◄──┘ ──► (no record)

target   arriving ──► armed ──► owned ───► started ──► (no record)
            │           └─────────┴──► refused ──► (no record)
            └──► (no record)
```

(Of a stopped machine: `copying ──► handed-over ──► moved` and `arriving ──► received ──► owned ──► started`.)

**The point of no return is the seal of the source**: 512 bytes that are already on its disk, written over just
before it tells the target. The target does the same just before it starts the machine. Neither waits until
the disk has it, because a disk can take 0.2 s and the machine is stopped. This is why that is safe:

- If a server dies, or is killed, nothing is lost: its system still has what was written, and will put it on disk.
- If a whole node goes down in that moment, its seal may look whole although it was broken. So each side records which
  boot of its node it is, and **a whole seal from another boot means "I do not know"**, never "no". The other side
  does know: a source that broke its seal says that the machine is the target's, and a target that never started it
  refuses it.
- If both nodes lose their power in that moment, before either disk has the seal, neither knows. Nobody
  starts it: a person decides. That moment goes from the last flush before the pause until one disk has the seal.

A target that goes down between being told and starting the machine cannot tell either, so it has the machine, switched off, as if it had
gone down a moment later. It can be given back, and then the source goes on with its memory; what it did at the
target, if it did run, is lost.

These rules are functions without anything else in `migrate/pact.rs`. A test goes through every order of messages (lost,
repeated and late), dead servers, dead QEMUs, power cuts and restarts, and checks in each state that the machine
never runs twice, that the source never goes on after it ran at the target, or while a QEMU that was told to run is still there, that no copy is deleted while it is the only one, and that
there is always a way to the end, except in the case for a person. Another one puts four faults in the way back from the target (recording it too soon, answering too soon,
taking silence for an error, and believing it after a restart) and checks that each of them is noticed.

`handed-over` can be repeated until it gets one of these answers:

- `started`: it runs there (or it was stopped, and is safely there) and its configuration is on
  disk. Only now does the source delete its disks.
- `refused`: it never ran there and never will, also if its QEMU could not open a disk. The machine goes on at the source, with the memory
  it had if its QEMU is still alive.
- `off`: it belongs to the target, but its QEMU ended before anybody could confirm that it ran.
  A person decides. Starting it at the target also settles it.
- No answer, or a target that knows nothing about the move: a person decides.

A QEMU that could not open a disk again when it was told to go on accepts the next `cont`, and its guest would run
without that disk. So nothing is told to go on again without looking first at whether every disk has something behind it.

**If the target loses one as the machine arrives, the machine goes on at the source, with its memory.** It is the only thing that is given back
after the point of no return, and only because the target knows for certain that nothing ran: its QEMU itself answered the first
`cont` with an error. In this order:

1. The target ends that QEMU, by force, and waits until its process is gone.
2. It records `refused`, flushed, the file and its folder.
3. Only then does it answer `refused`, which sources of earlier versions understand too.
4. The source looks at whether each disk can be read, and goes on where it was. The task fails and says which disk it was.

Not having an answer is not an error: if QEMU does not answer, or if the server of the target restarts or loses its power before 2, the machine
counts as if it had run. Then it stays at the target, off, with what is on its disks and without what was only in its memory, and
the page says why. The source asks once after `started` whether that happened, and then its task ends as a failure that says it.

If the source cannot read a disk either, its QEMU would lose it too, and with it the only memory that is left. So **the machine waits at the source, stopped and with
its memory**, and its page says which disk it is and why. What to do is to repair that drive: it is looked at every 5 seconds, and
the machine goes on by itself, or at once with *Go on here*. It can wait for as long as that node is on, although nobody inside answers meanwhile.
Nothing closes it by itself. If a person stops it by force, what was only in its memory is lost.

`crates/oxhive-vm/tests/real/lost_disk.py` looks at what this rests on, with three disks and the second one damaged: the target changes no byte of any of them,
and the source keeps its disks also if it asks while the QEMU of the target is still there. Tried with QEMU 8.2.2, 11.1.4 and the 10.0.13 of Debian 13.

## The pause

What a guest notices is the time between its last instruction at the source and the next at the target.
A slow disk needs 0.2 s or more to record anything in a new file, and all that is done outside. Inside there is only:

- What the guest was writing at that moment, flushed at both sides. That is why the moment is chosen: the
  source measures how long the flushes take, how much the guest writes and how fast the network goes at
  that moment, and stops it when it expects less than the longest pause that was asked for (300 ms by
  default, and the page says so before moving). It never stops it if it expects
  more, but what it expects is an estimate and not a promise.
- The state of the devices and the memory that changed since QEMU last looked.
- With shared disks, what QEMU asks the drive when the target tells it to go on: 16 requests for each disk, one after another (locks, and the
  header and tables of the disk), so in a network drive the pause grows with the number of disks and with what the drive takes to answer.
  Before moving, the target times a few requests with a new file of its own there, and touches no lock of a disk. The page gives the result as **an
  estimate**: it is what the drive takes at that moment. A drive that stalls now and then does not show it in one look: in the lab, over an NFS drive through a tunnel, 281 ms
  were expected once and it took 1355. So each node writes down how long the disks really took to open in its last ten moves to each node and storage
  location (30 days at most, `reopened.json`), and the **longest** of them counts, if it is longer than what is measured now. It counts in what is expected. If it does not fit in the longest pause
  that was asked for, the move does not begin; if nobody asked for one, as in the moves of high availability, it is added to the usual 300 ms.

If the guest changes its memory or its disks faster than they are copied, that moment does not come. Then the
machine goes slower until it does, and its page says how much, or, if whoever moves it chose never to slow it down,
nothing is touched. In both cases the migration is given up after 3 minutes without getting closer, and the machine stays.

That is of the memory. The disks are copied before, and there is another case: QEMU says that a disk is copied when it finds a moment with
nothing left to copy, and **a disk that is written without rest may never have one** when the other node is some milliseconds away, because
there is always something on its way. The machine is never slowed down for this. When less than 4 MiB have been left for 2 seconds, the move
goes on with the memory, and the copy of the disks comes to its end with the machine stopped, before the end of its memory is sent. That is
part of the pause, and it is only done if all of it is expected to fit in the longest one: how long it takes is reckoned from what the other
node takes to answer that what it has is on disk, measured every second. If it does not fit, the machine goes on running, its page says for
how long it would be stopped, and **Move now…** accepts it. If the disks do not come to their end in that time, the machine goes on at once
where it was, and the move is given up and says so.

Measured in Debian 13 with a machine that writes one sector after another without rest, three times each, on two computers, inside a virtual
machine. The delay is of each way:

| Delay | Quick (Intel), usual longest pause, 300 ms | The same with 1.5 s | Slow (AMD), 300 ms | The same with 1.5 s |
|---|---|---|---|---|
| 0 and 1 ms | stopped for 54 to 83 ms | 47 to 77 ms | not moved: it says 999 to 1272 ms | 178 to 235 ms |
| 5 ms | 147 to 153 ms | 172 to 175 ms | not moved: 1289 to 1407 ms | 292 to 370 ms |
| 10 ms | not moved: it says 400 to 409 ms | 264 to 269 ms | not moved: 1316 to 1442 ms | 367 to 448 ms |
| 20 ms | not moved: 624 to 627 ms | 465 to 468 ms | not moved: 1547 to 1772 ms | not moved: 1572 to 1763 ms |
| 40 ms | not moved: 1066 to 1067 ms | 927 to 950 ms | not moved: 1984 to 2190 ms | not moved: 1991 to 2154 ms |

What it says is always more than what it takes, because the pause must not be longer than what was allowed. On the slow one it is several
times more.

A move to another site is not like this: it [shuts the machine down](PROTECTION.md) and sends its last changes then.

The page says it before the move too, if it would be more than the usual pause: the delay and what the drive of the other node takes to have
something on disk are measured when somebody opens **Migrate**, and a button allows that longer pause. It is `restless_ms` in the answer of
`POST /vms/{id}/migrate/check`. How much the machine will write is not known then, so it is said as what it would be if it wrote without rest.

Without a delay it is most of all the drive and the processor of both nodes that count.

While it waits, its page says for how long it would be stopped now, and **Move now…** accepts a longer pause, up to 10 seconds. The move goes on
with what was already copied, and the 3 minutes begin again. What it would take goes up and down with what the machine does, so the page tells the least of the last 2 seconds, and
proposes a third more. It is `would_ms` in the `migration` of the machine, beside `pause_ms`, and `POST /vms/{id}/migrate/pause` accepts it. A pause can only be made longer.

Since 8.2, QEMU is told how fast the last part will go, and it stops the machine by itself only if what it finds at the last look
fits (`avail-switchover-bandwidth`).
When the machine stays, for whatever reason, QEMU gets back the values that it has without any move.

An older QEMU cannot be told that, and moves have not been tried with it: the machine may be stopped for longer than was allowed. So the
package asks for 8.2 or newer (Ubuntu 24.04 has 8.2.2, and Debian 13 has 10.0), and if another one is used all the same, the page says it before the move.

Nothing is recorded inside: the seals reach the disk afterwards. What each side writes before (`armed` and then `promised`) is
done while the machine runs. If not, QEMU, which stops by itself a machine that changes nothing as soon as it has sent it all, would have
it stopped while a slow drive records them. Holding its memory back is not enough: with any limit, QEMU goes through 142 MiB of **empty** memory
each second (measured with 8.2.2 and 11.1.4). So:

- The target is armed before any memory is sent. Nobody has to decide anything for that: it is the promise of the source that counts.
- The source times one more record on its own drive. It promises with 1 s of memory still to be sent or, if that is more, with twice as much empty memory
  as goes by in that time, and 0.5 s more, or with what an empty end would be between three looks at it at full speed (16 GB/s).
- It promises with 1 GiB left at the latest if the disks are shared, or if it is not known yet how fast the memory goes; and before sending any if the machine has 1 GiB or less.

What is recorded is one write in each node, and not something that goes on. If the move fails or is cancelled, the source records that it keeps the machine,
the target deletes what arrived, and then both delete their record and their seal: until the next move there is nothing.

That widens a little the time in which, if **both** nodes lost their power and the disks are copied, a person has to decide: from the promise until
the machine is handed over. With 1 Gbit/s that is about 3 s with a quick drive (2.8, 2.8 and 3.1 s in three moves of 1.5 GiB, 1.4 of them full, sent at 118 MiB/s on one computer: GitHub, KVM, QEMU 8.2.2, AMD EPYC), and 9 s with 1 GiB left (calculated). It cannot be left for the end with something lighter
before it: whatever a node has to find after a power cut is one more write to the same drive. With shared disks nobody has to decide.

An idle machine of 4 GiB, with drives that take 1.5 s more for each record, in ms stopped. One move each, with both nodes on the same computer and KVM (GitHub, Ubuntu 24.04, QEMU 8.2.2, AMD EPYC):

| | Disks copied | Disks shared |
|---|---|---|
| Recorded in the last second, as it was before | 2282 and 3064 | 3044 and 3054 |
| As it is now | 42 and 49 | 37 and 48 |
| The same with quick drives | 42 and 52 | 33 and 42 |

If the drive of the source is much slower with the promise than it was just before, the rest of that time is still part of the pause. The log of the source says it
in each move: `was promised with 210 MiB of memory left: recording it was expected to take 12 ms and took 15`.

QEMU also stops by itself a machine that has nothing left to send, whatever was measured. One that changes little gets there between two looks at it: once
nobody had flushed its disks nor knew how long it would be stopped, and it was 4 s with 300 ms asked for, with a network drive under load. No limit of QEMU prevents it: a page that
the machine changes is sent before it changes another, and memory that is empty goes at any limit. So what its disks take is measured **before** the end of its memory is let go, and again every second. If with that the machine
would be stopped for longer than what was allowed, the end of the memory is held back, with the machine running, until the disks are quicker; and if they are not, in the same 3 minutes, the machine
stays. Held back it still advances, up to 142 MiB of empty memory each second and 0.3 MiB of the rest, so a machine with little in its memory can get to the end while its replicated disks are still too slow. QEMU stops it then, which is seen
in some hundredths of a second, also while the other node has not answered: the move is undone, the machine goes on where it was, and the task says for how long it was stopped. Besides, near the end the memory of a machine that changes little is sent more and more slowly, so that the source is nearly always who decides. Only the sending is slowed, and QEMU is
told not to take it for a machine that changes too much, which it would slow down. The log says how much longer the move took for it. If QEMU gets ahead all the same, the log says it, and what was expected is what its disks took just before. Of a machine with nearly all its memory
empty it can still get ahead before its disks were measured, and then [it is stopped for longer than what was allowed](LIMITS.md). Each move says at the end how long the machine was stopped and how long was expected.

What is expected is on the side of more. 150 ms are always counted for stopping it here and starting it there, which took 25 to 80 between two
nodes on one computer. And with a limit of speed the memory is counted at that speed, although the last of it is sent without the limit, because
nobody knows how fast the network is without it: with 50 MiB/s, 1013 ms were expected once and it took 86. The log says each part.

The longest pause is a limit on what is expected, and not on what happens. What happens has two parts:

- **Until the target says that it has everything**, 15 seconds. If a disk or the network hangs, the move is undone and the machine goes on
  at the source, with its memory.
- **From when the source hands it over, there is no limit.** The machine is of the target, and its guest stays stopped until the target can
  open its disks: if that drive hangs just then, for as long as it does. The source cannot take it back, because it cannot know whether it has
  begun to run there. After 30 seconds the task says that it is not known whether it runs, and both nodes go on trying.

Both servers write how long each step took. The time in the result goes from the order to stop until the source
knows that the machine runs. **The clock of the guest does not show the pause**, because it stops too: it
has to be measured from outside, for example with packets that the guest sends all the time. With a guest agent,
the clock is put right after arriving if it is more than one second behind.

### How long it is

The goal is a median under 100 ms and never over 200 ms, seen from outside. **It is met with a fast network and shared storage; not with
one of 1 Gbit/s**, nor yet measured again when the disks are copied. All the moves of this table arrived:

| Network | Guest | Moves | Load | Whole move, s | From outside, ms: median / worst | Before, ms: median / worst |
|---|---|---|---|---|---|---|
| no limit | idle | 8 | 0.9–1.6 | 3.5 | **77 / 106** | 81 / 100 |
| no limit | writing | 8 | 0.7–1.5 | 4.5 | **99 / 120** | 148 / 197 |
| 112 MiB/s | idle | 6 | 2.9–4.2 | 12 | 142 / 191 | 125 / 151 |
| 112 MiB/s | writing | 6 | 3.3–3.7 | 18 | 186 / 245 | 344 / 429 |

- "Before" is the version that did not keep to the longest pause that was asked for: with 112 MiB/s and a guest that writes, more than half
  of its moves went over 300 ms, and now none. In the first two rows both versions took turns, with loads alike. In the last two they did not,
  and before the load was between 1.8 and 9.7.
- An idle machine gains nothing, and with 112 MiB/s it may even stop for a little longer than before.
- A real Linux with UEFI, 2 processors and 1 GiB of memory, 500 MiB of it filled with noise, moved by high availability without copying its
  disks. The one that writes changes up to 50 MiB of memory per second and writes files to its disk all the time.
- QEMU 8.2.2 with KVM, and the three nodes in one virtual machine, so there is no delay of a real network. 112 MiB/s, about what 1 Gbit/s
  gives, was a limit in front of each node. **The shared folder was in memory**: a slow drive takes longer to flush, and that is part of the pause.
- From outside is the longest silence of the packets that the guest sends every 5 ms.

With a busy computer it takes longer: the same moves without a limit, with a load of 4 to 10, had their worst at 272 ms and
took about 2 s more.

### When the disks are copied

These are of an earlier version, so they say what it helped to do and not what it takes now. A machine of 1 GiB with UEFI
and a disk of 4 GiB, half of the moves idle and half writing. The nodes were virtual machines on a computer
busy with other things, and its load, which changes the result, was not the same in each row:

| | Moves | Load | Median, ms | Worst, ms | From outside: median / worst |
|---|---|---|---|---|---|
| QEMU 8.2.2, recording in the pause, two files of firmware | 6 | 10–42 | 845 | 1762 | 880 / 1558 |
| QEMU 8.2.2, without either | 8 | 13–35 | 298 | 622 | 332 / 591 |
| QEMU 11.1.4, without either | 8 | 7–22 | 189 | 424 | 240 / 449 |

The guest can also stop for a moment while it is copied: up to 0.4 s in the last row, and once 1.2 s in the second one.

### The firmware in one file

QEMU has to look once more for changed memory with the guest stopped. It does it 64 pages at a time, but not in a block of
memory with an odd size: there it goes page by page, and with KVM, before QEMU 9.2 (8.2.8 in its branch), it walks through all the
possible memory slots for each one. The two files of the UEFI firmware, code and variables, are such blocks,
and they are exactly 4 MiB together. So on Linux **a machine starts with both in one file**, its `efi-vars.fd`: its variables, and
behind them the firmware of the node, put there again at each start. How long QEMU stopped a machine of 1 GiB in a move to
nowhere, 8 times each, median and range in ms, on a busy host:

| | Two files | One file | Without UEFI |
|---|---|---|---|
| QEMU 8.2.2 | 734 (474–858) | **87 (46–167)** | 17 (9–40) |
| QEMU 11.1.4 | 33 (11–59) | 20 (12–103) | |

- A machine that was already running gets it the next time it is started, not when it restarts from inside.
- Without Secure Boot, a guest can now write over its firmware as it could over its variables, until it is started again. With
  Secure Boot neither can be written from outside the firmware, as before.
- A machine with a [network card that is not VirtIO](NETWORKS.md#the-card-that-a-machine-sees) is refused by a node with an older version, which would give it another one.
- A node with an older version of Oxhive refuses these machines, because the firmware does not look like its own.

## A machine that never stops writing

The copy of a disk goes on in the background, so a guest that writes as fast as the copy never lets both be
equal. After 5 s without getting there its disks get a limit: half of what it was writing, and half again
every 5 s, never below 4 MiB/s. Reads have no limit, and the progress says why the machine is slow. It is the
same when a disk changes location (`manager/brake.rs`).

When both files of a disk that changes location are equal, QEMU holds what the guest writes until Oxhive has saved where the disk is. That needs the turn
of the machine, so before it whoever is changing the machine ends, with the guest still writing, and whoever comes later waits until the
disk is in its new place, or up to 30 s if the machine writes so much that it takes longer: then it is told to try again. Switching the machine off, pausing it and restarting it do not wait.

The limit always comes off: when the copy ends or is given up, and when a server finds a running machine. If the
server dies and nobody starts it again, a small process that it left waiting (`oxhive-vm release-disks`) takes
it off as soon as the server is gone. Without that process there is no limit.

## The copy mode that is not used

QEMU has a copy mode for this, `write-blocking`, in which each write of the guest waits for both disks. It is
not used, because **a copy in that mode that is cancelled by force can corrupt the memory of QEMU, and the machine
ends**. The newest stable version still does it. `crates/oxhive-vm/tests/tools/interrupt-mirror.py` shows
it: a guest that never stops writing, two disks, and copies interrupted in several ways, 3 minutes each.
Crashes / copies:

| How the copy is interrupted | 8.2.2, `write-blocking` | 11.1.4, `write-blocking` | 8.2.2, background | 11.1.4, background |
|---|---|---|---|---|
| By force | **33 / 148** | **28 / 238** | 0 / 207 | 0 / 209 |
| The target dies, and then by force | 0 / 212 | **2 / 236** | | |
| The guest is stopped, and then by force | 0 / 197 | 0 / 239 | | |
| It ends by itself, both disks equal | 0 / 209 | 0 / 212 | 0 / 256 | 0 / 241 |

(8.2.2 is the package of Ubuntu 24.04, 1:8.2.2+ds-0ubuntu1.20. 11.1.4 was built from the source at
download.qemu.org, with the signature of its release manager checked. Other versions, and the empty cells, were not
tried.)

## A fault of QEMU 8.2.0 to 8.2.2

In those versions, a machine with several disks that is moved while it runs can **hang for ever, with its guest**. A mirror
that waits for something that the guest wrote again keeps the disks of QEMU locked, and if another mirror begins or ends at that
moment, each waits for the other. The version of Ubuntu 24.04 (1:8.2.2+ds-0ubuntu1.20) has it. It is what 8.2.3 corrects with
["mirror: Don't call job_pause_point() under graph lock"](https://gitlab.com/qemu-project/qemu/-/commit/ae5a40e8581185654a667fbbf7e4adbc2a2a3e45).
`crates/oxhive-vm/tests/tools/hang-mirror.py` shows it with QEMU alone: a guest that writes and two mirrors, one of them
to a slow disk. Times that it hung:

| | 8.2.2 | 11.1.4 |
|---|---|---|
| Start one after the other | **9 of 20** | 0 of 20 |
| Create them paused, and then let all go | 0 of 20 | 0 of 20 |
| Cancel both while they copy | **7 of 20** | 0 of 20 |
| Stop the guest, and then cancel both | 0 of 20 | 0 of 20 |
| Both connections close at once while they copy (the server of the source dies), as we set it | 0 of 20 | |
| The same, with errors that end the copy | 0 of 20 | |

(KVM, load 1.3 to 3.7 on 6 processors. 11.1.4 was built from source. The empty cells were not tried.)

So the mirrors are created paused with any version. Only with those three, and more than one disk, a move that is undone while the
copy goes on also stops the guest for a moment: from 68 to 99 ms in the tests, with 40 ms of delay in the network, and the result says how long. While it copies, QEMU is
not told that the other node went away, and an error pauses the copy instead of ending it, so that none ends before that. A
package that corrected the fault without changing its number only pays that moment.

If QEMU stops answering all the same, the result says for how long, and the page of the machine goes on saying it. From outside nobody
can know whether it hangs for ever or waits for a network or a drive, and one has come back by itself after more than a minute. So it is
asked again every few seconds, and when it answers the move is undone, the machine goes on and the notice goes away. The disks here are
whole. Stopping the machine by force is still possible, and loses what was only in its memory, as a power cut does. Moving one disk to another location uses one mirror, and nothing else touches the disks meanwhile. Backups do
not use mirrors.

## A fault of QEMU 8.0 to 10.2 that loses writes

When the copy of a disk begins with the machine running, a write that is on its way at that moment can be left out of the copy, and no
error says so ([the correction](https://patchew.org/QEMU/20260219202446.312493-1-kwolf@redhat.com) of QEMU,
[LP #2156307](https://bugs.launchpad.net/ubuntu/+source/qemu/+bug/2156307)). It is corrected from:

| | Version |
|---|---|
| QEMU as it is published | 10.0.9, 10.1.5, 10.2.2 and 11.0 |
| Ubuntu 24.04 | 1:8.2.2+ds-0ubuntu1.19 |
| Ubuntu 26.04 | 1:10.2.1+ds-1ubuntu3.3 |
| Debian 13 | 1:10.0.10+ds-0+deb13u1 (the one of its security archive, 1:10.0.2+ds-2+deb13u1, is older) |

The package of Ubuntu 25.10 did not have it in 1:10.1.0+ds-5ubuntu2.7, the last one when this was written.

We have seen it, with the packages of Ubuntu 24.04, a machine that writes without pause to a disk of 8 GiB, and what Oxhive asks QEMU for. After
each copy the machine is stopped and each write that was confirmed to it is looked for ([the trial](../packaging/trial/loses.py)):

| Copies that lost something | 1:8.2.2+ds-0ubuntu1 | 1:8.2.2+ds-0ubuntu1.20 |
|---|---|---|
| With the drive as Oxhive starts it | 0 of 57 | 0 of 52 |
| With only 64 KiB of memory for the tables of the disk, so that a write often has to wait for them | **45 of 45** (292 writes) | 0 of 44 |

(KVM, GitHub, 4 processors, load 6 to 8.) The second line is set up to make it happen. The first does not say that it cannot happen as
Oxhive starts it: anything that makes a write take longer at that moment opens the same gap, and we did not try a slow drive.

A machine that runs an earlier one, from 8.0 on, is not moved with its disks copied, nor is one of its disks taken to another location, until it is off.
What counts is the QEMU that the machine **runs**, which is asked to it each time: after an update, it goes on with the old one until it is stopped and
started again. With the machine off nobody writes, and in a storage that both nodes use nothing is copied, so both go on as always. If the package
is of another distribution, which may have corrected it without changing the number, the page says that it is not known, and whoever moves it can accept it
(`risk` in the API). The first page of the node and the alert
`qemu` tell which machines run such a QEMU, until they are started again with a corrected one. The same alert tells of
[another fault](STORAGE.md#a-fault-of-qemu-with-the-space-that-the-guest-gives-back), which has nothing to do with copies.

## When a person decides

The page of the machine and *Paired nodes* offer it when the other node does not answer. Before
acting, the source asks once more, and an answer counts more than the decision. **Bringing the machine back
at the source is only safe if the other node is switched off or disconnected and its copy will not be
started**: nobody can check that from here. When the other node returns, each side learns
what was decided; if the machine was started on both, it says so and touches neither.

## The channel

- Each node has its own key and certificate (`node.pem`). Pairing means entering the fingerprint of the
  other node, on both. There is no authority, and the dates of the certificates are ignored so that
  nothing expires.
- Everything goes through one port, closed until [somebody opens it in the page](NODES.md#letting-other-nodes-in), with TLS 1.3 (rustls) and a
  certificate on both sides. Whoever is not paired does not get past the handshake.
- There is one connection for the conversation and another for each disk and for the memory, all
  authenticated in the same way. The NBD and migration ports of QEMU only exist on 127.0.0.1, or as
  sockets in the data folder on Linux.
- A paired node can create machines here. Pair only with nodes you manage.
- The description of a machine that arrives brings only what is of the machine. One with devices, with detached disks or with
  encrypted disks is refused, and so is one that asks for folders of the node with the identity of another that is here. The same
  is looked at in the copy from which [high availability](HA.md) starts a machine. If it has the identity of another one of
  this node, the rules for backups and snapshots of that one stay as they are.

## Machines with a TPM

What a guest seals in its TPM (BitLocker, for example) opens only with the state of that TPM and with
the UEFI variables of the same moment, so both travel with the machine:

- **Off**: the state goes with the settings, over the paired connection, and it is deleted at the source with the
  rest of its folder, once the machine is the other node's. The records and seals are the same, so a cut at any
  point leaves one owner, with the whole state.
- **Running**: QEMU asks `swtpm` for all it has at that moment, also what it keeps only in memory (the PCRs), and sends
  it as part of the machine, during the pause. The one of the source is stopped with its QEMU. Nothing has to be shared,
  so the option `--migration` of recent versions of `swtpm` is not needed.
- **Before anything is copied**, the target opens the state with its own `swtpm`. If it cannot, for example because
  its version is older, the move is refused with that reason and the machine stays.
- Refused too, with the reason: a target without `swtpm` or with an older Oxhive, a running machine whose `swtpm` has stopped, and one
  whose `swtpm` does not know how to hand over its state (it can be moved off).
- The state is written only in the folder of the machine, which only the user of Oxhive can open. It is not in any log nor in the record of the move.

The tests move a guest that leaves a value in its TPM, extends a PCR once and then reads it over and over
([tpm-guest.S](../crates/oxhive-vm/tests/tools/tpm-guest.S)): it goes on with the same PCR, and after switching it off and on
at the other side the value is there. Tried with `swtpm` 0.7.1 and QEMU 10.0.13 of Debian 13, and with 0.7.3 and 8.2.2 (Ubuntu 24.04). Not tried yet with
Windows and BitLocker.

The TPM adds nothing to the pause that can be told from the noise: 10 moves of the same machine each way, in turns, stopped it for 114 ms
without a TPM and 116 ms with it (medians; from 100 to 144 and from 102 to 216). Between two servers on one computer, with KVM, limited to 47 % of its
processor and with a load of 3 to 4.5, so only the difference means something. A guest that does not stop calling the TPM for an instant is slower to stop: up to 486 ms.

## Its groups in the firewall

The groups of a [network between nodes](NETWORKS.md) are the same in all of them. Those of a network that each node has
of its own, also a VXLAN declared by hand in each one, are written in each node. So they go with the machine, with its own
rules for backups and snapshots:

| The other node | The machine there |
|---|---|
| In the same cluster, with a group of that name | It is in it from before it runs |
| In the same cluster, without one | It is in none. No group is made: what it may do is in the rules, which are of that node |
| Only linked, or with an earlier version | It is in none, because the names of that node are of somebody else |
| It starts a protected machine whose node does not answer | It is in none. What it had is only known from the shared copy, which is not signed: whoever can write in that storage could choose a group and reach other machines |

The rules only allow, so a machine that leaves a group is reached by less, never by more. It prevents no move and no start of high
availability: the dialog says it before, and *Tasks* of the node that has it now says it afterwards, also after a start of high availability, with what to do.
An alert lasts until somebody decides in *Networks*: **Put it back…** or **Leave it out**.
It is put in its groups once, when it comes. What somebody changes there later stays.

## Limits

- Refused, with the reason: machines with snapshots (a mirror does not copy them), machines that others are linked to, unknown files
  in the folder of the machine, and running machines on WHPX, which QEMU cannot move; stopped, they can.
- With KVM the other node must be able to give the [processor that the machine was started with](PROCESSORS.md), and have the same version of QEMU or a
  later one, [except from 10.0.13 to 11.1 today](PROCESSORS.md) by a known fault of QEMU. Never between Intel and AMD while it runs. A machine with all that its node has (`-cpu max`, as all those from before) needs exactly the same processor and the same QEMU. What each network card carries to start a machine from the network has the same room in every node (512 KiB): with the size of each package, 256 KiB in Debian 13 and 512 in Ubuntu 24.04, QEMU refuses the memory of the machine.
- A machine prepared for [Windows](WINDOWS.md) arrives with exactly what it was started with. A node with an older
  Oxhive refuses it, and the reason says so.
- If the disks stay and their location does not answer yet, the move waits for it for up to 3 minutes before it begins. The machine goes on running and nothing of it is held: it can be stopped, or the move cancelled. This does not count for a move that copies the disks.
- If the copy gets no closer to its end for 3 minutes, it is given up and the machine stays. The stop at the end is
  also limited until the machine is handed over: after 15 seconds it goes on at the source. After that it is not: see The pause.
- If the server of the source dies once it has promised the machine (the last seconds of the copy), the guest goes on
  or stays stopped as it was, and the next server needs an answer from the target before touching it. Without one, a person decides.
- Between nodes that are themselves virtual machines, some machines [crash just after a move](PROCESSORS.md#nodes-that-are-virtual-machines), with QEMU alone too.
- Both nodes need the same version of Oxhive.
- Connections through NAT are cut, because the address of the node changes. Backups stay at the source.
- The disks arrive in the data folder of the target, wherever they were, or in one of its
  [storage locations](STORAGE.md) if its name is given. An older target ignores that name. A machine is not migrated while one of its disks is being moved.
- ISO images are compared by name and size only.
