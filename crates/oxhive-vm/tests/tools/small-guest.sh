#!/bin/bash
# Builds a disc with a Linux that has only a shell, on port 7000 of its first network card.
#   small-guest.sh KERNEL MODULE... OUTPUT.iso
# The modules are loaded in that order (libahci, ahci, virtio_mem, if the kernel does not have them inside).
# It needs busybox (static), eject, flock, cpio, grub-pc-bin and genisoimage. It downloads nothing.
set -euo pipefail
kernel=$1 out=${*: -1} modules=("${@:2:$#-2}")
dir=$(mktemp -d); trap 'rm -rf "$dir"' EXIT
root=$dir/root disc=$dir/disc
mkdir -p "$root"/{bin,proc,sys,dev,mnt,modules} "$disc"
cp "$(command -v busybox)" "$root/bin/busybox"
# The only ones that can lock the disc, and a file. With their libraries.
for p in eject flock; do
  cp "$(command -v $p)" "$root/bin/$p"
  ldd "$(command -v $p)" | grep -o '/[^ ]*' | while read -r l; do mkdir -p "$root$(dirname "$l")"; cp -L "$l" "$root$l"; done
done
n=0; for m in "${modules[@]}"; do cp "$m" "$root/modules/$((n++)).ko"; done
cat > "$root/init" <<'X'
#!/bin/busybox sh
/bin/busybox --install -s /bin
export PATH=/bin
mount -t proc p /proc; mount -t sysfs s /sys; mount -t devtmpfs d /dev
for m in $(ls /modules | sort -n); do insmod /modules/$m; done
ip link set lo up; ip link set eth0 up; ip addr add 10.0.2.15/24 dev eth0; ip route add default via 10.0.2.2
while :; do nc -ll -p 7000 -e /bin/sh; sleep 1; done
X
chmod +x "$root/init"
(cd "$root" && find . | cpio -o -H newc --quiet | gzip) > "$disc/initrd"
cp "$kernel" "$disc/vmlinuz"
cat > "$dir/grub.cfg" <<'X'
linux /vmlinuz quiet memhp_default_state=online panic=1
initrd /initrd
boot
X
grub-mkimage -O i386-pc -p / -c "$dir/grub.cfg" -o "$dir/core.img" biosdisk iso9660 linux
cat /usr/lib/grub/i386-pc/cdboot.img "$dir/core.img" > "$disc/boot.img"
genisoimage -quiet -R -b boot.img -no-emul-boot -boot-load-size 4 -boot-info-table -o "$out" "$disc"
