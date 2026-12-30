#!/bin/bash
# Devices of the node given to a machine: USB, and cards behind an emulated IOMMU, with a real kernel, in a node that is thrown away:
#
#     packaging/trial/devices/run.sh PROGRAMS [WORK [TRIAL]]
#
# PROGRAMS has oxhive-devices, oxhive-vm and oxhive. TRIAL is `node` (the default), with everything that can happen, or
# `units`, a short one with the units of the package under systemd, whose limits are what forbids things. The node is a virtual machine with the system of this computer under a layer
# that is never written, so nothing of this computer is touched. Its drives and its keyboard are emulated, and it
# unplugs them. Needs Linux with nested KVM, sudo (to read the kernel), busybox, cpio, zstd, python3, QEMU,
# mtools, dosfstools and the GRUB for UEFI (grub-efi-amd64-bin). WORK is a folder for the
# images, deleted at the end if it is not given. KERNEL is another of the kernels installed here, for the node. It ends with 1 if
# something is not as it should be (FAIL), and with 2 if the trial could not look (BROKE).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd); bin=$(cd "$1" && pwd); user=$(id -un); k=${KERNEL:-$(uname -r)}
what=${3:-node}
[ "$what" != units ] || getent passwd oxhive >/dev/null || { echo "BROKE the units need the user oxhive, as the package makes it"; exit 2; }
if [ $# -gt 1 ]; then mkdir -p "$2"; w=$(cd "$2" && pwd); else w=$(mktemp -d); trap 'rm -rf "$w"' EXIT; fi
trap 'exit 1' TERM INT
rm -rf "$w/init" "$w/ask"; mkdir -p "$w"/init/{bin,m,proc,sys,dev,ro,up,new} "$w/ask"

cp "$(command -v busybox)" "$w/init/bin/busybox"; ln -s busybox "$w/init/bin/sh"
mods=
for m in overlay 9pnet_virtio 9p; do
    while read -r f; do
        b=$(basename "${f%.zst}" .xz)
        [ -e "$w/init/m/$b" ] && continue
        case $f in *.zst) zstd -qdc "$f" >"$w/init/m/$b" ;; *.xz) xz -dc "$f" >"$w/init/m/$b" ;; *) cp "$f" "$w/init/m/$b" ;; esac
        mods="$mods $b"
    done < <(modprobe -S "$k" --show-depends "$m" | awk '$1 == "insmod" { print $2 }')
done
cat >"$w/init/init" <<I
#!/bin/sh
b=/bin/busybox
\$b mount -t proc p /proc; \$b mount -t sysfs s /sys; \$b mount -t devtmpfs d /dev
for m in $mods; do \$b insmod /m/\$m; done
\$b mount -t 9p -o ro,trans=virtio,version=9p2000.L,msize=512000,cache=loose root /ro
\$b mount -t tmpfs t /up; \$b mkdir /up/u /up/w
\$b mount -t overlay -o lowerdir=/ro,upperdir=/up/u,workdir=/up/w o /new
\$b mount --move /dev /new/dev; \$b mount --move /proc /new/proc; \$b mount --move /sys /new/sys
exec \$b switch_root /new /bin/bash $here/first.sh $what $bin $user
I
chmod +x "$w/init/init"
(cd "$w/init" && find . | cpio -o -H newc 2>/dev/null | gzip -1) >"$w/initrd"
sudo install -m 0644 -o "$(id -u)" "/boot/vmlinuz-$k" "$w/vmlinuz"

# Two drives that start a machine, with BIOS and with UEFI, and what starts writes in the drive that it came from: with BIOS,
# its first sector over the second; with UEFI, what a small GRUB notes in a file. The second partition is for the node.
for i in one two card state; do rm -f "$w/$i.img"; truncate -s 128M "$w/$i.img"; done
truncate -s 8G "$w/state.img"
rm -rf "$w/esp"; mkdir -p "$w/esp/EFI/BOOT"
grub-editenv "$w/esp/note" create
# Without saying which drive: it is the one that it came from.
printf '%s\n' 'set started=uefi' 'save_env --file /note started' >"$w/grub.cfg"
grub-mkimage -O x86_64-efi -p /EFI/BOOT -c "$w/grub.cfg" -o "$w/esp/EFI/BOOT/BOOTX64.EFI" fat part_msdos loadenv
rm -f "$w/esp.img"; truncate -s 40M "$w/esp.img"; mkfs.vfat -F 16 "$w/esp.img" >/dev/null
MTOOLS_SKIP_CHECK=1 mcopy -s -i "$w/esp.img" "$w/esp/EFI" "$w/esp/note" ::
for i in one card; do
    printf '%s\n' 2048,81920,ef 100000,100000,83 | sfdisk -q "$w/$i.img"
    dd if="$w/esp.img" of="$w/$i.img" bs=1M seek=1 conv=notrunc status=none
done
python3 - "$w/one.img" "$w/card.img" <<'P'
import sys
code = bytes.fromhex("b80103bb007cb90200b600cd13ebfe")
for name in sys.argv[1:]:
    with open(name, "r+b") as f:
        f.write(code)
P

# The same system for the disk of a machine: node.py imports it.
rm -f "$w/ask/own.img"; truncate -s 48M "$w/ask/own.img"
dd if="$w/one.img" of="$w/ask/own.img" bs=1M count=48 conv=notrunc,sparse status=none
# Without the second partition, which is not in it.
dd if=/dev/zero of="$w/ask/own.img" bs=1 seek=462 count=16 conv=notrunc status=none

# Whoever plugs and unplugs, from outside. It also looks at the drives, and says in the folder when one was written by what
# started from it: nobody else writes there, and the node does not have the drive while a machine does.
python3 - "$w" <<'P' &
import os, socket, sys, time
w = sys.argv[1]
def read(name, at, n):
    with open(f"{w}/{name}.img", "rb") as f:
        f.seek(at)
        return f.read(n)
def note_in(all):
    # GRUB has the same words in its program, but not at the start of a sector and filled with these up to the end.
    return next(at for at in range(0, len(all), 512) if all.startswith(b"# GRUB Environment Block\n", at) and all[at:at + 1024].endswith(b"#" * 64))
note = {name: note_in(read(name, 0, 48 << 20)) for name in ("one", "card")}
found = {
    "bios": lambda name: read(name, 0, 512) == read(name, 512, 512),
    "uefi": lambda name: b"\nstarted=uefi\n" in read(name, note[name], 1024),
}
while True:
    time.sleep(0.1)
    for how, look in found.items():
        for name in note:
            if not os.path.exists(f"{w}/ask/{how}-{name}") and look(name):
                open(f"{w}/ask/{how}-{name}", "w").close()
    if os.path.exists(f"{w}/ask/end"):
        break
    if os.path.exists(f"{w}/ask/do"):
        s = socket.socket(socket.AF_UNIX); s.connect(f"{w}/monitor"); time.sleep(0.2)
        s.sendall(open(f"{w}/ask/do").read().encode() + b"\n"); time.sleep(0.3)
        s.close(); os.unlink(f"{w}/ask/do")
P
other=$!
# The one of the units is restarted by itself in the middle, and what Oxhive keeps stays in a drive.
once=-no-reboot; [ "$what" = units ] && once=
timeout 2100 qemu-system-x86_64 -name devices-trial -machine q35,accel=kvm,kernel-irqchip=split -device intel-iommu,intremap=on,caching-mode=on -cpu host -smp 3 -m 3072 -display none -nodefaults $once \
    -kernel "$w/vmlinuz" -initrd "$w/initrd" -append "console=ttyS0 quiet panic=-1 intel_iommu=on devices-trial" -serial stdio -monitor "unix:$w/monitor,server=on,wait=off" \
    -drive "if=virtio,format=raw,file=$w/state.img" \
    -virtfs local,path=/,mount_tag=root,security_model=none,readonly=on,multidevs=remap -virtfs "local,path=$w/ask,mount_tag=ask,security_model=none" \
    -device pcie-root-port,id=r1,chassis=1,slot=1 -device e1000e,id=net,bus=r1,addr=0.0,multifunction=on -device e1000e,bus=r1,addr=0.1 \
    -blockdev "driver=raw,node-name=card,file.driver=file,file.filename=$w/card.img" -device pcie-root-port,id=r2,chassis=2,slot=2 -device nvme,bus=r2,drive=card,serial=NV1 \
    -device qemu-xhci,id=x -device usb-kbd,bus=x.0,port=3 \
    -blockdev "driver=raw,node-name=one,file.driver=file,file.filename=$w/one.img" -device usb-storage,id=one,bus=x.0,port=2,drive=one,serial=OX1234,removable=on \
    -blockdev "driver=raw,node-name=two,file.driver=file,file.filename=$w/two.img" -device usb-storage,id=two,bus=x.0,port=1,drive=two,serial=OX5678,removable=on | tee "$w/out" | sed '/^ENDED/q' || true
touch "$w/ask/end"; wait "$other"
grep -q "^ENDED" "$w/out" || { echo "BROKE the node did not get to the end"; exit 2; }
! grep -q "^FAIL" "$w/out" || exit 1
grep -q "^ENDED 0" "$w/out" || { echo "BROKE the trial itself ended badly"; exit 2; }
