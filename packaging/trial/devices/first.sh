#!/bin/bash
# The first process of the node of run.sh.
export PATH=/usr/sbin:/usr/bin:/sbin:/bin HOME=/root
here=$(dirname "$0"); what=$1; shift
[ $$ = 1 ] || [ "$what" = inside ] && grep -q devices-trial /proc/cmdline || { echo "Only for the node of run.sh" >&2; exit 1; }
if [ "$what" = units ]; then
    # What this writes is in the layer that is thrown away. Nothing of the computer is started but the base of its systemd:
    # without their usual dependencies, the units do not bring the rest.
    bin=$1; at=/etc/systemd/system
    : >/etc/fstab
    modprobe virtio_blk; for i in {1..50}; do [ -b /dev/vda ] && break; sleep 0.1; done
    # Only the first time.
    blkid /dev/vda >/dev/null || mkfs.ext4 -q /dev/vda
    mkdir -p /var/lib/oxhive; mount /dev/vda /var/lib/oxhive
    for d in /etc/oxhive /usr/lib/oxhive; do mkdir -p $d; mount -t tmpfs t $d; done
    chown oxhive: /var/lib/oxhive
    cp "$here/../../etc/oxhive.toml" /etc/oxhive/; cp "$bin"/oxhive* /usr/lib/oxhive/; chmod 755 /usr/lib/oxhive /usr/lib/oxhive/*
    base='systemd-journald.service systemd-udevd.service systemd-udev-trigger.service'
    for u in oxhive oxhive-devices; do
        cp "$here/../../systemd/$u.service" "$at/"; mkdir -p "$at/$u.service.d"
        printf '%s\n' '[Unit]' 'DefaultDependencies=no' >"$at/$u.service.d/trial.conf"
    done
    cp "$here/../../systemd/oxhive-devices.socket" "$at/"; mkdir -p "$at/oxhive-devices.socket.d"
    printf '%s\n' '[Unit]' 'DefaultDependencies=no' >"$at/oxhive-devices.socket.d/trial.conf"
    printf '%s\n' '[Unit]' 'DefaultDependencies=no' "Wants=$base" "After=$base" '[Service]' 'Type=oneshot' "ExecStart=/bin/bash $here/first.sh inside $bin oxhive" \
        'StandardOutput=tty' 'StandardError=tty' 'TTYPath=/dev/ttyS0' >"$at/devices-trial.service"
    printf '%s\n' '[Unit]' 'DefaultDependencies=no' 'Requires=devices-trial.service' >"$at/devices-trial.target"
    exec /usr/lib/systemd/systemd --unit=devices-trial.target --show-status=error
fi
if [ "$what" = node ]; then
    for d in /run /tmp /dev/shm; do mkdir -p $d; mount -t tmpfs t $d; chmod 1777 $d; done
    # An image is only taken with 1 GiB free after it. It is a limit: nothing is set aside.
    mount -o remount,size=2560M /tmp
    mkdir -p /dev/pts; mount -t devpts p /dev/pts; mount -t securityfs s /sys/kernel/security
    ip link set lo up; echo 3 >/proc/sys/kernel/printk
    /usr/lib/systemd/systemd-udevd --daemon 2>/dev/null; udevadm trigger -c add; udevadm settle -t 60
fi
[ "$what" = node ] || udevadm settle -t 60
mkdir -p /tmp/ask; mount -t 9p -o rw,trans=virtio,version=9p2000.L ask /tmp/ask
if [ "$what" = node ]; then python3 -u "$here/node.py" "$1" "$2" /tmp/ask; else python3 -u "$here/units.py" "$2" /tmp/ask; fi
echo "ENDED $?"
# Whoever is outside switches it off: to do it from here does not always work, and then it was waited for until its limit.
echo quit >/tmp/ask/quit; mv /tmp/ask/quit /tmp/ask/do; sleep 60
echo o >/proc/sysrq-trigger; sleep 60
