# Systems that have been tried inside

What `packaging/trial/systems.py` saw on 28 December 2026 (UTC), each system as its author publishes it, in machines of an installed package
with QEMU 8.2 and KVM, on the computers of GitHub. `.github/workflows/systems.yml` does it again. What says that it was with **QEMU 10** came later, on 28 and 29 December, in a
container with Debian 13 on the same computers: its QEMU and its firmware, with the kernel of the computer. Not on a real server yet. Windows is in
[its own page](WINDOWS.md).

## Cloud images

Oxhive downloads each one with its published sum and gives it its first configuration. Then somebody logs in with the key, and:
one more processor and 512 MiB more while it runs, the memory also after its system restarts by itself, given back, and given again; a disk that is added,
refused while it is mounted, and taken out; suspended and back after each of these; a backup; the power cut; shut down from the page; and the
same disk with BIOS and with Secure Boot.

| System | Result |
|---|---|
| Ubuntu 22.04, 24.04 and 26.04 | All of it |
| Debian 12 and 13 | All of it. Debian 12 leaves the new memory off, and the guest agent turns it on |
| Debian 11 | All of it, once it has the agent. By itself it does not get it: its security archive names a package that is not there any more. The trial installs the one of the main archive |
| Fedora 44 and 45 | All of it |
| Rocky Linux and AlmaLinux 9 and 10; CentOS Stream 9 and 10 | All of it |
| Rocky Linux and AlmaLinux 8 | All but giving memory back: they turn it on by themselves in a way that cannot be undone, also without the agent. It is said, and what is less waits for the next start |
| openSUSE Leap 16.0 and 16.1, Tumbleweed | All of it |
| Arch Linux | All of it. It is not signed, so Secure Boot is not asked of it |
| Gentoo | All of it with UEFI. The image has nothing to start with BIOS, and it is not signed. Its agent does not say on which disk a file system is: a disk that may be in use is refused until somebody is sure |
| FreeBSD 15.2 | Name, user, key, `sudo`, the whole disk, the agent, shut down from the page, and BIOS. The rest is not tried. It is uploaded, because an image in `.xz` is not opened here |

Of the 512 MiB that are asked back most of them keep a part, up to 112 MiB here. The page says how much.

## Installers

They start with BIOS and with UEFI, and where it says so with Secure Boot, and after two and a half minutes somebody looks at the screen. Here nothing is installed: that is the next part.

| Disc | Seen |
|---|---|
| Debian 13, Ubuntu Server and Desktop 26.04, Fedora Workstation 44, Linux Mint 22.3, AlmaLinux 9 | The three ways |
| openSUSE Leap 16.0 | The three ways. With BIOS the first line of its menu is to start from the drive: choose the second one |
| Proxmox VE 9.3 | The three ways, up to its licence, which nobody accepted |
| Kali 2026.4 | BIOS and UEFI. It is not signed: with Secure Boot the firmware does not start it |
| Arch Linux, Alpine 3.25, NixOS 26.05, Void, Devuan, Slackware 15.0 | BIOS and UEFI |
| Gentoo | BIOS and UEFI. With UEFI and the Standard video card its screen cannot be read, also in QEMU alone. With the VirtIO card, which the page gives to a Linux, it can |
| FreeBSD 15.2, OpenBSD 8.0, NetBSD 11.1, OmniOS r151060 | BIOS and UEFI, with a SATA disk |
| GhostBSD 26.3 | BIOS and UEFI, up to its desktop. With 2 GiB of memory it stops in a rescue shell. It was given 6 |
| FreeDOS 1.4 | BIOS |

## Installed from their disc, and used

`packaging/trial/installs.py` makes the machine as the page proposes it, installs the system to the end, and takes the disc out. Then the system starts from
its disk, somebody goes in, and: it goes out to the network; it is shut down from the page; its guest agent; a disk that is added while it runs,
used and taken out; suspended for a minute and back; a snapshot and back; a backup, and another machine made from it; and Secure Boot, if the system is
signed. A file that was written at the beginning is looked for after each step. All this with UEFI. With BIOS it is installed, started, and shut down, and
Debian, AlmaLinux and FreeBSD did all the other steps too, also with the e1000 card in Debian and FreeBSD, and with the `rtl8139` and `vmxnet3` ones in FreeBSD with QEMU 10.
`.github/workflows/installs.yml` does it again.

| System | With UEFI | With BIOS |
|---|---|---|
| Debian 13.8, Ubuntu Server 26.04, AlmaLinux 9.9, openSUSE Leap 16.0 | All of it | Yes |
| Alpine 3.25, Void, NixOS 26.05, Arch Linux | All of it. They are not signed | Yes |
| Devuan | All of it, but its installer does not switch the machine off at the end: [its kernel has a fault](#the-installer-of-devuan). Cut its power there: everything is written | Yes, and the same at the end |
| Slackware 15.0 | All of it, without a guest agent: its packages have none | Yes. LILO only starts from this disk with `disk=/dev/vda bios=0x80 max-partitions=15` in its file |
| Ubuntu Desktop 26.04 | All of it, with 4 GiB of memory | Yes |
| Fedora Workstation 44 | All of it, with 4 GiB. With 2 its installer stays blank | Yes. [Its first shutdown takes more than two minutes](#the-first-shutdown-of-fedora) |
| Linux Mint 22.3 | All of it. While somebody is in its desktop and it has no guest agent, it answers the page with a question, and waits for somebody to press Shut Down | Yes, and the same question |
| Kali 2026.4, with Xfce | All of it. It is not signed | Yes |
| FreeBSD 15.2 | All of it, but its agent does not say what a disk is used for: a disk is only taken out with the machine off | Yes |
| OpenBSD 8.0, NetBSD 11.1, OmniOS r151060 | All of it, without a guest agent. They see a new disk from their next start, and it is taken out with the machine off | Yes. NetBSD needs the Standard video card: with the VirtIO card its screen is black, also in QEMU alone |
| GhostBSD 26.3 | All of it, with 8 GiB and QEMU 10. With 4 its disc says that there is no space left. A disk is only taken out with the machine off. Without `UseDNS no` in its `sshd_config`, whoever goes in by SSH waits 10 seconds or more | Installed, with the Standard video card, which is proposed for it. With the VirtIO card the bottom of its screen is not seen, also in QEMU alone |
| FreeDOS 1.4 | It has no UEFI | Installed, and used by its keyboard: suspended, a snapshot and a backup too. Its network works with the `rtl8139` card, which is proposed for it, once the driver `RTSPKT` of its own disc is loaded (package CRYNWR): it has its address at first, after a snapshot, after being suspended, and in the machine made from the backup. It does not hear the page when it is told to shut down: its own `shutdown` works |

### The installer of Devuan

It stays at "Requesting system poweroff". With the same disc in QEMU alone, and without one device or option of Oxhive each time, it only switches off when the
**memory balloon** (`virtio-balloon`) is not there. The kernel of the disc, 6.12.73, says why on its serial port: at the beginning the installer unloads the driver of the balloon,
the kernel fails there (`NULL pointer dereference` in `virtballoon_remove`), and what is left half done never lets it go off. It is
[CVE-2026-64457](https://osv.dev/vulnerability/CVE-2026-64457): Linux 6.11 or later has it, and 6.12.96, 6.18.39 and 7.1.4 do not. It is not of Oxhive, and
the machine works: only its installer was seen to unload that driver, and the archive of Debian 13 has the corrected kernel. The balloon stays in the machine because the memory that a guest has free goes back to the node through it.

### The first shutdown of Fedora

With somebody in the desktop of Fedora Workstation 44, the first shutdown after its first start took more than two minutes, in the two installations that were watched. The 20 that came after, 10 in each, took
from 3 to 10 seconds. Its journal names what it waits for: `gnome-session-manager@gnome-initial-setup.service: State 'stop-sigterm' timed out`. It is the session of the assistant that asks for the
name of the first person, which does not end when it is told to. It is of Fedora: wait, or press **Stop** in the page once its files are written.

### Systems of 32 bits

With QEMU 10 and BIOS, from their disc to the end, with the same steps as above and what [SYSTEMS.md](SYSTEMS.md) recommends:

| System | Seen |
|---|---|
| Debian 12 (i386) | All of it, twice, on computers with Intel processors. [On those with AMD it does not start](#32-bits-and-the-computers-with-amd) |
| Alpine 3.25 (x86) | All of it |
| FreeBSD 14.5 (i386) | All of it. It uses all of the 4 GiB that it was given |
| NetBSD 11.1 and OpenBSD 8.0 (i386) | All of it, without a guest agent. They see a new disk from their next start. OpenBSD: on a computer with Intel, as Debian |

With 3 GiB or more, Alpine and NetBSD saw 2 GiB, and with 2.75 all of it. Debian and OpenBSD did not start with 3 GiB, and why is not known. That is why no more than 2.5 is proposed.
Windows 10 of 32 bits is in [WINDOWS.md](WINDOWS.md#from-their-disc).

#### 32 bits and the computers with AMD

GitHub lends computers of several kinds. On those with an AMD EPYC, Debian 12 stopped a few seconds after starting from its disk, with `Bad pagetable`, in two installations of two. OpenBSD did not finish its installation there,
and Windows 10 of 32 bits did not go past its logo: it restarts half a minute after it begins, and begins again. **QEMU alone does the same there**, without anything of Oxhive: a plain machine with that Debian did not start in 9 times of 9, with three sizes of memory.
The disc of that Windows restarted in 20 times of 20, on five computers (EPYC 9V45 and 9V74), with one processor and with two. With its processor translated, without KVM, its installer came: the disc is good, and what fails is KVM there.
On the computers with Intel, the same discs were installed and used. These computers are virtual machines themselves, so it may be of a machine inside another one, of the processor, or of both.
On a real server with AMD nobody tried it. If one of 32 bits does not start in yours, try its version of 64 bits.

Android has no installer: it is chosen in New machine and comes ready. What was seen of it is in [its own page](ANDROID.md).

The desktops of Ubuntu, Fedora, Mint and Kali were looked at in the page: the screen takes the size of the window, and what is pressed is what opens. Mint needs
`spice-vdagent` for the size, which it does not bring. Without it the page shows its screen smaller, and the mouse is right.

Without a guest agent, the clock of OpenBSD, OmniOS and Slackware was still a minute late a minute after they were suspended. The page says so.

## What does not start

| Disc | Why |
|---|---|
| ReactOS 0.4.15 | Its disc has no driver for the SATA controller of these machines, so it cannot read itself: a black screen, and `0x00000069` on the serial port. QEMU alone does the same. It starts only with the old IDE controller, which Oxhive does not have |
| DragonFly BSD 6.4.2 | Its kernel stops there (`Fatal trap 9`), because the processor of those computers offers a protection (STIBP) and then refuses it. In QEMU alone without that protection it starts. On a real server it is not known |
