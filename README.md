# Oxhive

An open source hypervisor platform for Linux servers: virtual machines, containers, networks, storage and
backups, managed from one web interface. Machines run on KVM, the hypervisor inside the Linux kernel, with
QEMU. Everything around them is written in Rust: a set of modules that are processes of their own, so that
one that fails does not take the others with it.

There is one edition, under Apache-2.0, with everything in it.

> **Early stage: do not use it in production yet.** Nearly everything has been tried only in test
> machines, often with several nodes on one computer. Each page of the documents says what was tried and
> what was not, and the [known limits](docs/LIMITS.md) are in one place.

Oxhive is made for Linux, and only there is it checked before each version. It may start on Windows, but
nothing new is made for it. Machines with Windows inside are another matter: they matter as much as those
with Linux.

## What it does

**Machines.** Linux, BSD and [Windows](docs/WINDOWS.md) guests ([those that were tried](docs/GUESTS.md)), with UEFI or BIOS, Secure Boot and TPM 2.0. Templates, full and
linked copies, cloud-init, and import of disk images, OVA files and machines [from Proxmox VE, ESXi and vCenter](docs/BRING.md) (tried with a real Proxmox VE 9 and small Linux machines;
a real ESXi 7 with three small ones; vCenter only against servers made for the tests). [Export](docs/EXPORT.md) as OVA, qcow2 or raw (read by the tools of VMware and VirtualBox, not yet started
there; a Linux with its database starts when it is imported here again). A machine can be [suspended](docs/SNAPSHOTS.md#suspending-a-machine) and go on later where it was. Processors, memory, disks and network cards
[change while it runs](docs/RUNNING.md), with [priorities and limits](docs/RESOURCES.md) for each machine. A [screen in the browser](docs/SCREEN.md)
with sound and clipboard. Linux for ARM also runs, with its [programs translated and its drives and network not](docs/ARM.md); whole machines for ARM too, more slowly.

**Containers.** Whole Linux systems and applications published as OCI images, [always unprivileged](docs/CONTAINERS.md), with the same
permissions, networks and backups as a machine.

**Storage.** Folders, LVM thin pools, ZFS, and [network drives](docs/STORAGE.md) (NFS, SMB, iSCSI and NVMe over TCP) connected from the page.
Disks move between them while the machine runs. [Snapshots](docs/SNAPSHOTS.md) by hand or on a schedule, also with the memory, [folders of the node](docs/FOLDERS.md) inside a
machine, and the [health of the drives](docs/DRIVES.md).

**Networks.** Virtual switches, VLANs and [encrypted networks between nodes](docs/NETWORKS.md), with a firewall written as "web may reach db on
tcp/5432", names for the machines, IPv4 and IPv6, and protection against false addresses. [Remote access](docs/NETWORKS-ACCESS.md) from a laptop
or a phone through WireGuard.

**Backups.** [Deduplicated, checked by reading them back, and encrypted if you want](docs/PROTECTION.md), of machines that go on running.
Copies on another drive, on another Oxhive or in S3-compatible storage. A machine can start directly from its
backup, or single files be taken out. Test restores, a clean room after an attack, and copies of machines at
another site.

**Several nodes.** Machines [move while they run](docs/MIGRATION.md), with or without shared storage, also between [servers of different years](docs/PROCESSORS.md). [High availability](docs/HA.md) starts a protected
machine on another node when its own is lost (three nodes or more), and empties a node before maintenance. All of them are [managed from any
one](docs/NODES.md) that is allowed to.

**People.** Roles, groups, projects with limits, and an answer to ["why can this person do this?"](docs/ACCESS.md) Second factor,
[passkeys](docs/PASSKEYS.md), company accounts through OpenID Connect, [LDAP and Active Directory](docs/DIRECTORY.md), and an [audit log](docs/AUDIT.md) where a change in what was written shows.

**Every day.** [A year of history](docs/METRICS.md) for each machine, [advice](docs/ADVICE.md) about what will run out, what is wasted and what each machine costs,
[alerts](crates/oxhive-watch/README.md) by e-mail, chat or webhook, metrics for Prometheus, [logs in one place](docs/LOGS.md), [updates that do not stop the
machines](docs/UPDATES.md), and a [documented API](docs/API.md), which is all that the web interface uses.

Each QEMU can only touch the files of its own machine, and the page of the machine says
[how confined it is](docs/CONFINEMENT.md).

### Not there yet

- An [image that installs it](docs/ISO.md) on an empty server exists, but nobody has tried it on a real one and it is not published.
- Disks [kept on several nodes at once](docs/REPLICATED.md), without a network drive, are **experimental**: they work and have been tested by breaking them on purpose, but not in use. Keep backups.
- Containers do not move between nodes, and high availability does not cover them.
- What comes next is in the [plan](docs/PLAN.md).

## Install it

Oxhive is installed with an image, on an empty computer: it brings its own system, Debian 13, asks five pages of questions and leaves a
node with its page on the network, only with HTTPS. **[Install it](docs/guide/01-install.md)** goes step by step, in English and in
[Spanish](docs/guide/es/01-install.md), and [the guide](docs/guide/README.md) goes on from there. The image is not published yet.

If you lose access, [the same chapter](docs/guide/01-install.md#what-goes-wrong) says how to write another password from the console of the node.

## Usage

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

It has been tried with a real Keycloak (26.4) in a real Chrome: the settings and their check, access by
group and its change, accounts disabled there, the second factor of Keycloak and that of Oxhive, a change
of its signing key, linking a user, and Keycloak stopped and back. Whoever had come in goes on
meanwhile, and the administrator still gets in with the password. No other provider has been tried, such as
Microsoft Entra ID, Google or Okta.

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

In a node, the page gives these options and where to write them. With `oxhive run`, set `OXHIVE_BACKUP_DIR`, `OXHIVE_BACKUP_KEY_FILE`, `OXHIVE_BACKUP_COPY_DIR` and
`OXHIVE_BACKUP_COPY_KEY_FILE` instead. Then create each repository in "Backups", which shows its
recovery key once. **Whoever loses both the passphrase and the recovery key loses the backups.**
To encrypt existing backups, give a new folder: the page offers to bring the previous ones, and no automatic backup begins until you bring them or leave them.

### Virtual networks

Virtual networks need [`oxhive-net`](crates/oxhive-net/README.md) running as root, with the user
that runs `oxhive-vm`: `oxhive-net serve --node NAME --restore --vm-user USER`. Without it, the
machines on NAT work all the same.

## Development

For whoever changes Oxhive. To use it, [install it](#install-it) with the image.

### Run it from the source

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

The image is made from a [package](packaging/README.md), which can also be built and installed by itself to try a change on a Debian or an Ubuntu. It
has been tried on Ubuntu 24.04.

### Check a change

```sh
sudo apt-get install -y qemu-system-x86 qemu-utils ovmf swtpm fonts-dejavu-core
cargo clippy --all-targets && cargo build --workspace --bins && cargo test
```

A test never passes because something is missing: it fails and says what to install, or it is ignored and
[this list](packaging/ignored.txt) says who runs it. Set `OXHIVE_TEST_ACCEL=kvm` to run them with KVM, and `OXHIVE_TEST_EVERY=1` to interrupt
migrations at every point and not only at the main ones. See the [plan](docs/PLAN.md) and the
[lessons from other platforms](docs/LESSONS.md).

## License

Apache-2.0
