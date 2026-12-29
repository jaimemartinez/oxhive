# The image that installs a node

An ISO image that turns an empty server into a node of Oxhive, based on Debian 13, and that [repairs one that does not start](#a-node-that-does-not-start). **A first version, that nobody has
installed on a real server**: what follows says what it does, and at the end what it does not do yet. It is published nowhere.

The parts are in [packaging/iso](../packaging/iso): `build.sh` makes the image, `install.py` runs inside it, and `repair.py` in the other entry of its menu, `sources.sh`
gathers the sources, and `trial.py` tries it in test machines.

## What goes wrong elsewhere

- **The installer proposes the first drive that it finds**, with names such as `sda` that say nothing of which one
  it is. Here none is chosen beforehand, and what is on it is shown before anything is written.
- **The password is typed in the installer**, sometimes on a keyboard with another layout, and an answer file carries it in
  clear. Here the file only takes its hash, and the keyboard is tried before.
- **A new version means a new image.** Here the image is only for the first day. After that the node is like any
  other: the system is updated by its packages, and Oxhive from [its page](UPDATES.md).

## The questions

| | Proposed | Notes |
|---|---|---|
| Language | English | Or Spanish. Only of the installer: the page of the node has its own |
| Keyboard | The usual one of the language: English (US) or Spanish | Of the installer and the console. If one was chosen, changing the language does not change it |
| Time zone | Only with a keyboard of a single hour that somebody chose (English (UK), German, Italian). If not, none: it has to be chosen, and UTC is one of them | It is looked for by city or country, in either language, with the hour that it is there now. One that was chosen by hand does not change with the keyboard. The automatic backups begin at their hour in this place. The page of the node shows its hours by the clock of the computer where it is open. It can be changed there later |
| Drive | None | See below |
| A second drive, as a mirror | None. If there is another one that is alike, it says that it is recommended | Only asked when there is another drive that can be used. "Only one drive" is an answer as good as the others |
| Network | The first card with a cable, with what DHCP gives | It shows the address that it gives now, which may be another one later. Or a fixed address, with its gateway and DNS. Each card is shown with its maker and model, the name of its port, its MAC address and whether it has a cable |
| Name of the node | `oxhive-` and four letters of the MAC address | |
| Password | None | Asked twice. It is that of `admin` on the page and that of `root` on the console |

It ends with a summary of everything, and nothing is written to any drive before accepting it.

No password is fixed, proposed or written in the image or in a log. The one that was typed goes to the new system
as a hash for the console, and to Oxhive through its own command (`oxhive-vm passwd`), by its standard input and not as an argument.

### With graphics

A program of ours, in Rust, asks them with the look of our page,
drawing straight on the screen (`/dev/fb0`), always light. The text stays for when there is no such screen, for little memory, for when that program does not
start or fails, and for whoever chooses it in the menu, on the screen or by the first serial port.

It takes 54 MB of memory at most at 1280x800, measured in a test machine. If in a minute the program does not say that the first questions are drawn, it is stopped and they are asked in text.

Each question that comes to the screen is named on the first serial port, in a line that begins with `asks:`. Never an answer.

**There is one single place that decides and erases: `install.py`.** The program has no privileges, and talks with it by lines of JSON
([talk.py](../packaging/iso/talk.py) has all of them): it asks which drives there are, shows them, and sends back what was chosen. All of it is checked again, and
only the last plan that was shown can be installed, once. If the program ends before that, the questions are asked in text. If it ends later, the installation goes on.

What each way adds to the image, counted with the list of packages of Debian 13 over those that it has now (226 MB to get and
591 MB installed, without our own):

| | Packages | To get | Installed |
|---|---|---|---|
| A browser that fills the screen, the lightest (`cog`, with WPE WebKit) | 126 | 131 MB | 510 MB |
| The same with Firefox (`cage`, `firefox-esr`) | 136 | 153 MB | 626 MB |
| The same with Chromium (`cage`, `chromium`) | 160 | 202 MB | 728 MB |
| A program of ours that draws on the screen (`crates/oxhive-installer`), with two files of the font Inter | 0 | the program and the two files | the same |

A browser would nearly double what is installed, for a few screens that are used once, and each of its
packages would have to be kept up to date and with its sources. What is lost: drawing the pieces of the page again, and that no reader of screen works with
it. Neither does with the text.

## What is shown before erasing

For each drive: maker or model, size and serial number. Then what is on it: partitions, file systems with their names, and
whether it is part of a RAID, LVM, ZFS or Ceph. One where nothing is recognised, but that is not all zeros in 65 places along it, has
"something that is not recognised".

- **The drive from which the installer started cannot be chosen**. It is known by where the installer is read from, and also by its content: any
  drive that has this very image is refused, whatever it is connected to. If neither says which one it is, it says so, and a drive is only accepted by
  writing all of its serial number, or with its serial number and `erase = true` in the file. One without a serial number is refused then.
- One that cannot be read is refused.
- A drive that is connected, or taken away, while the list is on the screen is seen in some two seconds, with nothing to press. What was already chosen stays only if it is the same in everything.
- With a file of answers, it waits up to a minute for the drive that it names: the controllers of servers look for theirs while the system goes on.
- An empty drive only asks for the confirmation at the end. **One with something on it asks for the last four characters of its serial number**, or
  for its size if it has none: something that has to be looked at.
- Its [health](DRIVES.md) is not looked at yet. It should be: one that is failing should not be chosen.
- Before erasing it is looked at again. If it is not the same one with the same content, it stops.
- The other drives are not touched, mounted or put together.
- **A drive with sectors of 4096 bytes (4Kn) cannot be chosen in a computer that starts with BIOS**, which cannot start from it. With UEFI it can.

## What is checked after writing

Before making the partitions, it writes a mark in some 90 places along the drive, up to its end, and reads them all again. **A drive that says that it is larger than it is**, as some that
are sold do, loses what is written beyond or puts it over what was before: it stops there, and says it.

After copying, everything is read again **from the drive**, not from the memory, and compared with the image: content, links, owners, permissions and capabilities. If something is
not the same, it stops and says that the drive may be failing. If what cannot be read is the image, it says that instead: what has to be changed is not the drive. What is made afterwards (the configuration, what the node
starts with, the loader, the data of the node) is read again too at the end, with everything unmounted, and both file systems are checked. What it mounts is seen by nobody else, so no service of the installer keeps the drive in use; if anything does, it says what, and that the drive is not to blame. While it copies and checks it shows how much is done, in MB.

## Drives of the system

- **One drive, or two that are a mirror.** In both cases each drive has a partition to start with BIOS, another to start with UEFI (1 GiB), and
  the rest, that is a half of a mirror (`mdraid` 1) with LVM on top: 32 GiB for the system (or a third, if it is
  small) and what is left for `/var/lib/oxhive`, where the machines are. Full of machines, it does not leave the system without room. The
  minimum is 16 GiB. [The mirror of the system](#the-mirror-of-the-system) says why it is so.
- **If the volume of `/var/lib/oxhive` cannot be mounted**, because a power cut damaged it, the node starts all the same, with its network. Oxhive and
  the machines do not start, the console says why (and SSH, to whoever comes in), and nothing can be written in the folder that is below. To repair it, enter as root and look first
  without changing anything: `e2fsck -fn DEVICE`, with the device that `findmnt -sn /var/lib/oxhive` says. `e2fsck -f DEVICE` repairs it, asking each time:
  what it takes away does not come back, so with something without a backup, copy the whole volume to another drive before. Then restart the
  node. If what fails is the volume of the system, the node does not start by itself: [repair it with the image](#a-node-that-does-not-start)

ZFS stays out of the first image.

### Without a mirror

If the drive of the system fails, the node does not start, and the machines that were only on it are lost. Whoever has only one drive has these ways to be ready, and [a second drive can be put later](#a-second-drive-later):

- **A server with a RAID card can make the mirror itself**, in the settings of the card and before installing. The installer then sees one drive.
  When one of the two fails, the card is the one that knows: Oxhive does not say it, so turn on the warnings of the card or of the server. The
  RAID that some motherboards offer without a card needs a driver of the system, and does not count: the installer sees two drives.
- **Backups on another drive or on another computer**, as [PROTECTION.md](PROTECTION.md) explains. A second drive in the same server is not enough by
  itself: a fire or a theft takes both. With the backups, install the node again on a new drive and restore the machines.
- **With several nodes, high availability** starts the machines on another one, if their disks are on a [shared drive](STORAGE.md).
- A mirror does not replace the backups: what is deleted by mistake is deleted on both drives.

## The mirror of the system

Two drives have the same, and the node goes on when any one of them fails. A service of its own, `oxhive-mirror`, looks after it: it is
apart from `oxhive-node`, that only reads, because this one writes to the drives.

### What fails elsewhere

It was looked at in the installers and the documents of the others, and with the tools of Debian 13 (`packaging/trial/mirror-halves.sh` shows what they do):

| What happens | Why | Here |
|---|---|---|
| The mirror is there, and the node does not start from the second drive | The partition that the firmware reads is not of the mirror. It was made only on the first drive, or nobody copied it after an update, or the firmware has no entry for it. Some leave it to a command that a person has to remember after changing a drive | Each drive has its own one, whole, with its own entry. The node writes both after each change of the kernel, of its start or of the loader, and looks at them each hour and each time that it starts. It says it if one is not right |
| With one drive the node stops at the console, and asks | The start waits for a drive that will not come | It waits a minute for it the first time, and goes on. It never asks |
| The kernel that is read is that of the older half | The loader reads the files from inside of the mirror, and has its own opinion of which half is good | The loader never reads the mirror. The kernels are in the partition to start from of each drive, with a number that grows, and the loader of any of them takes the newest that it finds |
| A drive comes back after some days away, and its old content wins | `mdadm --incremental`, that is what the system runs as each drive appears, starts with **whichever comes first**. Seen: with both halves used one without the other, the one that came first was the good one, in either order | `oxhive-mirror` reads both before anything is put together, and chooses. The older one is never used. `mdadm` is told not to touch this mirror by itself |
| Both halves were used one without the other, and are joined | Nobody noticed that there were two truths | They are not joined. The node goes on with the one that was used last, says it, and the other one stays as it was until somebody decides |
| After a power cut the whole mirror is copied again, for hours | It is not known which places were being written | A map of what is being written says which ones, and only those are looked at |
| Copying to the new drive leaves the machines without drive, or never ends | One speed for all: too much for a hard disk, too little for an SSD | It gives way to the machines, but always goes on: it takes about a day at the most, however busy they are. The page can tell it to hurry |
| The new drive is a little smaller, and cannot be used | The mirror took the last sector of the first ones | 1% of the drive is left free, up to 8 GiB |
| The good drive is taken out by mistake | "sda failed" | It is named by its model, its serial number and its place, and the page can make its light blink |
| A sector of the good drive that cannot be read appears while the new one is filled, and all stops | Nobody had read that place in years | Both are compared every month, and what one cannot read is written again from the other. If it happens all the same, the rest is copied, and how much was lost is told |
| A cheap drive thinks for minutes about a bad sector, and is thrown out | The system waits less than the drive | The drive is told to give up in 7 seconds. If it does not know how, the system waits 3 minutes |
| A drive says that it wrote something, and did not | | The installer, and the change of a drive, write marks along the whole of it and read them again. What each drive starts with is read again from it. A mirror cannot find one that lies later: the monthly comparison can say that both are not the same, not which one is right |

### How it starts

1. The firmware starts the loader of a drive, with its own entry ("Oxhive on " and the last four characters of its serial number) or, if it lost them, by the usual place `EFI/BOOT`. With
   BIOS, by the first sector of either.
2. The loader looks in the partitions to start from of all the drives for the newest menu of this mirror, and starts the kernel that it names. So an old drive that was left connected
   does not start an old kernel. The loader is the one that Debian signed: Secure Boot goes on working, and what is on the partition is no weaker than `/boot` was before.
3. Before the system is there, `oxhive-mirror begin` reads both halves and puts together the good ones. If the other one is missing for the first time it waits for a minute. From then on the one that is left knows that
   it is alone.
4. A half that was away is brought up to date by the service, only with what changed, if the good one knows what that is. If not, it is filled from the beginning.
   One that goes and comes back twice in a day while it is used is not taken back by itself: its cable or the drive is failing, and the page says it.

**What each drive starts with is changed so that a cut does no harm**: one drive at a time, the one that the node did not start from first. In each one, the new files go
beside the old ones and are read again from the drive. Only then a file of one sector says which menu is the good one, and there are two of those. With BIOS, the loader has two places, and the first sector changes
from one to the other.

The folder `/boot` of the node is a usual one, inside of the mirror. `/etc/default/grub.d/oxhive.cfg` says what the kernel is given, and after changing it, `/usr/lib/oxhive/oxhive-mirror start` as root writes it in both drives.

### Which drives

- Sectors of the same size. One of 512 bytes with one of 4096 is refused: what the first writes in one step the other does not, and the system could not be read from the other one.
- NVMe, SAS, SATA, those of a RAID card and those of a virtual machine, also one of each kind. Not USB for the second one: those let go now and then, and each time the mirror would be left with one.
- Of different sizes, the smaller one counts. It says that it is recommended if they differ in 1% or less, are of the same kind and have the same sectors.
- The one with something on it asks for its last four characters, each one its own.

A new drive in the place of another can be some 1% smaller than the first ones (up to 8 GiB). That is what the free place at the end is for: two drives "of 1 TB" of different makers have
differed by less than that.

### A second drive, later

**A node with one drive is a mirror with a place for one half**, from the first day. So a second one can be put from the page, while the node works, and without moving anything. Doing it later on
a node without it would mean writing the head of the mirror where LVM already is, with the node off, and a cut in the middle would lose everything.

What it costs, measured on drives made of memory (`packaging/trial/mirror-cost.sh`), where there is nothing else to wait for:

| | Without it | One half | Two halves |
|---|---|---|---|
| Write 4 KiB, one at a time | 2.4 µs | 3.4 µs | 23.9 µs |
| Read 4 KiB, one at a time | 2.3 µs | 3.0 µs | 3.1 µs |
| Write 1 MiB, one after another | 4639 MB/s | 4106 MB/s | 1663 MB/s |

One microsecond, when a fast NVMe drive takes from 10 to 100 for the same: between one and ten of each hundred, and nothing that is seen with SATA. It is worth it. With two, each write goes twice, and
the map of what is being written is sent to both before: that is the price of any mirror. A drive only notices it when it is at its limit.

### How much the machines notice

Measured with a program that asks as a database does, one block of 4 KiB at a time and each write kept before the next one, on drives that QEMU holds to the speed of an SSD with SATA and of a hard disk
(`trial_mirror.py busy`). In each cell, how many each second, how long half of them took, and how long 99 of each 100:

| | SSD, reads | SSD, writes | Hard disk, reads | Hard disk, writes |
|---|---|---|---|---|
| One drive | 19,327, 0.05 ms, 0.08 ms | 4374, 0.22 ms, 0.3 ms | 166, 5.2 ms, 16 ms | 179, 5.4 ms, 6 ms |
| Two | 19,422, 0.05 ms, 0.08 ms | 4188, 0.23 ms, 0.3 ms | 235, 5.1 ms, 11 ms | 178, 5.4 ms, 7 ms |
| While the new one is filled | 17,275, 0.05 ms, 0.11 ms | 1171, 0.47 ms, 0.9 ms | 130, 5.2 ms, 38 ms | 133, 5.6 ms, 19 ms |
| The same, as fast as it can | 11,511, 0.06 ms, 0.31 ms | 2, 400 ms, 3083 ms | 44, 17 ms, 64 ms | 80, 12 ms, 27 ms |
| While both are compared | 18,588, 0.05 ms, 0.10 ms | 4034, 0.23 ms, 0.7 ms | 375, 0.2 ms, 31 ms | 146, 5.4 ms, 17 ms |

**The kernel slows the copy down when somebody else uses the drives, but it does not count a few small reads**, and those are what a machine waits for. In the first trials a hard disk was kept busy by the copy, at 45 MB/s,
and did between 28 and 52 reads each second instead of 170. So the service looks every two seconds at what is asked to the mirror. While somebody uses it, the copy goes at 18 MB/s on a hard disk and 80 on an SSD; after twenty
seconds without anybody, up to 90 and 400. A hard disk of more than 1.7 TB goes faster than that, up to 30 MB/s,
because until it ends one more fault loses everything: one of 4 TB that never rests takes a day and a half.

What is left to notice: on an SSD, a program that writes all the time, one thing after another, does about a quarter of what it did. A hard disk does three quarters. "As fast as it can" stops almost all writing of the
machines: it is for a node that nobody uses, and the page says it.

### What the page does

In *Drives*, for an administrator: how each one is, whether the node can start from it, what is being copied and how much is left. *Replace*, *Add a second drive*, *Stop using*, *Compare* and *Blink*. The first three
ask for the second factor and are in the audit log. The page never names a device: it says which drive, by its identity, with a seal of what was seen on it. The service looks again, and
if something of it changed, it refuses. It only knows [these orders](../crates/oxhive-mirror/src/proto.rs), and only listens to the user of Oxhive.

A drive that still works is changed without being left with one: the new one is filled first, and then the old one is let go.

The alerts of [the rule `mirror`](../crates/oxhive-watch/README.md): that only one is left, that something can no longer be read, or that they were used apart, are critical.

### What it does not do

- It does not know which of the two is right when they differ. ZFS does, and is not in the image.
- It does not protect from what is deleted by mistake, from a power supply that burns both, or from a theft. That is for [the backups](PROTECTION.md).
- It does not encrypt.
- Firmware that has no place for its entries, or that erases those that it does not know, exists. The node writes them again when it starts, and says it if they do not stay. The usual place `EFI/BOOT` is on both for that case.

## A node that does not start

The menu of the image has two more entries, **Repair a node that does not start**, on the screen and by the first serial port. They ask in text, in English or in Spanish, and read no file of answers.
Everything is in [repair.py](../packaging/iso/repair.py), which knows the drives as the installer does.

### How others do it

Read in their own documents in December 2026:

| | What there is | What is left to the person |
|---|---|---|
| [Proxmox VE](https://pve.proxmox.com/pve-docs/chapter-pve-installation.html) | *Rescue Boot* looks in all the drives for an installation, and starts it with the kernel of the image. The installation *in debug mode* opens consoles, which also serve to repair ZFS or the loader | [To repair the loader](https://pve.proxmox.com/wiki/Recover_From_Grub_Failure): turning on LVM, mounting the system and four folders more, entering it, and knowing which of two tools it uses and which partition is the one of UEFI |
| [Debian](https://www.debian.org/releases/trixie/amd64/ch08s06.en.html) | *Rescue mode* shows the partitions, also those of RAID and LVM, and opens a console in the one that is chosen, or beside it if it is too damaged | Knowing which partition it is, and every command after that |
| [XCP-ng](https://docs.xcp-ng.org/installation/upgrade/) | Its installer keeps a copy of the system that it replaces. It has to start in the same way, UEFI or BIOS, as the first time, or it does not see what is installed | |

What is taken from them: finding the node by itself, a console in its place, and another one without it for when it is too damaged. What is done in another way: it looks before it opens anything for writing, the
usual repairs are choices of a menu and not commands, and each one says what it will change.

### What it does

It looks for the mirror that the installer makes, also with one of its two drives gone. If it finds more than one Oxhive it asks which one. Then it shows, and again when it is asked to:

- each drive of the node, what [SMART](DRIVES.md) says of it, whether its half of the mirror is used, is old, or was used without the other one, and whether the node can start from it;
- how each volume was left: closed well, not closed as after a power cut, with errors, or without a header that can be read;
- which drives are not of that node. They are not opened.

| Choice | What it does | What it writes |
|---|---|---|
| Check the file systems | `e2fsck -fn` in both volumes. If there are errors it asks, and corrects only what loses nothing (`-p`). If there is more it shows it, asks again, and corrects all of it (`-y`). At the end it reads them again | Only after each yes |
| Make again what starts the node | Enters the node and runs its own `oxhive-mirror start`: the loaders for BIOS and for UEFI, the kernels, the menu, and the entry of the firmware, in each drive that is there | The partitions to start from, the first sector and the firmware |
| Another password for the page | `oxhive-vm passwd --user admin --drop-second-factor`, as [the guide](guide/81-disasters.md#the-password-of-oxhive) does it from a node that starts | The users of the node, and a line in its audit log |
| Save the settings or the machines | To a new folder of a drive that is connected, with ext4, XFS, Btrfs, FAT32, exFAT or NTFS. Never one of a node nor that of the image. All that was written is read again from that drive and compared, and the machines get a `SHA256SUMS`. The machines can be saved also when the volume of the system cannot be opened | Nothing in the node |
| A console with the node in its place | As root, inside of it, only to read or also to change it | What is typed |
| A console that opens nothing | As root, in the system of the image, with its tools | What is typed |

**The first look only reads.** The mirror is put together with `--readonly`, so no copy between its drives begins, and its volumes are turned on only to be read and mounted without their journal. Which half is the good one is
decided by `oxhive-mirror halves`, with the same rule as when the node starts. When something has to be written, the copy between both halves is held (`frozen`): the node does it when it starts, and here it would read from end to
end a drive that may be failing. The older half, or the one that was used without the other, is not touched.

With one drive gone it warns before each change: if it is only disconnected, it has to be connected first. What is changed goes to the other one when it comes back.

### What has to be known

- **A drive that is failing is copied first.** Checking a file system reads much of it, and correcting it writes. `ddrescue` is in the image for that, from the console that opens nothing: it reads first what can be read, and
  goes back to the rest. Disconnect the bad drive before the node starts from the copy: both say that they are the same one.
- After a power cut, checking without writing can show errors that are only what was waiting in the journal. The first correction writes it.
- **Encrypted disks of machines** are copied as they are, encrypted. To open them later the settings of the node are needed, with [its keys](ENCRYPTION.md), and also what opens it: the passphrase, the recovery key, or the very TPM of that
  server. In another server a TPM does not open them: without the recovery key they are lost. The repair does not need to open them, and never asks for those keys.
- The copy of the settings is **not encrypted**, and has the passphrase of the backups and the key of the node.
- Only what is in the volume of the node is saved. Disks in other locations are in their own drives.
- What happened is in `/run/oxhive-install.log`, in memory. No password is there, nor on the serial port, where only how each thing ended is written.
- To write the entry of UEFI, the image has to start with UEFI. Started with BIOS it repairs the rest, and says it.

### Whoever is in front of the server

**This opens no door that was closed.** Whoever can start a server from another drive can do all of this with any live disc: read the machines, write another password, change the programs. Asking for a password here would
protect from nothing. What protects from it:

- the disks of the machines [encrypted](ENCRYPTION.md), with a passphrase: with the TPM alone, the whole server opens them by itself;
- a password in the firmware of the server, that does not let anybody choose from where it starts, and a remote console with its own network;
- a door with a key.

Secure Boot is not one of them: it checks that what starts is signed, and this image is. The network is not configured in this entry, SSH is off, and nothing listens but the system to itself. Another password leaves its line in the audit
log, but whoever can write in the drive can also write there: [its last sum, kept elsewhere](AUDIT.md), is what shows it.

### What it does not do yet

- A table of partitions that was lost, or a mirror whose header is damaged: the node is not found, and there is only the console.
- It does not repair a volume of LVM, nor a system whose own programs are damaged. For that, save the machines and the settings, and install again.
- It does not copy to the network.
- It has no graphics.

**Not proved:** a drive that gives errors while it is repaired or copied, what SMART says of a real drive that is failing (those of the trials always say that they are well), encrypted disks opened from their copy, a copy to NTFS, exFAT, XFS or Btrfs, and a real server.

### What was added to the image

The sizes are those that Debian gives for each package, without what it needs besides:

| | To download | Installed | |
|---|---|---|---|
| `gddrescue` (GPL-2 or later) | 0.15 MB | 0.5 MB | **Yes.** It is the only thing that copies well a drive that is failing. It stays in the node: there it serves for the same |
| `rsync` | 0.5 MB | 1 MB | No: the copy is made and compared without it |
| `xfsprogs` | 1.1 MB | 4.2 MB | No: a node has nothing with XFS of its own, and Linux reads and writes it without them |
| `cryptsetup-bin` | 0.5 MB | 2.6 MB | No: the disks of the machines are encrypted by QEMU and opened by Oxhive, and no partition of the node is |

With it the image is 326.4 MB, about 0.1 more than before.

The rest (`mdadm`, `lvm2`, `e2fsprogs`, `smartmontools`, `gdisk`, `grub`, `efibootmgr`, `qemu-utils`, `nano`) was already there, because a node has it. `repair.py` and what it asks with are not left in the node.

## Without questions

A file `oxhive.toml` on a drive with the label `OXHIVE` answers them, such as a USB drive or a second CD. It is never brought from the network.

```toml
language = "en"
keyboard = "us"
timezone = "Europe/Madrid"          # as the system calls them, or "UTC". It has to be said
name = "node1"
# Of `admin` on the page: what `oxhive-vm hash-password` writes. A password in clear is refused.
password_hash = '$argon2id$...'
# Of `root` on the console: what `mkpasswd` writes. Without it, nobody comes in there.
root_password_hash = '$y$j9T$...'
drives = ["SERIAL-1"]               # by its serial number. Two of them, for a mirror: ["SERIAL-1", "SERIAL-2"]
erase = false                       # true to accept that there is something on it
after = "reboot"                    # or "poweroff"

[network]
mac = "02:00:00:00:00:01"
address = "192.0.2.10/24"           # or "dhcp"
gateway = "192.0.2.1"
dns = ["192.0.2.53"]
```

- **If something does not fit, it stops and says what**, with nothing written: a word it does not know, a drive that is not there or is there twice, or
  one with content and without `erase`. It never fills a gap with a guess, and never goes on to the questions by itself.
- What was wrong is on the console and on the first serial port, in a line that begins with `OXHIVE-INSTALL stopped`.
  When it ends well it is `OXHIVE-INSTALL done`.

## The last screen

After restarting, the console shows, and shows again if it changes:

```
Oxhive on node1

  https://192.0.2.10:8443
  Fingerprint of the certificate (SHA-256)
  AB:CD:...

Compare it with the one that the browser shows before accepting it.
```

- **Without an address it says so**, and how to choose the network again from there. The machines and the page do not
  depend on that screen.
- The certificate is made on the first start, never in the image: two nodes with the same key would be one for whoever took it.
  The same goes for the keys of SSH, the identity of the system (`machine-id`) and that of the node.
- SSH is installed but off. It is turned on by whoever needs it.
- **Only its page answers to the network**, and what asks for its address if that is by DHCP. `systemd-resolved` does not look for names of the local network (LLMNR, mDNS), which
  would listen at 5355 and 5353, and `rpcbind`, that the packages of NFS bring, [does not start](STORAGE.md#nfs-mounted-by-hand). `trial_orders.py` has the list of what may be open.
- The rest (storage, networks) is done in the browser. Other nodes cannot reach this one until an administrator [lets them in](NODES.md#letting-other-nodes-in) there.

The package listens only on `127.0.0.1` today. The image leaves HTTPS on for the network in the configuration, and nothing without it.

## How it is updated and how it returns

| What | How | Return |
|---|---|---|
| Oxhive | From its page, as any other node: signed package, module by module, the machines go on | By itself if it does not work, or from the page ([how](UPDATES.md)) |
| The system | The fixes of the same version of Debian, by its packages, every day [by themselves](UPDATES.md#the-system-under-oxhive). It never restarts by itself | None in general. The kernel before stays installed and can be chosen when starting, from either of the drives |
| The next version of the system | By hand, one node at a time in maintenance. If its QEMU is another, the machines have to be turned off to move | From a backup, or installing again |

The return covers Oxhive, not the system: the page must not promise more. Installing again keeps no
data of the drive that it erases, but storage locations on other drives stay as they were and can be added again.

## How it is built

`build.sh`, in a container of Debian that is thrown away, with nothing else than packages of Debian and our `.deb`. The
archive of Debian of a fixed day is used (`packaging/iso/day`), with its signatures checked, so that making it again gives the same
image; the trial makes it on five computers and compares.

There is no installer of Debian inside: the image has the system already made, the same for all, and `install.py` copies it to the
drive and gives it what is its own. So nothing is downloaded while installing, and what was tried is what is installed.

`packages.tsv`, beside the image and inside it, has each package with its version and its source.

**The QEMU of the image is ours**, `1:10.0.16+ds-0+deb13u1+oxhive1`: that of Debian 13 with a later revision of the same version 10.0 and some corrections of QEMU that
its 10.0 does not have. It goes in packages with the names and the places of those of Debian. [How it is made, and what it carries](../packaging/qemu/README.md#the-qemu-of-the-image).

- **Whoever makes the image is responsible for its corrections from then on.** The security team of Debian looks after the package of Debian, not after this one.
- **When Debian has a later one, the node takes it by itself**, as any other fix. Then what ours had besides is no longer there, unless that one has it too.
- **When Debian corrects a fault in one with a lower number, the node does not take it**, because it already has a higher one: that would be `10.0.13` with a second fix, for
  instance. The correction has to go into ours, and in the nodes that there are, that package has to be installed by hand: an update of Oxhive does not bring QEMU.
- The firmware of the machines (`qemu-system-data`, `ovmf`, `seabios`) is still that of Debian.
- What ours has that is not installed, `qemu-system-arm` among it, is in the node in `/usr/share/oxhive-qemu`, where `apt` finds it. `apt` asks for no signature there, because it came inside the image and only root can write there.

It has to be at least `1:10.0.11+ds-0+deb13u1`, and the build stops with an older one. From that package of Debian 13 on it does not have [the fault of the space that a guest gives back](STORAGE.md#a-fault-of-qemu-with-the-space-that-the-guest-gives-back), and it has (since 10.0.9) the
correction of a fault that loses data without an error: a disk that is copied while its machine writes could lack a write made as the copy began. The archive of security updates of Debian 13 has an older one, `1:10.0.2`, so on a node
the usual archive (`trixie main`) has to stay in `/etc/apt/sources.list`, as the image leaves it.

**The fixes of Debian install themselves**, with `unattended-upgrades` (GPL-2 or later, of `main`, with its source like the rest) and what it needs, all of
`main` too. `packaging/iso/updates.conf` is what it is told, the same that the page writes, so there it can be changed. The build checks which packages it takes. It does not
run while the image installs a node: what is installed is what is in the image. So a node asks the servers of Debian for the lists of packages once a day. Without a network it goes on as it is.

The kernel and its `initrd` are in the image only once, outside of the compressed system: with them the image starts, and `install.py` copies them to
`/boot` of the node, reads them again from the drive, and makes there the `initrd` of that node. `oxhive-mirror` copies both to the partition to start from of each drive. The kernel stays as Debian signed it.

### What is left out

A node does not have these files, and does not get them back with an update: the list is in the node, for `dpkg`, in `/etc/dpkg/dpkg.cfg.d/oxhive`
([left-out.cfg](../packaging/iso/left-out.cfg) here). All of them together were 70 MB of the image and 134 MB of the 824 that the system took, besides the second kernel.

| What | Why | What stays |
|---|---|---|
| Manuals (`man`, `info`), documents and translations of the packages | Nothing of a node reads them, and there is not even a program to show the manuals. They are at [manpages.debian.org](https://manpages.debian.org) | **Every licence** and the notices that some of them ask to keep, and our own documents |
| Drivers of sound | A server has nobody listening | The common part, that some drivers of laptops and of USB ask for |
| Cameras and television | The same | What the drivers of screens and of touch panels share with them |
| Wireless and Bluetooth, with their firmware | A server is on a cable | |
| Sensors of laboratories and telephones (`iio`) | They are not in a server | What clocks and boards share with them |
| Two of the programs of QEMU: that of computers of 32 bits and that of very small ones (`microvm`) | Oxhive starts neither | That of 64 bits, which also runs systems of 32 |
| Drivers that the kernel itself calls not finished (`staging`) | Most are for cameras, wireless and sensors, and do not work without what is above | |

Nothing of screens, network by cable, InfiniBand, storage, USB or file systems is left out.

- **Giving a sound card or a wireless card to a machine does not need its driver in the node**: `vfio-pci` takes it, and the driver is that of the guest.
  It is what follows from how `vfio` works; it has not been tried with a real card on this image.
- To have something back: take its lines out of that file and install its package again, `apt-get install --reinstall NAME`. For the drivers NAME is
  `linux-image-` followed by what `uname -r` says; for their firmware, `firmware-realtek`.
- `dpkg --verify` says that these files are missing. It is expected. What it says of any other file is not.

**The image has a limit, 330 MB.** Over it the build fails, and says which packages have grown since the list of `packaging/iso/weights.tsv`. Whoever makes it larger
changes the limit in `build.sh`, that list and this line, and says why. It was 320 until the system could be on two drives: with `mdadm` and what
keeps the mirror it is 320 MB, and an update of the kernel needs some room. It was 325 until containers could be turned on from the page: `runc` takes 4 MB of it.

### Rules of whoever makes or gives out an image

What a script can check, the build checks, and it fails.

| Rule | Who checks it |
|---|---|
| Only packages of `main`, our own (our QEMU among them), and the four of firmware below. Every file that stays is as it came; some [are left out](#what-is-left-out) | The build, by their names and their sums |
| The loaders and the kernel are those that Debian gives, signed and unchanged. No kernel of ours. Secure Boot goes on working | The build compares them with their sums |
| Every package keeps its licence, in `/usr/share/doc`, in the image and in the node, with the files that a licence names. An image without those files must not be given out | The build |
| What is left out is not there, and no driver that stays asks for one that is not | The build |
| No module of ZFS, neither built nor to be built | The build |
| **The sources**: beside each image that is given out, the exact sources of every package in it (`.dsc`, `.orig`, `.debian`), kept at least three years after its last download. [Debian says](https://www.debian.org/CD/vendors/legal) that pointing at its servers is not enough | The build fails if one cannot be had; `sources.sh` gathers them, with that of our QEMU, and with the exact packages of the firmware, which has no source. Keeping them is up to a person |
| "Debian" is not in the name, the file, the boot menu, a logo or a domain. "Based on Debian 13" can be said, with "Debian is a registered trademark of Software in the Public Interest, Inc. Oxhive is not affiliated with or endorsed by Debian" | The trial looks at the menu. A person, at the rest |
| The system says that it is Oxhive (`os-release`, `dpkg` with `Parent: Debian`), and problems are reported to us | The build writes it |
| Nobody has to accept a licence of free software: information, without "I accept" | A person |
| The drivers of virtio for Windows are not in it: each one downloads them | A person |

One place still says the other name: the folder of the partition of UEFI is `EFI/debian`, because the signed loader looks for its files
there and changing it would break the signature. The entries in the menu of the firmware are "Oxhive on " and the end of the serial number of each drive. A firmware that lost that entry can make another by itself from the
files of the loader, with the name that Debian gave it.

### Not all of it is free software

The image and the node have **four packages of firmware that are not free**: `firmware-bnx2`, `firmware-bnx2x`, `firmware-qlogic` and
`firmware-realtek`. They are programs that run inside some cards, which their makers give without the source. Without them those cards do not work, and a server that has
no other one could not be installed. Everything else is free software.

- They come from the `non-free-firmware` of Debian, each one with its licence, and each file as it came in `/usr/share/doc`. `README.txt` and `packages.tsv`, in the image, name them.
- **The node updates them with the rest, and nothing else that is not free can come in by itself**: `/etc/apt/preferences.d/oxhive-firmware` only allows
  those four names. Whoever needs another one adds its name there.
- Some of them have conditions besides keeping the notice: see [for a lawyer](#for-a-lawyer).

Whoever gives out the image has to say it next to the download, with these words or others that say the same:

> This image is not only free software. It includes four packages of firmware (`firmware-bnx2`, `firmware-bnx2x`, `firmware-qlogic` and
> `firmware-realtek`) that their makers give without the source. They are there because some network and storage cards do not work without them.

What each one is for, and which ones stay out:

| Package | Cards | What is lost without it | Its licence, in version 20250410-2 |
|---|---|---|---|
| `firmware-bnx2`, **included** | Broadcom NetXtreme II of 1 Gb (5706, 5708, 5709), common in older servers | No network | Read: the unchanged binary, with its notice |
| `firmware-bnx2x`, **included** | Broadcom and QLogic of 10 Gb (57710, 57711, 57712, 578xx) | No network | Read: the same one |
| `firmware-realtek`, **included** | Realtek of 1 Gb and 2.5 Gb (8111/8168, 8125), common in small computers. Its files for sound, wireless and Bluetooth are left out | Some do not start; many work, but without corrections of the maker | Read: the unchanged binary, with its notice |
| `firmware-intel-misc` | `ice` of Intel (E810) of 25 Gb and more, some very old ones of 100 Mb, Omni-Path and accelerators | `ice` works with fewer functions | Read for the cards: the unchanged binary, with its notice, without taking it apart. Two files of `ice`, only together with products of Intel. **Not read** for the accelerators, which come in the same package |
| `firmware-qlogic`, **included** | Fibre Channel of QLogic and Brocade, and Ethernet of QLogic of 25 Gb and more (`qed`) | No storage or network by them | Read: with its notice. One, only together with products of QLogic |
| `firmware-netronome` | Netronome Agilio | No network | Read, and **better not**: it binds whoever installs or uses it to an agreement, forbids putting it under a licence that asks for its source, and has rules of export |
| `firmware-cavium` | Cavium LiquidIO | No network | Read, and **better not**: giving it out is accepting an agreement, with rules of export |
| `firmware-misc-nonfree` | Chelsio of 10 Gb and more, and a few old ones of Broadcom (`tigon`) | Chelsio may not start, or with old firmware of its own | Chelsio: read, the unchanged binary with its notice. **The package has dozens more, of sound and television, not read**: it cannot go whole without that |
| `intel-microcode` | None: the processor | Its corrections, security ones included, only come by the BIOS of the server | Read, version 3.20260925.1: the unchanged binary, with its notice, without taking it apart |
| `amd64-microcode` | The same, of AMD | The same | Read, version 3.20250311.1: it can be given out with its notice, but **using it or giving it out is accepting its conditions**, with rules of export of the United States and the European Union, and it warns that others may have rights on parts of it |

`tg3` of Broadcom and `e1000e`, `igb`, `ixgbe` and `i40e` of Intel, the most common ones in servers, normally work without it. What is lost comes from
what is known of the drivers, **not from trying each card**. "Read" is that somebody read the text that Debian keeps of it, not that a lawyer did.

**A server whose only card needs it cannot be installed**: the installer says that there is no card that the system knows.

Those that stay out, the microcode of the processors too, are not decided against: nobody has accepted them. `firmware-intel-misc` would be the
next one, once the rest of it is read.

## Trials

`trial.py` and `trial_node.py`, each one in a test machine, with the image and an answer file, never on a real drive. "It works" means: it
restarts without the image, the page answers over HTTPS with the fingerprint of the screen, and a small machine is made and starts.

| Trial | What has to happen |
|---|---|
| UEFI, UEFI with Secure Boot, and BIOS | It works, with its own kernel in `/boot`, that of its package, and without what is left out |
| The packages of a node updated with those of today, with the kernel, with Secure Boot | What is left out does not come back, the kernel is that of its package, and the node restarts with it and works. |
| A clock that is three hours late | The network corrects it, and until then it is not said to be in time. The hour shown is that of its time zone. |
| The keeper of an installed node, with its real SSH, clock and firewall | It chooses a time zone, closes a port and changes how SSH lets people in, and all of it is undone when nobody confirms it. |
| With the questions in text, by the keyboard | It works. The drive with something on it is not accepted with a wrong answer |
| A drive that is connected while the list is on the screen, with graphics and in text | It is seen by itself. |
| A drive of exactly 16 GiB, and one with a sector less | It works, with at least 1 GiB free for the system and for the machines. The other one is refused, and is the same. |
| Encrypted disks, with a TPM made of software: after pulling the plug, after another TPM takes its place, and in a node that never had one | It opens alone with its TPM; with another one only with the recovery key, and then the node is told to use the new one. Without a TPM that way is refused, and it waits for the passphrase or the recovery key. The recovery key is written nowhere. |
| A node that the image of an earlier version installed | It gets the version of today with a machine running, goes back without anything of the new one staying, and gets it again. Its settings are the same. **Not run yet**: there is no image of an earlier version. It runs by itself from the second one on |
| A drive with something on it, without `erase`: data that is not recognised, a file system without a table of partitions, a file system in a partition, part of a group of LVM, half of a RAID | It stops, says what would be lost, and the drive is the same, byte by byte. |
| A drive that is not there, two with the same serial number, one that is too small, an answer that is not known | The same |
| The drive of the installer named in the file | It is refused |
| With a card without a cable | It installs, and the last screen says that there is no address. With a cable, the page answers without restarting |
| Power cut before accepting | Nothing was written |
| Power cut at 15 moments while it installs | It does not start halfway: either it installs again from the beginning, or it works. The other drives are the same |
| Power cut at 8 moments of the first start, while the keys are made | It works after the next one, with whole keys |
| From a USB stick, onto a drive that is NVMe, SAS, behind a RAID card, USB or virtio, with BIOS; NVMe, SAS, USB, and NVMe and SAS with sectors of 4096 bytes, with UEFI; NVMe of 4096 and USB with Secure Boot | It works, and another drive with something on it is the same. |
| Sectors of 4096 bytes with BIOS, or the USB stick of the installer itself, of the size of the image and of 32 GiB | It is refused, with nothing written. |
| Oxhive on both drives of one computer, SATA and NVMe | Each one starts, with the other there and without it, and does not change it. |
| A drive with less than it says, that begins again at its half, that gives errors, or that stops keeping what is written at seven moments | It stops and says it: it never ends well. |
| Power cut at 14 moments while it installs, and one when it says that it is done, **losing also what the drive had only in its memory** | As above, and after "done" nothing is missing. |
| The same at 12 moments of the first start, while the keys are made, without anything more and with a part of it | It works after the next one, with whole keys. |
| The same after making and deleting machines and snapshots on the page | What the page said that was done is there. |
| Several computers build it from the same commit | The same image, bit by bit. Seen in five computers at once. Each build also lists its files with their sums (`contents.py`), to find what changes the day that it is not |
| Two nodes from the same image | Different certificates, SSH keys and identities |
| What [the guide](guide/01-install.md) tells, step by step (`trial_guide.py`, in the workflow `guide-install`): with graphics in both languages, without a screen with hashes made by `argon2` and `openssl`, the commands that the guide gives for a node, and its drive in another computer | Each command ends well, and the pictures of the guide are those of that run |
| What the page tells to type, read in it with a browser and typed as root in a node just installed (`trial_orders.py`, in the same workflow): what it does, and whose is what it makes. And from another computer, by IPv4 and IPv6: all the ports, the names by DHCP, NFS 4 and NFS 3 | Each one does what the page says, and nothing in the folder of Oxhive is of root. From outside only the page answers, and the port 68 of UDP with DHCP. The server knows of the locks of the node with NFS 4, and with NFS 3 once `rpcbind` is let start |
| Looking for the password in the logs and the whole new drive | It is not in clear anywhere |
| On two drives (`trial_mirror.py`), with BIOS, UEFI, and UEFI with Secure Boot; then with each one alone, and with both again | It starts with both, and with either one alone, without asking anything: 25 seconds with both, 78 the first time that one is missing. What was written meanwhile goes to the one that was away. The files are the same by their sums |
| The same with NVMe of 4096 bytes, NVMe with virtio, SATA with a larger NVMe, and SAS with SATA | The same. The firmware of QEMU does not see SAS drives, so from that one it starts by hand |
| Two drives with sectors of another size, the same one twice, one too small, one with something on it, one that has less than it says | It is refused, saying why, and nothing was written |
| A drive that is taken out while a machine runs, connected again, and then the other one, that fails without leaving | The machine goes on, the alert says which drive it is, and nothing of what was written is lost |
| The plug pulled 8 times while it writes all the time | All that the drive said that it had is there, and both drives are the same from end to end |
| The power cut at each moment of an update of what both start with, **losing also what the drive had only in its memory** | There is always a menu, with its kernel and its loaders whole, and it starts |
| The kernel and the loaders updated with `apt`, with Secure Boot | Both drives have them, with nobody asking for it, and each one starts alone with them |
| A new drive in the place of one that is not there, 200 MB smaller, from the page; the plug pulled 4 times while it is filled | It goes on by itself to the end, and starts alone with the new one. What has something on it asks for its last four characters |
| The old drive connected again, and the first to start from | Its content is not used |
| A drive that still works, changed for a third one while it writes | There are always two with everything |
| Both drives used one without the other, and then both together, in either order | It goes on with the one that was used last. The other one stays the same, byte by byte, until somebody puts it in again |
| Another installation over a mirror, on both drives, and then on only one of them with the other still connected | It works, and what is left of the old mirror is neither used nor in its way |
| A second drive in a node that was installed on one, with a machine running | It is a mirror, and it starts with either one |
| A sector that cannot be read, with both; and with that drive alone, while the new one is filled | With both nothing is noticed. Alone, all the rest is copied, and it is said how much was lost |
| A drive changed when the good one has bad places written down from before | The new one is taken, and those places are known to be lost in it too. mdadm does not write the list of bad places of a new drive, and the kernel reads what there was: with zeros it refuses the drive, and with other old bytes it takes it with bad places that are false. So the service writes an empty list first, and only in a partition that nothing uses. Four times of four, and in the same trial a drive with zeros is refused without that list |
| A block that changes by itself in one drive, and a loader that is damaged | The comparison finds the first, and the page makes them the same. The node writes the loader again by itself |
| A drive changed with a browser, as a person does it (`mirror-page.mjs`) | From the alert to *Either drive can fail*, with the pictures of [the guide](guide/28-the-drives-of-the-system.md) |
| Without machines, two quiet minutes after the page answers | It writes how much memory the node uses, and how much of it each module. The last time, 327 MiB the whole node and 50 of them Oxhive. There is no limit yet |
| An update of Oxhive on a node installed so, on two drives (`trial_node.py update`) | A machine goes on running while the version changes, comes back by hand, and comes back by itself from one that does not work. With 6 power cuts in the middle, the node starts with the files of one version |
| A machine that moves between QEMU 8.2 and 10.0, in both directions | Turned off, it moves and starts in both, with BIOS, with UEFI, and with Secure Boot and TPM. Running, it is refused **before** moving, saying why (`trial_node.py move`) |
| Repairing a node (`trial_repair.py`), by the serial port. Looking at everything, in the menu, on the screen and in both consoles, with a node on two drives whose plug was pulled while it wrote, and another node beside | It asks which one. The three drives are the same byte for byte after it, and the node starts with what it had |
| Then the plug pulled again, and that node repaired with both drives there | No copy between them runs meanwhile. It starts, nothing of what the drives had is lost, both are the same from end to end, and the other node was not touched |
| With BIOS, the first sector, the loader and the partition of UEFI erased, and the password and the phone lost | It did not start, and after the repair it does. The new password opens the page without second factor, and the old one does not. The new one is not on the console nor in clear on the drive |
| With UEFI and Secure Boot, one drive of two gone, the other one without its partition to start from, and a firmware that knows nothing of the node | It did not start, and after the repair it starts alone, with its entry in the firmware. The other one comes back and is brought up to date |
| The header of the volume of the system erased, and an error in the other volume | The machines are saved before with the system still broken, and are the same by their sums. Both volumes are corrected, the settings are saved, and the node and its machine start |

In the other trials with power cuts, the test machine is ended by force: what its system had not written yet is lost, but not what it had written without telling the drive to keep it.
Those that say so repeat what QEMU noted of each write, without those that the drive had not been told to keep, or with a part of them by chance.

The last one is about nodes with different systems. The check exists (`incompatible`, in `manager/migrate.rs`): a running
machine needs the same QEMU or a later one, and exactly the same one if its processor is `max`, as each version may
understand that in its own way. New machines have a [level](PROCESSORS.md) instead, and go to the later one while they run, so
the version of the system can be changed node by node without turning them off. Not from the QEMU 10.0.13 of Debian 13 to 11.1, by a
known fault of QEMU that is said before the move: there each machine has to be switched off once.

The images of before 26 December 2026, which were never published, did not see the partitions of the drives. They still asked before erasing a drive with
partitions, but they said that its table was empty.

## Before one can be given out

The image installs, starts and works in test machines, with UEFI, Secure Boot and BIOS. No image has been given out. What is missing, and whose it is:

| What | Who |
|---|---|
| **A real server**, with real drives, network cards and firmware: all the trials are in test machines. At least one with UEFI and Secure Boot, one with BIOS, one with NVMe and one with a card that needs the firmware. Also a USB stick written with the usual programs, and a remote console with its virtual CD | A person, with computers that can be erased |
| **The machines closed in from each other on a node installed so** ([CONFINEMENT.md](CONFINEMENT.md)): the trial of the image asks for the full level on the machine that it makes, and it has not run with it yet. That a program cannot get out has been tried on other systems, not on this one | A trial |
| **The key that signs the updates**, kept away from the servers that build. Without it a node installed today could not check an update of tomorrow | The owner |
| Signing the sum of the image, and saying on the page how to check it | The owner |
| **The sources** of that very image, downloaded with `sources.sh` and kept in a place of ours for at least three years after its last download | The owner chooses where |
| The page of the download, with what the image has that is not free, the notice about Debian, the sum, the sources and what has not been tried | The owner approves it |
| The questions [for a lawyer](#for-a-lawyer) | A lawyer |
| Whoever reports a security problem needs an address, and somebody has to make a new image when the system has serious corrections: the one of a fixed day gets old | The owner |

### The trials that a change does not wait for

`ci` runs with each change, and so does `libraries`, which looks for published advisories of what is compiled inside. These five take long or need something of their own, so they run once a week, and by hand. **No image and no
package is given out until the five have passed on the very commit that it is made from**, as well as `ci`, `libraries` and `iso`:

| Workflow | What it tries |
| --- | --- |
| `asked` | Drives that fill up, a real TPM, what needs root, long histories of the shared storage, and going back to a version of before |
| `every` | Moves of machines cut at every point, and not only at the main ones |
| `far-page` | The second copy in S3-compatible storage, from the page and against a server that is not ours |
| `move-now` | A longer pause accepted in the page while a machine that never rests is being moved, in Chrome |
| `containers` | Real containers with images from the internet, and the three programs together |
| `pools` | Disks on real pools of LVM and ZFS, also full ones |

They are started with `gh workflow run NAME --ref BRANCH`, and `gh run list --commit COMMIT` says how each one ended. One that is red, or that
did not run on that commit, stops it: what passed on the commit before says nothing of this one.

## For a lawyer

Nobody with that knowledge has looked at any of this. What has to be asked before an image is given out, in the words of the licences (text of Debian for version 20250410-2):

1. **`phanfw.bin`, of `firmware-qlogic`**: "Redistribution and use in binary form, without modification, for use in conjunction with QLogic authorized
   products is permitted provided that the following conditions are met". Among them: "Reverse engineering, decompilation, or disassembly of this firmware is not permitted."
   An image goes to people who may not have such a product.
2. **`cbfw-*.bin`, `ct2fw-*.bin` and `ctfw-*.bin`, of `firmware-qlogic`**: "QLogic grants permission to use and redistribute these firmware files for use with
   QLogic BR-series devices, but not as a part of the Linux kernel or in any other form which would require these files themselves to be covered by the
   terms of the GNU General Public License." In the image they are files of their own, as in Debian; the ones that a node needs to start also go in its `initrd`, next to programs under the GPL.
3. **Part of `firmware-realtek`** (`rtl8153*`, `rtl8156*`, Bluetooth and wireless, which are left out of the image but not of its package): "No reverse engineering, decompilation, or disassembly of this software is
   permitted", and a licence of patents that only covers the software alone or "in combination with an operating system licensed under an approved Open Source license".
4. Whether keeping the exact packages of the firmware beside the image is enough, as there is no source of them to give.
5. Whether the notice about Debian, and the folder `EFI/debian` that its signed loader needs, are right.
6. **The libraries for the TPM** (`libtss2-*`, version 4.1.3-1.2, with the source of Debian). The code is under BSD-2-Clause and the packaging of Debian, `debian/*`, under GPL-3.
   The same `copyright` file has a notice of the Trusted Computing Group without saying which files it is for: "Redistributions in binary form must reproduce the above copyright
   licenses". Whether giving out that `copyright` file inside the image, and the source beside it, is enough for the three.

## To be decided

1. Whether the image also carries `firmware-intel-misc` and the microcode of the processors.
2. Who signs the image, and with which key. It can be the same one as for the [packages](UPDATES.md#who-can-do-it).
3. Whether it is published, and where.
