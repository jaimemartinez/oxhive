# Take a machine away

[Español](es/27-take-a-machine-away.md)

At the end of this chapter you will be able to take a machine out of Oxhive, as a file that other platforms read, and to check that it arrived whole. Read [Machines](10-machines.md) before. For the way in, see [Import](16-import.md).

A running Debian with a database, and the same one switched off, left as OVA and were started here again. VMware's OVF Tool opened an OVA, and VirtualBox imported one with identical disks. No machine was started in another platform. The buttons were pressed on a machine without a system in it;
the whole way of a disk alone is in a trial that is written and has not run yet.

## The idea: three files, three uses

![An OVA has the machine and its disks. qcow2 and raw have only the disks, for other tools](img/27-ways.svg)

| **What** | What is in it | Size | Choose it for |
|---|---|---|---|
| **The machine, as OVA** | The disks and a description: processors, memory, cards | Small if it is compressed | VMware, VirtualBox, or another Oxhive |
| **Its disks, as qcow2** | Only the disks | What is used | Proxmox VE, libvirt, anything with QEMU |
| **Its disks, as raw images** | Only the disks, byte by byte | The whole disk, also what is empty | Any other tool |

The file is not kept in the node. It is made while your browser fetches it, so the node needs no room for it, and your computer does.

An export is not a backup. A [backup](30-backups.md) is made by itself, is checked, and takes only what changed. Use an export to leave.

## Before you export

1. **Shut the machine down** if you can. It can be exported while it runs, and then its disks are as at one instant, like after a power cut. Our database started well from one of those. For the last trip, a machine that is off leaves no doubt.
2. If it is [suspended](25-suspend-and-memory.md), resume it and shut it down. Its memory does not travel.
3. Know a password that works on its screen. Its network card will be another one.

## Export the shop

1. On the page of `shop`, open **More actions** and choose **Export…**.
2. In **What**, choose the kind of file. With several disks as qcow2 or raw, **Which** lets you take only one.
3. For an OVA, **Compression**: **Smaller, starts later** reads the disks whole once before the download. **None, starts at once** makes a larger file.
4. Read **What stays behind**. It is written for this machine.
5. Press **Export**.

![The export dialog of web, which runs. It says that its disks will be SATA and its network cards Intel ones](img/27-export.png)

The page of the machine shows a panel **Export**. When the file is ready, the browser begins to download it. If it does not, press **Download** in the first 10 minutes. After that the export is cancelled, because the disks cannot stay frozen for ever.

Meanwhile a machine that is off cannot be started. One that runs goes on, and what it overwrites takes room in the data folder until the end.

The disk of 8 GiB of our trial made an OVA of 737 MiB compressed. Without compressing it was 2.0 GiB.

## Check it on the other side

At the end, **Activity** has a line like this:

```text
shop.ova, 737.5 MiB, SHA-256 33d8a22aa6e904b6b2a7589870e458013cd62976a86757c69b906505fa5425ee
```

Make the sum of the file where it arrived, and compare it:

```sh
sha256sum shop.ova
```

In Windows, in PowerShell:

```powershell
Get-FileHash shop.ova
```

If they are the same, not a byte changed on the way. If not, download it again.

Several disks without their machine come in one tar file, with their sums. Take it apart and check them all:

```sh
tar xf shop-disks-qcow2.tar
sha256sum -c SHA256SUMS
```

Then start it there, with the first one still off, and look at the same things as after an [import](16-import.md#the-first-start): that it starts, that it has network, and that everything is there. Keep the machine here, off, until the other one has worked for some days.

## What stays behind

| What | What to do |
|---|---|
| The TPM, and what it guards | With BitLocker, have the recovery key at hand |
| The memory of the UEFI firmware | If it does not start, choose its boot file by hand in the new firmware. In VirtualBox, turn on EFI yourself |
| [Devices](26-devices.md) and [folders](17-folders-of-the-node.md) of the node | Plug them in at the other side. Take out of the system what mounts the folders when it starts |
| [Snapshots](24-snapshots.md) and detached disks | Return to the snapshot, or attach the disk, before exporting |
| Network addresses of the cards (MAC), published ports | Set them again |
| Tags, notes, the automatic start, its backups | Write them down |

In an OVA the disks are on SATA and the cards are from Intel, because every platform has those. Most systems notice nothing. A Linux that names its disk `/dev/vda` in a file has to be corrected before it leaves. When an OVA comes back to an Oxhive, it brings what the others do not read, such as VirtIO.

## Every function

| In the page | What it does | Who | In the API |
|---|---|---|---|
| **Export…** | Asks what would stay behind | Administrator, **Download machines and their disks** | `GET /vms/{id}/export` |
| **Export** | Begins | The same | `POST /vms/{id}/export`, with `format` (`ova`, `qcow2`, `raw`), `disk` and `uncompressed` |
| **Download** | Fetches the file | The same | `GET /vms/{id}/export/file` |
| **Cancel**, **Cancel export** | Ends it. Nothing of the machine is lost | The same | `POST /vms/{id}/export/cancel` |

It is a permission of its own because everything inside a machine leaves with it. Who asked for it, and each download, are in the [audit log](../AUDIT.md).

A node exports four machines at once, at most.

## What goes wrong

**It is suspended, and its memory would stay here: resume it first.** Resume it, and shut it down.

**This machine is being exported: wait until its file has been fetched, or cancel it.** You asked for something that needs its disks.

**The guest wrote as usual and lost nothing, but what it overwrote could not be kept for the export: the data folder is full or too busy.** The machine is well, and the file is not whole. Make room, or shut the machine down first.

**Disk … has more than 2 TiB in it, the most that a VMDK of this kind can hold.** Take the disks as qcow2.

**The download was cut.** Press **Download** again in the 10 minutes that follow.

**It does not start in the other platform.** The same causes as in [the other direction](16-import.md#what-goes-wrong): the firmware, and then the driver of the disk.

## Try it

**1.** You export a machine that runs and has UEFI and a TPM. Which three things of **What stays behind** do you look at first?

<details><summary>Answer</summary>

The TPM: have the recovery key. The firmware: perhaps you have to choose its boot file by hand. And that it is running: shut it down, and that line goes away.

</details>

**2.** A colleague received `shop.ova` and it does not open. How do you know in a minute whether the file is to blame?

<details><summary>Answer</summary>

Ask for its SHA-256 and compare it with the one in **Activity**. If they are different, it was damaged or cut on the way. If they are the same, the file is as it left, and the fault is in what opens it.

</details>

**3.** Export a small machine as OVA, import it here again with another name, and start it with its network card taken out. What is different inside?

<details><summary>Answer</summary>

Its address of the card, and perhaps the name of the card. If you put its disk on SATA, the name of the disk: `/dev/sda` instead of `/dev/vda`. The files are the same. In our trial the database had exactly the same rows.

</details>

## To know more

- [Taking a machine to another platform](../EXPORT.md), the technical page: how the file is made without being kept.
- [From Proxmox and VMware](90-from-proxmox-and-vmware.md) says how each thing is called there.
- Next: [A drive of the system has failed](28-the-drives-of-the-system.md).
