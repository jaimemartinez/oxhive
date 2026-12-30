#!/usr/bin/env bash
# Trial of the updates with real packages, in a test machine that is made for it and deleted after:
# never in the system where it runs. Needs KVM, genisoimage, a cloud image of Debian 13, and
# the programs already built with the example `sign` of oxhive-update. The kernel of the image needs vfio-pci and
# its IOMMU on to try the cards of the node: without them that part is told as UNPROVED.
#
#   packaging/trial/run.sh --image FILE --bin-dir DIR --work DIR [--cuts "0.3 0.8 1.5 ..."] [--before DEB] [--keeps 0.5] [--seed N] [--packages DIR]
#   packaging/trial/run.sh --bin-dir DIR --work DIR [--before DEB] [--packages DIR] --make      only makes the packages, in DIR/trial/iso
#   packaging/trial/run.sh --image FILE --made DIR/trial/iso --work DIR [...]                   with those, that another computer made
#
# Each cut loses what was not flushed: what the machine had in its memory, and what its drive had in its own (forgetful.py).
# Of the second, --keeps is the part that had arrived all the same: 0 is none.
# With --before, the version that is updated is that package: what is new since then has to start, and to leave if it goes back.
# The machine has no network and the images do not bring nftables, without which the networks do not start. It is downloaded here from
# Debian 13, with docker. For another image, --packages is a folder with that package and those that it needs.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# In seconds since it was asked for; with r, since it was written down that it began.
cuts="0.2 0.5 1 r0 r0.2 r0.5 1.5 2 3 4 6 8 11 14 18 23 28 34 40"
keeps=0.5 seed=$((RANDOM * 32768 + RANDOM))
while [ $# -gt 0 ]; do
    case $1 in
        --make) make=1; shift; continue ;;
        --made) made=$(realpath "$2") ;;
        --image) image=$(realpath "$2") ;;
        --bin-dir) bin=$(realpath "$2") ;;
        --work) work=$(realpath -m "$2") ;;
        --cuts) cuts=$2 ;;
        --keeps) keeps=$2 ;;
        --seed) seed=$2 ;;
        --before) before=$(realpath "$2") ;;
        --packages) packages=$(realpath "$2") ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift 2
done
rm -rf "$work/trial"
mkdir -p "$work/trial/iso/packages" "$work/trial/bad"
cd "$work/trial"
packages_of_the_trial() {
    if [ -n "${packages:-}" ]; then
        cp "$packages"/*.deb iso/packages/
    else
        docker run --rm -v "$PWD/iso/packages:/out" debian:13 sh -ec \
            'apt-get update -q && apt-get install -qy --no-install-recommends --download-only nftables && cp /var/cache/apt/archives/*.deb /out/ && chmod 644 /out/*.deb' >packages.log 2>&1 || { tail -20 packages.log; echo "nftables could not be downloaded" >&2; exit 1; }
    fi
    ls iso/packages/nftables_*.deb >/dev/null || { echo "nftables is not among the packages, and without it the networks do not start" >&2; exit 1; }
    build() { "$here/../build-deb.sh" --bin-dir "$1" --out "$PWD/iso" --version "$2" >/dev/null; }
    export PATH="$PATH:/usr/sbin:/sbin"
    # They are thrown away: fast is better than small.
    export DPKG_DEB_COMPRESSOR_TYPE=gzip DPKG_DEB_COMPRESSOR_LEVEL=1
    for v in 0.0.9 0.1.0 0.1.1; do build "$bin" "$v"; done
    if [ -n "${before:-}" ]; then
        dpkg-deb -R "$before" other
        sed -i 's/^Version:.*/Version: 0.1.0/' other/DEBIAN/control
        dpkg-deb --root-owner-group --build other iso/oxhive_0.1.0_amd64.deb >/dev/null
        rm -rf other
    fi
    # One whose alerts do not start, and one with another format of the data.
    cp -a "$bin"/oxhive* bad/ 2>/dev/null || true
    cp /bin/false bad/oxhive-watch
    build "$PWD/bad" 0.1.2
    rm -rf bad
    dpkg-deb -R iso/oxhive_0.1.1_amd64.deb other
    sed -i 's/^Version:.*/Version: 0.1.3/; s/^Oxhive-Data:.*/Oxhive-Data: 2/' other/DEBIAN/control
    dpkg-deb --root-owner-group --build other iso/oxhive_0.1.3_amd64.deb >/dev/null
    rm -rf other
    # One whose reader of the node falls after a while, always.
    dpkg-deb -R iso/oxhive_0.1.1_amd64.deb other
    sed -i 's/^Version:.*/Version: 0.1.4/' other/DEBIAN/control
    printf '#!/bin/sh\nsleep 8\nexit 1\n' >other/usr/lib/oxhive/oxhive-node
    sum=$(md5sum <other/usr/lib/oxhive/oxhive-node | cut -d' ' -f1)
    sed -i "s#^[0-9a-f]*  usr/lib/oxhive/oxhive-node\$#$sum  usr/lib/oxhive/oxhive-node#" other/DEBIAN/md5sums
    grep -q "^$sum " other/DEBIAN/md5sums
    dpkg-deb --root-owner-group --build other iso/oxhive_0.1.4_amd64.deb >/dev/null
    rm -rf other
    [ -z "${before:-}" ] || touch iso/other-before
    "$bin/examples/sign" iso/*.deb >iso/trial.pub
}
if [ -n "${made:-}" ]; then cp -r "$made/." iso/; else packages_of_the_trial; fi
[ -z "${make:-}" ] || exit 0
cp "$here/guest.py" "$here/drives.py" "$here/handed.py" iso/
cat >iso/user-data <<'CLOUD'
#cloud-config
write_files:
  - path: /etc/systemd/system/trial.service
    content: |
      [Unit]
      After=multi-user.target oxhive.service
      [Service]
      Type=simple
      KillMode=process
      ExecStartPre=/bin/sh -c 'mkdir -p /mnt/trial; mountpoint -q /mnt/trial || mount -o ro /dev/disk/by-label/cidata /mnt/trial'
      ExecStart=/usr/bin/python3 /mnt/trial/guest.py
      [Install]
      WantedBy=graphical.target multi-user.target
runcmd:
  - systemctl daemon-reload
  - systemctl enable trial.service
  - systemctl start --no-block trial.service
CLOUD
printf 'instance-id: trial\nlocal-hostname: trial-guest\n' >iso/meta-data
genisoimage -quiet -output seed.iso -volid cidata -joliet -rock iso
qemu-img convert -O raw "$image" disk.raw
truncate -s 8G disk.raw
touch serial.log

echo "drive: keeps $keeps, seed $seed"
python3 -u "$here/forgetful.py" --file disk.raw --socket "$PWD/drive.sock" --keeps "$keeps" --seed "$seed" >drive.log 2>&1 &
drive=$!
for _ in $(seq 100); do grep -qs ready drive.log && break; sleep 0.1; done
grep -q ready drive.log || { cat drive.log; exit 1; }
pid=
stop() { [ -z "$pid" ] || { kill -9 "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; pid=; }; }
trap 'stop; kill "$drive" 2>/dev/null || true' EXIT
begin() {
    # An emulated NVMe drive and a SATA one too, to see that the confined service can ask them. The first one is a card
    # in a slot, behind an IOMMU, to be handed over as well.
    [ -e nvme.img ] || truncate -s 64M nvme.img sata.img
    qemu-system-x86_64 -machine q35,accel=kvm,kernel-irqchip=split -device intel-iommu,intremap=on,caching-mode=on -cpu host -smp 2 -m 1536 -display none -nic none \
        -drive "file=nbd:unix:$PWD/drive.sock,format=raw,if=none,id=d,cache=writeback" -device virtio-blk-pci,drive=d,bootindex=1 -drive file=seed.iso,media=cdrom,readonly=on \
        -drive file=nvme.img,format=raw,if=none,id=n -device pcie-root-port,id=rp1,chassis=1,slot=1 -device nvme,bus=rp1,drive=n,serial=TRIAL1 \
        -device ahci,id=a -drive file=sata.img,format=raw,if=none,id=t -device ide-hd,bus=a.0,drive=t,serial=TRIAL2,model=EXAMPLE1000,rotation_rate=7200 \
        -chardev file,id=s,path=serial.log,append=on -serial chardev:s &
    pid=$!
}
# waits for the Nth line with a word, or for a failure
count() { grep -ac "TRIAL $1" serial.log || true; }
await() {
    for _ in $(seq 1 3000); do
        [ "$(count "$1")" -ge "$2" ] && return 0
        grep -aq "TRIAL FAIL .*Traceback" serial.log && { echo "the trial itself broke"; grep -a "TRIAL FAIL" serial.log; return 1; }
        kill -0 "$pid" 2>/dev/null || { echo "the machine ended by itself"; return 1; }
        sleep 0.5
    done
    echo "nothing after 25 minutes: $1"; return 1
}
n=1
recorded=0
begin
await CUT-ME 1
for c in $cuts; do
    case $c in r*) await RECORDED $((recorded + 1)) || break ;; esac
    sleep "${c#r}"
    # The same as pulling the plug: what the guest or the drive had only in memory is lost.
    lost=$(grep -c "^power cut" drive.log || true)
    stop
    for _ in $(seq 100); do [ "$(grep -c "^power cut" drive.log || true)" -gt "$lost" ] && break; sleep 0.1; done
    [ "$(grep -c "^power cut" drive.log || true)" -gt "$lost" ] || { echo "the drive did not notice the cut"; exit 1; }
    echo "cut after $c s, $(tail -1 drive.log)"
    n=$((n + 1))
    recorded=$(count RECORDED)
    begin
    await CUT-ME "$n" || break
done
stop
grep -a TRIAL serial.log | grep -avE 'CUT-ME|RECORDED'
echo "ok: $(count 'ok'), failed: $(count 'FAIL'), not proved here: $(count 'UNPROVED')"
[ "$(count FAIL)" -eq 0 ]
