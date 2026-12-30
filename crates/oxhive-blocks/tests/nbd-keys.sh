#!/usr/bin/env bash
# Own
# TLS with each kind of key that a certificate may have: tests/nbd-keys.sh SHORT TABLE THEIRS
# SHORT: a folder with oxhive-nbd and oxhive-img. TABLE: the same, made without src/crypto/names.rs, so with the table of the library. THEIRS: where the
# programs of the system are. Whatever TABLE takes, SHORT has to take, and what it refuses, refuse. Those of the system say that we are not both wrong.
set -u
short=$1 table=$2 theirs=$3
work=$(mktemp -d); trap 'kill $(jobs -p) 2>/dev/null; rm -rf "$work"' EXIT; cd "$work"
head -c 3000000 /dev/urandom >base.raw
bad=0

# name | how the key is made | whether TABLE has to take it
kinds='rsa2048|RSA -pkeyopt rsa_keygen_bits:2048|yes
rsa3072|RSA -pkeyopt rsa_keygen_bits:3072|yes
rsa4096|RSA -pkeyopt rsa_keygen_bits:4096|yes
rsa1024|RSA -pkeyopt rsa_keygen_bits:1024|any
rsapss|RSA-PSS -pkeyopt rsa_keygen_bits:2048|any
p256|EC -pkeyopt ec_paramgen_curve:P-256|yes
p384|EC -pkeyopt ec_paramgen_curve:P-384|yes
p521|EC -pkeyopt ec_paramgen_curve:P-521|yes
k256|EC -pkeyopt ec_paramgen_curve:secp256k1|any
ed25519|ED25519|yes
ed448|ED448|any
mldsa44|ML-DSA-44|any
mldsa65|ML-DSA-65|any
mldsa87|ML-DSA-87|any'

make() { # name, how
    mkdir "$1" && openssl genpkey -quiet -algorithm $2 -out "$1/server-key.pem" 2>/dev/null || return 1
    openssl genpkey -quiet -algorithm $2 -out ca.key 2>/dev/null &&
        openssl req -x509 -new -key ca.key -days 30 -subj /CN=authority -addext keyUsage=critical,keyCertSign -out "$1/ca-cert.pem" 2>/dev/null &&
        openssl req -new -key "$1/server-key.pem" -subj /CN=localhost -out one.csr 2>/dev/null &&
        openssl x509 -req -in one.csr -CA "$1/ca-cert.pem" -CAkey ca.key -days 30 -extfile <(printf 'subjectAltName=DNS:localhost\nkeyUsage=digitalSignature,keyEncipherment\n') \
            -out "$1/server-cert.pem" 2>/dev/null || return 1
    cp "$1/server-key.pem" "$1/client-key.pem"; cp "$1/server-cert.pem" "$1/client-cert.pem"
}

program() { # folder, nbd or img
    if [ -x "$1/oxhive-$2" ]; then echo "$1/oxhive-$2"; else echo "$1/qemu-$2"; fi
}

one() { # server, client, kind: yes or no
    rm -f s back.raw
    timeout 30 "$(program "$1" nbd)" -k "$work/s" -x n -f raw --object "tls-creds-x509,id=t,endpoint=server,verify-peer=on,dir=$work/$3" --tls-creds t base.raw >server.txt 2>&1 &
    local n=0; while [ ! -S s ] && kill -0 $! 2>/dev/null && [ $((n += 1)) -lt 100 ]; do sleep 0.05; done
    if timeout 20 "$(program "$2" img)" convert --object "tls-creds-x509,id=t,endpoint=client,dir=$work/$3" --image-opts -O raw \
        "driver=nbd,server.type=unix,server.path=$work/s,export=n,tls-creds=t,tls-hostname=localhost" back.raw >client.txt 2>&1 && cmp -s back.raw base.raw; then echo yes; else echo no; fi
    kill $! 2>/dev/null; wait $! 2>/dev/null
}

while IFS='|' read -r name how must; do
    make "$name" "$how" || { echo "-- $name: openssl does not make it"; continue; }
    line="$name:"
    for pair in "table table" "short short" "short theirs" "table theirs" "theirs short" "theirs table" "theirs theirs"; do
        set -- $pair
        got=$(one "${!1}" "${!2}" "$name"); declare "r_$1_$2=$got"; line="$line $1-$2=$got"
    done
    [ "$r_table_table" = "$r_short_short" ] && [ "$r_short_theirs" = "$r_table_theirs" ] && [ "$r_theirs_short" = "$r_theirs_table" ] || { line="$line DIFFERENT"; bad=1; }
    [ "$must" = any ] || [ "$r_short_short$r_short_theirs$r_theirs_short" = yesyesyes ] || { line="$line NOT TAKEN: $(tail -n 1 client.txt server.txt | tr '\n' ' ')"; bad=1; }
    echo "$line"
done <<<"$kinds"
exit $bad
