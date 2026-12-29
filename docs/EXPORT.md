# Taking a machine to another platform

A machine leaves as an OVA, for VMware, VirtualBox and others, or only its disks do, as qcow2 or raw
images. The code is in `crates/oxhive-vm/src/manager/export.rs` (the way), `export/pack.rs` (the formats)
and `export/ovf.rs` (the description, and what it cannot say). It is in the menu of each machine.

What was checked: an OVA of a running Linux was opened by the OVF Tool 4.6.3 of VMware, with its check against
the schemas, and imported by VirtualBox 7.2.4. The disks that each of them made are identical to the ones that left.
**No machine was started there**, and neither vCenter, ESXi nor a Windows was tried. With the drive of the node full
during an export, the download is cut, the guest goes on without losing anything, and with room again it works:
`crates/oxhive-vm/tests/real/export.py` repeats all but the two foreign programs with every change. Besides, the
description against the rules of the standard ([OVF 1.1.1, DSP0243](https://www.dmtf.org/sites/default/files/standards/documents/DSP0243_1.1.1.pdf))
that we use, one by one in the tests; the disks with `qemu-img`; and that Oxhive imports it with the same contents.

That an exported system starts, with what it had, was tried by importing it here again (`crates/oxhive-vm/tests/real/living.py`): Debian 13 with
PostgreSQL 17, a disk of 8 GiB, on KVM, once with UEFI and once with BIOS.

- **While it ran, with its database being written all the time.** It leaves as after a power cut, and so it started: every number that the
  database had saved before the export was asked for was there and none was missing in between, its tables and indexes were right, and so was
  the checksum of every page. The one that it came from went on.
- **Switched off, without compressing, and imported with its disk on SATA instead of VirtIO.** It had exactly the same, and its database went on.

In vSphere a machine has to be [powered off to be exported](https://knowledge.broadcom.com/external/article/417453),
and Proxmox VE documents no command that makes an OVA: people [ask how](https://forum.proxmox.com/threads/how-to-export-a-vm-or-container-as-an-ova-image-file.79098/)
and write tools for it. Neither was tried by us.

## How it is made

1. It is said what stays behind, before anything starts.
2. The disks are frozen at one instant. A stopped machine cannot start until the end. A running one goes on, and what its
   guest overwrites is set aside first in the data folder, as in a backup: if there is no room for that, the export
   fails and the guest does not notice.
3. Everything is measured, because in an archive the size of each file goes before it.
4. The browser fetches the file, which is made while it is sent. **It is never on the node**, so no space is
   needed for it. Its exact size is said at the start, so a browser knows when something is missing.
5. At the end, its task shows the SHA-256 of the whole file.

A suspended machine is not exported: its memory would stay here, and its disks alone are those of a system that did not
shut down. It has to be resumed first. While one is being exported it cannot be suspended, nor can a snapshot with memory be
taken or returned to: what is set aside for the export goes with its QEMU.

If the connection is cut, the same can be fetched again for 10 minutes. After that the export ends by itself, because
the disks cannot stay frozen for ever. Four machines at once in a node, at most.

The memory of the node is for its machines, so an export takes the same for a small disk as for a large one: it reads up to 4 MiB
at a time and waits for whoever receives them. Of a disk with very many empty areas only the 262,144 largest are kept in a list, and the
others are read as if they had something. `crates/oxhive-vm/tests/real/export_memory.py` measures it with every change.

| | Before the download starts | Size |
|---|---|---|
| OVA, compressed | The disks are read once | Small |
| OVA, without compressing | Nothing | What is used in the disks |
| qcow2 | Nothing | What is used in the disks |
| raw | Nothing | The whole disk, also what is empty |

Compressing reads the disks twice: once to know the size and the sums, and once to send it. If both did not give the
same, the download would be cut and never look complete. An empty stretch gives nothing to send, however long it is to read,
and another node on the way takes a minute without anything for a failure: a compressed piece of zeros goes every 64 MiB of it.

Several disks without their machine go in one tar file with `SHA256SUMS`, which `sha256sum -c` reads.

## The OVA

- First the description, then the manifest and the disks in order. Without compressing, the sums are not known before,
  so the manifest goes at the end, where the standard also allows it. The OVF Tool accepts it, with a warning that it had no
  sums for the disks when they arrived. They are SHA-1, the only ones in this version of the standard. They
  find damage; they are not a signature.
- The disks are VMDK `streamOptimized`, at most 2 TiB of contents each. A fuller one is refused, and can go as qcow2.
- Disks go on a SATA controller and the cards are Intel, because those are the ones that everybody has. A disk that [came on PVSCSI](BRING.md#the-controller-of-its-disks) goes on it.
- A file of 8 GiB or more has its size in the way of GNU tar. The standard has no way to write it.
- What only Oxhive understands (VirtIO, the kind of its network card, ARM, Windows, Secure Boot and that it had a TPM) goes in a section of our own marked as
  optional. When it is imported here again it comes back, except what this node cannot give, which is written in its note.

When an OVA is imported, from anybody, the sums of its manifest are checked. What the manifest does not mention is not.

## What stays behind

The TPM and what it guards, the memory of the UEFI firmware, the devices and folders of the node, snapshots, the disc in the drive, the initial
configuration, published ports, tags, notes and the automatic start. The page says the ones that can
stop the system from starting, or lose something, for that machine.

## Who may do it

A permission of its own, *Download machines and their disks*, that administrators have. It is not part of
changing a machine: with it everything inside a machine leaves the node. Asking for it and each download are
in the [audit log](AUDIT.md).
