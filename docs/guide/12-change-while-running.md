# Change it while it runs

[Español](es/12-change-while-running.md)

At the end of this chapter you will be able to give a machine more processors, memory, disks and network cards without switching it off. You will also know,
before pressing **Save**, what changes now and what waits. Before it, read [Machines](10-machines.md).

The case of this chapter was done with an Ubuntu 24.04, and the answers shown are its own. What is said of Windows, of a system that refuses to let go, of a card that changes network and of what confinement does not allow comes from the
program and its documents.

## Three kinds of change

![A disc or a port change now. Memory, or taking something out, needs the system. Fewer processors and the firmware wait](img/12-now-or-later.svg)

A machine that runs is a computer that is on. Some things can be connected to it, others need the help of the system inside, and others are only read when it starts.

You do not have to remember which is which. The page asks the node while you write, and shows two lists: **Now** and **From its next start**, with the reason beside
each thing that waits.

> **Careful.** "Its next start" is one from the page: **Restart**, or **Shut down** and **Start**. If the system restarts by itself, or you restart it from inside, the changes go
> on waiting.

## A real case: the shop grows

The machine `web` has 1 core and 768 MiB, and a sale is coming. Ana wants 2 cores and 1 GiB, one more published port, and a disk for the photographs. The shop
must not close.

### More processors and memory

1. In the page of the machine, in **Hardware**, press **Edit…**.
2. Write 2 in **Processor** and 1 in **Memory**. In **Published ports** write `2222:22, 8088:80`.
3. Look at the foot of the dialog before you save.

![At the foot of the settings, two lists: what changes now, and what waits for the next start with its reason](img/12-settings.png)

In the picture, **Boot first from** was changed too, to show something that waits. Ana leaves it as it was.

4. Press **Save**. The task says what was done and what waits:

```text
Now: 2 cores instead of 1 (without the guest agent, they may have to be turned on inside); 1 GiB of memory instead of 768 MiB (without the guest agent, it may have to be turned on inside); other published ports in network card 1
```

It took 2 seconds. Now look inside the machine:

```sh
nproc
free -m
```

The memory was there at once. The new processor was not, because that Ubuntu had no guest agent yet: `nproc` still said 1. It was connected and off. This turns it on:

```sh
echo 1 | sudo tee /sys/devices/system/cpu/cpu1/online
```

With the [guest agent](10-machines.md#the-guest-agent) installed, the node does it. Later we went from 2 cores to 4, and `nproc` said 4 without touching anything.

### A disk for the photographs

1. In **Disks**, press **Add…**. Write 2 GiB and leave **VirtIO, fastest**.
2. Inside the machine, look for it by the number that the page gives it, and not by its letter:

```sh
ls -l /dev/disk/by-id/
```

```text
…
virtio-disk1 -> ../../vdc
```

It is disk 1 in the page and `virtio-disk1` inside. The letter was `vdc`, and not `vdb`, because this machine has one more small disk with its initial configuration. Letters depend on the order. The name with the
number does not. You do not have to write it: in the menu of the disk, **Copy /dev/disk/by-id/virtio-disk1** copies it.

3. Give it a file system and use it. The first command erases that disk, so look twice at the name:

```sh
sudo mkfs.ext4 /dev/disk/by-id/virtio-disk1
sudo mkdir -p /srv/data
sudo mount /dev/disk/by-id/virtio-disk1 /srv/data
```

To have it there after each start, add this line to `/etc/fstab`:

```text
/dev/disk/by-id/virtio-disk1  /srv/data  ext4  defaults,nofail  0  2
```

### It was too small

In the menu of the disk choose **Grow…** and write the new size. The disk grows at once, and the file system inside does not know it yet. In Linux, with ext4 on the whole disk:

```sh
sudo resize2fs /dev/disk/by-id/virtio-disk1
df -h /srv/data
```

From 3 to 4 GiB, with the disk in use, both steps took less than 2 seconds.

You do not have to know this by heart. Once the disk is larger, the page shows the lines for the system of the machine, with **Copy** beside them. For the disk of the system in Linux they find the partition and grow it before its file system, which is what is missing when only the last step is done. For Windows they are two lines of PowerShell.

A disk grows and never shrinks. To have a smaller one, add another, copy the files and delete the large one.

## Memory, in more detail

![Of a machine that started with 2 GiB, those are not taken back. What is given later can return, up to 10 GiB in all](img/12-room.svg)

A machine starts with room to grow. It can be given up to four times the memory that it started with, or 8 GiB more if that is a larger figure, and never more than the node has. That room is only a promise: it takes nothing from the
other machines until you give it.

Memory that was given later can be taken back. Memory that it started with cannot, until it starts again.

It depends on its system. Linux can do it since version 5.8. If the system takes nothing in 10 seconds, the node withdraws the offer, the task says it, and the change waits for the next start. If it
takes only a part, the page shows how much it has.

Some systems take the memory and leave it off, as Debian 12 does. With the guest agent the node turns it on. Without it nobody can tell from outside: look inside with `free -m`. If the memory is not there, this turns it on:

```sh
for f in /sys/devices/system/memory/memory*/state; do grep -q offline $f && echo online | sudo tee $f; done
```

Going back from 1 GiB to 768 MiB took 11 seconds in our machine. A system may keep a part that it cannot empty: of 512 MiB, up to 112 in those that we tried. Rocky Linux 8 and AlmaLinux 8 give nothing back, and the change waits for the next start. Up to 16 MiB of them are not counted as missing.

On a node that is set never to promise more memory than it has (`vm.overcommit_memory=2`), machines start without that room. There, more memory waits for the next start.

Processors work in the same way, with two differences: the room is four times those that it started with, or 8 if that is more, and they are never taken away while it runs.

## Taking something out

![The node asks the system to let go of disk 1, the system answers, and only then is the disk out](img/12-let-go.svg)

Nobody pulls a drive out of a computer that is writing on it. Here it is the same. The node asks the system to let go of the disk or the card, and it is out only when the system has done it.

### Detach a disk

1. Unmount it inside the machine: `sudo umount /srv/data`. In Windows, put it **Offline** in **Disk Management**.
2. In the menu of the disk, choose **Detach…**.

If you forget the first step and the machine has the guest agent, it is refused:

```text
Its system is using it in /srv/data. What it has not written yet would be lost: unmount it there first
```

The dialog then offers **Detach it anyway, and lose what is not written**. Without the agent nobody can know whether the disk is in use, and Linux lets go of a mounted disk without a word. That is a good reason to
install the agent.

A few agents, such as that of Gentoo, do not say on which disk each thing is. Then it is refused too, because it is not known:

```text
Its guest agent does not say on which disk it has /srv/data, so it is not known whether this one is in use. What it has not written yet would be lost: make sure inside that it is not there
```

Look inside with `lsblk`. If the disk is not mounted, the box of the dialog is safe. The agent does not tell either if a disk is used as swap, by a volume group, by ZFS or by a database that writes on it directly. Stop those first.

A machine that runs lets go of the VirtIO disks and the cards that were added after it was made. What it was made with stays while it runs, and SATA disks too: for those, shut it down. It is on purpose: what can be
pulled out is a door more between the machine and the node, and a new machine has none open. The menu says so before you try.

### Detached disks

A detached disk is not deleted. It stays in the page of its machine, under **Detached disks**, with its size and since when. From its menu:

- **Attach to web** puts it back, with everything that it had.
- **Attach to another…** gives it to another machine of the same node. It is not copied: the file changes owner. In our node it took 4 seconds.
- **Delete…** deletes it for good.

It still takes space, and nothing deletes it by itself. It is in no backup and in no copy. While a machine has detached disks it cannot be deleted, moved to another node, nor protected by high
availability.

This is the simplest way to take a large amount of data from one machine to another.

## Network cards

In **Edit…**, **Add card** connects a new one, and **Remove** takes one out. Inside, the new one appears a second later:

```sh
ip -br link
```

```text
eth0             UP             52:54:00:00:00:65 <BROADCAST,MULTICAST,UP,LOWER_UP>
enp3s0           DOWN           52:54:00:10:00:65 <BROADCAST,MULTICAST>
```

It is there, and it is down until the system inside is told to use it. That is done in the machine, as with a real card.

| Change | While it runs | What it cuts |
|---|---|---|
| Published ports of a NAT card | Now | Nothing |
| Addresses and rules of a card in the same network | Now | Nothing |
| A new card | Now | Nothing |
| The same card to another network | Now, if its system agrees. A card that it was made with, at its next start | What was using it |
| Taking a card out | The same | What was using it |
| A card that is [not VirtIO](10-machines.md#network-cards): adding it, taking it out, another network. Changing the model of any card | With the machine off | |

There is one exception. A [confined](../CONFINEMENT.md) machine, which is the normal case, only gets permission for NAT and for the ports of the node when it starts. If it did not have a NAT card then, one given later waits for the next
start. The same happens with new published ports if the Linux of the node is 6.7 or later. The dialog says it before you save.

## The disc

In **Hardware**, **Insert…** or **Change or eject…**. The new one is opened before the old one is taken out, so a mistake does not leave you without either.

If the system is reading the disc, it is asked to let it go. In our Ubuntu it did, although the disc was mounted, and unmounted it. If the system refuses, the page says so and offers **Take it out anyway**. The program that was reading
fails, and the disks are not touched.

## Changes that wait

When something waits, the page of the machine says what, with two buttons: **Restart now…** and **Forget the change**. You can also leave it there, and it will be used the next time that you start the machine.

For example, going from 4 cores and 768 MiB down to 1 core and 512 MiB:

```text
From its next start: 1 core instead of 4; 512 MiB of memory instead of 768 MiB
```

After **Restart** the machine had 1 core and 512 MiB, and nothing was waiting.

## What goes wrong

**Not changed: … What is left waits for its next start.** Several things were changed and one could not be. The others are done. The text says which one failed and why. Correct it, or press **Forget the change**.

**Host port … is in use: choose another one.** Another machine, or a program of the node, has that port. It is said before anything is saved, so nothing has changed and nothing waits.

**Its system has not let go of it yet, so it is still connected.** After 10 seconds without an answer the node stops waiting. It happens with a system that is still starting, or that does not know how to do it. The disk or the card is still
there and works. If the system lets go later, or restarts, it is taken out then. The page shows it meanwhile, with **Try again**, and the machine cannot move to another node.

**Its system uses 1 of its 2 cores. Turn on the others inside it, or restart it.** The new processors are connected and off. See [above](#more-processors-and-memory), and install the guest agent.

**Its system uses 2 GiB of the 2.5 GiB of memory that it was given.** The rest is there and off, or it did not take it. See [above](#memory-in-more-detail). Restarting it from the page finishes it.

**Its system does not take more memory while it runs. Linux can since 5.8, if it has the virtio_mem driver.** Restart it from the page and it will have the memory.

**A system of 32 bits only takes memory when it starts.** None has the driver. The change waits: restart it from the page.

**Its system is using that memory and does not give it back.** You asked for less, and it needs it. Close something inside and try again, or restart it from the page.

**There is not enough free memory on this node.** Shut another machine down, or give less.

**Until it starts again it can have 8.75 GiB at most.** It is the room that it started with. Restart it with the new figure.

**A SATA disk can only be connected with the machine off: shut it down, or connect it as VirtIO.** Choose VirtIO, if its system has the driver.

**The first disk, which usually has the system, can only be taken out with the machine off: shut it down first.** It is what it says.

**It is there since the machine was made, and what was there only comes out with the machine off.** Shut it down, take it out, and start it. If you need to take a disk or a card out often, add it after making the machine.

**It is paused, and its system has to take part.** Press **Resume** first.

**It was started by an earlier version of Oxhive. Shut it down and start it once, and then this can change while it runs.** Once is enough.

**Other nodes may start this machine, which is protected by high availability, with the disks it has: remove its protection first.** The other nodes have a copy of its settings, and the disks must not differ. [High
availability](62-high-availability.md) says how to do it safely.

**At most 5 disks.** Detached ones do not count. Grow one, or put the data in a [folder of the node](17-folders-of-the-node.md).

## Try it

**1.** A machine started with 2 GiB. You give it 6 while it runs. Can you go back to 3? And to 1?

<details><summary>Answer</summary>

To 3, yes, now, if its system gives back 3 of the 4 GiB that came later. To 1, not while it runs: it started with 2, and those are not taken back. The page says that the change waits for its next start.

</details>

**2.** Add a disk of 1 GiB to a Linux, put a file in it, detach it, and attach it to another machine. Is the file there?

<details><summary>Answer</summary>

Yes. Unmount it before detaching. In the other machine it has the number that is free there, so look at `/dev/disk/by-id/` again. You do not have to create the file system again, only mount it. If you run `mkfs`, you erase the file.

</details>

**3.** Change the firmware of a machine that runs, save, and restart it from inside its system. Look at its page. What happened?

<details><summary>Answer</summary>

Nothing. The page still says that the change waits. Press **Forget the change**: with the other firmware that disk would probably not start.

</details>

## Every function

| Function | Where | What it is for, and its limits | Who may use it |
|---|---|---|---|
| **Edit…** | **Hardware** | All the settings. The lists **Now** and **From its next start** are at the foot | Administrator of the machine |
| **Restart now…**, **Forget the change** | Top of the page of the machine, when something waits | Use it now, or leave things as they are | Operator; administrator of the machine |
| **Insert…**, **Change or eject…** | **Hardware** | The disc, with **Take it out anyway** once it has refused | Administrator of the machine |
| **Add…** | **Disks** | From 1 to 16384 GiB. VirtIO while it runs, SATA with it off. Up to 5 | Administrator of the machine |
| **Grow…** | Menu of a disk | Only to a larger size | Administrator of the machine |
| **Move…** | Menu of a disk | To another [location](21-locations.md) | Administrator of the machine |
| **Detach…** | Menu of a disk | While it runs, only the VirtIO ones that were added later | Administrator of the machine |
| **Attach to …**, **Attach to another…**, **Delete…** | Menu of a detached disk | The other machine has to be of the same node | Administrator of both machines |
| **Add card**, **Remove** | **Network**, in **Edit…** | Up to 8 cards | Administrator of the machine |
| **Try again** | Top of the page, after a refusal | Ask the system again to let go of a disk | Administrator of the machine |

For programs:

| Call | |
|---|---|
| `POST /vms/{id}/changes/check` | What would change now and what would wait, with the reasons. It changes nothing |
| `PUT /vms/{id}?at=now` | Change what can be changed, and leave the rest waiting |
| `PUT /vms/{id}?at=next-start` | Leave all of it waiting. With the settings of now, forget what was waiting |
| `PUT /vms/{id}/disc` | Change the disc, or `null` to take it out |
| `POST /vms/{id}/disks`, `POST /vms/{id}/disks/{index}/resize` | Add a disk, or grow it |
| `POST /vms/{id}/disks/{index}/move`, `POST /vms/{id}/move/cancel` | Move a disk to another location, or stop doing it |
| `POST /vms/{id}/disks/{index}/detach` | Take it out. With `sure`, even if it is in use or that is not known |
| `POST /vms/{id}/detached/{index}/attach`, `DELETE /vms/{id}/detached/{index}` | Attach it, here or in another machine, or delete it |

The `index` of a disk is its number in the page, which does not change when another disk goes.

## To know more

- [Changing a machine while it runs](../RUNNING.md): how it is done inside, and what was tried when the server dies in the middle.
- [Priorities, guarantees and limits](13-priorities-and-limits.md) also change at once, and are the next chapter.
- [Machines for ARM](../ARM.md) only change their disc while they run.
