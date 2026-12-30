#!/usr/bin/env bash
# Loads modules of the kernel that a trial needs, on a computer that is thrown away.
#
#   packaging/trial/modules.sh MODULE...
#
# Debian has them all in the package of the kernel. That of the computer of GitHub has a part of them in another package, or in none, so
# they are tried first, and it is only asked for if one is missing. Ends with 2, saying BROKE, if one cannot be had: then
# the trial could not look, which is not a fault of what it tries.
set -uo pipefail
lack() { for m in "$@"; do sudo modprobe "$m" 2>/dev/null || echo "$m"; done; }
missing=$(lack "$@")
if [ -n "$missing" ]; then
    extra=linux-modules-extra-$(uname -r)
    echo "not in this kernel as it came: $(echo $missing); looking for $extra"
    sudo apt-get update -q
    sudo apt-get install -qy "$extra" || echo "$extra cannot be installed"
    missing=$(lack $missing)
fi
if [ -n "$missing" ]; then
    echo "BROKE: the kernel $(uname -r) does not have $(echo $missing), and no package of its distribution brings it"
    exit 2
fi
echo "modules of $(uname -r): $*"
