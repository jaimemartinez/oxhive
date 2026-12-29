#!/usr/bin/env bash
# Makes the image that installs a node, from the packages of Debian as they were on a day and our .deb.
# All is free software but the four packages of firmware below.
# It changes the system where it runs, so it only does it in a container that is thrown away after.
#
#   docker run --rm --privileged -v "$PWD:/src" -w /src debian:13 \
#       packaging/iso/build.sh --deb target/deb/oxhive_0.1.0_amd64.deb --installer target/release/oxhive-installer --qemu target/qemu --out target/iso --day 20261220T000000Z --home https://example.com/oxhive
#
# target/qemu is what packaging/qemu/server/build.sh leaves.
# It leaves the image, its SHA-256 and the list of the packages with their sources (packages.tsv).
# packaging/iso/sources.sh gathers the sources of that list.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
deb='' installer='' qemu='' out='' day='' home=''
while [ $# -gt 0 ]; do
    [ $# -ge 2 ] || { echo "$1 needs a value" >&2; exit 2; }
    case $1 in
        --deb) deb=$(realpath "$2") ;;
        --installer) installer=$(realpath "$2") ;;
        --qemu) qemu=$(realpath "$2") ;;
        --out) out=$(realpath -m "$2") ;;
        --day) day=$2 ;;
        # Where our problems are reported, never to Debian.
        --home) home=$2 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
    shift 2
done
[ -f "$deb" ] && [ -x "$installer" ] && [ -f "$qemu/SHA256SUMS" ] && [ -n "$out" ] || { echo "--deb, --installer, --qemu and --out are needed" >&2; exit 2; }
[[ $home =~ ^https://[A-Za-z0-9./_-]+$ ]] || { echo "--home is needed: the address of the project" >&2; exit 2; }
[[ $day =~ ^20[0-9]{6}T[0-9]{6}Z$ ]] || { echo "--day is needed, such as 20261220T000000Z" >&2; exit 2; }
[ -e /.dockerenv ] && [ "$(id -u)" = 0 ] && grep -q '^VERSION_CODENAME=trixie$' /etc/os-release || { echo "it only runs as root in a container of Debian 13: see the beginning of this file" >&2; exit 1; }
export LC_ALL=C.UTF-8 TZ=UTC DEBIAN_FRONTEND=noninteractive
SOURCE_DATE_EPOCH=$(date -ud "${day:0:8} ${day:9:2}:${day:11:2}:${day:13:2}" +%s)
export SOURCE_DATE_EPOCH
umask 022

# Always the same day of the archive, whose signature is checked with the keys that Debian brings.
keys=/usr/share/keyrings/debian-archive-keyring.gpg
at=https://snapshot.debian.org/archive
cat >/tmp/day.list <<EOF
deb [signed-by=$keys check-valid-until=no] $at/debian/$day trixie main non-free-firmware
deb [signed-by=$keys check-valid-until=no] $at/debian/$day trixie-updates main non-free-firmware
deb [signed-by=$keys check-valid-until=no] $at/debian-security/$day trixie-security main non-free-firmware
EOF
# The certificates come first: a new container does not have them.
apt-get -qq update && apt-get -qq install -y --no-install-recommends ca-certificates debian-archive-keyring >/dev/null
find /etc/apt/sources.list.d -type f -delete
cp /tmp/day.list /etc/apt/sources.list
printf 'Acquire::Retries "8";\n' >/etc/apt/apt.conf.d/80build
apt-get -qq update
apt-get -qq install -y --allow-downgrades --no-install-recommends mmdebstrap squashfs-tools xorriso mtools dosfstools grub-common grub-pc-bin python3 >/dev/null

# Not free: only these, whose licences were read one by one and let them be given out unchanged. docs/ISO.md says more.
firmware=(firmware-bnx2 firmware-bnx2x firmware-qlogic firmware-realtek)
# Nor can any other come by an update.
cat >/tmp/firmware.pref <<EOF
# Of what is not free, only this firmware of network and storage cards. More: add its name here.
Package: *
Pin: release c=non-free-firmware
Pin-Priority: -1

Package: ${firmware[*]}
Pin: release c=non-free-firmware
Pin-Priority: 500
EOF

. "$here/checks.sh"
. "$here/../qemu/server/install.sh"
work=$(mktemp -d)
root=$work/root iso=$work/iso id=live-$(cat "$deb" "$installer" "$qemu/SHA256SUMS" /tmp/day.list "$here"/*.py "$here"/build.sh "$here"/checks.sh "$here"/left-out.cfg | sha256sum | cut -c1-12)
mkdir -p "$iso/$id" "$iso/boot/grub" "$out"
# In MB. Whoever makes it larger has to say why, and change it here and in docs/ISO.md.
most=330

# Only of "main". Whoever adds one here has to look at its licence, and at whether its source can be had.
packages=(
    linux-image-amd64 initramfs-tools live-boot live-boot-initramfs-tools zstd
    systemd-sysv systemd-resolved systemd-timesyncd dbus udev kmod libpam-systemd login passwd
    grub-common grub2-common grub-pc-bin grub-efi-amd64-bin grub-efi-amd64-signed shim-signed efibootmgr
    lvm2 thin-provisioning-tools mdadm dosfstools e2fsprogs gdisk parted fdisk squashfs-tools
    iproute2 nftables iputils-ping openssh-server ca-certificates openssl
    kbd console-setup keyboard-configuration whiptail python3 less nano pciutils apparmor
    adduser init-system-helpers debconf debian-archive-keyring ucf gettext-base
    qemu-system-x86 qemu-utils ovmf swtpm smartmontools tzdata
    # To copy a drive that is failing, from the console that repairs a node: it reads first what can be read.
    gddrescue
    # Containers, which come off: the page turns them on, and a node installs nothing by itself.
    runc xz-utils
    # The fixes of Debian install themselves: updates.conf says which.
    unattended-upgrades
    # systemd loads them to use the TPM of the node. Without them it does not open its encrypted disks by itself.
    libtss2-esys-3.0.2-0t64 libtss2-mu-4.0.1-0t64 libtss2-rc0t64 libtss2-tcti-device0t64
    "${firmware[@]}"
)
# From the first package on, dpkg leaves out what the node does without. The list stays in the node.
mmdebstrap --mode=root --variant=apt --include="$(IFS=,; echo "${packages[*]}")" \
    --aptopt='APT::Install-Recommends "false"' --aptopt='Acquire::Retries "8"' --aptopt='Acquire::Check-Valid-Until "false"' \
    --dpkgopt="$here/left-out.cfg" \
    trixie "$root" /tmp/day.list

# What was mounted to install is not of the image.
gone() {
    awk -v r="$root/" 'index($5, r) == 1 { print $5 }' /proc/self/mountinfo | sort -r | while read -r m; do umount -l "$m"; done
}
gone
# Those options were for building. On a node they would hide that the lists of packages are old.
rm -f "$root/etc/apt/apt.conf.d/99mmdebstrap" "$root/etc/dpkg/dpkg.cfg.d/99mmdebstrap"
install -D -m 0644 "$here/left-out.cfg" "$root/etc/dpkg/dpkg.cfg.d/oxhive"
cp /tmp/firmware.pref "$root/etc/apt/preferences.d/oxhive-firmware"

# systemd-resolved leaves a link to what only exists when it runs.
rm -f "${root:?}/etc/resolv.conf"
cp -L /etc/resolv.conf "$root/etc/resolv.conf"
cp "$deb" "$root/root/oxhive.deb"
mount --bind /proc "$root/proc"
# mmdebstrap deletes the lists when it ends. The same day, with its signatures checked again.
chroot "$root" apt-get -qq -o Acquire::Retries=8 update
own_qemu "$qemu"
chroot "$root" apt-get install -qy --no-install-recommends /root/oxhive.deb
rm "$root/root/oxhive.deb"
# Of the package of the letters of the installer, only two files are used.
mkdir "$root/root/pool"
chroot "$root" sh -c 'chmod 755 /root && chown _apt /root/pool && cd /root/pool && apt-get download -q -o Acquire::Retries=8 fonts-inter; e=$?; chmod 700 /root; exit $e'
for p in "$root"/root/pool/*.deb; do
    # Exactly the one of the signed index.
    f=root/pool/$(basename "$p")
    chroot "$root" apt-cache show "$(dpkg-deb -f "$p" Package)=$(dpkg-deb -f "$p" Version)" | grep -x "SHA256: $(sha256sum "$p" | cut -d' ' -f1)" >/dev/null || fail "$f is not the one of the index"
done
[ "$(ls "$root/root/pool" | wc -l)" = 1 ] || { echo "a package is missing" >&2; exit 1; }
mv "$root"/root/pool/fonts-inter_*.deb "$work/letters.deb"
rmdir "$root/root/pool"

# ---- What makes it an installer ----
install -D -m 0755 "$here/install.py" "$root/usr/lib/oxhive-install/install.py"
install -m 0644 "$here/repair.py" "$here/talk.py" "$here/spanish.py" "$here/zones.py" "$root/usr/lib/oxhive-install/"
install -m 0755 "$installer" "$root/usr/lib/oxhive-install/oxhive-installer"
dpkg-deb -x "$work/letters.deb" "$work/letters"
for f in regular=Regular strong=SemiBold; do
    one=$(find "$work/letters" -type f -name "Inter-${f#*=}.[ot]tf")
    if [ -f "$one" ]; then
        install -m 0644 "$one" "$root/usr/lib/oxhive-install/${f%%=*}"
    else
        fail "not exactly one file of letters ${f#*=}: $(find "$work/letters" -type f -name '*Inter*' | head -40 | xargs)"
    fi
done
install -m 0644 "$work/letters/usr/share/doc/fonts-inter/copyright" "$root/usr/lib/oxhive-install/letters.copyright"
cat >"$root/etc/systemd/system/oxhive-install.service" <<'EOF'
[Unit]
Description=Install Oxhive
ConditionKernelCommandLine=oxhive.install
After=systemd-user-sessions.service
Conflicts=getty@tty1.service
[Service]
Type=idle
Environment=TERM=linux HOME=/root LANG=C.UTF-8 PYTHONDONTWRITEBYTECODE=1
ExecStart=/usr/lib/oxhive-install/install.py
# If it stops, whoever is in front can look at why.
ExecStopPost=-/bin/sh -c '[ "$EXIT_STATUS" = 0 ] || exec /bin/bash -l'
TimeoutStopSec=infinity
StandardInput=tty-force
StandardOutput=tty
StandardError=tty
TTYPath=/dev/tty1
TTYReset=yes
TTYVHangup=yes
[Install]
WantedBy=multi-user.target
EOF
# Drives of others are neither put together nor turned on.
printf 'global {\n\tevent_activation = 0\n}\nactivation {\n\tauto_activation_volume_list = []\n}\n' >"$root/etc/lvm/lvmlocal.conf"
# Without a line that begins so, what starts first would get another file, that puts together all that it finds.
printf 'ARRAY <ignore> UUID=00000000:00000000:00000000:00000000\nAUTO -all\n' >"$root/etc/mdadm/mdadm.conf"
chroot "$root" systemctl enable -q oxhive-install.service systemd-networkd.service systemd-resolved.service systemd-timesyncd.service
chroot "$root" systemctl disable -q ssh.service oxhive-screen.service

# ---- What the node is like ----
mkdir -p "$root/etc/default/grub.d"
cat >"$root/etc/default/grub.d/oxhive.cfg" <<'EOF'
# What the kernel gets when it starts, and the seconds that the menu waits. The menu is made by oxhive-mirror, in each drive of the
# system, after each change of the kernel. If this is what changed: /usr/lib/oxhive/oxhive-mirror start
GRUB_TIMEOUT=3
GRUB_CMDLINE_LINUX_DEFAULT=""
GRUB_CMDLINE_LINUX="console=ttyS0,115200 console=tty0"
EOF
find "${root:?}/etc/apt/sources.list.d" -type f ! -name oxhive-qemu.sources -delete
cat >"$root/etc/apt/sources.list" <<'EOF'
# What is not free is only the firmware that /etc/apt/preferences.d/oxhive-firmware names.
deb http://deb.debian.org/debian trixie main non-free-firmware
deb http://deb.debian.org/debian trixie-updates main non-free-firmware
deb http://security.debian.org/debian-security trixie-security main non-free-firmware
EOF
# The same that the page writes when it is asked to, so that it can be changed there.
install -D -m 0644 "$here/updates.conf" "$root/etc/apt/apt.conf.d/99oxhive"
chroot "$root" systemctl enable -q apt-daily.timer apt-daily-upgrade.timer
# The mirror of the system has its own service, that compares it little by little and says what it finds. These would do it at full
# speed on a Sunday, and write to a mail that nobody has.
chroot "$root" systemctl mask -q mdmonitor.service mdmonitor-oneshot.timer mdcheck_start.timer mdcheck_continue.timer
# Not while this image is installing: what is installed is what is in it.
for t in apt-daily apt-daily-upgrade; do
    mkdir -p "$root/etc/systemd/system/$t.timer.d"
    printf '[Unit]\nConditionKernelCommandLine=!oxhive.install\n' >"$root/etc/systemd/system/$t.timer.d/oxhive.conf"
done
# A node answers the network at its page and nothing else. It asks the servers of names, and does not look for names of the local network.
install -D -m 0644 "$here/names.conf" "$root/etc/systemd/resolved.conf.d/10-oxhive.conf"
# The packages of NFS bring it, and it would answer everybody. NFS 4 does not use it. docs/STORAGE.md says what to do for NFS 3.
ln -sfn /dev/null "$root/etc/systemd/system/rpcbind.service"
ln -sfn /dev/null "$root/etc/systemd/system/rpcbind.socket"
printf '\\n  \\l\n\n' >"$root/etc/issue"
cat >"$root/etc/motd" <<'EOF'
Oxhive. The page of this node is the one to manage it; its address is on the console.
Based on Debian 13. Debian is a registered trademark of Software in the Public Interest, Inc.
Oxhive is not affiliated with or endorsed by Debian.
Without manuals: /etc/dpkg/dpkg.cfg.d/oxhive says what is left out, why, and how to have it.
EOF
# Its own name, also after an update of the package that brings the other one.
chroot "$root" dpkg-divert --quiet --local --rename --divert /etc/os-release.debian --add /etc/os-release
cat >"$root/etc/os-release" <<EOF
PRETTY_NAME="Oxhive (based on Debian 13)"
NAME="Oxhive"
ID=oxhive
ID_LIKE=debian
VERSION_ID="13"
VERSION_CODENAME=trixie
HOME_URL="$home"
SUPPORT_URL="$home/issues"
BUG_REPORT_URL="$home/issues"
EOF
printf 'Vendor: Oxhive\nVendor-URL: %s\nBugs: %s/issues\nParent: Debian\n' "$home" "$home" >"$root/etc/dpkg/origins/oxhive"
ln -sfn oxhive "$root/etc/dpkg/origins/default"
echo installer >"$root/etc/hostname"
printf '127.0.0.1 localhost installer\n' >"$root/etc/hosts"

# What came before dpkg had the list.
python3 -B "$here/thin.py" apply "$root"
kernel=$(cd "$root/boot" && ls -v vmlinuz-* | tail -1)
version=${kernel#vmlinuz-}
chroot "$root" depmod "$version"
chroot "$root" update-initramfs -u -k all
umount "$root/proc"
gone
ln -sf /run/systemd/resolve/stub-resolv.conf "$root/etc/resolv.conf"
# Its package keeps the one that there was: that of the computer that builds.
rm -f "${root:?}/etc/.resolv.conf.systemd-resolved.bak"

# ---- Nothing that two nodes would share, and no password ----
rm -f "${root:?}"/etc/ssh/ssh_host_* "${root:?}/var/lib/systemd/random-seed" "${root:?}/var/lib/dbus/machine-id"
: >"$root/etc/machine-id"
for d in var/lib/oxhive var/log var/cache var/lib/apt/lists; do
    [ ! -d "$root/$d" ] || find "${root:?}/$d" -type f ! -path '*/debconf/*.dat' -delete
done
mkdir -p "$root/var/cache/apt/archives/partial" "$root/var/log/journal"
chroot "$root" passwd -lq root
find "${root:?}/run" "${root:?}/tmp" -mindepth 1 -delete

# ---- The list of what goes in it ----
row='${Package}\t${Version}\t${Architecture}\t${source:Package}\t${source:Version}\n'
{
    chroot "$root" dpkg-query -W -f "$row"
    dpkg-deb -W --showformat "$row" "$work/letters.deb"
} | LC_ALL=C sort -u >"$work/list"
{ printf 'package\tversion\tarchitecture\tsource\tsource version\n'; cat "$work/list"; } >"$out/packages.tsv"
# Some have the code of others inside, and their licence asks for that source too.
chroot "$root" dpkg-query -W -f '${Package}\t${Built-Using}\t${Static-Built-Using}\n' | awk -F'\t' '$2 $3 != ""' >"$out/built-using.tsv"
cp "$out/packages.tsv" "$iso/packages.tsv"
mkdir -p "$root/usr/share/doc/oxhive-image"
{
    printf 'Oxhive, an image that installs a node. Based on Debian 13.\nDebian is a registered trademark of Software in the Public Interest, Inc.\nOxhive is not affiliated with or endorsed by Debian.\n\n'
    printf 'Not all of it is free software. These packages are firmware, programs that run inside some network and storage\ncards, given by their makers without their source. They are here because without them those cards do not work\nand the server could not be installed. Each file is as its maker gave it; those for sound, wireless and Bluetooth are\nleft out:\n\n'
    chroot "$root" dpkg-query -W -f '  ${Package} ${Version}\n' "${firmware[@]}"
    printf '\nThe licence of every package is in /usr/share/doc/NAME/copyright. packages.tsv has all of them with their source.\n'
} >"$iso/README.txt"
cp "$iso/README.txt" "$iso/packages.tsv" "$root/usr/share/doc/oxhive-image/"
look

# Only once: the installer copies them from here to the node.
mkdir "$iso/$id/boot"
mv "$root/boot/$kernel" "$root/boot/initrd.img-$version" "$iso/$id/boot/"
more=$(find "$root/boot" -name 'vmlinuz*' -o -name 'initrd*')
[ -z "$more" ] || fail "more than one kernel: $more"
find "$root" -xdev -newermt "@$SOURCE_DATE_EPOCH" -print0 | xargs -0r touch -hd "@$SOURCE_DATE_EPOCH"
mksquashfs "$root" "$iso/$id/filesystem.squashfs" -noappend -quiet -no-progress -comp zstd -Xcompression-level 19 -b 1M
look packed

# So that the installer knows how much there is to copy. Not with `du`: it depends on the file system of who builds.
find "$root" -xdev -type f -printf '%i %s\n' | sort -u | awk '{ n += int(($2 + 4095) / 4096) * 4096 } END { printf "%d\n", n }' >"$iso/$id/size"

# ---- Starting ----
hidden="systemd.mask=oxhive.service systemd.mask=oxhive-keeper.service systemd.mask=oxhive-machines.service systemd.mask=oxhive-mirror.service systemd.mask=oxhive-node.service systemd.mask=oxhive-seal.service systemd.mask=oxhive-devices.socket systemd.mask=oxhive-shares.service systemd.mask=oxhive-trace.socket systemd.mask=oxhive-update.service"
# Nobody has a password here: a question for one by the serial port could not be answered.
hidden+=" systemd.mask=serial-getty@ttyS0.service"
line="boot=live live-media-path=/$id oxhive.install noeject raid=noautodetect $hidden console=ttyS0,115200 console=tty0"
cat >"$iso/boot/grub/grub.cfg" <<EOF
if serial --unit=0 --speed=115200; then
    terminal_input --append serial
    terminal_output --append serial
fi
set timeout=5
set default=0
menuentry "Install Oxhive" {
    linux /$id/boot/$kernel $line
    initrd /$id/boot/initrd.img-$version
}
menuentry "Install Oxhive (in text)" {
    linux /$id/boot/$kernel $line oxhive.text
    initrd /$id/boot/initrd.img-$version
}
menuentry "Install Oxhive (in text, by the serial port)" {
    linux /$id/boot/$kernel $line oxhive.serial
    initrd /$id/boot/initrd.img-$version
}
menuentry "Install Oxhive (simple graphics, if the screen stays black)" {
    linux /$id/boot/$kernel $line nomodeset
    initrd /$id/boot/initrd.img-$version
}
menuentry "Repair a node that does not start" {
    linux /$id/boot/$kernel $line oxhive.repair
    initrd /$id/boot/initrd.img-$version
}
menuentry "Repair a node that does not start (by the serial port)" {
    linux /$id/boot/$kernel $line oxhive.repair oxhive.serial
    initrd /$id/boot/initrd.img-$version
}
EOF
# The loader starts knowing nothing of where it is: it looks for the folder that only this image has.
printf 'search --no-floppy --set=root --file /%s/filesystem.squashfs\nset prefix=($root)/boot/grub\nconfigfile $prefix/grub.cfg\n' "$id" >"$work/early.cfg"
# When it reads the menu it does not know yet the list of commands that it can load: those of the menu go inside.
grub-mkimage -O i386-pc-eltorito -p /boot/grub -c "$work/early.cfg" -o "$iso/boot/grub/bios.img" \
    biosdisk iso9660 part_gpt part_msdos fat normal configfile linux search search_fs_file test echo ls serial terminal terminfo
mkdir -p "$iso/boot/grub/i386-pc"
cp /usr/lib/grub/i386-pc/*.mod /usr/lib/grub/i386-pc/*.lst "$iso/boot/grub/i386-pc/"
# Signed by Microsoft and by Debian, and not touched.
truncate -s 12M "$work/efi.img"
mkfs.vfat -i 4F584856 --invariant -n OXHIVE-UEFI "$work/efi.img" >/dev/null
mmd -i "$work/efi.img" ::/EFI ::/EFI/BOOT ::/EFI/debian ::/boot ::/boot/grub
put() {
    cp "$1" "$work/one"
    touch -d "@$SOURCE_DATE_EPOCH" "$work/one"
    mcopy -m -i "$work/efi.img" "$work/one" "::$2"
}
put "$root/usr/lib/shim/shimx64.efi.signed" /EFI/BOOT/BOOTX64.EFI
put "$root/usr/lib/shim/mmx64.efi.signed" /EFI/BOOT/mmx64.efi
put "$root/usr/lib/grub/x86_64-efi-signed/gcdx64.efi.signed" /EFI/BOOT/grubx64.efi
put "$work/early.cfg" /EFI/debian/grub.cfg
put "$work/early.cfg" /boot/grub/grub.cfg
python3 -B "$here/fatdates.py" "$work/efi.img" "$SOURCE_DATE_EPOCH"
touch -d "@$SOURCE_DATE_EPOCH" "$work/efi.img"

find "$iso" -print0 | xargs -0 touch -hd "@$SOURCE_DATE_EPOCH"
# To find what changes, if two computers do not make the same image. The initrd also by its files.
mkdir "$work/early" "$work/package"
cp "$iso/$id/boot/initrd.img-$version" "$root/tmp/initrd"
chroot "$root" sh -c 'unmkinitramfs /tmp/initrd /tmp/early' && mv "$root/tmp/early" "$work/early/files"
rm "$root/tmp/initrd"
found=$(find "$work/early/files" -path '*/etc/mdadm/mdadm.conf')
[ -n "$found" ] && grep -qx 'AUTO -all' "$found" || { echo "what the image starts first would put together the mirrors of others" >&2; exit 1; }
touch -d "@$SOURCE_DATE_EPOCH" "$root/tmp"
mv "$work/efi.img" "$work/package/efi.img"
"$here/contents.py" "system=$root" "initrd=$work/early" "image=$iso" "outside=$work/package" | sed "s/$id/live/g" >"$out/contents.tsv"
mv "$work/package/efi.img" "$work/efi.img"
name=oxhive-$(dpkg-deb -f "$deb" Version)-amd64.iso
xorriso -as mkisofs -quiet -r -V OXHIVE_INSTALL -J -joliet-long -iso-level 3 -o "$out/$name" \
    --modification-date="$(date -ud "@$SOURCE_DATE_EPOCH" +%Y%m%d%H%M%S00)" \
    --grub2-mbr /usr/lib/grub/i386-pc/boot_hybrid.img -partition_offset 16 --mbr-force-bootable \
    -append_partition 2 0xef "$work/efi.img" -appended_part_as_gpt \
    -c /boot/boot.cat -b /boot/grub/bios.img -no-emul-boot -boot-load-size 4 -boot-info-table --grub2-boot-info \
    -eltorito-alt-boot -e '--interval:appended_partition_2:all::' -no-emul-boot "$iso"
look light
# For weights.tsv, when the limit changes.
(cd "$iso/$id" && stat -c "part %s %n" filesystem.squashfs boot/initrd.img-* boot/vmlinuz-*)
if ! verdict; then
    rm "$out/$name"
    exit 1
fi
(cd "$out" && sha256sum "$name" packages.tsv >SHA256SUMS && cat SHA256SUMS && ls -l "$name")
