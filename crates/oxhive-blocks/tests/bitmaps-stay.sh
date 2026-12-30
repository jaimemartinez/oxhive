#!/bin/bash
# What the cuts of bitmaps_that_did_not_change_stay_in_their_place left, as another program reads it: which bitmaps can be trusted, what each of those has,
# and that nothing in the image has two owners. bitmaps-stay.sh FOLDER QEMU-IMG QEMU-NBD [EACH]: the contents, which take longer, are read in one image of EACH.
set -u
folder=$1 img=$2 nbd=$3 each=${4:-10} images=0 read=0 wrong=0 trusted=0 marked=0
socket=$(mktemp -d)/s
bad() { echo "WRONG: $1"; wrong=$((wrong + 1)); }
for image in "$folder"/*.qcow2; do
    name=$(basename "$image" .qcow2) images=$((images + 1))
    right=$(sed 's/ [01]*$/ trusted/' "$folder/$name.txt" | sort)
    says=$("$img" info -U --output=json "$image" | python3 -c '
import json, sys
for b in json.load(sys.stdin)["format-specific"]["data"].get("bitmaps", []):
    print(b["name"], "marked" if "in-use" in b["flags"] else "trusted")' | sort)
    [ "$says" = "$right" ] || { bad "$name: the other says $(echo $says), and ours $(echo $right)"; continue; }
    trusted=$((trusted + $(grep -c trusted <<<"$right"))) marked=$((marked + $(grep -c marked <<<"$right")))
    # 0: it is right. 3: only leaks. With lazy refcounts the image says itself that they are behind, and is repaired first.
    if [[ $name = *-1-*-* ]]; then
        "$img" check -q -r all "$image" >/dev/null 2>&1; "$img" check -q "$image" >/dev/null 2>&1; got=$?
    else
        "$img" check -q "$image" >/dev/null 2>&1; got=$?
    fi
    [ $got = 0 ] || [ $got = 3 ] || bad "$name: check ends with $got"
    [ $((images % each)) = 0 ] || continue
    while read -r who has; do
        [ "$has" != marked ] || continue
        rm -f "$socket"
        "$nbd" -r -f qcow2 -B "$who" -k "$socket" "$image" &
        for _ in $(seq 100); do [ -S "$socket" ] && break; sleep 0.05; done
        got=$("$img" map --output=json --image-opts "driver=nbd,server.type=unix,server.path=$socket,x-dirty-bitmap=qemu:dirty-bitmap:$who" | python3 -c '
import json, sys
size, bits = 0, []
for p in json.load(sys.stdin):
    # What is dirty is told as if it were a hole.
    while size < p["start"] + p["length"]:
        bits.append("0" if p["data"] else "1")
        size += 2048
print("".join(bits))')
        wait
        read=$((read + 1))
        [ "$got" = "$has" ] || bad "$name: $who has other changes for the other: $got and not $has"
    done <"$folder/$name.txt"
done
echo "$images images, $trusted bitmaps trusted and $marked marked, the same for both; the contents of $read of them read; $wrong wrong"
[ $wrong = 0 ] && [ $trusted != 0 ] && [ $marked != 0 ] && [ $read != 0 ]
