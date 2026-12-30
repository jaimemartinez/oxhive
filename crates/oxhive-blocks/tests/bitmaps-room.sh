#!/bin/bash
# A device that is too small for the bitmaps of an image: an order that ends well has kept them, and one that has not says it and ends with an error.
# bitmaps-room.sh FOLDER SERVER WORK, where FOLDER has qemu-img and qemu-io, and SERVER is a qemu-nbd.
set -u
folder=$1 server=$2 work=$3 kept=0 told=0 silent=0
mkdir -p "$work" && cd "$work" || exit 1
place="nbd+unix:///?socket=$work/s"

# What the image says of a bitmap: good, marked or none.
is() {
    "$folder/qemu-img" info -U --output=json -f qcow2 "$place" 2>/dev/null | python3 -c '
import json, sys
all = json.load(sys.stdin)["format-specific"]["data"].get("bitmaps", [])
print(next(("marked" if "in-use" in b["flags"] else "good" for b in all if b["name"] == sys.argv[1]), "none"))' "$1"
}

# An order that has to leave that bitmap good.
order() {
    local name=$1; shift
    "$@" >said 2>&1; local status=$? now; now=$(is "$name")
    if [ $status = 0 ] && [ "$now" = good ]; then kept=$((kept + 1))
    elif [ $status != 0 ] && [ -s said ]; then told=$((told + 1)); return 1
    else echo "$size: '$*' ended with $status, and $name is $now: $(tail -1 said)"; silent=$((silent + 1)); return 1; fi
}

# The data take 126 MiB and the tables some clusters more. Then each bitmap has less and less room.
for size in $(seq $((127 * 1048576)) 65536 $((130 * 1048576))); do
    rm -f device s; truncate -s "$size" device
    "$server" -k "$work/s" -t -f raw device 2>/dev/null & run=$!
    for _ in $(seq 100); do [ -S s ] && break; sleep 0.05; done
    # Who makes it is always the same one, so that both begin with the same image.
    if "$(dirname "$server")/qemu-img" create -q -f qcow2 "$place" 128M >/dev/null 2>&1 &&
        "$folder/qemu-io" -f qcow2 -c 'write 0 126M' "$place" >/dev/null 2>&1; then
        for n in 1 2 3 4 5 6 7; do
            order old$n "$folder/qemu-img" bitmap --add -g 512 -f qcow2 "$place" old$n || break
        done
        # Now they have something in them, and that takes room when they are kept.
        "$folder/qemu-io" -f qcow2 -c 'write -P 3 0 126M' "$place" >/dev/null 2>&1
        order new "$folder/qemu-img" bitmap --add -g 512 -f qcow2 "$place" new &&
            order new "$folder/qemu-img" bitmap --merge old1 -f qcow2 "$place" new
    fi
    kill $run; wait $run 2>/dev/null
done
echo "$kept kept, $told said that they could not, $silent lost without a word"
[ $silent = 0 ] && [ $kept != 0 ] && [ $told != 0 ]
