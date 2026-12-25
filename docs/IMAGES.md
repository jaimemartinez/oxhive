# Images from their address

*Images* and *Import* can download an ISO image or a disk by themselves: *From an address*. The node does it,
so the browser can be closed. The code is in `crates/oxhive-vm/src/downloads.rs` and `ui/downloads.js`.

## What goes wrong elsewhere

- Checking the sum is optional and hidden, so nobody does it. Here the published sum is looked for beside the image
  (`SHA256SUMS` and the other usual names) and used unless somebody says otherwise. Without any sum, that has to be chosen, and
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
- The name is looked up once, and the connection is made to the address that was looked at. A name that changes in between gains nothing.
- IPv4 addresses inside IPv6 ones count as what they are.
- Without encryption (`http://`) the sum has to come from another place: a list that came without encryption does not count.
- What the server answers is never shown: only that there is a web page, an error number, or an image.
- Users and passwords inside an address are refused. A key after the `?` is kept in `downloads.json` to go on later, and shown only to
  whoever manages images. The audit log has only the name of the server.

Public addresses can still belong to something that trusts the node by its address, as a machine of the same company with a public one.
That is for the firewall of the network.

## Limits

Two downloads at once, and the rest wait. One GiB of the drive always stays free. If the server does not say how long the file is and there is no sum,
it is refused, because a cut would look like the end. Compressed images (`.xz`, `.gz`) and proxies are not supported yet.
Only the certificate authorities of the system are trusted.

## What has been tested

With servers made for the tests, that cut, go silent, answer with errors, redirect, change the file halfway, send a page or do not say the
size; also with the node closed in the middle and zeros after what was written for sure. See `src/downloads/tests.rs`.
