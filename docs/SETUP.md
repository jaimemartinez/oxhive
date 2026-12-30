# How the node should be

*Nodes*, *How it should be* looks at the system of the node under Oxhive: how each thing is, how it should be, since when
it differs, why it matters, and a repair whose exact change is shown first and can be undone. The code is in
`crates/oxhive-keeper`, `crates/oxhive-vm/src/setup.rs` and `ui/setup.js`.

## What goes wrong elsewhere

- **A tool that puts everything back by itself** fights with whoever changed something on purpose, usually at night.
  Here nothing is repaired without a person who saw the change.
- **Two hundred checks and a mark out of a hundred.** People repair the mark and not the node. Here there are few,
  and each one says what happens if it stays as it is. There is no mark, and Oxhive does not claim to comply with any guide.
- **The repair of SSH that leaves everybody outside.** Here it undoes itself unless somebody confirms it.
- **The file is right and the program does something else**, because another file is read before. Here what counts is what the
  program says that it does, before and after.

## What is looked at

| Thing | It should be | Repaired from here |
|---|---|---|
| Time | In time with a server; those of the definition, if it has any | Yes, with systemd-timesyncd. With chrony or another it is only looked at |
| Time zone | The one of this place, chosen by somebody. UTC by itself is how a system begins, and it is told until somebody chooses it | Yes, and it can be changed when it is right too |
| Name | The same now and after a restart | No: other modules use it |
| Servers of names | At least one; those of the definition, if it has any | Yes, with systemd-resolved |
| SSH | Nobody enters with a password, and root only with a key | Yes |
| Updates of Debian | The fixes of the version that is installed install themselves, only those, and without restarting the node: [which](UPDATES.md#the-system-under-oxhive) | Yes, if `unattended-upgrades` is installed. The image brings it, on |
| Kernel | KVM is ready. KSM as the definition says. The kernel in use is the newest one installed of its kind, no machine runs a QEMU from before the installed one, and `/sys/devices/system/cpu/vulnerabilities` says nothing is open | Only KSM |
| Certificate of the page | Valid, with more than 14 days left if somebody has to renew it | On [its page](CERTIFICATES.md) |
| Services | The ones of Oxhive that are on from the first day, on; those that send passwords without encryption, off | Yes |
| Firewall of the node | Only Oxhive and SSH answer to the network. The rest, closed or kept so with its reason | Yes, by program |
| Way to the node | One card, or two with a cable in both | [Two cards](NETWORKS-NODE.md), one of them waiting |
| Users of the system | Nobody else with the number of root, nobody without a password; and who can become root | No |

The IOMMU and vhost are not here because Oxhive does not use them yet.

What could not be read is *Not known*, with the reason, and never good. *Since* is since it was first seen to differ.

**Keep it so** is for what is so on purpose. It asks for the reason, keeps who and when, and covers only the value of that day: if it
changes again, it is told again.

**The definition** is what a site chooses: servers of time and of names, and KSM. The rest is the same everywhere. It can be saved in several
nodes at once, and each one repairs only what is accepted there. What a node keeps, and why, is of that node. There is nothing in
it that makes a node weaker: to let root in with a password cannot be written.

## How a change is made

1. The keeper works out the change: whole files of its own (`00-oxhive.conf` next to those of the system), services that are turned on or
   off, one value of the kernel. No file of anybody else is edited. If a file with that name is of somebody else, it refuses.
2. The page shows it, with its sum. Accepting sends the sum, and the keeper works the change out again: if the sum is not the same,
   because the node changed or because the page is old, it refuses.
3. How it was is written to the disk before anything is touched.
4. The files are written, checked (`sshd -t`), and only then the service reads them.
5. It looks again. If it is still not as it should be, because another file decides it, all is put back and it is said.
6. If it can cut the way to the node (SSH, firewall, servers of names), it waits for somebody to confirm it: 3 minutes, or up to 15. Another
   unit of systemd (`oxhive-keeper-undo-…`) undoes it if nobody does, even if the service fell or was stopped and masked. After a power cut it is undone when the node is back.

**Undo** puts a thing back as it was before the first change that was made from here. If somebody changed one of those files later, it refuses.
What may cut the way also when it is undone (servers of names) waits for a confirmation too: without one, what there was stays. To undo SSH or the firewall only opens.

On the console of the node, `/usr/lib/oxhive/oxhive-keeper undo` undoes the one that waits, and `look` shows the same as the page.

### Time and time zone

The time zone is looked for by a city or a country, and the change is made by the service of the system that looks after the clock (`timedatectl`). The keeper
does not write in `/etc` for it. The one that somebody chose is kept as what this node should be, so if it is changed from a console the page tells it.
It is of this node, and does not go with the definition to others.

- **What follows it**: the hours of the automatic backups, and what the node writes in its own logs. A stretch of backups that had already begun goes on.
- **What does not**: the page shows its hours by the clock of the computer where it is open, each scheduled rule keeps the zone that was chosen for it, and
  the machines have their own.

A clock that is in time with no server is told in the overview by itself, before the rest: with a wrong hour the certificate of the page,
the codes of the second factor and the hours of the backups fail. High availability does not need it: it only compares durations. Nor do the nodes to know
each other: they compare the certificate itself, and not its dates.

### SSH

Passwords are not turned off if that would leave nobody. Somebody counts if they have a key that sshd would really take, and can then become
root. It is asked to sshd for each person, with the settings that there would be: the file of keys that it reads and its permissions, the lists of
who may enter, and whether a key is enough. A key with limits (`command=`, `restrict`) does not count, and in doubt none does. If nobody
could enter before either, nobody is left out, and it is allowed.

The page proves that the page still answers, not that SSH does. So before confirming it asks to open a second connection by SSH.

### Firewall

It does not say who may come in. It lists the programs of the node that answer to the network and are neither Oxhive nor SSH, and closes the
ones that a person chooses. All the rest stays as it was. So the page, the cluster, the moves between nodes, the remote access, the load
balancer, the clients of NFS and iSCSI, the addresses and names that the node gives to its networks, and the neighbour discovery of IPv6 need no exception:
nothing of this module could close them.

- **A closing belongs to a program, not to a number.** Every ten seconds it is looked at who has each port. If it is Oxhive now, or another
  program that was installed later, the closing stops counting, and the other program is told on the page by itself.
- **What is connected stays connected**, and what goes inside the node is not touched.
- **The table is its own** (`inet oxhive_keeper`), with no policy that closes. It needs nothing of the tables of the networks, whoever starts first, and if
  somebody empties the rules of the node it is back in ten seconds.
- **With another firewall** (ufw, firewalld, rules of one's own for what comes in) it is not known what is closed, it is said so, and nothing is offered.
- `rpcbind` and its companions are not closed while the node has folders of NFS 3 mounted, or shares its own. NFS 4 does not use them.
- Ports that change each time, and programs that are not a service of the system, are told and not closed.
- **Undo** opens all that was closed from here. Each closing waits to be confirmed, as SSH does.

Something is only closed while the keeper looks at who has each port. When it stops, it takes its table away, and closes again when it starts. So a program can be
reached for some seconds while the node or the keeper starts.

### Servers of names

The names that the node needs are looked up before and after: where its packages come from, its servers of time and the nodes that it is
paired with. If one that was found before is not found with the new servers, all is put back at once.

## Networks and containers

`oxhive-net` and `oxhive-box` are services of root, so a node does not run them until somebody wants them. The pages of networks and of containers turn them on, and off again. The keeper does it
(`src/parts.rs`), because it is the part that already changes the services of the node for the page.

- **Two things and no more.** What arrives says "networks" or "containers", "on" or "off", and who asked. The names of the services are written in the program. Anything else is refused before it is looked at.
- **Turning on changes nothing of the network by itself.** Only `127.0.0.1:8084` opens, inside the node, for the API of the networks. What a new network changes is shown before, as always.
- **It installs nothing.** The package of Oxhive brings what they need. If something is missing, it says which package.
- **It is on when it answers**, and not when systemd says that it started. If it does not answer in 20 seconds, it is put back as it was, and the page has the reason that the service gave.
- **Turning off is refused while something uses it**, and it says what: a network, a group of cards, a change that is not confirmed, a machine with a card on a network or on a bridge, also one that is off, or a container,
  also one that is stopped. The keeper looks by itself, before and after stopping the service, so the machine manager cannot skip it, except for the machines that are off, which only the machine manager knows.
- **Two people at once** wait for each other, and the second one gets what there already is.
- **What somebody decided in a terminal is not changed**: a service that is masked, for instance, stays so.
- It stays after a restart and after an update, because systemd keeps it.

Others: in [Proxmox VE](https://pve.proxmox.com/pve-docs/chapter-pvesdn.html) networks and containers are always there, and giving addresses takes a package and a terminal. [TrueNAS](https://apps.truenas.com/getting-started/initial-setup/)
starts its applications when somebody chooses where to keep them, and Cockpit offers to start the service of Podman. Turning both on from the first day would be
simpler, but it leaves two more services of root in every node that only has machines.

## Who can do it

An administrator of everything, from the browser and not with a token, and with their second factor if they have one. It is not in the
catalogue of permissions, so no role of one's own can have it. For another node, the second factor is asked for where the person is, and
does not travel. Everything is in the [audit log](AUDIT.md), also who confirmed.

The keeper has a record of its own, which the machine manager can neither read nor change: what was asked, the exact change with what there was before, and how it ended.
It is written before anything is touched, and if it cannot be written nothing is done. `/usr/lib/oxhive/oxhive-keeper log` shows it. Who asked is what the machine
manager says. It keeps the last 16 to 32 MiB, which are many thousands of changes.

## What it can write

systemd opens four folders for the keeper and leaves the rest of the system to be read: `/etc/ssh/sshd_config.d`, `/etc/systemd`, `/etc/apt/apt.conf.d` and
`/etc/tmpfiles.d`. It does it when the service starts, so a folder that comes later, as that of SSH when it is installed after Oxhive, is closed.
The keeper sees it in ten seconds and, after answering what it was asked, starts again by itself. The page waits for it those seconds. Meanwhile a repair is not even offered to be accepted, and it says to wait.

## What if the machine manager is broken into

`oxhive-keeper` runs as root, but the system is only to be read for it, except the four folders where it has its files. It can open no
connections, and it can change the rules of the network of the node. The machine manager can ask it for the changes of this page and nothing else. The worst of them are to give the node other
servers of names or of time, to close a program that is not of Oxhive nor SSH, or to put back what was there before Oxhive changed it. It cannot run a command, write a text or a path of its
own, or let anybody in. Without the service (`systemctl disable --now oxhive-keeper`), all of this is shown as not known and the rest goes on.

Nothing is sent outside. The names are asked to the servers of names, as the node does anyway.

It can turn networks and containers on, which are services of Oxhive with the permissions of root, and off when nothing uses them. Whoever has the machine manager then has two more services to talk to.
A node that never uses them can have them closed for good, in a terminal: `systemctl mask oxhive-net oxhive-box`.

It can also switch the node off or restart it, as it already could with every machine in it. Nothing is lost by that that a
person at the button would not lose.

## Without the keeper

If the package is taken away, or the node goes back to a version that does not have it:

- **Firewall**: it closes nothing, so **what was closed answers to the network again**. The page tells it, by name, before going back. Stop first the programs that should not answer. The keeper takes its table away when it stops. If a table is left in some other way, `nft delete table inet oxhive_keeper` or a restart of the node takes it away.
- **Files**: they stay and go on working, because they are settings of the system: `/etc/ssh/sshd_config.d/00-oxhive.conf`, `90-oxhive.conf` in
  `/etc/systemd/timesyncd.conf.d` and `/etc/systemd/resolved.conf.d`, `/etc/apt/apt.conf.d/99oxhive` and `/etc/tmpfiles.d/oxhive-ksm.conf`. Opening SSH again only because
  a program left would be worse. To have it as before, delete the file and reload or restart its service.
- **A change that waited** is undone in its time: the unit that undoes it is another, and goes on.
- What there was before is in `/var/lib/oxhive-keeper`. With a version that has the keeper again, the page can undo it as always.

## What is missing

- Rules of the firewall by address (who may reach what), and to open one program again without opening the rest.
- Alerts: what differs is on the page and in the overview, and is not sent to anybody.
- Installing packages, the options that the kernel starts with, the name of the node, and creating or blocking users.
- Parts of the settings of SSH for some people (`Match`) that allow what should not be are told, and are changed by hand.
- Other systems than Debian: the updates are not looked at there.
