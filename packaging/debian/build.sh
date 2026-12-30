#!/usr/bin/env bash
# Builds with the programs of Debian 13 of the day of the image, in a container, whatever the computer has: for what the image takes, so that
# every computer makes the same. It needs docker, and RUST with the version of the compiler.
#
#   RUST=1.100.1 packaging/debian/build.sh 'cargo build --release --locked && packaging/build-deb.sh'
#
# What it leaves in `target` is of whoever asks for it.
set -euo pipefail
repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
# TREE: the folder that is built, if it is not this repository.
tree=${TREE:-$repo}
: "${RUST:?the version of the compiler}"
name=oxhive-build:$(cat "$repo/packaging/iso/day" "$repo/packaging/iso/system.sh" "${BASH_SOURCE[0]}" | sha256sum | cut -c1-12)-$RUST
if ! docker image inspect "$name" >/dev/null 2>&1; then
    made=oxhive-build-$$
    docker run --name "$made" -v "$repo:/src:ro" -e RUST="$RUST" debian:13 bash -euc '
        export DEBIAN_FRONTEND=noninteractive here=/src/packaging/iso day=$(cat /src/packaging/iso/day)
        . "$here/system.sh"
        from_day
        apt-get -qq install -y --allow-downgrades --no-install-recommends git gcc libc6-dev dpkg-dev python3 rustup >/dev/null
        export RUSTUP_HOME=/opt/rust CARGO_HOME=/opt/cargo
        rustup toolchain install "$RUST" --profile minimal && rustup default "$RUST"
        mkdir -p /opt/cargo && chmod -R a+rwX /opt/rust /opt/cargo
        git config --system --add safe.directory "*"'
    docker commit "$made" "$name" >/dev/null
    docker rm "$made" >/dev/null
fi
# In the same place, which some programs keep inside.
docker run --rm --user "$(id -u):$(id -g)" -v "$tree:$tree" -w "$tree" -e HOME=/tmp -e RUSTUP_HOME=/opt/rust -e CARGO_HOME="$tree/target/cargo" ${SOURCE_DATE_EPOCH:+-e SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH"} "$name" bash -euo pipefail -c "$1"
