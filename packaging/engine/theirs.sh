#!/usr/bin/env bash
# Judges a program of ours with the tests of QEMU 10.0.16, as they are. They are GPL and stay outside this repository, and nothing of them is shown: only names and results.
#
#   docker run --rm --device /dev/kvm -v "$PWD:/src" -w /src debian:13 bash packaging/engine/theirs.sh FOLDER PROGRAMS OUT [FAMILY...]
#
# FOLDER: where the tests are built, once. PROGRAMS: a folder with ours, under the names that QEMU gives to its own: `qemu-system` for all the qemu-system-*, and
# qemu-img, qemu-io and so on when there are; `qemu-user` for the programs of Linux of all architectures (qemu-x86_64, qemu-aarch64...). OUT: the results. FAMILY: qtest, qtest/x86_64, qtest/x86_64/qmp-test... Without any, all.
set -euo pipefail
[ -e /.dockerenv ] && [ "$(id -u)" = 0 ] && grep -q '^VERSION_CODENAME=trixie$' /etc/os-release || { echo "it only runs as root in a container of Debian 13: see the beginning of this file" >&2; exit 1; }
own=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=$(realpath -m "${1:?the folder of the tests}") ours=$(realpath -e "${2:?the folder with our programs}") out=$(realpath -m "${3:?where the results go}")
shift 3
export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8
cases=$own/../../docs/engine-specs/CASES.tsv
mkdir -p "$work" "$out"
mapfile -t wanted < <(python3 -B "$own/theirs.py" programs "$cases" "$@" 2>/dev/null || { apt-get -qq update >&2; apt-get -qq install -y --no-install-recommends python3 >/dev/null; python3 -B "$own/theirs.py" programs "$cases" "$@"; })
# Of the translator, those for which there is a program of ours.
targets=()
for t in $(python3 -B "$own/theirs.py" targets "$cases" "$@"); do
    case $t in
        *-softmmu) [ -e "$ours/qemu-system" ] || [ -e "$ours/qemu-system-${t%-softmmu}" ] || continue ;;
        *) [ -e "$ours/qemu-user" ] || [ -e "$ours/qemu-${t%-linux-user}" ] || continue ;;
    esac
    targets+=("$t")
done
functional=$(python3 -B "$own/theirs.py" functional "$cases" "$@")
compgen -G "$ours/qemu-system*" >/dev/null || functional=0
# The package with the compiler of each architecture, and that with its C library. Those that Debian does not have are not run yet: hexagon, microblaze, xtensa, tricore.
declare -A compiler=([aarch64]=aarch64-linux-gnu:arm64 [alpha]=alpha-linux-gnu:alpha [arm]=arm-linux-gnueabihf:armhf [armeb]=arm-linux-gnueabihf:armhf [hppa]=hppa-linux-gnu:hppa
    [i386]=i686-linux-gnu:i386 [loongarch64]=loongarch64-linux-gnu:loong64 [m68k]=m68k-linux-gnu:m68k [mips]=mips-linux-gnu:mips [mipsel]=mipsel-linux-gnu:mipsel
    [mips64]=mips64-linux-gnuabi64:mips64 [mips64el]=mips64el-linux-gnuabi64:mips64el [ppc]=powerpc-linux-gnu:powerpc [ppc64]=powerpc64-linux-gnu:ppc64 [ppc64le]=powerpc64le-linux-gnu:ppc64el
    [riscv64]=riscv64-linux-gnu:riscv64 [s390x]=s390x-linux-gnu:s390x [sh4]=sh4-linux-gnu:sh4 [sparc]=sparc64-linux-gnu:sparc64 [sparc64]=sparc64-linux-gnu:sparc64)
if [ "${#wanted[@]}" != 0 ] || [ "${#targets[@]}" != 0 ] || [ "$functional" != 0 ]; then
    began=$SECONDS
    sed 's/^Types: deb$/Types: deb-src/' /etc/apt/sources.list.d/debian.sources >/etc/apt/sources.list.d/source.sources
    apt-get -qq update
    apt-get -qq build-dep -y --no-install-recommends qemu >/dev/null
    apt-get -qq install -y --no-install-recommends build-essential curl gpg gpgv dirmngr xz-utils bzip2 python3 python3-venv python3-pip git libgvnc-1.0-dev dbus >/dev/null
    if [ "${#targets[@]}" != 0 ]; then
        apt-get -qq install -y --no-install-recommends gdb-multiarch libc6-dev >/dev/null
        for a in $(printf '%s\n' "${targets[@]%%-*}" | sort -u); do
            c=${compiler[$a]:-}
            [ -n "$c" ] || continue
            apt-get -qq install -y --no-install-recommends "gcc-${c%:*}" "libc6-dev-${c#*:}-cross" >/dev/null 2>&1 || echo "there is no compiler for $a"
            # Its 32 bits are the other half of that of 64.
            [ "$a" != sparc ] || apt-get -qq install -y --no-install-recommends gcc-multilib-sparc64-linux-gnu >/dev/null 2>&1 || echo "there is no C library for $a"
        done
    fi
    if [ "$functional" != 0 ]; then
        # What their tests call. One that Debian does not have leaves its tests not run, and they say so.
        for a in xorriso mtools cpio zstd ncat swtpm swtpm-tools vulkan-tools tesseract-ocr python3-pil python3-numpy python3-opencv python3-setuptools ca-certificates openssh-client; do
            apt-get -qq install -y --no-install-recommends "$a" >/dev/null 2>&1 || echo "there is no $a"
        done
    fi
    # No line of what the building says is shown: it could be of the source.
    log=$work/build.log
    bash "$own/source.sh" "$work" >"$log" 2>&1 || { echo "the source of the tests did not arrive whole"; exit 1; }
    mkdir -p "$work/build"
    cd "$work/build"
    [ -e build.ninja ] || ../qemu/configure --disable-docs --disable-debug-info --disable-werror --disable-containers --cross-prefix-loongarch64=loongarch64-linux-gnu- --cross-prefix-ppc64le=powerpc64le-linux-gnu- >>"$log" 2>&1 || { echo "the tests were not configured: whoever may read it has it in build.log"; exit 1; }
    [ "${#wanted[@]}" = 0 ] || ninja "${wanted[@]/#/tests/qtest/}" >>"$log" 2>&1 || { echo "a test was not built: whoever may read it has it in build.log"; exit 1; }
    if [ "$functional" != 0 ]; then
        mapfile -t roms < <(ninja -t targets all | sed -n 's/^\(pc-bios\/[^:]*\.fd\): .*/\1/p')
        ninja test-plugins "${roms[@]}" >>"$log" 2>&1 || { echo "what the functional tests need was not built: whoever may read it has it in build.log"; exit 1; }
    fi
    if [ "${#targets[@]}" != 0 ]; then
        ninja test-plugins >>"$log" 2>&1 || { echo "the plugins of the tests were not built: whoever may read it has it in build.log"; exit 1; }
        for t in "${targets[@]}"; do
            [ -e "tests/tcg/$t/config-target.mak" ] || { echo "$t: there is no compiler"; continue; }
            # One that does not compile is told by itself later: it has no program.
            make -k -j"$(nproc)" -C "tests/tcg/$t" all >>"$log" 2>&1 || echo "$t: some of its programs were not built"
        done
    fi
    echo "${#wanted[@]} programs of tests, and ${#targets[@]} architectures of the translator, built in $((SECONDS - began)) s"
fi
# A folder with the tests, what they read, and no program of QEMU. What they build of it by themselves was not asked for above, and is not brought.
place=$(mktemp -d)
mkdir -p "$place/run/tests/qtest" "$place/traps"
for t in "${wanted[@]}"; do cp "$work/build/tests/qtest/$t" "$place/run/tests/qtest/"; done
if [ "${#wanted[@]}" != 0 ] || [ "${#targets[@]}" != 0 ] || [ "$functional" != 0 ]; then
    cp -rL "$work/build/pc-bios" "$place/run/"
    # Where a program that is installed looks for its firmware: in ../share/qemu from its own folder.
    mkdir -p "$place/share"
    ln -s ../run/pc-bios "$place/share/qemu"
fi
if [ "$functional" != 0 ]; then
    mkdir -p "$place/run/tests/tcg/plugins"
    cp -r "$work/qemu/tests/functional" "$place/run/tests/"
    cp -L "$work"/build/tests/tcg/plugins/*.so "$place/run/tests/tcg/plugins/"
    cp -r "$work/qemu/python" "$place/"
    mkdir -p "$place/run/scripts"
    cp "$work/qemu/scripts/replay-dump.py" "$place/run/scripts/"
    # Those that go back in time with a debugger use it, and Debian does not have it.
    python3 -m pip install -q --no-deps --target "$place/modules" avocado-framework==103.0 >>"$log" 2>&1 || echo "there is no avocado"
fi
if [ "${#wanted[@]}" != 0 ]; then
    cp -rL "$work/build/tests/data" "$place/run/tests/"
    cp "$work/qemu/tests/dbus-vmstate-daemon.sh" "$place/run/tests/"
fi
if [ "${#targets[@]}" != 0 ]; then
    # With their dates, so that nothing is built again.
    mkdir -p "$place/tcg/build/tests" "$place/tcg/source/tests" "$place/tcg/source/configs"
    cp -aL "$work/build/tests/tcg" "$place/tcg/build/tests/"
    cp -a "$work/qemu/tests/tcg" "$work/qemu/tests/guest-debug" "$place/tcg/source/tests/"
    cp -a "$work/qemu/configs/targets" "$place/tcg/source/configs/"
    for t in "$place"/tcg/build/tests/tcg/*-linux-user "$place"/tcg/build/tests/tcg/*-softmmu; do [ -e "$t/config-target.mak" ] || rm -rf "$t"; done
fi
install -m 755 -t "$place" "$own/theirs.py"
install -m 644 -t "$place" "$cases"
[ ! -e "$own/../../docs/engine-specs/EQUALS.tsv" ] || install -m 644 -t "$place" "$own/../../docs/engine-specs/EQUALS.tsv"
[ ! -e "$ours/equals.log" ] || install -m 644 -t "$place" "$ours/equals.log"
cp -r "$ours" "$place/ours"
useradd -m judge 2>/dev/null || true
[ ! -e /dev/kvm ] || chmod 666 /dev/kvm
chown -R judge: "$place"
# What is left of QEMU in this container is closed while the judge looks.
chmod 700 "$work"
cd "$place/run"
status=0
runuser -u judge -- env HOME=/home/judge PART="${PART:-1/1}" MINUTES="${MINUTES:-1000000}" python3 -B "$place/theirs.py" judge "$place" "$@" || status=$?
cp "$place/results.tsv" "$place/results.md" "$out/" 2>/dev/null || cp "$place/soon.tsv" "$out/results.tsv" 2>/dev/null || true
exit "$status"
