# Bringing machines from other platforms

From Proxmox VE, and from VMware ESXi or vCenter: what machines there are there, what can come and what not, and what will be
different, said before anything comes. Then the machine is made here, with its disks and [its networks](#its-networks), one or [several at once](#several-at-once).
One of VMware can [start here while its disks still arrive](#starting-it-while-its-disks-arrive). The code is in `crates/oxhive-vm/src/manager/origin.rs`.

**From Proxmox VE it has been tried with a real one**, 9.3.1, with small Linux machines: [what was tried and what was not](#what-has-been-tried). **The only real VMware was an ESXi 7.0.0**, from which three small
Linux machines were brought: [two start here, one of them while its disk arrived](#a-real-esxi-700). The disk of the other one also came from it to a machine that was already running here. The rest was tried with servers made for the tests, which answer as the public documentation says. In both cases the first times should be with a machine that does not matter.

## The shortest way from Proxmox VE: one file

There, **Backup**, **Backup now**, with compression ZSTD. The file that comes out (`vzdump-qemu-….vma.zst`, in `/var/lib/vz/dump` for the storage *local*) is uploaded in **Import**, and
then **Create machine…** makes it with its name, its memory and all its disks in their order. No account of there is used and nobody chooses which file is which disk.

- **A backup of a machine that runs** is as if its power had been cut at that moment. With the guest agent installed and turned on there, Proxmox VE tells the file systems first, which is better.
  Best of all is with the machine off: what it writes after the backup does not come.
- **It is opened while it arrives**, so it is never twice in this node, nor needs room for the file besides: only for what the disks have written. Those disks become the ones of the machine, unless they go to
  another location, where they are copied. How much they will take is not known before, but the beginning of the file says the size of each one: before
  uploading, the page says up to how much it can be and what can be used here. 1 GiB is always left free, and if it does not fit it stops and leaves nothing.
- **The format has no sum of the data of the disks**, only of its headers. If the compression has one, as ZSTD made by Proxmox VE does, it is checked, and the page says which of the two it was.
- **What it starts from** (UEFI) comes from the memory of its firmware, because some systems, such as Debian, do not leave a loader where any firmware looks. Nothing else of that memory comes: the keys of Secure Boot are those of this node.
- What does not come is said before making the machine: its TPM, the memory that it had, and disks that were left out of the backup there.

What is not read, and what to do instead:

| | |
|---|---|
| Compressed with LZO | Make the backup again with ZSTD, GZIP or none |
| Kept in Proxmox Backup Server | It is not a file but pieces, perhaps encrypted. Make one backup of the machine to a storage of files, such as *local* |
| Of a container | Not possible. Make a container here and copy its data |

The file comes from outside, so another process understands it, which has no files, no network and no keys, only what arrives and what it answers
(`crates/oxhive-files/src/vma.rs`, written from [the description of the format](https://git.proxmox.com/?p=pve-qemu.git;a=blob;f=vma_spec.txt)); and what it answers is checked again.

## What happens to the other platform

Nothing. It is only read: no machine is switched off, changed or deleted there, and no snapshot or backup is made. When the machine works here,
the person who takes care of the old one decides what to do with it. The page reminds that both should not run at once on the same network.

ESXi lends the disks of a machine while they are read (`ExportVm`, the same as OVF Tool uses), so meanwhile it cannot be started there. They are given
back at the end, also if something fails, and if this node goes out ESXi takes them back by itself in minutes. vCenter writes it in its list of tasks.

## What can come

| | Proxmox VE | ESXi and vCenter |
|---|---|---|
| Account | One with the role `PVEAuditor` over `/`, or a token of it | The *Read-only* role. For the disks, also the permission *vApp, Export*. To start while they arrive, [two more](#starting-it-while-its-disks-arrive) |
| List and definition | Yes | Yes |
| Disks of a machine that is off | From files that a person exports there and uploads here | They come by themselves |
| Disks of a machine that runs | The same, with what they had when they were exported | No: reading them needs a snapshot there. The person shuts it down |

Proxmox VE has no way of giving a disk to an account that only reads. Its own importer is in the other direction, and what it has for backups
[makes a backup there](https://pve.proxmox.com/pve-docs/api-viewer/) and needs an account that can do more. So each disk is a file (qcow2, raw or VMDK) that is chosen
in its place, and it is refused if its size is not that of the disk: two disks in the wrong order would be a machine that starts badly, or not at all.

It says why a machine cannot come: containers, machines for another processor, disks that are encrypted there or that are whole drives of the network (RDM), and more than five disks, which are the ones that a machine can have here.

ESXi and vCenter from the version 6.0 on; one that refuses the first question, as an older one may, is said to do so, with its own words. Each one is spoken to as what it is, up to 6.7: one property that its version does not know is enough
for it to answer nothing, and it only says the name of a kind of device to whoever speaks a version that has it. The TPM came in 6.7 and the NVMe controller in 6.5. A device that came later is listed, before bringing the machine, as one of a kind that is not known here.

A machine whose storage is missing there has little more than a name: the list says that its server cannot read it, it cannot be chosen, and nothing is shown of it that was not read.

While the disks of VMware arrive, the page says how much came, and the whole size as the most that there can be: what is empty in them is not sent, so it may end long before. Then it says that the disks are made here.

## What does not come, and what changes

It is on the page before the button, for that very machine: its snapshots, devices of its node, discs, folders and options written by hand stay there. Inside, the
disks may have another name, and the network card is another one with another address. **A Linux whose network is set for the old card starts without
network**: by the address of the card, as cloud-init leaves it, or by its name. Somebody enters by the screen, with a user and a password of the machine, and sets it
for the new one, in `/etc/netplan`, `/etc/network/interfaces` or wherever that system keeps it; `ip link` says its name and its address. It is better to be sure of that password before. Its card is of the
[same model](NETWORKS.md#the-card-that-a-machine-sees) that it had, or the nearest one here, so its system has the driver. The page offers VirtIO later, where it is better. Its firmware stays too: one that started with BIOS there, as all of
those of 32 bits do, starts with BIOS here. If that platform said exactly which system it has, the machine gets it in *System*, and its page knows [what is recommended](SYSTEMS.md) for it. The TPM that it has there stays there, and it is said before bringing it: here it gets a new one, so
BitLocker asks for its recovery key. The machine is not started, unless it was asked for.

## The controller of its disks

The system of a machine only starts if it has the driver of the controller of its first disk. So each disk gets here the same one that it had, where QEMU does it well, and then nobody installs anything before the first start:

| There | Here | Why |
|---|---|---|
| VMware Paravirtual (PVSCSI) | The same one | Its driver is in Linux and in the disc of Windows Server 2022. An older Windows that started from it there has the one of VMware Tools, and with that one it was not tried. [What it does worse](#the-controllers) |
| LSI Logic SAS | SATA, with a warning | QEMU has one like it (SAS1068), but in our trial with Debian 13 the machine read broken data from it when it started with BIOS, and a Linux that started from SATA did not see its second disk on it |
| SATA (AHCI) | The same one | |
| VirtIO, in Proxmox VE | The same one | |
| LSI Logic Parallel, BusLogic | SATA, with a warning | QEMU imitates another chip of LSI, with [another driver](https://github.com/torvalds/linux/tree/v6.12/drivers/scsi/sym53c8xx_2). It had a fault that let a machine [out of its confinement](https://security-tracker.debian.org/tracker/CVE-2024-6519), corrected in 2025, and its own source says that part of it does not work well |
| NVMe | SATA, with a warning | QEMU 10.0 [cannot move a running machine](https://gitlab.com/qemu-project/qemu/-/blob/v10.0.2/hw/nvme/ctrl.c) with it, nor keep its memory |
| Other controllers of Proxmox VE (`lsi`, `lsi53c810`, `megasas`) | SATA, with a warning | The same, or not looked at |

- **With UEFI the first disk is on SATA**, with a warning: the firmware of Debian 13 for UEFI does not start from PVSCSI. The other disks keep theirs. With BIOS it starts from it.
- PVSCSI is kept for the machines that bring it. No new machine nor new disk can have it, because it is more that a machine could attack; QEMU goes on [confined](CONFINEMENT.md) as always.
- Each disk has a controller of its own, and they keep their order: the first one is the one that it starts from.
- They go with the machine when it is copied, backed up, restored, replicated or moved. A node with an earlier version of Oxhive refuses such a machine, and says why, instead of starting it badly. In an OVA the controller is written too.
- As with SATA, these disks are only taken out or put back with the machine off.
- **VirtIO is faster.** The page of the machine offers the change once it is here: a Linux has the driver already, and a Windows needs [some steps first](guide/15-windows.md#move-the-system-to-virtio). A disk can go back to the controller
  that it brought.

## Its networks

For each card of the machine there, one chooses here: NAT, a network of this node, a bridge, or none, with the same limits as in a new machine. If a network here has the name of the port group or bridge that it had there, it is already
chosen, and it is said; nothing else is guessed. On a distributed switch the name comes from vCenter; an ESXi alone gives only the identifier of the port group, so there it is chosen by hand. Its hardware address (MAC) can be kept, card by card: then the network inside a Linux and the reservations of a DHCP server go on being right, and two machines with the same address on
one network take it from each other, so the page asks to do it only if the other one stays off. One that a machine of this node already has, or another one that is on its way, is refused. A backup uploaded as a file gets one card with NAT.

## Several at once

They are marked in the list, and one window says what comes and what changes of each. The network, the place and whether they start are set once for all, and the cards of each one can be changed below. Before anything comes, the room for
all of them is added up for each place, with what other machines on their way still need; if it is not enough, none begins, and it says how much is missing. Then each one is a task of its own, with its progress and its cancel. **Two come
at a time** and the others wait for their turn, because ESXi [attends few connections](https://pve.proxmox.com/wiki/Migrate_to_Proxmox_VE). One that fails, or is cancelled, does not stop the others, and its line says why. A machine that
runs while its disks arrive keeps its turn until they are here. The queue is in the memory of Oxhive: if it restarts, those that had not started have to be asked for again, and nothing of them is left behind.

## Starting it while its disks arrive

The machine is off in VMware, and starts here in the time that its system takes. What it reads comes first, and the rest arrives behind. It is the same way as [starting from a backup](PROTECTION.md): each disk is marked as not whole, a process of
Oxhive gives QEMU the pieces that it asks for, and QEMU copies the rest. What it writes is only here. **VMware is only read**: there is no snapshot and no change.

What it needs there:

- **Three permissions besides *Read-only***: in the datastore, *Browse datastore* and *Low level file operations*, and for the machine, *vApp, Export*. The disk is read [as a file of the datastore](https://developer.broadcom.com/xapis/vsphere-web-services-api/latest/vim.FileManager.html),
  by pieces (`Range`), which `ExportVm` cannot do. An account without them is told which one is missing, and the machine can come whole as before. *Low level file operations* also lets the account write in that datastore. Nothing here writes, but VMware has none that only reads.
  Without *vApp, Export* it works, and nothing stops others from turning the machine on there.
- **The machine off, and each disk in one file of its own**: without snapshots, not encrypted, and not in vSAN, vVols, a drive of the network (RDM) nor split into files. Otherwise the page says why, and it comes whole. Thin and thick disks are the same.
- **A place here that is not a replicated one**, until it is whole.

What happens if:

| | |
|---|---|
| The connection is cut | The machine waits when it needs something that is not here, as with a slow drive, and its system gets no error. It is paused if it is long. It goes on by itself |
| Oxhive restarts | The process that reads is another one, and it goes on. The machine does not notice |
| The node restarts | The session was only in memory. The machine waits until somebody presses **Sign in…** in its page and writes the password again. Nothing is lost |
| The session ends there | The same |
| The certificate changes | Nothing more is sent. It is shown when signing in, and a person accepts it or not |
| The drive here fills up | The machine is paused. When there is room again its disks go on arriving, and somebody presses **Resume** |
| It is cancelled | The machine is deleted here. The one there is as it was |
| VMware goes away for ever | **What was written here since it started is lost with it**, because it is of use only on top of what did not arrive. While the machine runs, one can take out of it what it can still read. The page says so before starting it |

**If somebody turns the original on**, its disks change and what is still to come is no longer of the same moment. So:

- While the disks arrive, the machine there is lent (`ExportVm`), and VMware [does not let it be turned on](https://developer.broadcom.com/xapis/vsphere-web-services-api/latest/vim.HttpNfcLease.html). It is given back at the end.
- If the lending ends, as after a long cut, it may have been turned on meanwhile. Every 20 seconds, and before the last piece is taken for good, it is asked whether it is on, whether the list of events says that it was, and whether its files have
  the same size and date.
- If it was, the disks are marked **for ever** as ones that will not be whole, nothing more is taken, and the page says to delete the machine and bring it again. A disk is never called whole without that last question.
- **What cannot be avoided**: somebody who changes the files without turning it on and leaves their date as it was, or a server that has deleted its events and also gives the same date. And with *Read-only* nobody can stop another administrator.

Each disk is as VMware gave it by an encrypted connection, but **no sum is compared**: VMware only gives one for a disk that comes whole.

## How others do it

Read in December 2026, in what each one publishes. None of them was measured here.

| | Proxmox VE, import wizard | virt-v2v | Oxhive |
|---|---|---|---|
| Reads the disks by | `/folder` of the datastore, by pieces | `/folder`, VDDK, SSH or files | `ExportVm`, whole, or `/folder`, by pieces |
| Account | [An administrator](https://pve.proxmox.com/wiki/Migrate_to_Proxmox_VE) | [A role of its own](https://libguestfs.org/virt-v2v-input-vmware.1.html), with a list of permissions | *Read-only* and the ones above. It says which one is missing |
| Its password | [Kept in a file](https://git.proxmox.com/?p=pve-storage.git;a=blob;f=src/PVE/Storage/ESXiPlugin.pm) for as long as the storage is there | In a file, for the command | Not kept |
| Certificate | [Can be left unchecked](https://pve.proxmox.com/wiki/Migrate_to_Proxmox_VE) | [Can be left unchecked](https://libguestfs.org/virt-v2v-input-vmware.1.html) | Always: by an authority, or by a fingerprint that a person compared |
| Start while it arrives | Yes, *live import*. If it fails, [what was written is lost](https://pve.proxmox.com/wiki/Migrate_to_Proxmox_VE) | No | Yes. It survives a cut, a restart and a session that ends |
| The original is turned on meanwhile | It says that it has to stay off | It has to be off | It cannot be, while it is lent; otherwise it is noticed |
| Networks | A bridge and a model for each card | [A map](https://libguestfs.org/virt-v2v.1.html) of networks or addresses | For each card, with its address if it is wanted |
| Several at once | Each one is asked for apart; it advises [four disks at most](https://pve.proxmox.com/wiki/Migrate_to_Proxmox_VE) | One for each command | Marked in the list, with a queue |
| Drivers of Windows | Only IDE or SATA start without preparing it | Puts VirtIO in by itself | The same controller that it had, with BIOS |
| vCenter | Slower, and advises ESXi | Yes | Yes |

virt-v2v does one thing better: it changes the system inside, so a Windows has VirtIO from its first start. Oxhive does not write inside the disks of anybody.

## Certificates and passwords

- The connection is always encrypted, and the password is not sent until the certificate is good. If this node does not trust it, which is usual, because both
  platforms make their own, the page shows its fingerprint and **a person compares it with the one there**. From then on only that certificate is good, and if it changes nothing is sent.
- vCenter sends to the ESXi that has the machine for its disks. That one is accepted if it has the certificate that vCenter says, or one that this node trusts. The session of vCenter is not sent to it.
- The password is used once, to sign in, and is not kept, not even for a machine that is running while its disks arrive: if the session ends, it is asked for again. The session, or the token, is only in the memory of this node, for whoever connected, and is forgotten after half an
  hour without use or when it restarts. It is not in the log or in any file. The audit log only has the address, the account and the fingerprint that was accepted. A user with a second factor needs a token.
- If the account can do more than read, the page says so.
- Only an administrator of everything can connect, and only from the page of the node itself: whoever writes an address makes this node call it. Its own addresses are refused.

## What comes from there is not trusted

Names are only shown, without marks that change the text around them, and never are paths. Answers have a limit of size, and XML with entities is refused. The disks go through the same path as
an [image that somebody uploads](../README.md): the header is read first, one that names other files is refused, and QEMU only converts them confined. If ESXi says the sum of a disk, it is
compared; a disk that arrives short is refused. The data folder is never filled: 1 GiB is always left free.

## What others get wrong

- They ask for the administrator of the other platform, because it is easier, and keep the password.
- They accept any certificate, or offer a box to skip the check.
- They switch the machine off there by themselves, or leave a snapshot that nobody deletes.
- That Windows will not start, or that the network will be another one, is found out afterwards.

## What has been tried

With Proxmox VE 9.3.1, installed for this on Debian 13 in a throwaway machine, and accounts that only read (`crates/oxhive-vm/tests/real/proxmox.py`; one whole run, without failures).

**A Debian 13 with two disks** (BIOS, 3 GiB of system and 2 GiB of data, ext4, SCSI there), with 240 files whose SHA-256 was known and a database that wrote without stopping.
It was brought and started here in three ways. In all of them every file was as it was, and the database was whole, without a gap and with at least all that was surely saved before copying:

| How it came | Surely saved before | Found here |
|---|---|---|
| Its disks, exported while it ran | 930 rows | 4016 |
| Its backup, made while it ran | 5476 | 8569 |
| Its disks, exported when it was off, chosen in the page with a browser | 10317 | 13363 |

In all three **its network had to be set by hand inside**, because cloud-init had tied it to the old card.

**Its backups**, each uploaded as one file:

| | Size | Time to open it here | Sum of the data |
|---|---|---|---|
| ZSTD, made while it ran | 593 MiB | 14 s | Checked |
| GZIP, made when it was off | 635 MiB | 9 s | Checked |
| Without compression, made when it was off | 1284 MiB | 9 s | It has none, and it is said |

In the three, both disks were byte by byte those that `vma extract` of Proxmox VE takes out of the same file. Half of a ZSTD file, and one with a changed byte, were refused and left nothing.

**A Debian with UEFI and Secure Boot, without a loader in the usual place**, starts here from its backup, with Secure Boot on. With its disk alone it did not answer in 3 minutes: it needs what comes from the memory of its firmware.

**The rest**: another certificate, a wrong password and a wrong secret are refused; an account that can do more is told; a container is listed and cannot come; two disks in the wrong order are
refused. Afterwards the settings of those three (the Debian with two disks, the one defined as Windows and the container) and the snapshots of the first two were the same there, everything asked there
except signing in only read, and neither the password nor the secret was in the log or in the data folder, without looking inside the disks.

**Not tried from Proxmox VE**:

- A real Windows. One defined as Windows 11, with UEFI, Secure Boot and TPM, came with its definition right, but its disks were empty and it was not started.
- Disks larger than 3 GiB, or kept there in LVM, ZFS or Ceph: all were files of the storage *local*. What makes the backup or exports the disk is Proxmox VE.
- Uploading a real backup from the page: these were sent to the API, which is what the page calls.
- Backups with the guest agent, or of a machine with snapshots or with its memory saved.
- Proxmox VE 8 or older, a cluster of several nodes, and an account with a second factor.

### A real ESXi 7.0.0

Build 15843807, itself in a virtual machine, and without a vCenter that ran. Oxhive showed its certificate with the same SHA-256 that OpenSSL reads, and sent nothing more until it was accepted. Signing in, the list and what each machine has
worked. Two machines that were off were brought whole, without starting them meanwhile:

- **An Ubuntu Server 26.04 starts here at the first try**, up to its login: 1 core, 2 GiB, legacy BIOS, LVM, and a disk of 16 GiB in a vSAN of three hosts, two of them there, that was the difference with a snapshot. It came from the page in
  about 9 minutes, at 5 to 7 MB/s, and its disk had no error for `qemu-img check`. Its disk was on SATA instead of its own controller, and its card was vmxnet3, with NAT. It shut down when it was asked to, in less than 10 s. Its SSH answered after
  23 s through an open port; **in an earlier start it had not answered in 104 s, and it is not known yet why**.
- **One of the machines that vCenter makes for itself (vCLS) does not start here**, nor in QEMU alone: its kernel is made only for VMware and stops with a division by zero. It had 1 core, 128 MiB, legacy BIOS, a thin disk of 2 GiB and no network
  card. Its disk arrived whole, with its partitions and the file system inside, which only had the wrong count that a machine leaves when its power is cut. The list now says which ones look like that.
- **The start while the disks arrive, with that same vCLS**, whose system does not work here: so it proves the way that the disk comes, and not a system that uses it meanwhile. Its disk was one file of a VMFS datastore. The machine ran within seconds
  of pressing **Bring**. The ESXi was frozen for 51 s when 87 % was here: the page said that it did not answer, and it went on by itself. Then Oxhive was killed while the reader went on: QEMU was the same process, and the rest came in less than 26 s. In
  about 3.5 minutes all was here, `qemu-img compare` found it identical to the disk that had come whole before, and `qemu-img check` found no error. The session was not in its folder, in the logs nor in what the processes say of themselves.
- **A system that works while its disks arrive**: another Ubuntu Server 26.04, with one thin file of 16 GiB in a VMFS datastore, legacy BIOS, an LSI controller there (SATA here) and no network card. The machine ran within seconds, its system had
  begun with 2 % here, and it asked for the user between 105 and 130 s after pressing **Bring**, with 5 % here. Whole first, a disk of the same size had taken about 9 minutes to come, and then between 16 and 19 s to start. The rest came at 5 to 6 MB/s.
  Nobody has signed in or worked in it yet.
- The Ubuntu, with its snapshot on vSAN, was not offered that start, and the reason that the page gave was right.
- While it starts it answers with error 503 for about a minute: the page says so, and to try again.
- The first time the list failed: something of the version 6.5 was asked for while it was spoken to as to a 6.0, and it refused all of it. No server made for the tests did that, and now they do, after looking up in which version came
  each thing that is asked for.
- A machine whose storage was missing there was shown with 0 cores and the wrong reason. Now, with one of the hosts of its vSAN off, it says that its server there cannot read it, because its storage may be missing or damaged, and its name is then its path. The network of a card on a distributed switch was
  shown as a long number: now it says what it should there, without vCenter.
- That it tells of a TPM when it is spoken to as to a 6.7 is not proved: none of its machines had one.

### Several machines of a pretended ESXi

No real ESXi or vCenter. The server is `packaging/trial/pretended_esxi.py`, written from the public documentation: whatever a real one does in another way was not seen. The trial is `packaging/trial/bring.py`, on Debian 13 with the
package installed, and it had no failure:

- Six machines with a disk of 1 GiB, of which 150 MiB written, over a line of 100 Mbit/s: two came at a time, in 57 s in all. One was cut there and another one cancelled while it waited; the other four came, and their disks were byte
  by byte those of there.
- Each card was where it was chosen, in a network of this node or with NAT. The address was the one of there only in the card where it was asked for, and that machine started. A network that this node does not have, and an address
  that another machine has, were refused before anything arrived.
- Forty machines of 8 GiB with 63 GiB free: it was said that they did not fit, and none came.
- Nothing was asked there except to sign in and out, to read, and the lease for reading the disks.

The list and the definitions were also read from [vcsim](https://github.com/vmware/govmomi/tree/main/vcsim) 0.56.2, the simulator of its own library, as ESXi and as vCenter. It gives no disks.

### Starting one while its disks arrive

With the same pretended ESXi and trial. What was tried with a real one is [above](#a-real-esxi-700). The node was a container with Debian 13 and the package, over the kernel of the computer that ran it. The machine was a Debian 13 with BIOS and two disks of 3 GiB, of which 2.1 GiB were
written, with its files' SHA-256 known. The line had 100 Mbit/s:

| | It answers by SSH | All is here |
|---|---|---|
| Started while its disks arrive, twice | After 66 and 76 s, with 6 and 8 % here | After 694 and 693 s, with three minutes of cut among them |
| Whole first, twice | After 154 and 168 s | After 141 and 155 s |

So it answers in less than half the time. The whole takes longer to come, because `ExportVm` leaves out what is empty and a file of a datastore does not. In those runs, and in others of the same trial:

- **The line was cut for three minutes.** The machine was paused, with the reason, and went on by itself. Its system wrote no error of its disks.
- **Oxhive restarted in the middle.** The machine wrote the time every second, and did not notice.
- **The session ended, and the certificate was changed.** The new one was shown before anything was sent. A wrong password was refused, and with the right one it went on.
  If its system asked for nothing meanwhile, only the copies stopped, and an earlier version then took it for an error of the drive here and never ended: an automatic test with QEMU does it now.
- **Oxhive, QEMU and the reader were killed at once.** The machine waited for somebody to sign in, and then ran with what it had written. The power of a drive was not cut in this trial.
- **The drive here had no room.** The machine was paused, and it was said. With room again the disks went on arriving, but the machine waited for somebody to press **Resume**.
  In another run its system wrote nothing meanwhile: the machine went on, and so did its disks once there was room. The page says it in both cases.
- **Somebody turned the original on.** It was noticed, the machine was paused for ever, and nobody could go on with it. Deleting it gave back what was held there.
- **At the end**, with the other side gone, every file was as it was there, also after starting the machine again, and what was written meanwhile was here. Its disks needed nobody, and had no error for `qemu-img check`.
- Neither the password nor the session was in a file, in the log or in what a process says of itself.

One level of virtualization deeper the same machine was so slow that its system stopped waiting for its own second disk, after 90 s, and did not finish starting. Whether a very slow line does the same was not tried.

### The controllers

The same pretended ESXi, container and Debian, with its two disks on each controller of VMware. In all of them it started the first time without touching it, with the driver of the controller of the table, and its files were the same. On PVSCSI, besides:
its disks stayed in while it ran, it was backed up, its copy kept the controller, and a disk was taken out and put back with it off. It went to VirtIO and back.

Which firmware of Debian 13 starts that Debian from which controller, in QEMU 10.0 alone:

| | PVSCSI | LSI Logic SAS | LSI 53C895A | NVMe | SATA |
|---|---|---|---|---|---|
| BIOS | Yes | **No** | Yes | Yes | Yes |
| UEFI | **No** | **No** | **No** | Yes | Yes |

**A Windows Server 2022**, of the copy for evaluation, installed in QEMU alone with BIOS and its only disk on PVSCSI, with the driver that its own disc brings and without VMware Tools:

- Brought on PVSCSI it started the first time, in 32 s and while its disk arrived, and `chkdsk` found it well. Brought on SATA, to compare, **it started too**.
- It went to VirtIO with the steps of [WINDOWS.md](WINDOWS.md).
- Going back to PVSCSI after having started without it, it did not start: Windows no longer loaded that driver so early. With the command of WINDOWS.md it started on PVSCSI again, with its files, and `chkdsk` found nothing.

**What PVSCSI does worse**: when a machine is paused because its disk could not be read or written, the request that was waiting is made again afterwards, and QEMU 10.0 then tells PVSCSI that it did not end well, although its data is right
(it [counts what it has moved](https://gitlab.com/qemu-project/qemu/-/blob/stable-10.0/hw/scsi/scsi-disk.c) twice). Linux asks again by itself, except for what it reads ahead: of that it writes `I/O error, dev sda … op 0x0:(READ) flags 0x80700`, and it reads
it again when somebody needs it. In four cuts of the connection it wrote one to three of those lines each time, and no file system had an error; in the cut after which all the files were compared, they were as they were there. With SATA there was no such line. What a Windows says of it was not tried.

**Not tried with a real VMware**: turning the original on or the session ending meanwhile, a Windows, UEFI, NVMe, a TPM, several at once, a vCenter, and any other version. **Not tried at all**: a Windows with VMware Tools, with UEFI, or that was on LSI Logic SAS; moving one with PVSCSI between two real computers; a larger disk than those; and several at once from Proxmox VE.

## What it does not do

- Disks of a machine that runs there. It has to be off; with the start while they arrive, for as long as one takes to press the button.
- Starting one of Proxmox VE while its disks arrive: an account that only reads cannot read them there.
- Drivers inside a Windows. It starts with those that it has.
- What was used for each function: [Proxmox VE API](https://pve.proxmox.com/pve-docs/api-viewer/), [qm.conf](https://pve.proxmox.com/pve-docs/qm.conf.5.html) and the
  [vSphere Web Services API](https://developer.broadcom.com/xapis/vsphere-web-services-api/latest/).
