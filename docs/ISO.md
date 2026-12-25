# The image that installs a node

An ISO image that turns an empty server into a node of Oxhive, based on Debian 13. **A first version, that nobody has
installed on a real server**: what follows says what it does, and at the end what it does not do yet. It is published nowhere.

The parts are in [packaging/iso](../packaging/iso): `build.sh` makes the image, `install.py` runs inside it, `sources.sh`
gathers the sources, and `trial.py` tries it in test machines.

## What goes wrong elsewhere

- **The installer proposes the first drive that it finds**, with names such as `sda` that say nothing of which one
  it is. Here none is chosen beforehand, and what is on it is shown before anything is written.
- **The password is typed in the installer**, sometimes on a keyboard with another layout, and an answer file carries it in
  clear. Here the file only takes its hash, and the keyboard is tried before.
- **A new version means a new image.** Here the image is only for the first day. After that the node is like any
  other: the system is updated by its packages, and Oxhive from [its page](UPDATES.md).

## The questions

| | Proposed | Notes |
|---|---|---|
| Language | English | Or Spanish. Only of the installer: the page of the node has its own |
| Keyboard | The usual one of the language: English (US) or Spanish | Of the installer and the console. If one was chosen, changing the language does not change it |
| Time zone | Only with a keyboard of a single hour that somebody chose (English (UK), German, Italian). If not, none: it has to be chosen, and UTC is one of them | It is looked for by city or country, in either language, with the hour that it is there now. One that was chosen by hand does not change with the keyboard. The hours of the backups, the alerts and the audit are those of this place |
| Drive | None | See below |
| Network | The first card with a cable, with what DHCP gives | It shows the address that it gives now, which may be another one later. Or a fixed address, with its gateway and DNS. Each card is shown with its maker and model, the name of its port, its MAC address and whether it has a cable |
| Name of the node | `oxhive-` and four letters of the MAC address | |
| Password | None | Asked twice. It is that of `admin` on the page and that of `root` on the console |

It ends with a summary of everything, and nothing is written to any drive before accepting it.

No password is fixed, proposed or written in the image or in a log. The one that was typed goes to the new system
as a hash for the console, and to Oxhive through its own command (`oxhive-vm passwd`), by its standard input and not as an argument.

### With graphics

A program of ours, in Rust, asks them with the look of our page,
drawing straight on the screen (`/dev/fb0`), always light. The text stays for when there is no such screen, for little memory, for when that program does not
start or fails, and for whoever chooses it in the menu, on the screen or by the first serial port.

It takes 54 MB of memory at most at 1280x800, measured in a test machine. If in a minute the program does not say that the first questions are drawn, it is stopped and they are asked in text.

Each question that comes to the screen is named on the first serial port, in a line that begins with `asks:`. Never an answer.

**There is one single place that decides and erases: `install.py`.** The program has no privileges, and talks with it by lines of JSON
([talk.py](../packaging/iso/talk.py) has all of them): it asks which drives there are, shows them, and sends back what was chosen. All of it is checked again, and
only the last plan that was shown can be installed, once. If the program ends before that, the questions are asked in text. If it ends later, the installation goes on.

What each way adds to the image, counted with the list of packages of Debian 13 over those that it has now (226 MB to get and
591 MB installed, without our own):

| | Packages | To get | Installed |
|---|---|---|---|
| A browser that fills the screen, the lightest (`cog`, with WPE WebKit) | 126 | 131 MB | 510 MB |
| The same with Firefox (`cage`, `firefox-esr`) | 136 | 153 MB | 626 MB |
| The same with Chromium (`cage`, `chromium`) | 160 | 202 MB | 728 MB |
| A program of ours that draws on the screen (`crates/oxhive-installer`), with two files of the font Inter | 0 | the program and the two files | the same |

A browser would nearly double what is installed, for a few screens that are used once, and each of its
packages would have to be kept up to date and with its sources. What is lost: drawing the pieces of the page again, and that no reader of screen works with
it. Neither does with the text.

## What is shown before erasing

For each drive: maker or model, size and serial number. Then what is on it: partitions, file systems with their names, and
whether it is part of a RAID, LVM, ZFS or Ceph. One where nothing is recognised, but that is not all zeros in 65 places along it, has
"something that is not recognised".

- **The drive from which the installer started cannot be chosen**, nor any other where it is running from.
  If it cannot tell which one that is, it erases nothing.
- An empty drive only asks for the confirmation at the end. **One with something on it asks for the last four characters of its serial number**, or
  for its size if it has none: something that has to be looked at.
- Its [health](DRIVES.md) is not looked at yet. It should be: one that is failing should not be chosen.
- Before erasing it is looked at again. If it is not the same one with the same content, it stops.
- The other drives are not touched, mounted or put together.
- **A drive with sectors of 4096 bytes (4Kn) cannot be chosen in a computer that starts with BIOS**, which cannot start from it. With UEFI it can.

## What is checked after writing

Before making the partitions, it writes a mark in some 90 places along the drive, up to its end, and reads them all again. **A drive that says that it is larger than it is**, as some that
are sold do, loses what is written beyond or puts it over what was before: it stops there, and says it.

After copying, everything is read again **from the drive**, not from the memory, and compared with the image: content, links, owners, permissions and capabilities. If something is
not the same, it stops and says that the drive may be failing. If what cannot be read is the image, it says that instead: what has to be changed is not the drive. What is made afterwards (the configuration, what the node
starts with, the loader, the data of the node) is read again too at the end, with everything unmounted, and both file systems are checked. While it copies and checks it shows how much is done, in MB.

## Drives of the system

- **One drive**: the partitions to start with UEFI and with BIOS, and the rest in LVM: 32 GiB for the system (or a third, if it is
  small) and what is left for `/var/lib/oxhive`, where the machines are. Full of machines, it does not leave the system without room. The
  minimum is 16 GiB.
- **Two equal drives, as a mirror: not yet**, and the installer says so. It would be `mdraid` 1 under LVM. "Equal" is up to 1% of difference in size: the
  smaller one counts.
- **Both have to be able to start by themselves.** RAID does not cover the partition of UEFI, because the firmware writes to it without
  knowing of the RAID. So there is one on each drive, with its own entry in the firmware, and they are copied again after each
  update of the loader. With BIOS the loader goes in both.
- When a drive of the mirror fails, it has to be told: `oxhive-node` would read the state of `mdraid`, and the
  alerts would have one of their own. **That does not exist yet**, and there is no mirror without it.

ZFS stays out of the first image.

## Without questions

A file `oxhive.toml` on a drive with the label `OXHIVE` answers them, such as a USB drive or a second CD. It is never brought from the network.

```toml
language = "en"
keyboard = "us"
timezone = "Europe/Madrid"          # as the system calls them, or "UTC". It has to be said
name = "node1"
# Of `admin` on the page: what `oxhive-vm hash-password` writes. A password in clear is refused.
password_hash = '$argon2id$...'
# Of `root` on the console: what `mkpasswd` writes. Without it, nobody comes in there.
root_password_hash = '$y$j9T$...'
drives = ["SERIAL-1"]               # one, always by its serial number
erase = false                       # true to accept that there is something on it
after = "reboot"                    # or "poweroff"

[network]
mac = "02:00:00:00:00:01"
address = "192.0.2.10/24"           # or "dhcp"
gateway = "192.0.2.1"
dns = ["192.0.2.53"]
```

- **If something does not fit, it stops and says what**, with nothing written: a word it does not know, a drive that is not there or is there twice, or
  one with content and without `erase`. It never fills a gap with a guess, and never goes on to the questions by itself.
- What was wrong is on the console and on the first serial port, in a line that begins with `OXHIVE-INSTALL stopped`.
  When it ends well it is `OXHIVE-INSTALL done`.

## The last screen

After restarting, the console shows, and shows again if it changes:

```
Oxhive on node1

  https://192.0.2.10:8443
  Fingerprint of the certificate (SHA-256)
  AB:CD:...

Compare it with the one that the browser shows before accepting it.
```

- **Without an address it says so**, and how to choose the network again from there. The machines and the page do not
  depend on that screen.
- The certificate is made on the first start, never in the image: two nodes with the same key would be one for whoever took it.
  The same goes for the keys of SSH, the identity of the system (`machine-id`) and that of the node.
- SSH is installed but off. It is turned on by whoever needs it.
- The rest (storage, networks, other nodes) is done in the browser.

The package listens only on `127.0.0.1` today. The image leaves HTTPS on for the network in the configuration, and nothing without it.

## How it is updated and how it returns

| What | How | Return |
|---|---|---|
| Oxhive | From its page, as any other node: signed package, module by module, the machines go on | By itself if it does not work, or from the page ([how](UPDATES.md)) |
| The system | Its security updates, by its packages | None in general. The kernel before stays installed and can be chosen when starting |
| The next version of the system | By hand, one node at a time in maintenance. If its QEMU is another, the machines have to be turned off to move | From a backup, or installing again |

The return covers Oxhive, not the system: the page must not promise more. Installing again keeps no
data of the drive that it erases, but storage locations on other drives stay as they were and can be added again.

## How it is built

`build.sh`, in a container of Debian that is thrown away, with nothing else than packages of Debian and our `.deb`. The
archive of Debian of a fixed day is used (`packaging/iso/day`), with its signatures checked, so that making it again gives the same
image; the trial makes it on five computers and compares.

There is no installer of Debian inside: the image has the system already made, the same for all, and `install.py` copies it to the
drive and gives it what is its own. So nothing is downloaded while installing, and what was tried is what is installed.

`packages.tsv`, beside the image and inside it, has each package with its version and its source.

The kernel and its `initrd` are in the image only once, outside of the compressed system: with them the image starts, and `install.py` copies them to
`/boot` of the node, reads them again from the drive, and makes there the `initrd` of that node. The kernel stays as Debian signed it.

### What is left out

A node does not have these files, and does not get them back with an update: the list is in the node, for `dpkg`, in `/etc/dpkg/dpkg.cfg.d/oxhive`
([left-out.cfg](../packaging/iso/left-out.cfg) here). All of them together were 70 MB of the image and 134 MB of the 824 that the system took, besides the second kernel.

| What | Why | What stays |
|---|---|---|
| Manuals (`man`, `info`), documents and translations of the packages | Nothing of a node reads them, and there is not even a program to show the manuals. They are at [manpages.debian.org](https://manpages.debian.org) | **Every licence** and the notices that some of them ask to keep, and our own documents |
| Drivers of sound | A server has nobody listening | The common part, that some drivers of laptops and of USB ask for |
| Cameras and television | The same | What the drivers of screens and of touch panels share with them |
| Wireless and Bluetooth, with their firmware | A server is on a cable | |
| Sensors of laboratories and telephones (`iio`) | They are not in a server | What clocks and boards share with them |
| Drivers that the kernel itself calls not finished (`staging`) | Most are for cameras, wireless and sensors, and do not work without what is above | |

Nothing of screens, network by cable, InfiniBand, storage, USB or file systems is left out.

- **Giving a sound card or a wireless card to a machine does not need its driver in the node**: `vfio-pci` takes it, and the driver is that of the guest.
  It is what follows from how `vfio` works; it has not been tried with a real card on this image.
- To have something back: take its lines out of that file and install its package again, `apt-get install --reinstall NAME`. For the drivers NAME is
  `linux-image-` followed by what `uname -r` says; for their firmware, `firmware-realtek`.
- `dpkg --verify` says that these files are missing. It is expected. What it says of any other file is not.

**The image has a limit, 320 MB.** Over it the build fails, and says which packages have grown since the list of `packaging/iso/weights.tsv`. Whoever makes it larger
changes the limit in `build.sh`, that list and this line, and says why.

### Rules of whoever makes or gives out an image

What a script can check, the build checks, and it fails.

| Rule | Who checks it |
|---|---|
| Only packages of `main`, our own, and the four of firmware below. Every file that stays is as it came; some [are left out](#what-is-left-out) | The build, by their names and their sums |
| The loaders and the kernel are those that Debian gives, signed and unchanged. No kernel of ours. Secure Boot goes on working | The build compares them with their sums |
| Every package keeps its licence, in `/usr/share/doc`, in the image and in the node, with the files that a licence names. An image without those files must not be given out | The build |
| What is left out is not there, and no driver that stays asks for one that is not | The build |
| No module of ZFS, neither built nor to be built | The build |
| **The sources**: beside each image that is given out, the exact sources of every package in it (`.dsc`, `.orig`, `.debian`), kept at least three years after its last download. [Debian says](https://www.debian.org/CD/vendors/legal) that pointing at its servers is not enough | The build fails if one cannot be had; `sources.sh` downloads them, with the exact packages of the firmware, which has no source. Keeping them is up to a person |
| "Debian" is not in the name, the file, the boot menu, a logo or a domain. "Based on Debian 13" can be said, with "Debian is a registered trademark of Software in the Public Interest, Inc. Oxhive is not affiliated with or endorsed by Debian" | The trial looks at the menu. A person, at the rest |
| The system says that it is Oxhive (`os-release`, `dpkg` with `Parent: Debian`), and problems are reported to us | The build writes it |
| Nobody has to accept a licence of free software: information, without "I accept" | A person |
| The drivers of virtio for Windows are not in it: each one downloads them | A person |

One place still says the other name: the folder of the partition of UEFI is `EFI/debian`, because the signed loader looks for its files
there and changing it would break the signature. The entry in the menu of the firmware is "Oxhive". A firmware that lost that entry can make another by itself from the
files of the loader, with the name that Debian gave it.

### Not all of it is free software

The image and the node have **four packages of firmware that are not free**: `firmware-bnx2`, `firmware-bnx2x`, `firmware-qlogic` and
`firmware-realtek`. They are programs that run inside some cards, which their makers give without the source. Without them those cards do not work, and a server that has
no other one could not be installed. Everything else is free software.

- They come from the `non-free-firmware` of Debian, each one with its licence, and each file as it came in `/usr/share/doc`. `README.txt` and `packages.tsv`, in the image, name them.
- **The node updates them with the rest, and nothing else that is not free can come in by itself**: `/etc/apt/preferences.d/oxhive-firmware` only allows
  those four names. Whoever needs another one adds its name there.
- Some of them have conditions besides keeping the notice: see [for a lawyer](#for-a-lawyer).

Whoever gives out the image has to say it next to the download, with these words or others that say the same:

> This image is not only free software. It includes four packages of firmware (`firmware-bnx2`, `firmware-bnx2x`, `firmware-qlogic` and
> `firmware-realtek`) that their makers give without the source. They are there because some network and storage cards do not work without them.

What each one is for, and which ones stay out:

| Package | Cards | What is lost without it | Its licence, in version 20250410-2 |
|---|---|---|---|
| `firmware-bnx2`, **included** | Broadcom NetXtreme II of 1 Gb (5706, 5708, 5709), common in older servers | No network | Read: the unchanged binary, with its notice |
| `firmware-bnx2x`, **included** | Broadcom and QLogic of 10 Gb (57710, 57711, 57712, 578xx) | No network | Read: the same one |
| `firmware-realtek`, **included** | Realtek of 1 Gb and 2.5 Gb (8111/8168, 8125), common in small computers. Its files for sound, wireless and Bluetooth are left out | Some do not start; many work, but without corrections of the maker | Read: the unchanged binary, with its notice |
| `firmware-intel-misc` | `ice` of Intel (E810) of 25 Gb and more, some very old ones of 100 Mb, Omni-Path and accelerators | `ice` works with fewer functions | Read for the cards: the unchanged binary, with its notice, without taking it apart. Two files of `ice`, only together with products of Intel. **Not read** for the accelerators, which come in the same package |
| `firmware-qlogic`, **included** | Fibre Channel of QLogic and Brocade, and Ethernet of QLogic of 25 Gb and more (`qed`) | No storage or network by them | Read: with its notice. One, only together with products of QLogic |
| `firmware-netronome` | Netronome Agilio | No network | Read, and **better not**: it binds whoever installs or uses it to an agreement, forbids putting it under a licence that asks for its source, and has rules of export |
| `firmware-cavium` | Cavium LiquidIO | No network | Read, and **better not**: giving it out is accepting an agreement, with rules of export |
| `firmware-misc-nonfree` | Chelsio of 10 Gb and more, and a few old ones of Broadcom (`tigon`) | Chelsio may not start, or with old firmware of its own | Chelsio: read, the unchanged binary with its notice. **The package has dozens more, of sound and television, not read**: it cannot go whole without that |
| `intel-microcode` | None: the processor | Its corrections, security ones included, only come by the BIOS of the server | Read, version 3.20260925.1: the unchanged binary, with its notice, without taking it apart |
| `amd64-microcode` | The same, of AMD | The same | Read, version 3.20250311.1: it can be given out with its notice, but **using it or giving it out is accepting its conditions**, with rules of export of the United States and the European Union, and it warns that others may have rights on parts of it |

`tg3` of Broadcom and `e1000e`, `igb`, `ixgbe` and `i40e` of Intel, the most common ones in servers, normally work without it. What is lost comes from
what is known of the drivers, **not from trying each card**. "Read" is that somebody read the text that Debian keeps of it, not that a lawyer did.

**A server whose only card needs it cannot be installed**: the installer says that there is no card that the system knows.

Those that stay out, the microcode of the processors too, are not decided against: nobody has accepted them. `firmware-intel-misc` would be the
next one, once the rest of it is read.

## Trials

`trial.py` and `trial_node.py`, each one in a test machine, with the image and an answer file, never on a real drive. "It works" means: it
restarts without the image, the page answers over HTTPS with the fingerprint of the screen, and a small machine is made and starts.

| Trial | What has to happen |
|---|---|
| UEFI, UEFI with Secure Boot, and BIOS | It works, with its own kernel in `/boot`, that of its package, and without what is left out |
| The packages of a node updated with those of today, with the kernel, with Secure Boot | What is left out does not come back, the kernel is that of its package, and the node restarts with it and works. **Written, not run yet** |
| A clock that is three hours late | The network corrects it, and until then it is not said to be in time. The hour shown is that of its time zone. **Written, not run yet** |
| With the questions in text, by the keyboard | It works. The drive with something on it is not accepted with a wrong answer |
| A drive with something on it, without `erase` | It stops and the drive is the same, byte by byte |
| A drive that is not there, two with the same serial number, one that is too small, an answer that is not known | The same |
| The drive of the installer named in the file | It is refused |
| With a card without a cable | It installs, and the last screen says that there is no address. With a cable, the page answers without restarting |
| Power cut before accepting | Nothing was written |
| Power cut at 15 moments while it installs | It does not start halfway: either it installs again from the beginning, or it works. The other drives are the same |
| Power cut at 8 moments of the first start, while the keys are made | It works after the next one, with whole keys |
| From a USB stick, onto a drive that is NVMe, SAS, behind a RAID card, USB or virtio, with BIOS; NVMe, SAS, USB, and NVMe and SAS with sectors of 4096 bytes, with UEFI; NVMe of 4096 and USB with Secure Boot | It works, and another drive with something on it is the same. **Written, not run yet** |
| Sectors of 4096 bytes with BIOS, or the USB stick of the installer itself | It is refused, with nothing written. **Written, not run yet** |
| Oxhive on both drives of one computer, SATA and NVMe | Each one starts, with the other there and without it, and does not change it. **Written, not run yet** |
| A drive with less than it says, that begins again at its half, that gives errors, or that stops keeping what is written at seven moments | It stops and says it: it never ends well. **Written, not run yet** |
| Power cut at 14 moments while it installs, and one when it says that it is done, **losing also what the drive had only in its memory** | As above, and after "done" nothing is missing. **Written, not run yet** |
| The same at 12 moments of the first start, while the keys are made, without anything more and with a part of it | It works after the next one, with whole keys. **Written, not run yet** |
| The same after making and deleting machines and snapshots on the page | What the page said that was done is there. **Written, not run yet** |
| Several computers build it from the same commit | The same image, bit by bit. Seen in five computers at once. Each build also lists its files with their sums (`contents.py`), to find what changes the day that it is not |
| Two nodes from the same image | Different certificates, SSH keys and identities |
| Looking for the password in the logs and the whole new drive | It is not in clear anywhere |
| Two equal drives as a mirror; then without each one | Not yet: there is no mirror |
| Without machines, two quiet minutes after the page answers | It writes how much memory the node uses, and how much of it each module. There is no limit yet |
| An update of Oxhive on a node installed so (`trial_node.py update`) | A machine goes on running while the version changes, comes back by hand, and comes back by itself from one that does not work. With 6 power cuts in the middle, the node starts with the files of one version. **It went well on another system installed with the same steps, not on the image yet** |
| A machine that moves between QEMU 8.2 and 10.0, in both directions | Turned off, it moves and starts in both, with BIOS, with UEFI, and with Secure Boot and TPM. Running, it is refused **before** moving, saying why (`trial_node.py move`). **Written, not run yet** |

In the other trials with power cuts, the test machine is ended by force: what its system had not written yet is lost, but not what it had written without telling the drive to keep it.
Those that say so repeat what QEMU noted of each write, without those that the drive had not been told to keep, or with a part of them by chance.

The last one is about nodes with different systems. The check exists (`incompatible`, in `manager/migrate.rs`): a running
machine needs the same QEMU or a later one, and exactly the same one if its processor is `max`, as each version may
understand that in its own way. **Today all of them are `max`**, so none moves while it runs between nodes with different
versions of QEMU, not even towards the later one. That also limits changing the version of the system node by node without turning
machines off: it would need fixed models of processor, which do not exist yet.

## Before one can be given out

The image installs, starts and works in test machines, with UEFI, Secure Boot and BIOS. No image has been given out. What is missing, and whose it is:

| What | Who |
|---|---|
| **A real server**, with real drives, network cards and firmware: all the trials are in test machines. At least one with UEFI and Secure Boot, one with BIOS, one with NVMe and one with a card that needs the firmware. Also a USB stick written with the usual programs, and a remote console with its virtual CD | A person, with computers that can be erased |
| **The machines closed in from each other on a node installed so** ([CONFINEMENT.md](CONFINEMENT.md)): the trial of the image asks for the full level on the machine that it makes, and it has not run with it yet. That a program cannot get out has been tried on other systems, not on this one | A trial |
| An update of Oxhive and its return on a node installed so, and a move between nodes with different versions of QEMU | A trial |
| **The key that signs the updates**, kept away from the servers that build. Without it a node installed today could not check an update of tomorrow | The owner |
| Signing the sum of the image, and saying on the page how to check it | The owner |
| **The sources** of that very image, downloaded with `sources.sh` and kept in a place of ours for at least three years after its last download | The owner chooses where |
| The page of the download, with what the image has that is not free, the notice about Debian, the sum, the sources and what has not been tried | The owner approves it |
| The questions [for a lawyer](#for-a-lawyer) | A lawyer |
| Whoever reports a security problem needs an address, and somebody has to make a new image when the system has serious corrections: the one of a fixed day gets old | The owner |

## For a lawyer

Nobody with that knowledge has looked at any of this. What has to be asked before an image is given out, in the words of the licences (text of Debian for version 20250410-2):

1. **`phanfw.bin`, of `firmware-qlogic`**: "Redistribution and use in binary form, without modification, for use in conjunction with QLogic authorized
   products is permitted provided that the following conditions are met". Among them: "Reverse engineering, decompilation, or disassembly of this firmware is not permitted."
   An image goes to people who may not have such a product.
2. **`cbfw-*.bin`, `ct2fw-*.bin` and `ctfw-*.bin`, of `firmware-qlogic`**: "QLogic grants permission to use and redistribute these firmware files for use with
   QLogic BR-series devices, but not as a part of the Linux kernel or in any other form which would require these files themselves to be covered by the
   terms of the GNU General Public License." In the image they are files of their own, as in Debian; the ones that a node needs to start also go in its `initrd`, next to programs under the GPL.
3. **Part of `firmware-realtek`** (`rtl8153*`, `rtl8156*`, Bluetooth and wireless, which are left out of the image but not of its package): "No reverse engineering, decompilation, or disassembly of this software is
   permitted", and a licence of patents that only covers the software alone or "in combination with an operating system licensed under an approved Open Source license".
4. Whether keeping the exact packages of the firmware beside the image is enough, as there is no source of them to give.
5. Whether the notice about Debian, and the folder `EFI/debian` that its signed loader needs, are right.
6. **The libraries for the TPM** (`libtss2-*`, version 4.1.3-1.2, with the source of Debian). The code is under BSD-2-Clause and the packaging of Debian, `debian/*`, under GPL-3.
   The same `copyright` file has a notice of the Trusted Computing Group without saying which files it is for: "Redistributions in binary form must reproduce the above copyright
   licenses". Whether giving out that `copyright` file inside the image, and the source beside it, is enough for the three.

## To be decided

1. Whether the image also carries `firmware-intel-misc` and the microcode of the processors.
2. Who signs the image, and with which key. It can be the same one as for the [packages](UPDATES.md#who-can-do-it).
3. Whether it is published, and where.
