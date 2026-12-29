# shellcheck shell=bash
# shellcheck disable=SC2154 # build.sh gives them
# What has to be true of the system of the image, before it is packed. build.sh reads this file, and gives `root`, `iso`,
# `id`, `work`, `out`, `day`, `here`, `qemu` and `firmware`. Each function writes what is wrong, or nothing. All of them run, and
# then `verdict` fails if any wrote something: one round tells everything that has to be corrected.

wrong=()
fail() { echo "FAIL $1"; wrong+=("$1"); }

look() {
    local said all=("$@")
    [ $# != 0 ] || all=(not_mounted nothing_of_the_build nothing_of_the_computer qemu no_policy no_password only_that_firmware licences no_zfs zones thin unchanged signed starts capabilities ours sources updates closed)
    for c in "${all[@]}"; do
        said=$("$c" 2>&1) || said="${said:-it ended with an error and said nothing}"
        if [ -z "$said" ]; then echo "ok   $c"; else fail "$c: $(head -c 1500 <<<"$said")"; fi
    done
}

verdict() {
    [ "${#wrong[@]}" = 0 ] && return
    echo "This image cannot be used:"
    printf '  %s\n' "${wrong[@]}"
    return 1
}

# Only the installed ones: dpkg also knows names that others mention.
installed() { chroot "$root" dpkg-query -W -f '${db:Status-Abbrev}\t${Package}\n' "$@" 2>/dev/null | sed -n 's/^ii \t//p'; }

not_mounted() {
    awk -v r="$root/" 'index($5, r) == 1 { print "still mounted: " $5 }' /proc/self/mountinfo
    find "$root/proc" "$root/sys" "$root/run" "$root/tmp" -mindepth 1 | head -5
}

nothing_of_the_build() { grep -rn Check-Valid-Until "$root/etc/apt" || true; }

nothing_of_the_computer() { grep -rIlF -e "$(cat /etc/hostname)" -e "$work" -e snapshot.debian.org "$root/etc" "$root/var" "$root/root" || true; }

# Before this one, a disk that is copied while its machine writes may lack a write, and QEMU says that all went well
# ("mirror: Fix missed dirty bitmap writes during startup", in 10.0.9; Debian went from 10.0.8 to 10.0.10). And before 10.0.11
# the space that a guest gives back can damage its disk ("qcow2: Fix corruption on discard during write with COW").
# Ours is later than both, and it is ours that has to be there: packaging/qemu/server/changelog says its version.
qemu() {
    local least=1:10.0.11+ds-0+deb13u1 ours p v
    ours=$(sed -n '1s/^qemu (\([^)]*\)).*/\1/p' "$here/../qemu/server/changelog")
    dpkg --compare-versions "$ours" ge "$least" || echo "the QEMU $ours can lose what is written in a disk: from $least on"
    for p in qemu-system-x86 qemu-system-common qemu-utils; do
        v=$(chroot "$root" dpkg-query -W -f '${Version}' "$p") || { echo "$p is not there"; continue; }
        [ "$v" = "$ours" ] || echo "$p is $v, and not ours, $ours"
    done
    v=$(chroot "$root" qemu-system-x86_64 --version | head -1)
    [ "$v" = "QEMU emulator version $(sed 's/^1://; s/+.*//' <<<"$ours") (Debian $ours)" ] || echo "it says that it is: $v"
    # What apt takes from there without a signature nobody but root can write.
    v=$(find "$root/usr/share/oxhive-qemu" ! -user root -o -perm /022 | head -3)
    [ -z "$v" ] || echo "others can write in $v"
    for p in qemu-system-arm qemu-block-extra; do
        [ -f "$root/usr/share/oxhive-qemu/${p}_${ours#*:}_amd64.deb" ] || echo "$p is not there for who wants it"
    done
}

# The fixes of this version of Debian, and nothing else, install themselves, and the node is not restarted by them.
updates() {
    local all t
    all=$(chroot "$root" apt-config dump)
    for t in 'APT::Periodic::Update-Package-Lists "1";' 'APT::Periodic::Unattended-Upgrade "1";' 'Unattended-Upgrade::Automatic-Reboot "false";'; do
        grep -qxF "$t" <<<"$all" || echo "apt does not say: $t"
    done
    t=$(sed -nE 's/^Unattended-Upgrade::(Origins-Pattern|Allowed-Origins):: "(.*)";$/\2/p' <<<"$all" | xargs)
    # shellcheck disable=SC2016 # its program puts the name
    [ "$t" = 'origin=Debian,codename=${distro_codename},label=Debian origin=Debian,codename=${distro_codename}-security,label=Debian-Security' ] || echo "it installs by itself: ${t:-nothing}"
    # Our name is not that of Debian, but that of the version has to be.
    t=$(chroot "$root" lsb_release -cs)
    [ "$t" = trixie ] || echo "its version is $t for the program that updates"
    for t in apt-daily.timer apt-daily-upgrade.timer; do
        [ -L "$root/etc/systemd/system/timers.target.wants/$t" ] || echo "$t is off"
        [ -s "$root/etc/systemd/system/$t.d/oxhive.conf" ] || echo "$t would also run while it installs"
    done
}

# What would listen to the network beside the page. trial_orders.py looks at it in a node.
closed() {
    local f=$root/etc/systemd/resolved.conf.d/10-oxhive.conf u
    for u in LLMNR=no MulticastDNS=no; do grep -qxF "$u" "$f" || echo "the names do not say $u"; done
    for u in rpcbind.service rpcbind.socket; do [ "$(readlink "$root/etc/systemd/system/$u")" = /dev/null ] || echo "$u would start when it is installed"; done
}

# With it no package could start its services when the node is updated.
no_policy() { [ ! -e "$root/usr/sbin/policy-rc.d" ] || echo "policy-rc.d stayed"; }

no_password() { awk -F: '$2 !~ /^[!*]/ { print "with a password: " $1 }' "$root/etc/shadow"; }

only_that_firmware() {
    local there
    there=$(chroot "$root" dpkg-query -W -f '${Package} ${Section}\n' | sed -nE 's#^([^ ]+) (contrib|non-free|non-free-firmware)/.*#\1#p' | LC_ALL=C sort | xargs)
    [ "$there" = "${firmware[*]}" ] || echo "of what is not free there is: ${there:-nothing}"
}

# The hours of the backups are those of a place, and another package brings the list of them.
zones() { for z in Europe/Madrid America/Santiago Australia/Lord_Howe; do [ -s "$root/usr/share/zoneinfo/$z" ] || echo "it does not know the hour of $z"; done; }

# Every program that our services and our list of modules start.
ours() {
    local all
    all=$({ sed -nE 's/^command = "([^"]+)"$/\1/p' "$root/etc/oxhive/oxhive.toml"; sed -nE 's#^Exec[A-Za-z]+=[-+!]*/usr/lib/oxhive/([^ ]+).*#\1#p' "$root"/usr/lib/systemd/system/oxhive*.service; } | sort -u)
    [ "$(wc -l <<<"$all")" -ge 8 ] || echo "too few programs: $all"
    while read -r p; do [ -x "$root/usr/lib/oxhive/$p" ] || echo "it is not in the package: $p"; done <<<"$all"
}

# Whoever gets the image gets the licence of everything in it.
licences() {
    installed | while read -r p; do
        [ -s "$root/usr/share/doc/$p/copyright" ] || chroot "$root" test -s "/usr/share/doc/$p/copyright" || echo "without its licence: $p"
    done
}

no_zfs() {
    find "$root/usr/lib/modules" \( -name 'zfs*' -o -name 'spl.ko*' \) 2>/dev/null
    find "$root/usr/src" -name 'zfs*' 2>/dev/null
    installed | grep -E 'zfs-dkms|^zfs' || true
}

# Those that somebody signed, and the firmware, as they came: dpkg has the sums.
unchanged() {
    local all
    all=$(installed 'linux-image-[0-9]*' shim-signed grub-efi-amd64-signed "${firmware[@]}")
    [ "$(wc -l <<<"$all")" -ge 7 ] || echo "some is missing, there are only: $all"
    # shellcheck disable=SC2086 # one word for each
    python3 -B "$here/thin.py" verify "$root" $all
}

# What is left out is not there, dpkg goes on leaving it out, and no driver nor licence asks for it.
# The installer offers each one that is in the list, and the page asks for the hour of any of them.
zones() {
    chroot "$root" python3 -B - <<'EOF'
import sys
sys.path.insert(0, "/usr/lib/oxhive-install")
import zones
all_ = zones.all_()
if len(all_) < 300 or not zones.table("iso3166.tab"): print("the list of time zones is not whole")
for z in all_: zones.hour(z)
EOF
}

thin() { python3 -B "$here/thin.py" check "$root"; }

# shellcheck disable=SC2154
light() {
    python3 -B "$here/thin.py" weigh "$most" "$out/$name" "$root" "$iso/$id/filesystem.squashfs" "$iso/$id/boot/initrd.img-$version" "$iso/$id/boot/$kernel" 2>&1
}

# Secure Boot needs the signature inside each file. Whether the firmware accepts it is for the trial.
signed() {
    python3 - "$root" <<'EOF'
import glob, struct, sys
root = sys.argv[1]
kernels = glob.glob(root + "/boot/vmlinuz-*")
if len(kernels) != 1:
    print("not exactly one kernel:", kernels)
for path, who in [(k, b"Debian") for k in kernels] + [(root + "/usr/lib/shim/shimx64.efi.signed", b"Microsoft"), (root + "/usr/lib/shim/mmx64.efi.signed", b"Debian"), (root + "/usr/lib/grub/x86_64-efi-signed/gcdx64.efi.signed", b"Debian"), (root + "/usr/lib/grub/x86_64-efi-signed/grubx64.efi.signed", b"Debian")]:
    try:
        with open(path, "rb") as f:
            d = f.read()
        header = struct.unpack_from("<I", d, 0x3C)[0]
        if d[header:header + 4] != b"PE\0\0" or struct.unpack_from("<H", d, header + 24)[0] != 0x20B:
            raise ValueError("it is not a program of UEFI")
        # The fifth of the tables after the 112 bytes of the optional header: the signatures.
        at, size = struct.unpack_from("<II", d, header + 24 + 112 + 4 * 8)
        if not at or not size or at + size > len(d) or who not in d[at:at + size]:
            raise ValueError(f"no signature of {who.decode()}")
    except (OSError, ValueError, struct.error) as e:
        print(path[len(root):], e, sep=": ")
EOF
}

# A library that is missing would only be seen when starting it.
starts() {
    chroot "$root" ldd /usr/lib/oxhive-install/oxhive-installer | grep "not found" || true
    chroot "$root" python3 -B -c 'import sys; sys.path.insert(0, "/usr/lib/oxhive-install"); import install, repair, talk' 2>&1
    for f in regular strong letters.copyright; do [ -s "$root/usr/lib/oxhive-install/$f" ] || echo "without $f"; done
}

# Some packages give capabilities to their programs when they are installed: without them the program does not work, or only
# for root. Whoever tries it and did not get it has to keep the other way, the setuid bit of its package.
capabilities() {
    local p of
    for f in "$root"/var/lib/dpkg/info/*.postinst; do
        # What is only in a comment gives nothing.
        grep -v '^[[:space:]]*#' "$f" | grep -cw setcap >/dev/null || continue
        p=$(basename "$f" .postinst)
        of=$(chroot "$root" dpkg -L "$p" | grep -E '/s?bin/|/lib(exec)?/' | while read -r x; do
            [ ! -f "$root$x" ] || [ -L "$root$x" ] || python3 -c 'import os, sys
p = sys.argv[1]
if os.stat(p).st_mode & 0o4000 or "security.capability" in os.listxattr(p): print(p)' "$root$x"
        done)
        # iproute2 only gives it if the administrator asks for it.
        [ -n "$of" ] || [ "$p" = iproute2 ] || { echo "$p gives capabilities and none of its programs has them:"; grep -n -B3 -A6 setcap "$f"; }
    done
}

# What went in, read as a node will read it.
packed() {
    local at=$work/packed e=0
    mkdir -p "$at"
    mount -t squashfs -o ro,loop "$iso/$id/filesystem.squashfs" "$at" || { echo "it cannot be mounted"; return; }
    python3 -B - "$here" "$root" "$at" <<'EOF' || e=$?
import os, sys
sys.path.insert(0, sys.argv[1])
import install
real, a = install.attributes, sys.argv[2]
# squashfs does not keep access lists. Those that there are, of the journal, systemd puts when it starts.
install.attributes = lambda p: {n: v for n, v in real(p).items() if not n.startswith("system.posix_acl_")}
for at, folders, files in os.walk(a):
    for n in folders + files:
        p = os.path.join(at, n)
        if not os.path.islink(p) and not p.startswith(a + "/var/log/journal") and any(n.startswith("system.posix_acl_") for n in real(p)):
            print("an access list that would be lost:", p[len(a):])
try:
    install.compare(a, sys.argv[3], lambda *_: None, forget=lambda: None)
except install.Stop as e:
    print(e)
EOF
    umount "$at"
    [ "$e" = 0 ] || echo "the comparison ended with $e"
}

sources() {
    "$here/sources.sh" "$out/packages.tsv" "$out/built-using.tsv" "$day" --check "$qemu" >"$work/sources" 2>&1 || cat "$work/sources"
}
