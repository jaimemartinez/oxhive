#!/bin/bash
# Brings the iotests of QEMU to a folder outside of this repository: they are GPL and are only run.
#   get.sh FOLDER [FILE.tar.xz]
set -euo pipefail

NAME=qemu-10.0.16
URL=https://download.qemu.org/$NAME.tar.xz
SHA256=6b7fb4f4b68a5c499daf711ef5f73e6a0577f050ab95d49377459e67bbb41812
WANTED=(COPYING VERSION python tests/qemu-iotests)

die() { echo "get.sh: $*" >&2; exit 1; }
right_sum() { echo "$SHA256 *$1" | sha256sum --check --status; }

[[ $# == 1 || $# == 2 ]] || { echo "usage: get.sh FOLDER [FILE.tar.xz]" >&2; exit 2; }
folder=$(realpath -m -- "$1")
repository=$(realpath -- "$(dirname -- "${BASH_SOURCE[0]}")/../../..")
[[ $folder/ != "$repository"/* ]] || die "$folder is inside of the repository"
[[ ! -e $folder/$NAME ]] || die "$folder/$NAME is already there"
mkdir -p -- "$folder"

work=$(mktemp -d -- "$folder/.get.XXXXXX")
trap 'rm -rf -- "$work"' EXIT

if [[ $# == 2 ]]; then
    file=$2
    [[ -f $file ]] || die "there is no file $file"
else
    file=$work/$NAME.tar.xz
    curl --fail --location --proto '=https' --proto-redir '=https' --retry 3 --output "$file" "$URL"
fi
right_sum "$file" || die "the SHA-256 of $file is not the right one: nothing was unpacked"

tar -xJ --no-same-owner -C "$work" "${WANTED[@]/#/$NAME/}" < "$file"
mv -T -- "$work/$NAME" "$folder/$NAME"
echo "$folder/$NAME/tests/qemu-iotests"
