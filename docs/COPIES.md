# Copies of a machine while it runs

**Copy it as it is now**, in the menu of a machine that is running, makes from 1 to 20 machines with its disks as
they are at that instant. The original goes on running. Making them takes seconds, whatever the size of the disks,
and they can be used after two starts of their system.

A copy starts from the disks, as after a power cut, and not from the memory. If the guest agent of the original
answers, its files are at rest first. The copy of a machine that is off is another matter: it copies the disks
whole, or links them to a template.

## The disks

The base is an internal snapshot of the disks of the original, taken as any other. Nothing is moved: the disks of
the original stay the same files, in the same place. A `qemu-nbd` for each disk gives that snapshot, only to read,
to all the copies. What a copy writes is in a disk of its own, which begins empty.

- What the original rewrites is kept while there are copies. Its page says how much that is, looked at every five
  minutes, and warns when the location is filling up, with **Separate them** beside it.
- **Separate** copies to a disk of its own what a copy still shares, while it runs or with it off. The room is
  checked before. Then neither machine needs the other.
- When the last copy is separated or deleted, the snapshot goes by itself if the original is off. If it is running
  it stays in its list of snapshots until somebody deletes it, because that stops the machine for some seconds for
  each 100 GiB written.

If a `qemu-nbd` ends, another is started and the copies go on. A copy that waits for longer than 30 seconds is
paused, never given an error, and says that it waits for the disk that it was copied from. It goes on by itself.

## The identity

A copy believes that it is the original. Two machines with the same address, name and identity disturb each other,
so until that is settled the network cards of a copy are connected to nothing. Their cables seem to work, so that a
fixed address shows, but no packet leaves.

What Oxhive gives a copy: a number, a name, the identity of the machine (UUID), the addresses of its cards and, if it
has one, an empty TPM. The rest is inside:

| The guest | What happens |
|---|---|
| Linux whose agent runs programs | It gets another host name and machine-id, and forgets the addresses that DHCP gave it. Then it is restarted on its networks |
| It has a fixed address, in its system or in its initial configuration | The same, but it is not connected: a person changes the address from its screen, and connects it |
| Windows, no agent, or it fails | Nothing is changed in it. A person decides, on its page |

A copy starts twice: once apart, for its agent to change it, and once on its networks. So it can be used later than
it is made: after two starts of its system. With an initial configuration (cloud-init), the first start sees that of
the original, so that nothing is done again nor waits for a network that is not there, and the second one sees its
own, which gives it its keys of the SSH server.

So how long it takes until it can be used is what its system takes to start twice and to shut down once. Measured
twice with cloud images on a computer of GitHub Actions, which is itself a virtual machine, with 2 processors and
1 GiB for each machine, until its SSH server answered and it reached its network:

| | Made and started | One copy usable | Three at once |
|---|---|---|---|
| Debian 13 | 0.3 s for one, 0.3 to 0.6 s for three | 36 to 38 s | 47 to 51 s |
| Ubuntu 24.04 | 0.3 s for one, 0.6 s for three | 58 to 63 s | 70 to 84 s |

The first start, until the agent answered, was about 18 s of each, and up to 28 with three at once. The new identity
took from 3 to 10. Shutting down took Debian 2 s and Ubuntu more than 20. The original stopped writing for 0.26 s at
most. Separating the three while they ran, measured once, took 24 s and 22 s: it depends on what their disks have.

Twenty at once, of 512 MiB each, in a small virtual server of GitHub with four processors, measured once with each
system: the last one answered 330 s after the click with Debian 13 and 395 s with Ubuntu 24.04, the first one after 255
and 197. The original stopped writing for 0.74 to 0.77 s. Twenty systems starting on four processors is what takes the
time.

The page of the copy always lists what is not changed: keys of the SSH server without cloud-init, membership of a
domain, licences, and the passwords and certificates that are in its disks.

## The identity of its computer

The tables of the firmware have a number (UUID) by which a system knows its computer: licences of Windows and some clusters go by it. Each
machine has one from its first day.

- It stays when the machine starts, moves, goes back to a snapshot, is restored over itself or is started on another node by high availability.
- A copy, a machine made from a template and a backup restored as another machine have another. A backup restored under its old number
  when the machine is not there any more is the same machine, and keeps it.
- One brought from Proxmox VE or from VMware ESXi or vCenter keeps the one that it had there, unless a machine of this node already has it. A file (OVA,
  OVF or a disk alone) is not asked for it, and the machine gets a new one.
- A machine made by an earlier version has none, and its system sees zeros. It stays like that, because Windows would take a new one for a
  change of computer. A copy of it does get one.

## Copies of a machine that is off

They ask for their address as themselves, and never as the original:

| The copy | What happens |
|---|---|
| It has an initial configuration (cloud-init) | Each card asks for its IPv4 address by its own MAC, not by the identity of the system. It is on its networks from its first start |
| It has none, and shares a network with others | As the copy of a running one: its cards are connected to nothing until its agent changes it, or a person connects it |
| It has none, and its cards are only in NAT | Nothing. Each machine in NAT has a network of its own |
| Of a template, without an initial configuration | Nothing. The disks of a template have to be prepared before (an empty `/etc/machine-id`, sysprep in Windows) |

- Before its first start such a copy can also be made a template, exported or copied again.
- Machines configured before this version go on asking as they did, so that their address does not change. Their copies do not.
- `dhcp-identifier` is for the systems whose network is set up by netplan, such as Ubuntu and Debian. The others ask in the way of their own.
- An IPv6 address given by DHCPv6 still depends on the machine-id, which a copy with an initial configuration keeps.

## A backup restored beside its original

A backup restored as another machine is that installation, with its identity. Every paired node is asked whether the
original is there:

| The original | The restored one |
|---|---|
| Is nowhere, or was deleted on this node | It is on its networks from its first start, with nothing asked |
| Exists, and the restored one has a new network address | Its cards are connected to nothing until its agent gives it another identity, or a person connects it |
| Exists, and the restored one has the same network address | A person connects it, on its page |
| A node does not answer, or is of an earlier version | The page says which node, and a person connects it |

Cards in NAT are always connected. A machine started from a backup, and the automatic trial of backups, do not change
with this: they have their own ways of being kept apart. With the same address, two machines still cannot run at once on
the same node.

## What can be done meanwhile

| | While copies share its disks | A copy that shares them |
|---|---|---|
| Start, stop, change settings | Yes | Yes |
| Take a snapshot, return to one | Yes | Not until it is separated |
| Backup | Yes | Not until it is separated |
| Add a disk, grow one, give back space | Yes | Not until it is separated |
| Take a disk away | Refused | Not until it is separated |
| Move it or its disks, restore over it, make it a template | Refused | Not until it is separated |
| Copy it again | Yes | Not until it is separated |
| Export it | Yes | Not until it is separated |
| Protect it with high availability | Refused: another node would start it without knowing of its copies | Not until it is separated |
| Delete it | Refused | Yes |

A machine that is already protected by high availability cannot be copied while it runs.

A copy inherits the hardware and the limits of the original. It does not inherit the automatic start, the published
ports, nor the devices or the folders of the node: it could write in a folder as if it were the original. Whoever may
share folders can give them to it once it is connected. If the system of the original mounts one from its `/etc/fstab`,
it needs `nofail` there, or [the copy stops at boot](FOLDERS.md#setting-it-up).

If whoever makes it may not decide what each machine gets of the node, one with more importance than normal is made
normal.

Making copies needs the permission **Copy machines** on the whole node, as the copy of a machine that is off.
Separating one, or connecting it, needs to be able to change that machine.

It needs Linux and `qemu-nbd`, which comes with `qemu-img`.

An earlier version of Oxhive does not know what these copies are. The page of the updates names them before
returning to one.
