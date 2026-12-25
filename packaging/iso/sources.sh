#!/usr/bin/env bash
# Downloads the exact sources of all the packages of an image, which whoever gives it out has to give too. Several GB. It
# only runs as root in a container of Debian 13 that is thrown away. Ours are in our repository, and those of our
# libraries in crates.io. It fails if one is missing. Of the firmware that is not free there is no source: its exact packages are kept.
#
#   packaging/iso/sources.sh packages.tsv built-using.tsv 20261220T000000Z FOLDER
#   packaging/iso/sources.sh packages.tsv built-using.tsv 20261220T000000Z --check     only whether they are there
set -euo pipefail
[ -e /.dockerenv ] && [ "$(id -u)" = 0 ] || { echo "it only runs as root in a container of Debian 13" >&2; exit 1; }
list=$(realpath "$1") using=$(realpath "$2") day=$3 to=$4
keys=/usr/share/keyrings/debian-archive-keyring.gpg
at=https://snapshot.debian.org/archive
export LC_ALL=C.UTF-8 DEBIAN_FRONTEND=noninteractive
apt-get -qq update && apt-get -qq install -y --no-install-recommends ca-certificates dpkg-dev >/dev/null
find /etc/apt/sources.list.d -type f -delete
for s in "debian/$day trixie" "debian/$day trixie-updates" "debian-security/$day trixie-security"; do
    echo "deb-src [signed-by=$keys check-valid-until=no] $at/$s main"
    echo "deb [signed-by=$keys check-valid-until=no] $at/$s non-free-firmware"
done >/etc/apt/sources.list
printf 'Acquire::Retries "8";\n' >/etc/apt/apt.conf.d/80sources
apt-get -qq update
wanted=$(mktemp)
{
    awk -F'\t' 'NR > 1 && $1 != "oxhive" && $4 != "firmware-nonfree" { print $4 "=" $5 }' "$list"
    # Some have the code of others inside.
    cut -f2,3 "$using" | tr ',\t' '\n\n' | sed -n 's/^ *\([a-z0-9.+-]*\) *(= *\([^)]*\)).*/\1=\2/p'
} | LC_ALL=C sort -u >"$wanted"
[ -s "$wanted" ] || { echo "the list has no package" >&2; exit 1; }
firmware=$(awk -F'\t' '$4 == "firmware-nonfree" { print $1 "=" $2 }' "$list")
how=--download-only
if [ "$to" = --check ]; then how=--print-uris; else mkdir -p "$to" && cd "$to"; fi
# apt checks the sums of each one against the signed index.
if ! xargs -a "$wanted" apt-get -qq source --only-source "$how" >/dev/null 2>&1; then
    failed=0
    while read -r s; do
        apt-get -qq source --only-source "$how" "$s" >/dev/null 2>&1 </dev/null || { echo "without its source: $s" >&2; failed=1; }
    done <"$wanted"
    [ "$failed" = 0 ] || exit 1
fi
get=()
[ "$to" != --check ] || get=(--print-uris)
for p in $firmware; do
    apt-get -qq download "${get[@]}" "$p" >/dev/null || { echo "without its package: $p" >&2; exit 1; }
done
echo "$(wc -l <"$wanted") sources and $(wc -w <<<"$firmware") packages of firmware, none missing"
[ "$to" = --check ] || { cp "$wanted" wanted && sha256sum -- * >/tmp/sums && mv /tmp/sums SHA256SUMS && du -sh .; }
