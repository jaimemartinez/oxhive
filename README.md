# Oxhive

A modular QEMU virtual machine manager written in Rust, with a web interface.
Independent project at an early stage: **do not use it in production yet**.

Oxhive is made for Linux, and only there is it checked before each version. It may start on Windows, but
nothing new is made for it. Machines with Windows inside are another matter: they matter as much as those with Linux.

## What works today

A single node: create, start, pause, shut down and delete VMs; add and grow disks;
snapshots and verified backups of running or stopped VMs; addresses and system of each VM, and a
clean shutdown, through the QEMU guest agent; copies and templates, with full or linked
disks; disks in several storage locations (other drives, or mounted network drives), moved between
them even while the VM runs; Secure Boot and TPM 2.0 for Windows 11 (Linux only, with `swtpm` and
`ovmf`; not yet tested with a real Windows); initial guest configuration through cloud-init; import of disk images and OVA files, and of machines [from Proxmox VE, ESXi and vCenter](docs/BRING.md) (tried only against servers made for the tests);
[export](docs/EXPORT.md) as OVA, qcow2 or raw (read by the tools of VMware and VirtualBox, not yet started there); a
console in the browser; ISO uploads, also of systems for ARM, which are translated and slow ([how slow](docs/ARM.md)); NAT networking with published ports (or a bridge on Linux),
with up to 8 network cards per VM; [folders of the node](docs/FOLDERS.md) inside a VM (Linux only); automatic start with the node, in order; an activity log and an
[audit log](docs/AUDIT.md); what each machine and the node used in the last hour, day, week, month and year
([how it is kept](docs/METRICS.md)); when each drive will fill, what is wasted, what if a node fails
and what each machine costs ([how often it is right](docs/ADVICE.md)); metrics for Prometheus; and alerts by webhook or e-mail ([how to set them up](crates/oxhive-watch/README.md)).
Everything goes through a [documented API](docs/API.md).

Machines can be moved to another node, running or stopped, without shared storage. Tested between two
servers with KVM; with slow hard drives and a busy machine it stopped for almost 3 seconds, which we want
to bring under one.

On Linux, also virtual switches, VLANs and tunnels between nodes, with a firewall written as "web
may reach db on tcp/5432" and protection against false addresses and DHCP servers. Tried on
Ubuntu 24.04 with two machines, whose traffic goes on even if both processes of Oxhive are killed.

On Linux, each QEMU and its helpers can only touch the files of their own machine, without root or
changes to the system. The page of each machine says how confined it is
([what that protects and what it does not](docs/CONFINEMENT.md)). Tried on Ubuntu 24.04.

[High availability](docs/HA.md) (Linux, three nodes or more) starts a protected machine on another node when its own is lost,
if all its disks are in a storage location that both see, and empties a node for maintenance. The web interface says first what is not protected and why.
It has only been tried with three nodes on one computer: do not rely on it yet. The web interface also shows the state of the cluster and the modules. Storage is experimental: do not trust it with data.

## Usage

You need [Rust](https://rustup.rs) and [QEMU](https://www.qemu.org/download/).

```sh
cargo build --release
cargo run --release -p oxhive-supervisor -- run
```

`oxhive run` starts the modules and restarts any that fail without affecting the others.
To use only the VM manager: `cargo run --release -p oxhive-vm -- serve`.

Open http://127.0.0.1:8080. On first start, the `admin` password is printed to
`.oxhive/logs/vm.log` (or to the terminal, if you run `oxhive-vm` directly).
Add other users in "Users"; the second factor and the API tokens (`Authorization: Bearer`) are in
"My account", with the [passkeys](docs/PASSKEYS.md), which work over HTTPS and at a name. If you
lose access, stop Oxhive and run
`oxhive-vm passwd --user NAME --drop-second-factor`.

To reach it from other machines, turn on HTTPS with `--https 0.0.0.0:8443` in `oxhive-vm serve`, or
with the variable `OXHIVE_HTTPS=0.0.0.0:8443` in `oxhive run`. Without a certificate of your own
(`--https-cert` and `--https-key`, or `OXHIVE_HTTPS_CERT` and `OXHIVE_HTTPS_KEY`), it makes one and
prints its fingerprint in the log: check that the browser shows the same one the first time. Your
own files are read again when they change. It can also [get one from an authority](docs/CERTIFICATES.md) with
ACME and renew it. Port 8080 stays for this machine only; with an HTTPS
proxy on another machine in front, use `--listen` together with `--plain-http-behind-proxy`.

Data is stored in `.oxhive` in your home folder (change it with `--data`).

On Debian and Ubuntu there is also a [package](packaging/README.md) that installs it as a
service. It has been tried on Ubuntu 24.04.

### Company accounts

People can sign in with the account they have at the company, through any provider of OpenID Connect,
in *Users*, *Company account*:

1. Register a web application at the provider, with the redirect address that *Settings* shows. It
   gives you a client ID and a secret, and it has to include the groups in the ID token.
2. Enter them and press *Check*: it says what is wrong with the address, the certificate, the clock,
   the client or the redirect address.
3. Add rules: the first one that matches a group of the person decides their role and machines.
   Without a rule there is no access, and nothing is created.

Accounts created this way have no password here, and their access is looked at again each time they
sign in. Someone who already has a user links it in "My account", with their password; an equal
e-mail address never joins two accounts. A linked user keeps the access given here. To keep somebody
out, disable the user: that wins over any group.

The provider asks for its own second factor. Whoever turned on that of Oxhive is asked for it too,
because the company account replaces the password and nothing else. At least one administrator always
keeps a password, so a failure of the provider never locks everybody out.

It has only been tried with a fake provider, not yet with a real one.

### LDAP and Active Directory

Without a provider in front, people can log in with the password they have in the company directory, in
*Users*, *Directory*. The same rules by group decide what they get, and Oxhive asks again every 5
minutes: whoever is gone or disabled there loses the open sessions. It always needs TLS with a good certificate.
[How it works and what it does not do](docs/DIRECTORY.md).

### Several nodes

To receive machines, a node has to let the others in: *Nodes*, *Let other nodes reach this one*. It opens port 8445,
where only paired nodes are answered. Then enter the fingerprint of each node on the other, in *Paired nodes*,
and use *Migrate…* in the menu of a machine. [How it works and what happens if it fails](docs/MIGRATION.md).

A node can also be managed from the web interface of another one, if its administrator allows it there, in
*Paired nodes*, and up to the role they choose. [How it works, and what a compromised node could
do](docs/NODES.md). Tested with several nodes on one computer, not yet between real servers.

### Encrypted backups and a second copy

Write a long passphrase in a file with a single line, outside the folder of the backups (on Linux,
with permissions 600), and give a folder on another drive for each repository:

```sh
oxhive-vm serve --backup-dir DIR --backup-key-file KEY \
  --backup-copy-dir OTHER_DIR --backup-copy-key-file OTHER_KEY
```

With `oxhive run`, set `OXHIVE_BACKUP_DIR`, `OXHIVE_BACKUP_KEY_FILE`, `OXHIVE_BACKUP_COPY_DIR` and
`OXHIVE_BACKUP_COPY_KEY_FILE` instead. Then create each repository in "Backups", which shows its
recovery key once. **Whoever loses both the passphrase and the recovery key loses the backups.**
To encrypt existing backups, give a new folder: the page offers to bring the previous ones.

### Virtual networks

Virtual networks need [`oxhive-net`](crates/oxhive-net/README.md) running as root, with the user
that runs `oxhive-vm`: `oxhive-net serve --node NAME --restore --vm-user USER`. Without it, the
machines on NAT or on a bridge work all the same.

## Limitations

- Each user has a role (viewer, operator or administrator) over everything or over a list of VMs. Roles of your
  own and groups can be given over machines, tags, networks and storage locations, and the page says why somebody
  can or cannot do something. People can create their own machines inside a project, up to its limits.
  [How it works](docs/ACCESS.md).
  The key of the second factor is shown as text, without
  a QR code.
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
  with the machine when it [moves to another node](docs/MIGRATION.md#machines-with-a-tpm), off or running. The
  TPM has no manufacturer certificate, so remote attestation does not work. If AppArmor confines
  `swtpm`, a data folder outside your home needs a rule in `/etc/apparmor.d/local/usr.bin.swtpm`. The package
  adds the one for `/var/lib/oxhive` and takes it away when it is removed.
- On Windows machines are not confined: whoever broke out of QEMU would have the permissions of the
  user that runs Oxhive.
- Windows has no driver for the network card: install it from the ISO of the VirtIO drivers.
- On Windows, QEMU is controlled through a 127.0.0.1 port without a password, so other
  programs on the same machine could control the VMs. Linux uses a private socket.
- On Windows, VMs with legacy BIOS run without acceleration, because WHPX stops with it.
  Use UEFI whenever you can.
- Automatic start runs once per boot of the node, so restarting Oxhive never starts a VM you had
  switched off. Windows does not count as a boot a shutdown with Fast Startup; a restart does.
- The guest agent is never needed for anything. VMs started by an earlier version connect it the
  next time that they are shut down and started, not when they restart from inside.
- Snapshots cover the disks, not the memory or the configuration; the UEFI variables, only in
  machines with a TPM, together with it. Going
  back to one needs the VM stopped.
- A backup or snapshot of a running VM is taken with the file systems of the guest at rest if it has
  `qemu-guest-agent`. Without it, or if it does not answer, it is what a power cut would leave, and
  it is marked as such: the guest recovers as it would after one. Databases may still need their own
  copy. Tried with Ubuntu 24.04; not with Windows. A restored VM is always a new one and keeps the
  network address it had, unless you ask for another. By default backups are not encrypted and are
  stored next to the VMs: see above.
- Storage locations are folders, or on Linux also LVM thin pools and ZFS datasets, which need
  [a separate process with root](docs/STORAGE.md#lvm-and-zfs-volumes). A VM whose drive fills up or fails
  is paused until you fix it and resume it. Moving a disk of a running VM is refused if it has
  snapshots. Tested on Windows and Linux, with a real NFS drive also cut
  off, but not with SMB nor with two computers sharing a drive.
  See [storage locations](docs/STORAGE.md).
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
  be set aside; beyond that, the backup fails, saying so, and the VM goes on without losing anything. That needs free space in the
  data folder, at most what the guest overwrites meanwhile.
- Only a stopped VM can be copied, without its snapshots or published ports. A linked VM needs its
  template, which cannot change meanwhile; its backups are complete and restore without it.
- Backing up a running linked VM reads the whole disk, even the empty parts.
- The initial configuration needs cloud-init in the guest. Its password is stored only as a hash,
  which is also in the backups, and cloud-init lets whoever is root in the guest read it.
- An imported system keeps the drivers it had: if it does not start, try the other firmware.
- A machine with snapshots cannot be migrated, nor one that runs on WHPX (stopped, it can). With KVM
  both nodes need the same processor and version of QEMU. Backups stay on the node that made them.
- On a node that is itself a virtual machine, a reset in the first moments of a VM can leave its
  firmware stuck, or stopped by an internal error of KVM, and another reset did not help. It was seen
  in half of the tries (7 of 14) on one kind of processor, Intel Xeon 6975P-C, and in none of 42 on others.
- From the interface of another node it is not possible to handle users, API tokens or paired nodes, nor to
  create an encrypted repository of backups. Users limited to some VMs do not see other nodes.
- Virtual networks carry IPv4 only, and VXLAN tunnels between nodes are not encrypted.
  [Networks between paired nodes](docs/NETWORKS.md) are, and have one definition for all of them; the
  rest are of each node, with their groups and rules.
- A user who only manages some VMs can connect them to any network, but not fix their addresses or
  turn off their protection.
- The screen of a machine shows one monitor. A film in a window is fluid; full screen video is not
  what it is made for. See [docs/SCREEN.md](docs/SCREEN.md).
- Windows costs the node much less in a machine prepared for it, which is chosen in the settings of those
  that already existed. See [docs/WINDOWS.md](docs/WINDOWS.md).

## Development

```sh
cargo clippy --all-targets && cargo test
```

The `oxhive-vm` tests need QEMU; set `OXHIVE_TEST_ACCEL=kvm` to run them with KVM, and `OXHIVE_TEST_EVERY=1` to interrupt
migrations at every point and not only at the main ones. See the [plan](docs/PLAN.md) and the
[lessons from other platforms](docs/LESSONS.md).

## License

Apache-2.0
