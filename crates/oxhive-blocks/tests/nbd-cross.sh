#!/bin/bash
# Each client against each server, ours and those of the system, by turns: what they print has to be the same.
# nbd-cross.sh OURS OTHERS WORK, where OURS and OTHERS are folders with qemu-img, qemu-io and qemu-nbd. It needs nbdinfo and nbdcopy too.
set -u
ours=$1 others=$2 work=$3 failed=0 count=0
mkdir -p "$work" && cd "$work" || exit 1

make() {
    rm -f base.raw mid.qcow2 top.qcow2 odd.raw
    truncate -s 1000 odd.raw; printf x | dd of=odd.raw conv=notrunc status=none
    truncate -s 4M base.raw
    dd if=/dev/zero bs=64k count=16 status=none | tr '\0' 'b' | dd of=base.raw conv=notrunc status=none
    "$others/qemu-img" create -q -f qcow2 -b base.raw -F raw mid.qcow2
    "$others/qemu-io" -c 'write -z 512k 192k' -c 'write -P 2 2112k 192k' mid.qcow2 >/dev/null
    "$others/qemu-img" create -q -f qcow2 -b mid.qcow2 -F qcow2 top.qcow2 5M
    "$others/qemu-io" -c 'write -P 3 2M 64k' -c 'write -z 3M 64k' top.qcow2 >/dev/null
    "$others/qemu-img" bitmap --add top.qcow2 b
    "$others/qemu-io" -c 'write -P 4 4M 64k' top.qcow2 >/dev/null
    "$others/qemu-img" bitmap --disable top.qcow2 b
    "$others/qemu-img" snapshot -c one top.qcow2
    "$others/qemu-io" -c 'write -P 5 1M 1M' top.qcow2 >/dev/null
}

serve() { # folder, options
    local folder=$1; shift
    rm -f s
    "$folder/qemu-nbd" -k "$work/s" -x n "$@" 2>>server.err & server=$!
    for _ in $(seq 100); do [ -S s ] && break; sleep 0.05; done
}

# The times and the speeds are never the same, and the programs have names of their own.
clean() { sed -E 's/[0-9.]+ sec \(.*ops\/sec\)/TIME/; s/oxhive-(img|io|nbd)/qemu-\1/g'; }

ask() { # folder of the clients
    local c=$1 u="nbd+unix:///n?socket=$work/s"
    try() { echo "\$ $(basename "$1") ${*:2}"; timeout 30 "$@" </dev/null 2>&1; echo "-> $?"; }
    try "$c/qemu-nbd" -L -k "$work/s"
    try nbdinfo --json "$u"
    for m in base:allocation qemu:allocation-depth qemu:dirty-bitmap:b; do try nbdinfo --map=$m "$u"; done
    try nbdinfo "nbd+unix:///wrong?socket=$work/s"
    try "$c/qemu-img" info "$u"
    try "$c/qemu-img" map --output=json "$u"
    try "$c/qemu-img" map --output=json --image-opts "driver=nbd,server.type=unix,server.path=$work/s,export=n,x-dirty-bitmap=qemu:dirty-bitmap:b"
    try "$c/qemu-io" -r -f raw -c 'read -v 990 34' -c 'read -P 98 0 64k' -c 'read 0 1M' -c 'read 100M 1k' -c flush "$u"
    try "$c/qemu-io" -r -f raw -c 'read 0 1' "nbd+unix:///wrong?socket=$work/s"
    try "$c/qemu-io" -r -f raw -c 'read 0 1' "nbd:unix:$work/s:exportname=n"
    if [ "$2" = rw ]; then
        try "$c/qemu-io" -f raw -c 'write -P 7 1000 24' -c 'write -P 8 700k 2M' -c 'write -z 64k 64k' -c 'write -zu 128k 100k' -c 'discard 1M 64k' -c 'write -f 0 512' \
            -c flush -c 'read -P 7 1000 24' -c 'read -P 0 64k 160k' -c 'write 100M 1k' "$u"
        try "$c/qemu-img" map --output=json "$u"
    fi
    rm -f copy.raw copy2.raw
    try "$c/qemu-img" convert -f raw -O raw "$u" copy.raw
    try nbdcopy "$u" copy2.raw
    cat copy.raw copy2.raw | sha256sum
}

round() { # name, ro or rw, options
    local name=$1 how=$2; shift 2
    for pair in "others others" "ours others" "others ours" "ours ours"; do
        local s=${pair% *} c=${pair#* }
        make
        serve "${!s}" -t "$@"
        ask "${!c}" "$how" | clean >"$name-server-$s-client-$c"
        kill "$server"; wait "$server"
        { echo "server -> $?"; ls s 2>&1; for f in top.qcow2 base.raw odd.raw; do "$others/qemu-img" convert -O raw $f end.raw; sha256sum <end.raw; done; } >>"$name-server-$s-client-$c"
        count=$((count + 1))
        if ! diff -u "$name-server-others-client-others" "$name-server-$s-client-$c" >"$name.diff"; then
            failed=$((failed + 1)); echo "##### $name: server $s, client $c"; head -${LINES_MAX:-120} "$name.diff"
        fi
    done
}

: >server.err
round raw rw -f raw base.raw
round odd rw -f raw odd.raw
round qcow2 rw -f qcow2 --discard=unmap top.qcow2
round readonly ro -r -e 4 -A -B b -D 'some text' -f qcow2 top.qcow2
round snapshot ro -l one -f qcow2 top.qcow2
round offset rw -o 65536 -f raw base.raw
round temporary rw -s -f qcow2 top.qcow2
round detect rw --discard=unmap --detect-zeroes=unmap -n -f raw base.raw
round through rw --cache=writethrough -f qcow2 top.qcow2

# An image made over a disk that another server gives, which had something before.
for s in others ours; do
    for c in others ours; do
        make
        dd if=/dev/urandom of=place.raw bs=1M count=8 status=none
        serve "${!s}" -t -f raw place.raw
        u="nbd+unix:///n?socket=$work/s"
        for how in "convert -f qcow2 -O qcow2 top.qcow2" "convert -c -f qcow2 -O qcow2 top.qcow2" "create -q -f qcow2 -o size=1M"; do
            count=$((count + 1))
            dd if=/dev/urandom of=place.raw bs=1M count=8 conv=notrunc status=none
            if "${!c}/qemu-img" $how "$u" 2>made.err && "$others/qemu-img" check -q "$u" -f qcow2 && { [ "${how%% *}" = create ] || "$others/qemu-img" compare -q -f qcow2 -F qcow2 top.qcow2 "$u"; }; then
                echo "as it should: server $s, client $c, $how"
            else
                failed=$((failed + 1)); echo "##### server $s, client $c, $how"; cat made.err; "$others/qemu-img" check "$u" -f qcow2 2>&1 | tail -5
            fi
        done
        kill "$server"; wait "$server"
    done
done

# With TLS what matters is that they understand each other: what each library says when it does not is its own.
keys() {
    mkdir -p good bad
    psktool -u qemu -p good/keys.psk >/dev/null 2>&1; psktool -u qemu -p bad/keys.psk >/dev/null 2>&1
    certtool --generate-privkey --outfile good/ca-key.pem 2>/dev/null
    printf 'cn = ca\nca\ncert_signing_key\n' >ca.info
    certtool --generate-self-signed --load-privkey good/ca-key.pem --template ca.info --outfile good/ca-cert.pem 2>/dev/null
    printf 'cn = localhost\ndns_name = localhost\ntls_www_server\ntls_www_client\nsigning_key\nencryption_key\n' >one.info
    for side in server client; do
        certtool --generate-privkey --outfile good/$side-key.pem 2>/dev/null
        certtool --generate-certificate --load-ca-certificate good/ca-cert.pem --load-ca-privkey good/ca-key.pem --load-privkey good/$side-key.pem \
            --template one.info --outfile good/$side-cert.pem 2>/dev/null
    done
}

tls() { # what is expected, name, its words
    local want=$1 name=$2 got; shift 2
    got=$(timeout 30 "$@" </dev/null 2>&1); local status=$?
    count=$((count + 1))
    if { [ $status = 0 ] && [ "$want" = good ]; } || { [ $status != 0 ] && [ $status != 124 ] && [ "$want" = bad ]; }; then
        echo "as it should: $name"
    else
        failed=$((failed + 1)); echo "##### $name: $status"; echo "$got" | head -20
    fi
}

make; keys
for s in others ours; do
    for kind in x509 psk anon; do
        serve "${!s}" -t -f raw --object tls-creds-$kind,id=t,endpoint=server,dir=$work/good --tls-creds t base.raw
        for c in others ours; do
            who="$kind, server $s, client $c"
            with() { echo --object "tls-creds-$1,id=t,endpoint=client,dir=$work/$2"; }
            host=(); [ $kind = x509 ] && host=(--tls-hostname localhost)
            tls good "$who" "${!c}/qemu-nbd" -L -k "$work/s" $(with $kind good) --tls-creds t "${host[@]}"
            [ $kind = psk ] && tls bad "$who, another key" "${!c}/qemu-nbd" -L -k "$work/s" $(with psk bad) --tls-creds t
            for wrong in psk anon; do
                [ $wrong != $kind ] && tls bad "$who with $wrong" "${!c}/qemu-nbd" -L -k "$work/s" $(with $wrong good) --tls-creds t
            done
            tls bad "$who, in the clear" "${!c}/qemu-img" info --image-opts "driver=nbd,server.type=unix,server.path=$work/s,export=n"
        done
        place="driver=nbd,server.type=unix,server.path=$work/s,export=n,tls-creds=t"; [ $kind = x509 ] && place="$place,tls-hostname=localhost"
        for c in others ours; do
            tls good "$kind, server $s, client $c, much at once" "${!c}/qemu-io" $(with $kind good) --image-opts \
                -c 'aio_write -P 1 0 1M' -c 'aio_write -P 2 1M 2M' -c 'aio_read 3M 1M' -c aio_flush -c 'read -P 1 0 1M' -c 'read -P 2 1M 2M' "$place"
            tls good "$kind, server $s, client $c, copied" "${!c}/qemu-img" convert $(with $kind good) --image-opts -O raw "$place" tls.raw
            tls good "$kind, server $s, client $c, the same" cmp tls.raw base.raw
            [ $kind = x509 ] && tls bad "$kind, server $s, client $c, another name" "${!c}/qemu-img" info $(with $kind good) --image-opts "${place%=localhost}=other.test"
        done
        kill "$server"; wait "$server"
    done
done
echo "$((count - failed)) of $count are the same"
echo "## what the servers said"; sort server.err | uniq -c | head -40
[ $failed = 0 ]
