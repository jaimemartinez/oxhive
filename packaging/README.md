# Linux package

This page is for whoever develops Oxhive. A node is installed [with the image](../docs/guide/01-install.md), which has this package inside.

`build-deb.sh` makes a `.deb` for Debian 13 from the release
binaries. What is given out is built with `packaging/debian/build.sh`, with the compiler of Debian 13 of the day of the image:

```sh
cargo build --release --locked
packaging/build-deb.sh            # leaves it in target/deb
sudo apt install ./target/deb/oxhive_*.deb
```

Tried on Debian 13 with a machine running through restarts, a crash, upgrades and removal. The
checks are at the end.

| What | Where |
|---|---|
| Programs | `/usr/lib/oxhive`, and `oxhive` in the PATH |
| Configuration | `/etc/oxhive/oxhive.toml` (modules) and `/etc/oxhive/watch.toml` (alerts, optional) |
| Machines, backups and logs | `/var/lib/oxhive`, only for the user `oxhive` |
| Pools for volumes | `/etc/oxhive/volumes.toml`, optional; example in `/usr/share/doc/oxhive` |
| Service | `oxhive.service`; its own messages are in `journalctl -u oxhive` |
| Shutdown of the machines with the node | `oxhive-machines.service`; what it did is in `journalctl -u oxhive-machines -b -1` |

The first password of `admin` is in `/var/lib/oxhive/logs/vm.log`. To change it:

```sh
runuser -u oxhive -- /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd && systemctl restart oxhive
```

It asks for it twice and shows nothing while it is typed. A script gives it once, by the standard input.

## Licences of the libraries

The programs have hundreds of libraries compiled inside, and their licences ask that their notices go with
them. `licenses.py` gathers them from the sources that cargo downloads into
`/usr/share/doc/oxhive/third-party-licenses.txt.gz`, each text once. If one owes a text that is not found, no package is made.
CI refuses a library whose licence is not in the short list of that script: a person reads the licence before adding it.

## The image that installs a node

`iso/` makes an image with Debian 13 and this package, for an empty server. [docs/ISO.md](../docs/ISO.md) says what it asks, what it
does, and what whoever gives it out has to give with it. `oxhive-screen.service`, which shows the address of the page on the console, is only on in
a node installed so.

## Machines outlive the service

Every QEMU stays in the control group of `oxhive.service`. systemd normally ends the whole
group when a unit stops, so the unit uses `KillMode=process`: only the supervisor gets the
signal. It closes the modules, and on the next start `oxhive-vm` finds its machines by the
process it had written down. systemd logs that it found "left-over processes": that is
expected. `OOMPolicy=continue` is there for the same reason: without it, a single machine
killed for lack of memory would stop the unit.

systemd hands that group over to the service (`Delegate=`), which makes one inside for each machine and
shares the processor and the memory out among them ([how](../docs/RESOURCES.md)). The alternative was a
systemd scope for each machine. An unprivileged user needs polkit rules to create them, and with those it
could manage other units.

- `systemctl kill oxhive` does reach every process, machines included: do not use it.
- A unit of another place (`Slice=`) needs its own `ReadWritePaths=` for its control group: the one there is for
  `system.slice`. Without it the machines run without limits, and their pages say so.
- The limits of the unit apply to Oxhive and all the machines together. So do its weights (`CPUWeight`,
  `IOWeight`), which only count against the other services of the node.
- `Nice=-10` is for the consensus and the high availability. The supervisor starts the other modules, and
  with them the machines, with the usual priority.

## A service that fails

systemd by itself gives up on a service that starts more than five times in ten seconds, by failing or because
somebody restarts it, and then it stays off until a person comes. With a socket, the socket ends too. So every
unit has `StartLimitIntervalSec=0`: it is tried again every few seconds for as long as it takes. That wait does not
grow (`RestartSteps=`): systemd only counts from zero again when somebody starts the service by hand, so one that
failed a few times in months would take the longest wait at each later failure. The version of Debian 12 does not
have it either.

## Shutting down the node

`oxhive-machines.service` does nothing while the node runs. When the node shuts down or restarts,
systemd stops `oxhive.service` first, which lets go of the machines, and then this unit, whose
`ExecStop` shuts them down one group after another: first those started by hand, and then the
opposite of the automatic start, those with the same order at once. Each guest is asked through its
agent or, without one, with the power button, and again every 15 seconds: one that is still
starting misses the first ones. A paused machine is resumed to do it.

- Each machine has 90 seconds and all of them 300, shared so that one that hangs does not leave
  the others without time. Those that take longer are switched off, with their disks closed properly
  by QEMU but as after a power cut for the guest. To change it, with `systemctl edit oxhive-machines`:

  ```ini
  [Service]
  Environment=OXHIVE_LEAVE_EACH=180 OXHIVE_LEAVE_ALL=600
  TimeoutStopSec=660
  ```

- It does not need the server: it works with the data folder, also if `oxhive.service` was stopped or
  had died. If the server hangs and keeps the folder, it is ended after 10 seconds.
- What was done with each machine is in the activity log of the web interface.
- After the restart, the machines with automatic start are started, as always, and those without it
  stay off, even if they were running. If the kernel did not change (`systemctl soft-reboot`), only those
  that were running are started again.
- Stopping it by hand does not touch the machines: it asks systemd whether the node is shutting down.
  But then nobody will shut them down with the node until it is started again.
- `systemctl reboot --force`, a power cut or a kernel that hangs give no time for any of this.
- After `apt remove` nothing shuts down the machines that were left running.

## Privileges

`oxhive.service` runs without any capability as a user of its own, whose only extra is the `kvm`
group. It can only write in `/var/lib/oxhive`. To keep the backups on another drive, create a
folder there that belongs to `oxhive`, add `"--backup-dir", "/mnt/backups"` to the arguments of
`vm` in `oxhive.toml`, and run `systemctl edit oxhive`:

```ini
[Unit]
After=mnt-backups.mount
[Service]
ReadWritePaths=-/mnt/backups
```

`After` has the name of the unit of the drive, which is what `systemd-escape --path --suffix=mount /mnt/backups`
answers. The hyphen, and `nofail` in the line of the drive in `/etc/fstab`, let the node start without the
drive: Oxhive says that the backups are not there, and writes nothing in the empty folder. **Do not write
`RequiresMountsFor`**, which earlier versions told to write: with it, if the drive of the backups is missing
when the node starts, neither Oxhive nor any machine starts, and no unit is marked as failed.

Write in `ReadWritePaths` the place where the drive is mounted, and not a folder inside it: with a folder
inside, a drive that is pulled out and connected again is not seen until Oxhive restarts.

Storage locations on other drives need `ReadWritePaths` too, in the same way
(`ReadWritePaths=-/mnt/disks`), so that the machines on other drives start even if that one is missing.

Cards connected to a bridge that you made in the node need `oxhive-net`, which makes their interface: this unit
has no permission over the network. It only joins to a bridge that is there, and leaves it as it was. The helper of
QEMU (`qemu-bridge-helper`) and `/etc/qemu/bridge.conf` are not used.

Machines are also confined from each other, with nothing to set up: see
[CONFINEMENT.md](https://github.com/jaimemartinez/oxhive/blob/main/docs/CONFINEMENT.md). To refuse to
start them without full confinement, add `"--confinement", "required"` to the arguments of `vm`.
To keep two machines from using one core at the same moment, turn SMT off: the kernel of Debian 13 cannot do it with `"--cores-apart"`, and that document says why.

`oxhive-machines.service` runs as the same user, without capabilities, network or devices.

`oxhive-net` does need to change the network of the node, so it has its own unit,
`oxhive-net.service`, which runs as root with only `CAP_NET_ADMIN`. It is **not enabled**: a node
with only NAT does not need it. The page of networks [turns it on and off](../docs/SETUP.md#networks-and-containers), and so does `systemctl enable --now oxhive-net`.
It needs `nftables`, which is recommended by the package. Without it systemd skips the service, and the page says so.

It starts `oxhive-front.service` with it, which shares the connections to the
[services of several machines](../docs/FRONT.md). It has a user that only exists while it runs, and may
only listen at the first 1024 ports.

[Networks between nodes](../docs/NETWORKS.md) use UDP port 14790, which has to be open between them.
To change it, the same on every node, add `--nodes-port`. The kernel loads `wireguard` and `geneve` by
itself; the unit needs nothing else.

`oxhive-acme.socket` opens port 80 for the authority that gives the certificate of HTTPS, and is **not enabled** either.

`oxhive-volumes` creates the disks that are [LVM or ZFS volumes](../docs/STORAGE.md#lvm-and-zfs-volumes).
It is **not enabled**, and does not start without `/etc/oxhive/volumes.toml`. It runs as root without
network and with few capabilities, but one of them is `CAP_SYS_ADMIN`, which LVM and ZFS require.
`oxhive.service` can use the devices of LVM and ZFS that belong to its user, which are only those that
`oxhive-volumes` gives it.

`oxhive-folders` lets machines see [folders of the node](../docs/FOLDERS.md). It is **not enabled**, and
does not start without `/etc/oxhive/folders.toml`; it needs the package `virtiofsd`. It runs as root without
network, with `CAP_SYS_ADMIN` to leave each `virtiofsd` alone with its folder and without root.

`oxhive-store` keeps the disks of [replicated locations](../docs/REPLICATED.md). It runs from the start,
as the same user as Oxhive and without capabilities, but does nothing and listens to nobody until this
node is in a location. Then the other nodes reach it at TCP port 14793, which has to be open between them;
only paired nodes get in, always encrypted. It can write in any drive outside `/home` where a folder
belongs to `oxhive`. Restarting it makes the machines with replicated disks wait for a moment.
It tells systemd all the time that it works. If it hangs, systemd kills it after 5 seconds and starts it
again, and it is never given up however many times it fails.

`oxhive-node` reads the [health of the drives](../docs/DRIVES.md) the messages of the services, and whether the
kernel ended a machine for lack of memory, with root. It is enabled on install and changes nothing; it runs as root without network, and can only open the
drives to read. `systemctl disable --now oxhive-node` turns it off, and then the health of the drives is
shown as not known. NVMe drives need nothing else; the rest, `smartmontools`, which is recommended.
`/usr/lib/oxhive/oxhive-node drives` shows the same in a terminal.

`oxhive-mirror` keeps [the drives of the system](../docs/ISO.md#the-mirror-of-the-system) of a node installed with the image: which half is good, what each one starts with,
and the change of one that failed. It runs as root without network, and only where the image wrote `/etc/oxhive/mirror.json`: on any other system it does not start and touches nothing.
`sudo /usr/lib/oxhive/oxhive-mirror state` says how it is, and `sudo /usr/lib/oxhive/oxhive-mirror start --look --whole` whether the node can start from each drive.

`oxhive-devices` gives [USB devices of the node](../docs/DEVICES.md) to machines. It runs as root without network, and
only while it is needed: `oxhive-devices.socket`, enabled on install, starts it when somebody asks, and it ends after a
minute if no machine is set to have any. It refuses those that the node uses. `systemctl disable --now oxhive-devices.socket`
turns it off: the machines keep the ones they have until they stop, and get no more.
`/usr/lib/oxhive/oxhive-devices list` shows them in a terminal.
`oxhive-seal` wraps the key of the [encrypted disks](../docs/ENCRYPTION.md) with the TPM of the node, with `systemd-creds`. It is enabled on install,
keeps nothing, and does nothing until a node is told to open its disks that way. It runs as root without network, and can touch the TPM and no
other device. It needs the libraries that systemd uses for that: `libtss2-esys`, `libtss2-mu`, `libtss2-rc` and `libtss2-tcti-device`.

`oxhive-shares` connects the [network drives](../docs/STORAGE.md#network-drives-from-the-page) that are added from the page. It
is enabled on install and does nothing until there is one. It runs as root, because only root can mount, and what
it mounts is seen by the whole node, in `/var/lib/oxhive-shares/at`. Passwords of SMB are in `private/shares.json` beside it, only for
root and not encrypted. It has three capabilities. `CAP_SYS_ADMIN` is to mount, and `CAP_CHOWN` to give the VM manager the file system that it makes in a
drive of blocks. `CAP_SETUID` is for one step alone: to open the folder of a drive as its owner before it is left, to
write out what is missing, because that folder may be closed also to root. The process that does it gives it up right after, before it
unmounts. The rest of them, with `mkfs.ext4` and `iscsiadm`, begin without it, and the service keeps it only to hand it over.
`systemctl disable --now oxhive-shares` turns it off; what was connected stays until the next restart.

`oxhive-trace` [follows a packet and captures](../docs/TRAFFIC.md) what goes by the card of a machine, when somebody asks.
`oxhive-trace.socket`, enabled on install, starts it, and it ends half a minute after the last question. It is not
root: it runs as a user that only exists meanwhile, with `CAP_NET_ADMIN` and `CAP_NET_RAW`, and it needs `nftables`.
`systemctl disable --now oxhive-trace.socket` turns it off, and then the rules are read all the same.

`oxhive-keeper` tells [how the node is set up](../docs/SETUP.md), and repairs it when a person accepts the exact change on the page. It is enabled
on install and changes nothing by itself. It runs as root, can only write in the four folders where it has a file of its own, and opens no
connections. `systemctl disable --now oxhive-keeper` turns it off. `/usr/lib/oxhive/oxhive-keeper look` shows the same in a terminal,
`undo` undoes the change that waits for a confirmation, and `log` shows all that it changed. `trial/way.py` tries the
[two cards for the way to the node](../docs/NETWORKS-NODE.md) in a test machine, with cables and power that are cut. `trial/way_cluster.py` does it in a cluster of three
separate servers with protected machines.

`oxhive-update` changes the version when it is asked from the [page of updates](../docs/UPDATES.md). It installs
packages, so it is root without limits, and it only takes what was signed by a key in
`/etc/oxhive/update-keys` or in the package, which brings none yet. `systemctl disable --now oxhive-update` turns it off.
`trial/run.sh` tries it with real packages and power cuts, in a test machine that it makes. After each change it also tries
that a card of the node can be handed over, up to where QEMU would take it: there is no real QEMU in that machine.
`trial/devices/run.sh` is the one that starts machines with cards, without updates.
`trial/cards.py` tries the network cards of a real Ubuntu on its first starts, on a computer that is thrown away after.
`trial/agent.py` does it with the guest agent, when the first start is cut or has no network.

`trial/storage.py` does what [the guide](../docs/guide/README.md) says of storage and protection, in nodes made for it: with a
second drive, LVM, ZFS, containers, a database at work, copies far away with the line cut, two sites and an attack.

`oxhive-box` runs [Linux containers](../docs/CONTAINERS.md). It is **not enabled** either: "New container…"
turns it on, or `systemctl enable --now oxhive-box`. It needs `runc xz-utils dmsetup nftables`, which are recommended by the package. It runs as root, and the
containers never do. They go on while it restarts or is upgraded, and are shut down with the node.
Their data is in `/var/lib/oxhive-box`, which is apart from that of the machines.

## Upgrade and removal

An upgrade replaces the programs and then restarts the service; the machines do not notice. If
the service was stopped, it stays stopped. `apt remove` stops Oxhive and leaves the running
machines running. Neither `remove` nor `purge` deletes `/var/lib/oxhive`, the user that owns
it, or what you added to `/etc/oxhive`.

Updating QEMU restarts nothing: a machine goes on with the one that it started with until it is stopped and started again. Ubuntu runs `needrestart`
after each update, which would restart Oxhive because of those machines, each time until the last one is started again. The package tells it in
`/etc/needrestart/conf.d/oxhive.conf` not to look at them. For what Oxhive itself uses, like the C library, it is still restarted: the machines go on,
but what it was doing is interrupted, and everybody has to log in again, because the sessions are only in its memory.

## Before giving out a package

Five trials do not run with each change, and have to pass [on the commit that it is made from](../docs/ISO.md#the-trials-that-a-change-does-not-wait-for).

## What to check on a test machine

Use a disposable one with nested virtualization. The last block deletes everything.

```sh
# Build and check without installing
sudo apt install -y build-essential dpkg-dev lintian shellcheck
cargo build --release --locked && packaging/build-deb.sh
shellcheck packaging/build-deb.sh packaging/deb/{postinst,prerm,postrm}
dpkg-deb --info target/deb/oxhive_*.deb; dpkg-deb --contents target/deb/oxhive_*.deb
lintian target/deb/oxhive_*.deb || true

# Install
sudo apt install -y ./target/deb/oxhive_*.deb
systemd-analyze verify oxhive.service oxhive-machines.service oxhive-net.service oxhive-front.service oxhive-seal.service oxhive-shares.service oxhive-volumes.service oxhive-store.service oxhive-folders.service oxhive-box.service oxhive-devices.service
systemd-analyze security oxhive.service | tail -1
systemctl is-active oxhive; systemctl is-enabled oxhive oxhive-net   # active; enabled, disabled
oxhive status                                                        # vm, watch and advice: running
id oxhive; sudo stat -c '%U:%G %a' /var/lib/oxhive                   # in kvm; oxhive:oxhive 700
sudo grep Password /var/lib/oxhive/logs/vm.log

# With a machine created and started in http://127.0.0.1:8080 (an SSH tunnel helps)
pid=$(pgrep -u oxhive -o qemu-system); sudo ls -l /proc/$pid/fd | grep -c /dev/kvm   # 1 or more: it uses KVM
check() { sudo kill -0 "$pid" && echo "machine alive"; oxhive status; }
sudo systemctl restart oxhive; sleep 5; check                        # same PID, still "Running" in the web
sudo systemctl stop oxhive; sudo kill -0 "$pid" && echo alive; sudo systemctl start oxhive; sleep 5; check
sudo kill -9 "$(systemctl show -p MainPID --value oxhive)"; sleep 20; check
journalctl -u oxhive -n 50 --no-pager
# Shut that machine down from the web afterwards: the new server must still control it.

# Upgrade with a machine running
packaging/build-deb.sh --version 0.1.1~test1 && sudo apt install -y ./target/deb/oxhive_0.1.1~test1_*.deb
check; oxhive --version

# Upgrade with the service stopped: it must stay stopped
sudo systemctl stop oxhive
packaging/build-deb.sh --version 0.1.1~test2 && sudo apt install -y ./target/deb/oxhive_0.1.1~test2_*.deb
systemctl is-active oxhive; sudo systemctl start oxhive

# Remove, purge and install again, always with the machine running
sudo apt remove -y oxhive; sudo kill -0 "$pid" && echo "machine alive"; sudo ls /var/lib/oxhive/vms
sudo apt purge -y oxhive; sudo ls /var/lib/oxhive/vms /var/lib/oxhive/backups
sudo apt install -y ./target/deb/oxhive_0.1.1~test2_*.deb; sleep 5; check

# The network module, on its own
sudo apt install -y nftables && sudo systemctl start oxhive-net && systemctl status oxhive-net --no-pager
curl -s http://127.0.0.1:8084/healthz; sudo systemctl stop oxhive-net

# With several machines running, some with automatic start: they shut down cleanly and in order
sudo reboot
sudo journalctl -u oxhive-machines -b -1 --no-pager   # after it, and the automatic start works
```
