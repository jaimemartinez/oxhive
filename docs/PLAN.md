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
| `oxhive-ha` | Decides where protected machines run, never in two places, and empties a node for maintenance. **Not connected to `oxhive-vm` yet** ([design](HA.md)) | `oxhive-cluster` |
| `oxhive-net` | Virtual switches, cross-node networks, VLANs and intent-based firewall (Linux) | — |
| `oxhive-volumes` | Creates, opens and deletes LVM and ZFS volumes for `oxhive-vm`, which has no privileges (Linux) | — |
| `oxhive-backup` | Deduplicated, verified and optionally encrypted backup repository, with copies to another one; library and command | — |
| `oxhive-watch` | Metrics for Prometheus, and alerts by webhook and e-mail | — |
| `oxhive-store` | Replicated blocks with checksums (**experimental**) | — |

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
- [ ] **6. VM disks on `oxhive-store`**, after prolonged fault testing.

## Feature catalogue

The goal is to cover what is expected of a virtualization platform, with our own design.
**Done** means implemented and tested; anything untested is always marked as such.

| Area | Feature | Oxhive approach | Phase | Status |
|---|---|---|---|---|
| Compute | Lifecycle, console, UEFI and BIOS | QEMU processes that outlive the server | 1 | Done |
| Compute | KVM acceleration | Preferred on Linux; emulation if missing | 1 | Done |
| Compute | TPM 2.0 and Secure Boot | On by default where the guest needs them; a copy gets a TPM of its own, a restored machine keeps the one it had | 4 | Partial: Linux only, tested with `swtpm` but not yet with Windows |
| Compute | Automatic start | Order and delay between VMs, once per boot of the node; failures are retried without holding up the rest | 4 | Done |
| Compute | Shutdown with the node | In the opposite order, with a limit for each VM and for all, also if the server is stopped, killed or hung ([how](../packaging/README.md#shutting-down-the-node)) | 4 | Done with the package of Ubuntu 24.04. Without the package, and on Windows, VMs are still cut off |
| Compute | Templates and cloning | Linked or full clone, with a new identity; what a disk depends on is read from the disk itself | 5 | Done |
| Compute | Initial guest configuration | User, SSH keys and network, through cloud-init (NoCloud) | 5 | Done |
| Compute | Guest agent | Shutdown, restart, addresses, clock after a pause, released space, and backups and snapshots with the file systems at rest. Nothing depends on it: what it says is limited, checked and shown as text | 4 | Done with Ubuntu 24.04 on KVM; not tested with Windows guests |
| Compute | Hot changes and GPU/USB passthrough | Only what the guest supports, with a warning first | 5 | Pending |
| Compute | Confinement of each QEMU | Landlock and seccomp, as in [WordJS](WORDJS.md) | 4 | Pending |
| Compute | Linux containers | Separate module, unprivileged by default | 5 | Pending |
| Storage | Disks and snapshots | qcow2; running or stopped, all disks at the same instant | 1 | Done |
| Storage | Snapshots with memory | To return to a running machine | 4 | Pending |
| Storage | Several locations: folders and mounted network drives | [An identity checked before each use](STORAGE.md), and never waited for; tested on Windows, and on Linux with ext4, XFS, tmpfs and NFS 4.2, also cut off. SMB and two real computers are untested | 5 | Done |
| Storage | Move a disk, running or stopped | The original is deleted only once the new one is in use; interrupted at each step in the tests, on Windows and on Linux with KVM | 5 | Done |
| Storage | Pause instead of failing when a drive fills up | It says why and goes on where it was; tested with a file system that was really full, on Linux | 5 | Done |
| Storage | LVM and ZFS volumes | Thin pools and datasets, through a [small helper with root](STORAGE.md#lvm-and-zfs-volumes) that only touches what it created. Tested on Linux with real pools over files: full, suspended, and interrupted | 5 | Done |
| Storage | Storage replicated across nodes | Each VM declares copies and failures to tolerate | 2 and 6 | In progress |
| Network | NAT and published ports | Loopback only by default | 1 | Done |
| Network | Several network cards per VM | Up to 8, each one on its own network and with an address that does not change | 3 | Done |
| Network | Per-node and shared switches, VLANs | Intent-based networks. Machines use them from the web interface, on each node. Tried with two real machines. [Between paired nodes](NETWORKS.md), encrypted, with one definition; tried with namespaces, not yet with several real computers | 2 and 3 | In progress |
| Network | Group-based firewall | Explains why something is allowed or blocked. Against false MACs, IPs and DHCP servers by default. On networks between nodes, groups span them | 2 and 3 | In progress |
| Cluster | Membership and consensus | Losing quorum does not reboot machines | 2 | In progress |
| Cluster | Placement and load balancing | Decides and explains; no flapping | 2 and 3 | In progress |
| Cluster | Maintenance mode | A plan first, refused if unsafe; one machine at a time, and it can be cancelled ([how](HA.md#maintenance)) | 3 | Decisions done and tested in a simulator and with three real processes; not connected to the VM manager |
| Cluster | Live migration | Between paired nodes, without shared storage; prior check and rollback ([how](MIGRATION.md)) | 4 | Tested between two real servers with KVM. The pause was 2.9 s with slow hard drives and a busy guest, which is too long: being shortened |
| Cluster | High availability | Leases with epochs and a deadline on each host, no double start ([how](HA.md)) | 4 | Decisions done and tested in a simulator and with three real processes; not connected to the VM manager, so it protects nothing yet |
| Protection | Backups | Always complete, deduplicated, verified by reading them back; manual or scheduled | 4 | Done |
| Protection | Backup encryption and second copies | With the key outside the repository; a second repository with its own key, after each backup. Not tested yet with a real network drive | 4 | Done |
| Protection | Automatic test restore | Boots the backup without network and says whether a system starts, not whether it works. If the guest has an agent, it also tells what the agent says of its services. Tested with a small Linux, without KVM; not yet with Windows | 4 | In progress |
| Protection | Replication to another site | Asynchronous, with a declared maximum lag | 6 | Pending |
| Administration | Users, roles and API tokens | Least privilege, checked in a single place; a route without a declared permission is refused | 5 | Done |
| Administration | Built-in HTTPS | Remote access without a separate proxy; own certificate, reloaded when it changes, or a self-signed one that renews itself | 5 | Done |
| Administration | Audit log and signed notifications | [WordJS](WORDJS.md) design. Nothing is destroyed without a record; each record is chained to the one before ([what it proves](AUDIT.md)) | 5 | Done; not yet tried with a disk that is really full |
| Administration | Second factor | A single authentication path; codes work once and there are recovery codes | 5 | Done |
| Administration | Single sign-on (OIDC) | Through the same path; the groups of the company give the access, nothing is joined by e-mail, and an administrator with a password always remains | 5 | In progress: tested with a fake provider, not yet with a real one |
| Administration | Metrics, history and alerts | Prometheus; few alerts, told once when they start and once when they end; no data is never "all well" | 5 | Done; tested with fake receivers, not with a real mail server or several nodes. A year of history in 1.5 MiB for each machine ([how](METRICS.md)) |
| Administration | Linux package | `.deb` with a user of its own, no privileges, and machines that outlive the service | 5 | Done; tried on Ubuntu 24.04 |
| Administration | Several nodes from one web interface | Granted by the managed node, up to a role; checked there against its own permissions ([how](NODES.md)) | 3 | Done; tested with several nodes on one computer, not between real servers |
| Administration | Import VMs from other platforms | From qcow2, VMDK, VDI, VHD, VHDX, raw or OVA; never opens other files that the image names | 5 | Done |
| Administration | Updates without stopping VMs | Module by module, with rollback | 5 | Pending |
| Administration | Module supervision | Isolated restarts | 2 | Done |
| Administration | CLI and documented API | The web interface uses only the public API, whose [reference](API.md) is written from the code | 3 | API done; no command for it yet |
