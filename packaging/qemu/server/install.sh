# shellcheck shell=bash
# shellcheck disable=SC2154 # `root` comes from whoever reads this file
# The QEMU of ours in a system that is being made: that of the image (packaging/iso/build.sh) and that of the trials (packaging/debian/base.sh).

# In $root, that has the lists of apt and the QEMU of Debian. $1: what build.sh, in this folder, left.
own_qemu() {
    local from=$1 p
    local -a ours=(qemu-system-x86 qemu-system-common qemu-utils) files=()
    (cd "$from" && sha256sum --check --strict --quiet SHA256SUMS)
    for p in "$from"/*.deb; do cp "$p" "$root/root/" && files+=("/root/$(basename "$p")"); done
    [ "${#files[@]}" = "${#ours[@]}" ] || { echo "there are ${#files[@]} packages of QEMU, and not ${#ours[@]}" >&2; return 1; }
    chroot "$root" apt-get install -qy --no-install-recommends "${files[@]}" >/dev/null
    for p in "${files[@]}"; do rm "${root:?}$p"; done
    # Those of Debian ask for exactly the version of theirs, so here they could not go in. apt takes ours from this folder, and those of
    # Debian from the day when it has a later version of all of them.
    install -d "$root/usr/share/oxhive-qemu"
    install -m 0644 "$from"/more/*.deb "$from/more/Packages" "$root/usr/share/oxhive-qemu/"
    cat >"$root/etc/apt/sources.list.d/oxhive-qemu.sources" <<'END'
# The parts of the QEMU of Oxhive that are not installed, such as qemu-system-arm. They came with the image, and only root writes there.
Types: deb
URIs: file:/usr/share/oxhive-qemu
Suites: ./
Trusted: yes
END
    chroot "$root" apt-get -qq -o Acquire::Retries=8 update
    chroot "$root" apt-get install -s --no-install-recommends qemu-system-arm qemu-efi-aarch64 | grep "^Inst qemu-system-arm (.*+oxhive" >/dev/null || { echo "the QEMU for ARM could not be installed in a node" >&2; return 1; }
}
