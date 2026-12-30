#!/bin/bash
# What the program says when it ends, in the two cases where the others say something that is not true.
# nbd-tool.sh OURS WORK, where OURS is a folder with qemu-img, qemu-io and qemu-nbd.
set -u
ours=$1 work=$2 bad=0
mkdir -p "$work" && cd "$work" || exit 1
is() { if [ "$2" = "$3" ]; then echo "as it should: $1"; else bad=$((bad + 1)); echo "##### $1: $2 and not $3"; fi; }

rm -f d.raw s pid; truncate -s 1M d.raw
"$ours/qemu-nbd" --fork --pid-file "$work/pid" -t -k "$work/s" d.raw 2>said
is "a warning does not make a server that goes on say that it failed" $? 0
is "the warning is told" "$(grep -c 'format was not specified' said)" 1
"$ours/qemu-io" -f raw -c 'read 0 512' "nbd+unix:///?socket=$work/s" >/dev/null
is "and it serves" $? 0
kill "$(cat pid)"

for how in none flush; do
    rm -f s
    fault=; [ $how = flush ] && fault=,file.inject-error.0.event=none,file.inject-error.0.iotype=flush,file.inject-error.0.errno=5
    "$ours/qemu-nbd" -k "$work/s" --image-opts "driver=raw,file.driver=blkdebug,file.image.driver=file,file.image.filename=d.raw$fault" 2>said & server=$!
    for _ in $(seq 100); do [ -S s ] && break; sleep 0.05; done
    "$ours/qemu-io" -f raw -t unsafe -c 'write 0 512' "nbd+unix:///?socket=$work/s" >/dev/null
    wait $server; got=$?
    if [ $how = none ]; then is "a disk that is well ends with 0" $got 0; else is "a last flush that fails ends with 1" $got 1; fi
    cat said
done
echo "$bad went wrong"
exit $bad
