# Devices of the node

[Español](es/26-devices.md)

At the end of this chapter you will be able to give a machine a USB device or a card of its node, to start it from one, and to say what the machine loses in exchange. Read [Machines](10-machines.md) before.
You need a node with Linux.

It was tried with devices that are not real: two USB drives, a keyboard, a network card and an NVMe drive, all made by QEMU in a node that was itself a virtual machine. No real device was tried, and no graphics card. It was asked through the API;
a trial that presses the page is written and has not run yet.

## The idea: only one can have it

A machine usually gets devices that Oxhive makes for it: a disk that is a file, a card that is a program. Sometimes it needs a real one: the key of a license, a serial adapter, a drive with files, a graphics card.

A real device cannot be shared. While a machine has it, neither the node nor another machine does.

![A USB drive given to web. db cannot have it, and a card that the node uses is refused](img/26-who-has-it.svg)

In exchange, the machine is tied to that node:

- It cannot move to another node, running or off.
- [High availability](62-high-availability.md) cannot protect it.
- It cannot be [suspended](25-suspend-and-memory.md), nor have snapshots with its memory.
- Its backups and its snapshots have its disks, and nothing of what is in the device.

All this comes back when you take the device away. If you only need the files of a USB drive, it is often simpler to copy them to a disk of the machine, or to use a [folder of the node](17-folders-of-the-node.md).

## Prepare the node

A small service hands over the devices. If the panel says **Devices are not given on this node**, start it:

```sh
sudo systemctl enable --now oxhive-devices.socket
```

USB devices need nothing else. Cards also need the IOMMU of the processor, a part that keeps the card inside the memory of its machine. It is turned on in the firmware of the node, where it is called VT-d or AMD-Vi. Without it no card is given.

## Give a USB device

`web` needs a USB drive that is plugged in the node.

1. On the page of `web`, in **Devices**, press **Give…**.
2. Choose the drive in the list. If you do not know which one it is, unplug it and plug it in again: the list looks every two seconds, and marks it with **plugged in just now**.
3. Choose how it is known:
   - **This device, in any port**. By its serial number. It is found wherever you plug it.
   - **One of this model, only in the port where it is now**. For a device without a serial number, or when two have the same one.
4. **Start the machine also when it is not there**: mark it if the machine can work without the device.
5. Read what is lost, and press **Give**.

If the machine runs, the device appears in it at once. If it is off, the panel says **Ready for its start**.

**How to know that it went well.** The panel says **Plugged in**, and the system inside sees a new device. In Linux, `lsblk` shows a drive.

### If somebody unplugs it

The machine goes on, and for its system it is as when a drive is pulled out of a computer: what was not written is lost. The panel says **Not there**. When it is plugged in again, also in another port, the machine gets it back by itself. It took 2.2 seconds in the trial.

### Take it away

In the menu of the device, **Take away…**. If it is a drive and the machine runs, eject it first inside its system. The node has it again in a moment.

## Give a card

It is the same, with three differences:

- The machine has to be off, to give it and to take it away.
- A card is known by its slot. If you move it to another slot, give it again.
- All the memory of the machine is set aside from the start, because the card may write in any part of it. A machine with a lot of memory takes longer to start.

The parts of a card that cannot be kept apart go together, such as the picture and the sound of a graphics card. In the trial, the network card had two parts, and both went to the machine.

The machine takes up to three USB devices, or two if its processor is ARM, and four cards. ARM nodes do not give cards.

> **Careful.** Before you give a graphics card, read [what the technical page says of them](../DEVICES.md#cards). The node does not get it back until it is restarted, and nobody has tried one here.

## Start from a device

A USB drive with an installer, or an NVMe drive with a system, can start the machine. There is nothing to choose if the disk of the machine is empty: the firmware tries its disk, the disc in its drive, and then the device.

If its disk already has a system:

1. In **Hardware**, press **Edit**.
2. In **Boot first from**, choose **A device of the node**. It is only there when the machine has one.
3. **Save**, and start it.

When you finish, put **Disk** again. The trial started a machine from a USB drive and from an NVMe drive, with BIOS and with UEFI. With the choice, it started from the drive and not from its disk. Without it, from its disk.

## The devices of a node

In **Nodes**, **Devices** has all of them, with who uses each one:

| **Used by** | Meaning |
|---|---|
| The name of a machine | That machine has it, or it is set to have it |
| **The node uses it** | It cannot be given. Below, the reason |
| **Free** | It can be given |

What the node needs is refused: a drive that is mounted or part of a pool, a network card that is on, the screen of the node, a device that a program has open. A keyboard is given, with a warning: whoever sits at the node cannot use it there.

## Every function

| In the page | What it does | Who | In the API |
|---|---|---|---|
| **Devices**, in **Nodes** | All those of the node | Administrator, **Give devices of the node to machines** | `GET /devices` |
| **Give…** | Gives one | That, and **Change settings and disks** | `POST /vms/{id}/devices`, with `device` and `optional` |
| **Start also without it**, **Do not start without it** | Whether the machine needs it to start | Administrator, **Change settings and disks** | `PUT /vms/{id}/devices/{slot}`, with `optional` |
| **Take away…** | The node has it again | The same | `DELETE /vms/{id}/devices/{slot}` |
| **Start without it** | Starts once without what is missing | Operator, **Start, stop and pause** | `POST /vms/{id}/power/start-without-devices` |
| **Boot first from** | What the firmware tries first | Administrator, **Change settings and disks** | `boot` in `PUT /vms/{id}` |

| State | Meaning |
|---|---|
| **Plugged in** | The machine has it |
| **Ready for its start** | The machine is off, and it will get it |
| **Not there** | It is unplugged, or not in its slot |
| **Not given** | The node cannot give it now. Below, why |
| **Not known** | The service does not answer |

Permissions are in [People and roles](50-people-and-roles.md). Giving a device needs a role over the whole node, because with a drive goes everything that is in it.

## What goes wrong

**The machine does not start without its devices. … (drive): It is not plugged in.** The page offers **Start without it**. Or plug it in and start again. With the automatic start it is tried three times, because some devices take a while to appear.

**The node has it in use, in the folder …. Unmount it first.** The drive is mounted in the node. Unmount it there.

**The program … of the node is using it (sdb).** Close that program and try again.

**It is of machine 100: take it away from there first.** Another machine has it, or is set to have it.

**The node uses it for the network (…). Turn that connection off first.** Be sure that it is not the one by which you reach the node.

**Another one has the same serial number.** Two devices repeat it, which is common in cheap ones. Use the port.

**A machine with a card of the node keeps all its memory in its place, and the service of Oxhive is not allowed to do it: it needs LimitMEMLOCK=infinity, which the package sets.** The service was changed by hand, or Oxhive was not installed with its package.

**It does not say why.** Look at what the service wrote:

```sh
journalctl -u oxhive-devices -n 50 --no-pager
```

## Try it

**1.** `web` has a USB key of a license, and you want high availability for it. What can you do?

<details><summary>Answer</summary>

Not both. Another node does not have the key. Ask who sells the program for a license without a key, or by network. If there is none, keep the machine without protection and have a plan: a second key in another node, and the machine [restored](31-restore.md) there from its backup.

</details>

**2.** You restore the backup of a machine that had a USB drive. What does the new machine have?

<details><summary>Answer</summary>

Its disks. The backup has nothing of the drive, and the new machine has no device: give it one. If you restore over the same machine, it keeps the devices that it has now.

</details>

**3.** Give a USB drive to a machine that runs, pull it out, and plug it in another port. What do you see in the panel each time?

<details><summary>Answer</summary>

**Plugged in**, **Not there**, and **Plugged in** again after about two seconds, if you gave it as **This device, in any port**. With **only in the port where it is now** it stays in **Not there** until it is back in its port.

</details>

## To know more

- [Devices of the node](../DEVICES.md), the technical page: how a device is handed over, and what others do.
- Next: [Take a machine away](27-take-a-machine-away.md).
