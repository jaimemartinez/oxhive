# Bringing machines from other platforms

From Proxmox VE, and from VMware ESXi or vCenter: what machines there are there, what can come and what not, and what will be
different, said before anything comes. Then the machine is made here, with its disks and [its networks](#its-networks), one or [several at once](#several-at-once).
The code is in `crates/oxhive-vm/src/manager/origin.rs`.

**From Proxmox VE it has been tried with a real one**, 9.3.1, with small Linux machines: [what was tried and what was not](#what-has-been-tried). **No real ESXi or vCenter was ever used**, only
servers made for the tests, which answer as the public documentation says. In both cases the first times should be with a machine that does not matter.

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
| Account | One with the role `PVEAuditor` over `/`, or a token of it | The *Read-only* role. For the disks, also the permission *vApp, Export*. |
| List and definition | Yes | Yes |
| Disks of a machine that is off | From files that a person exports there and uploads here | They come by themselves |
| Disks of a machine that runs | The same, with what they had when they were exported | No: reading them needs a snapshot there. The person shuts it down |

Proxmox VE has no way of giving a disk to an account that only reads. Its own importer is in the other direction, and what it has for backups
[makes a backup there](https://pve.proxmox.com/pve-docs/api-viewer/) and needs an account that can do more. So each disk is a file (qcow2, raw or VMDK) that is chosen
in its place, and it is refused if its size is not that of the disk: two disks in the wrong order would be a machine that starts badly, or not at all.

It says why a machine cannot come: containers, machines for another processor, disks that are encrypted there or that are whole drives of the network (RDM).

## What does not come, and what changes

It is on the page before the button, for that very machine: its snapshots, devices of its node, discs, folders and options written by hand stay there. Inside, the
disks may have another name, and the network card is another one with another address. **A Linux whose network is set for the old card starts without
network**: by the address of the card, as cloud-init leaves it, or by its name. Somebody enters by the screen, with a user and a password of the machine, and sets it
for the new one, in `/etc/netplan`, `/etc/network/interfaces` or wherever that system keeps it; `ip link` says its name and its address. It is better to be sure of that password before. Its card is of the
[same model](NETWORKS.md#the-card-that-a-machine-sees) that it had, or the nearest one here, so its system has the driver. The page offers VirtIO later, where it is better. Its firmware stays too: one that started with BIOS there, as all of
those of 32 bits do, starts with BIOS here. If that platform said exactly which system it has, the machine gets it in *System*, and its page knows [what is recommended](SYSTEMS.md) for it. The TPM is a new one, so
BitLocker asks for its recovery key. The machine is not started.

## Its networks

For each card of the machine there, one chooses here: NAT, a network of this node, a bridge, or none, with the same limits as in a new machine. If a network here has the name of the port group or bridge that it had there, it is already
chosen, and it is said; nothing else is guessed. On a distributed switch of vCenter the card says only the identifier of its port group, so there it is chosen by hand. Its hardware address (MAC) can be kept, card by card: then the network inside a Linux and the reservations of a DHCP server go on being right, and two machines with the same address on
one network take it from each other, so the page asks to do it only if the other one stays off. One that a machine of this node already has is refused. A backup uploaded as a file gets one card with NAT.

## Several at once

They are marked in the list, and one window says what comes and what changes of each. The network and the place are set once for all, and the cards of each one can be changed below. Before anything comes, the room for
all of them is added up for each place, with what other machines on their way still need; if it is not enough, none begins, and it says how much is missing. Then each one is a task of its own, with its progress and its cancel. **Two come
at a time** and the others wait for their turn, because ESXi [attends few connections](https://pve.proxmox.com/wiki/Migrate_to_Proxmox_VE). One that fails, or is cancelled, does not stop the others, and its line says why. The
queue is in the memory of Oxhive: if it restarts, those that had not started have to be asked for again, and nothing of them is left behind.

## How others do it

Read in December 2026, in what each one publishes. None of them was measured here.

| | Proxmox VE, import wizard | virt-v2v | Oxhive |
|---|---|---|---|
| Reads the disks by | `/folder` of the datastore, by pieces | `/folder`, VDDK, SSH or files | `ExportVm`, whole |
| Account | [An administrator](https://pve.proxmox.com/wiki/Migrate_to_Proxmox_VE) | [A role of its own](https://libguestfs.org/virt-v2v-input-vmware.1.html), with a list of permissions | *Read-only*, and *vApp, Export* for the disks |
| Its password | [Kept in a file](https://git.proxmox.com/?p=pve-storage.git;a=blob;f=src/PVE/Storage/ESXiPlugin.pm) for as long as the storage is there | In a file, for the command | Not kept |
| Certificate | [Can be left unchecked](https://pve.proxmox.com/wiki/Migrate_to_Proxmox_VE) | [Can be left unchecked](https://libguestfs.org/virt-v2v-input-vmware.1.html) | Always: by an authority, or by a fingerprint that a person compared |
| Start while it arrives | Yes, *live import*. If it fails, [what was written is lost](https://pve.proxmox.com/wiki/Migrate_to_Proxmox_VE) | No | No |
| Networks | A bridge and a model for each card | [A map](https://libguestfs.org/virt-v2v.1.html) of networks or addresses | For each card, with its address if it is wanted |
| Several at once | Each one is asked for apart; it advises [four disks at most](https://pve.proxmox.com/wiki/Migrate_to_Proxmox_VE) | One for each command | Marked in the list, with a queue |
| Drivers of Windows | Only IDE or SATA start without preparing it | Puts VirtIO in by itself | SATA, as in the first |
| vCenter | Slower, and advises ESXi | Yes | Yes |

virt-v2v does one thing better: it changes the system inside, so a Windows has VirtIO from its first start. Oxhive does not write inside the disks of anybody.

## Certificates and passwords

- The connection is always encrypted, and the password is not sent until the certificate is good. If this node does not trust it, which is usual, because both
  platforms make their own, the page shows its fingerprint and **a person compares it with the one there**. From then on only that certificate is good, and if it changes nothing is sent.
- vCenter sends to the ESXi that has the machine for its disks. That one is accepted if it has the certificate that vCenter says, or one that this node trusts. The session of vCenter is not sent to it.
- The password is used once, to sign in, and is not kept. The session, or the token, is only in the memory of this node, for whoever connected, and is forgotten after half an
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

**Not tried**: a real ESXi or vCenter of any version, a Windows, a disk larger than 1 GiB, two machines with the same address asked for at the same moment, and several at once from Proxmox VE.

## What it does not do

- Disks of a machine that runs, or with little time off: the whole copy is made with the machine off.
- Drivers inside a Windows. It starts with those that it has.
- What was used for each function: [Proxmox VE API](https://pve.proxmox.com/pve-docs/api-viewer/), [qm.conf](https://pve.proxmox.com/pve-docs/qm.conf.5.html) and the
  [vSphere Web Services API](https://developer.broadcom.com/xapis/vsphere-web-services-api/latest/).
