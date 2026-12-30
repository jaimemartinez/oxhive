#!/bin/sh
# What is measured, inside the guest (as its first process) or in a changed root of the node.
#   guest.sh SETS PROCESSORS SECONDS [DRIVE] [ADDRESS PORT]     as the first process it reads them from trial=
export PATH=/usr/sbin:/usr/bin:/sbin:/bin HOME=/root TMPDIR=/tmp
if [ $$ = 1 ]; then
    mount -t proc proc /proc; mount -t sysfs sys /sys; mount -t devtmpfs dev /dev 2>/dev/null; mount -t tmpfs tmp /tmp
    for w in $(cat /proc/cmdline); do case $w in
        trial=*) set -- $(echo "${w#trial=}" | tr , ' ') ;;
        address=*) ip link set lo up; ip link set eth0 up; ip addr add "${w#address=}" dev eth0 ;;
    esac; done
    echo "READY"
    FIRST=1
fi
sets=$1 n=$2 s=$3 drive=$4 host=$5 port=$6
w=/trial/work
one() { "$w" "$@" 2>&1; }
both() { one "$1" 1 "$s"; [ "$n" -gt 1 ] && one "$1" "$n" "$s"; }
ssl() { # The last field of the last line with results: bytes in a second.
    command -v openssl >/dev/null || { echo "no openssl here"; return; }
    openssl speed -elapsed -mr -seconds "$s" -bytes 16384 -evp "$1" 2>/dev/null |
        awk -F: -v n="$1" '/^\+F/ { v = $NF } END { if (v) printf "R %s %.3f MiB/s\n", n, v / 1048576; else print n " gave no result" }'
}
case $sets in profile:*)
    # One work alone for hotspots.py, which ends the machine itself.
    k=${sets#profile:}
    cc() { one time compile gcc -O2 -c /trial/big.c -o /tmp/big.o; }
    [ "$k" = compile-again ] && cc
    echo "WORKING"
    case $k in
        start) ;;
        compile) cc ;;
        compile-again) cc; cc; cc; cc ;;
        sha256|aes-128-gcm) ssl "$k" ;;
        *) one "$k" 1 "$s" ;;
    esac
    echo "DONE"; while :; do sleep 100; done ;;
esac
case $sets in exact*) /trial/exact $(echo "${sets#exact}" | tr : ' ') ;; esac
case $sets in *cpu*)
    echo "INFO $(uname -mr), pages of $(getconf PAGESIZE 2>/dev/null || echo unknown), meltdown: $(cat /sys/devices/system/cpu/vulnerabilities/meltdown), $(grep -m1 -E '^(Features|flags)' /proc/cpuinfo | tr -d '\t' | cut -c1-600)"
    both integer; both float
    one calls 1 "$s"; one copy 1 "$s"; one chase 1 "$s"; one syscall 1 "$s"
    one fork 1 "$s"; one exec 1 "$s"; one switch 1 "$s"; [ "$n" -gt 1 ] && one atomic "$n" "$s"
    ssl sha256; ssl aes-128-gcm
    if command -v gcc >/dev/null; then one time compile gcc -O2 -c /trial/big.c -o /tmp/big.o; else echo "no gcc here"; fi ;;
esac
case $sets in *build*) one time compile gcc -O2 -c /trial/big.c -o /tmp/big.o ;; esac
case $sets in *atomic*)
    # Alone, and then all of them on the same number, which is mostly the caches of the node passing it around.
    one atomic 1 3; [ "$n" -gt 1 ] && one atomic "$n" 3 ;;
esac
case $sets in *disk*)
    for k in seqread seqwrite; do one $k 1 "$s" "$drive"; done
    for k in randread randwrite; do one $k 1 "$s" "$drive"; one $k 8 "$s" "$drive"; done ;;
esac
case $sets in *net*) for k in send receive round; do one $k 1 "$s" "$host" "$port"; done ;; esac
echo "FINISHED"
[ -n "$FIRST" ] && { sync; poweroff -f; }
