# Confinement of the machines

A guest that finds a flaw in QEMU ends up controlling a process of the user that runs Oxhive, who
owns the disks of every machine, the users, the keys and the backups. On Linux, each QEMU, `qemu-img`
and `swtpm` starts without the means to reach any of that. No root, no AppArmor or SELinux profile
and no change to the system is needed.

## What each one may touch

A single place works it out from the definition of the machine: `crates/oxhive-vm/src/reach.rs`.

| Program | Reads and writes | Only reads |
|---|---|---|
| QEMU of a machine | Its disks, its UEFI variables, `screen.png` and what is in its folder `aside` | Its ISO, its initial configuration, the firmware, and the disks of the templates its own were made from |
| QEMU that reads or writes disks for a backup, a restore or a migration | Those disks, if it has to write them | Those disks otherwise |
| QEMU of a test restore | The temporary copy, like any other machine but without network or ISO | The same |
| `qemu-img`, with at most 4 GiB of memory | The disk it changes or creates | The images it reads. Creating a disk that is kept on several nodes, which reads nothing, is not confined |
| `swtpm` | The folder `tpm` of its machine, where it can also create and delete | |
| `oxhive-vm tpm-keeper`, between QEMU and `swtpm` | The same folder, and the volume where the state is kept | |

Disks are named one by one, also those in a [storage location](STORAGE.md): the folder they are in, with
those of other machines, stays out of reach.

The same goes for [volumes of LVM and ZFS](STORAGE.md#lvm-and-zfs-volumes), although all their devices
belong to the same user. The numbers of the devices are used again, so the launcher opens each one, asks the kernel which volume
it is, and refuses it if it is another. The permission is for that node of `/dev`, which the kernel
removes with its volume: a later volume with the same number has another node, and is out of reach.

All of them can also read `/usr`, the libraries and a few files of the system that anyone can read.
None can list the folder of its machine, nor read its `config.json`.

The name of the disk that another one was made from is written inside the disk, where a machine that
controls its QEMU can write anything. It only counts if it is the disk of a template.

## How

Programs start through a launcher, which is `oxhive-vm` itself (`crates/oxhive-vm/src/confine`). It
gives up what follows and then becomes the program, with the same process number:

- **Landlock**: only the files above. Nothing else can be opened, created, deleted or run. With NAT,
  it can only listen for TCP on the ports that the machine publishes.
- **System calls**: no sockets, except IPv4 and IPv6 when the machine has a card with NAT, and in the QEMU of a
  machine the one where the kernel says what is plugged in (`NETLINK_KOBJECT_UEVENT`); no signals,
  limits or debugging for other processes, which matters because all the machines run as the same user;
  no namespaces, mounts, `io_uring`, changes of permissions or other calls that Landlock does not cover.
- **QEMU's own filter**, with everything it can deny: `-sandbox on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny`.
- **No memory that is written to and run at once**, nor made so later: `mmap` and `mprotect` with both, `shmat` and `personality` are refused. Whoever takes control of a program looks for that first,
  to put a program of their own there. It is a hindrance and not a wall. The only exception is, in some nodes, the QEMU of [a machine that is translated](#a-machine-that-is-translated).
  If an update brings a QEMU or a library that asks for such memory, the machine does not start and its error says that it was this. To be sure, start it once in a node with `--confinement off`.
- `no_new_privs`, an empty environment, no inherited files, no core dumps (they hold the memory of the
  guest) and a limit of open files.

What a program would need sockets for is opened by somebody else and handed over: at the start, by the
launcher (control, TPM, network interfaces, the backup that a machine runs from); later, by the server, through the control socket
(sharing disks for a backup, copying disks and memory to another node, the new file when a disk is
moved to another location, and the disk, disc or network interface that is added while it runs; see [RUNNING.md](RUNNING.md)). So a running QEMU never needs permission to connect to anything, and it cannot take the interface or the control socket of another
machine. A disk [kept on several nodes](REPLICATED.md) is a connection too, and it has to survive that the
service behind it restarts: at the other end there is a small process of ours (`oxhive-vm relay`), which connects again and
repeats what had no answer.
The same goes for the [devices of the node](DEVICES.md): each one arrives open. The library that takes them does not start
without listing `/dev/bus/usb`, so the QEMU of a machine can see which numbers there are, and cannot open any. The cards are the exception: QEMU opens them by their name, so the node of each one is within reach of its machine. Files that appear while it runs go in `aside`, which the server fills and empties.

A machine that runs from its backup while its disks arrive cannot connect a second time to what reads
that backup. So at the other end of its connection there is a small process of ours (`oxhive-vm relay`),
outside the confinement, which connects again and asks again for whatever had no answer. It only knows
the socket of that machine, and it ends with its QEMU.

## Which level a machine has

It is on the page of each running machine and in the API, as `confinement`, with what is missing.
It is what was applied when it started, so it does not change until it is switched off and on again.

| Level | Meaning |
|---|---|
| `full` | Everything above, with Landlock version 3 (Linux 6.2) or later |
| `partial` | Something is missing, and it says what: an older kernel, Landlock turned off, or a QEMU built without its filter |
| `none` | Turned off, not Linux, or started by a version of Oxhive without confinement |

`oxhive-vm serve --confinement` (or `OXHIVE_CONFINEMENT`) decides what to do:

- `available`, the default: whatever the system offers.
- `required`: machines and their helpers do not start unless it is full. The ones already running go on.
- `off`: nothing is confined, for example with a QEMU installed in a way that this does not expect.

### Two machines on one core

With SMT, also called Hyper-Threading, each core of the processor runs two things at once, which share its caches and other parts. Some faults of
processors let one of the two find out something of the other. `oxhive-vm serve --cores-apart` (or `OXHIVE_CORES_APART=true`) tells the kernel never to put two
machines on the two halves of one core at the same moment: only threads of the same machine go together. It is off by default, because it
costs: while a machine uses one half and has nothing for the other, that one waits. With the node full of machines of one processor it
is as if SMT were off, and with machines of several processors it costs less. While there are free cores it costs little.
`crates/oxhive-vm/tests/real/cores.py` measures it with programs that only calculate. On a runner of 4 processors with Ubuntu, which is itself a machine of
somebody else, machines of one processor did 9 % less work with the node full, and those of two processors 1 % less. Other programs and
processors may lose more: measure yours.

It counts for each machine from its next start, on nodes with full or available confinement, and the page of the machine says it. It needs a Linux built with `CONFIG_SCHED_CORE`,
and **that of Debian 13 is not** (6.12.122). There, with SMT on, the machine is not kept apart: its page says so, its confinement is partial, and with `--confinement required` it does
not start. What does it on such a node is to turn SMT off, in the setup of the server or with `nosmt` for the kernel, and then nothing is missing. It does not separate a machine from the kernel of the node, nor two that take turns on a core: that is of
the mitigations of the kernel, which go on as they were. Containers are not separated.

Before version 4 of Landlock (Linux 6.7), a machine with NAT can listen on any port of the node; that
does not lower the level.

## A machine that is translated

Without KVM, QEMU translates each instruction of the guest: a machine for another processor than that of the node, an Intel or AMD one on a node with ARM too, and every machine of a node that
has no `/dev/kvm`. QEMU says that faults of that use are not treated as faults of security, and that [nobody must rely on it](https://www.qemu.org/docs/master/system/security.html) to keep a
guest inside. So what holds such a guest is only what is on this page. Oxhive says it when the machine is made, imported or moved: do not run in it something that you do not trust.

It has no more files than the others, and it does not have `/dev/kvm`. QEMU has to write what it translates and then run it. Oxhive tells it to do so by two
addresses (`split-wx=on`), so that no memory is written to and run by the same one, as in any other machine. Whoever controls that QEMU can still write by one what runs by the other: here it hinders less.

Two addresses need shared memory, and that is only as fast if the kernel gives it huge pages. The kernel comes with `never` in
`/sys/kernel/mm/transparent_hugepage/shmem_enabled`, and `oxhive.service` puts `advise` there when it starts: huge pages only for the programs that ask for them. It is a setting of the whole computer, so
it is changed only where a machine is or may be translated: if there is no `/dev/kvm`, or if the QEMU for another processor is installed. It is not touched if it has another value, nor if
the configuration of the node names it (`tmpfiles.d`, `sysfs.d`, rules of udev, units in `/etc/systemd/system` or the command line of the kernel): there `never` is what somebody wants. The log says what was
changed, and it lasts until the node restarts. [How to put it back](guide/55-hardening.md#what-oxhive-changes-in-the-kernel).

Where it cannot, as in a container, or where somebody wants another thing, the machine goes on with one address, not slower, and the log says it each time that one starts.

We measured a machine for ARM on Debian 13, one address against two, in turns:

| | With `never` | With `advise` |
|---|---|---|
| Compile, 14 times each (6 with `never`) | 7.5 % slower | 0.9 % slower |
| Start Alpine from its disc, 16 times each (4 with `never`) | 8.6 % slower | 1.5 % slower |
| Start a small Linux, 14 times each (6 with `never`) | 1.9 % slower | 1.3 % faster |

Each column is of another server, and in each one both ways took turns. With `advise` those differences are inside of what changes from one time to the next. A shorter round before, on a third processor, gave 2.1, 1.8 and 2.9 % slower. A machine of Intel or AMD that is
translated was not measured.

## The published faults of QEMU

A guest that is its own administrator can use a fault of a device to take control of its QEMU. Then this page is what is left, so it is better not to have the fault. **10.0.16 is the least that we
recommend in Debian 13**: it corrects those published in 2026 of the screen (CVE-2026-77913 and 97889), of USB (17588 and 111819), of the shared rings of folders
(135813 and 135062), of a network card (128868), of the disks served to others (125683, 124559 and 126657) and of the firmware of a machine (81627). That of `backports` is another version,
from which a machine that is on does not come back.

**How it should be** names the machines that run an older one. Updating the package is not enough: a machine goes on with the QEMU that it started with, so each one has to be shut down and started, or moved
to a node that has the new one.

No image is opened by guessing its format, which is how one that somebody brings could pass for another kind: whoever calls says it, and a test looks at every place that does.

## Containers

[Containers](CONTAINERS.md) do not go through this launcher: `oxhive-box` starts them with `runc`, and
they have walls of their own. Each has users that are nobody on the node, its own namespaces, a list of
the system calls it may make, few capabilities, no devices, and limits of memory, processor and processes.
Images are downloaded and unpacked by other processes without privileges.

`oxhive-box` itself runs as root and is not confined. It answers the user that runs Oxhive, who is also
the user of every QEMU: a confined one cannot reach it, because it cannot open local sockets, but one
that is not confined could.

## The folder of the backups

When the backups are on a drive of their own, a process apart uses it (`oxhive-vm keep-folder`), because
[that drive may hang](PROTECTION.md#when-the-drive-hangs). It gives up the rest of the node by itself before it reads anything: with
Landlock it only has that folder, and no network. It also has the filter of system calls of QEMU. It needs Linux 5.19 to be
closed in the folder, because a finished file goes from one folder to another; before that, only the filter is left, and the log says so.
It never has a key.

## Folders of the node

A machine that sees [folders of the node](FOLDERS.md) shares its memory with the `virtiofsd` of each one, which has walls of its
own: a user without anything else, a root with only the folder and the libraries, no network and no privileges. The small service
that starts them, `oxhive-folders`, has root and answers the user that runs Oxhive, as `oxhive-box` does.

## What it does not protect

- **The kernel and KVM.** A flaw there gives control of the node, whatever this says. Keep the kernel
  up to date: **How it should be** says when the one in use is older than the installed one, and which machines run a QEMU
  from before the last update. A new machine cannot run others inside (`nested`), which leaves out a part of KVM that has had
  many flaws, and the kernel does not drive its cards (`vhost=off`).
- **The processor.** Leaks between machines that share it (Spectre and similar) are up to the kernel.
- **The same user for all the machines.** Permissions of files do not separate them; Landlock and the
  filter of system calls do. Names, sizes and dates of files can still be asked for by whoever guesses
  their path. If those two layers had a flaw, nothing would be behind them.
- **What it was already given.** It can damage its own disks, and read those of the templates of the
  node by writing their name in its own disk and waiting for the next start.
- **The network, with NAT.** QEMU makes the connections of the guest, so it reaches whatever the node
  reaches, including services that listen only on 127.0.0.1. That is also so without any flaw in
  QEMU: the guest finds them at 10.0.2.2. QEMU 8.2 can only forbid it together with the internet. Machines on Oxhive networks have no connections of their own, only their card. It speaks TCP, UDP and ICMP, and no
  other protocol of the kernel.
- **The server that listens to it.** The control protocol and the disks it shares are read by
  Oxhive, which is not confined.
- **Using up the node.** The processor is shared out and the memory of each process has a ceiling, also if somebody controls
  it ([how](RESOURCES.md)). The limits of its disks are inside QEMU, so they
  do not stop whoever controls it, and the network has none.

With NAT, the names that the guest asks for go to the DNS servers of `/etc/resolv.conf`. If that file
is not a link and is replaced while a machine runs, its guest cannot resolve names until it is
switched off and on again.

On other systems nothing is confined, and it says so.

## Tested

With KVM and the QEMU 10.0.13 and the kernel of Debian 13 (6.12, Landlock 6), in each round of our automated tests, and before with QEMU 8.2 on Ubuntu 24.04 (Linux 6.8,
Landlock 4): a program that tries to get out (`crates/oxhive-vm/examples/escape.rs`). Only with the second one, and not repeated yet: a real Ubuntu under `--confinement required` that starts
from a template in another location, goes on the network, is backed up through its guest agent and with
a snapshot present, passes a test restore, has its disk moved between two drives while it writes,
outlives its server, moves to another node and back, and is shut down by `leave-with-node`.

Volumes, with real pools over files: a program that tries to open the volume of another machine by its
link, its device and its name, and a QEMU whose volume is deleted and its number given to a new one.
Since Landlock 5 (Linux 6.10) what a program asks of a device is controlled too, and what volumes need is allowed. That runs on the
kernel of Debian 13 (6.12), with its QEMU 10.0 and its LVM: `.github/workflows/pools.yml`.
