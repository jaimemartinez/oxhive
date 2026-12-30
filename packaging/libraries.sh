#!/bin/sh
# libraries.sh: fails if a library of Cargo.lock has a published advisory, was taken back or comes from another place
# (deny.toml says what is accepted and why). The program that looks is always the same one, known by its sum.
set -eu
cd "$(dirname "$0")/.."
version=0.22.3
sum=f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c
name=cargo-deny-$version-x86_64-unknown-linux-musl
at=$(mktemp -d)
trap 'rm -rf "$at"' EXIT
curl -fsSL --proto '=https' --retry 3 -o "$at/deny.tar.gz" "https://github.com/EmbarkStudios/cargo-deny/releases/download/$version/$name.tar.gz"
echo "$sum  $at/deny.tar.gz" | sha256sum -c --quiet
tar -xzf "$at/deny.tar.gz" -C "$at" "$name/cargo-deny"
"$at/$name/cargo-deny" --locked check advisories bans sources
