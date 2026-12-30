# Machines

[Español](es/10-machines.md)

At the end of this chapter you will understand every part of a machine, choose each one with a reason, and switch a machine on and
off without losing anything. You need a node and, if possible, the machine that you made in [The first machine](02-first-machine.md).

The life of a machine, its settings, the agent and **Release unused space** were tried with an Ubuntu 24.04. So were a full drive, a drive that gives errors, and changing the firmware, Secure Boot and TPM. The automatic
start was tried by cutting the power of a virtual server.

## What a machine is made of

A machine is a list of settings and some disks. From that list the node builds a computer each time that you start it. The system
inside believes that its parts are real.

![A machine has a processor, firmware, disks, networks, a screen, a CD drive, a text console and a line for its agent](img/10-parts.svg)

Two of these parts are not in a real computer:

- The **text console** shows the messages of the system as text. [The screen and the keyboard](14-screen-and-keyboard.md) explains it.
- The line of the **guest agent** lets the node and the system inside speak to each other. It is explained [below](#the-guest-agent).

A machine has a **name**, that you may change, and a **number**, that stays with it. The first machine of a node is 100, and each new one takes the
lowest that is free.

> **Careful.** When a machine is deleted, its number is free again. If you write programs, do not use the number alone to know which machine it is.

## The life of a machine

![Start and Shut down go between off and running, Pause and Resume between running and paused, Suspend and Resume between running and suspended, Force stop cuts](img/10-life.svg)

| Button | What it does | What is lost |
|---|---|---|
| **Start** | The node builds the machine and its firmware looks for a system | Nothing |
| **Shut down** | It asks the system to close its programs and end. It waits 60 seconds | Nothing |
| **Restart** | The same, up to 120 seconds, and then starts it from here with the settings that were waiting | Nothing |
| **Pause** | Its processors stop. Its memory stays in the node, in use | Nothing, but the clients of the machine stop getting answers |
| **Resume** | It goes on where it was. With the guest agent, its clock is put right | Nothing |
| **Suspend…** | Its memory is written to the drive of the node, and it goes off. **Resume** takes it on from there, also after restarting the node | Nothing, but its connections will probably have closed |
| **Reset…** | It is the button of a real computer. The system does not know that it is coming | What was not written on the disk |
| **Force stop…** | It is pulling the plug | What was not written on the disk |

The first ones are for every day. The last two are for a system that no longer answers.

**Pause** does not free any memory. To give memory back to the node, shut the machine down, or [suspend it](25-suspend-and-memory.md) if you want to find it as it was.

### Why a machine does not shut down

**Shut down** is a question, not an order. If the guest agent answers, Oxhive asks it. If not, it presses the power button of the machine. A system
may ignore that button: an installer does, and so does a desktop that shows a question to nobody.

After 60 seconds the task ends with **The guest did not shut down within 60 s; you can force it to stop**. The machine goes on running. Look at its
screen first: perhaps it is installing updates. If it is really stuck, use **Force stop…**.

### Restart from here or from inside

They are not the same. When the system restarts by itself, the computer that the node built is still the same one. With **Restart** in the page, the
node builds it again. Changes that wait for the next start need the second.

## Create one, with a reason for each choice

In this example, Ana needs a machine for the web page of a small shop.

Press **New machine…**. The dialog has a few fields, and the rest is in **More settings**. The line beside **More settings** always says what is chosen
there.

1. **Install from**. Choose an installation disc that is in the node, a template, or **A disc on this computer…** to upload one now. If you choose a template, the rest of the
   fields are not needed: see [Templates](11-templates-and-cloud-init.md).
2. **Name**. Letters, digits, dot, hyphen and underscore, up to 63. Ana writes `web`.
3. **System**. This is the choice that decides most. It proposes the size, the disk, the firmware and the screen that suit that system. Look at it even if the page has guessed it
   from the name of the disc.
4. **Processor** and **Memory**. Begin with little: 2 cores and 2 GiB are enough for a small web. [Later](12-change-while-running.md) you can give it more
   without switching it off.
5. **Disk**. Its size is a limit, not what it takes. A disk of 32 GiB with a system of 3 GiB takes about 3 GiB of the drive.
6. **Start it when it is created**, and **Create and start**.

You know that it went well when the page of the machine opens, its state is **Running** and its screen shows the installer.

> **Careful.** The space of a disk is not reserved. If the machines fill the drive, those that need to write are paused. Nothing in them is lost, but they stay paused until
> you make some room and press **Resume**.

### Linux for ARM

On a node with an Intel or AMD processor, **Install from** also has **Linux for ARM, made by Oxhive…**. It is Debian 13 or Ubuntu 24.04 with its programs for ARM. The kernel, the drives and the network
are of the kind of the node, and only the programs are translated. You choose its user and a password or an SSH key, and the first start makes the system by itself: it takes some minutes, it needs a
way to the Internet, and its console says how it goes.

Leave **With C and C++ compilers of the kind of this node** on if you are going to compile for ARM. It is what makes the most difference. With a disc for ARM everything is translated, also the drives: that way
is for systems that are not Linux, and for whoever needs the kernel for ARM. [How fast each one is, and what does not work](../ARM.md).

> **Careful.** Do not run something that you do not trust in a machine that is translated. That is one from a disc for another processor than the one of the node, and any
> machine of a node without KVM. The people who make QEMU [give no guarantee](https://www.qemu.org/docs/master/system/security.html) that a system stays inside when it runs that way. The confinement of
> Oxhive still holds the program of the machine, but it is one wall less. **Linux for ARM, made by Oxhive** is not one of them where the node has KVM: only its programs are translated, inside the machine.

### What each system gets

**System** is a list of more than sixty, in groups. Write a part of a name, such as `2022` or `free`, and choose with the arrows and `Enter`, or with the mouse. If the name of the disc says
which one it is, it is chosen already. These are some of them:

| System | Cores | Memory | Disk | Firmware | Video card | Network card |
|---|---|---|---|---|---|---|
| **Debian, without a desktop** | 2 | 2 GiB | 32 GiB, VirtIO | UEFI | VirtIO | VirtIO |
| **FreeBSD** | 2 | 2 GiB | 32 GiB, VirtIO | UEFI | VirtIO. Standard with Legacy BIOS | VirtIO |
| **Windows 11** | 4 | 8 GiB | 80 GiB, SATA | UEFI, with Secure Boot and TPM | Standard | Intel e1000e |
| **Windows Server 2025** | 4 | 8 GiB | 80 GiB, SATA | UEFI, with Secure Boot | Standard | Intel e1000e |
| **Windows 7** | 2 | 4 GiB | 64 GiB, SATA | Legacy BIOS | Standard | Intel e1000 |
| **Debian 12 and older, 32 bits** | 2 | 2 GiB | 32 GiB, VirtIO | Legacy BIOS | VirtIO | VirtIO |
| **Another, or not known** | 1 | 1 GiB | 16 GiB, SATA | Legacy BIOS | Standard | Intel e1000 |

[The whole table](../SYSTEMS.md) also says where each value comes from, and which systems we have tried. When we have not tried one, the dialog says so.

They are proposals. In a small node, the dialog proposes less. What you change stays, and **Back to what is recommended** undoes it.

**For a machine that exists**, **Edit…** has the same list in **System**, and **Use what is recommended for it** fills in the form. It leaves the disk and the firmware as they are, because
with others the system may not start. Nothing changes until you press **Save**. If a machine is far from what its system needs, one line on its page says it: **See what would change…** shows it before doing anything, and
**It is fine so** takes the line away.

### Systems of 32 bits

They run in an Oxhive of 64 bits, and as fast as the others. Four things are different:

- They start with **Legacy BIOS**, because the UEFI of a machine is of 64 bits. If the disc or its name says that it is of 32, the dialog chooses it and says why.
- Most of them cannot use much memory. Above 2.5 GiB a part may be lost, and the dialog says so.
- Their memory changes when they start, not while they run. Their systems have no driver for that.
- Choose the one that says **32 bits** in the list, such as **Windows 10, 32 bits**.

If your disc has a version of 64 bits too, that one is better: it is the one that still gets corrections.

## The parts, one by one

### Processor

You give **cores**. Each one is a thread of work for the processor of the node. A node of 8 cores can have machines that add up to 30, because they are rarely
busy at the same time. When they are, they share. [Priorities, guarantees and limits](13-priorities-and-limits.md) says who goes first.

Do not give one machine more cores than the node has: they would have to wait for each other. The dialog says how many there are, beside **Processor**, and it does not stop you.

#### Kind of processor

Servers of different years have processors that do not know the same things. A program looks at it once, when it starts, so a machine that is on can only move to a node whose processor knows all that the machine has seen.

That is why a new machine has **The best that all the nodes have**. You do not have to know which one it is: Oxhive asks each node, and under the choice it says in plain words what the machine goes without, and which node holds the others back. It is worked out again each time that the machine is switched on. With one node, it is that of its own processor.

| Choose | When |
|---|---|
| **The best that all the nodes have** | Almost always |
| **All that this node has** | The machine calculates a lot, uses something that the first choice leaves out, and does not have to move while it is on. The machines from before this could be chosen have it too |
| One of the list | Windows should always find the same one, even if the nodes change. It does not start on a node that cannot give it |

A change counts from the next time that the machine is switched off and on. Restarting its system is not enough.

> **Careful.** Windows notices another processor. It may ask to be activated again, and if its disk is encrypted with BitLocker it may ask for the recovery key. Have it at hand before you change this.

### Memory

Memory is shared out in another way. What a machine uses is not there for the others. Add up the memory of the machines that run at
once, leave some for the node, and buy for that figure.

### Firmware

The **firmware** is the first program that runs. It looks for a system in the disk, or in the disc, and starts it.

- **UEFI** is the one of today's computers. Choose it unless you have a reason.
- **Legacy BIOS** is for systems from before 2010 or so, and for disks that come from an old computer.

A disk that was installed with one usually does not start with the other. If an imported machine finds no system, change the firmware before
anything else.

With UEFI there are two protections. **Secure Boot** only starts systems with a known signature. **TPM 2.0** is a small safe for keys, and Windows 11 asks for it. After the
first start they are not changed in the settings but in **Firmware security…**, in the menu of the machine, because changing them has consequences: Secure Boot
forgets the order of start, and an encrypted disk may ask for its recovery key.

A new machine trusts the certificates of Microsoft of 2011 and those of 2023, which followed them. One made elsewhere, or restored from an old backup, may
trust only those of 2011, which expired in 2026. It goes on starting, but a disc or an update signed since then may not. Its page says so, and **Certificates of 2023** in **Firmware security…** adds
them. Oxhive never does it by itself: with BitLocker, suspend it first from inside, or have the recovery key at hand.

### Disks

A machine can have up to 5. **Connected as** says what the disk looks like from inside:

- **VirtIO** is made for virtual machines and is the fastest. Linux and BSD know it. Disks of this kind can be [added and taken out](12-change-while-running.md) while the machine
  runs.
- **SATA** is what real computers had. Every system knows it, also the installer of Windows.

**Location** says [where](21-locations.md) the file is kept. It appears when there is more than one place.

One disk for the system and another for the data is a good habit. The second can grow, move or go to another machine by itself.

### Network cards

A machine can have up to 8. Each one is connected to one thing:

| **Connection** | What it gives | When |
|---|---|---|
| **NAT** | The machine reaches the Internet. Nobody reaches the machine, except by a port that you publish | To install and to try |
| **Network** | A network of Oxhive, with its addresses and its rules | Machines that work together. [Networks of a node](41-networks-of-a-node.md) |
| **Bridge** | The network of your office or your house, as one more computer | It has to be made in the system of the node first |

**Network** and **Bridge** are only in the list if the node has them.

With NAT, a published port opens a way in. In the page of the machine, **Open a port…** asks for the port in the machine and proposes one of the node. The same is in its settings, in **Published ports**, where `2222:22` means that port 2222 of the node leads to port 22 of the machine. That port only listens inside the node
itself, in `127.0.0.1`. From the node:

```sh
ssh -p 2222 ana@127.0.0.1
```

**Card** says which one the system sees. The names are those of Proxmox VE and VMware:

| **Card** | For |
|---|---|
| **VirtIO, the fastest** | Linux and BSD. Windows, after installing its [driver](15-windows.md) |
| **Intel e1000e (82574L)** | Windows 8, Windows Server 2012 and newer, until they have the drivers of VirtIO |
| **Intel e1000 (82540EM, PRO/1000)** | Windows Vista and 7, Windows Server 2003 to 2008 R2, and an old Linux |
| **Realtek RTL8139** | Windows from 2000 to XP, DOS, and other old systems. 100 Mbit per second |
| **VMware vmxnet3** | A machine that comes from VMware and has its driver |

The system that you chose has decided it already. Change it only if the system finds no card at all. All but VirtIO are slower, and they are only added, changed or taken out with the machine off.
To the system another model is another card, so a fixed address may have to be written again inside. [How they differ](../NETWORKS.md#the-card-that-a-machine-sees), also in safety.

Each card has an address of its own, such as `56:6f:1c:0a:42:65`. It is seen in **Hardware** and does not change when the machine is restarted.

If a machine made with an older version shares its address with one of another node, the page says **have the same hardware address**. If the bridges of both reach the same network, give one of them another address:

**Hardware address (MAC)** gives a card another one: that of an old server, when a license or a reservation of your DHCP server goes by it. Only an administrator of the whole node sees the field.

1. With the machine off, open **Edit…** and write it in the card, as `00:50:56:12:34:56`. If the machine runs, the change waits for its next start.
2. Save, and start the machine.
3. Look inside whether it has its network. The system may take it for another card and lose what was set for the old one, such as a fixed address. Then write it again there. A machine made with [cloud-init](11-templates-and-cloud-init.md) is told by itself.

To undo it, choose **Use the one that Oxhive gives**. A copy of the machine always gets another address, and a backup keeps the one that there was.

It is refused if another machine or container of the node has that address, or the node itself, or a machine of another node in the same [network between nodes](42-networks-between-nodes.md). What is outside Oxhive is not known: two computers with the same address in one network cut each other off. The groups of a network between
nodes go by this address, so a card that changes it leaves its groups, and has to be put in them again.

### The disc

A machine has one drive for discs, with an ISO file or empty. In **Hardware**, **Insert…** or **Change or eject…** puts another one, also while it runs.

**Boot first from** says where the firmware looks first. **Disk** is right nearly always, also for an installation: an empty disk has no system, and the
firmware goes on to the disc. When the installation ends, the disk has one and the disc is no longer used. Choose **Installation disc** to repair a system that
is already installed, and put it back afterwards.

### Screen, pointer, clipboard and sound

[The screen and the keyboard](14-screen-and-keyboard.md) has them all.

### System inside

A machine whose **System** is a Windows is told that it runs in a virtual machine. It is for the processor of the machine to speak to Windows in the way that costs less. [Windows](15-windows.md) has the
figures.

Beside its name, in the menu and in the list, each machine has the mark of its system: the one that was chosen in **System** or, if it only says *Another Linux* or nothing, the one that its guest agent tells. Without knowing it, it is a screen.

## The guest agent

The **guest agent** is a small program inside the machine, `qemu-guest-agent`. Nothing needs it. With it, Oxhive can do these things better:

| | Without it | With it |
|---|---|---|
| **Shut down** | The power button, which a system may ignore | An order that the system understands |
| Addresses of the machine | Not known | In **Guest** and in the list of machines |
| Backups and snapshots | As after a power cut | With the files at rest |
| How full its disks are inside | Not known | In **Guest**, with an alert before one is full |
| New processors | Some systems leave them off | They are turned on |
| Taking out a disk | Nobody knows whether it is in use | Refused while it is in use |
| After a pause | The clock may be late | The clock is put right |
| **Release unused space** | It cannot be done | Deleted files give their space back to the drive |

In Debian and Ubuntu, inside the machine:

```sh
sudo apt install qemu-guest-agent
```

In Windows it comes with the [VirtIO disc](15-windows.md). A few seconds later the panel **Guest** of the machine shows the name of its system and its addresses, and
**Guest agent: Answering**. In our Ubuntu it was not necessary to restart anything.

> **Careful.** With **Install the QEMU guest agent** in the initial configuration of a cloud image, the system installs it in its first start. If that start is cut, or has
> no network, it is tried again in the next ones, up to ten. If **Guest** still says that it is not answering after some minutes and a restart, use the order above. Machines
> made with an earlier version only tried once.

The agent answers what the node asks. Whoever manages the node can already read the disks of the machine, so it gives them nothing new. What it says is text from the
machine, and Oxhive only shows it.

**Release unused space** is in the menu of the machine. When a file is deleted inside, the drive of the node does not know it. With this, the system says which parts are no longer
used and the disk file shrinks. In the machine of this chapter, newly installed in a disk of 8 GiB, the task ended with this:

```text
The guest released 5723 MiB
```

That is what the system reported as unused. What the file really gives back can be much less, because most of that space had never been written.

## Start with the node

When the node is switched on, its machines stay off unless you say otherwise. In **Settings…**, **Automatic start**, choose **Together with the node**.

- **Order** says which goes first: lowest first. Those with the same order start together. If one of them has a wait, the ones with a higher number of machine start after it.
  If the others need a machine, as a router or a domain controller, give the others a higher order, and a wait to that one.
- **Then wait** says how many seconds to wait after that one, before the next.

![The database starts, 30 seconds later the web, and 20 seconds later the mail](img/10-automatic-start.svg)

The wait is only time. Oxhive does not look whether the database answers. Give it the seconds that it usually needs, and some more.

If one fails to start, the next ones do not wait for it. It is tried again after 10, 30 and 60 seconds, because a network drive may be late after a power cut. Meanwhile its
state is **Waiting to start**, and **Cancel automatic start** in its menu leaves it off.

This happens once each time that the node is switched on. Restarting or updating Oxhive never starts a machine that you had switched off.

A protected machine of a cluster starts by the rules of [High availability](62-high-availability.md), and not by these.

## Find and arrange them

- **Tags** are words, up to 16 for each machine: `web`, `production`, `ana`. The filter of the list finds them. They can also decide [who sees what](50-people-and-roles.md).
- **Note** is up to 2000 characters for whoever comes after you: whom to ask, what it is for, what not to touch.
- Above the list, **With problems**, **On**, **Off** and **Templates** show only those. **Filter** looks in names, numbers, tags, states, networks, addresses and systems. With several words, all of them have to be there.
- Mark several in the list and a line appears with **Start**, **Shut down**, **Force stop…** and **Tags…** for all of them.

## Why it is off

The page of a machine that is off has no picture to show. It says instead why it is off, as far as it is known, when it was last seen on, and when its last backup was made.

| It says | It means |
|---|---|
| **Shut down** | Somebody asked for it here. Their name and the hour are below |
| **Stopped by force** | The same, with **Force stop…** |
| **It stopped by itself** | Nobody asked here. It was shut down from inside, or it failed |
| **It could not start** | The reason is below, and in [What goes wrong](#what-goes-wrong) |
| **It has never been started** | It is new |
| **It starts by itself soon** | It is in the queue of the automatic start |

## Delete it

**Delete…** is in the menu when the machine is off. It deletes its disks and its snapshots, and cannot be undone. The dialog says how many good backups it has, which stay. To confirm,
you type the name of the machine.

A template with linked machines is not deleted, nor is a machine with [detached disks](12-change-while-running.md#detached-disks). The page says it before anything is lost.

## What goes wrong

**The machine is already running**, **The machine is already stopped**. Somebody did it before you, or the page was old. Nothing else happened.

**Host port 2222 is in use.** Another machine, or a program of the node, has the port that this one publishes. Choose another number in **Published ports**.

**ISO … does not exist.** The disc in its drive has been deleted from **Images**. Choose another, or **None**.

**Another running machine has the same network address, …** Two machines came from the same copy. Shut one down, or restore it again with a new address.

**The settings that were waiting for this start cannot be used: …** Something changed since you wrote them, for example a disc that is gone. The machine did not start. Open its
settings, correct that and start it.

**QEMU exited on startup: …** The program of the machine refused to run, and its own words follow. Usually it is a file that cannot be opened or memory that is not there. [Find a
fault](80-find-a-fault.md) goes on from here.

**Secure Boot needs at least 128 MiB of memory: with less, its firmware stops the machine before it starts.** Give it more, or turn Secure Boot off.

**BdsDxe: No bootable option or device was found**, on the screen of the machine. It is the firmware that speaks: neither the disk nor the disc has a system that it can start. Look at three things: is there a disc
in the drive, is it for this kind of processor, and does the disk need the other firmware.

**Paused: there is no space left in the data folder for disk 0. Nothing was lost. Free some space there, or move the disk to another location, and then resume the machine.** Do what it
says. [Locations](21-locations.md) shows how to make room.

**Paused: the drive of disk 0, in the data folder, returned an error.** The state in the list is **Paused by an error**. Look at the
[drive](23-health-of-the-drives.md) and its cable. When it works, press **Force stop and start…**. **Resume** cannot be pressed, because the drive may have forgotten something that the system of the machine believes saved. What it was saving in the last moments may be lost, as in a power cut.

**Paused: disk 0 gave an error, and it is not known which one, because Oxhive was not listening at that moment.** Oxhive was starting again just then. Look at the space of that location and at its drive. If it was only full,
make room and press **Resume**: Oxhive looks at the drive first, and does not resume the machine if it seems that it failed. If it was the drive, or you do not know, press **Force stop and start…**, as above.

**This machine has detached disks, which would be deleted with it: attach them to another machine, or delete them first.** They are at the foot of **Disks**, in its page.

## Try it

**1.** A machine has not answered for ten minutes, and **Shut down** has just failed. What do you look at before **Force stop…**, and why?

<details><summary>Answer</summary>

Its screen. If it says that it is installing updates, or asks a question, the system is alive, and force would lose work. If the screen is black or does not change, and nothing moves in the charts of
processor and disk, force it. A modern system starts well after that, but the last seconds of work may be lost.

</details>

**2.** Three machines start with the node: `db` has order 10 and waits 30 seconds, `web` has order 20 and waits 0, `files` has order 10 and waits 0. Its number is 105 and that of `db` is 101. In
which order do they start, and does `web` wait for the database?

<details><summary>Answer</summary>

`db`, `files`, `web`. The first two have the same order, but `db` has a wait and 101 is lower than 105. After `db` there are 30 seconds of wait, so `files` starts later, and `web` right after it. `web` does come after the
wait, but Oxhive does not look whether the database answers.

</details>

**3.** Install the guest agent in a machine and look at the list of machines. What has changed? Shut it down from the page and look at how long it takes.

<details><summary>Answer</summary>

If the window is wide, the list has an address for it, and you can write that address in **Filter** to find it. The panel **Guest** in its page has the name of the system. The shutdown no longer
depends on what the system does with the power button.

</details>

## Every function

| Function | Where | What it is for | Who may use it |
|---|---|---|---|
| **New machine…** | **Overview**, and each node | Create one | Administrator of everything, or whoever may create in a [project](51-projects.md) |
| **Start**, **Shut down**, **Restart**, **Pause**, **Suspend…**, **Resume**, **Reset…**, **Force stop…** | Menu of a machine | [Its life](#the-life-of-a-machine) | Operator of the machine |
| **Start in its boot menu** | Menu, when it is off | Choose once from where it starts. [How](14-screen-and-keyboard.md#the-boot-menu) | Operator of the machine |
| **Cancel automatic start** | Menu, while it waits | It stays off | Operator of the machine |
| **Settings…** | Menu, or **Edit…** in **Hardware** | All of the next table | Administrator of the machine |
| **Firmware security…** | Menu, after its first start | Secure Boot and TPM. It has to be off | Administrator of the machine |
| **Insert…**, **Change or eject…** | **Hardware** | [The disc](12-change-while-running.md#the-disc) | Administrator of the machine |
| **Release unused space** | Menu, while it runs | Give back to the drive what was deleted inside | Operator of the machine |
| **Delete…** | Menu, when it is off | For good | Administrator of the machine |
| **Who can do what?** | Menu, if there are roles | [People and roles](50-people-and-roles.md) | Whoever sees the machine |
| **Back up now** | Menu and **Backups** | [Backups](30-backups.md) | Operator of the machine |
| **Copy…**, **Turn into template…**, **Initial configuration…** | Menu | [Templates](11-templates-and-cloud-init.md) | Administrator |
| **Migrate…** | Menu, with paired nodes | [Move machines](61-moving-machines.md) | Administrator of everything |
| **Disks**, **Add…** and the menu of each disk | Page of the machine | [Change it while it runs](12-change-while-running.md) | Administrator of the machine |

Every setting of a machine. **Now** means that it changes while the machine runs:

| Setting | Values | When it changes |
|---|---|---|
| **Name** | Up to 63 letters, digits, `.`, `-` and `_` | Now |
| **Tags** | Up to 16, of 32 characters | Now |
| **Note** | Up to 2000 characters | Now |
| **Automatic start**, **Order**, **Then wait** | Order from 0 to 9999, wait up to 3600 seconds | Now |
| **Processor** | 1 to 128 cores | More, now. Fewer, from its next start |
| **Memory** | 64 MiB to 1 TiB | More, now, if its system agrees. Less than it started with, from its next start |
| **Priority, guarantees and limits** | [Chapter 13](13-priorities-and-limits.md) | Now |
| **System** | One of [the list](../SYSTEMS.md) | Next start |
| **Virtual machines inside it** | **No**, **Yes** | Next start |
| **Disc in the drive** | An ISO of the node, or **None** | Now |
| **Boot first from** | **Disk**, **Installation disc** | Next start |
| **Firmware** | **UEFI**, **Legacy BIOS** | Next start |
| **Secure Boot**, **TPM 2.0** | On or off, with UEFI | Before its first start here; later in **Firmware security…** |
| **Video card**, **Pointer**, **Clipboard and size**, **Sound card** | [Chapter 14](14-screen-and-keyboard.md#every-function) | Next start |
| **Network cards** | Up to 8: **Connection**, **Card**, **Published ports**, **Bridge name**, **Network** and its addresses | [Now, nearly always](12-change-while-running.md#network-cards) |
| **Disks** | Up to 5, of 1 to 16384 GiB, **VirtIO** or **SATA** | [Some now](12-change-while-running.md#a-disk-for-the-photographs) |
| **Made for** | **Intel and AMD**, **ARM (aarch64)**, **ARM of 32 bits** | Never. It is chosen when the machine is created |

For programs: `GET /vms` and `GET /vms/{id}` give the machines, `POST /vms` creates one, `PUT /vms/{id}` changes it, `DELETE /vms/{id}` deletes it, and
`POST /vms/{id}/power/{action}` switches it on and off. `POST /vms/{id}/trim` releases unused space, `PUT /vms/{id}/security` changes Secure Boot
and TPM, and `GET /vms/{id}/metrics` gives the figures of the charts. [Automation](72-automation.md) begins with them.

## To know more

- [Change it while it runs](12-change-while-running.md) is the next step with the same machine.
- [ARM](../ARM.md): the three ways to run it, what each one can do and how fast it is.
- [Known limits](../LIMITS.md).
- [Confinement](../CONFINEMENT.md): what a machine can touch in the node if somebody breaks out of QEMU.
