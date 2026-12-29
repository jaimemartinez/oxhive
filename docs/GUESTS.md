# Systems that have been tried inside

What `packaging/trial/systems.py` saw on 28 December 2026 (UTC), each system as its author publishes it, in machines of an installed package
with QEMU 8.2 and KVM, on the computers of GitHub. `.github/workflows/systems.yml` does it again. Not on a real server yet. Windows is in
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
signed. A file that was written at the beginning is looked for after each step. All this with UEFI. With BIOS it is installed, started, and shut down.
`.github/workflows/installs.yml` does it again.

| System | With UEFI | With BIOS |
|---|---|---|
| Debian 13.8, Ubuntu Server 26.04, AlmaLinux 9.9, openSUSE Leap 16.0 | All of it | Yes |
| Alpine 3.25, Void, NixOS 26.05, Arch Linux | All of it. They are not signed | Yes |
| Devuan | All of it, but its installer does not switch the machine off at the end: it stays at "Requesting system poweroff", and its power has to be cut. | Yes, and the same at the end. There QEMU alone does it too, with the same devices and the same disc |
| Slackware 15.0 | All of it, without a guest agent: its packages have none | Yes. LILO only starts from this disk with `disk=/dev/vda bios=0x80 max-partitions=15` in its file |
| Ubuntu Desktop 26.04 | All of it, with 4 GiB of memory | Yes |
| Fedora Workstation 44 | All of it, with 4 GiB. With 2 its installer stays blank | Yes. One time of two, it was still shutting down after two minutes with somebody in its desktop |
| Linux Mint 22.3 | All of it. While somebody is in its desktop and it has no guest agent, it answers the page with a question, and waits for somebody to press Shut Down | Yes, and the same question |
| Kali 2026.4, with Xfce | All of it. It is not signed | Yes |
| FreeBSD 15.2 | All of it, but its agent does not say what a disk is used for: a disk is only taken out with the machine off | Yes |
| OpenBSD 8.0, NetBSD 11.1, OmniOS r151060 | All of it, without a guest agent. They see a new disk from their next start, and it is taken out with the machine off | Yes. NetBSD needs the Standard video card: with the VirtIO card its screen is black, also in QEMU alone |
| GhostBSD 26.3 | Installed with 6 GiB, and its desktop used by the screen. With 4 its disc says that there is no space left. The trial could not go in by the network, so the rest is not tried | The same, with the Standard video card. With the VirtIO card the bottom of its screen is not seen, also in QEMU alone |
| FreeDOS 1.4 | It has no UEFI | Installed, and used by its keyboard: suspended, a snapshot and a backup too. It has no network: these machines only have VirtIO cards. It does not hear the page when it is told to shut down: its own `shutdown` works |

Android has no installer: it is chosen in New machine and comes ready. What was seen of it is in [its own page](ANDROID.md).

The desktops of Ubuntu, Fedora, Mint and Kali were looked at in the page: the screen takes the size of the window, and what is pressed is what opens. Mint needs
`spice-vdagent` for the size, which it does not bring. Without it the page shows its screen smaller, and the mouse is right.

Without a guest agent, the clock of OpenBSD, OmniOS and Slackware was still a minute late a minute after they were suspended. The page says so.

## What does not start

| Disc | Why |
|---|---|
| ReactOS 0.4.15 | Its disc has no driver for the SATA controller of these machines, so it cannot read itself: a black screen, and `0x00000069` on the serial port. QEMU alone does the same. It starts only with the old IDE controller, which Oxhive does not have |
| DragonFly BSD 6.4.2 | Its kernel stops there (`Fatal trap 9`), because the processor of those computers offers a protection (STIBP) and then refuses it. In QEMU alone without that protection it starts. On a real server it is not known |
