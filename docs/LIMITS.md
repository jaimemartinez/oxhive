# Known limits

What does not work, or works in a way that somebody would not expect. Those of each part are in its own page;
those of containers, in [CONTAINERS.md](CONTAINERS.md#limits-that-are-known).

- Each user has a role (viewer, operator or administrator) over everything or over a list of VMs. Roles of your
  own and groups can be given over machines, tags, networks and storage locations, and the page says why somebody
  can or cannot do something. People can create their own machines inside a project, up to its limits.
  [How it works](ACCESS.md).
- People, and what is given to them over a machine, are of each node. Moving a machine says before who would lose it
  ([how](ACCESS.md#when-the-machine-goes-to-another-node)), and one list for the whole cluster is only [a design](design/cluster-people.md).
- Leaving a group at the provider is noticed the next time the person signs in: until then the open
  session goes on, for as many hours as you set (12 at most). Signing out at the provider does not
  end it either. Users created by the provider cannot make API tokens, which take a password.
- Groups are read from the ID token only. Providers that leave them out when there are many (such as
  Entra ID) need to be told to send only those of the application.
- Login attempts are limited by address: behind a proxy, everyone shares the same limit.
- The self-signed certificate lasts a bit over two years and is replaced a month before it ends:
  the browser then warns again, and the new fingerprint is in the log.
- The TPM of a machine is a file in its folder, and it is also in its backups: whoever has them can
  open a disk encrypted with BitLocker. A copy gets an empty TPM and asks for the recovery key. It travels
  with the machine when it [moves to another node](MIGRATION.md#machines-with-a-tpm), off or running. But then the
  disks are copied too, also when both nodes see them in a shared location: only a machine without a TPM leaves them where they are. The
  TPM has no manufacturer certificate, so remote attestation does not work. If AppArmor confines
  `swtpm`, a data folder outside your home needs a rule in `/etc/apparmor.d/local/usr.bin.swtpm`. The package
  adds the one for `/var/lib/oxhive` and takes it away when it is removed.
- On Windows machines are not confined: whoever broke out of QEMU would have the permissions of the
  user that runs Oxhive.
- Windows has no driver for VirtIO. It is installed with [another network card](NETWORKS.md#the-card-that-a-machine-sees) and a SATA disk, which are slower, until it
  gets the drivers from their ISO.
- On Windows, QEMU is controlled through a 127.0.0.1 port without a password, so other
  programs on the same machine could control the VMs. Linux uses a private socket.
- On Windows, VMs with legacy BIOS run without acceleration, because WHPX stops with it.
  Use UEFI whenever you can.
- Automatic start runs once per boot of the node, so restarting Oxhive never starts a VM you had
  switched off. Windows does not count as a boot a shutdown with Fast Startup; a restart does.
- The guest agent is never needed for anything. VMs started by an earlier version connect it the
  next time that they are shut down and started, not when they restart from inside.
- Snapshots cover the disks, not the configuration; the UEFI variables, only in machines with a TPM,
  together with it. Going back to one needs the VM stopped. One taken with the memory also keeps the
  configuration and those variables, and goes back to the VM running, on the same node and with the
  same version of QEMU or a later one, if it can still give the [same processor](PROCESSORS.md). If not, its disks can still be used.
- A suspended VM, and one that goes back to a snapshot with memory, wakes up with the clock of that
  instant. The guest agent puts it right; without it, that is up to its own system.
- A backup or snapshot of a running VM is taken with the file systems of the guest at rest if it has
  `qemu-guest-agent`. Without it, or if it does not answer, it is what a power cut would leave, and
  it is marked as such, with the reason: the guest recovers as it would after one. Databases may still
  need their own copy. [Windows needs a while for it](WINDOWS.md#at-rest-for-a-backup). By default backups are not encrypted and are
  stored next to the VMs: see above.
- A backup is restored as a new VM, which keeps the network address it had unless you ask for
  another, or [over the one it was made from](PROTECTION.md#over-the-same-machine), which has to be
  off and without detached disks. A container is only restored as a new one.
- The alerts say when a container ends or a machine stops, not when an application inside goes on running and no longer answers: ask for its address
  from another place, and count a silence as a fault.
- A machine restored with a new network card and the fixed address of the original does not say to its networks that the address has another
  card now. Whoever talked to the original may need up to half a minute to find it, unless its own system says it at its start.
- When a node dies and high availability starts its machines on another one, the groups of the firewall that they had are not in the record of the
  cluster. *Networks* offers to put each one back, and until then the rules of those groups do not count for it.
- The image installs the system on one drive. **It does not make a mirror of two**, so if that drive fails the node
  does not start, and what was only on it is lost. [What to do meanwhile](ISO.md#without-a-mirror).
- Storage locations are folders, or on Linux also LVM thin pools and ZFS datasets, which need
  [a separate process with root](STORAGE.md#lvm-and-zfs-volumes). A VM whose drive fills up
  is paused until you fix it and resume it. One whose drive fails has to be started again. Moving a disk of a running VM is refused if it has
  snapshots. Tested on Windows and Linux, and with real servers of NFS, SMB, iSCSI and NVMe over TCP that were cut
  off, all on one computer: not with two computers sharing a drive.
  See [storage locations](STORAGE.md).
- On Windows nothing stops another program or computer from opening a disk that is in use.
- The second copy is made after each backup. In a folder nothing is ever deleted automatically,
  because it may be shared with other servers: old copies are deleted by hand. A copy is only read
  back when you ask for it.
- Automatic backups are only deleted by themselves when they are known to be of a machine of this
  server. Those of deleted machines stay until somebody deletes them, and those made before machines
  had an identity, until an administrator says on the page whose they are. Every server that shares
  a repository has to be updated: an older one still chooses by the number of the machine.
- A test restore starts the last backup in a temporary VM without network and with at most 2 cores
  and 4 GiB. "Started" means that an operating system took control and went on using its disks, not
  that its services work. It is off by default and always uses the first repository.
- While a VM is being backed up, a write may wait for up to 10 seconds for the old contents to
  be set aside, or 4 with a QEMU before 9.1, as that of Ubuntu 24.04, which cannot count more; beyond that, the backup fails, saying so, and the VM goes on without losing anything. That needs free space in the
  data folder, at most what the guest overwrites meanwhile.
- A copy has neither the snapshots nor the published ports. One of a running VM [shares its disks](COPIES.md)
  with it until it is separated, and until then neither of them can be moved. A linked VM needs its
  template, which cannot change meanwhile; its backups are complete and restore without it.
- Backing up a running linked VM reads the whole disk, even the empty parts.
- The initial configuration needs cloud-init in the guest. Its password is stored only as a hash,
  which is also in the backups, and cloud-init lets whoever is root in the guest read it.
- The guest agent that the initial configuration asks for is installed from the distribution. If the first start has no
  way to the Internet or is cut, it is tried again in the next ones, without making them wait, up to ten.
- An image that has lists of its own for cloud-init (`packages`, `write_files`) loses those of the same name that Oxhive
  also gives. The others, such as `runcmd`, count.
- FreeBSD reads the initial configuration with a program of its own, nuageinit, which knows only a part of it. Its
  host name, user, keys, password and an automatic address are set up. It takes no way out from a fixed address, does
  not try again what failed in the first start, and only then looks at the cards. `sudo` and the start of the agent come
  with the option of the agent: without it its user cannot administer it.
- The initial configuration sets up every network card, known by its address. The first one can have
  its address written. The others, and the first one in automatic, ask for it where somebody answers: NAT, a
  network whose addresses the node gives, a physical one, or one with a machine that may serve DHCP.
  Where nobody answers they have the fixed address of the card, if there is one, and otherwise nothing, so
  that the start does not wait for them. Only one card is the way out, the first one that has it, and
  each one looks for the names of its own network.
- Its documents are checked with the cloud-init of Ubuntu 24.04 and 22.04, Debian 12 and Rocky 9 in each round of
  tests, without starting those systems (`crates/oxhive-vm/tests/tools/cloud-init.sh`). `packaging/trial/cards.py`
  starts a real Ubuntu 24.04, and is run apart.
- cloud-init does its work once, except for the network: it looks at the cards again on **each start**. So a
  card that is added is set up on the next start, not at the moment, and what is changed by hand in the
  file that cloud-init writes (`/etc/netplan/50-cloud-init.yaml` in Ubuntu) is lost then. Another file beside it stays.
- Machines configured before Oxhive did this stay as they are: only the first card is set up, and cloud-init
  touches neither what was changed by hand nor the names of the cards. Saving their initial configuration again
  sets up all of them, but the system configures itself as if it were new, and the other cards change their names
  (`eth1` instead of `ens4`), so a file written by hand has to know them by their address (MAC).
- Systems that use NetworkManager or `ifcfg` files, such as Rocky, do not know all of this: cloud-init tells
  some of them only the preference between two ways out, and others nothing. Look at `ip route` there if a machine has two cards with a way out.
- An imported system keeps the drivers it had: if it does not start, try the other firmware.
- A running machine with nearly nothing in its memory, as one that has just been started, can be stopped for longer than what was accepted
  when it is moved. QEMU sends empty memory at any limit, and stops the machine by itself when nothing is left, which can be before Oxhive knows what
  its disks take. It is stopped for what those take to have everything written, and for what a busy node takes to notice: from 1 to 4 s
  were seen with 300 ms or 1 s allowed, and more often with slow drives. With disks that several nodes keep, the move is undone at once instead, unless that was accepted. Nothing of it is lost, and the move says for how long it was. If that matters,
  move it when its drives have little to do, or turned off.
- A running machine that writes to its disks without rest may not get to move if they have to be copied: the copy of a disk ends at a moment
  with nothing left to copy, and there may be none. It was seen with small writes to several disks in slow nodes, and with a network that
  takes some milliseconds. After 3 minutes the move is given up and says so, and the machine goes on, whole, where it was. **Move now…** does not
  help here. Move it when it writes less, or stopped, or have its disks [where both nodes see them](MIGRATION.md).
- A machine with snapshots cannot be migrated, nor one that runs on WHPX (stopped, it can). With KVM
  the other node needs the same version of QEMU or a later one, [except from 10.0.13 to 11.1 today](PROCESSORS.md), and to be able to give [its processor](PROCESSORS.md). Backups stay on the node that made them.
  The rules of its own that it has for backups and snapshots go with it, but how often there is a backup is
  said by the general rule of each node, and going to or from an older Oxhive they stay behind. The move
  says it. Where the backups are kept, and their second copy, are set on each node.
- On a node that is itself a virtual machine, a reset in the first moments of a VM can leave its
  firmware stuck, or stopped by an internal error of KVM, and another reset did not help. It was seen
  in half of the tries (7 of 14) on one kind of processor, Intel Xeon 6975P-C, and in none of 42 on others.
- From the interface of another node it is not possible to handle users, API tokens or paired nodes, nor to
  create an encrypted repository of backups. Users limited to some VMs do not see other nodes.
- Virtual networks carry IPv6 only where they are told to, and VXLAN tunnels between nodes are not encrypted.
  [Networks between paired nodes](NETWORKS.md) are, and have one definition for all of them; the
  rest are of each node, with their groups and rules.
- Somebody who manages some VMs through the access of their user, and not through a role, can connect
  them to any network.
- The screen of a machine shows one monitor. A film in a window is fluid; full screen video is not
  what it is made for. See [docs/SCREEN.md](SCREEN.md).
- Windows costs the node much less in a machine prepared for it, which is chosen in the settings of those
  that already existed. See [docs/WINDOWS.md](WINDOWS.md).
- A Windows Server 2025 that nobody uses still takes about a third of a core of the node. It was measured on a node
  that was itself a virtual machine: see [At rest](WINDOWS.md#at-rest).
- A server of iSCSI, NVMe or SMB that confirms writes from its memory and loses its power loses the last ones, and the machines get no error.
  ZFS in the node over such a server notices it and does not cure it: confirmed writes were missing in 3 of 20 cuts, and in none of 20 with a server
  that confirms only what it has kept. The page warns about it (see [docs/STORAGE.md](STORAGE.md#does-the-server-keep-what-it-confirms)), and there are
  [two ways out](STORAGE.md#write-safely). Oxhive does not stop the machines after such a cut as if the power had
  gone, which would let their systems repair what they had half done: it would also stop them after each long cut of the network, which looks the same from here. Nor does it keep
  the writes to send them again until the server has flushed them, as the client of NFS does.
