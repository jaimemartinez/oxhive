# Network drives

[Español](es/22-network-drives.md)

At the end of this chapter the disks of your machines will be able to be in another computer, and you will know what happens when that computer does not answer. You need to have read
[Locations](21-locations.md), a server with room for them, and permission to change its settings.

## Why, and at what price

A drive on the network does two things that one inside the node cannot:

- **Several nodes see the same disk.** A machine goes from one to another [in seconds, without copying its disks](61-moving-machines.md), and with [high availability](62-high-availability.md) another node can start it when the first one dies.
- **It can be large, and grow**, without opening any node.

And it asks for something in exchange. Each thing that a machine [saves for certain](20-storage-ideas.md) goes over the network and comes back. And everything depends on one more computer and one more cable: if that server stops, all the machines with a disk there stop. A single server
for the whole company is not more secure than one drive in each node. It is more comfortable.

It does not take the place of the [backups](30-backups.md). They have to be somewhere else, not in the same server.

## Two kinds

![A shared folder has files and serves several nodes at once. A drive of blocks is of one node at a time, and the second one is refused](img/22-two-kinds.svg)

| | What it is | Nodes | When |
|---|---|---|---|
| **NFS** | A shared folder, usual in Linux and in storage devices | Several at once | The first choice. The only one for moving machines without copying and for high availability |
| **SMB** | The shared folder of Windows, with user and password | Usually one | You already have it, and nothing else |
| **iSCSI** | A whole drive, lent by the network | **One at a time** | Your storage device only offers this, or you want the drive for one node |
| **NVMe over TCP** | The same idea, newer and with less waiting | **One at a time** | Both sides have it, with a fast network |

Why only one: in a shared folder the server decides who writes and where. A drive of blocks has nobody who decides. Two nodes that wrote in it at once would destroy it in a moment, so Oxhive writes the name of the node in the drive, and the kernel refuses the second one.

None of them hides what passes through the network. NFS, iSCSI and NVMe do not ask who you are in a way that a neighbour cannot imitate either. Use a [network that is only for storage](42-networks-between-nodes.md), where no machine and no visitor is connected.

## The question that the page asks

![With async, the server says that it is saved when it is only in its memory. With sync, when it is on its drive](img/22-sync.svg)

An NFS server can be told to answer before it has written. It seems much faster, and it lies: if its power goes, the machines lose what they had saved, and their databases may not open. In a trial, of 40 writes that the server had confirmed, with `sync` its drive had the 40. With `async`, none.

The node cannot see which of the two it is. So the page asks **Does the server keep what it confirms if its power goes?**, and you have to go and look at the server.

The other kinds have the same trouble with another name. Many servers say that something is written when it is only in their memory. What is lost then is little, the last thing that the machines saved, and nobody gets an error. So for them the page asks the same with other answers:

| | It means | Answers |
|---|---|---|
| **NFS** | Its line in `/etc/exports` says `sync` | **Yes, it says sync**, **No, it says async**, **I do not know** |
| **SMB**, **iSCSI**, **NVMe over TCP** | A battery protects its memory, or it uses none | **Yes, a battery protects its memory, or it uses none**, **No, it is an ordinary computer or a small NAS**, **I do not know** |

A drive of blocks that says itself that it has no such memory is not asked about.

## Prepare the server

This is for a Linux server that we call `nas.example.com`, with your nodes in the network 192.0.2.0/24. If yours is a storage device, its page has the same things with other names.

**NFS.** First, on the node, the number of the user that will write there:

```sh
id -u oxhive
```

On the server, with that number, 996 here:

```sh
sudo apt install nfs-kernel-server
sudo install -d -o 996 -g 996 -m 700 /export/machines

# Add the line of the next block
sudoedit /etc/exports
sudo exportfs -ra
sudo exportfs -v
```

```text
/export/machines 192.0.2.0/24(rw,sync,no_subtree_check)
```

`exportfs -v` shows what is in use: look for `sync` there. Whoever can use an address of that network can write in the folder, so do not write a wider one than you need.

If several nodes will share it, look at the number in all of them. It has to be the same. If it is not, the server has to give them all the same one, with `all_squash,anonuid=996,anongid=996` in that line.

**SMB.** Make a shared folder and a user **only for this**, that can write in it and nowhere else. It has to speak SMB 3.

**iSCSI and NVMe.** Make a drive, or a target with one, that only your nodes can reach. Write down its name, such as `iqn.2024-01.com.example:machines` or `nqn.2024-01.com.example:machines`, and its number.

## Connect it

First, each node needs a host name of its own, which `hostnamectl` says. An NFS server knows them by it. Two nodes installed from the same image are often called the same, and for the server they would be one. The page **Nodes** warns about it.

1. In **Storage**, press **Add location…**. **Name**: `nas`.
2. **Kind**: **Network drive (NFS)**.
3. **Server**: `nas.example.com`. **Folder in the server**: `/export/machines`.
4. **Does the server keep what it confirms if its power goes?**: **Yes, it says sync**, if you saw it. If you did not, say **I do not know**: the page will remind you.
5. **Add**.

It mounts the drive, writes its mark, and the location is **Ready**. Nothing that was in the folder is erased. You do not need `fstab` nor `systemctl edit`: this one is connected by Oxhive, and again after each restart. For another node, repeat it there, with the same server and folder.

With **SMB** there are **Shared folder**, **User**, **Domain** if there is one, and **Password**. The password stays in the node, in a file that only root can read and that is not encrypted, because the node has to connect by itself after a restart. That is why the user should only be for this. **User and
password…**, in the menu, changes it. Stop its machines first. The question about what the server keeps is there too, with the answers of the second row.

### A drive of blocks

1. **Kind**: **Drive of a server (iSCSI)** or **Drive of a server (NVMe over TCP)**. iSCSI needs `apt update && apt install open-iscsi` in the node. NVMe needs nothing more.
2. **Server**, **Target** and **Number of the drive**, which is usually 0 with iSCSI and 1 with NVMe. With iSCSI, also **User** and **Password** if it asks for them.
3. Press **Look**. Nothing is written yet. The page says what is in the drive:

| It says | It means | What to do |
|---|---|---|
| It looks empty | There are only zeros where it looked | Mark **Prepare it. If there was something in it, it is lost**, and **Add** |
| It is not empty, and what it has | It has files or partitions of somebody | Stop. Is it the drive that you think? To go on is to erase it: mark **Erase everything in it. This cannot be undone**, and **Erase and add** |
| It was prepared by Oxhive | It has disks of machines | **Add**. What is in it stays |
| A node has it connected, or did not leave it well | That node may be writing now | Go to that node. If it works, disconnect the drive there. Only if it is off, mark the box |

> **Careful.** The last one is as serious as the first. The box says that you made sure that the other node is off. The kernel looks too before it goes on, and may take from 20 seconds to 12 minutes. The page says how long at most.

If the drive uses a memory of its own, the page also asks here what the server keeps. When you do not answer yes, it offers what comes next.

### Write safely

If the server of a drive of blocks can lose what it confirmed, there are two ways out. One is in the server: a battery for its memory, or not using it. The other one is here, in **Write safely…**, in the menu of the location and beside its warning. The server is then asked to
keep each write before the machine is told that it is saved.

1. Read the dialog. It says what it costs, and what could be done in the server instead.
2. Look at the space. Each disk takes up its whole size from the beginning, and while a disk is written again there are two of it.
3. **Write safely**. The disks that are there are written again one by one, and their machines can go on running.

A disk with snapshots, or linked to a template, cannot be written like that. It stays as it is, and the page names it and says why. When you have deleted the snapshots, or separated the disk from its template, open **Write safely…** again and press **Write those that are left**. To give it up, mark there **Stop writing safely here**: each machine changes when it starts again.

It is slower for a machine that never asks for its writes to be kept, and faster for one that asks each time, as a database does. The [technical page](../STORAGE.md#write-safely) has the figures.

### Another folder of NFS, mounted by hand

The page connects the drives for the disks. For another thing, such as a [folder for the machines](17-folders-of-the-node.md), you mount it yourself in the node:

```sh
apt update
apt install -y nfs-common
mkdir -p /srv/photos
echo 'nas.example.com:/export/photos /srv/photos nfs4 nofail,_netdev 0 0' >> /etc/fstab
systemctl daemon-reload
mount /srv/photos
```

While it installs, `apt` says that `rpcbind` is masked. That is how it has to be. `nfs4` matters too. With NFS 3 the server calls the node, and the node would have to open the port 111 and others to the network, so it comes with them closed. If your server only has NFS 3, [NFS mounted by hand](../STORAGE.md#nfs-mounted-by-hand) says how to open them, and only for that server.

## When the server does not answer

Sooner or later somebody will unplug that cable. What happens, in order:

1. The location is **Not available** in some seconds. The rest of the page works, and so do the machines with their disks in other places.
2. The machines with a disk there go on until they need it. Then they wait, frozen. Nothing is lost while they wait.
3. When the server is back, what was waiting is written, and they go on. Usually that is all.

Sometimes, with NFS, a machine stays **Paused** after the server is back. The server gives each node a lock on the disks that it uses, and if it does not hear the node for a while it can forget them. No length of cut is sure to be harmless: we have seen it after 30 seconds, and we have not after 400.
Its page says what to do:

```text
Paused: the drive of disk 0, in location nas, returned an error. Check that drive and its connection. Then stop the machine by force and start it. What its system was saving in the last moments may be lost, as in a power cut. What is already on the drive stays. It is not resumed, because the drive may have forgotten something that its system believes saved, and nobody would tell it
```

1. Look at whether the location is **Ready** again.
2. Press **Force stop and start…**. **Resume** cannot be pressed.

A machine protected by [high availability](62-high-availability.md) does it by itself, as soon as the drive answers.

A machine that was writing nothing at that moment goes on as **Running**, but it may have lost its locks too. Then the location says:

```text
Its server forgot the locks of this node, and the disks of these machines may have none now: web (100). Until each one is stopped by force and started again, or another node sees that its disks are locked, it does not move to another node without its disks and no other node starts it
```

Oxhive asks the other nodes each minute whether they see the locks, and the sentence goes away if they do. If it stays, choose a good moment, press **Force stop** in each of those machines, and start it. The rest of the location works meanwhile.

When what is in the drive is the backups and not disks, see [Far copies](32-far-copies.md#what-goes-wrong).

### When a node dies

If the other one tries to start its machine at once, the server says no: for it, the first node still has the disk. It is right to refuse. It forgets it after some 90 seconds, and then the machine starts. If the node was only cut off, it gives the disk back itself some time after its network returns. [High availability](62-high-availability.md) knows this and waits.

## Disconnect it

1. Move its disks to another location. The menu says how many there are.
2. **Disconnect…**. Everything is written out first. If the server does not answer, it is refused, and the drive stays: wait for it.
3. If the server is gone for good, the dialog has another box, **Its server is gone for good**. What had not reached it may be lost.

With NVMe, think twice before leaving behind a server that may come back. The kernel may not let go of the drive, and then the node has to restart before it can use it again.

## What goes wrong

**… cannot be reached: nobody answers on port 2049.** The server is off, there is a firewall between them, or the service is not installed. The ports are 2049 for NFS, 445 for SMB, 3260 for iSCSI and 4420 for NVMe.

**… does not share /export/…** The folder is not in `/etc/exports`, or `sudo exportfs -ra` was not run.

**… does not let this node use that folder: add the address of this node to those allowed there.** The network in that line does not have the address by which the node arrives. A node with several cards may arrive by another one.

**It was connected, but this node may not write there.** The folder belongs to another user. The message has the number that it needs.

**… does not speak NFS 4.** or **… does not speak SMB 3, and older versions are not safe.** The server is old, or it is turned off in its settings. The older versions are refused on purpose.

**… does not accept that user and password, or does not let them use that folder.** Try them from another computer.

**… its server answers, and gives no locks yet.** An NFS server that has just started gives none for up to 90 seconds, so that the nodes that had them can ask for them again. Wait: it is connected as soon as it gives them. After 2 minutes it is left disconnected, because without locks two nodes could write to the same disk. Then look at the server.

**iscsiadm is not installed on this node**, or **the kernel of this node does not have NVMe over TCP.** See [A drive of blocks](#a-drive-of-blocks).

**What is in that drive changed since it was looked at: look again.** Somebody else is writing in it. Find out who before going on.

**Nobody has said whether its server confirms writes only when they are on its drive (sync).** You answered that you do not know. Look at the server, and then **Confirmed writes…** in the menu. If you answered that it says `async`, the warning begins **Its server confirms writes before they are on its drive (async)**, and the cure is to change it there.

**Nobody has said whether its server loses in a power cut what it had confirmed.** The same, for a drive that is not NFS. If you answered no, it begins **Its server confirms writes that are only in its memory**. With iSCSI and NVMe, the warning has the button **Write safely…**: [Write safely](#write-safely).

**Its server went away and came back, the last time at …. If it lost its power, what machines had saved just before can be missing. Look at what they were doing then.** The node cannot know whether something is missing. Look inside the machines that were writing at that hour.

**It writes safely, but not in all its disks.** The message names those that are left, and why: [Write safely](#write-safely).

**… and this node have the same host name, and NFS servers cannot tell them apart.** Do not start anything there. Follow what the page says.

**Its server knows this node as …**, under the place of a drive. You mounted it by hand, with `fstab`. It is fine while no other node is called the same.

## Try it

**1.** With a machine that you can lose, and its disk in the network drive, run inside it a line that writes the hour each second. Take the cable of the server out for ten seconds. What do you see?

<details><summary>Answer</summary>

```sh
while :; do date | tee -a hours.txt; sync hours.txt; sleep 1; done
```

It stops, and goes on when the cable is back. In the file there is a hole of some seconds, and no line is broken. If the machine was paused, you have just practised **Force stop and start…**, and the last lines from before the cut may be missing.

</details>

**2.** Two nodes have to share the disks of ten machines, and your storage device offers NFS and iSCSI. Which one, and why?

<details><summary>Answer</summary>

NFS. With iSCSI, a drive is of one node at a time. If the first node dies, the other one can take the drive, but by hand, and with all its machines at once.

</details>

**3.** Look at your own server with `sudo exportfs -v`. What if it says `async`?

<details><summary>Answer</summary>

Change it to `sync` in `/etc/exports`, and run `sudo exportfs -ra`. It will write more slowly, because now it tells the truth. If that is too slow, what it needs is a drive that saves quickly, not a server that does not wait for it.

</details>

## Every function

All of them are in **Storage**, and need an administrator of everything.

| Function | Where | What it is for, and its limits |
|---|---|---|
| **Add location…** | The page | Connect one. NFS 4.0 to 4.2, SMB 3.0 and 3.1.1, iSCSI, NVMe over TCP |
| **Look** | **Add location…**, with a drive of blocks | What is in it, without changing anything |
| **Confirmed writes…** | Menu of a network drive | Your answer. It changes nothing in the server |
| **Write safely…** | Menu of an iSCSI or NVMe drive that uses a memory of its own, and its warning | The server keeps each write before confirming it. Each disk takes up its whole size |
| **User and password…** | Menu of an SMB drive | Change them. If the new ones do not work, those from before stay |
| **Disconnect…** | Menu | Stop using it. Not while it has disks |

The fields:

| Field | |
|---|---|
| **Name** | Up to 32 letters, digits, dots, hyphens and underscores |
| **Server** | Its name or its address, and nothing else |
| **Folder in the server**, **Shared folder**, **Target** | The complete path with NFS, the name of the folder with SMB, that of the target with the others |
| **Does the server keep what it confirms if its power goes?** | [Your answer](#the-question-that-the-page-asks), which depends on the kind. Not asked about a drive of blocks without a memory of its own |
| **User**, **Domain**, **Password** | With SMB. With iSCSI, only if it asks for them (CHAP) |
| **Number of the drive** | With iSCSI and NVMe |
| **Prepare it. If there was something in it, it is lost**, **Erase everything in it. This cannot be undone** | Boxes: your yes to what **Look** found |
| **I made sure that … is off or no longer uses it** | To take a drive that another node did not leave well |

## To know more

- [Network drives](../STORAGE.md#network-drives-from-the-page): how they are mounted, and what was measured.
- [Two computers and the same disk](../STORAGE.md#two-computers-and-the-same-disk): locks and host names, in detail.
- Next: [The health of the drives](23-health-of-the-drives.md).
