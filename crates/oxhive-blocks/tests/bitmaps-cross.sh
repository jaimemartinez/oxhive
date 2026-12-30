#!/bin/bash
# What the cuts of a_bitmap_is_marked_before_any_change_reaches_the_drive left, as another program reads it: the bitmaps that ours calls good have to be
# good for it, and usable, and the others not. bitmaps-cross.sh FOLDER QEMU-IMG
set -u
folder=$1 other=$2 good=0 marked=0 wrong=0
for image in "$folder"/*.qcow2; do
    name=$(basename "$image")
    # `false` if the list of flags of the bitmap has "in-use".
    says=$("$other" info -U --output=json "$image" | python3 -c '
import json, sys
all = json.load(sys.stdin)["format-specific"]["data"].get("bitmaps", [])
print(*("in-use" not in b["flags"] for b in all if b["name"] == "b"))')
    case $name/$says in
    trusted-*/True) good=$((good + 1)) want=0 ;;
    marked-*/False) marked=$((marked + 1)) want=1 ;;
    *) echo "WRONG: $name: the other says ${says:-that there is none}"; wrong=$((wrong + 1)); continue ;;
    esac
    # The way in which a backup would take it: into another one.
    "$other" bitmap --add --merge b "$image" copy >/dev/null 2>&1; got=$?
    [ $((got != 0)) = $want ] || { echo "WRONG: $name: to copy it ended with $got"; wrong=$((wrong + 1)); }
done
echo "$good good and $marked marked, the same for both; $wrong wrong"
[ $wrong = 0 ] && [ $good != 0 ] && [ $marked != 0 ]
