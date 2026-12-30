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
    is "the same with another password" no "client-key.pem"
    grep -q "another\|sesame" client.said && { bad=$((bad + 1)); echo "##### the password is told"; }
    try "$others" "$server" "$ours" "--object $client/$dir" $named
    is "the same without any" no "client-key.pem"
    try "$ours" "--object secret,id=w,file=$work/pw --object tls-creds-x509,id=t,endpoint=server,dir=$work/$dir,passwordid=w --tls-creds t" "$others" "--object $client/good" $named
    is "the same in a server" yes "file format: nbd"
done
try "$others" "$server" "$ours" "--object secret,id=w,file=$work/pw --object $client/good,passwordid=w" $named
is "a password for a key that has none" yes "file format: nbd"
try "$others" "$server" "$ours" "--object $client/locked1,passwordid=nobody" $named
is "a password that is not there" no "No secret with id 'nobody'"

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
for p in bogus NORMAL:bogus NORMAL:-VERS-ALL SECURE256; do
    try "$others" "$server" "$ours" "--object $client/good,priority=$p" $named
    is "priority $p" no "$p"
done
echo "$bad went wrong"
exit $bad
