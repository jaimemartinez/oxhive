# Machines with Windows

Windows waits, keeps the time and wakes its processors in a cheaper way if it knows that it runs on
a hypervisor, and it only understands the words of Hyper-V. A machine whose **System** is a
Windows gets them, and a new one gets the [rest of what is recommended for it](SYSTEMS.md) too. For a machine that exists it is
in *Edit*. If the guest agent says that there is Windows inside and nobody
chose it, the page of the machine says so.

## What it changes

Its [processor](PROCESSORS.md) is the one that was chosen, with twelve things more: `hv-relaxed`, `hv-vapic`,
`hv-spinlocks=8191`, `hv-time`, `hv-vpindex`, `hv-runtime`, `hv-synic`, `hv-stimer`,
`hv-frequencies`, `hv-reset`, `hv-tlbflush` and `hv-ipi`. The QEMU of Ubuntu 24.04 (8.2), of Debian 13 and of Debian unstable know them all, and its documentation
does not tie any of them to one host. The ones that do prevent a move, or need more from the other
node, are not used (`hv-passthrough`, `hv-no-nonarch-coresharing`, `hv-reenlightenment`).

- Only with KVM, and only in machines for Intel and AMD. Those for ARM have none.
- Never in a machine for another system, which would take itself for one on Hyper-V.
- It does not let Windows run virtual machines of its own. Hyper-V, WSL 2, Windows Sandbox, Docker Desktop, memory integrity
  and Credential Guard need **Virtual machines inside it** too, which a new machine does not have.
- Nothing is chosen for a machine that exists. A machine that runs does not change: what is chosen
  waits for its next start, and its page says so.
- A machine that is moved while it runs has on the other node exactly what it was started with, which
  is asked to QEMU and not read from its settings. A node with an Oxhive from before this refuses
  the machine, and the reason says that it is older.
- It belongs to the machine and not to its disks: going back to a snapshot or to a backup keeps it.
  A new machine made from a backup is as the machine was in that backup.
- With [high availability](HA.md) it starts on the other node with the same.

We do not know if Windows asks to be activated again after this change. The identity of the machine,
its disks and its network cards are the same, but it was only tried with an evaluation copy.

## Its disk to VirtIO

A new machine for Windows has its disk on SATA, because the installer of Windows has no driver for
VirtIO. Once it is installed, the disk [can change](RUNNING.md#virtio-or-sata), but Windows has to load the driver
from the moment it starts. It only does so if it has already seen a VirtIO disk, and it stops doing it after a start without any:
it writes `StartOverride` in the key of the driver, and seeing a VirtIO disk again does not take that away. Otherwise it stops with
`INACCESSIBLE_BOOT_DEVICE`, and then with its screen of recovery. The order that the page gives:

1. Install the drivers (virtio-win-guest-tools) with the disk still on SATA.
2. Add a VirtIO disk of 1 GiB and start Windows with it. It has to appear in the device manager without a warning.
3. With that disk there, run as an administrator `reg delete HKLM\SYSTEM\CurrentControlSet\Services\viostor\StartOverride /f`. If it cannot find the key, nothing was wrong.
4. Shut Windows down completely, with `shutdown /s /t 0`: the fast startup leaves it half asleep.
5. Change the disk to VirtIO and start. When it has started, the small one can go.

If it does not start, change it back to SATA. With BitLocker it may ask for the recovery key.

One that [came from VMware](BRING.md#the-controller-of-its-disks) with its disk on PVSCSI goes to VirtIO with the same steps. If it does not start, change it back to PVSCSI. Once it has started without PVSCSI, it
stops loading that driver so early too: before going back, run `reg delete HKLM\SYSTEM\CurrentControlSet\Services\pvscsi\StartOverride /f` inside. Without it, a Windows Server 2022 did not start again on PVSCSI.

In that order, the six Windows [installed from their disc](#from-their-disc) started from VirtIO, also after the small disk was gone, and
back on SATA too. Each one did it twice: just installed, and later, when it had already had a VirtIO disk and started several times without it.
Before the third step was in the list, the second time failed with Windows 10 and with Windows Server 2022 and 2019: `StartOverride` was 3, Windows ended in its
screen of recovery, and the same machine started from VirtIO as soon as that key was deleted.

What happens without the small disk was seen with another Windows Server 2025. It had been installed on VirtIO, so it was first taken to SATA, and its driver was taken out and
left only in its store, as the installer of the drivers leaves it:

| | What happened |
|---|---|
| In that order | It started from VirtIO, also after the small disk was gone. Back on SATA it started too |
| Without the small disk | It did not start. After some minutes the screen says **Choose an option**, with *Continue*, *Troubleshoot* and *Turn off your PC*. Changed back to SATA, it started as before |

Each time it had what was written before, and its file system had no errors. BitLocker was not tried.

## From their disc

`packaging/trial/windows_new.py` makes a machine as the page does, has Oxhive download the disc of evaluation that Microsoft gives, installs it on SATA with a file of
answers, runs `virtio-win-guest-tools`, and then uses it. All of them in English. The last time, in December 2026, the first four had what [SYSTEMS.md](SYSTEMS.md) recommends, with the
e1000e card, on the QEMU 10.0 of Debian 13. The other three had only a VirtIO card, so no network until
its driver was in, 4 cores and 6 GiB, on QEMU 8.2.2:

| | Firmware | Secure Boot | TPM 2.0 |
|---|---|---|---|
| Windows 11 Enterprise (26100) | UEFI | Yes | Yes |
| Windows 10 Enterprise (19045) | UEFI | No | No |
| Windows 10 Enterprise, 32 bits (19045) | BIOS | No | No |
| Windows Server 2022 (20348) | UEFI | Yes | No |
| Windows Server 2025 (26100) | UEFI | Yes | Yes |
| Windows Server 2019 (17763) | BIOS | No | No |
| Windows Server 2016 (14393) | UEFI | No | No |

In each one the same was seen to work: its network and its guest agent; a VirtIO disk added, used, refused while in use, taken out, put back and made bigger while it runs;
a backup with its files at rest; a snapshot and going back to it; suspending it, and a snapshot with its memory, with its programs still there after; the VirtIO video card and
back to the standard one; and the change of its disk to VirtIO and back.

- The wizard of Windows 11 and Windows Server 2025 does not let another setup start with a file of answers. The trial chooses **Previous Version of Setup** in it, so the pages of the new one were not
  followed to the end.
- Windows Server 2016 shows one device with a warning, *HID Button over Interrupt Driver*. It is how QEMU says that processors can be added (`ACPI0010`), and that Windows takes
  it for something else. Nothing that was tried depends on it.
- With the `e1000`, `rtl8139` and VirtIO cards, one after the other, Windows 10, of 32 and 64 bits, Windows 11 and Server 2022 had a network each time. For `vmxnet3`, Windows 11 and Server 2022 bring a driver and Windows 10 does not.
- Windows 10 of 32 bits was installed on a computer with an Intel processor. On those of GitHub with AMD it [stays at its logo](GUESTS.md#32-bits-and-the-computers-with-amd).
- Windows of 32 bits showed one device without a driver: the one that gives memory while it runs, which has none for 32 bits. Machines of 32 bits do not have it any more.
- They were not activated, and nobody used them for days.

## The certificates of Secure Boot of 2023

What Microsoft signs for Secure Boot was signed with certificates of 2011, and they expired in 2026. A firmware does not look at that date, so what was signed
before goes on starting. What is signed since then needs the ones of 2023, and the firmware of Debian 13 (`ovmf` 2025.02-8+deb13u1) knows only those of 2011.

- **A new machine** gets both when it first starts: Oxhive adds *KEK 2K CA 2023*, *Windows UEFI CA 2023*, *Microsoft UEFI CA 2023* and *Microsoft Option ROM UEFI CA 2023* to the memory that Debian gives. Each one is added only where the one that it
  follows is, and once Debian has them nothing is added.
- **A machine that already has its memory** is not touched, because its TPM measures it and BitLocker would ask for its recovery key. Its page says that it has only those of 2011, and **Firmware security…**
  adds the others when a person asks for it, with the machine off. The memory of before stays beside it, as `efi-vars.old.fd`. A snapshot or a backup of before brings its own back.
- The list of what Microsoft has revoked (`dbx`) is empty in the memory that Debian gives, and Oxhive does not fill it. Windows and Linux put it from inside.

Tried in an installed node with Debian 13 and KVM, with discs signed only with the ones of 2023 (`packaging/trial/secure_boot.py`): an installer of Debian whose first program had its signature of 2011
taken out, and the evaluation copy of Windows 11 with the start files that it brings for 2023. A new machine starts both, the second one as far as its installer. One with the memory of Debian refuses the one of Debian until they are added.
The disc of Windows 11 signed in 2011 starts with both sets, which was tried in QEMU alone. Not tried: a whole installation of Windows with those start files, and what BitLocker asks when they are added to a machine that already uses it.

## What it gives

Windows Server 2025, 3 cores and 3 GiB, always from the same disk, on QEMU 8.2.2. Six rounds: two
without, two with the twelve, and two with a part of them.

| | Without | With the twelve |
|---|---|---|
| Processor of the node until its agent answers | 466 and 433 s | 127 and 117 s |
| Time until its agent answers | 185 and 167 s | 109 and 103 s |
| Processor of the node later, for 5 minutes | 194 and 179 % of a core | 123 and 142 % |
| Readings of the clock, inside | 12 and 14 per ms | 32 and 37 per ms |

With only the first four it took 296 s of processor and no less time than without them (201 s), so most of the
time saved comes with the rest; without `hv-tlbflush` and `hv-ipi` it took 156 s. Each of those two was measured once.
The disk did not get faster.

Take the figures as approximate. The node was itself a virtual machine, where each exit of a guest costs more than on a
real one, and others were working on it, with a load of up to 14. Nobody was using Windows in the
five minutes, but it was busy with something of its own, so that is [not what it costs at rest](#at-rest). The
network was not measured, nor a real server, nor another Windows, nor each of the twelve by itself.

### Its clock

Windows keeps the clock of the computer in the time of its zone, and the others keep it in UTC. If it is given UTC, a Windows in the
zone of the Pacific starts 8 hours ahead, and what it writes until something sets it right has that time. So every
minute the node looks at how far from UTC the system keeps that clock (quarters of an hour; a clock that is only wrong is not a zone),
and gives it so at the next start, whatever the system is. Until a Windows has said it, it gets the time of the zone of the node. Machines for
ARM do not tell it.

It goes with the machine: to another node, in its backups and to what is made from it. A node with an Oxhive from before ignores it, and it is learned again when the
machine comes back.

Only the difference is kept, as a real computer does, and not the zone. If the hour changes while the machine is off, nobody moves its clock:
Windows remembers with which difference it left it, and moves it when it starts.

Windows Server 2025 in the zone of the Pacific, off while the hour changed, and started without network:

| Given at the start | Its time | Where it leaves the clock |
|---|---|---|
| Summer now, and the difference that it had: 8 hours | Right from the start | 7 hours from UTC |
| Summer now, and that of the new hour: 7 hours | 1 hour ahead, and it stays so | 6 hours from UTC |
| Winter now, and the difference that it had: 7 hours | Right from the start | 8 hours from UTC |
| Winter now, and that of the new hour: 8 hours | 1 hour behind, and it stays so | 9 hours from UTC |

## At rest

The agent of SPICE for Windows works without end when nobody has its port open: it asks again and again, with a whole
core. So the node holds that port for as long as the machine runs, reads what comes and throws it away, and lets go of it
for whoever opens the screen.

| Windows Server 2025, with nobody looking at its screen | Before | With the port held |
|---|---|---|
| Processor of the node, each minute | 1.17 to 1.25 cores | 0.31 to 0.33 cores |
| Processor of the SPICE agent, inside | About 1,420 s in 28 minutes | 0.1 s in 33 minutes |

2 cores and 3 GiB, the twelve functions, a VirtIO disk, Windows Defender on. It was read once
its drive was quiet, in two starts: 0.311 to 0.321 the first time, and 0.315 to 0.327 the second, twelve minutes in a row.
The node was itself a virtual machine, where each exit of a guest costs more, so on a real server it can be less. That was not measured, nor
Windows 11.

## At rest for a backup

Before a backup or a snapshot the node asks Windows, through its guest agent, to put its files at rest. Windows asks each
of its programs to prepare (the shadow copies, VSS), which takes a while, and only then holds what they write, 10 seconds at most
([Microsoft](https://learn.microsoft.com/en-us/windows-server/storage/file-server/volume-shadow-copy-service)).

| Windows Server 2025, asked 8 times | Quiet | Writing 240 MB again and again |
|---|---|---|
| Until it is at rest | 23 to 44 s | 20 to 31 s |
| To go on, once it is told | 15 to 23 s | 16 to 20 s |
| The longest that a program waited to write a line to its drive | 0.5 to 5.4 s | 0.8 to 6.4 s |

2 cores and 3 GiB, on a node that was busy with other work. No line was missing in any of them.

So the node waits up to 150 seconds for a Windows, and 10 for the others, where whoever writes waits from the first moment.
Meanwhile Windows goes on. If somebody pauses it, switches it off or restarts it, the node does not make them wait: that backup is
as after a power cut. The list of backups says so, with the reason, and three in a row are an alert.

A program of Windows can also give up by itself while the rest comes to rest: Windows writes it in its events (VSS 8229), and
`vssadmin list writers` says which. The guest agent does not tell the node, so that backup says that Windows was at rest: its files were, and what that program
had half done is as after a power cut. It was seen once, in the first backup of a Windows Server 2025 that took 12 seconds to come to rest. In 12 more backups,
of four other installations, it was not.
