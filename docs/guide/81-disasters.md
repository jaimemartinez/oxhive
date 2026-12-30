# Disasters

[Español](es/81-disasters.md)

At the end of this chapter you will know what to do, and what not to do, on the day when a node does not come back, a drive dies or a key is lost. Read it once on a quiet day,
because the most important part is what you prepare. If something is broken now, go straight to [Which one is yours](#which-one-is-yours).

## The first ten minutes

Haste does more damage than waiting. So first of all:

1. **Do not delete anything**, and do not install the broken node again. What is in its drives may be the newest copy that there is.
2. **Find out whether it is dead or only cut off.** A node that does not answer may still be running its machines. Look at it: its lights, its screen, its power.
3. **Write down the hour, and each thing that you do.** In an hour you will not remember it.
4. **Tell the people who wait** what does not work, and when you will tell them more.
5. Look for the [sheet of the plan of backups](35-a-plan-of-backups.md#what-does-not-come-back-with-a-backup) and the envelope with the recovery key.

> **Careful.** Never start by hand, in another node, a machine that may still be running in the one that you do not see. Two that write in the same disk destroy it. First take
> the power away from the node that does not answer: its power cable, and not only its network.

## Which one is yours

![Four questions lead to the drive, to high availability, to a cluster without a majority or to the backups](img/81-which.svg)

| What was lost | Where it is told |
|---|---|
| A file, or a machine that somebody broke or deleted | [Restore](31-restore.md) |
| A drive that is beginning to fail | [The health of the drives](23-health-of-the-drives.md#when-one-begins-to-fail) |
| What starts the node: it is turned on, and it does not come to its screen | [The node does not start](#the-node-does-not-start) |
| The computer, and the drive with the data is well | [The data are well](#the-data-are-well-and-the-computer-is-not) |
| A whole node, that was in a cluster | [One of three](#one-of-three-does-not-come-back) |
| One node of two | With a [third vote](62-high-availability.md#with-two-nodes-a-third-vote), as one node of three. Without it, everything protected stops until it is back |
| Two nodes of three | [Two of three](#two-of-three-do-not-come-back) |
| A whole node, that was alone | [A node that was alone](#a-node-that-was-alone) |
| A password, a phone or a key | [Keys and passwords](#keys-and-passwords) |
| Nothing: somebody is inside | [After an attack](34-after-an-attack.md) |

## What is where

A node that dies takes with it what was only in it:

![In east there are its settings, the disk of lone and its containers. In shared storage, the disk of web. On another drive, the backups](img/81-what-is-where.svg)

| What it is | Where it lives | After the node dies |
|---|---|---|
| The disk of a machine, in a shared location | In the network drive | Another node uses it |
| The disk of a machine, in the data folder | In the node | Its last [backup](30-backups.md), or its [copy in another site](33-another-site.md) |
| The settings of a protected machine | In the node, and next to its disks | Another node has them |
| The settings of any other machine | In the node | In its backup |
| Users, networks, locations, rules and alerts | In the node | In the copy of its settings, [if you made it](#before-the-settings-of-each-node) |
| A container and its volumes | In the node | Its last backup |

## One of three does not come back

`north`, `south` and `east` are a [cluster](62-high-availability.md). The board of `east` has burnt. `web` was protected and ran there. `lone` was in its data folder, and was not protected.

### 1. What has already happened by itself

`web` runs in another node, before anybody arrived. Look at it in **Availability**. The cluster has its majority, 2 of 3, and goes on.

But now it does not stand **another** failure. If one more node is lost, the protected machines stop. That is the urgent thing, and not the burnt board.

### 2. Bring back what was only there

If the [backups](30-backups.md) of `east` are in a place that the others see, open **Backups** in `south`. The backup of `lone` is in the list. **Restore…** it there and start it. What it did after that backup is lost.

If the drives of `east` are well, do not hurry to restore. Read first [The data are well](#the-data-are-well-and-the-computer-is-not).

### 3. Put another node in its place

The dead node goes on counting in the majority while it is in the cluster. That is why adding a fourth one is not enough:

| Nodes in the cluster | Alive | Majority | How many more can fail |
|---|---|---|---|
| 3, one dead | 2 | 2 | None |
| 4, one dead | 3 | 3 | None |
| 3, with the new one in the place of the dead one | 3 | 2 | One |

**Cluster** says both things: *now tolerates no failure, and 1 failure when all its nodes answer*.

1. In `north`, in **Nodes**, **Cluster**, open the menu of `east` and choose **Remove from the cluster…**. Read what it says, write `east` and press **Remove**. It is for ever: [Take a node out](62-high-availability.md#take-a-node-out-of-the-cluster) tells what stays behind.
2. Unpair `east` in the others, if it is not coming back.
3. Install Oxhive in the new computer, pair it with the others, and ask for an invitation for it: [Add the other two](62-high-availability.md#2-add-the-other-two).

Do it in that order. Between the first step and the last there are two nodes, and they stand no failure, the same as before.

This part was not tried yet with real computers. It was read in the program.

## Two of three do not come back

A fire, a flood, a power surge. Only `north` is left. What was protected in it stops too, in less than 20 seconds: alone, it cannot know whether the others are running those machines. It does this so as not to
damage the data, and it is not a fault.

If the others **can** come back, wait for them. When there are two, the machines start by themselves. That is always the best way.

If they will **never** come back, be sure of it: nobody will give them power again. Then:

- Machines with a backup: **Restore…** in `north`.
- Machines whose disk is in the shared location, and is newer than the backup: [take the disk](#take-only-the-disk).
- Protected machines, all at once: tell `north` to [go on alone](#let-the-node-that-is-left-go-on-alone).

### Take only the disk

This makes a new machine with the disk of `web`. The original is only read. Find it first:

```sh
cd /
runuser -u oxhive -- find /var/lib/oxhive-shares/at/nas/oxhive-disks -name 'web-0-*.qcow2'
```

`nas` is the name of the location. That of the disk begins with the name of the machine and the number of the disk, from 0. The `cd /` is because `oxhive` may not enter your folder, and `find` complains if it cannot go back to it. Each node keeps in a folder of its own the disks that it made. All is done as the user `oxhive`: an NFS server does not let `root` of another computer read those folders, and says *Permission denied*.

Put in place of `FILE` what it answered:

```sh
runuser -u oxhive -- qemu-img check FILE
runuser -u oxhive -- cp FILE /var/lib/oxhive/import/web.qcow2
```

If the check finds errors, use the backup. Then `web.qcow2` is in **Images**, in the tab **Disk images**: give it a name, its processors and its memory, and import it. At the end Oxhive deletes that `web.qcow2`. The disk in the network drive stays.
[Import](16-import.md) says what a system may miss when it wakes up in a new machine.

### Let the node that is left go on alone

`north` can go on as the only node of its cluster. While there is no majority, its page **Cluster** has these steps in **If they will never come back…**. Then it starts the protected machines whose disks it sees, with the settings that it knows. The service has to be stopped, and the machines that are running are not touched:

```sh
systemctl stop oxhive
runuser -u oxhive -- /usr/lib/oxhive/oxhive-cluster --data /var/lib/oxhive/cluster go-on-alone
systemctl start oxhive
```

It says which nodes will be out for ever, and how many minutes ago `north` last saved something of the cluster. What the others agreed after that is lost: a machine that was protected, moved or changed since then is as it was before. Look at them one by one.

Then it asks for two things, and changes nothing until both are right: the names of the nodes that are out, and this sentence, letter by letter:

```text
the others are switched off
```

> **Careful.** Go and look at them before you write it. Nobody else can know it. If one of them is still running, there are two clusters, and a machine could run twice and its disk be lost. Oxhive waits until nothing has written beside a disk for 30 seconds before it starts its machine, but that does not cover every case.

What is left is a cluster of one node, which stands no failure. If one of the lost computers works again, it joins as a new node. When you have three again, high availability is of use again.

This part was not tried yet with real computers. It was read in the program.

## The node does not start

It has power and its drives are there, but it stops before its screen. The image that you [installed it with](01-install.md) repairs the usual, without erasing anything.

1. Start the server from that image, with a USB stick or from its remote console, and with the same firmware, UEFI or BIOS, as always.
2. In its menu choose **Repair a node that does not start**. The one that says *by the serial port* is for a server without a screen.
3. Choose the language and the keyboard. If there is more than one Oxhive, it asks which one.
4. Read what it says of each drive. Until here it has only read, and it writes nothing without asking.

| What it says, or what is seen | What to choose |
|---|---|
| *SMART: it says that it is FAILING* | **Save the settings or the machines to another drive**, before anything else |
| *it has ERRORS written down*, *its header CANNOT BE READ*, or the node stops at `fsck` | **Check the file systems, and correct them if you say so** |
| *The node may NOT start from it*, or the server says that there is nothing to start from | **Make again what starts the node** |
| *THE OTHER DRIVE OF ITS MIRROR IS NOT HERE* | Turn it off and look at its cable. If that drive is dead, go on: the node starts with one, and later you [put another in its place](28-the-drives-of-the-system.md) |
| Nobody knows the password of the page | **Another password for the page, without second factor** |
| *No Oxhive was found in the drives* | Its cables, and the settings of the drives in the firmware. If it goes on so, the [backups](#a-node-that-was-alone) |

At the end choose **End** and **Restart**, and take the image out.

> **Careful.** Correcting a file system can lose files when the drive is failing. It asks twice: the first yes corrects only what loses nothing. Before the second one, save the machines if they have no backup.

To save them, connect a drive with ext4, exFAT or NTFS with enough room. It makes a new folder in it, erases nothing, and reads again what it wrote. Encrypted disks are copied encrypted: to use them in another server you need
[their recovery key](../ENCRYPTION.md).

**How to know that it went well.** Choose **Look at it again**: it says *The node can start from it* of each drive. Then the node starts, and its machines are in the list.

For anything else there are two consoles, one with the node in its place and one that opens nothing. [The technical page](../ISO.md#a-node-that-does-not-start) says what each choice writes.

## The data are well and the computer is not

The board died, and the drive of the node is well. There is nothing to restore: put it in another computer. All of the node is in it, with its system, its settings and its machines.

1. Switch both computers off, move the drive, and start the new one from it. If it does not find it, choose the drive with the key of the start.
2. Its network card is another one, so the node has no address yet, and its screen says so. Enter there as `root`, and look for the MAC address of the card, the six pairs of letters and digits after `link/ether`:

   ```sh
   ip link
   ```

3. Write it in the line `PermanentMACAddress` of this file, and apply it:

   ```sh
   nano /etc/systemd/network/10-oxhive.network
   systemctl restart systemd-networkd
   ```

4. Enter the page with the users and the passwords of before.

**How to know that it went well.** The machines are in the list, with their disks. For the nodes that were paired with it, it is the same node, because its key is also in that drive. If its address has changed, change it in them with **Name and address…**.

For the machines it was a power cut: they lost only what they had not yet written in their disks.

If the drive does not start in the new computer, install Oxhive there on another drive: [Install it](01-install.md). Then connect the old one, and put its data in the place of the new ones. A node starts by itself only its own
drives, so ask it for the old one. `ls -l /dev/disk/by-id/` shows its name, with its serial number, and what you need is in its third part:

```sh
mdadm --examine --brief /dev/disk/by-id/ata-THE-OLD-ONE-part3 | sed s,md/oxhive,md/old, >> /etc/mdadm/mdadm.conf
mdadm --assemble --scan
```

`lsblk -f` says the **UUID** of the volume `data` of the old
one, the number that it always has. The line of `chown` makes the files belong to the user `oxhive` of this system, which may have another number:

```sh
systemctl stop oxhive
umount /var/lib/oxhive
sed -i '/ .var.lib.oxhive /d' /etc/fstab
echo 'UUID=THE-ONE-OF-LSBLK /var/lib/oxhive ext4 defaults,nofail 0 2' >> /etc/fstab
systemctl daemon-reload
mount /var/lib/oxhive
chown -R oxhive:oxhive /var/lib/oxhive
systemctl start oxhive
```

What is not in that volume is `/etc/oxhive`: the services that you added, and the passphrase of the backups. [The copy of the settings](#before-the-settings-of-each-node) has it.

> **Careful.** Never connect the old computer with another copy of that drive while the new one is on. They would be the same node twice.

## A node that was alone

There is no other node, and its drives are lost. You need another computer, the backups and, if they are encrypted, the paper.

1. If you kept the settings of the node, bring them first, as below. Then restoring is only choosing machines.
2. [Restore](31-restore.md#the-node-was-lost) tells the rest step by step, with the backups on a drive. If they are in another place, it is in [Copies far away](32-far-copies.md#when-the-node-is-lost).

### Before: the settings of each node

This file has the users, the networks, the locations, the rules, the services and the key of the node. Make it every month, and after each change that would hurt to repeat:

```sh
systemctl stop oxhive
(umask 077; tar czf /root/node-settings.tgz -C / --exclude=var/lib/oxhive/{vms,backups,iso,import,logs,cluster,protected,lost+found} etc/oxhive var/lib/oxhive)
systemctl start oxhive
```

The machines go on running, except those protected by high availability: use [maintenance](63-maintenance.md) for that node.

> **Careful.** That file has the passphrase of the backups and the key of the node. Whoever has it can take the place of your node. Keep it encrypted and out of the node, as you keep the recovery key.

It leaves out the machines, which have their backups. It also leaves out `cluster` and `protected` on purpose. An old copy of them would bring back a node that has forgotten how it voted, and that could start a machine twice. A node that was in
a cluster joins again as a new one.

To use it, in a computer with Oxhive just installed and with the old one off:

```sh
systemctl stop oxhive
tar xzpf node-settings.tgz -C /
chown -R oxhive:oxhive /var/lib/oxhive
systemctl start oxhive
```

If the node was in a cluster, take the blocks `cluster` and `ha` out of `/etc/oxhive/oxhive.toml` before you start it. If it had locations in other drives, mount them first.

**How to know that it went well.** You enter with the password of before, the users are there, and there are no machines. Now restore each one from **Backups**.

## Keys and passwords

### The password of Oxhive

With root in the node, another one is written. The machines go on, except the protected ones:

```sh
systemctl stop oxhive
runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd --user admin --drop-second-factor
systemctl start oxhive
```

It asks for the new password. The last option also turns off the second factor, for whoever lost the phone and [the recovery codes](53-second-factor-and-passkeys.md). If nobody has root in the node either, [start it from the image](#the-node-does-not-start) and choose **Another password for the page**. Whoever can do that has the server in front: lock its door, and put a password in its firmware.

### One of the two keys of the backups

An encrypted repository opens with its passphrase or with its recovery key. While you have one, you can make the other again. Do it the same day, because now one accident is enough to lose everything.

You have the **passphrase**, in the node, and the paper is lost:

```sh
runuser -u oxhive -- /usr/lib/oxhive/oxhive-backup --repo /mnt/backups --key-file /etc/oxhive/backups.key recovery-key
```

It shows the new key and asks for it back, typed from the paper. The lost paper no longer opens the repository.

You have the **paper**, and the passphrase is lost. Type what is on the paper in the first file, and a new passphrase in the second:

```sh
install -o oxhive -g oxhive -m 400 /dev/stdin /run/paper.key
install -o oxhive -g oxhive -m 400 /dev/stdin /run/new.key
runuser -u oxhive -- /usr/lib/oxhive/oxhive-backup --repo /mnt/backups --key-file /run/paper.key passphrase /run/new.key
install -o oxhive -g oxhive -m 400 /run/new.key /etc/oxhive/backups.key
rm /run/paper.key /run/new.key
systemctl restart oxhive
```

The first two lines wait for you to type. End each one with Enter and Ctrl+D. Oxhive takes the new passphrase when it restarts.

If a key was not lost but **stolen**, this is not enough: whoever kept a copy of the folder can still open it with the old one. [Changing the keys](30-backups.md#changing-the-keys) says what to do.

### Both keys

Nobody can open those backups, and there is nobody to ask. While the machines are well, make today another repository with its two keys, and a backup of everything in it. If the machines were also lost, there is nothing to do.

## What goes wrong

| What is seen | What it is | What to do |
|---|---|---|
| *there is no quorum: nothing shared can be changed now* | There is no majority of nodes | Bring back one of the lost ones. If they will never come back, [Two of three](#two-of-three-do-not-come-back) |
| `oxhive-cluster` does not start after its folder was brought from a copy | Its votes are missing | Do not repair it. That node joins again as a new one |
| *Wrong user or password*, after bringing the settings | They are the passwords of the day of that copy | Use that one, or write another with `passwd` |
| The backups are not in the list of the new node | It does not look at that folder, or it has no key | [The node was lost](31-restore.md#the-node-was-lost) |

## Try it

**1.** Take one of your nodes. Write the list of what would be lost if it burnt tonight. Then look at each thing: where is its other copy?

<details><summary>Answer</summary>

Use the table of [What is where](#what-is-where). What is usually missing is not a machine. It is the passphrase, the networks, and the file `/etc/fstab` with the drives. Make the file with the settings now.

</details>

**2.** You have three nodes, and `east` died on Friday. On Saturday a colleague adds a fourth one to the cluster and says that everything is as before. Is it?

<details><summary>Answer</summary>

No. Four count and three are alive, and the majority of four is three. If one more fails, all the protected machines stop, just as on Friday. The dead one still has to be taken out.

</details>

<!-- pending: read this exercise again when the correction of high availability is joined, for what it says of `web` with a majority -->
**3.** `north` does not answer, nor do its machines. A colleague wants to import the disk of `web`, from the network drive, in `south`, to finish sooner. What do you ask first?

<details><summary>Answer</summary>

Whether `north` has no power. If only its network is cut, `web` may be running there and writing in its disk, and the copy would be of a disk that changes. If `web` is protected and there is a majority, nothing has to be done: in [some two minutes](62-high-availability.md#how-long-it-takes) it runs in another node. If not, take the power away from `north` first, and then
decide between the backup and the disk.

</details>

## Every function

| What | Where | What it is for |
|---|---|---|
| **Restore…** | **Backups** | A machine from its backup, in any node that sees the repository |
| **Import** | **Disk images** | A machine from a disk that was saved |
| **Name and address…**, **Unpair…** | **Nodes** | The node that changed its address, and the one that will not come back. The cluster still counts it |
| `oxhive-vm passwd` | A terminal of the node, as root | Another password. `--drop-second-factor` also turns off the second factor, and `--drop-sign-in-rules` what is asked of everybody to sign in |
| `oxhive-backup recovery-key` | Any computer that sees the folder | Another recovery key, with either of the two |
| `oxhive-backup passphrase FILE` | Any computer that sees the folder | Another passphrase, with either of the two |

## To know more

- [High availability](../HA.md), in the technical page: what is guaranteed, and what stops a machine from running twice.
- [Protection of data](../PROTECTION.md): backups, copies in another place, and going on in another site.
- [What the server reads when it starts](../UPDATES.md#what-the-server-reads-when-it-starts): what happens if a file is damaged.
- The next chapter, [Design](82-design.md), is about having fewer disasters.
