# Devices of the node

A machine can have USB devices of its node: a drive, a security key, a printer, a serial adapter, a
license key. It can also have the cards inside: graphics, network, NVMe drives, controllers. They are chosen
by what they are and what they do, in *Devices*, in the page of the machine.

## How it is used

*Give…* shows what is plugged in, with its name, what it does and where it is. Whoever does not know
which one it is unplugs it and plugs it in again: the list looks every two seconds and shows it. Those
that cannot be given are there too, with the reason. If the machine is running, the device appears in it at once.

Before accepting it says what is lost:

- The machine does not move to another node, running or off, until its devices are taken away.
- High availability cannot protect it, because another node could not start it as it was.
- Backups and snapshots have the disks of the machine, and nothing of what is in the device.
- The node and the other machines cannot use it.

A machine takes up to three USB devices, or two if its processor is ARM, and four cards. [Cards](#cards) are
only given and taken away while it is switched off.

Giving one needs the permission *Give devices of the node to machines* and that of changing the machine
([ACCESS.md](ACCESS.md)): with a drive goes everything that is in it. Taking it away needs only the second.

## Which one it is

The numbers that Linux gives to a device change each time it is plugged in, so nothing is remembered by them.

- **By itself.** Its maker, its model and its serial number. It is found in any port.
- **By its port.** Its maker, its model and the port, told from the controller outwards. For those without a
  serial number, or with one that others repeat, which is common in cheap ones.

If two that are plugged in have the same serial number, that number does not choose any: it is said, and the
port has to be used. A device of another model in the same port is not given in its place.

Cards are only known by their slot, told by the way that leads to it: the numbers of their addresses change when
another card is added. If one is moved to another slot, it has to be given again.

## When it is not there

- **At the start.** The machine does not start without it in silence: it says which one is missing and why, and
  the page offers to start without it. Each device can also be marked as not needed. With the automatic start,
  what is missing is tried again three times, because after switching on some take a while to appear.
- **While it runs.** If a USB device is unplugged, it is unplugged from the machine too, and when it comes back it is given
  again without anybody asking. It is looked at every two seconds. For its system it is a device that was
  unplugged: what was not written is lost, as in any computer.

## Starting from one

A machine can start from a drive that it was given, by USB or NVMe, with UEFI and with a legacy BIOS. It is tried after its disks and
the disc in its drive, so an installer in a USB drive starts while the disk is empty, and what it installed starts afterwards. To start
from it with a system in the disk, choose *A device of the node* in *Boot first from*, in the settings of the machine. Its page says
what is tried, in its order. Only what can hold a system goes first: USB drives, NVMe drives and drive controllers. A network card is always
tried the last, because it takes a while. An older version of Oxhive does not know that choice, and starts the machine from its disk.

## What is refused

`oxhive-devices` looks at each one just before taking it, and does not give:

- A drive that the node uses: mounted, part of a pool, of a volume or of a RAID, as swap, or open by a program that wants it alone.
- A network card that is on, or is part of a bridge.
- The console of the node.
- A serial port, a camera or a disk that a program of the node has open, with the name of the program.
- One that another program uses through `libusb`, such as that of a UPS.
- One that another machine has. While the files of a machine cannot be read in such a way that it is not known which it has, none is given to any other.
- Hubs. What is plugged in them is given one by one.

A keyboard or a mouse is given, but it says that whoever sits at the node will not be able to use it there.

A program that opens a disk without asking for it alone, for example to copy it, is found only while it has it
open, and one that is not Oxhive could take a device that is free at the same moment.

## Cards

A card can read and write the memory of the whole node by itself. Only the IOMMU of the processor keeps it
within its machine, so without it no card is given: it is turned on in the firmware of the node (VT-d or AMD-Vi).
The list says why each one cannot be given:

- The IOMMU is off.
- **It shares a group.** The hardware cannot keep it apart from others, and it names them. Another slot may be
  enough. No patch of the kernel that pretends that they are apart is used.
- It is the screen of the node, or it has its console.
- Its network card is on or part of a bridge, a disk that hangs from it is in use, something plugged in its USB
  ports is in use, or a program has it open.
- It is divided in several (SR-IOV). The parts can be given.

The functions of a card that the hardware does not keep apart, such as the picture and the sound of a graphics card, go
together and the machine sees them as a single card. Each card has a port of its own (PCI Express), which some
drivers need, in a place that moves nothing else of the machine.

What changes in a machine with a card, which is said before accepting:

- **All its memory is set aside from the start**, because the card may write in any part of it. Starting takes longer
  with a lot of memory. It is waited for as long as what is set aside grows, the page says how far it is, and switching
  the machine off ends it at once. The limit is only raised for these machines. The [ceiling of its memory](RESOURCES.md)
  is the same as always, because this memory is counted once, set aside or not. In a test node, a machine of 1024 MiB with
  an emulated NVMe drive took 1079 MiB at most, its start included, of the 2112 MiB of its ceiling. The same one without
  devices, 41 MiB.
- **Some cards cannot be started afresh by themselves.** They may not work again until the node is restarted.
- **Graphics cards** need the machine to start with UEFI to show anything, and do not go back to the node until it is
  restarted, although other machines can have them. The drivers of the node fail often with a card that was already in
  use, and take the node with them. The machine keeps its screen in the page as well.

It works with QEMU 8.2 and later. Not on ARM, nor without KVM.

### How a card is handed over

QEMU can only open a card by its name in `/dev/vfio`. Newer versions can receive it open (`iommufd`), but QEMU 8.2 cannot, nor has
the kernel of Debian 13 what it needs. So it is done in the way that works in both:

- `oxhive-devices` puts the driver `vfio-pci` in the card, and lets the group of the VM manager open the node of that group in
  `/dev/vfio`. Everybody else cannot, and it lasts until the machine is switched off.
- [The confinement](CONFINEMENT.md) of each machine only includes the nodes of its own cards.
- The kernel allows only one program at a time to have a group open. That, and not a note, is what says that it is taken.
- Until QEMU opens it, a lock says that somebody is about to. If the VM manager dies in between, it is given back.
- The driver that each function had is written down before touching it, and put back afterwards, also if the
  service dies halfway or cannot take one of them.

## How it is done

`oxhive-devices` is a small service with root of its own. systemd starts it when somebody asks something at its socket,
and it ends by itself after a minute without questions. The VM manager asks when the page is open, and all the time while
some machine is set to have a device, also if it is off, to say whether it is there. It only answers the user of the VM manager, and
only to three questions: which there are, which of these are plugged in, and give me this one. It never takes a path or a number of the kernel.

To give one, it takes a lock on the device, looks at who uses it, keeps its disks closed to everybody else,
writes down that it had a driver, and takes it from its drivers. If something fails, it gives it back. Then it
hands it over open, and the VM manager hands it over to QEMU. This is for USB; cards are [above](#how-a-card-is-handed-over).

- **QEMU has no permissions in `/dev`.** It gets a descriptor for that device and for no other. The library
  that it uses, `libusb`, does not start without listing the numbers in `/dev/bus/usb` and without listening to
  what the kernel says about what is plugged in, so [the confinement](CONFINEMENT.md) of the machines lets them do
  those two things. They cannot open anything there.
- **Nobody has to remember who has it.** The lock belongs to what is open, and the kernel takes it away when the
  last one closes it. If the machine ends, QEMU dies or the VM manager does, `oxhive-devices` finds
  it free within three seconds and gives it back to its drivers. What it wrote is in `/run`, so it also does it
  after restarting.
- **The machines do not depend on it.** With the service stopped they keep what they have, and get no more.
- After restarting, the VM manager asks QEMU what it has.
- QEMU keeps open a device that it could not begin to use, and one that is taken away while the machine is paused. In the
  first case it is said that nobody else can have it until the machine is switched off, and in the second it
  is refused. The lock is never released from outside: it would say that it is free while a machine can still use it.

## What goes wrong in others, and what is done here

| What happens | Here |
|---|---|
| The device is written in the settings by its number on the bus. After plugging it in again or restarting the node, the machine has another one, or none | By its serial number or its port, never by those numbers |
| Unplugged for a moment, the machine loses it until it is restarted | It is given again by itself |
| The machine does not start, with an error of QEMU, or starts without it and nobody notices | It says which one is missing and lets a person decide |
| A disk of the node that is mounted is given, and is damaged | It is refused, and it is closed to the rest while it is taken |
| After switching off the machine, the node does not see it until it is plugged in again | It goes back to its drivers by itself |
| Restarting the machine at once fails, because udev or multipath have the device that has just come back open for a moment | What udev runs does not count as using it, and anything else is waited for, up to 4 seconds |
| QEMU runs as root, or its user can open every device | One descriptor for each device |
| Addresses of cards, groups, drivers and options of the kernel are looked up and written by hand | The list says what can be given and why the rest cannot. The only thing left to do is turning on the IOMMU |
| The card of the network or the drive of the node is given, and the node is lost | Refused |
| After adding a card, the addresses move and the machine gets another | Known by the way to its slot, its maker and its model |
| The machine does not start because its memory cannot be locked | The package allows it, and without it the error says so |
| The sound of a graphics card is left out, and its driver does not start | They go together |
| A machine with a device is chosen to be moved, and it fails halfway | It is said before beginning |

## What happens to them

| | |
|---|---|
| Moving to another node | Refused with the reason, until they are taken away. So another node never gets settings that it does not know |
| High availability | Refused in both ways: protecting a machine that has devices, and giving one to a protected machine |
| Snapshot, and going back | As always: only the disks. The devices are the ones that it has now |
| Its memory (suspending it, a snapshot with memory and going back to one) | Refused with the reason, until they are taken away: the memory would go on with the device as it was, and nobody can put a real one back like that |
| Backup | They are not in it. Restored as another machine, it has none; restored over the machine, it keeps those it has |
| Copy to another site | They do not go. There it starts without them |
| Copy of a machine | The copy has none |
| Template | Refused, until they are taken away |
| Deleting the machine | They are free |
| Returning to an older version of Oxhive | It ignores them. The machines start without them |

## Limits

- Only on Linux.
- What asks for a constant pace, such as cameras and sound, may stutter: each transfer goes through QEMU.
- A device that changes its model or its serial number while it is used, as some phones and boards do when they are
  updated, is another device for Oxhive.
- Systems without a USB 3 driver, such as Windows 7, do not see them.
- The memory of a card itself (ROM) cannot be replaced by a file, and the graphics inside Intel processors have no special treatment.
- `oxhive-devices` does not divide cards (SR-IOV), nor gives parts of a graphics card (vGPU).
- **It has not been tried with real devices.** USB, with a drive and a keyboard emulated by QEMU in a test node. Cards, with an
  emulated network card of two functions and an emulated NVMe drive behind an emulated IOMMU (`packaging/trial/devices`). A legacy BIOS
  starts from an emulated NVMe drive with 1 to 6 GiB of memory, and with room for more, because each card is behind a port
  of its own (`packaging/trial/first-nvme.py`, which does not use Oxhive). **No graphics card has been tried.**
