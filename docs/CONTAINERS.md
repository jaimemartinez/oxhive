# Containers

`oxhive-box` runs Linux containers beside the machines: whole systems (Debian, Ubuntu, Alpine…) and
applications published as OCI images. For whoever uses them, a container is one more thing in the list,
with the same permissions, tasks, audit log, networks and backups as a machine.

It works only on Linux with systemd and version 2 of the control groups. Elsewhere it says so, and
everything else works.

## To begin

Containers come turned off: `oxhive-box` is a service of root, and a node with only machines should not carry it. "New container…" in the page turns it on the first
time, for an administrator of the whole node ([how](SETUP.md#networks-and-containers)). `/usr/lib/oxhive/oxhive-box check`, in a terminal of the node, says whether something is missing.

## What others get wrong, and what this does

| Elsewhere | Here |
|---|---|
| A container may be privileged, or stops being unprivileged with a click | There is no such option. Root inside is a user of the node that owns nothing, and another one in each container |
| Host folders are mounted inside, and permissions break or open too much | Only volumes, which are disks of their own. There is no way to give it a folder of the node |
| Published ports are open to the whole network | They are for the node itself until "Everybody" is chosen |
| Containers behind NAT see each other and the node | They only reach out. What has to talk goes in a network, with its firewall groups |
| The data of an application disappears with the container, because nobody said it had to be kept | The folders that the image declares as data are offered as volumes when it is created |
| One container fills the drive and the others lose data | Each has a disk with a size. If the drive of the node runs out, containers wait and go on by themselves |
| A container may open a socket of any protocol that the kernel has, and most of them nobody uses | TCP, UDP and `ping`, with IPv4 and IPv6. More, only if somebody chooses it |
| One container uses up all the connections that the node can follow | Each has [a limit](NETWORKS.md#how-many-connections-each-card-may-have) |
| Secrets are seen in the settings, the logs and the list of processes | A secret is written once and never shown. Backups do not have it |
| An image layer can write outside through a link | Images are unpacked by a process without privileges that sees nothing but the disk of that container |

## How it is made

```
 oxhive-vm (no privileges)          who may do what, networks, when they start, backups
      │  /run/oxhive-box/vm.sock    closed questions; the kernel says who asks
 oxhive-box serve (root)            disks, limits, the filter of NAT, runc
      ├─ fetch   (nobody)           talks to the registry
      ├─ unpack  (nobody, locked)   opens the image in the disk of the container
      └─ keep    (one each)         stays with the container: its output and how it ended
             └─ runc → the container
```

**The runtime is `runc`**, the program of the distribution. Entering namespaces safely is where the
serious bugs of containers have been, and the distribution corrects them for everybody. A runtime of our
own would have to find them again. What is ours is what surrounds it: the configuration it receives, which has no choices
that weaken it, the disks, the images and the way back after a failure. Keep `runc` up to date.

**What it may ask of the kernel** is a list of system calls, and everything else is refused. Of the network a container has TCP, UDP and the
question of `ping`, with IPv4 and IPv6, besides what stays inside it. SCTP, MPTCP, DCCP, UDP-Lite and raw sockets are refused: each one is
another part of the kernel within reach, and databases, web servers and names use none of them. A program that tries MPTCP or SCTP first is told
that the system does not have it, and goes on with TCP. Programs of 32 bits do not run on x86, because they open every socket with one call
that cannot be looked at. **Protocols: Any** in the settings gives all of that back, from the next start. Only who may change every container
of the node chooses it. The containers made before there was a choice have **Any** until somebody changes it, so that nothing of
them stops working, and it is best to change it.

Going back to an earlier version loses this choice and the limit of connections, and nothing else: they are written where that version does not look.

**Images for programs of 32 bits.** On Intel and AMD a node also runs images for `linux/386`, by itself and at full speed: *Platform* is chosen when an
image is downloaded, and only a kernel without them (`ia32_emulation=0`) is told apart. Its container needs **Protocols: Any**, so *New container* gives it that and
says what it opens. With the other one it is refused, because it would start and have no network. The same name for two platforms is two
images, and neither replaces the other. Asked for by name and nothing else, that of the node comes first. What says so is kept with the container and goes in
its backups: a node that cannot run it refuses it, and so does one with a version from before this. For something of 32 bits that needs its own system, make a machine of 32 bits.

### Images for ARM

On a node with Intel or AMD, *Platform* also has `linux/arm64`, `linux/arm/v7` and `linux/arm/v6`. The programs of such an image are translated one by one by QEMU:
compiling C++ was 9 times slower than in an image for the node, a long sum 12, installing packages 3.5, and starting 300 small programs 28. Starting the container and its drive were the same. Choose the image for the node when there is one for both. The drive and the network are not translated.

It needs Linux 6.7 or later, which that of Debian 13 is, and the package `qemu-user-static` (or `qemu-user` where it needs no libraries). The dialog says what is missing.

**Who translates is told only inside the container.** Elsewhere one container with privileges registers it for the whole node, and from then on every program of the
node may end in it. Here:

- Each container has its own list of who runs what, tied to its users, and dies with it. That of the node is not touched.
- `oxhive-box` writes it before the first program starts, in the namespaces of the container and without following any link of the image. Then the place is covered: nothing inside
  can read it or change it.
- The kernel keeps QEMU open from the node. Its file is not in the disk of the container, and the image cannot put another in its place.
- QEMU is one more process of the container, with its user, its limits, its AppArmor profile and no privileges. What the program for ARM asks of the kernel, QEMU asks for it.
  So the list of calls that counts is that of 64 bits of the node, and the one of 32 bits is not opened, not even for `linux/arm/v7`: the container has fewer calls than one for `linux/386`, and *Protocols* does
  not have to be **Any**.
- An error of QEMU gives whoever uses it what that container already had. It is not a wall, and nothing here counts on it as one.

Not possible in them: debuggers (`gdb`, `strace`), programs that ask for calls that QEMU does not know, and programs that change user by their file (`sudo`), as in any
container. Its memory is that of the program and that of what QEMU has translated.

On a node with an ARM processor, `linux/arm64` is its own platform. Those of 32 bits run by themselves if its processor can: the node tries it with a small program. Those for Intel and AMD are not
translated there yet.

**They outlive us.** Each container is in a control group of systemd, with a small process that keeps its
output and the code it ends with. If `oxhive-box` dies or is upgraded, it finds them again; if the small one
dies, it gets another. What was halfway, such as an image being unpacked, is taken away when starting again.

**Stopping is never refused.** One that ends at once and is started again and again is almost always "starting", and
that is when somebody wants to stop it. The order waits for what is being done, or cancels the start that was
going to come, and it is not started again by itself afterwards. A forced stop also cuts short an orderly one
that is waiting for its programs.

**The automatic start** has an order and a wait after each, as with machines, and is changed in the settings of the container.
Containers have a queue of their own: the order of one is only against that of the other containers, and they do not wait for the machines.

**The disk** of each container is a file with its own ext4, so its size holds and a backup is of one instant.
It is mounted with the users shifted, without devices and without programs that change user. A backup of a
running container reads the contents of the moment it began, volumes included, while it goes on: only its writes wait,
while that moment is marked in all its disks. If it writes more meanwhile than there is room to set aside, the
backup is the one that fails.

**Images** are checked against their checksum when they arrive and again each time they are unpacked, with
limits for sizes and entries. Nothing is downloaded unless somebody asks for it, and a download that is cut goes on
where it was. Those of systems come from `images.linuxcontainers.org`, whose list arrives over HTTPS: its
signature is not checked.

## What keeps them apart

- Its own user, process, network, mount, IPC, name and control group namespaces, always.
- Limits of processor, memory (without swap), processes, disk and open files. What a program writes waits in memory until
  the drive has it, and that counts as memory of the container. So that one that writes fast is not ended for it, the
  program waits for the drive in time. How much may wait is what the kernel lets, `vm.dirty_ratio`, a fifth of the memory of the
  container unless somebody changed it, for all its disks together. Oxhive makes the kernel hold back each disk by that part, and
  never by more than a quarter. It is not said in bytes: the kernel would take them as a part of the memory of the node, and a container with little
  memory would write a hundred times slower than the drive.
  This needs the files of the disks to be written directly, without being kept once more in the memory of the node. Oxhive opens
  them so also on drives with sectors of 4 KiB. Where the file system does not allow it, *Container images* and the
  dialog of a new container say so: there, one with less than 512 MiB that writes fast can still be ended for lack of memory. The
  module tries it when it starts, with a file of its own. On btrfs the files of the disks keep their checksums, which notice damage
  in the drive.
  Writing 256 MiB in a machine with 3 GiB of memory and the kernel of Debian 13, whose drive writes about 220 MiB/s, a container with 16 MiB
  writes about 120 MiB/s, and one with 64 or 128 MiB between 130 and 330. One with 512 MiB writes 1 GiB at about 170. On btrfs nobody is ended either:
  without this, that kernel ends there those that write fast with up to 128 MiB, and with 512 MiB in a node with 11 GiB.
- A list of the system calls that are allowed. Applications cannot gain privileges at all. Systems keep the calls
  that their services need, such as mounting inside themselves.
- `/proc` and `/sys` without what tells about the node or changes it, and no devices.
- No permission to change its own network: neither its address nor its card.

Whose a backup is does not depend on that number, because several nodes may share a repository and all of them begin at
the same one: each container has an identity of its own, which its backups carry. The rules that delete old backups only
touch those with it, and a copy or a restored container has another. Containers follow the general rule: how many are
kept, for how long nobody can delete them, and every how many hours one is made. They cannot have a rule of their own
yet, and their backups are not searched for signs of an attack.

[Tags](ACCESS.md#tags) give access to containers and count them, and their volumes, in [projects](ACCESS.md#projects). A copy and a
restored backup bring theirs, which give nothing until an administrator accepts them. Whoever creates a container needs the whole node.

Machines and containers share the lists of what each user may reach, but never a number: those of containers begin
where those of machines end, and the door checks that the number is of the kind that the route is for. A number is not
given twice, not even if the module loses its folder: the server remembers the last one.

A container shares the kernel of the node, and a machine does not. For something that you do not trust at all, use a machine.

## Networks

- **NAT**: it reaches out with the address of the node, and only its published ports get in.
- **A network of Oxhive**: the same switch, groups and rules as the machines ([NETWORKS.md](NETWORKS.md)).
  It has what a machine would be given there: address, router, names (`web.lan.internal`) and IPv6. Nobody asks
  for them from inside: `oxhive-net` says them when it starts, so any image works, also one without a DHCP client.
  Where nobody gives addresses, write it. Its IPv6 is always the one that comes from its card.
- **Not connected**.

**A volume grows while its container runs**, without copying anything. Volumes always live in the folder of the module, as a file with a file
system each; not on LVM nor ZFS. The file grows first, then the device, and at the end the kernel makes the file
system larger, with each step in its journal. `oxhive-box` does it because the file, the device and the mount are only of root: neither the server nor
the container can touch them. What the volume says of its size changes at the very end. If the service is cut before the file system began, starting
again takes it back to the old size. If it had begun it cannot go back, because one that is mounted does not shrink, so it is finished.
In both cases it opens, with everything that was in it. Not while it is being backed up.

A tool that was working when the service was cut goes on by itself. The service waits for it up to 5 seconds when it starts. A volume that takes
longer is put right when the tool ends, and meanwhile everything else is answered.

## Backups, snapshots and copies

Backups go to the same repository as those of the machines, with the same schedule and the same second copy. Restoring always makes
a new container. Its secrets have to be written again, and it does not start until then.

A restored container, as a restored [machine](PROTECTION.md), is in the groups of the firewall where the original was if three things are true:

| What has to be true | Why |
|---|---|
| Whoever restores it may change the networks and the firewall | Whoever may only restore would get what the rules allow to a group |
| The original is no longer on this node | Beside it, the new one is a copy to look at |
| This node wrote down in which groups the original was, when it was deleted | Whoever can write in the repository of backups could write any group in a backup |

What counts is where it was when it was deleted, which may not be where it was when it was copied. It counts once: a second one from the
same backup is another copy, and is only offered to go there. A group that no longer exists is named and not made again, as when a machine
[comes from another node](MIGRATION.md). If the network module does not answer when the original is deleted, nothing is written down. If it does
not answer when it is restored, it is tried again until it does.

When one of the three is missing, the container is in none, so no rule lets anybody reach it. The task says why, and *Networks* offers
**Put it back…** and **Leave it out**, with the groups that the node wrote down or else those that the backup says. If neither says it, as
with a backup of an earlier version, the task, the page of the container and *Networks* say that it is not known.

A snapshot is of the disk of the container and not of its volumes: going back to one must not undo the data.
It is a copy, so it takes what the disk takes, except on drives that can share it (Btrfs, XFS).

### A restored container and its original

A container with a fixed address says at its start that the address is its own. If its original ran on another node, that one would stop being
found. So when one with a fixed address is restored, all the paired nodes are asked whether they have the original:

| The original | The restored container |
|---|---|
| Was deleted on this node, or no node has it | Is on its networks from its first start |
| Is on this node | Is on its networks, but does not start while the original has the address |
| Is on another node | Starts without its networks until a person connects it |
| May be on a node that does not answer | The same, and its page names that node |

Without its networks it still has the card of NAT, if it had one. Its page says why, and **Connect to its networks…** ends it: a container that
runs is stopped and started again. A container without a fixed address gets a free one and needs none of this.

## What the alerts watch

A container that falls and nobody starts again, one that does not stay up, one whose disk or one of its volumes is almost
full and, with automatic backups on, one without a recent backup. The rules are in the
[README of oxhive-watch](../crates/oxhive-watch/README.md#alerts). The disk and the volumes are measured from outside every ten seconds, while
the container runs. Of one that is stopped, or with a module older than this server, the page says that it is not known.

## Limits that are known

- The memory that `free` shows inside is that of the node, though it can use only its own.
- NAT is only IPv4. A container that needs IPv6 goes in a network that has it.
- One with NAT and a network with names asks both servers for each name. If that of the NAT says first that a name
  of the network does not exist, some programs believe it.
- A firewall that drops forwarded traffic by default, such as those of Docker or ufw, also stops the NAT of these containers.
- A volume is of one container. It can grow and never shrink, and only an administrator of the whole node can do it: volumes are in no
  project, so no quota of a project counts them.
- A container does not move to another node, nor does it start elsewhere if its node fails. Emptying a node for
  maintenance says which ones stay, and leaves them running.
- Each container has a process that stays with it, `oxhive-box keep`, which keeps what it writes and how it ends. If that process ends alone,
  `oxhive-box` notices within seconds and gives it another one, and the container is not touched. What waited in its pipe is kept: only what the process had in its hands
  at that moment can be missing. How the container ends is not known then, because only the first one could know it, and its page says so.
  If `oxhive-box` was closed at that moment, one that writes much waits until it is back.
- The console of a system is held by that process and by `oxhive-box`. If both end at once, the system goes on, but its console is lost until
  it starts again, and it waits a second for each thing it wants to say there. Its page says it.
- They do not move between nodes yet, and high availability does not start them on another one: back up on one and restore on the other.
- The automatic tests of backups are for machines.
- Whoever can write in the backup repository decides what is in a restored disk. It is checked before mounting it, but
  a file system made to attack the kernel is outside what that check can promise. Encrypt the repository if it is not on a drive of yours.
  It can also carry the identity of a container that was deleted here. Restoring it puts what it brings in the groups of that one.
