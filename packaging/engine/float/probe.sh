#!/bin/bash
# Asks each architecture, as qemu-user runs it, what its floating point answers, and compares ours. It needs the qemu-user and the gcc-*-linux-gnu of Debian 13.
#   probe.sh WORK [ARCHITECTURE...]
set -euo pipefail
work=$1; shift
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$work"
# Name, triplet, qemu, rules, and what to build it with.
all='
arm64 aarch64-linux-gnu aarch64 ARM -DFMA -DWHOLE64 -DUNSIGNED
arm arm-linux-gnueabihf arm ARM -DFMA -mfpu=vfpv4
riscv riscv64-linux-gnu riscv64 RISCV -DFMA -DWHOLE64 -DUNSIGNED -march=rv64gcv
power powerpc64le-linux-gnu ppc64le POWER -DFMA -DWHOLE64 -DUNSIGNED -mcpu=power9 -DQUAD=__float128 -mfloat128 -mfloat128-hardware
s390 s390x-linux-gnu s390x S390 -DFMA -DWHOLE64 -DUNSIGNED -march=z14 -mno-vx -DQUAD=_Float128
mips mips64el-linux-gnuabi64 mips64el MIPS -DWHOLE64
mips6 mipsisa64r6el-linux-gnuabi64 mips64el MIPS6 -DWHOLE64 -DFMA
sparc sparc64-linux-gnu sparc64 SPARC -DWHOLE64
alpha alpha-linux-gnu alpha ALPHA -mieee-with-inexact -mfp-rounding-mode=d -DWHOLE64 -DNO_ROOT
hppa hppa-linux-gnu hppa HPPA
sh4 sh4-linux-gnu sh4 SH4
power-vector powerpc64le-linux-gnu ppc64le POWER_VECTOR -maltivec -mcpu=power9 -DVECTOR
mips-quick mips64el-linux-gnuabi64 mips64el MIPS_QUICK -DWHOLE64 -DQUICK
mips6-quick mipsisa64r6el-linux-gnuabi64 mips64el MIPS6_QUICK -DWHOLE64 -DFMA -DQUICK
alpha-quick alpha-linux-gnu alpha ALPHA_QUICK -mieee-with-inexact -mfp-rounding-mode=d -DWHOLE64 -DNO_ROOT -DQUICK
hppa-quick hppa-linux-gnu hppa HPPA_QUICK -DQUICK
sh4-quick sh4-linux-gnu sh4 SH4_QUICK -DQUICK
x86 x86_64-linux-gnu x86_64 X86 -DFMA -DWHOLE64 -mfma
m68k m68k-linux-gnu m68k M68K -m68020 -m68881
loongarch loongarch64-linux-gnu loongarch64 LOONGARCH -DFMA -DWHOLE64
'
bad=0
while read -r name triplet qemu rules flags; do
    [ -n "$name" ] || continue
    [ $# = 0 ] || [[ " $* " == *" $name "* ]] || continue
    gcc=$(ls /usr/bin/$triplet-gcc /usr/bin/$triplet-gcc-[0-9]* 2>/dev/null | head -1 || true)
    [ -n "$gcc" ] || { echo "$name: there is no compiler"; bad=1; continue; }
    # shellcheck disable=SC2086
    "$gcc" -O1 -static -frounding-math -ftrapping-math -fsignaling-nans -ffp-contract=off -fno-math-errno $flags -o "$work/$name" "$here/probe.c" -lm || { echo "$name: it does not build"; bad=1; continue; }
    cpu=max
    case ${name%-*} in mips) cpu=MIPS64R2-generic ;; mips6) cpu=I6400 ;; power) cpu=power9 ;; alpha) cpu=ev67 ;; sparc | hppa | sh4) cpu= ;; m68k) cpu=m68020 ;; loongarch) cpu=la464 ;; esac
    if ! timeout 900 "qemu-$qemu" ${cpu:+-cpu $cpu} "$work/$name" > "$work/$name.txt"; then echo "$name: it does not run"; bad=1; continue; fi
    "$PROBE" "$rules" < "$work/$name.txt" || bad=1
done <<< "$all"
exit $bad
