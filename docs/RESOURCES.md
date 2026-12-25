# What each machine gets of its node

When everything fits, nobody notices this. It is for when two machines want the same processor, or one
takes more memory than it should. The code is in `crates/oxhive-vm/src/resources.rs` (what can be asked
for), `src/groups.rs` (the control groups of the kernel) and `src/manager/limits.rs` (who gets what).

## What is chosen

On the page of a machine, *Priority and limits*, or in its settings. It counts at once, also while it runs.

| | Processor, for each core | If the node runs out of memory |
|---|---|---|
| **Critical** | 4 times a normal machine | The last one to be ended |
| **Normal** | | |
| **Background** | A quarter of a normal machine | The first one to be ended |

With numbers, for whoever wants them:

- **Share of the processor**, instead of the one of its importance: 100 is a normal machine.
- **Never more than** so many cores of the node, even if there is more free.

The share only counts when there is not enough: a background machine alone uses the whole node. It is for each
core, so a machine with 8 cores gets 4 times what one with 2 gets. The page says how much that is now, *at least
1.2 cores if every machine wants all it can use*, and for how much of the time it had to wait. Oxhive itself keeps a
tenth of the processor, because the page and the high availability depend on it. What it does not use is for the machines.

**Memory.** The process of each machine has a ceiling: its memory, a sixteenth more and 1 GiB (2 GiB without KVM).
A healthy one never gets there. One that does has something wrong, or somebody has taken control of it, and the
system ends only that one (first it goes on into the swap of the node, if there is any, with the same ceiling). The page says so instead of "it stopped by itself".

Memory [given to a machine that runs](RUNNING.md) raises its ceiling before it is offered. If the guest never takes it, the change waits
for the next start and the ceiling stays raised. If memory is taken back, the ceiling stays where it was, because the guest may be slow to
give it, or never do it. So a ceiling only comes down at the next start.

**Who may change it.** What one machine gets the others do not, so it takes a permission over the whole node, *Decide what
each machine gets of the node*, and not only over the machine.

## How it is applied

`oxhive.service` has no privileges, and limits belong to control groups, which are of root. There were three ways:

| | |
|---|---|
| A helper with root, like the one of the volumes | One more program with root, to be asked for each start. It would be needed for something that systemd already does |
| Asking systemd for a unit for each machine | It also takes root or a rule of polkit, and with that rule our user could create units for anything |
| **systemd hands over the group of the service** (`Delegate=`) | No program and no privilege. Our user can only share out what the service itself has |

So `oxhive.service` asks for its own group, puts Oxhive in `manager` and each machine in `machine-ID`. A machine sits in its
group before it is QEMU, so that all of its memory is counted. The groups stay when the service stops or is updated, and so do
the limits. A QEMU that somebody controls [cannot open them](CONFINEMENT.md).

Every 5 seconds, and after each change, what the kernel has is compared with what it should have, and only
the difference is written. There is nothing to undo when a machine starts, ends or arrives, whoever did it.

The machines hang directly from the group of the service, and not from one for all of them: with one in between, an
earlier version of Oxhive could not start again while they run.

## When it cannot be applied

The machines run all the same, and the page of each one says what is not limited and why:

- **Without systemd 254 or later**, without control groups of version 2, or started in another way than with the
  service of the package: no shares, no limits and no ceiling. On Linux, who is ended first still counts.
- **On Windows**: nothing.
- **Machines that were already running** when this version arrived: the processor counts at once, and the memory from their
  next start, because what they had taken stays counted where it was.

## What happens to it

| | |
|---|---|
| Moving to another node, high availability | It goes with the machine. An earlier version of Oxhive refuses it and says why |
| Returning to a snapshot, restoring over the machine | It stays as it is now: it is a decision of today |
| Another machine from a backup, a copy, a template | It has the same as the original |
| Going back to an earlier version of Oxhive | With something chosen here in any machine it does not start, and its log names the file and `resources`. The machines go on running and nothing is lost: with this version again, everything counts as before. To go back for good, leave them all as normal and without numbers first |

## What others get wrong

- In Proxmox VE the same weight (`cpuunits`) goes by default to a machine with 1 core and to one with 32, so the large one
  suffers first. Here it is for each core.
- Both Proxmox VE and vSphere ask for numbers that mean nothing alone: 1024 units, 2000 shares. Here the page says what
  they mean now, in cores.
- Limits that are set and forgotten: a machine is slow for months and nobody knows that it was its own limit. Here the page
  says for how much of the time it was at it, and so does Prometheus.
- In vSphere a limit of memory lower than that of the machine makes it swap without saying so inside. There is no such limit here.

## What it does not do yet

- Guarantees: *at least* depends on which other machines run, and nothing is refused because of it.
- Limits and shares of disk and network, and memory given back by the guest.
- Containers: they have limits of their own, and are not counted in *at least*.
- Other programs of the node. The service has twice the weight of any other one, but whatever somebody runs by hand
  in a session takes its part too.
- QEMU that is started for a backup, a move or a test restore goes in the tenth of Oxhive.
