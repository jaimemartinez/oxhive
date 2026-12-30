#!/usr/bin/env bash
# Tries our floating point with Berkeley TestFloat 3, against Berkeley SoftFloat 3 built for each of the processors that it knows.
#
#   packaging/engine/float/testfloat.sh WORK LEVEL SECONDS [OPERATION...]
#
# LEVEL: 1 or 2, the deepest one. SECONDS: how long each round of an operation may take; what is cut is said. OPERATION: a pattern, as f64_*; without any, all.
# It needs git, gcc, make, python3 and cargo. Both are under a BSD licence and stay outside this repository.
set -euo pipefail
own=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=$(realpath -m "${1:?the folder to work in}") level=${2:?1 or 2} seconds=${3:?the seconds of each round}
shift 3
mkdir -p "$work"
bring() {
    [ -d "$work/$1" ] || { git -c init.defaultBranch=x init -q "$work/$1"; git -C "$work/$1" fetch -q --depth 1 "https://github.com/ucb-bar/$1" "$2"; git -C "$work/$1" checkout -q FETCH_HEAD; }
    [ "$(git -C "$work/$1" rev-parse HEAD)" = "$2" ] || { echo "$1 is not at $2" >&2; exit 1; }
}
bring berkeley-softfloat-3 c7108fe3ed4138751b141840b1cc359af0f1d445
bring berkeley-testfloat-3 5dc488743ce3a2a39eb405a061e6b3696a945ac8
(cd "$own/../../.." && cargo build --locked --release -p oxhive-engine-float --example testfloat --target-dir "$work/target")
soft=$work/berkeley-softfloat-3 test=$work/berkeley-testfloat-3 place=Linux-x86_64-GCC
make -C "$test/build/$place" -j"$(nproc)" testfloat.a >"$work/build.log" 2>&1 || make -C "$test/build/$place" -j"$(nproc)" >"$work/build.log" 2>&1 || { grep -v "^gcc -c" "$work/build.log" | tail -30; exit 1; }
for kind in 8086-SSE 8086 ARM-VFPv2 ARM-VFPv2-defaultNaN RISCV; do
    [ -d "$soft/source/$kind" ] || { echo "SoftFloat has no $kind"; exit 1; }
    rm -rf "$soft/build/$kind"
    cp -r "$soft/build/$place" "$soft/build/$kind"
    brain=-DBFLOAT16
    if [ ! -e "$soft/source/$kind/s_bf16UIToCommonNaN.c" ]; then
        # This one has nothing for bfloat.
        brain=-DNO_BFLOAT16
        sed -i '/bf16/Id' "$soft/build/$kind/Makefile"
    fi
    make -C "$soft/build/$kind" clean >/dev/null 2>&1 || true
    make -C "$soft/build/$kind" -j"$(nproc)" SPECIALIZE_TYPE="$kind" >"$work/build.log" 2>&1 || { grep -v "^gcc -c" "$work/build.log" | tail -30; exit 1; }
    gcc -O2 -w -DFLOAT16 $brain -DFLOAT64 -DEXTFLOAT80 -DFLOAT128 -DFLOAT_ROUND_ODD -I"$test/build/$place" -I"$test/source" -I"$soft/source/include" -o "$work/drive-$kind" \
        "$own/drive.c" "$test/build/$place/testfloat.a" "$soft/build/$kind/softfloat.a" "$work/target/release/examples/libtestfloat.a" -lm -lpthread -ldl
done
exec python3 -B "$own/testfloat.py" "$work" "$level" "$seconds" "$@"
