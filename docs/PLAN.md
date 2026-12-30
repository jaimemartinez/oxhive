# Work plan

## Principles

1. **Isolation.** Each module is a process. If one dies, the supervisor restarts it and the
   others carry on. VMs are QEMU processes independent of all of them.
2. **Intent instead of settings.** Each VM declares what it needs; Oxhive decides where it
   goes and explains why.
3. **When in doubt, do not lose data.** Better to refuse an operation than to guess.

The concrete rules come from [LESSONS.md](LESSONS.md).

## Modules

| Crate | Role | Depends on |
|---|---|---|
| `oxhive-vm` | VMs, disks, snapshots, API and web interface of a node | QEMU |
| `oxhive-supervisor` | Starts the modules, watches them and restarts them | — |
| `oxhive-cluster` | Membership, consensus and HA leases | — |
| `oxhive-placement` | Decides and explains which node each VM goes to | — |
| `oxhive-ha` | Decides where protected machines run, never in two places, and empties a node for maintenance. Linux only ([design](HA.md)) | `oxhive-cluster` |
| `oxhive-net` | Virtual switches, cross-node networks, VLANs and intent-based firewall (Linux) | — |
| `oxhive-volumes` | Creates, opens and deletes LVM and ZFS volumes for `oxhive-vm`, which has no privileges (Linux) | — |
| `oxhive-shares` | Connects network drives (NFS, SMB, iSCSI, NVMe over TCP) for `oxhive-vm`, which has no privileges, and keeps them connected (Linux) | — |
| `oxhive-folders` | Starts a confined `virtiofsd` for each folder of the node that a machine sees (Linux) | — |
| `oxhive-node` | Reads what only root can for `oxhive-vm`: the health of the drives, the messages of the services and whether the kernel ended a machine for lack of memory (Linux). It changes nothing | — |
| `oxhive-mirror` | Keeps the mirror of the drives of the system on a node that the image installed: chooses the good half, keeps what each drive starts with, and changes a drive (Linux) ([design](ISO.md#the-mirror-of-the-system)) | — |
| `oxhive-devices` | Gives USB devices and cards of the node to machines for `oxhive-vm`: takes them from the node, hands them over open and gives them back (Linux) ([design](DEVICES.md)) | — |
| `oxhive-trace` | Follows one packet and captures what goes by the card of a machine, when somebody asks ([design](TRAFFIC.md)) (Linux) | — |
| `oxhive-keeper` | Tells how the system of the node is set up for `oxhive-vm`, and repairs it with changes that a person saw and that can be undone (Linux) | — |
| `oxhive-update` | Changes the version of the node module by module, and goes back by itself (Linux). It runs as root and only installs what a trusted key signed | — |
| `oxhive-box` | Runs Linux containers for `oxhive-vm`, with images from registries, volumes, terminals and limits (Linux) | — |
| `oxhive-backup` | Deduplicated, verified and optionally encrypted backup repository, with copies to another one; library and command | — |
| `oxhive-far` | Keeps the encrypted backups of other servers, with keys that cannot delete ([README](../crates/oxhive-far/README.md)) | `oxhive-backup` |
| `oxhive-files` | Reads the files inside a disk without mounting it: ext2 to ext4, XFS, NTFS and FAT, in a process with nothing but a pipe | — |
| `oxhive-watch` | Metrics for Prometheus, and alerts by webhook and e-mail | — |
| `oxhive-store` | Keeps the disks of machines on several nodes at once (Linux, **experimental**, [design](REPLICATED.md)) | — |
| `oxhive-advice` | When things run out, what is wasted, what if and what each machine costs. It only reads ([design](ADVICE.md)) | `oxhive-placement` |
| `oxhive-balance` | Rules between machines, and which move between nodes is worth it. It moves nothing by itself ([design](BALANCE.md)) | `oxhive-ha`, `oxhive-placement` |

### Module contract

- It is an executable configured through arguments and environment variables.
- It answers `200` to `GET /healthz`, on loopback and without a session.
- With `--supervised`, it shuts down cleanly when its standard input closes
  (this works the same on Windows and Linux).
- It starts and serves whatever it can even if the other modules are absent.

## Phases

- [x] **1. Single node**: VMs, disks, snapshots, console, tasks and web interface.
- [ ] **2. Modular foundations**: supervisor, cluster, placement, network and block engine.
- [ ] **3. Integration**: several nodes in the web interface, placement, maintenance and shared networks.
- [ ] **4. Continuity**: verified backups, high availability and live migration.
- [ ] **5. Administration**: roles, templates, containers, metrics and alerts.
- [ ] **6. VM disks on `oxhive-store`**. Machines can use them, on Linux; prolonged tests on several real computers are missing.

## Feature catalogue

The goal is to cover what is expected of a virtualization platform, with our own design.
**Done** means implemented and tested; anything untested is always marked as such.

| Area | Feature | Oxhive approach | Phase | Status |
|---|---|---|---|---|
| Compute | Lifecycle, console, UEFI and BIOS | QEMU processes that outlive the server | 1 | Done |
| Compute | KVM acceleration | Preferred on Linux; emulation if missing | 1 | Done |
| Compute | TPM 2.0 and Secure Boot | On by default where the guest needs them; a copy gets a TPM of its own, a restored or moved machine keeps the one it had | 4 | Done on Linux nodes, also with Windows 11 and Server 2025 ([how](WINDOWS.md)); not yet under high availability |
| Compute | Automatic start | Order and delay between VMs, once per boot of the node; failures are retried without holding up the rest | 4 | Done |
| Compute | Scheduled actions | Start, shut down or restart some machines, a tag or a project at an hour, with the next dates in words; it works with the permission of its owner and never cuts the power unless told ([how](SCHEDULE.md)) | 5 | Done for machines, also when they move to another node; not yet those protected by high availability |
| Compute | Reactions | When something happens to a machine or in the node, start, shut down or restart another one, take a snapshot or send a message to a destination of the alerts; a rule that acts too often pauses itself ([how](REACTIONS.md)) | 5 | First part: without code of one's own, protected machines nor events of other nodes |
| Compute | Shutdown with the node | In the opposite order, with a limit for each VM and for all, also if the server is stopped, killed or hung ([how](../packaging/README.md#shutting-down-the-node)) | 4 | Done with the package of Ubuntu 24.04. Without the package, and on Windows, VMs are still cut off |
| Compute | Templates and cloning | Linked or full clone, with a new identity; what a disk depends on is read from the disk itself | 5 | Done |
| Compute | Initial guest configuration | User, SSH keys and network, through cloud-init (NoCloud) | 5 | Done |
| Compute | Guest agent | Shutdown, restart, addresses, clock after a pause, released space, and backups and snapshots with the file systems at rest. Nothing depends on it: what it says is limited, checked and shown as text | 4 | Done, with Linux and with Windows 11 and Server 2025 ([how](WINDOWS.md)) |
| Compute | Changes while it runs | Disc, network cards, disks, more processors and memory, saying first what waits for the next start and why ([how](RUNNING.md)) | 5 | Done; processors and memory only on Linux nodes |
| Compute | Recommended settings for each system | Chosen by the disc or by hand, from one table with its sources, and a way back to them | 5 | In progress |
| Compute | Fast ARM on Intel and AMD | A machine with a native kernel and a whole Linux for ARM inside, so that only its programs are translated; containers for ARM; and a faster translation of whole machines | 5 | [Working](ARM.md): compiling and drives go nearly as on the node. What only computes, and whole machines, are still many times slower |
| Compute | Android | Built for Intel and AMD, so that it is not translated, with its screen and its buttons in the page | 5 | In progress |
| Compute | Systems of 32 bits | Intel and AMD ones without translating, known by their disc and with the firmware that they need; ARM ones translated; and containers of both | 5 | In progress |
| Compute | USB devices and cards of the node | Chosen by name and by what they do; they come back alone after being unplugged, and a machine never starts in silence without one ([design](DEVICES.md)). Untested on real devices | 5 | In progress |
| Compute | What each machine gets of its node | Critical, normal or background, with numbers for whoever wants them; limits, guarantees that are refused when they cannot be kept, and memory that goes back to the node ([how](RESOURCES.md)) | 5 | Done on Linux with systemd 254 or later; on Windows only the limits of the disks. Its importance does not count for the disks yet |
| Compute | Confinement of each QEMU | Landlock and seccomp, with the level of each machine in sight ([how](CONFINEMENT.md)) | 4 | Done on Linux; tested on Ubuntu 24.04 with KVM |
| Compute | Linux containers | Separate module (`oxhive-box`), always unprivileged, systems and OCI images. See [CONTAINERS.md](CONTAINERS.md) | 5 | Working, not yet tried in production |
| Compute | Folders of the node inside a machine | [Only those that the node allows](FOLDERS.md), to be read unless said otherwise, each with a process that sees nothing else. What is lost with them is said where they are chosen. Not on ARM, not tried with Windows | 5 | In progress |
| Storage | Disks and snapshots | qcow2; running or stopped, all disks at the same instant | 1 | Done |
| Storage | Snapshots on a schedule | The rule of the backups, with a preview; before the drive fills up no more are made and it says what could go ([SNAPSHOTS.md](SNAPSHOTS.md)) | 4 | Done for machines |
| Storage | Snapshots with memory, and suspending to disk | The memory and all disks of the same instant; it goes on where it was, also after a restart of the node ([SNAPSHOTS.md](SNAPSHOTS.md)) | 4 | Done with QEMU 8.2 on KVM, also with a real Linux and its database at work |
| Storage | Several locations: folders and mounted network drives | [An identity checked before each use](STORAGE.md), and never waited for; tested on Windows, and on Linux with ext4, XFS, tmpfs and NFS 4.2, also cut off. Two real computers are untested | 5 | Done |
| Storage | Network drives connected from the page | [NFS 4, SMB 3, iSCSI and NVMe over TCP](STORAGE.md#network-drives-from-the-page), connected again after a restart, never erased without showing what is there. All four tried with real servers and cuts on Linux, on one computer; not with separate servers | 3 | In progress |
| Storage | Move a disk, running or stopped | The original is deleted only once the new one is in use; interrupted at each step in the tests, on Windows and on Linux with KVM | 5 | Done |
| Storage | Pause instead of failing when a drive fills up | It says why and goes on where it was; [tested](STORAGE.md#what-has-been-tested-with-full-drives) with several machines on a drive that was really full, and with the data folder on it | 5 | Done |
| Storage | LVM and ZFS volumes | Thin pools and datasets, through a [small helper with root](STORAGE.md#lvm-and-zfs-volumes) that only touches what it created. Tested on Linux with real pools over files: full, suspended, and interrupted | 5 | Done |
| Storage | Storage replicated across nodes | Each disk declares copies and failures to survive, and says in plain words when it cannot keep them. A small third node that only votes is enough for two ([design](REPLICATED.md)) | 2 and 6 | Experimental: Linux only, tested on one computer |
| Network | NAT and published ports | Loopback only by default | 1 | Done |
| Network | Several network cards per VM | Up to 8, each one on its own network and with an address that does not change | 3 | Done |
| Network | Models of network card | VirtIO, Intel, Realtek and VMware, for systems without VirtIO and for machines that come from another hypervisor | 5 | In progress |
| Network | Per-node and shared switches, VLANs | Intent-based networks. Machines use them from the web interface, on each node. Tried with two real machines. [Between paired nodes](NETWORKS.md), encrypted, with one definition; tried with namespaces, not yet with several real computers | 2 and 3 | In progress |
| Network | Group-based firewall | Explains why something is allowed or blocked. Against false MACs, IPs and DHCP servers by default. On networks between nodes, groups span them | 2 and 3 | In progress |
| Network | Why something does not arrive | [Step by step](TRAFFIC.md), up to the one that stops it, with its rule; one real packet followed; and captures with limits of time and size. IPv4 only, and tried with namespaces, not yet with real machines | 3 | In progress |
| Network | Map of the network | Cable, card, network and machines in one drawing: a summary first, then one path. It answers what is cut if a piece fails and whether two machines see each other ([how](NETWORK-MAP.md)). It is also where networks are drawn: pieces are dragged and connected, and nothing changes until the draft is reviewed and applied | 3 | Done |
| Cluster | Membership and consensus | Losing quorum does not reboot machines | 2 | In progress |
| Cluster | Placement and load balancing | Decides and explains; no flapping ([how](BALANCE.md)) | 2 and 3 | In progress: rules between machines, and advice that a person accepts. It does not move by itself yet |
| Cluster | Maintenance mode | A plan first, refused if unsafe; one machine at a time, and it can be cancelled ([how](HA.md#maintenance)) | 3 | Works through live migration between paired nodes, or shutting down and starting there. Tried with three real nodes on one computer; not between separate servers |
| Cluster | Live migration | Between paired nodes, without shared storage; prior check and rollback ([how](MIGRATION.md)). High availability leaves the disks where they are if both nodes see them | 4 | Done; tested with emulation on Windows and with KVM between two Linux servers. Without copying the disks, only between nodes on one computer |
| Installation | The system on two mirrored drives | Either of the two starts the node alone. The page says when one fails, and guides the change of the drive until both are whole again ([how](ISO.md#the-mirror-of-the-system)). A node with one drive can get the second one later | 5 | Done; tried in test machines with BIOS, UEFI and Secure Boot, not yet on a real server |
| Cluster | Processor level shared by several nodes | Running machines move between servers of different years, and to a later QEMU, so a cluster is updated node by node without switching anything off. Found by itself; the page says what is lost and which node holds the others back. Until it is done, a running machine only moves to a node with the same processor and the same QEMU | 4 | In progress |
| Cluster | High availability | Leases with epochs and a deadline on each host, no double start ([how](HA.md)) | 4 | In progress: on Linux, for machines whose disks are all in a location that several nodes see, and without a TPM. Tried with real machines and three nodes on one computer: killing, freezing, upgrading and shutting down one, and cutting all of them at once; not with separate servers or a network drive |
| Cluster | High availability with two nodes | The drive that both share has the deciding vote; or a very small program that only votes, on any other computer ([how](MEMBERS.md#a-third-vote-for-two-nodes)) | 4 | Works with NFS 4 and with the witness. Tried with four virtual machines with Debian 13. Not with SMB, nor with a drive that is not NFS: there it is the witness |
| Cluster | Access that no one can forge | Who has access to a protected machine is in the cluster and not beside its disks, and a changed configuration is noticed ([how](ACCESS.md#what-the-cluster-knows-of-a-protected-machine)). Before the first image | 5 | In progress: the accepted tags and the groups of its cards |
| Protection | Backups | Always complete, deduplicated, verified by reading them back; manual or scheduled | 4 | Done |
| Protection | Backup encryption and second copies | With the key outside the repository; a second repository with its own key, after each backup. Not tested yet with a real network drive | 4 | Done |
| Protection | Copies that nobody can delete for a time | Neither with the complete key nor from this node, in S3 with Object Lock or in another Oxhive. After an attack the page offers only dates to which it can really be gone back, and says how many backups each one gives ([how](PROTECTION.md)) | 4 | Done; tried with three programs of S3 storage and between two nodes, not with a provider on the internet |
| Protection | Automatic test restore | Boots the backup without network and says whether a system starts, not whether it works. If the guest has an agent, it also tells what the agent says of its services. Tested with a small Linux, without KVM; not yet with Windows | 4 | In progress |
| Protection | Rules and dates for the backups | By day, week, month and year, for all or for one machine, with a preview; protected until a date that nobody can bring forward, except whoever can write in the folder ([how](PROTECTION.md)) | 4 | Done |
| Protection | Files inside a backup, restoring over the machine, starting from a backup | Nothing is mounted. What the machine had is kept until somebody decides, and it waits if the repository goes away ([how](PROTECTION.md)) | 4 | Done; not yet tried with a real guest |
| Protection | Clean room | Says since when the backups look encrypted, and what was not looked at. The chosen one starts without network until a person connects it ([how](PROTECTION.md#clean-room)) | 4 | Done; not yet tried with real ransomware |
| Protection | Backups in S3 or on another server | Encrypted before leaving, with keys that cannot delete ([how](PROTECTION.md#copies-far-away)) | 6 | Working. Tried with cuts, another Oxhive server, MinIO, SeaweedFS and Garage; not yet with a provider on the internet |
| Protection | Replication to another site and recovery plans | The maximum loss is declared and measured. Rehearsed without touching production, and never two on the network without a person saying that the other is off ([how](PROTECTION.md#machines-copied-to-another-site)) | 6 | Working. Tried with cuts at each step between two servers of one machine; not yet between two real sites |
| Administration | Users, roles and API tokens | Least privilege, checked in a single place; a route without a declared permission is refused | 5 | Done |
| Administration | Built-in HTTPS | Remote access without a separate proxy; own certificate, reloaded when it changes, or a self-signed one that renews itself | 5 | Done |
| Administration | Certificates from an authority (ACME) | Asked for and renewed without a restart; whatever fails, the one there was stays; no authority is asked without its address and its terms accepted; a page says when it renews and why it failed ([how](CERTIFICATES.md)) | 3 | In progress: tested with an authority made for the tests and with Pebble, not yet with a public one |
| Administration | Audit log and signed notifications | [WordJS](WORDJS.md) design. Nothing is destroyed without a record; each record is chained to the one before ([what it proves](AUDIT.md)) | 5 | Done; tried with drives that are full, give errors or are cut |
| Administration | Second factor | A single authentication path; codes work once and there are recovery codes | 5 | Done |
| Administration | Passkeys | Alone or after the password, tied to the name of the server, and never a way around the second factor ([how](PASSKEYS.md)) | 3 | In progress: tried with a device made for the tests, not yet with a real one |
| Administration | Roles of one's own, groups and tags | Everything given adds up and one function decides; who gains and loses what is seen before saving, and why somebody can do something can be asked ([how](ACCESS.md)) | 3 | In progress |
| Administration | Quotas and self-service | A tag with limits is a project: what its machines are given is counted once, also with many requests at once, and people create their own inside it ([how](ACCESS.md#projects)), or ask for one of a catalogue, with a last day after which it is off and not deleted ([how](SELF-SERVICE.md)) | 3 | In progress |
| Administration | Single sign-on (OIDC) | Through the same path; the groups of the company give the access, nothing is joined by e-mail, and an administrator with a password always remains | 5 | In progress: tried with Keycloak, not with another provider |
| Administration | LDAP and Active Directory | Only over TLS with the certificate checked; the same path and rules as single sign-on; no password of the directory is kept, and who leaves it loses the sessions in minutes ([how](DIRECTORY.md)) | 3 | In progress: tried with OpenLDAP and with Samba as a domain controller, not with Windows Server |
| Administration | Metrics, history and alerts | Prometheus; few alerts, told once when they start and once when they end; no data is never "all well" | 5 | Done, with mail and with Slack, Teams, Discord, Telegram, ntfy and Gotify; the chats were tried with receivers made for it, not with the real services. A year of history in 1.5 MiB for each machine ([how](METRICS.md)) |
| Administration | Power cuts (UPS) | Reads a server of NUT, shuts the machines down and switches the node off in time. Not knowing how the battery is never switches anything off, unless it was already in use | 5 | Done; tried with the real NUT and a battery made of a file, not with a real UPS |
| Administration | Restart and switch off the node from the page | Says before which machines go with it, what is half done and whether the cluster loses its majority | 5 | Done; not tried on a real server |
| Administration | Linux package | `.deb` with a user of its own, no privileges, and machines that outlive the service | 5 | Done; tried on Ubuntu 24.04 |
| Administration | Several nodes from one web interface | Granted by the managed node, up to a role; checked there against its own permissions ([how](NODES.md)) | 3 | Done; tested with several nodes on one computer, not between real servers |
| Administration | Import VMs from other platforms | From qcow2, VMDK, VDI, VHD, VHDX, raw or OVA; never opens other files that the image names, and [refuses one that is cut short](IMAGES.md#an-image-that-is-cut-short) | 5 | Done |
| Administration | Bring machines from Proxmox VE, ESXi and vCenter | [Only reading there](BRING.md), with an account that only reads; what can come and what will change is said before. Tried with a real Proxmox VE 9 and small Linux machines, and with a real ESXi 7 and three small ones; vCenter only against servers made for the tests | 5 | In progress |
| Administration | Export machines to other platforms | [As OVA, qcow2 or raw](EXPORT.md), straight to the browser and also while they run; what stays behind is said before. Opened by the tools of VMware and VirtualBox, but no machine was started there. A Linux with its database at work, exported and imported here again, starts with all that it had saved | 5 | In progress |
| Administration | Updates without stopping VMs | [Module by module, going back by itself, and node by node](UPDATES.md). Missing: a key to publish packages with, and Windows | 5 | In progress |
| Administration | Health of the drives of the node | [NVMe by itself, the others with smartctl](DRIVES.md); what was not read is never called good. Not on Windows. Untested on real drives | 5 | In progress |
| Administration | How the node should be | [What differs, since when and why, with a repair that is shown first and can be undone](SETUP.md). SSH, the firewall and the servers of names undo themselves unless confirmed. Missing: alerts, and rules by address | 5 | In progress |
| Administration | Logs of everything in one place | [Search, by machine, and a report without private data](LOGS.md) | 5 | In progress |
| Administration | An ISO image or a disk from its address | The node [downloads it, checks its published sum and goes on after a cut](IMAGES.md); tested only with servers made for the tests | 5 | Done |
| Administration | An image that installs a node | [A first version, never on a real server](ISO.md) | 5 | Pending |
| Administration | Module supervision | Isolated restarts | 2 | Done |
| Administration | CLI and documented API | The web interface uses only the public API, whose [reference](API.md) is written from the code | 3 | API done; no command for it yet |

## The engine that runs the machines

Oxhive runs its machines with QEMU. It is getting an engine of its own, written in Rust, and **the first image waits for the whole of it**.
QEMU stays meanwhile as what Oxhive is tried with, and as the measure to compare with.

What it has to do before it is finished, all of it:

- **Everything that QEMU does**: each architecture, device and disk format. What Oxhive uses goes first, and nothing is left out.
- **Pass all the tests of QEMU**, run as they are. A test that calls the inside of QEMU's own code cannot run against another program: it gets
  one of ours that proves the same, noted beside it. What passes is always counted over all of them.
- **Use less** memory and processor than QEMU, and **be faster**, measured by turns in the same computer. Not by leaving out a check or by
  risking data when the power goes.
- **Carry the licence of Oxhive.** What QEMU offers under a permissive licence is brought to Rust with its notices. The rest is written from
  specifications, by somebody who has not opened that code.

It is made by parts: the tools for disks; what can work beside QEMU, from process to process; machines of Linux; Windows, Secure Boot, TPM and
moves between nodes; the devices of VMware and ARM; old devices and the other architectures.

What it will have besides, still to be proved. The first three go first, because every device has to be written with them in mind:

- A device that fails starts again by itself while the machine runs, with nothing lost.
- A machine can go back to any moment of the last minutes, with its memory and its disks at the same instant.
- It says why a machine is slow: what it waits for, with nothing installed inside it.
- Each device sees only what it needs of the machine, and only the devices that a machine has are loaded.
- The engine is replaced by a newer one under a running machine, and a move always ends.
- Replicated disks are joined to it with no steps between, and it chooses its threads by the work that there is.
- A copy of a running machine in an instant; an idle machine that leaves its memory and wakes when it is called; memory that nobody touches,
  compressed. Equal memory is never shared between machines of different owners.
- What happened in the last seconds before a fault, without keeping data of the machine unless its owner knows.
- What reads data of a machine is proved by a program, beside being tried with random data.

## Left for the second image

Decided on 2026-12-28. None of these is written, and the first image does not wait for them:

- One graphics card for several machines (vGPU), and dividing a card in several (SR-IOV).
- A second copy of a machine that runs in step with the first (fault tolerance).
- Kubernetes clusters.
- Memory of a machine that the node cannot read (SEV-SNP, TDX).
- Dynamic routing (BGP, OSPF).
- A command line for the machines. Until then, the [API](API.md).
- Moving containers between nodes.
- Switching off the nodes that are not needed. Until then, the page [only says which ones](BALANCE.md#nodes-that-were-not-needed).

What is written and not finished, such as the storage replicated between nodes, does belong to the first one.

Added to it on the same day, the first three before the others:

| What | How we want it |
|---|---|
| Undo, for everything | What changed in a machine, a network or a rule, when and who did it, with what it was before; going back shows first what it will change. It asks for the same permission as the change itself, and says what cannot be undone, such as what was deleted |
| An update tried before it is made | A copy of the machine, without network, is updated and started, and it says what stopped working. The real one is not touched until a person says so, and a snapshot is kept |
| Balancing by itself | Only in the hours that were chosen and within the rules between machines, a few moves at a time, each one explained as [today's advice](BALANCE.md) is. It is off until somebody turns it on |
| "What broke?" | Changes, alerts and use in one line of time, with what changed just before the fault. It says what happened near, not that it is the cause |
| What depends on what | From the traffic that was seen: before a machine is shut down, which others use it, and since when nobody was seen using it |
| Rules of the firewall by name | A name instead of an address, with the addresses it has now in sight, and what happens when it changes or does not answer |
| Finding a drive in its box | A button turns on its light, beside its serial number, and it turns off by itself. It has to be tried on a real server |

## What others have and Oxhive does not

Reviewed on 2026-12-24 against what Proxmox VE and VMware vSphere (with vSAN, NSX and Site Recovery
Manager) are known for, and against our own routes and code. The rows above that are pending are not
repeated. Each wave starts when the one before leaves room for its tests.

| Wave | Missing | How we want it |
|---|---|---|
| 1 | An ISO image that installs Oxhive on an empty server | A few questions (drive, network, password), and the page is open at the end. It shows what it will erase before erasing, can also be answered from a file, and what it installs is updated like any other node |
| 1 | Linux containers | A machine like the others for whoever uses it: same page, networks, backups and permissions. Unprivileged always; also from OCI images |
| 1 | Command line, and machines described in a file | One program for everything, with only the public API. The file says what must exist; it shows the difference first, and never deletes by surprise |
| 2 | Change a running machine: processors, memory, disks, cards, ISO image. Remove a disk and attach it again | It says what applies now and what waits for a restart, with nothing lost in between |
| 2 | Limits, guarantees and shares of processor, memory, disk and network; memory returned by the guest | By purpose (critical, normal, background) with numbers for whoever wants them. A guarantee that cannot be kept is refused |
| 2 | [Processor level shared by several nodes](PROCESSORS.md) (written) | Found by itself, so that a machine can always move back. While it runs, only to the same QEMU or a later one, except from 10.0.13 to 11.1, which QEMU does not take today |
| 2 | Snapshots with memory, and suspending to disk | One action, with the disks at the same instant |
| 2 | Snapshots on a schedule | With the same policy as backups, and never forgotten until the drive is full |
| 3 | Automatic balancing, machines together or apart, nodes switched off when they are not needed | It explains each move, does not go back and forth, and never lowers the protection of a machine |
| 3 | Bond of the card through which the node is managed, [remote access by VPN](NETWORKS-ACCESS.md) (written) and [load balancer](FRONT.md) (written inside a network; at a port of the node and HTTPS, designed) | A change that cuts the way to the node undoes itself |
| 3 | Network drives, iSCSI and NVMe over TCP connected from the page; encryption of disks; images and templates shared by all nodes; an ISO image from its address | An image is checked against its published sum. The key never lies beside the disk |
| 3 | LDAP and Active Directory, passkeys, roles of one's own, groups and tags, quotas and self-service, scheduled actions, certificates from ACME | Permissions can be asked "why can this person do this?" |
| 4 | Updates without stopping machines, with return; drives of the node and their health; logs in one place | Node by node, stopping by itself at the first problem |
| 4 | Advice: machines too large or too small, forgotten snapshots, when the space ends | Few, with the figures behind them and the action beside them |
| 1 | A live screen instead of pictures: fluid, any keyboard, shared clipboard, the size of the window, sound, several screens, text console, phone | It feels like sitting in front of it. No drivers of our own: Oxhive says which one the guest lacks and offers it |
| 4 | Shared folders with the node | Only the folder that was given, and read-only unless asked |
| 4 | Import straight from a running Proxmox or ESXi | The original is only read, and stays as it was |
| 5 | "Use the data of this node": of a replicated disk that stopped because only one node remembers what was confirmed | A person chooses which data stays, seeing from when each one is. Today the only choices are going on without it or a backup ([REPLICATED.md](REPLICATED.md)) |
| 5 | A second copy that runs in step (fault tolerance) | Only if it can be done without a cost that nobody would accept. Measured first; it may end in "no" |

### What others charge for

Oxhive has one edition, under the Apache 2.0 licence, with everything in it. No function waits behind a
key, a count of processors or an account.

Read on 2026-12-24 in the feature tables of
[VMware Cloud Foundation 9.1](https://www.vmware.com/docs/vmware-cloud-foundation-9-1-feature-comparison-and-upgrade-paths),
its [list of services sold apart](https://www.vmware.com/docs/vmware-cloud-foundation-9-1-general-faqs)
and the [prices of Proxmox VE](https://www.proxmox.com/en/products/proxmox-virtual-environment/pricing).
Proxmox does not lock functions: it charges for its tested packages, support, updates without internet
and its manager of several centres. What is already in a wave above is not repeated.

| Wave | What | How we want it |
|---|---|---|
| 1 | Clean room against ransomware | The backup starts isolated, is compared with the one before, and shows since when files look encrypted. Nothing goes back to the network until a person says so |
| 1 | A restored machine is offered the groups of the firewall where it was, as a restored container already is | In none until a person accepts it, and not before it is connected to its networks |
| 1 | Advice, forecasts, what each machine costs, "what if a node fails or I add ten machines?" | From the year of history that is already kept, with the figures behind each answer and how sure it is. **Done**: [ADVICE.md](ADVICE.md) |
| 2 | Copy of a machine while it runs, in seconds (from its disks: [COPIES.md](COPIES.md)); more memory than the node has, on a fast drive | The copy has its own identity. It says what the slower memory costs before the guest suffers it |
| 2 | Memory of a machine that not even the node can read (SEV-SNP, TDX) | Only where the processor can prove it, and the proof can be seen |
| 2 | One graphics card for several machines, SR-IOV | What the card and its maker allow, said before buying or changing anything |
| 3 | Rules for storage instead of places: copies, speed, encryption, two rooms or buildings with a witness, racks | Each disk says what it needs, and whether it is met now |
| 3 | Shared folders (NFS, SMB), object storage and iSCSI served from the replicated storage | With the same users, limits and backups |
| 3 | Dynamic routing (BGP, OSPF), VPN between sites, address management, service quality | A network says where it must be reachable; the protocol is a detail |
| 3 | See the traffic: who talks with whom, follow a packet, capture it, copy it to another card | "Why does this not arrive?" is answered with the step where it stops |
| 3 | [Rules for what may leave a machine](../crates/oxhive-net/README.md#what-may-leave) | Written. Without any, everything leaves, as before; explained in the same way as those of what arrives |
| 3 | [Rules proposed from the traffic seen](TRAFFIC.md#narrowing-a-wide-rule), and going back to those of another day | Written, for the rules of each node; those of the networks between nodes, not yet. Turned on for each network. A draft says first what it would have stopped in the days that were seen, and which ones were not. Nothing changes by itself |
| 3 | Signs of attack: many ports or machines tried, and connections nobody made before | After the proposals, with what they already count. Not a detector of known attacks such as Suricata, for now: it is another service to keep up to date, and most of what it would read is encrypted |
| 3 | Load balancer with certificates and web protection | A service has a name and machines behind; the rest is derived |
| 4 | Self-service: catalogue, projects isolated from each other, quotas, approval, machines with an end date, spending for each project | A person asks for "a web server for two weeks", not for processors. Nothing expires without notice and a way back |
| 4 | Kubernetes clusters | Machines like any other underneath, replaced one by one in updates, with their volumes and load balancer |
| 4 | Declared configuration of the nodes, drift, and checks against known guides (CIS) with a repair | It shows the difference before touching, and can be undone. [Done](SETUP.md) |
| 4 | New nodes by network boot; the kernel patched or restarted without waiting for the hardware | One node is a test for the others |
| 4 | Several centres in one view; updates without internet; a tested channel of packages | The same tested packages for everybody |
| 4 | Secrets and certificates that renew themselves, external key servers (KMIP), access with a second person's approval, recorded sessions | A key that nobody can recover is said on the day it is made |
| 4 | Reactions to events, scripts and integrations | Isolated, with a limit of time and only the permissions of whoever wrote them |
| 5 | Machines ready for running language models at home; questions about the platform in plain words | Optional, with models of the user's choice, and never with permission to act alone |

**No firewall by application.** It would have to know which program or site is behind a connection. Almost all of it is
encrypted: what is left in sight is the name of the site in the first packet, which whoever wants to hide does not send or
changes, and which is on its way out of the protocol. The rest is guessing with lists that somebody has to sell and
update. A rule that says "only this application" and does not hold is worse than none, because it is trusted. Opening
the encryption means a certificate of one's own in every machine, and one place where everything can be read.

What a network can hold to: who, where to and on which port, in both directions, and that is what the rules say. Names are
another matter: the DNS of a network of Oxhive could one day answer only some of them. It is not begun.

What cannot be given, whoever writes it: certificates such as FIPS 140 or Common Criteria, which a
laboratory grants and charges for; the licences that some makers ask for sharing their graphics cards;
a person who answers at night; and what needs hardware that we do not have for testing (Fibre Channel,
network cards with their own processor), which will not be said to work until somebody tries it.
Tape libraries are left out on purpose.
