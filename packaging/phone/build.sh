#!/bin/sh
# Makes crates/oxhive-vm/src/screen/phone/phone.dex from Phone.java, only with free parts: default-jdk-headless and
# dalvik-exchange, which Debian 11 and Ubuntu 24.04 have and Debian 13 does not. With --check, says whether the one that is kept is what comes out.
#
# The stubs only say to the compiler what an Android has: nothing of them goes in.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
kept=$here/../../crates/oxhive-vm/src/screen/phone/phone.dex
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/stubs" "$work/out"
javac -nowarn -Xlint:-options --release 8 -d "$work/stubs" $(find "$here/stubs" -name '*.java')
javac -nowarn -Xlint:-options --release 8 -g:none -cp "$work/stubs" -d "$work/out" "$here/src/Phone.java"
(cd "$work/out" && dalvik-exchange --dex --output="$work/phone.dex" $(ls ./*.class | LC_ALL=C sort))
if [ "${1:-}" = --check ]; then
    cmp "$work/phone.dex" "$kept"
else
    cp "$work/phone.dex" "$kept"
fi
ls -l "$kept"
