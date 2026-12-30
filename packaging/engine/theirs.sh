#!/usr/bin/env bash
# Judges a program of ours with the tests of QEMU 10.0.16, as they are. They are GPL and stay outside this repository, and nothing of them is shown: only names and results.
#
#   packaging/engine/sealed.sh PROGRAMS OUT [FAMILY...]
#
# starts it, in two containers: `theirs.sh fetch` brings everything in one with network, and `theirs.sh judge` compiles and runs in another without it. Both are called with
# FOLDER PROGRAMS OUT [FAMILY...]. FOLDER: where the tests are built, once. PROGRAMS: a folder with ours, under the names that QEMU gives to its own: `qemu-system` for all the qemu-system-*, and
# qemu-img, qemu-io and so on when there are; `qemu-user` for the programs of Linux of all architectures (qemu-x86_64, qemu-aarch64...).
# EXPERIMENTS="PAGE...": also those of docs/engine-specs/experiments/PAGE.json, with the same programs: see experiments.py.
# STATES=1: also how those programs lay out the state of a machine that moves: see states.py.
# REPEAT=N: each case of the translator N times, to find what only fails now and then: see theirs.py.
# With CALIBRATE=1 the programs judged are those of QEMU itself, built here from the same source, and PROGRAMS is where they are left. OUT: the results. FAMILY: qtest, qtest/x86_64, qtest/x86_64/qmp-test... Without any, all.
set -euo pipefail
[ -e /.dockerenv ] && [ "$(id -u)" = 0 ] && grep -q '^VERSION_CODENAME=trixie$' /etc/os-release || { echo "it only runs as root in a container of Debian 13: see the beginning of this file" >&2; exit 1; }
stage=${1:?fetch or judge}
[[ $stage = fetch || $stage = judge ]] || { echo "fetch or judge?" >&2; exit 1; }
shift
own=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=$(realpath -m "${1:?the folder of the tests}") ours=$(realpath -e "${2:?the folder with our programs}") out=$(realpath -m "${3:?where the results go}")
shift 3
export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8
cases=$own/../../docs/engine-specs/CASES.tsv
mkdir -p "$work" "$out"
# Nothing is compiled nor judged if there is a way out of here. It is asked again later, as who judges.
[ "$stage" = fetch ] || python3 -B "$own/closed.py" || { echo "this container is not closed: nothing was judged"; exit 1; }
if [ "$stage" = fetch ]; then
    sed 's/^Types: deb$/Types: deb-src/' /etc/apt/sources.list.d/debian.sources >/etc/apt/sources.list.d/source.sources
    apt-get -qq update
    # With iproute2, sealed.sh gives the closed container the addresses that go nowhere.
    apt-get -qq install -y --no-install-recommends python3 iproute2 >/dev/null
fi
mapfile -t wanted < <(python3 -B "$own/theirs.py" programs "$cases" "$@")
# Of the translator, those for which there is a program of ours.
targets=()
for t in $(python3 -B "$own/theirs.py" targets "$cases" "$@"); do
    [ -n "${CALIBRATE:-}" ] || case $t in
        *-softmmu) [ -e "$ours/qemu-system" ] || [ -e "$ours/qemu-system-${t%-softmmu}" ] || continue ;;
        *) [ -e "$ours/qemu-user" ] || [ -e "$ours/qemu-${t%-linux-user}" ] || continue ;;
    esac
    targets+=("$t")
done
functional=$(python3 -B "$own/theirs.py" functional "$cases" "$@")
[ -n "${CALIBRATE:-}" ] || compgen -G "$ours/qemu-system*" >/dev/null || functional=0
# The package with the compiler of each architecture, and that with its C library. Those that Debian does not have are not run yet: hexagon, microblaze, xtensa, tricore.
# Nor sparc: its C library of 32 bits is for the processors of 64 (v8+), and the tests ask for one of v8.
declare -A compiler=([aarch64]=aarch64-linux-gnu:arm64 [alpha]=alpha-linux-gnu:alpha [arm]=arm-linux-gnueabihf:armhf [armeb]=arm-linux-gnueabihf:armhf [hppa]=hppa-linux-gnu:hppa
    [i386]=i686-linux-gnu:i386 [loongarch64]=loongarch64-linux-gnu:loong64 [m68k]=m68k-linux-gnu:m68k [mips]=mips-linux-gnu:mips [mipsel]=mipsel-linux-gnu:mipsel
    [mips64]=mips64-linux-gnuabi64:mips64 [mips64el]=mips64el-linux-gnuabi64:mips64el [ppc]=powerpc-linux-gnu:powerpc [ppc64]=powerpc64-linux-gnu:ppc64 [ppc64le]=powerpc64le-linux-gnu:ppc64el
    [riscv64]=riscv64-linux-gnu:riscv64 [s390x]=s390x-linux-gnu:s390x [sh4]=sh4-linux-gnu:sh4 [sparc64]=sparc64-linux-gnu:sparc64)
# What the building says goes here and is not shown: a line of it could be of the source.
log=$work/build.log
# Only what kind of thing the compiler complained of in FILE, without any name nor line of the source.
complaints() {
    grep -vE '^ *[0-9]* +\|' "$1" | grep -oE "(error:|cannot find|undefined reference|No rule to make target|not found|Error [0-9]+)[^|]*" | sed -E "s/[\`'\"‘“][^\`'\"’”]*['\"’”]/(a name)/g; s/ \S*\/\S*/ (a file)/g" | cut -c1-140 | sort | uniq -c | sort -rn | head -4
}
if [ "$stage" = fetch ]; then
    useradd -m judge
    if [ "${#wanted[@]}" != 0 ] || [ "${#targets[@]}" != 0 ] || [ "$functional" != 0 ]; then
        apt-get -qq build-dep -y --no-install-recommends qemu >/dev/null
        apt-get -qq install -y --no-install-recommends build-essential curl gpg gpgv dirmngr xz-utils bzip2 python3 python3-venv python3-pip git libgvnc-1.0-dev dbus >/dev/null
        # What some of them call, or do without and then say nothing of the case: a maker of CDs, and a TPM in software.
        [ "${#wanted[@]}" = 0 ] || apt-get -qq install -y --no-install-recommends xorriso swtpm swtpm-tools >/dev/null
        if [ "${#targets[@]}" != 0 ]; then
            apt-get -qq install -y --no-install-recommends gdb-multiarch libc6-dev >/dev/null
            for a in $(printf '%s\n' "${targets[@]%%-*}" | sort -u); do
                c=${compiler[$a]:-}
                [ -n "$c" ] || continue
                apt-get -qq install -y --no-install-recommends "gcc-${c%:*}" "libc6-dev-${c#*:}-cross" >/dev/null 2>&1 || echo "there is no compiler for $a"
            done
        fi
        if [ "$functional" != 0 ]; then
            # What their tests call. One that Debian does not have leaves its tests not run, and they say so.
            for a in xorriso mtools cpio zstd ncat swtpm swtpm-tools vulkan-tools tesseract-ocr python3-pil python3-numpy python3-opencv python3-setuptools ca-certificates openssh-client; do
                apt-get -qq install -y --no-install-recommends "$a" >/dev/null 2>&1 || echo "there is no $a"
            done
        fi
        bash "$own/source.sh" "$work" >"$log" 2>&1 || { echo "the source of the tests did not arrive whole"; exit 1; }
    fi
    if [ "$functional" != 0 ]; then
        # Those that go back in time with a debugger use it, and Debian does not have it.
        python3 -m pip install -q --no-deps --target "$work/modules" avocado-framework==103.0 >>"$log" 2>&1 || echo "there is no avocado"
        mkdir -p "$work/cache"
        PART="${PART:-1/1}" python3 -B "$own/theirs.py" fetch "$cases" "$work" "$@"
    fi
    exit 0
fi
if [ "${#wanted[@]}" != 0 ] || [ "${#targets[@]}" != 0 ] || [ "$functional" != 0 ]; then
    began=$SECONDS
    mkdir -p "$work/build"
    cd "$work/build"
    [ -e build.ninja ] || ../qemu/configure --disable-download --disable-docs --disable-debug-info --disable-werror --disable-containers --cross-prefix-loongarch64=loongarch64-linux-gnu- --cross-prefix-ppc64le=powerpc64le-linux-gnu- >>"$log" 2>&1 || { echo "the tests were not configured: whoever may read it has it in build.log"; exit 1; }
    # A case of the floppy drive is passed over unless its program is told that the use of memory is watched. It serves as well without, so that one file is told so.
    sed -i '/^build tests\/qtest\/fdc-test\.p\/fdc-test\.c\.o:/,/^$/s/^ ARGS = /&-DQEMU_SANITIZE_ADDRESS=1 /' build.ninja
    grep -q '^ ARGS = -DQEMU_SANITIZE_ADDRESS=1 ' build.ninja || { echo "the test of the floppy drive is not told that memory is watched"; exit 1; }
    [ "${#wanted[@]}" = 0 ] || ninja "${wanted[@]/#/tests/qtest/}" >>"$log" 2>&1 || { echo "a test was not built: whoever may read it has it in build.log"; exit 1; }
    if [ "$functional" != 0 ] || [ "${#wanted[@]}" != 0 ]; then
        # The firmware that comes compressed.
        mapfile -t roms < <(ninja -t targets all | sed -n 's/^\(pc-bios\/[^:]*\.fd\): .*/\1/p')
        [ "${#roms[@]}" != 0 ] && ninja "${roms[@]}" >>"$log" 2>&1 || { echo "the firmware was not unpacked: whoever may read it has it in build.log"; exit 1; }
    fi
    if [ "$functional" != 0 ]; then
        ninja test-plugins >>"$log" 2>&1 || { echo "what the functional tests need was not built: whoever may read it has it in build.log"; exit 1; }
    fi
    if [ "${#targets[@]}" != 0 ]; then
        ninja test-plugins >>"$log" 2>&1 || { echo "the plugins of the tests were not built: whoever may read it has it in build.log"; exit 1; }
        for t in "${targets[@]}"; do
            [ -e "tests/tcg/$t/config-target.mak" ] || { echo "$t: there is no compiler"; continue; }
            # -rR as their own Makefile does: with the rules that make has by itself, the pieces of a program are not built before it.
            # One that does not compile is told by itself later: it has no program.
            # Its list of debuggers knows mips by a piece of another name, and mipsel not at all; the debugger is the same.
            [ "$t" != mipsel-linux-user ] || grep -q ^GDB= "tests/tcg/$t/config-target.mak" || echo "GDB=$(command -v gdb-multiarch)" >>"tests/tcg/$t/config-target.mak"
            # Those that s390x only starts with a plugin are in no list of what is built: their names come from the cases.
            mapfile -t more < <(awk -F'\t' -v t="$t" '$1 == "tcg" && $4 ~ "(^|,)" t "(,|$)" && match($3, /^run-plugin-.*-with-/) { print substr($3, 12, RLENGTH - 17) }' "$cases" | sort -u)
            make -rR -k -j"$(nproc)" -C "tests/tcg/$t" all "${more[@]}" >"$work/one.log" 2>&1 || { echo "$t: some of its programs were not built"; complaints "$work/one.log"; }
            cat "$work/one.log" >>"$log"
        done
    fi
    echo "${#wanted[@]} programs of tests, and ${#targets[@]} architectures of the translator, built in $((SECONDS - began)) s"
fi
if [ -n "${CALIBRATE:-}" ]; then
    began=$SECONDS
    mapfile -t theirs < <(python3 -B "$own/theirs.py" emulators "$cases" "$@")
    lists=$(printf '%s\n' "${theirs[@]}" | sed 's/^qemu-system-\(.*\)/\1-softmmu/; t; s/^qemu-\(.*\)/\1-linux-user/' | paste -sd,)
    mkdir -p "$work/reference"
    cd "$work/reference"
    ../qemu/configure --disable-download --target-list="$lists" --disable-docs --disable-debug-info --enable-plugins --disable-werror >>"$log" 2>&1 || { echo "the reference was not configured"; exit 1; }
    disks=()
    case $lists in *-softmmu*) disks=(qemu-img storage-daemon/qemu-storage-daemon) ;; esac
    ninja "${theirs[@]}" "${disks[@]}" >>"$log" 2>&1 || { echo "the reference was not built"; exit 1; }
    for f in "${theirs[@]}" "${disks[@]}"; do cp "$f" "$ours/"; done
    cd /
    rm -rf "$work/reference"
    echo "the programs judged are those of QEMU itself: ${#theirs[@]}, built in $((SECONDS - began)) s"
fi
# A folder with the tests, what they read, and no program of QEMU. What they build of it by themselves was not asked for above, and is not brought.
place=$(mktemp -d "$work/../place.XXXXXX")
place=$(realpath "$place")
chmod 755 "$place"
mkdir -p "$place/run/tests/qtest" "$place/traps"
for t in "${wanted[@]}"; do cp "$work/build/tests/qtest/$t" "$place/run/tests/qtest/"; done
if [ "${#wanted[@]}" != 0 ] || [ "${#targets[@]}" != 0 ] || [ "$functional" != 0 ]; then
    cp -rL "$work/build/pc-bios" "$place/run/"
    # That folder only has what is built. What comes already built is where it would be installed, by links; those of what was not asked for lead nowhere.
    for f in "$work"/build/qemu-bundle/usr/local/share/qemu/*; do [ ! -f "$f" ] || [ -e "$place/run/pc-bios/${f##*/}" ] || cp -L "$f" "$place/run/pc-bios/"; done
    [ -e "$place/run/pc-bios/efi-virtio.rom" ] || { echo "the firmware of the tests is not where it was: nothing was judged"; exit 1; }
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
    [ ! -d "$work/modules" ] || cp -r "$work/modules" "$place/"
    [ ! -d "$work/cache" ] || mv "$work/cache" "$place/cache"
fi
if [ "${#wanted[@]}" != 0 ]; then
    cp -rL "$work/build/tests/data" "$place/run/tests/"
    cp "$work/qemu/tests/dbus-vmstate-daemon.sh" "$place/run/tests/"
    # One reads with it what our program wrote.
    mkdir -p "$place/run/scripts"
    cp "$work/qemu/scripts/analyze-migration.py" "$place/run/scripts/"
    # And one reads the examples of configuration.
    mkdir -p "$place/run/docs"
    cp -r "$work/qemu/docs/config" "$place/run/docs/"
fi
if [ "${#targets[@]}" != 0 ]; then
    # With their dates, so that nothing is built again.
    mkdir -p "$place/tcg/build/tests" "$place/tcg/source/tests" "$place/tcg/source/configs"
    cp -aL "$work/build/tests/tcg" "$place/tcg/build/tests/"
    cp -a "$work/qemu/tests/tcg" "$work/qemu/tests/guest-debug" "$place/tcg/source/tests/"
    cp -a "$work/qemu/configs/targets" "$place/tcg/source/configs/"
    for t in "$place"/tcg/build/tests/tcg/*-linux-user "$place"/tcg/build/tests/tcg/*-softmmu; do [ -e "$t/config-target.mak" ] || rm -rf "$t"; done
fi
install -m 755 -t "$place" "$own/theirs.py" "$own/closed.py"
install -m 644 -t "$place" "$cases"
[ ! -e "$own/../../docs/engine-specs/EQUALS.tsv" ] || install -m 644 -t "$place" "$own/../../docs/engine-specs/EQUALS.tsv"
[ ! -e "$ours/equals.log" ] || install -m 644 -t "$place" "$ours/equals.log"
cp -r "$ours" "$place/ours"
[ ! -e /dev/kvm ] || [ -w /dev/kvm ] || chmod 666 /dev/kvm
chown -R judge: "$place"
# What is left of QEMU in this container is closed while the judge looks.
chmod 700 "$work"
cd "$place/run"
mkdir -p "$place/home"
chown judge: "$place/home"
runuser -u judge -- python3 -B "$place/closed.py" || { echo "this container is not closed: nothing was judged"; exit 1; }
status=0
runuser -u judge -- env HOME="$place/home" PART="${PART:-1/1}" MINUTES="${MINUTES:-1000000}" python3 -B "$place/theirs.py" judge "$place" "$@" || status=$?
if [ -n "${EXPERIMENTS:-}" ]; then
    mkdir "$place/experiments"
    install -m 644 -t "$place/experiments" "$own/experiments.py"
    pages=()
    for p in $EXPERIMENTS; do [[ $p =~ ^[a-z0-9-]+$ ]] && install -m 644 -t "$place/experiments" "$own/../../docs/engine-specs/experiments/$p.json" && pages+=("$place/experiments/$p.json"); done
    chown -R judge: "$place/experiments"
    (cd "$place/experiments" && timeout 1200 runuser -u judge -- env HOME="$place/home" python3 -B experiments.py "$place/ours" "$place/experiments/answers.json" "${pages[@]}") || echo "the experiments did not end"
    cp "$place/experiments/answers.json" "$out/" 2>/dev/null || true
fi
if [ -n "${STATES:-}" ]; then
    mkdir "$place/states"
    install -m 644 -t "$place/states" "$own/states.py" "$own/answers.py"
    chown -R judge: "$place/states"
    (cd "$place/states" && timeout 1800 runuser -u judge -- env HOME="$place/home" python3 -B states.py "$place/ours" "$place/states/out") || echo "not all the states were asked"
    cp "$place"/states/out/*.xz "$out/" 2>/dev/null || true
fi
cp "$place/results.tsv" "$place/results.md" "$out/" 2>/dev/null || cp "$place/soon.tsv" "$out/results.tsv" 2>/dev/null || true
[ ! -e "$place/turns.tsv" ] || cp "$place/turns.tsv" "$out/"
exit "$status"
