#!/usr/bin/env bash
# Brings the source of the QEMU that our engine is measured against, and checks who signed it. It is GPL: it stays outside this repository.
#
#   packaging/engine/source.sh FOLDER      leaves FOLDER/qemu.tar.xz and FOLDER/qemu
#
# Whoever writes the engine does not run this: see docs/engine-specs/RECORD.md.
set -euo pipefail
version=10.0.16
sum=6b7fb4f4b68a5c499daf711ef5f73e6a0577f050ab95d49377459e67bbb41812
# Who signs what QEMU publishes, as https://www.qemu.org/download/ says.
signer=CEACC9E15534EBABB82D3FA03353C9CEF108B584
at=${1:?the folder where it goes}
mkdir -p "$at"
cd "$at"
for f in qemu.tar.xz qemu.tar.xz.sig; do
    [ -s "$f" ] || curl -fsSL --retry 5 -o "$f" "https://download.qemu.org/qemu-$version${f#qemu}"
done
echo "$sum  qemu.tar.xz" | sha256sum --check --strict
if command -v gpg >/dev/null && command -v gpgv >/dev/null; then
    home=$(mktemp -d)
    if gpg --homedir "$home" --batch --quiet --keyserver hkps://keys.openpgp.org --recv-keys "$signer" 2>/dev/null && gpg --homedir "$home" --batch --export "$signer" >"$home/keys" && [ -s "$home/keys" ]; then
        gpgv --keyring "$home/keys" --status-fd 3 qemu.tar.xz.sig qemu.tar.xz 3>"$home/said" 2>/dev/null
        grep -q "^\[GNUPG:\] VALIDSIG $signer " "$home/said" && echo "signed by $signer"
    else
        echo "the key of the signer did not arrive: only the sum was checked"
    fi
fi
[ -d qemu ] || { mkdir qemu.new && tar -xJf qemu.tar.xz --strip-components=1 -C qemu.new && mv qemu.new qemu; }
