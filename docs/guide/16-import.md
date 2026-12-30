# Import

[Español](es/16-import.md)

At the end of this chapter you will be able to bring to Oxhive a machine that lives in VirtualBox, VMware, Proxmox VE or Hyper-V, and to make a machine from a disk that you
downloaded. Before it, read [Machines](10-machines.md).

What is said here comes from the program, and what is said of the other platforms from their own pages, linked beside each one and read in December 2026. A trial with every
kind of file, and with a machine exported by a real VirtualBox, is written and has not run yet.

## What travels and what does not

A machine is two things: its **disks**, where its system and its data are, and its **settings**, which say how many processors it has and so on. The disks are what
matters. The settings can be written again in a minute.

![Export in the other platform, upload, create the machine, and start it. The first one stays switched off until you are sure](img/16-journey.svg)

| File | What is inside | Who makes it |
|---|---|---|
| `.ova` | The disks and a description: name, processors, memory | VirtualBox, VMware |
| `.vmdk` | A disk | VMware, VirtualBox |
| `.vdi` | A disk | VirtualBox |
| `.vhd`, `.vhdx` | A disk | Hyper-V |
| `.qcow2` | A disk | QEMU, Proxmox VE, the cloud images of Linux |
| `.img`, `.raw` | A disk, byte by byte | Many programs |

None of them brings the snapshots, the network it was connected to, the network address of its card (MAC), or the TPM that opens an encrypted disk.

## Straight from the other platform

If the machine is in VMware ESXi, vCenter or Proxmox VE, and the node reaches that server, you may need no file. In **Images**, **Disk images**, press **From another platform…**. It is only for the administrator of everything.
From a real VMware only three small Linux machines were ever brought, one of them started while its disk came: try first with one that does not matter. Leave there the ones that are called vCLS: vCenter makes them for itself, and they only start in VMware.

1. Write the address of the server, and a user. One that only reads is better, and the dialog says which permissions it needs. The password is used to sign in and is not kept.
2. The page shows the **fingerprint of its certificate**. Compare it with the one that is shown there, and go on only if it is the same.
3. The list of its machines comes. Shut down there, in order, the one that you want.
4. Press **Look…** beside it. The window says what comes, what does not, and what will be different.
5. For each **network card**, choose where it goes here: **NAT**, a network of this node, or a bridge. One of here with the same name is already chosen. Mark **Keep its hardware address** if the network inside is set for
   that address, or if a DHCP server gives it always the same one. Only do it if the first machine stays off.
6. Press **Bring**.

The disks of VMware come by themselves. For Proxmox VE, export each one to a file and upload it, or upload [one backup of the machine](../BRING.md#the-shortest-way-from-proxmox-ve-one-file) in this same page, which brings all.

**The disks keep the controller that they had there**, when there is one like it here (VMware Paravirtual and SATA). So the system starts without anybody installing a driver. If the window says that a disk will be on SATA instead, a Windows may
stop with `INACCESSIBLE_BOOT_DEVICE`: see [below](#what-goes-wrong). Later, the page of the machine offers VirtIO, which is faster. For a Windows, [follow the steps](15-windows.md#move-the-system-to-virtio).

### Several at once

Mark the machines in the list and press **Bring the 3 selected…**, which says how many they are. You set once what is common to all, and below you see each one. They come two at a time, and each has its progress and its **Cancel**. If one fails, the
others go on. If there is no room for all of them, none begins, and the page says how much is missing.

### Start it before its disks arrive

Only from VMware. Mark **Start it now, while its disks arrive**. The machine starts here at once, and what it reads comes first. For someone who waits for a shop to open again, this is the difference between minutes and hours.

Know this before you mark it:

- **Until all has arrived, this machine needs the other server.** If that one is lost for ever, or somebody turns the first machine on, what this one wrote since it started is lost.
- If the connection is cut, the machine waits and goes on by itself.
- If the node restarts, or the session there ends, its page has a button, **Sign in…**. Write the password again and it goes on.
- Until then it cannot be backed up, copied nor moved. Make its first backup as soon as it can.
- If the box is grey, the page says why. The machine can come whole.

[Bringing machines from other platforms](../BRING.md) says all that it does, and what was tried.

## Before you export

Do this while the machine still works in the other place:

1. **Make a backup** there, and leave the first machine as it is. Nothing here deletes it.
2. **Write down** its firmware (BIOS or UEFI), its address, if it is fixed, and which services start in it.
3. **Know a password that works on its screen.** The network may not work on the first start.
4. **Take away its snapshots** in the other platform. A disk that depends on another file is refused here.
5. If its disk is encrypted with BitLocker, have the **recovery key** at hand. The new machine has another TPM.
6. **Shut it down.** Do not suspend it. A disk copied while it was in use is like one after a power cut.

## Get the file

**From VirtualBox.** In **File**, **Export Appliance**, choose the machine and a file that ends in `.ova` ([its manual](https://www.virtualbox.org/manual/ch01.html)). Or from a terminal:

```sh
VBoxManage export "shop" -o shop.ova
```

**From VMware.** The vSphere Client exports an OVF template, which is several files. For a single `.ova`, VMware has OVF Tool, for the command line
([its page](https://developer.broadcom.com/tools/open-virtualization-format-ovf-tool/latest)). If there is only one disk, you can also upload the `.vmdk` of the template alone, and write the
processors and the memory yourself.

**From Proxmox VE.** The disk of a machine is a volume, and `pvesm path` says where it is ([its manual](https://pve.proxmox.com/pve-docs/chapter-pvesm.html)). On that node, with
the machine off and the name of its volume:

```sh
qemu-img convert -p -O qcow2 "$(pvesm path local-lvm:vm-100-disk-0)" shop.qcow2
```

It only reads the volume. If the machine has two disks, do it with both.

**From Hyper-V.** Take the `.vhdx` of the machine, once it is off and without checkpoints.

## Bring it

In **Images**, open the tab **Disk images**. The page has the title Import, and two ways to bring a file:

- **Upload image**, or drop the file on the page. Leave the page open until it ends.
- **From an address…**, for a file on the web, such as a cloud image. The node downloads it, so you can close the browser. If the connection is cut, it goes on where it was, if the
  server allows it.

With an address, press **Look** first. The page says how large the file is, whether it fits, and how it will be checked. Prefer **Its published sum**. A sum is a figure made
from the whole file, and it changes if a single byte does. If you choose **Do not check it**, the image is shown as **Not checked** from then on.

## Make the machine

1. Beside the image, press **Create machine…**.
2. Write its name, its processors and its memory. With an `.ova`, leave them empty and they are taken **From the image**.
3. In **Firmware**, choose the one that the system was installed with. An `.ova` of VMware says it. With another file, choose it yourself.
4. In **Disk bus**, leave **SATA, most compatible** for a system that lived somewhere else. It is slower than VirtIO, and needs no new driver in almost any system.
5. Leave **Configuration** in **None** for a machine that is already set up. It is for new [cloud images](11-templates-and-cloud-init.md).
6. Press **Import**.

The disk is converted to `.qcow2`, whatever it was. The page shows how far it is, and **Cancel** stops it. At the end the uploaded file is deleted, because the machine has its own copy.

## The first start

If the first machine is still on, take the network card out of the new one in **Edit…** before you start it. Two equal machines with a fixed address take it from each other, and both do the work.

Then look at its screen, in this order:

1. **Does it start?** If not, see [below](#what-goes-wrong).
2. **Does it have network?** The card is another one, often with another name inside. In Linux, `ip addr` shows it. A file that names the earlier card, such as `ens192`, has
   to be corrected. The same with one that names the earlier address of the card, as cloud-init leaves it in `/etc/netplan`: the card stays off, and the machine has no network.
   Enter by its screen, look at the name and the address with `ip link`, and write the new ones in that file. The [model of the card](10-machines.md#network-cards) is
   the one that it had, or the nearest one, so the system has its driver. When VirtIO is better, the page of the machine offers to change it.
3. **Is everything there?** Look at the services and at the data.
4. **Take away the tools of the other platform**, such as VMware Tools or the VirtualBox Guest Additions, and install the [guest agent](10-machines.md#the-guest-agent).
5. **Make its first [backup](30-backups.md).**

When it has worked for some days, delete the one of the other platform. Not before.

## What goes wrong

**It stays black, or says that there is nothing to start.** The firmware is probably the other one. Shut it down and change **Firmware** in **Edit…**. The disk does not change with it.

**It begins to start, and stops with a message about its disk or its root.** Its system does not have the driver of the disk. If you chose VirtIO, make the machine again with
**SATA**. A Linux may only carry the drivers of its first hardware: start its rescue entry and make its start image again (`update-initramfs -u` in Debian and Ubuntu, `dracut -f`
in Red Hat and its family).

**A Windows stops with `INACCESSIBLE_BOOT_DEVICE`.** It has no driver for the controller of its first disk. If it was on PVSCSI there, bring it from the server with **From another platform…**, which gives it the same one. If it
came on SATA because it uses UEFI or was on LSI Logic SAS, start the first one there again, add a SATA controller with a small disk to it, start it once so that Windows prepares that driver, shut it down, and bring it again.

**The image depends on another file: convert it to a single one first.** It has snapshots, or is half of a pair. Join them in the other platform and export again.

**This file only describes a disk kept in others: export it as an OVA or a single file.** A small `.vmdk` goes with a large one that ends in `-flat.vmdk`. Export the machine instead of copying its files.

**The file is compressed with gzip: decompress it first.** The same with xz, zstd, bzip2 and zip. On your computer: `gunzip`, `unxz`, `unzstd`, `bunzip2` or `unzip`.

**The image is encrypted.** The encryption is of the file, and not of the system inside. Take it away in the program that made it.

**The OVA is incomplete**, or **the OVA is damaged.** It was cut on its way, or while it was exported. Compare its size with the first one and upload it again.

**The OVA does not have the mark of its end.** This is not a failure: VirtualBox writes them so, and the machine is made. If it says that the contents of the disks could not be checked, compare the size of the file with
the original. To have them checked, export it again with its manifest.

**The OVF must describe exactly one machine.** Several were exported together. Export them one by one.

**The OVA has more than 5 disks.** Bring the disks one by one, or join some first.

**The format is not recognised; if it is a raw image, its name must end in .img or .raw.** Any file could be a raw disk, so it is only believed if its name says it.

**Not enough free space.** The uploaded file and the disk of the machine are together on the node until it ends. Choose another place in [Location](21-locations.md), or make room.

If an import fails, no machine is left, and the image stays in the list until you delete it.

## Several disks

An `.ova` brings all of its disks, up to 5. With single files, each one makes a machine. To put the second disk where it belongs, import it as a machine of its own and do not
start it. In the menu of its disk press **Detach…**, and then **Attach to another…**. Delete the empty machine at the end. [Change it while it runs](12-change-while-running.md) says more
of these two functions.

## Try it

**1.** A machine of VMware used UEFI. You import its `.vmdk` alone, and the dialog offers **Legacy BIOS**. What happens if you leave it?

<details><summary>Answer</summary>

It does not start, and nothing is broken. A disk alone does not say which firmware it needs. Shut it down, choose **UEFI** in **Edit…**, and start it.

</details>

**2.** Bring a cloud image of Debian **From an address…** with its published sum. What does the column **Checked** say? And if you upload the same file from your computer?

<details><summary>Answer</summary>

**Published sum** in the first case. Nothing in the second: the node cannot know where your file comes from.

</details>

**3.** The machine that you brought works. The one in the other place is off. Somebody turns it on by mistake. What can happen?

<details><summary>Answer</summary>

Both have the same name, and the same address if it is fixed. The clients reach one or the other by chance, and orders are written in both. Take away the network card of the first one,
and its automatic start, as soon as the new one works.

</details>

## Every function

| Function | What it is for, and its limits | Who may use it |
|---|---|---|
| **Upload image** | A file of your computer: `.qcow2`, `.img`, `.raw`, `.vmdk`, `.vdi`, `.vhd`, `.vhdx`, `.ova` | Administrator of all, or whoever may manage images |
| **From an address…** | The node downloads it. Two at the same time, and 1 GiB of the drive always stays free | The same |
| **Go on**, **Try again**, **Remove** | For a download that stopped | The same |
| **From another platform…** | Machines of Proxmox VE, ESXi or vCenter, one or several, two at a time | Administrator of everything |
| **Create machine…** | Name, **Processor**, **Memory**, **Made for**, **Firmware**, **Disk bus**, **Location**, **Initial configuration** | Administrator of all |
| **Cancel** | Stop an import. The image stays | Administrator of all |
| **Delete…** | Delete the image | Administrator of all, or whoever may manage images |

For programs:

| Call | |
|---|---|
| `GET /imports` | The images, and how far each import is |
| `PUT /imports/{name}` | Upload one |
| `POST /imports/{name}` | Make a machine from it |
| `POST /imports/{name}/cancel` | Stop it |
| `POST /origins`, `POST /origins/{origin}/machines/{machine}` | Connect to another platform, and bring a machine |
| `DELETE /imports/{name}` | Delete the image |
| `POST /downloads/look`, `POST /downloads` | Look at an address, and download from it |

**Made for** is for images of [ARM](../ARM.md).

## To know more

- [From Proxmox and VMware](90-from-proxmox-and-vmware.md): what each thing is called here.
- [Images from their address](../IMAGES.md): which addresses the node may ask, and why not all.
- [Windows](15-windows.md): the drivers that it needs.
