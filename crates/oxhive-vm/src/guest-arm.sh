#!/bin/sh
# From Oxhive: makes of a new Debian or Ubuntu for Intel and AMD the same system for ARM, which keeps a kernel of the node's
# own kind. Each program for ARM is translated by itself, inside this machine; drives, network and memory are not.
# It runs once, in the first start, and the machine restarts. Everything comes from the packages of the distribution, and apt
# checks their signatures. The only new part is a package of its own, oxhive-arm-boot: how that kernel starts such a system.
# cloud-init runs it at each start: it begins again if it was cut, and at the end it cleans up and goes away.
set -eu
arm=ARCH # arm64 or armhf
compiler=NO # yes: with the compilers of guest-arm-compiler.sh
export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8 PATH=/usr/local/sbin:/usr/sbin:/usr/bin:/sbin:/bin
new=/oxhive-new old=/oxhive-old
say() { echo "oxhive-arm: $*"; echo "oxhive-arm: $*" >/dev/console 2>/dev/null || true; }

# What translates programs, from the disc of Oxhive if it brings a faster one than that of the distribution. It counts from the next start.
faster() {
    at=$(mktemp -d) into=$1/usr/lib/oxhive-arm
    if mount -r LABEL=cidata "$at" 2>/dev/null; then
        [ ! -s "$at/programs.tgz" ] || { mkdir "$at.new" && tar -xzf "$at/programs.tgz" -C "$at.new"; } || rm -rf "$at.new"
        umount "$at"
    fi
    rmdir "$at"
    [ ! -d "$at.new" ] || for f in qemu-aarch64 qemu-arm made-from; do
        cmp -s "$at.new/$f" "$into/$f" || { cp "$at.new/$f" "$into/$f.new" && mv "$into/$f.new" "$into/$f"; }
    done
    rm -rf "$at.new"
    # A later correction of the distribution goes before being fast.
    its=$(dpkg-query --admindir="$1/var/lib/dpkg" -W -f '${Version}\n' qemu-user qemu-user-static 2>/dev/null | head -1)
    [ ! -e "$into/made-from" ] || dpkg --compare-versions "$(cat "$into/made-from")" ge "$its" || rm -f "$into/qemu-aarch64" "$into/qemu-arm" "$into/made-from"
}

if [ "$(dpkg --print-architecture)" = "$arm" ]; then
    if [ -d $old ]; then
        rm -rf $old $new /busybox-oxhive
        fstrim / 2>/dev/null || true
        say "this is Linux for ARM ($arm)"
    fi
    faster ""
    [ "$compiler" != yes ] || [ -e /usr/lib/oxhive-arm/asked ] || {
        say "bringing the compilers"
        oxhive-arm-compiler on || say "the compilers could not be brought: sudo oxhive-arm-compiler on tries again"
        touch /usr/lib/oxhive-arm/asked
    }
    exit 0
fi
trap 's=$?; [ $s = 0 ] || say "the system for ARM could not be made (code $s). The reason is in /var/log/cloud-init-output.log. It is tried again at the next start"' EXIT

. /etc/os-release
keys=/usr/share/keyrings
# Its official system for ARM, if there is one for that processor, or else its packages one by one, which takes four times longer.
case "$ID $arm" in
    "debian arm64") from=https://cloud.debian.org/images/cloud/$VERSION_CODENAME/latest file=debian-$VERSION_ID-generic-arm64.tar.xz sums=sha512 ;;
    ubuntu*) from=https://cloud-images.ubuntu.com/releases/$VERSION_ID/release file=ubuntu-$VERSION_ID-server-cloudimg-$arm-root.tar.xz sums=sha256 ;;
    debian*) from= ;;
    *) say "only Debian and Ubuntu can be made for ARM"; exit 1 ;;
esac
case $ID in debian) kernel=linux-image-amd64 ;; *) kernel=linux-image-virtual ;; esac
for d in boot proc sys dev run usr/bin/mandb; do umount -R $new/$d 2>/dev/null || true; done
rm -rf $new /oxhive-down
get() { apt-get -q -o DPkg::Lock::Timeout=600 -o Acquire::Retries=5 "$@"; }
get update
# Who translates while it is made. `arch-test` tells the others that it does.
get install -y --no-install-recommends arch-test qemu-user-static busybox-static xz-utils curl
# Where it is one package, it is the newer name.
qemu=qemu-user-static:amd64
[ ! -x /usr/bin/qemu-aarch64 ] || qemu=qemu-user:amd64
# What starts the system and looks after its devices is of the kernel's own kind: it asks the kernel for things that cannot be
# translated, such as the walls around each service. Whoever uses the machine meets the same commands.
# Those that bring modules, mount and set networks up are too.
first="systemd systemd-sysv udev systemd-resolved systemd-timesyncd kmod mount iproute2 iptables nftables"
# And those that change user by their file: a translator with the rights of another user would obey whoever calls it.
parts="$first sudo util-linux login passwd libpam-modules-bin uidmap"
# And what starts containers and stays with them: some of it runs itself again by a way that finds the translator instead. The rest of Podman goes on being for ARM, and Docker is all of the own kind.
boxes="crun runc conmon"
# Those of PAM, and who knows the name of this machine, are of both kinds: systemd opens the sessions of users with them, and so do the programs for ARM. kmod only asks for
# the two that open the modules of the kernel, and without them it finds no module that needs another.
both="$qemu busybox-static:amd64 liblzma5:amd64 libzstd1:amd64 libpam-modules:amd64 libpam-systemd:amd64 libpam-systemd libnss-myhostname:amd64 libnss-myhostname"
# Before its version 10, QEMU counts the signatures of pointers with a sum so costly that Ubuntu 24.04 for ARM of 64 bits, which signs in every function,
# is ten times slower. This asks for a cheap one, as the later ones do by themselves. The translator of 32 bits does not know these words and would not start.
cheap=
if [ $arm = arm64 ] && [ "$(qemu-aarch64-static --version | sed -n 's/.* version \([0-9]*\).*/\1/p')" -lt 10 ]; then cheap=QEMU_CPU=max,pauth-impdef=on; export "$cheap"; fi
own() { for p; do printf '%s:amd64 ' "$p"; done; }

if [ -n "$from" ]; then
    say "bringing $PRETTY_NAME for ARM ($arm)"
    mkdir -p $new /oxhive-down
    curl -fsSL --retry 5 --retry-all-errors -o "/oxhive-down/$file" "$from/$file"
    want=$(curl -fsSL --retry 5 --retry-all-errors "$from/$(echo $sums | tr a-z A-Z)SUMS" | tr -d '*' | awk -v f="$file" '$2 == f { print $1 }')
    [ -n "$want" ] && echo "$want  /oxhive-down/$file" | ${sums}sum -c - || { say "its sum is not the published one"; exit 1; }
    case $file in
        *-root.tar.xz) tar -xJf "/oxhive-down/$file" --numeric-owner --xattrs --xattrs-include='*' -C $new ;;
        *)
            tar -xJOf "/oxhive-down/$file" disk.raw | cp --sparse=always /dev/stdin /oxhive-down/disk
            at=$(sfdisk -l -o Start,Type /oxhive-down/disk | awk '/Linux root/ { print $1; exit }')
            mkdir /oxhive-down/m
            mount -o ro,loop,offset=$((at * 512)) /oxhive-down/disk /oxhive-down/m
            cp -a --sparse=always /oxhive-down/m/. $new/
            umount /oxhive-down/m ;;
    esac
    rm -rf /oxhive-down
    # Its kernel and what starts it go, and must not touch the menu of this one on their way out.
    rm -f $new/etc/kernel/postinst.d/zz-update-grub $new/etc/kernel/postrm.d/zz-update-grub $new/etc/kernel/postinst.d/initramfs-tools $new/etc/kernel/postrm.d/initramfs-tools
    if [ "$ID" = ubuntu ]; then
        # Its servers are others for each kind.
        rm -f $new/etc/apt/sources.list $new/etc/apt/sources.list.d/*
        for a in "$arm http://ports.ubuntu.com/ubuntu-ports" "amd64 http://archive.ubuntu.com/ubuntu"; do
            printf 'Types: deb\nURIs: %s\nSuites: %s %s-updates %s-security\nComponents: main universe restricted multiverse\nArchitectures: %s\nSigned-By: %s/ubuntu-archive-keyring.gpg\n\n' \
                "${a#* }" "$VERSION_CODENAME" "$VERSION_CODENAME" "$VERSION_CODENAME" "${a% *}" "$keys"
        done >$new/etc/apt/sources.list.d/ubuntu.sources
    fi
    chroot $new dpkg --add-architecture amd64
else
    say "bringing the packages of $PRETTY_NAME for ARM ($arm)"
    get install -y --no-install-recommends mmdebstrap
    usual="apt apt-utils bash-completion ca-certificates cloud-guest-utils cloud-init curl dbus dbus-user-session debian-archive-keyring e2fsprogs file gdisk
     iputils-ping less locales man-db nano netbase netplan.io openssh-server procps psmisc python3 qemu-guest-agent tzdata
     unattended-upgrades vim-tiny wget xz-utils zstd"
    for s in "debian $VERSION_CODENAME" "debian $VERSION_CODENAME-updates" "debian-security $VERSION_CODENAME-security"; do
        echo "deb [arch=$arm,amd64 signed-by=$keys/debian-archive-keyring.gpg] http://deb.debian.org/$s main"
    done | mmdebstrap --mode=root --architectures=$arm,amd64 --variant=apt --include="$(echo $both $(own $first) $usual | tr ' ' ,)" "$VERSION_CODENAME" $new -
fi

say "putting the kernel in it"
mount --bind /boot $new/boot
for d in proc sys dev; do mount --rbind /$d $new/$d; mount --make-rslave $new/$d; done
mount -t tmpfs -o mode=755 run $new/run
cp /etc/fstab $new/etc/fstab
mkdir -p $new/etc/cloud/cloud.cfg.d
for f in /etc/cloud/cloud.cfg.d/*.cfg; do [ -e "$new$f" ] || cp "$f" "$new$f"; done
echo 'apt: { preserve_sources_list: true }' >$new/etc/cloud/cloud.cfg.d/95-oxhive-arm.cfg
p=$new/oxhive-boot
mkdir -p $p/DEBIAN $p/usr/lib/oxhive-arm $p/etc/kernel/postinst.d $p/etc/kernel/postrm.d $p/etc/binfmt.d $p/etc/systemd/system/service.d $p/etc/systemd/system/systemd-binfmt.service.d
cat >$p/DEBIAN/control <<'EOF'
Package: oxhive-arm-boot
Version: 1
Architecture: all
Multi-Arch: foreign
Maintainer: Oxhive contributors <oxhive@localhost>
Depends: kmod, cpio, xz-utils, zstd
Protected: yes
Provides: linux-initramfs-tool
Conflicts: linux-initramfs-tool
Description: Starts a system for ARM with a kernel for Intel and AMD
 Makes the first files of each kernel, which tell it who translates programs for ARM, and
 the menu of the boot loader.
EOF
cat >$p/etc/systemd/system/service.d/oxhive-arm.conf <<'EOF'
# To translate is to write code in memory and run it, which some services refuse to themselves.
[Service]
MemoryDenyWriteExecute=no
EOF
cat >$p/etc/systemd/system/systemd-binfmt.service.d/oxhive-arm.conf <<'EOF'
# By itself it makes the kernel forget all of them for a moment when it starts, and for good when the system shuts down, and what
# starts then would not. This only adds those of other packages.
[Service]
ExecStart=
ExecStart=/usr/lib/oxhive-arm/others
ExecStop=
EOF
cat >$p/usr/lib/oxhive-arm/others <<'EOF'
#!/bin/busybox sh
for f in /usr/lib/binfmt.d/*.conf /etc/binfmt.d/*.conf; do
    [ ! -s "$f" ] || [ ! -s "/etc/binfmt.d/${f##*/}" -a -e "/etc/binfmt.d/${f##*/}" ] || /usr/lib/systemd/systemd-binfmt "$f"
done
EOF
# It is there since the first program, and the kernel forgets who translates when nobody has it mounted.
ln -s /dev/null $p/etc/systemd/system/proc-sys-fs-binfmt_misc.automount
# Sets the colours of the console with a call that is not translated.
ln -s /dev/null $p/etc/systemd/system/setvtrgb.service
# What who translates reads by itself when it begins, for the programs that AppArmor shuts in.
mkdir -p $p/etc/apparmor.d/abstractions/base.d
cat >$p/etc/apparmor.d/abstractions/base.d/oxhive-arm <<'EOF'
  @{PROC}/sys/vm/mmap_min_addr r,
  /{,usr/}bin/qemu-{arm,aarch64}{,-static} mr,
EOF
# The last rule wins, and those of the distribution would be it.
for q in aarch64 arm; do ln -s /dev/null $p/etc/binfmt.d/qemu-$q.conf; done
cat >$p/usr/lib/oxhive-arm/init <<'EOF'
#!/bin/busybox sh
# The first program: finds the drive, tells the kernel who translates programs for ARM, and hands over.
b=/bin/busybox
$b mount -t proc proc /proc; $b mount -t sysfs sys /sys; $b mount -t devtmpfs dev /dev
$b mount -t tmpfs -o mode=755,nosuid,nodev run /run; $b mkdir /run/binfmt.d
stop() { echo "oxhive-arm: $*"; echo "This is a small shell to look at it."; exec $b setsid $b cttyhack $b sh; }
while read -r m; do $b insmod "/modules/$m" 2>/dev/null; done </modules/order
root= rest= way=ro init=/sbin/init
for w in $($b cat /proc/cmdline); do
    case $w in root=*) root=${w#root=} ;; rw) way=rw ;; init=*) init=${w#init=} ;; single | emergency | rescue | [1-5] | -b) rest="$rest $w" ;; esac
done
n=0
until dev=$($b findfs "$root" 2>/dev/null) && [ -b "$dev" ]; do
    n=$((n + 1)); [ $n -lt 300 ] || stop "the drive $root is not here"
    $b usleep 100000
done
$b mount -o $way "$dev" /root || stop "$dev cannot be read"
$b mount -t binfmt_misc none /proc/sys/fs/binfmt_misc || stop "this kernel does not give programs for ARM to another"
# NAME CLASS MACHINE. The kernel keeps the translator open (F), so it is found from any folder and container. O: it is given the
# program open. P: it is told the name it was called by. Never C, which runs it as the user of the program's file: with a variable of
# QEMU anybody would be root.
give() {
    for q in /root/usr/lib/oxhive-arm/qemu-$1 /root/usr/bin/qemu-$1 /root/usr/bin/qemu-$1-static; do
        [ -x $q ] && $q --version >/dev/null 2>&1 || continue
        z='\x00\x00\x00\x00\x00\x00\x00\x00'
        f='\xff\xff\xff\xff\xff\xff\xff'
        rule=":oxhive-$1:M::\\x7fELF\\x0$2\\x01\\x01\\x00$z\\x02\\x00\\x$3\\x00:$f\\x00$f\\xff\\xfe\\xff\\xff\\xff:"
        echo "$rule$q:OPF" >/proc/sys/fs/binfmt_misc/register || continue
        # Whoever makes systemd forget all of them makes it read this next.
        echo "$rule${q#/root}:OPF" >>/run/binfmt.d/oxhive-arm.conf
        return 0
    done
    return 1
}
give aarch64 2 b7 && { [ -e /root/usr/lib/oxhive-arm/only-64 ] || give arm 1 28; } || stop "there is nothing to translate programs for ARM"
for d in dev proc sys run; do $b mount --move /$d /root/$d; done
exec $b switch_root /root "$init" $rest
EOF
cat >$p/usr/lib/oxhive-arm/make <<'EOF'
#!/bin/sh
# The first files of each kernel, and the menu that starts them.
set -eu
if [ -s /etc/oxhive-arm.conf ]; then
    . /etc/oxhive-arm.conf
else
    root=$(findmnt -no UUID -T /) boot=$(findmnt -no UUID -T /boot) at=/boot
    ! mountpoint -q /boot || at=
fi
menu=$(mktemp)
echo "# Made by /usr/lib/oxhive-arm/make each time a kernel comes or goes.
set timeout=1
search --no-floppy --fs-uuid --set=root $boot" >"$menu"
for k in $(ls /boot/vmlinuz-* | sort -Vr); do
    v=${k#/boot/vmlinuz-}
    [ -d "/usr/lib/modules/$v" ] || continue
    if [ "${1:-}" != menu ]; then
        t=$(mktemp -d)
        mkdir -p "$t/bin" "$t/proc" "$t/sys" "$t/dev" "$t/root" "$t/run" "$t/modules"
        cp "$(command -v busybox)" "$t/bin/busybox"
        install -m 755 /usr/lib/oxhive-arm/init "$t/init"
        for m in virtio_pci virtio_blk virtio_scsi sd_mod ahci ext4 binfmt_misc; do
            modprobe -S "$v" --show-depends "$m" 2>/dev/null | awk '$1 == "insmod" { print $2 }'
        done | awk '!seen[$0]++' >"$t/modules/from"
        while read -r f; do
            n=$(basename "$f"); n=${n%.xz}; n=${n%.zst}
            case $f in *.xz) xz -dc "$f" ;; *.zst) zstd -qdc "$f" ;; *) cat "$f" ;; esac >"$t/modules/$n"
            echo "$n" >>"$t/modules/order"
        done <"$t/modules/from"
        touch "$t/modules/order"
        (cd "$t" && find . | cpio -o -H newc --quiet) | gzip -1 >"/boot/initrd.img-$v.new"
        mv "/boot/initrd.img-$v.new" "/boot/initrd.img-$v"
        rm -rf "$t"
    fi
    echo "menuentry 'Linux $v, with programs for ARM' {
    linux $at/vmlinuz-$v root=UUID=$root ro console=tty0 console=ttyS0,115200
    initrd $at/initrd.img-$v
}" >>"$menu"
done
grep -q menuentry "$menu" || { echo "oxhive-arm: there is no kernel to start" >&2; exit 1; }
cat "$menu" >/boot/grub/grub.cfg.new
sync /boot/grub/grub.cfg.new
mv /boot/grub/grub.cfg.new /boot/grub/grub.cfg
rm -f "$menu"
EOF
printf '#!/bin/sh\nexec /usr/lib/oxhive-arm/make\n' >$p/etc/kernel/postinst.d/oxhive-arm
printf '#!/bin/sh\nrm -f "/boot/initrd.img-$1"\nexec /usr/lib/oxhive-arm/make menu\n' >$p/etc/kernel/postrm.d/oxhive-arm
chmod 755 $p/usr/lib/oxhive-arm/make $p/usr/lib/oxhive-arm/others $p/usr/lib/oxhive-arm/init $p/etc/kernel/postinst.d/oxhive-arm $p/etc/kernel/postrm.d/oxhive-arm
dpkg-deb --root-owner-group -Zxz --build $p $new/oxhive-boot.deb
# In a package of its own: who prefers another one that brings its own, such as that of Docker itself, can take it away.
c=$new/oxhive-containers
mkdir -p $c/DEBIAN $c/usr/bin $c/usr/sbin $c/usr/lib/oxhive-arm/real/bin $c/usr/lib/oxhive-arm/real/sbin
cat >$c/DEBIAN/control <<'EOF'
Package: oxhive-arm-containers
Version: 1
Architecture: all
Multi-Arch: foreign
Maintainer: Oxhive contributors <oxhive@localhost>
Depends: crun:amd64, runc:amd64, conmon:amd64
Provides: crun (= 99), runc (= 99), conmon (= 99)
Description: Starts containers for ARM with a kernel for Intel and AMD
 Podman for ARM uses through it the crun, runc and conmon of the kind of the kernel.
EOF
cat >$c/usr/lib/oxhive-arm/container <<'EOF'
#!/bin/busybox sh
# Before crun and runc. The list of calls of a container for ARM lacks the one with which every program of 64 bits of this kernel
# begins, and so does who translates. The list for Intel and AMD has it always.
is= was=
for a; do
    case $was in --bundle | -b) is=$a ;; esac
    case $a in --bundle=*) is=${a#*=} ;; esac
    was=$a
done
if [ -n "$is" ] && ! /bin/busybox grep -q '"arch_prctl"' "$is/config.json" 2>/dev/null; then
    /bin/busybox sed -i 's/"syscalls":\[/&{"names":["arch_prctl"],"action":"SCMP_ACT_ALLOW"},/' "$is/config.json" 2>/dev/null
fi
case $0 in */sbin/*) at=sbin ;; *) at=bin ;; esac
exec "/usr/lib/oxhive-arm/real/$at/${0##*/}" "$@"
EOF
# They are updated as any other package: only their place is another.
{
    echo '#!/bin/sh'
    echo 'set -e; mkdir -p /usr/lib/oxhive-arm/real/bin /usr/lib/oxhive-arm/real/sbin'
    for f in bin/crun sbin/runc bin/runc; do
        ln -s ../lib/oxhive-arm/container $c/usr/$f
        echo "dpkg-divert --package oxhive-arm-containers --quiet --add --rename --divert /usr/lib/oxhive-arm/real/$f /usr/$f"
    done
} >$c/DEBIAN/preinst
{
    echo '#!/bin/sh'
    echo '[ "$1" = remove ] || exit 0'
    for f in bin/crun sbin/runc bin/runc; do
        echo "dpkg-divert --package oxhive-arm-containers --quiet --remove --rename --divert /usr/lib/oxhive-arm/real/$f /usr/$f"
    done
} >$c/DEBIAN/postrm
chmod 755 $c/DEBIAN/preinst $c/DEBIAN/postrm $c/usr/lib/oxhive-arm/container
dpkg-deb --root-owner-group -Zxz --build $c $new/oxhive-containers.deb
if mountpoint -q /boot; then at=; else at=/boot; fi
echo "root=$(findmnt -no UUID -T /) boot=$(findmnt -no UUID -T /boot) at=$at" >$new/etc/oxhive-arm.conf
before=$(ls /boot/vmlinuz-*)
rm -f $new/etc/resolv.conf
cp /etc/resolv.conf $new/etc/resolv.conf
# Nothing begins in there, no manual is indexed, and nothing waits for the drive: all of it is written at the end.
printf '#!/bin/sh\nexit 101\n' >$new/usr/sbin/policy-rc.d
chmod 755 $new/usr/sbin/policy-rc.d
echo force-unsafe-io >$new/etc/dpkg/dpkg.cfg.d/oxhive-now
[ ! -e $new/usr/bin/mandb ] || mount --bind $new/usr/bin/true $new/usr/bin/mandb
# The apt of here, which is not translated, chooses and downloads; the dpkg of there puts each package in its place.
mkdir -p /oxhive-apt.d
cat >/oxhive-apt.conf <<EOF
Dir "$new/";
Dir::State::status "$new/var/lib/dpkg/status";
Dir::Etc::parts "/oxhive-apt.d";
APT::Architecture "$arm";
APT::Architectures { "$arm"; "amd64"; };
APT::Install-Recommends "false";
DPkg::Chroot-Directory "$new";
DPkg::Use-Pty "false";
Acquire::Retries "5";
Acquire::Languages "none";
Acquire::IndexTargets::deb-src::Sources::DefaultEnabled "false";
EOF
inside() { APT_CONFIG=/oxhive-apt.conf apt-get -q "$@"; }
inside update
gone=$(chroot $new dpkg-query -W -f '${Package}:${Architecture}\n' | awk -v arm=$arm -v parts="$parts" '
    BEGIN { split(parts, p, " "); for (i in p) own[p[i] ":" arm] = 1 }
    $0 in own || /^(linux-(image|headers|modules|generic|virtual|tools)|grub|shim|initramfs-tools|dracut|snapd|flash-kernel|cloud-initramfs)/ { printf "%s- ", $0 }')
# All at once, with their own removal said: apt does not guess it. sudo does not let itself be taken away where root has no password,
# and does not know that another one comes in its place.
SUDO_FORCE_REMOVE=yes inside install -y --allow-remove-essential $new/oxhive-boot.deb $new/oxhive-containers.deb $kernel:amd64 qemu-guest-agent dbus-user-session file $both $(own $parts) $(own $boxes) $gone
# What had come with a list of packages that is gone, such as ubuntu-server, stays when somebody cleans.
kept=$(inside -s autoremove | awk '/^Remv / { print $2 }')
[ -z "$kept" ] || APT_CONFIG=/oxhive-apt.conf apt-mark -q manual $kept >/dev/null
umount $new/usr/bin/mandb 2>/dev/null || true
rm -f $new/usr/sbin/policy-rc.d $new/etc/dpkg/dpkg.cfg.d/oxhive-now
# The kernels of before go with their system, unless it is the same one.
for k in $before; do
    v=${k#/boot/vmlinuz-}
    [ -d "$new/usr/lib/modules/$v" ] || rm -f "/boot/vmlinuz-$v" "/boot/initrd.img-$v" "/boot/config-$v" "/boot/System.map-$v"
done
# What snapd leaves asks for a folder that went with it.
rm -f $new/etc/apparmor.d/usr.lib.snapd.*
# Docker of the kernel's own kind takes the images for ARM.
case $arm in arm64) kind=linux/arm64 ;; *) kind=linux/arm/v7 ;; esac
echo "DOCKER_DEFAULT_PLATFORM=$kind" >>$new/etc/environment
mkdir -p $new/etc/sudoers.d
echo 'Defaults env_keep += "DOCKER_DEFAULT_PLATFORM QEMU_CPU"' >$new/etc/sudoers.d/oxhive-arm
chmod 440 $new/etc/sudoers.d/oxhive-arm
if [ -n "$cheap" ]; then
    : >$new/usr/lib/oxhive-arm/only-64
    echo "$cheap" >>$new/etc/environment
    for d in system user; do
        mkdir -p $new/etc/systemd/$d.conf.d
        printf '[Manager]\nDefaultEnvironment="%s"\n' "$cheap" >$new/etc/systemd/$d.conf.d/oxhive-arm.conf
    done
fi
chroot $new /usr/lib/oxhive-arm/make menu
faster $new
rm -rf /oxhive-apt.conf /oxhive-apt.d $new/oxhive-boot $new/oxhive-boot.deb $new/oxhive-containers $new/oxhive-containers.deb $new/etc/oxhive-arm.conf
chroot $new systemctl enable systemd-networkd systemd-resolved || true
ln -sf ../run/systemd/resolve/stub-resolv.conf $new/etc/resolv.conf
echo uninitialized >$new/etc/machine-id

say "the system for ARM takes the place of the other, and the machine restarts"
for d in boot proc sys dev run; do umount -R $new/$d; done
# It only knows itself by a name that begins like this.
cp "$(command -v busybox)" /busybox-oxhive
sync
# Nothing of the old system can be used once this begins.
exec /busybox-oxhive sh -c '
b=/busybox-oxhive; new=$1 old=$2
$b mkdir -p $old
for f in $new/*; do
    n=${f##*/}
    case $n in proc | sys | dev | run | boot | tmp | lost+found) continue ;; esac
    if $b [ -e "/$n" ] || $b [ -L "/$n" ]; then $b mv "/$n" "$old/$n"; fi
    $b mv "$f" "/$n"
done
$b sync
for k in s u b; do echo $k >/proc/sysrq-trigger; $b sleep 2; done' sh $new $old
