#!/bin/bash
# Two discs whose first program is signed only with the certificates of Secure Boot of 2023, for secure_boot.py. In Debian 13, as root:
#
#   packaging/trial/secure-discs.sh FOLDER
#
# linux23.iso is the installer of Debian without the signature of 2011. If it starts with Secure Boot on, and sees the certificates of
# 2023, it switches the machine off. win23.iso is the evaluation copy of Windows 11 with the start files that it brings for 2023, and
# without what it installs: whoever makes it accepts the licence of Microsoft.
set -u
cd "$1"
export DEBIAN_FRONTEND=noninteractive
apt-get update -q >/dev/null
apt-get install -qy --no-install-recommends sbsigntool curl ca-certificates xorriso genisoimage mtools busybox-static cpio wimtools rsync >/dev/null

linux_disc() {
  [ -f deb.iso ] || { u=$(curl -sfL https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/ | grep -o 'debian-13[^"<>]*-netinst.iso' | head -1); curl -sfLo deb.iso https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/$u; echo "$u"; }
  mkdir -p l; for f in /boot/grub/efi.img /boot/grub/grub.cfg /install.amd/vmlinuz /install.amd/initrd.gz; do xorriso -osirrox on -indev deb.iso -extract $f l/$(basename $f) 2>/dev/null; done; chmod -R u+w l
  mdir -/ -b -i l/efi.img ::
  mcopy -n -i l/efi.img ::/efi/boot/bootx64.efi l/shim.efi; echo "--- shim of the disc"; sbverify --list l/shim.efi 2>&1 | grep -A1 'signature\b.*[0-9]\|issuers'
  cp l/shim.efi l/new.efi; sbattach --signum 1 --remove l/new.efi || sbattach --remove l/new.efi; echo "--- shim changed"; sbverify --list l/new.efi 2>&1 | grep -A1 issuers
  mcopy -o -i l/efi.img l/new.efi ::/efi/boot/bootx64.efi
  mkdir -p l/i; cat > l/i/init <<'I'
#!/bin/sh
mount -t proc p /proc; mount -t sysfs s /sys; mount -t devtmpfs d /dev
exec >/dev/tty0 2>&1
dmesg | grep -q 'Secure boot enabled' && dmesg | grep -q 'Microsoft UEFI CA 2023' && echo o >/proc/sysrq-trigger
echo "started, but not as it should"; sleep 1000
I
  chmod +x l/i/init; mkdir -p l/i/{proc,sys,dev,bin}; cp /bin/busybox l/i/bin/; for a in sh mount echo dmesg grep sleep; do ln -sf busybox l/i/bin/$a; done
  (cd l/i; find . | cpio -o -H newc --quiet | gzip) > l/initrd
  printf 'serial --unit=0\nterminal_output console serial\nset timeout=0\nlinux /install.amd/vmlinuz rdinit=/init\ninitrd /try.gz\nboot\n' > l/grub.cfg
  rm -f linux23.iso; xorriso -indev deb.iso -outdev linux23.iso -boot_image any replay -map l/grub.cfg /boot/grub/grub.cfg -map l/initrd /try.gz -map l/efi.img /boot/grub/efi.img 2>&1 | tail -2
}

windows_disc() {
  mkdir -p m wd ex; mount -o loop,ro win.iso m; rsync -a --exclude 'sources/install.*' --exclude support m/ wd/; chmod -R u+w wd
  wimextract wd/sources/boot.wim 2 /Windows/Boot --dest-dir=ex >/dev/null 2>&1; find ex -iname '*_EX*' | grep -iv font | head -60
  B=$(find ex -ipath '*EFI_EX/bootmgfw_EX.efi'); G=$(find ex -ipath '*EFI_EX/bootmgr_EX.efi'); D=$(find ex -iname 'efisys_noprompt_EX.bin' | head -1); [ -n "$D" ] || D=$(find ex -iname 'efisys_EX.bin' | head -1)
  cp "$B" wd/efi/boot/bootx64.efi; [ -n "$G" ] && cp "$G" wd/bootmgr.efi; cp "$D" wd/efi/try.bin
  for f in ex/Boot/Fonts_EX/*; do cp "$f" "wd/efi/microsoft/boot/fonts/$(basename "$f" | sed 's/_EX//')"; done
  mdir -/ -b -i wd/efi/try.bin ::; mcopy -n -i wd/efi/try.bin ::/efi/boot/bootx64.efi b.efi && { echo "--- first program of the disc"; sbverify --list b.efi 2>&1 | grep issuer:; }
  genisoimage -quiet -udf -iso-level 4 -allow-limited-size -V TRY -b efi/try.bin -no-emul-boot -eltorito-platform efi -o win23.iso wd 2>&1 | tail -3 || true
  [ -s win23.iso ] || xorriso -as mkisofs -iso-level 3 -V TRY -e efi/try.bin -no-emul-boot -o win23.iso wd; ls -l win23.iso; umount m
}

linux_disc
curl -sfLo win.iso 'https://go.microsoft.com/fwlink/p/?LinkID=2289031&clcid=0x409&culture=en-us&country=US'
windows_disc
rm -rf l m wd ex b.efi deb.iso win.iso
ls -l linux23.iso win23.iso
