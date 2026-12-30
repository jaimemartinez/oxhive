#!/bin/sh
# From Oxhive: the C and C++ compilers of a system for ARM, as programs of the kernel's own kind. They write the same code for ARM and
# need no translation. They are the cross compilers of the same distribution and version, in a folder of their own; what they
# read (headers and libraries) is that of this system.
#     oxhive-arm-compiler on | off | status
set -eu
here=/usr/lib/oxhive-native bin=/usr/local/bin
export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8
case $(dpkg --print-architecture) in
    arm64) t=aarch64-linux-gnu ;;
    armhf) t=arm-linux-gnueabihf ;;
    *) echo "This system is not for ARM" >&2; exit 1 ;;
esac
off() {
    for f in "$bin"/*; do
        case $(readlink "$f" 2>/dev/null) in $here/*) rm -f "$f" ;; esac
    done
    rm -rf $here
}
case ${1:-status} in
    status) if [ -x $here/run ]; then echo "on: $($bin/gcc --version | head -1)"; else echo off; fi; exit 0 ;;
    off) off; exit 0 ;;
    on) ;;
    *) echo "usage: oxhive-arm-compiler on | off | status" >&2; exit 2 ;;
esac
[ "$(id -u)" = 0 ] || { echo "Only root can change it" >&2; exit 1; }
get() { apt-get -q -o DPkg::Lock::Timeout=600 -o Acquire::Retries=5 "$@"; }
get update
get install -y --no-install-recommends gcc g++ busybox-static:amd64
v=$(basename "$(readlink -f /usr/bin/gcc)"); v=${v##*-}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
chmod 755 "$tmp"
(cd "$tmp" && get download "gcc-$v-$t:amd64" "cpp-$v-$t:amd64" "g++-$v-$t:amd64" "binutils-$t:amd64")
libs=$(for d in "$tmp"/*.deb; do dpkg-deb -f "$d" Depends | tr ',' '\n' | sed 's/|.*//; s/(.*//; s/ //g'; done | grep -e '^lib' -e '^zlib' | grep -v -e -cross -e -dev | sort -u | sed 's/$/:amd64/')
# shellcheck disable=SC2086
get install -y --no-install-recommends $libs
off
mkdir -p $here
for d in "$tmp"/*.deb; do dpkg-deb -x "$d" $here; done
rm -rf $here/usr/share
# What belongs to the code that is made is that of this system, so that there is one of each thing.
lib=$here/usr/lib/gcc-cross/$t/$v
for f in "/usr/lib/gcc/$t/$v"/*; do
    n=$(basename "$f")
    [ "$n" = plugin ] || { rm -rf "${lib:?}/$n"; ln -s "$f" "$lib/$n"; }
done
mkdir -p "$here/usr/$t/include/c++"
ln -sfn "/usr/include/c++/$v" "$here/usr/$t/include/c++/$v"
cat >$here/run <<EOF
#!$(command -v busybox) sh
# What is asked for "this processor" only its own compiler knows: the kernel's kind is another.
n=\${0##*/}
local=/usr/local/include more=/usr/include/$t/c++/$v
for a; do case \$a in -m*=native) exec /usr/bin/\$n "\$@" ;; -nostdinc) local= more= ;; -nostdinc++) more= ;; esac; done
export LD_LIBRARY_PATH=$here/usr/lib/x86_64-linux-gnu
b=\${n#$t-}; b=\${b%-$v}
case \$b in cc) b=gcc ;; c++) b=g++ ;; esac
case \$b in
    g++) exec $here/usr/bin/$t-g++-$v \${more:+-isystem \$more} \${local:+-isystem \$local} "\$@" ;;
    gcc | cpp) exec $here/usr/bin/$t-\$b-$v \${local:+-isystem \$local} "\$@" ;;
    *) exec $here/usr/bin/$t-\$b "\$@" ;;
esac
EOF
chmod 755 $here/run
# Not `as` nor `ld`: the compiler of this system would find them, and `ld` cannot load its part for ARM.
for n in gcc g++ cpp ar nm ranlib strip objcopy objdump readelf; do
    for f in "$n" "$t-$n" "$n-$v" "$t-$n-$v"; do
        [ ! -e "/usr/bin/$f" ] || ln -sfn $here/run "$bin/$f"
    done
done
for n in cc c++; do ln -sfn $here/run "$bin/$n"; done
