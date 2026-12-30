#!/bin/bash
# Keys of TLS that have a password, and the words of `priority`, with our programs and with those of the system in both ends.
# nbd-keys.sh OURS OTHERS WORK, where OURS and OTHERS are folders with qemu-img and qemu-nbd. It needs openssl, certtool and psktool.
set -u
ours=$1 others=$2 work=$3 bad=0
mkdir -p "$work" && cd "$work" || exit 1
work=$PWD
quiet() { "$@" >/dev/null 2>&1 || { echo "$* failed"; exit 1; }; }
mkdir -p good
quiet certtool --generate-privkey --outfile good/ca-key.pem
printf 'cn = authority\nca\ncert_signing_key\n' >ca.info
quiet certtool --generate-self-signed --load-privkey good/ca-key.pem --template ca.info --outfile good/ca-cert.pem
printf 'cn = one\ndns_name = localhost\ntls_www_server\ntls_www_client\nsigning_key\nencryption_key\n' >one.info
for side in server client; do
    quiet certtool --generate-privkey --key-type rsa --bits 2048 --outfile good/$side-key.pem
    quiet certtool --generate-certificate --load-ca-certificate good/ca-cert.pem --load-ca-privkey good/ca-key.pem --load-privkey good/$side-key.pem \
        --template one.info --outfile good/$side-cert.pem
done
quiet psktool -u qemu -p good/keys.psk
truncate -s 1M d.raw
printf 'open sesame' >pw
printf 'another' >pw2

# Which server, its words, which client, its object and the name: sets `code`, and leaves what each one said in `client.said` and `server.said`.
try() {
    rm -f s
    # shellcheck disable=SC2086
    "$1/qemu-nbd" -t -k "$work/s" -f raw $2 d.raw 2>server.said & pid=$!
    for _ in $(seq 100); do [ -S s ] && break; kill -0 $pid 2>/dev/null || break; sleep 0.05; done
    # shellcheck disable=SC2086
    timeout -s KILL 10 "$3/qemu-img" info $4 --image-opts "driver=nbd,path=$work/s,tls-creds=t$5" </dev/null >client.said 2>&1
    code=$?
    kill $pid 2>/dev/null
    wait $pid 2>/dev/null
}
# What, whether it has to go well, a text that has to be in what the client says, or in what the server does.
is() {
    if [ "$([ $code = 0 ] && echo yes || echo no)" = "$2" ] && cat client.said server.said | grep -qF -- "$3"; then echo "as it should: $1"
    else bad=$((bad + 1)); echo "##### $1: $code"; cat client.said server.said; fi
}
server="--object tls-creds-x509,id=t,endpoint=server,dir=$work/good --tls-creds t"
client=tls-creds-x509,id=t,endpoint=client,dir=$work
named=,tls-hostname=localhost

n=0
for how in "pkcs8 -topk8" "pkcs8 -topk8 -v2 aes-128-cbc -v2prf hmacWithSHA1" "pkcs8 -topk8 -v2 des3" "pkcs8 -topk8 -scrypt" "rsa -traditional -aes256"; do
    n=$((n + 1)) dir=locked$n
    mkdir -p $dir; cp good/*.pem $dir/
    # shellcheck disable=SC2086
    for side in server client; do quiet openssl $how -passout file:pw -in good/$side-key.pem -out $dir/$side-key.pem; done
    try "$others" "$server" "$ours" "--object secret,id=w,file=$work/pw --object $client/$dir,passwordid=w" $named
    is "a key of 'openssl $how' with its password" yes "file format: nbd"
    try "$others" "$server" "$ours" "--object secret,id=w,file=$work/pw2 --object $client/$dir,passwordid=w" $named
    is "the same with another password" no "$dir/client-key.pem': Decryption has failed."
    grep -q "another\|sesame" client.said && { bad=$((bad + 1)); echo "##### the password is told"; }
    try "$others" "$server" "$ours" "--object $client/$dir" $named
    is "the same without any" no "$dir/client-key.pem': Decryption has failed."
    try "$ours" "--object secret,id=w,file=$work/pw --object tls-creds-x509,id=t,endpoint=server,dir=$work/$dir,passwordid=w --tls-creds t" "$others" "--object $client/good" $named
    is "the same in a server" yes "file format: nbd"
done
try "$others" "$server" "$ours" "--object secret,id=w,file=$work/pw --object $client/good,passwordid=w" $named
is "a password for a key that has none" yes "file format: nbd"
try "$others" "$server" "$ours" "--object $client/locked1,passwordid=nobody" $named
is "a password that is not there" no "No secret with id 'nobody'"

# A client that does not look at the server, because it was told so: another authority and another name. And the same without having been told.
mkdir -p stranger; cp good/client-*.pem stranger/
quiet certtool --generate-privkey --outfile other-key.pem
quiet certtool --generate-self-signed --load-privkey other-key.pem --template ca.info --outfile stranger/ca-cert.pem
for c in "$ours" "$others"; do
    for name in "$named" ,tls-hostname=another ""; do
        try "$others" "$server" "$c" "--object $client/stranger,sanity-check=off,verify-peer=off" "$name"
        is "$c does not check the server, with the name '$name'" yes "file format: nbd"
        [ "$c" = "$ours" ] && is "and it says so" yes "do not check the server"
        try "$others" "$server" "$c" "--object $client/stranger,sanity-check=off" "$name"
        is "$c checks the server, with the name '$name'" no "certificate"
    done
done

# The certificates count as they were when the object was made. The keys that are shared are read again, here and there.
for s in "$ours" "$others"; do
    for kind in x509 psk; do
        rm -rf gone; cp -r good gone; rm -f s
        "$s/qemu-nbd" -t -k "$work/s" -f raw --object "tls-creds-$kind,id=t,endpoint=server,dir=$work/gone" --tls-creds t d.raw 2>server.said & pid=$!
        for _ in $(seq 100); do [ -S s ] && break; sleep 0.05; done
        rm -r gone
        timeout -s KILL 10 "$others/qemu-img" info --object "tls-creds-$kind,id=t,endpoint=client,dir=$work/good" \
            --image-opts "driver=nbd,path=$work/s,tls-creds=t$([ $kind = x509 ] && echo $named)" </dev/null >client.said 2>&1
        code=$?
        kill $pid; wait $pid 2>/dev/null
        if [ $kind = x509 ]; then is "$s, $kind, without its files" yes "file format: nbd"; else is "$s, $kind, without its files" no ""; fi
    done
done

only2=NORMAL:-VERS-ALL:+VERS-TLS1.2 only3=NORMAL:-VERS-ALL:+VERS-TLS1.3
old=NORMAL:-SIGN-ML-DSA-65:-SIGN-ML-DSA-44:-SIGN-ML-DSA-87:-GROUP-X25519-MLKEM768:-GROUP-SECP256R1-MLKEM768:-GROUP-SECP384R1-MLKEM1024
psk="--object tls-creds-psk,id=t,endpoint=server,dir=$work/good" key=tls-creds-psk,id=t,endpoint=client,dir=$work/good
for pair in "$ours $others" "$others $ours" "$ours $ours"; do
    read -r s c <<<"$pair"
    words=("NORMAL" "$only2" "$only3")
    # Those of the system may be older than these words.
    [ "$c" = "$ours" ] && words+=("$old")
    for p in "${words[@]}"; do
        try "$s" "$server" "$c" "--object $client/good,priority=$p" $named
        is "$pair, certificates, priority $p" yes "file format: nbd"
        try "$s" "$psk --tls-creds t" "$c" "--object $key,priority=$p" ""
        is "$pair, a shared key, priority $p" yes "file format: nbd"
    done
    # If a word did nothing, these would understand each other.
    try "$s" "--object tls-creds-x509,id=t,endpoint=server,dir=$work/good,priority=$only2 --tls-creds t" "$c" "--object $client/good,priority=$only3" $named
    is "$pair, certificates, no version in both" no "TLS"
    try "$s" "$psk,priority=$only3 --tls-creds t" "$c" "--object $key,priority=$only2" ""
    is "$pair, a shared key, no version in both" no "TLS"
done
for p in bogus NORMAL:bogus NORMAL:-VERS-ALL NONE; do
    try "$others" "$server" "$ours" "--object $client/good,priority=$p" $named
    is "priority $p" no "$p"
done
# What nobody here has: said, and not left for something weaker.
for w in +RSA +AES-256-CCM +VERS-TLS1.1 +GROUP-FFDHE2048 +SHA1 %COMPAT; do
    try "$others" "$server" "$ours" "--object $client/good,priority=NORMAL:$w" $named
    is "the word $w" no "'$w' is not supported"
done
# The other words mean the same as in the programs of the system: with keys of several strengths, each one is let in or not by both.
for k in "rsa --bits 3072" "ecdsa --curve secp256r1" "ecdsa --curve secp384r1"; do
    dir="key ${k##* }" dir=${dir// /-}
    mkdir -p $dir
    # shellcheck disable=SC2086
    quiet certtool --generate-privkey --key-type $k --outfile $dir/ca-key.pem
    quiet certtool --generate-self-signed --load-privkey $dir/ca-key.pem --template ca.info --outfile $dir/ca-cert.pem
    for side in server client; do
        # shellcheck disable=SC2086
        quiet certtool --generate-privkey --key-type $k --outfile $dir/$side-key.pem
        quiet certtool --generate-certificate --load-ca-certificate $dir/ca-cert.pem --load-ca-privkey $dir/ca-key.pem --load-privkey $dir/$side-key.pem \
            --template one.info --outfile $dir/$side-cert.pem
    done
done
of=tls-creds-x509,id=t,endpoint=server,dir=$work
# GnuTLS finds nothing for a shared key with this cipher alone, and OpenSSL does. That nothing weaker is taken there is proved in src/nbd/tls.rs.
ours_too() {
    [ "$kind $p" = "psk NORMAL:-CIPHER-ALL:+AES-256-GCM" ] && echo yes || echo $as
}
# With certificates there are no groups of numbers here, and theirs connects with them: it is said as missing in docs/BLOCKS.md. It has to be refused with its reason.
with_curves() {
    [ "$p" = NORMAL:-GROUP-EC-ALL ] && echo no || echo $as
}
no_group() {
    [ "$p" = NORMAL:-GROUP-EC-ALL ] && echo "no group to agree on a key is left"
}
for p in LEGACY PERFORMANCE PFS SECURE128 SECURE192 SECURE256 SECURE256:+AES-128-GCM SUITEB128 SUITEB192 NORMAL:%PROFILE_HIGH NORMAL:-CIPHER-ALL:+AES-256-GCM \
    NORMAL:-KX-ALL NORMAL:-GROUP-ALL:+GROUP-SECP384R1 NORMAL:-GROUP-DH-ALL NORMAL:-GROUP-EC-ALL NORMAL:%SERVER_PRECEDENCE NORMAL:-SHA1:-RSA:-AES-128-CBC NORMAL:%FORCE_SESSION_HASH \
    NONE:+VERS-TLS1.3:+AES-256-GCM:+AEAD:+SIGN-ALL:+GROUP-ALL:+CTYPE-ALL:+COMP-NULL; do
    for dir in good key-3072 key-secp256r1 key-secp384r1; do
        try "$others" "--object $of/$dir --tls-creds t" "$others" "--object $client/$dir,priority=$p" $named
        as=$([ $code = 0 ] && echo yes || echo no)
        try "$others" "--object $of/$dir --tls-creds t" "$ours" "--object $client/$dir,priority=$p" $named
        is "the client, $dir, $p" "$(with_curves)" "$(no_group)"
        try "$others" "--object $of/$dir,priority=$p --tls-creds t" "$others" "--object $client/$dir" $named
        as=$([ $code = 0 ] && echo yes || echo no)
        try "$ours" "--object $of/$dir,priority=$p --tls-creds t" "$others" "--object $client/$dir" $named
        is "the server, $dir, $p" "$(with_curves)" "$(no_group)"
    done
    case $p in *HASH | NONE*) continue ;; esac
    for kind in psk anon; do
        s="tls-creds-$kind,id=t,endpoint=server" c="tls-creds-$kind,id=t,endpoint=client"
        [ $kind = psk ] && s="$s,dir=$work/good" c="$c,dir=$work/good"
        try "$others" "--object $s --tls-creds t" "$others" "--object $c,priority=$p" ""
        as=$([ $code = 0 ] && echo yes || echo no)
        try "$others" "--object $s --tls-creds t" "$ours" "--object $c,priority=$p" ""
        is "the client, $kind, $p" "$(ours_too client)" ""
        try "$others" "--object $s,priority=$p --tls-creds t" "$others" "--object $c" ""
        as=$([ $code = 0 ] && echo yes || echo no)
        try "$ours" "--object $s,priority=$p --tls-creds t" "$others" "--object $c" ""
        is "the server, $kind, $p" "$(ours_too server)" ""
    done
done
echo "$bad went wrong"
exit $bad
