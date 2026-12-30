#!/usr/bin/env bash
# A server that really runs out of memory, with the package installed: a machine of its own uses up all of it, and the
# kernel chooses whom to end. The server is a virtual machine with its own kernel, made for this and thrown away.
# It ends with 1 if Oxhive did something wrong, and with 2 if the trial could not look at something.
# What the trial says has a serial port of its own: when the login of the console starts, it hangs up whoever writes there.
# Needs KVM, genisoimage and Internet, from where the server installs what the package asks for.
#
#   packaging/trial/exhaust.sh --image CLOUD_IMAGE --deb FILE --guest SMALL_GUEST.iso --work DIR [--measure | --compare | --short | --oomd | --usual]
#
# With --compare it runs out six times, to see how long the page goes without answering with its program kept in memory or not.
# With --short only systemd-oomd, once with a machine and once with Oxhive itself, and then the kernel without groups: the rehearsal of the whole one.
# With --oomd only systemd-oomd ending a machine, three times, with a limit that is easy to reach.
# With --usual only systemd-oomd as the system installs it: the machine is ended by it or by the kernel, whoever comes first.
# With --measure nothing runs out: it says how much memory Oxhive itself takes with more and more machines.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
what=--throwaway memory=2816
while [ $# -gt 0 ]; do
    case $1 in
        --measure) what=--measure memory=12000; shift; continue ;;
        --compare) what=--compare; shift; continue ;;
        --short) what=--short; shift; continue ;;
        --oomd) what=--oomd; shift; continue ;;
        --usual) what=--usual; shift; continue ;;
        --image) image=$(realpath "$2") ;;
        --deb) deb=$(realpath "$2") ;;
        --guest) guest=$(realpath "$2") ;;
        --work) work=$(realpath -m "$2") ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift 2
done
rm -rf "$work/exhaust"
mkdir -p "$work/exhaust/seed"
cd "$work/exhaust"
cp "$deb" seed/oxhive.deb
cp "$guest" seed/guest.iso
cp "$here/exhaust.py" "$here/installed.py" seed/
printf 'instance-id: exhaust\nlocal-hostname: exhaust\n' >seed/meta-data
cat >seed/user-data <<CLOUD
#cloud-config
runcmd:
  - mkdir -p /mnt/trial
  - mount -o ro /dev/disk/by-label/cidata /mnt/trial
  - sh /mnt/trial/run.sh
  - poweroff
CLOUD
cat >seed/run.sh <<RUN
exec >/dev/ttyS1 2>&1
python3 /mnt/trial/exhaust.py $what
code=\$?
if [ \$code -gt 2 ]; then
    journalctl -k --no-pager | tail -30
    echo "the script ended with \$code"
fi
sync
RUN
genisoimage -quiet -output seed.iso -volid cidata -joliet -rock seed
qemu-img create -q -f qcow2 -b "$image" -F qcow2 disk.qcow2 12G
code=0
timeout 80m qemu-system-x86_64 -accel kvm -cpu host -smp 2 -m "$memory" -display none -nic user,model=virtio-net-pci \
    -drive file=disk.qcow2,if=virtio -drive file=seed.iso,media=cdrom,readonly=on -serial file:serial.log -serial file:trial.log || code=$?
# The reason goes last. The console only matters if the trial did not get to its end.
end=$(tr -d '\r' <trial.log | grep '^exhausted: ' | tail -1 || true)
[ "$code" = 0 ] && [ -n "$end" ] || { echo "--- the console of the server, its last lines"; tail -60 serial.log | tr -d '\r'; }
echo "--- what the trial says"
tr -d '\r' <trial.log
[ "$code" != 124 ] || echo "BROKE the server was still on after 80 minutes"
[ "$code" = 0 ] || [ "$code" = 124 ] || echo "BROKE the server ended with $code"
case $end in
    "exhausted: 0 FAIL, 0 BROKE") [ "$code" = 0 ] || exit 2 ;;
    "exhausted: 0 FAIL, "*) exit 2 ;;
    "exhausted: "*) exit 1 ;;
    *)
        echo "BROKE the trial did not get to its end in the server. The last that it said: $(tr -d '\r' <trial.log | grep . | tail -1 | cut -c1-300 || true)"
        # What it had found until then still counts.
        ! grep -q '^\[ *[0-9.]*\] FAIL ' trial.log || exit 1
        exit 2 ;;
esac
