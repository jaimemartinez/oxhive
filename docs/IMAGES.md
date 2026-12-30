# Images from their address

*Images* and *Import* can download an ISO image or a disk by themselves: *From an address*. The node does it,
so the browser can be closed. The code is in `crates/oxhive-vm/src/downloads.rs` and `ui/downloads.js`.

## What goes wrong elsewhere

- Checking the sum is optional and hidden, so nobody does it. Here the published sum is looked for beside the image
  (`SHA256SUMS` and the other usual names, and those that Fedora and FreeBSD give to theirs) and used unless somebody says otherwise. Without any sum, that has to be chosen, and
  the image is shown as *Not checked* from then on.
- A download that is cut has to begin again, and what was left looks like an image. Here it goes on where it was, also
  after a restart of the node, and has another name (`.fetch`) until it is whole **and** checked.
- "Download from an address" lets whoever may bring images ask things of the inside of the network in the name of
  the node. See below.

## The journey

1. The address. The node says what is there: the name, the size against the free space, whether it can go on after a cut, and the published sum.
   A web page or a compressed file is told at once, not after four gigabytes.
2. *Download*. The page shows how far it is. If the connection is cut it tries again by itself, after 2 seconds at first and 2 minutes at
   most, and gives up after a day without a new byte. Then it stays as *Stopped*, with the reason, *Go on* and *Remove*.
3. At the end the whole file is read back from the drive and its sum compared. If it is not the published one, it is deleted. After a cut it is
   tried once more from the beginning, because the mirror that went on may have had another version.

A sum from the same server proves that the file arrived whole. It does not protect from a server that was broken into; for that, take
the sum from another place and paste it. The signatures of the lists of sums are not checked yet. MD5 and SHA-1 are refused.

## When the browser sends the file

`crates/oxhive-vm/src/uploads.rs` and `ui/upload.js`.

- Before sending, the page asks whether a file with that name and size would be taken. A browser that is still sending does not read
  why it is refused: it only sees that the connection is cut.
- A computer whose network falls says nothing, and here the connection stays open. An upload that gets nothing for 60 seconds is given up
  and what had arrived is deleted. After 10 seconds without anything, the same file sent again takes its place.
- It does not go on where it was: it begins again. For large files over a bad connection, *From an address* does.

## Which addresses

What the node can reach is more than what a person can: its own services, the network of the nodes, and the
address where clouds serve credentials.

| Address | |
|---|---|
| Public | Yes |
| Private (10.x, 192.168.x, 172.16.x, 100.64.x, fc00::) | Only the places in a list, name and port one by one. **An administrator of everything** writes it, at the browser of that node; whoever has only the permission to manage images cannot. A change of the list is in the audit log |
| This node, by any of its addresses, also public ones | Never, even if it is in the list |
| 127.x, link-local (169.254.x), multicast, reserved | Never |

- Each redirect is looked at like the first address, up to five.
- The list of sums is looked for under fifteen names, three at once and until there is one. All at once, the server of Proxmox took it for an
  attack and did not answer that node for a minute: the image was seen, and then it could not be downloaded.
- If none of the addresses of a server answers, what is said is what happened with one that the node has a way to.
- The name is looked up once, and the connection is made to the address that was looked at. A name that changes in between gains nothing.
- IPv4 addresses inside IPv6 ones count as what they are.
- Without encryption (`http://`) the sum has to come from another place: a list that came without encryption does not count.
- What the server answers is never shown: only that there is a web page, an error number, or an image.
- Users and passwords inside an address are refused. A key after the `?` is kept in `downloads.json` to go on later, and shown only to
  whoever manages images. The audit log has only the name of the server.

Public addresses can still belong to something that trusts the node by its address, as a machine of the same company with a public one.
That is for the firewall of the network.

## An image that is cut short

QEMU reads zeros past the end of a file. An image whose copy or upload was cut is converted without an error, `qemu-img check` finds nothing in
it, and the machine has an empty part where its data was. So before one is used its tables are read, and the end that they promise is
compared with the length of the file:

| Format | What is known |
|---|---|
| qcow2 | Where each cluster is, also the compressed ones, and the tables. The last cluster may stop where the disk does. Snapshots inside are not looked at: they are not imported |
| VMDK | Where each piece is. The compressed ones of an OVA end with a mark; without it, how much is missing is not known |
| VDI, VHDX | Where each piece is |
| VHD | Where each piece is, and the mark at its end. A fixed one has only that mark: without it, it is refused with that reason |
| Raw | Nothing of itself, but that it has whole sectors. If it has a table of partitions, where they end. **Otherwise a cut cannot be noticed**: the page says it, with the exact size to compare with the original |
| OVA | The length of each file inside, also the one that its description says, and then each disk as above. Those of VirtualBox lack the two empty blocks that end an archive: see below |
| ISO | How long its own header says that it is. Discs that only have the newer format (UDF) do not say it there, and are not looked at |

In short: if the disk comes as qcow2, VMDK, VDI, VHD, VHDX or OVA, a cut is noticed. If it comes as raw (`.img`, `.raw`), compare its size
with the original yourself. None of them tells of damage in the middle of a file that has its whole length: only a sum does.

One that is short is refused, with how much is missing at least. The list of *Import* shows it before anybody tries. An image that is downloaded without a
published sum is not kept if it is short. With a sum that is right it is kept, because it is what its author published.

The tables of a disk are read up to 8 GiB and for 10 minutes, so a file made on purpose cannot keep the node busy without end, and *Cancel*
stops it. A disk of almost 64 TiB with the usual pieces of 64 KiB has as much. Beyond that it can be used, the page and the notes of the machine say that it was not looked at
whole and that a cut cannot be ruled out, and the image is not deleted once the machine is made.

An OVA without the mark of its end is taken if it ends just where its last file does, and every file that its description names is there. If it also has the sums of its disks, they are
checked as always. Without them the list and the note of the machine say that the contents of the disks could not be checked: a cut just before the sums looks the same.

Some programs may leave the last piece of a file short although nothing is missing. If only the end of that piece is not there, the message says so.

An installation disc that is cut starts, and fails in the middle with errors that do not say why. It is not kept either, unless it comes with its
right sum, or *keep it as it is* is written in the page (`as_it_is` in the API). Then the list of *Images* goes on saying what is missing.

To rescue what there is, the page asks to write *zeros for what is missing*; in the API it is `missing_as_zeros`. The note of the machine says from then on what it
was made from, and the audit log that it was asked for. The sums of an OVA are not looked at then: what is cut cannot have them.

The disks of a machine that is [brought from another platform](BRING.md) are looked at in the same way, and it does not come if one is short. There
the page has no rescue: import that image by itself.

A [backup of Proxmox VE](BRING.md) (`.vma`) is opened while it arrives, and one that is cut is refused then and leaves nothing. Its disks are looked at once more when the machine is made.

Restoring a backup does not go through a file like these: each piece is checked against its sum and written to a new disk.

## Limits

Two downloads at once, and the rest wait. One GiB of the drive always stays free. If the server does not say how long the file is and there is no sum,
it is refused, because a cut would look like the end. Compressed images (`.xz`, `.gz`) and proxies are not supported yet.
Only the certificate authorities of the system are trusted.

## What has been tested

With servers made for the tests, that cut, go silent, answer with errors, redirect, change the file halfway, send a page or do not say the
size; also with the node closed in the middle and zeros after what was written for sure. See `src/downloads/tests.rs`.
