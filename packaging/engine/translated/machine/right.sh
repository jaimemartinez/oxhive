#!/bin/bash
# Own
# right.sh BARE [THEIRS]: what a processor of ARM64 answers without a system, in ours and, to see that the test asks well, in the original.
set -u
here=$(cd "$(dirname "$0")" && pwd); bare=$1; theirs=${2:-}; bad=0
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
aarch64-linux-gnu-gcc -O2 -march=armv8-a -mgeneral-regs-only -mno-outline-atomics -mstrict-align -ffreestanding -fno-pic -no-pie -fno-stack-protector -nostdlib -static -Wl,--build-id=none -Wl,-T,"$here/arm64.ld" "$here/arm64.c" -o "$work/a" || exit 1
aarch64-linux-gnu-objcopy -O binary "$work/a" "$work/a.bin" || exit 1
one() {
	local name=$1; shift
	timeout 60 "$@" >"$work/out" 2>"$work/err"; local code=$?
	if [ $code = 0 ] && [ "$(tr -d '\r' <"$work/out" | tail -1)" = "all good" ]; then echo "ok   machine/arm64 $name"; else bad=1; echo "FAIL machine/arm64 $name (code $code)"; tail -40 "$work/out"; fi
	tail -5 "$work/err"
}
[ -z "$theirs" ] || one theirs "$theirs" -M virt,gic-version=2 -cpu cortex-a57 -smp 4 -m 64 -display none -monitor none -serial stdio -kernel "$work/a.bin"
for i in 1 2 3 4 5; do one "ours $i" "$bare" "$work/a.bin"; done
exit $bad
