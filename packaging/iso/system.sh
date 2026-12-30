# shellcheck shell=bash
# shellcheck disable=SC2034,SC2154 # `here`, `day` and `root` come from whoever reads this file, who uses `firmware` too
# The system of a node, before our package: that of the image that installs it (build.sh) and that of the trials
# (packaging/debian/base.sh), so that what is tried is what is given out.

# Not free: only these, whose licences were read one by one and let them be given out unchanged. docs/ISO.md says more.
firmware=(firmware-bnx2 firmware-bnx2x firmware-qlogic firmware-realtek)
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

# The packages of that day, and no others.
from_day() {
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
}

# What was mounted to install is not of the image.
gone() {
    awk -v r="$root/" 'index($5, r) == 1 { print $5 }' /proc/self/mountinfo | sort -r | while read -r m; do umount -l "$m"; done
}

# In $root, with `mmdebstrap`.
system() {
    # From the first package on, dpkg leaves out what the node does without. The list stays in the node.
    mmdebstrap --mode=root --variant=apt --include="$(IFS=,; echo "${packages[*]}")" \
        --aptopt='APT::Install-Recommends "false"' --aptopt='Acquire::Retries "8"' --aptopt='Acquire::Check-Valid-Until "false"' \
        --dpkgopt="$here/left-out.cfg" \
        trixie "$root" /tmp/day.list
    gone
    # Those options were for building. On a node they would hide that the lists of packages are old.
    rm -f "$root/etc/apt/apt.conf.d/99mmdebstrap" "$root/etc/dpkg/dpkg.cfg.d/99mmdebstrap"
    install -D -m 0644 "$here/left-out.cfg" "$root/etc/dpkg/dpkg.cfg.d/oxhive"
    cp /tmp/firmware.pref "$root/etc/apt/preferences.d/oxhive-firmware"
}

# What makes it ours, whoever installs it. $1: the address of the project.
like_a_node() {
    local home=$1
    mkdir -p "$root/etc/default/grub.d"
    cat >"$root/etc/default/grub.d/oxhive.cfg" <<'EOF'
# What the kernel gets when it starts, and the seconds that the menu waits. The menu is made by oxhive-mirror, in each drive of the
# system, after each change of the kernel. If this is what changed: /usr/lib/oxhive/oxhive-mirror start
GRUB_TIMEOUT=3
GRUB_CMDLINE_LINUX_DEFAULT=""
GRUB_CMDLINE_LINUX="console=ttyS0,115200 console=tty0"
EOF
    find "${root:?}/etc/apt/sources.list.d" -type f -delete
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
}
