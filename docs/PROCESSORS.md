# The processor of the machines

A program looks once at what the processor has, when it starts, and uses it until it ends. So a running machine can only go to a node whose
processor has everything that the machine has seen. Until now each machine saw all that its node had, and it could only go to a node with exactly
the same processor and the same QEMU. Then servers of different years could not share running machines, and QEMU could not be
updated node by node without switching machines off.

Only for machines for PC on nodes with KVM. Those for ARM and those that run translated have no choice to make.

## What can be chosen

In *Edit* and in the dialog for a new machine, **Kind of processor**. In the API, `processor` in the settings of the machine.

| In the page | `processor` | What it has | Where it goes while it runs |
|---|---|---|---|
| **The best that all the nodes have** | `shared` | The latest kind that every node that counts can give, and what they all have besides it | To any node of the same maker that counts, with the same QEMU or a later one |
| **All that this node has** | `node`, or nothing | Everything, as until now (`-cpu max`) | Only to exactly the same processor and the same QEMU |
| One of the list, such as **Intel, as those of 2021 for servers** | `icelake` and others: `GET /processors` gives those of the node | That kind, and what all the nodes that can give it have besides | To any node that can give it |

A new machine has the first one. **A machine that already existed goes on with all that its node has** until a person chooses another thing,
because nobody should find another processor in it without having asked. Its settings file is not touched and is read as before.

Whatever is chosen is applied when the machine is switched on, and it keeps it until it is switched off: also while it moves, sleeps, or its system
restarts from inside. The page says which one it has now.

### Why that is the default

- **It is worked out at each start, and not once for the whole cluster.** If a newer node comes in place of the oldest one, each machine takes
  the better processor the next time that it is switched on, and nobody has to remember it. If an older node joins, each machine goes down
  to it at its next start; until then it is refused there, with the reason.
- **On a node alone it is the kind of its own processor.** It gives away almost nothing, it closes no door, because the level goes down by itself when another node
  joins, and it can already go to a later QEMU, which `max` never can. A lower one "just in case" would cost speed to everybody for a node that perhaps never comes.
- What it costs is [measured below](#what-it-costs).

### Which nodes count

Those of the cluster, or without a cluster those that are paired. A node that is off goes on counting with the last thing that it said, or the
machines that are switched on meanwhile could not go there when it returns. Three do not count, and *Nodes* says it of each one:

- **One with a processor of the other maker.** No running machine goes between Intel and AMD, with this platform or with any other: their
  instructions for virtual machines, their protections and part of what the system inside chose at its start are different. Some try it, and
  the machine hangs minutes later. Move it switched off. High availability starts it there again, as after a power cut. If you can choose,
  buy the nodes of one cluster from the same maker.
- **One that lacks protections** that the machines of here have (see below).
- **One of which nothing is known**: with an earlier Oxhive, or that has never answered since this one was updated.

*Nodes* says, under the list, what new machines have, what they go without because of it, in plain words, and which node holds the others back and with what.

## How it is done

A level is a **model of QEMU with its version**, such as `Icelake-Server-v6`, whose content never changes, and after it everything that is added or taken
away, written out one by one. At the end goes `enforce`: if the node cannot give all of it, QEMU does not start, instead of leaving something out without a word.

What each node offers is not read from `/proc/cpuinfo`: it is asked of its QEMU, with KVM, once for each version of it. So it already counts what the BIOS switched
off, what the kernel does not let through, and what a cloud hides when the node is itself a virtual machine.

- **Not the neutral levels** (x86-64-v2, v3, v4). Linux and Windows choose their protections against the faults of processors by the maker, family and model that they see.
  In a processor that never existed they do not know which faults it has. Nor do those levels say anything of protections, so they have to be added by hand.
- **What Intel took away with updates of the microcode is never given** (TSX: `hle` and `rtm`), nor addresses of 57 bits. Otherwise an update of the
  BIOS of one node would leave a running machine with nowhere to go.
- **The size of the addresses** is the smallest of the nodes that count.
- **Virtualization inside a machine** (`vmx`, `svm`) goes only with **Virtual machines inside it**, as before. That machine
  goes, while it runs, only to a node with the same processor, because what it keeps for its own machines depends on it.

## The protections against faults of processors

A system inside a machine can only protect itself if its processor offers what it needs: `spec-ctrl`, `stibp`, `ssbd` and `md-clear` in
Intel, `ibpb`, `amd-stibp`, `amd-ssbd` and others in AMD. And some features say that a processor does not have a fault. Here:

- The machine is given all those of its node that every node that counts has.
- **An essential one is never taken away because of another node.** The node that lacks it is set apart instead, and no running machine goes there until it is updated.
- **A feature that says "this fault is not here" is only given if it is true in all of them**: if not, the system would leave a protection off and then arrive where it is needed.
- If the node itself lacks an essential one, *Nodes* and the settings of the machine say which fault it is about, and what to do: update its BIOS and its microcode. A level cannot give what there is not, and `max` could not either.

**What no level can cure, and is said.** Linux looks for some faults only in the processors that it knows by their names: TSA in the AMD from 2021 on, Retbleed in some earlier ones,
from Intel too. A machine that sees an AMD of 2019 on one of 2021 does not protect its programs from each other against TSA, although it is there. We saw it in the trial. It cannot
be told by any feature, and it is the same in every platform that makes different processors look alike; the others do not say it. Here each node tells the others which of these faults its
Linux says that it has, and *Nodes*, the settings of the machine and the dialog to move it name the ones that a system will not see. What keeps the machines apart from each other
is done by the Linux of the node, which knows its own processor. For a machine where people who do not trust each other run their programs, choose the kind of its own node.

What the system inside says of itself is in `/sys/devices/system/cpu/vulnerabilities`. The trial compares it between the three choices.

## Moving, sleeping and high availability

Before moving a running machine, the other node looks at the level that the machine **was started with**, not at its settings, and lists every reason against:

- something that its processor lacks;
- the type of machine, which its QEMU has to know;
- an earlier QEMU. **Only the same version or a later one**: QEMU's own project tries that direction only, and the other one fails according to which devices there are, so it is never offered. Going to a node with a later one, it is said *before* that it will not be able to
  come back while it runs until this one is updated too;
- **the queues of its VirtIO devices.** The QEMU of Debian 13 since its revision 10.0.13 makes all of them of 1024 places, as the last ones of 11.0, and 11.1 refuses a memory with queues that long. It is a
  [known fault of QEMU](https://gitlab.com/qemu-project/qemu/-/work_items/5019), and with it the move fails when all the memory has arrived. No number of the version says it, so the node that would receive the
  machine asks its own QEMU, and it is said before. **So today a running machine does not go from the QEMU of Debian 13 to that of its backports (11.1): it has to be switched off once.** When QEMU cures it, the
  answer changes by itself. From 10.0.11, the revision before, it goes.

The same rules serve for memory that was suspended, and for snapshots with memory.

So a cluster is updated like this, but for that fault: empty a node, update it, bring machines back to it, and go on with the next. The machines with **All that this node has** are the ones that cannot: they have to be switched off.

If two different processors count time at a different rhythm and the other one cannot imitate it (all the servers of the last ten years can), it is said before too.

High availability starts the machine again and moves no memory, so with `shared` it works out the level in the node where it starts. With one chosen by hand, a node that cannot give it does not start it.

An earlier Oxhive does not know the level. It refuses the running machine, its suspended memory and its snapshots with memory, instead of starting it with another processor.

## Windows

With another processor, Windows may ask to be activated again, and with BitLocker it may ask for the recovery key. The page says it before changing the setting of a machine with Windows.
With `shared` it can also happen later, at a start after the nodes changed. If that matters more than moving to any node, choose one of the list by hand: that one does not
go up by itself. What Hyper-V offers to Windows ([Machines with Windows](WINDOWS.md)) is the same with any of them.

## What the others do

| | How | What people trip over | Here |
|---|---|---|---|
| VMware vSphere (EVC) | A level for the whole cluster, chosen by a person from the names of the generations of Intel or AMD | To raise it, each machine has to be switched off and on, and somebody has to remember to raise it. A host with machines running above the level cannot enter | Found by itself, and each machine follows at its next start |
| Proxmox VE | A model for each machine. The default of its page is `x86-64-v2-AES` | It leaves out AVX and all that came after 2010 or so, the protections are added by hand, and nothing says which level the nodes share | What all have, with the protections, and the page says who holds the others back |
| libvirt | `host-model`: the model most like the node, plus the differences. Or a baseline, asked for by command | It is that of one node, not of all. After an update of the microcode the machine may lack something to come back | That of all of them, worked out with what each QEMU says |

## What it costs

A machine with 2 cores and Debian 13, in a node that is itself a virtual machine of GitHub, does the same work with each choice, by turns, three starts of each and three
times in each start (`packaging/trial/levels.py`, part `speed`). It is the middle of the nine, as a part of what it does with **All that this node has**. The computer is of others too: between
one time and another of the same choice there are up to 30 % in the last three rows, so a difference of 10 % there says nothing.

| | AMD EPYC 7763 (2021), its own kind | the same, as of 2019 | AMD EPYC 9V45 (2024), its own kind | the same, as of 2019 | Intel Xeon 8573C (2023), its own kind |
|---|---|---|---|---|---|
| Encrypt (AES-256-GCM) | 104 % | 103 % | 99 % | **27 %** | 99 % |
| SHA-256 | 102 % | 100 % | 99 % | 93 % | 99 % |
| gzip | 100 % | 95 % | 114 % | 93 % | 101 % |
| Python | 100 % | 105 % | 96 % | 84 % | 102 % |
| Calls to the system | 101 % | 243 % | 101 % | 207 % | 100 % |
| xz | 100 % | 107 % | 79 % | 74 % | 99 % |
| Copies of memory | 113 % | 106 % | 103 % | 96 % | 101 % |
| New processes | 117 % | 91 % | 115 % | 90 % | 98 % |

- **With the kind of its own node nothing is lost that can be measured.** That is the default for a node alone, and for nodes that are the same.
- **With that of a much older node, what uses the widest instructions loses most**: an EPYC of 2024 encrypts at a quarter of its speed with what one of 2019 has. The page names it before, in words.
- The calls to the system go twice as fast as of 2019, and that is no gift: it is the protection against TSA that the system does not see there, as said above.

## What was tried

On Debian 13, with three nodes that are virtual machines in a computer of GitHub (`packaging/trial/levels.py`), with a Linux that works all the time: it writes files with their sums, it counts and it
answers by the network, and each number that it says is looked at.

**Real**: the processors of the computers, which two of the nodes see as they are, and all the versions of QEMU. **Imitated**: the third node has a smaller processor that QEMU makes, with the features of one of 2019 (AMD) or of 2017 (Intel),
as those computers are not of several generations at the same time. So what a node offers, what is refused and what is chosen are as they would be, but **no running machine has gone between two physical
servers with different processors**.

| What | Result |
|---|---|
| What each processor offers, asked to QEMU 10.0.13 and 11.1.4 | On AMD EPYC 7763, 9V74 and 9V45, and Intel Xeon 8370C, 6973P-C and 6975P-C (`packaging/trial/processors.py`). `max` is not the same in both QEMUs on the same processor; a level is |
| The level of all, and who holds the others back | `a` and `b` say that `c` does and what it costs, on AMD EPYC 7763, 9V74 and 9V45, and Intel 6975P-C and 8573C |
| A running machine goes from `a` to `b`, to `c` and back | It is the same one, with the same processor and nothing lost, on the same processors but for the 8573C, where it crashed (see below) |
| One with all that its node has, or with a level that `c` cannot give | Refused before moving, with why, and nothing changes. `c` does not start it with less either |
| QEMU 10.0.13 to 11.1.4 | **It does not work**, by the fault of QEMU of above. It is said before, for a machine that runs and for one that sleeps |
| QEMU 10.0.13 to 10.0.11, both of Debian 13 | It goes, and its queues stay long, so 11.1 is refused there too |
| QEMU 10.0.11 to 11.1.4, and the three nodes updated one by one | It goes, without starting again and with nothing lost. All the steps ended well in 4 runs: Intel 6975P-C, AMD 9V45 twice and AMD 9V74. In another, on AMD 7763, all but the last ones: the disks of that computer were too slow for the pause that is allowed, and Oxhive did not move it. In two more the machine crashed, see below |
| QEMU 11.1.4 to 10.0 | Refused. QEMU alone did take it, with a machine that has no system inside, which does not prove enough to offer it |
| Memory that was suspended with 10.0.11, on 11.1.4 | With a level it goes on. With all that its node has it does not, and it says how to have it back |
| The power of the node of a protected machine is cut | It starts in another one in about 93 s, with the level of all, and the node that is off goes on counting |

The longest silence in those moves was of 0.1 to 0.3 s on Intel and of 0.5 to 3.2 s on AMD, seen from outside, with disks on NFS in a computer that is shared.

Not tried: two physical servers of different years, Windows going from one processor to another, and virtual machines inside a machine that moves.

### Nodes that are virtual machines

**In these trials, some machines crashed just after a move.** It is not of the levels nor of the later QEMU: it happens too with all that the node has, as Oxhive has always done, and between equal nodes with the same QEMU.

| The same Linux, moved again and again | Goes on | Crashes |
|---|---|---|
| By Oxhive, between nodes that are virtual machines, with the level of all | 391 | 7 |
| The same, with all that its node has | 175 | 10, and 9 of them on an Intel 8370C |
| By Oxhive, among three such nodes, to the same QEMU / to a later one | 108 / 53 | 1 / 1 |
| By QEMU alone, inside such a node | 731 | 2 that are sure |
| By QEMU alone, directly on the computer (`packaging/trial/again.py`) | **6575** | **0** |

In the two that are sure, its console says why: the kernel of the machine finds the register with which it reaches its own data (the base of GS) at zero, and fails again and again. So a register arrives wrong, without Oxhive in between, and only
where KVM runs inside another KVM. Which of the layers does it is not known. In 26 more moves by QEMU alone inside a node the machine was silent, but the trial had moved it before its system had started, so they say nothing. That is corrected, and not tried
again.

So **do not move running machines between nodes that are themselves virtual machines** if they matter. Of physical servers this says only that the same moves, with one layer less, did not fail.

## What it does not do

- Between Intel and AMD while it runs, and back to an earlier QEMU while it runs. Nobody does it in a way that can be trusted.
- It does not know processors that are not of Intel or AMD. There the machines have all that the node has.
- The kinds of the list are those that the QEMU of Debian 13 knows. A later processor gets the latest of them, and what all the nodes have besides it.
