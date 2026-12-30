# What is recommended for each system

Whoever creates a machine says which system it will carry, and gets processors, memory, disk, cards, firmware and the rest from one table:
`crates/oxhive-vm/src/systems.json`. The page, `POST /vms` (`settings.os`), `GET /systems` and the trials read it from there. Everything can be changed,
and **what a person says is never replaced**. The chosen system stays with the machine, and its settings have a way back to what is recommended.

A node with an earlier version ignores the system of a machine. It keeps the rest, or refuses the machine if it does not know its [network card](NETWORKS.md#the-card-that-a-machine-sees).

## Where the values come from

- **Tried by us** says what was seen here, and nothing more. *Yes*: installed from its disc to the end and used, as [GUESTS.md](GUESTS.md) and [WINDOWS.md](WINDOWS.md)
  tell. *In part*: not all of it, or not with all these values. *Not tried*: it comes from the documents only.
- **From** is where the requirements were read, in December 2026. A page of ours means that the values are those with which it was tried.
- Processors, memory and disk are more than what the author asks for as the least, which is also shown.
- The Intel card e1000e for Windows from 8 and Server 2012 is what VMware gives them ([Broadcom](https://knowledge.broadcom.com/external/article/321259)). For older ones it is e1000.
- **Pointer**: a tablet, which goes where the hand goes. A mouse for DOS and for Windows 98, which know no USB.
- **Clock**: in the time of the zone for Windows and DOS, and in UTC for the rest. Windows [says it by itself](WINDOWS.md#its-clock) later.
- **Sound**: only where somebody sits in front: a desktop, or a Windows that is not a server.
- **Guest tools**: on where the system has something that uses them.

## Windows, before and after its drivers

Windows brings no driver for VirtIO. So it is installed with a SATA disk and an Intel card, and it has a network from the first moment: the installer of
Windows 11 asks for one. When the drivers are in, the page offers to change the card and the disk to VirtIO. It shows what changes, and tells the
[order for the disk](WINDOWS.md#its-disk-to-virtio), without which Windows would not start.

## Systems of 32 bits

**They run in an Oxhive of 64 bits**, with KVM and at full speed: a processor of 64 bits still knows how to be one of 32. What is different:

- **BIOS.** The UEFI of a machine is of 64 bits, and only starts systems of 64. A disc of 32 bits is known by its boot files or by its name, and gets BIOS.
  `POST /vms` refuses one of these systems with UEFI.
- **There is no UEFI of 32 bits here.** Debian has one, `ovmf-ia32`. Nearly every disc of 32 bits starts with BIOS too, and it would be one more firmware to
  install, update and trust in every node to which the machine may go. For a disc that has only `BOOTIA32.EFI`, the page says that it does not start.
- **Memory: 2.5 GiB at most is recommended.** Without PAE a system reaches 4 GiB of addresses, and in these machines the devices take the upper half as soon as there are more than
  2.75 GiB: then only 2 GiB of the memory lie below, and the system sees *less* than before. A system with PAE sees the rest. A Windows of 32 bits for a desktop
  has PAE and is still limited to 4 GiB of addresses [by its licence](https://learn.microsoft.com/en-us/windows/win32/memory/memory-limits-for-windows-releases).
- **Memory changes when it starts**, not while it runs: neither Linux nor Windows of 32 bits has a driver for the device that gives it, so these machines do
  not have that device. Processors, disks and network cards change while it runs as in any other.
- **On a computer with AMD they may not start.** Several did not on the ones of GitHub, [with QEMU alone either](GUESTS.md#32-bits-and-the-computers-with-amd). On a real server it is not known.
- The drivers of VirtIO for Windows exist for 32 bits, in the same disc.

Processors of ARM of 32 bits are another thing: see [ARM.md](ARM.md). Containers of 32 bits are in [CONTAINERS.md](CONTAINERS.md).

## The table

### Windows

| System | Processors | Memory | Disk | Least that it takes | Network card | Display card | Firmware | Tried by us | From |
|---|---|---|---|---|---|---|---|---|---|
| Windows 11 | 4 | 8 GiB | 80 GiB, SATA | 2, 4 GiB, 64 GiB | e1000e | Standard | UEFI, Secure Boot, TPM | Yes | [learn.microsoft.com](https://learn.microsoft.com/en-us/windows/whats-new/windows-11-requirements), [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259), [windows](WINDOWS.md) |
| Windows 10, 32 bits | 2 | 2 GiB, at most 2.5 GiB | 40 GiB, SATA | 1, 1 GiB, 32 GiB | e1000e | Standard | BIOS | Yes | [support.microsoft.com](https://support.microsoft.com/en-us/help/4028142), [learn.microsoft.com](https://learn.microsoft.com/en-us/windows/win32/memory/memory-limits-for-windows-releases), [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259), [windows](WINDOWS.md) |
| Windows 10 | 2 | 4 GiB | 64 GiB, SATA | 1, 2 GiB, 32 GiB | e1000e | Standard | UEFI | Yes | [support.microsoft.com](https://support.microsoft.com/en-us/help/4028142), [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259), [windows](WINDOWS.md) |
| Windows 8.1 and 8, 32 bits | 2 | 2 GiB, at most 2.5 GiB | 40 GiB, SATA | 1, 1 GiB, 16 GiB | e1000e | Standard | BIOS | Not tried | [learn.microsoft.com](https://learn.microsoft.com/en-us/windows/win32/memory/memory-limits-for-windows-releases), [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259) |
| Windows 8.1 and 8 | 2 | 4 GiB | 64 GiB, SATA | 1, 2 GiB, 20 GiB | e1000e | Standard | UEFI | Not tried | [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259) |
| Windows 7, 32 bits | 2 | 2 GiB, at most 2.5 GiB | 40 GiB, SATA | 1, 1 GiB, 16 GiB | e1000 | Standard | BIOS | Not tried | [webarchive.library.unt.edu](https://webarchive.library.unt.edu/web/20100217163020/http://www.microsoft.com/windows/windows-7/get/system-requirements.aspx), [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259) |
| Windows 7 | 2 | 4 GiB | 64 GiB, SATA | 1, 2 GiB, 20 GiB | e1000 | Standard | BIOS | Not tried | [webarchive.library.unt.edu](https://webarchive.library.unt.edu/web/20100217163020/http://www.microsoft.com/windows/windows-7/get/system-requirements.aspx), [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259) |
| Windows Vista | 2 | 2 GiB | 40 GiB, SATA | 1, 512 MiB, 15 GiB | e1000 | Standard | BIOS | Not tried | [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259) |
| Windows XP | 1 | 1 GiB, at most 2.5 GiB | 20 GiB, SATA | 1, 64 MiB, 2 GiB | RTL8139 | Standard | BIOS | Not tried | [pve.proxmox.com](https://pve.proxmox.com/wiki/Windows_XP_Guest_Notes) |
| Windows 2000 | 1 | 512 MiB, at most 2.5 GiB | 16 GiB, SATA | 1, 64 MiB, 2 GiB | RTL8139 | Cirrus | BIOS | Not tried | What is usual for it |
| Windows 95, 98, Me and NT 4 | 1 | 256 MiB, at most 512 MiB | 8 GiB, SATA | 1, 64 MiB, 1 GiB | RTL8139 | Cirrus | BIOS | Not tried | What is usual for it |

### Windows Server

| System | Processors | Memory | Disk | Least that it takes | Network card | Display card | Firmware | Tried by us | From |
|---|---|---|---|---|---|---|---|---|---|
| Windows Server 2025 | 4 | 8 GiB | 80 GiB, SATA | 1, 2 GiB, 32 GiB | e1000e | Standard | UEFI, Secure Boot | In part | [learn.microsoft.com](https://learn.microsoft.com/en-us/windows-server/get-started/hardware-requirements), [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259), [windows](WINDOWS.md) |
| Windows Server 2022 | 4 | 8 GiB | 80 GiB, SATA | 1, 2 GiB, 32 GiB | e1000e | Standard | UEFI, Secure Boot | Yes | [learn.microsoft.com](https://learn.microsoft.com/en-us/windows-server/get-started/hardware-requirements), [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259), [windows](WINDOWS.md) |
| Windows Server 2019 | 4 | 8 GiB | 80 GiB, SATA | 1, 2 GiB, 32 GiB | e1000e | Standard | UEFI, Secure Boot | In part | [learn.microsoft.com](https://learn.microsoft.com/en-us/windows-server/get-started/hardware-requirements), [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259), [windows](WINDOWS.md) |
| Windows Server 2016 | 4 | 8 GiB | 80 GiB, SATA | 1, 2 GiB, 32 GiB | e1000e | Standard | UEFI, Secure Boot | In part | [learn.microsoft.com](https://learn.microsoft.com/en-us/windows-server/get-started/hardware-requirements), [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259), [windows](WINDOWS.md) |
| Windows Server 2012 R2 | 2 | 4 GiB | 60 GiB, SATA | 1, 1 GiB, 32 GiB | e1000e | Standard | UEFI | Not tried | [learn.microsoft.com](https://learn.microsoft.com/en-us/previous-versions/windows/it-pro/windows-server-2012-r2-and-2012/dn303418%28v=ws.11%29), [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259) |
| Windows Server 2008 R2 | 2 | 4 GiB | 60 GiB, SATA | 1, 1 GiB, 32 GiB | e1000 | Standard | BIOS | Not tried | [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259) |
| Windows Server 2003 | 1 | 1 GiB | 20 GiB, SATA | 1, 128 MiB, 2 GiB | e1000 | Standard | BIOS | Not tried | [knowledge.broadcom.com](https://knowledge.broadcom.com/external/article/321259) |

### Linux

| System | Processors | Memory | Disk | Least that it takes | Network card | Display card | Firmware | Tried by us | From |
|---|---|---|---|---|---|---|---|---|---|
| Ubuntu 18.04 and older, 32 bits | 2 | 2 GiB, at most 2.5 GiB | 32 GiB, VirtIO | 1, 512 MiB, 5 GiB | VirtIO | VirtIO | BIOS | Not tried | What is usual for it |
| Ubuntu Server | 2 | 3 GiB | 32 GiB, VirtIO | 1, 1.5 GiB, 5 GiB | VirtIO | VirtIO | UEFI | Yes | [ubuntu.com](https://ubuntu.com/server/docs/reference/installation/system-requirements/), [guests](GUESTS.md) |
| Debian 12 and older, 32 bits | 2 | 2 GiB, at most 2.5 GiB | 32 GiB, VirtIO | 1, 512 MiB, 4 GiB | VirtIO | VirtIO | BIOS | Yes | [debian.org](https://www.debian.org/releases/bookworm/i386/ch03s04.en.html), [guests](GUESTS.md) |
| Debian, without a desktop | 2 | 2 GiB | 32 GiB, VirtIO | 1, 512 MiB, 4 GiB | VirtIO | VirtIO | UEFI | Yes | [debian.org](https://www.debian.org/releases/stable/amd64/ch03s04.en.html), [guests](GUESTS.md) |
| Fedora Server | 2 | 2 GiB | 32 GiB, VirtIO | 1, 2 GiB, 15 GiB | VirtIO | VirtIO | UEFI | In part | [docs.fedoraproject.org](https://docs.fedoraproject.org/en-US/fedora/latest/release-notes/hardware_overview/), [guests](GUESTS.md) |
| Red Hat Enterprise Linux | 2 | 4 GiB | 32 GiB, VirtIO | 1, 2 GiB, 10 GiB | VirtIO | VirtIO | UEFI | Not tried | [access.redhat.com](https://access.redhat.com/articles/rhel-limits) |
| AlmaLinux | 2 | 4 GiB | 32 GiB, VirtIO | 1, 1.5 GiB, 10 GiB | VirtIO | VirtIO | UEFI | Yes | [access.redhat.com](https://access.redhat.com/articles/rhel-limits), [guests](GUESTS.md) |
| Rocky Linux | 2 | 4 GiB | 32 GiB, VirtIO | 1, 2 GiB, 10 GiB | VirtIO | VirtIO | UEFI | In part | [docs.rockylinux.org](https://docs.rockylinux.org/guides/minimum_hardware_requirements/), [guests](GUESTS.md) |
| CentOS Stream | 2 | 4 GiB | 32 GiB, VirtIO | 1, 1.5 GiB, 10 GiB | VirtIO | VirtIO | UEFI | In part | [access.redhat.com](https://access.redhat.com/articles/rhel-limits), [guests](GUESTS.md) |
| Oracle Linux | 2 | 4 GiB | 32 GiB, VirtIO | 1, 1.5 GiB, 10 GiB | VirtIO | VirtIO | UEFI | Not tried | [access.redhat.com](https://access.redhat.com/articles/rhel-limits) |
| openSUSE Leap and Tumbleweed | 2 | 2 GiB | 32 GiB, VirtIO | 1, 1 GiB, 10 GiB | VirtIO | VirtIO | UEFI | Yes | [guests](GUESTS.md) |
| SUSE Linux Enterprise | 2 | 2 GiB | 32 GiB, VirtIO | 1, 1 GiB, 10 GiB | VirtIO | VirtIO | UEFI | Not tried | What is usual for it |
| Alpine, 32 bits | 1 | 1 GiB, at most 2.5 GiB | 16 GiB, VirtIO | 1, 256 MiB, 1 GiB | VirtIO | VirtIO | BIOS | Yes | [guests](GUESTS.md) |
| Alpine | 1 | 1 GiB | 16 GiB, VirtIO | 1, 256 MiB, 1 GiB | VirtIO | VirtIO | UEFI | Yes | [guests](GUESTS.md) |
| Arch Linux | 2 | 2 GiB | 32 GiB, VirtIO | 1, 512 MiB, 2 GiB | VirtIO | VirtIO | UEFI | Yes | [guests](GUESTS.md) |
| Devuan | 2 | 2 GiB | 32 GiB, VirtIO | 1, 512 MiB, 4 GiB | VirtIO | VirtIO | UEFI | Yes | [guests](GUESTS.md) |
| Gentoo | 4 | 8 GiB | 64 GiB, VirtIO | 1, 1 GiB, 10 GiB | VirtIO | VirtIO | UEFI | In part | [guests](GUESTS.md) |
| NixOS | 2 | 4 GiB | 32 GiB, VirtIO | 1, 2 GiB, 15 GiB | VirtIO | VirtIO | UEFI | Yes | [guests](GUESTS.md) |
| Slackware | 2 | 2 GiB | 32 GiB, VirtIO | 1, 512 MiB, 16 GiB | VirtIO | VirtIO | UEFI | Yes | [guests](GUESTS.md) |
| Void | 2 | 2 GiB | 32 GiB, VirtIO | 1, 256 MiB, 2 GiB | VirtIO | VirtIO | UEFI | Yes | [guests](GUESTS.md) |
| Proxmox VE | 4 | 8 GiB | 64 GiB, VirtIO | 1, 2 GiB, 16 GiB | VirtIO | VirtIO | UEFI | In part | [pve.proxmox.com](https://pve.proxmox.com/wiki/System_Requirements), [guests](GUESTS.md) |
| TrueNAS | 2 | 8 GiB | 32 GiB, VirtIO | 1, 8 GiB, 16 GiB | VirtIO | VirtIO | UEFI | Not tried | [truenas.com](https://www.truenas.com/docs/scale/24.10/gettingstarted/scalehardwareguide/) |
| Another Linux, 32 bits | 2 | 2 GiB, at most 2.5 GiB | 32 GiB, VirtIO | 1, 256 MiB, 4 GiB | VirtIO | VirtIO | BIOS | Not tried | What is usual for it |
| Another Linux | 2 | 2 GiB | 32 GiB, VirtIO | 1, 512 MiB, 4 GiB | VirtIO | VirtIO | UEFI | Not tried | What is usual for it |
| Linux from before 2008 | 1 | 1 GiB, at most 2.5 GiB | 16 GiB, SATA | 1, 128 MiB, 2 GiB | e1000 | Standard | BIOS | Not tried | What is usual for it |

### Linux with a desktop

| System | Processors | Memory | Disk | Least that it takes | Network card | Display card | Firmware | Tried by us | From |
|---|---|---|---|---|---|---|---|---|---|
| Ubuntu Desktop | 2 | 4 GiB | 32 GiB, VirtIO | 2, 4 GiB, 25 GiB | VirtIO | VirtIO | UEFI | Yes | [guests](GUESTS.md) |
| Debian with a desktop | 2 | 4 GiB | 32 GiB, VirtIO | 1, 1 GiB, 10 GiB | VirtIO | VirtIO | UEFI | Not tried | [debian.org](https://www.debian.org/releases/stable/amd64/ch03s04.en.html) |
| Fedora Workstation | 2 | 4 GiB | 40 GiB, VirtIO | 2, 4 GiB, 20 GiB | VirtIO | VirtIO | UEFI | Yes | [docs.fedoraproject.org](https://docs.fedoraproject.org/en-US/fedora/latest/release-notes/hardware_overview/), [guests](GUESTS.md) |
| Linux Mint | 2 | 4 GiB | 40 GiB, VirtIO | 1, 2 GiB, 20 GiB | VirtIO | VirtIO | UEFI | Yes | [linuxmint.com](https://www.linuxmint.com/faq.php), [guests](GUESTS.md) |
| Kali | 2 | 4 GiB | 32 GiB, VirtIO | 1, 2 GiB, 20 GiB | VirtIO | VirtIO | UEFI | Yes | [kali.org](https://www.kali.org/docs/installation/hard-disk-install/), [guests](GUESTS.md) |
| Another Linux with a desktop | 2 | 4 GiB | 32 GiB, VirtIO | 1, 2 GiB, 20 GiB | VirtIO | VirtIO | UEFI | Not tried | What is usual for it |

### BSD

| System | Processors | Memory | Disk | Least that it takes | Network card | Display card | Firmware | Tried by us | From |
|---|---|---|---|---|---|---|---|---|---|
| OpenBSD, 32 bits | 2 | 2 GiB, at most 2.5 GiB | 32 GiB, VirtIO | 1, 256 MiB, 8 GiB | VirtIO | Standard | BIOS | Yes | [openbsd.org](https://www.openbsd.org/i386.html), [guests](GUESTS.md) |
| NetBSD, 32 bits | 2 | 2 GiB, at most 2.5 GiB | 32 GiB, VirtIO | 1, 256 MiB, 4 GiB | VirtIO | Standard | BIOS | Yes | [wiki.netbsd.org](https://wiki.netbsd.org/ports/i386/), [guests](GUESTS.md) |
| FreeBSD 14 and older, 32 bits | 2 | 2 GiB, at most 4 GiB | 32 GiB, VirtIO | 1, 256 MiB, 8 GiB | VirtIO | Standard | BIOS | Yes | [freebsd.org](https://www.freebsd.org/platforms/), [guests](GUESTS.md) |
| GhostBSD | 2 | 8 GiB | 32 GiB, VirtIO | 1, 6 GiB, 15 GiB | VirtIO | VirtIO (Standard with BIOS) | UEFI | In part | [ghostbsd.org](https://www.ghostbsd.org/download), [guests](GUESTS.md) |
| OPNsense | 2 | 4 GiB | 40 GiB, VirtIO | 1, 3 GiB, 4 GiB | VirtIO | VirtIO (Standard with BIOS) | UEFI | Not tried | [docs.opnsense.org](https://docs.opnsense.org/manual/hardware.html) |
| pfSense | 2 | 2 GiB | 32 GiB, VirtIO | 1, 1 GiB, 8 GiB | VirtIO | VirtIO (Standard with BIOS) | UEFI | Not tried | [docs.netgate.com](https://docs.netgate.com/pfsense/en/latest/hardware/minimum-requirements.html) |
| OpenBSD | 2 | 2 GiB | 32 GiB, VirtIO | 1, 256 MiB, 8 GiB | VirtIO | VirtIO (Standard with BIOS) | UEFI | Yes | [openbsd.org](https://www.openbsd.org/faq/faq4.html), [guests](GUESTS.md) |
| NetBSD | 2 | 2 GiB | 32 GiB, VirtIO | 1, 256 MiB, 4 GiB | VirtIO | VirtIO (Standard with BIOS) | UEFI | Yes | [guests](GUESTS.md) |
| DragonFly BSD | 2 | 2 GiB | 32 GiB, VirtIO | 1, 1 GiB, 10 GiB | VirtIO | VirtIO (Standard with BIOS) | UEFI | In part | [guests](GUESTS.md) |
| FreeBSD | 2 | 2 GiB | 32 GiB, VirtIO | 1, 256 MiB, 8 GiB | VirtIO | VirtIO (Standard with BIOS) | UEFI | Yes | [freebsd.org](https://www.freebsd.org/releases/15.0R/hardware/), [guests](GUESTS.md) |

### Others

| System | Processors | Memory | Disk | Least that it takes | Network card | Display card | Firmware | Tried by us | From |
|---|---|---|---|---|---|---|---|---|---|
| Haiku, 32 bits | 2 | 2 GiB, at most 2.5 GiB | 32 GiB, VirtIO | 1, 384 MiB, 4 GiB | VirtIO | Standard | BIOS | Not tried | [haiku-os.org](https://www.haiku-os.org/get-haiku/installation-guide) |
| Haiku | 2 | 2 GiB | 32 GiB, VirtIO | 1, 384 MiB, 4 GiB | VirtIO | Standard | UEFI | Not tried | [haiku-os.org](https://www.haiku-os.org/get-haiku/installation-guide) |
| illumos: OmniOS and OpenIndiana | 2 | 4 GiB | 32 GiB, VirtIO | 1, 1 GiB, 8 GiB | VirtIO | VirtIO | UEFI | Yes | [guests](GUESTS.md) |
| FreeDOS | 1 | 128 MiB | 2 GiB, SATA | 1, 64 MiB, 1 GiB | RTL8139 | Standard | BIOS | Yes | [guests](GUESTS.md) |
| MS-DOS and the like | 1 | 64 MiB | 2 GiB, SATA | 1, 64 MiB, 1 GiB | RTL8139 | Cirrus | BIOS | Not tried | What is usual for it |
| Android-x86 | 2 | 4 GiB | 32 GiB, SATA | 1, 2 GiB, 8 GiB | e1000 | Standard | UEFI | Not tried | [android-x86.org](https://www.android-x86.org/documentation/virtualbox.html) |
| Another, or not known | 1 | 1 GiB | 16 GiB, SATA | 1, 64 MiB, 1 GiB | e1000 | Standard | BIOS | Not tried | What is usual for it |
