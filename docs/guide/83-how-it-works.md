# How it works inside

[Español](es/83-how-it-works.md)

At the end of this chapter you will know which processes make Oxhive, what each one does, and what goes on when one of them dies. It serves to restart things without fear, and to know where to look when something is missing in the page.
You need to know what a [machine and a node](00-ideas.md) are. The trial that ends each process, on virtual servers and with two machines that talk to each other, was not tried yet. Until then, what is said of `oxhive-volumes`, `oxhive-folders` and `virtiofsd` is what their technical pages say ([storage](../STORAGE.md), [folders](../FOLDERS.md)), and nobody has seen it for this chapter.

## The idea: the machines do not hang from Oxhive

A machine is a process of the node, called QEMU. Oxhive starts it, and from then on it lives by itself. A container is the same with its own processes. The page, the backups or the alerts can stop, and what you run goes on.

![Oxhive starts its services and gives orders to the machines, which are below, on the kernel, and do not end when it ends](img/83-processes.svg)

This has a price: the services have to find again what was running when they start. They do it by asking each machine, and not by trusting a list.

There are three groups of services:

- The ones **without privileges**. They run as the user `oxhive`, and one process, `oxhive`, starts and watches them.
- The ones **with privileges**. Each one does one thing that only root may do, such as making a network, and answers only to Oxhive in the node itself. `systemd` starts them.
- The ones **of each machine and each container**.

## See it in your node

```sh
oxhive status
systemctl list-units 'oxhive*'
ps -eo user:12,pid,args | grep -E '[o]xhive|[q]emu-system'
```

The first one tells the services without privileges, with how many times each one restarted. The second one, those of `systemd`. In the third one is everything, also the machines: the one of machine 100 has `-name oxhive-100`.
In the page, the same is in **Nodes**, **Services**.

Now restart Oxhive, and look at the number of the process of a machine before and after. It is the same:

```sh
pgrep -f 'name oxhive-100'
systemctl restart oxhive
pgrep -f 'name oxhive-100'
```

## What each one does, and what is missing without it

### The services without privileges

| Process | What it does | While it is not there |
|---|---|---|
| `oxhive` | Starts the others, and starts again the one that ends or does not answer | They close by themselves, and `systemd` starts everything again |
| `oxhive-vm` | The page, the API, the machines, their backups and moves | There is no page. Nothing is started, moved or backed up. A machine that is shut down is noticed later |
| `oxhive-watch` | Measures every 15 seconds, and the [alerts](70-every-day.md) | Nobody is watching, and the page says it |
| `oxhive-advice` | **Capacity**: what will run out and what is not used | That page says that it is not there |
| `oxhive-far` | Keeps the [copies of other servers](32-far-copies.md) | Their copies fail, and are tried again |
| `oxhive-cluster` | What the nodes agree on, by majority | This node does not count in the majority |
| `oxhive-ha` | [High availability](62-high-availability.md) | If it lasts more than some seconds, its protected machines end |

### The services with privileges

| Process | What it does | While it is not there |
|---|---|---|
| `oxhive-net` | [Networks](40-network-ideas.md), their addresses and rules | What was allowed goes on. No address is given, and no network can be changed |
| `oxhive-box` | [Containers](18-containers.md) | Those that run go on. None can be started or stopped |
| `oxhive-shares` | Connects [network drives](21-locations.md) | Those that are connected go on. None is connected |
| `oxhive-volumes` | LVM and ZFS volumes | The disks go on. None is made, grown or deleted |
| `oxhive-node` | Reads the health of the drives and the messages of the system | They are missing in the page |
| `oxhive-folders` | Gives [folders of the node](17-folders-of-the-node.md) to machines | Those that have them go on |
| `oxhive-update` | Installs the [updates](71-updates.md) | There are no updates |

Not all of them are in every node: some start only when they are needed.

### Those of each machine

| Process | What it does | If it ends |
|---|---|---|
| `qemu-system-…` | It is the machine | It is off, as when the power goes. Nothing starts it again, unless it is protected |
| `swtpm` | Its TPM, if it has one | The system inside loses its TPM until the machine is shut down and started |
| `oxhive-vm tpm-keeper` | Two processes that keep what its TPM has to remember, before the system inside is told that it is kept | If the one that writes ends, another one takes its place and nothing is noticed. If it is the other one, the same as with `swtpm` |
| `oxhive-vm guard` | Only in protected machines: it ends the machine if nobody renews its permission | The machine ends with it, and starts again where there is room |
| `virtiofsd` | One for each folder of the node that it sees | The machine goes on without that folder until it is shut down and started |

A container has one process of its own, `oxhive-box keep`, which keeps what it writes.

## Who takes care of whom

When a service ends, whoever started it starts it again. If it fails again and again, the wait grows, and in the end it is marked as **failed** and tried only now and then. One that does not end, but does not answer either, is changed for another.

![A service that ends is started again in moments. If Oxhive stays closed, an ordinary machine goes on, and a protected one ends](img/83-closed.svg)

The exception is worth remembering: a [protected machine](62-high-availability.md) has a permission that its node renews every few seconds. If nobody renews it, the machine ends before another node may start it. So closing Oxhive for a moment does nothing to it, and closing it for longer moves its machines
to another node, with a restart. For work that takes longer, use [maintenance](63-maintenance.md).

### When the node is shut down

Then the machines do have to end. Oxhive asks each one to shut down, as its power button would, and waits up to 90 seconds for it, and 5 minutes for all. After that, those that are left are cut.
When the node starts, those that were chosen to start with it start again.

## Where things are

| Folder | What it has |
|---|---|
| `/etc/oxhive` | Which services start, and their options |
| `/var/lib/oxhive` | The data: users, settings, the machines in `vms/`, the logs in `logs/` |
| `/var/lib/oxhive-net`, `/var/lib/oxhive-box`, `/var/lib/oxhive-shares` | The networks, the containers and the network drives |
| `/usr/lib/oxhive` | The programs |

Do not edit the files of `/var/lib/oxhive` with Oxhive running. [Disasters](81-disasters.md) says which ones to copy.

## What goes wrong

| What is seen | What it is | What to do |
|---|---|---|
| The page does not open, and the machines work | `oxhive-vm` or `oxhive` | [The page does not open](80-find-a-fault.md#1-the-page-does-not-open) |
| A page says that its service is not there | That process | **Nodes**, **Services**, and its log in **Logs** |
| A service restarts all the time | It fails at each start | The last lines of its log: `tail /var/lib/oxhive/logs/NAME.log` |
| `kill` or `killall` ended a machine | It was its QEMU | Start it. What its system had not written is lost |

> **Careful.** Do not change `KillMode=process` in the service of Oxhive. With another value, `systemd` ends the machines each time that the service is restarted.

## Try it

**1.** With a test machine running, stop Oxhive for a minute. What works and what does not?

<details><summary>Answer</summary>

`systemctl stop oxhive`. The machine answers, its network too. The page does not open, and nobody would tell you of a fault. After `systemctl start oxhive` the machine is in the list, running, with the time that it had. Do not do it in a node with protected machines: they would start in another one.

</details>

**2.** The list of who is connected to a network is empty, and the machines talk to each other. Which process do you look at?

<details><summary>Answer</summary>

`oxhive-net`. The switch and the rules are in the kernel and go on without it. What is missing is who gives addresses and tells who is there: `systemctl status oxhive-net`.

</details>

**3.** You want to update QEMU, which comes with the distribution. Do the machines get the new one when Oxhive restarts?

<details><summary>Answer</summary>

No. Each machine goes on with the QEMU with which it started. It gets the new one when it is shut down and started, or when it moves to a node that already has it, if both are compatible: see [Updates](71-updates.md).

</details>

## To know more

- [The process that watches the others](../../crates/oxhive-supervisor/README.md): its waits and its options.
- [Confinement](../CONFINEMENT.md): what a machine can reach of the node, and what it cannot.
- [Logs](../LOGS.md): who writes each one.
- The next chapter, [From Proxmox and VMware](90-from-proxmox-and-vmware.md).
