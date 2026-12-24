# Linux package

`build-deb.sh` makes a `.deb` for Debian and Ubuntu (systemd 249 or later) from the release
binaries:

```sh
cargo build --release --locked
packaging/build-deb.sh            # leaves it in target/deb
sudo apt install ./target/deb/oxhive_*.deb
```

Tried on Ubuntu 24.04 with a machine running through restarts, a crash, upgrades and removal. The
checks are at the end.

| What | Where |
|---|---|
| Programs | `/usr/lib/oxhive`, and `oxhive` in the PATH |
| Configuration | `/etc/oxhive/oxhive.toml` (modules) and `/etc/oxhive/watch.toml` (alerts, optional) |
| Machines, backups and logs | `/var/lib/oxhive`, only for the user `oxhive` |
| Service | `oxhive.service`; its own messages are in `journalctl -u oxhive` |

The first password of `admin` is in `/var/lib/oxhive/logs/vm.log`. To change it:

```sh
sudo -u oxhive /usr/lib/oxhive/oxhive-vm --data /var/lib/oxhive passwd && sudo systemctl restart oxhive
```

## Machines outlive the service

Every QEMU stays in the control group of `oxhive.service`. systemd normally ends the whole
group when a unit stops, so the unit uses `KillMode=process`: only the supervisor gets the
signal. It closes the modules, and on the next start `oxhive-vm` finds its machines by the
process it had written down. systemd logs that it found "left-over processes": that is
expected. `OOMPolicy=continue` is there for the same reason: without it, a single machine
killed for lack of memory would stop the unit.

The alternative was a systemd scope for each machine, with its own limits. It is tidier, but an
unprivileged user needs polkit rules to create them, and with those it could manage other units.

- `systemctl kill oxhive` does reach every process, machines included: do not use it.
- **When the node shuts down, the machines are switched off like in a power cut.** Shut them
  down first.
- The limits of the unit apply to Oxhive and all the machines together.

## Privileges

`oxhive.service` runs without any capability as a user of its own, whose only extra is the `kvm`
group. It can only write in `/var/lib/oxhive`. To keep the backups on another drive, create a
folder there that belongs to `oxhive`, add `"--backup-dir", "/mnt/backups"` to the arguments of
`vm` in `oxhive.toml`, and run `sudo systemctl edit oxhive`:

```ini
[Unit]
RequiresMountsFor=/mnt/backups
[Service]
ReadWritePaths=/mnt/backups
```

Storage locations on other drives need `ReadWritePaths` too, with a hyphen
(`ReadWritePaths=-/mnt/disks`) and without `RequiresMountsFor`, so that the machines on other drives start
even if that one is missing.

**Cards connected to a bridge do not work with this unit**: QEMU needs for that a helper
that runs as root, and the unit forbids it. NAT and published ports do work.

`oxhive-net` does need to change the network of the node, so it has its own unit,
`oxhive-net.service`, which runs as root with only `CAP_NET_ADMIN`. It is **not enabled**: the
machines do not use its networks yet. To try it: `sudo apt install nftables` and
`sudo systemctl enable --now oxhive-net`.

## Upgrade and removal

An upgrade replaces the programs and then restarts the service; the machines do not notice. If
the service was stopped, it stays stopped. `apt remove` stops Oxhive and leaves the running
machines running. Neither `remove` nor `purge` deletes `/var/lib/oxhive`, the user that owns
it, or what you added to `/etc/oxhive`.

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
systemd-analyze verify oxhive.service oxhive-net.service
systemd-analyze security oxhive.service | tail -1
systemctl is-active oxhive; systemctl is-enabled oxhive oxhive-net   # active; enabled, disabled
oxhive status                                                        # vm and watch: running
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

# After restarting the node: automatic start works
sudo reboot
```
