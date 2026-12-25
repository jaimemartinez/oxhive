#!/usr/bin/env bash
# The packages for the trial of an update: the same programs with a later version, and another one whose alerts do
# not start, signed with a key that anybody can make.
#
#   packaging/iso/packages.sh OUT
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
bin=$here/../../target/release
mkdir -p "$1"
out=$(realpath "$1")
version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' "$here/../../Cargo.toml")
# They are thrown away: fast is better than small.
export DPKG_DEB_COMPRESSOR_TYPE=gzip DPKG_DEB_COMPRESSOR_LEVEL=1
"$here/../build-deb.sh" --bin-dir "$bin" --out "$out" --version "$version+trial1"
bad=$(mktemp -d)
trap 'rm -rf "$bad"' EXIT
find "$bin/" -maxdepth 1 -type f -name 'oxhive*' -perm -u+x -exec cp {} "$bad/" \;
cp /bin/false "$bad/oxhive-watch"
"$here/../build-deb.sh" --bin-dir "$bad" --out "$out" --version "$version+trial2"
"$bin/examples/sign" "$out"/*.deb >"$out/trial.pub"
