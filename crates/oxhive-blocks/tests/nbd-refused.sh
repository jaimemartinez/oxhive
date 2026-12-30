#!/bin/bash
# What a person reads, and with which code the program ends, when TLS says no: the programs of Debian and ours, in the four pairs.
# nbd-refused.sh OURS OTHERS WORK, where OURS and OTHERS are folders with qemu-img and qemu-nbd.
#
# Ours sends the alert that the standard has for each case, and the others close the connection. RFC 8446, 6.2: whoever ends a greeting with an error should
# send the alert of that error before it closes. And 6.1: without a goodbye the end cannot be told from somebody in between who cuts the connection. That is
# what the client of the others tells the person: that it "was non-properly terminated", which is also what a net that fails looks like.
set -u
ours=$1 others=$2 work=$3 bad=0
mkdir -p "$work" && cd "$work" || exit 1

authority() { # folder, name
    mkdir -p "$1"
    certtool --generate-privkey --outfile "$1/ca-key.pem" 2>/dev/null
    printf 'cn = %s\nca\ncert_signing_key\n' "$2" >ca.info
    certtool --generate-self-signed --load-privkey "$1/ca-key.pem" --template ca.info --outfile "$1/ca-cert.pem" 2>/dev/null
}
certificates() { # folder, authority
    mkdir -p "$1"; cp "$2/ca-cert.pem" "$1/"
    for side in server client; do
        certtool --generate-privkey --outfile "$1/$side-key.pem" 2>/dev/null
        certtool --generate-certificate --load-ca-certificate "$2/ca-cert.pem" --load-ca-privkey "$2/ca-key.pem" --load-privkey "$1/$side-key.pem" \
            --template one.info --outfile "$1/$side-cert.pem" 2>/dev/null
    done
}
printf 'cn = one\ndns_name = localhost\ntls_www_server\ntls_www_client\nsigning_key\nencryption_key\n' >one.info
authority A one-authority; authority B another; authority C one-authority
certificates good A; certificates stranger B; certificates twin C
psktool -u one -p good/keys.psk >/dev/null 2>&1; psktool -u one -p stranger/keys.psk >/dev/null 2>&1; psktool -u two -p twin/keys.psk >/dev/null 2>&1
truncate -s 1M d.raw

no_one='The TLS connection was non-properly terminated\.'
alert='A TLS fatal alert has been received'
# Who writes first after the greeting finds the connection closed before it reads why.
late="(Failed to send option request header: Unable to write to socket: Broken pipe|Failed to read option reply: Cannot read from TLS channel: $alert\.)"

# case, words of the server, those of the client, and for each pair what the client and the server say. Pairs: server, client.
try() {
    local what=$1 server=$2 client=$3 name=$4 pair s c p said told ended
    shift 4
    echo "== $what"
    for pair in "others others" "others ours" "ours others" "ours ours"; do
        read -r s c <<<"$pair"
        rm -f s told
        "${!s}/qemu-nbd" -t -e 4 -k "$work/s" -f raw --tls-creds t --object $server d.raw 2>told & p=$!
        for _ in $(seq 100); do [ -S s ] && break; sleep 0.05; done
        said=$(timeout -s KILL 20 "${!c}/qemu-img" info --object "$client" --image-opts "driver=nbd,path=$work/s,tls-creds=t$name" 2>&1 >/dev/null </dev/null); ended=$?
        for _ in $(seq 40); do [ -s told ] && break; sleep 0.05; done
        kill -9 $p; wait $p 2>/dev/null
        said=${said#qemu-img: Could not open*\': } told=$(sed 's/^qemu-nbd: option negotiation failed: //' told)
        printf '  server %-6s client %-6s ends with %s\n    who asks:  %s\n    who gives: %s\n' "$s" "$c" "$ended" "$said" "$told"
        if [ "$ended" != 1 ] || ! [[ $said =~ ^$1$ ]] || ! [[ $told =~ ^$2$ ]]; then
            bad=$((bad + 1)); printf '##### not what was expected:\n    %s\n    %s\n' "$1" "$2"
        fi
        shift 2
    done
}

keys() { echo "tls-creds-psk,id=t,endpoint=$1,dir=$work/$2"; }
signed() { echo "tls-creds-x509,id=t,endpoint=$1,dir=$work/$2"; }
wrong='TLS handshake failed: An illegal parameter has been received\.'
shake='TLS handshake failed:'
channel='Cannot read from TLS channel:'
cut="Failed to read opts magic: $channel $no_one"

# The same alert for both, or a stranger learns which names there are.
for who in "stranger,username=one" "twin,username=two"; do
    try "a shared key that is not right: $who" "$(keys server good)" "$(keys client "$who")" "" \
        "$shake $no_one" "$wrong" "$shake $no_one" "$wrong" "$shake $alert\." "$wrong" "$shake $alert: decrypt error\." "$wrong"
done
denied='TLS x509 authz check for CN=one is denied'
try "a client that is known and not let in" "$(signed server good) --object authz-simple,id=a,identity=CN=no --tls-authz a" "$(signed client good)" ,tls-hostname=localhost \
    "Failed to (read option reply: $channel $no_one|send option request header: Unable to write to socket: Broken pipe)" "$denied" \
    "Failed to read option reply: $channel $no_one" "$denied" "$late" "$denied" "Failed to read option reply: $channel $alert: access denied\." "$denied"
other='Certificate does not match the hostname other'
try "a server with another name" "$(signed server good)" "$(signed client good)" ,tls-hostname=other \
    "$other" "$cut" "$other" "$shake $alert\." "$other" "$cut" "$other" "$shake $alert: bad certificate\."
issuer="The certificate hasn't got a known issuer"
nobody='Verify failed: No certificate was found\.'
try "a server of another authority" "$(signed server good)" "$(signed client stranger)" ,tls-hostname=localhost \
    "$issuer" "$nobody" "$issuer" "$shake $alert\." "$issuer" "$nobody" "$issuer" "$shake $alert: unknown CA\."
nameless='No hostname for certificate validation'
try "nobody says which name the server has to have" "$(signed server good)" "$(signed client good)" "" \
    "$nameless" "$cut" "$nameless" "$shake $alert\." "$nameless" "$cut" "$nameless" "$shake $alert: access denied\."
# rustls says the same of a certificate of another authority with this name and of somebody who has not the key of what they show. If that changes, it is seen here.
bad_one="$shake invalid peer certificate: BadSignature"
try "an authority with the same name and another key" "$(signed server good)" "$(signed client twin)" ,tls-hostname=localhost \
    "$issuer" "$issuer" "$bad_one" "$shake $alert\." "$issuer" "$bad_one" "$bad_one" "$shake $alert: decrypt error\."
echo "$bad went wrong"
exit $bad
