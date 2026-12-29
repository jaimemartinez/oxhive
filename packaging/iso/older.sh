#!/usr/bin/env bash
# Makes the image of an earlier version, for the trial of a node that it installed.
#
#   packaging/iso/older.sh OUT.iso [COMMIT TREE]
#
# Without a commit, that of the last version that was published before this one. If there is none it says so, makes
# nothing and ends well: the trial is left out. With a commit, it has to be there and be of that tree.
set -euo pipefail
out=$(realpath -m "$1") commit=${2:-} tree=${3:-}
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
none() { echo "::warning::A node of an earlier version is not tried: $*"; exit 0; }
if [ -z "$commit" ]; then
    version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
    tags=$(git ls-remote --tags --refs origin 'v*' | sed 's|.*refs/tags/||')
    last=$({ echo "$tags"; echo "v$version"; } | sed '/^$/d' | sort -uV | sed "/^v${version//./\\.}\$/,\$d" | tail -n 1)
    [ -n "$last" ] || none "none was published before $version"
    git fetch -q --depth 1 origin "refs/tags/$last"
    commit=$(git rev-parse 'FETCH_HEAD^{commit}')
    git cat-file -e "$commit:packaging/iso/build.sh" 2>/dev/null || none "$last had no image"
    echo "the image of $last"
else
    git fetch -q --depth 1 origin "$commit"
    there=$(git rev-parse "$commit^{tree}")
    [ "$there" = "$tree" ] || { echo "the tree of $commit is $there, and not $tree" >&2; exit 1; }
fi
at=$(mktemp -d)/older
trap 'sudo rm -rf "$at"' EXIT
mkdir "$at"
git archive "$commit" | tar -x -C "$at"
export SOURCE_DATE_EPOCH=$(git log -1 --format=%ct "$commit")
cd "$at"
cargo build --release --locked
packaging/build-deb.sh
# Those of before had the QEMU of Debian.
own=()
if [ -e packaging/qemu/server/build.sh ]; then
    docker run --rm -v "$PWD:/src" -w /src debian:13 packaging/qemu/server/build.sh /src/target/qemu
    own=(--qemu target/qemu)
fi
docker run --rm --privileged -v "$PWD:/src" -w /src debian:13 packaging/iso/build.sh \
    --deb "$(ls target/deb/*.deb)" --installer target/release/oxhive-installer "${own[@]}" --out target/iso --day "$(cat packaging/iso/day)" \
    --home "$GITHUB_SERVER_URL/$GITHUB_REPOSITORY"
mkdir -p "$(dirname "$out")"
sudo mv target/iso/*.iso "$out"
