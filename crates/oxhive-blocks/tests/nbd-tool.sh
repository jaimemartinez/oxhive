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
# Who tells a server to go starts another one at once with the same image: when its file of the process is free, the image is too. And it goes soon.
sum=0 early=0
for _ in $(seq 40); do
    rm -f s pid
    "$ours/qemu-nbd" --fork --pid-file "$work/pid" -t -f raw -k "$work/s" d.raw
    "$ours/qemu-io" -f raw -c 'read 0 512' "nbd+unix:///?socket=$work/s" >/dev/null
    took=$(python3 - "$(cat pid)" "$work/pid" "$work/d.raw" <<'END'
import fcntl, os, signal, struct, sys, time
pid, ours, image = int(sys.argv[1]), os.open(sys.argv[2], os.O_RDWR), os.open(sys.argv[3], os.O_RDWR)
F_OFD_GETLK = 36
def held(fd, start=0, length=0):
    return struct.unpack("hhqqi", fcntl.fcntl(fd, F_OFD_GETLK, struct.pack("hhqqi", fcntl.F_WRLCK, 0, start, length, 0)))[0] != fcntl.F_UNLCK
assert held(ours) and held(image)
begin = time.monotonic()
os.kill(pid, signal.SIGTERM)
while held(ours):
    if time.monotonic() - begin > 10: break
early = held(image)
print(int((time.monotonic() - begin) * 1e6), int(early))
END
)
    sum=$((sum + ${took% *})) early=$((early + ${took#* }))
done
echo "it goes in $((sum / 40)) microseconds"
is "a server that has gone has let go of its image" $early 0

echo "$bad went wrong"
exit $bad
