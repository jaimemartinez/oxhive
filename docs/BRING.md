# Bringing machines from other platforms

From Proxmox VE, and from VMware ESXi or vCenter: what machines there are there, what can come and what not, and what will be
different, said before anything comes. Then the machine is made here, with its disks. The code is in `crates/oxhive-vm/src/manager/origin.rs`.

**It has only been tried against servers made for the tests**, which answer as the public documentation of each platform says. No
real Proxmox VE, ESXi or vCenter has been used yet, so the first times should be with a machine that does not matter.

## The shortest way from Proxmox VE: one file

There, **Backup**, **Backup now**, with compression ZSTD. The file that comes out (`vzdump-qemu-….vma.zst`, in `/var/lib/vz/dump` for the storage *local*) is uploaded in **Import**, and
then **Create machine…** makes it with its name, its memory and all its disks in their order. No account of there is used and nobody chooses which file is which disk.

- **A backup of a machine that runs** is as if its power had been cut at that moment. With the guest agent installed and turned on there, Proxmox VE tells the file systems first, which is better.
  Best of all is with the machine off: what it writes after the backup does not come.
- **It is opened while it arrives**, so it is never twice in this node, nor needs room for the file besides: only for what the disks have written. Those disks become the ones of the machine, unless they go to
  another location, where they are copied. How much they will take is not known before; the page says what is free, 1 GiB is always left, and if it does not fit it stops and leaves nothing.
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
| Account | One with the role `PVEAuditor` over `/`, or a token of it | The *Read-only* role. For the disks, also the permission *vApp, Export* |
| List and definition | Yes | Yes |
| Disks of a machine that is off | From files that a person exports there and uploads here | They come by themselves |
| Disks of a machine that runs | The same, with what they had when they were exported | No: reading them needs a snapshot there. The person shuts it down |

Proxmox VE has no way of giving a disk to an account that only reads. Its own importer is in the other direction, and what it has for backups
[makes a backup there](https://pve.proxmox.com/pve-docs/api-viewer/) and needs an account that can do more. So each disk is a file (qcow2, raw or VMDK) that is chosen
in its place, and it is refused if its size is not that of the disk: two disks in the wrong order would be a machine that starts badly, or not at all.

It says why a machine cannot come: containers, machines for another processor, disks that are encrypted there or that are whole drives of the network (RDM).

## What does not come, and what changes

It is on the page before the button, for that very machine: its snapshots, devices of its node, discs, folders and options written by hand stay there. Inside, the
disks may have another name, and the network card is another one with another address. Windows needs the VirtIO driver for it. The TPM is a new one, so
BitLocker asks for its recovery key. The machine gets one network card with NAT and is not started: its networks are chosen first.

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

## What it does not do

- Disks of a machine that runs, or with little time off: the whole copy is made with the machine off.
- More than one machine at once from the same button, or choosing the networks before.
- What was used for each function: [Proxmox VE API](https://pve.proxmox.com/pve-docs/api-viewer/), [qm.conf](https://pve.proxmox.com/pve-docs/qm.conf.5.html) and the
  [vSphere Web Services API](https://developer.broadcom.com/xapis/vsphere-web-services-api/latest/).
