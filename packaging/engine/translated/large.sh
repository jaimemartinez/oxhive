#!/bin/bash
# Own
# large.sh OURS THEIRS ROOT [TIMES] [NATIVE]: how long programs with much code of their own take in ROOT, a tree of Debian for ARM64 with gcc, python3 and perl, with OURS and with THEIRS by turns on this same computer. Both are static programs called qemu-aarch64, and run whatever the others start too, as the kernel asks them (binfmt_misc). Only for root.
# With NATIVE, the same tree for the processor of this computer, it says too how long it takes with nobody in between: nothing that translates can be quicker by much.
# It writes the median and the spread in milliseconds, how many times faster ours is, the time of the processors and the memory of the largest process of each, and what ours translated. All have to answer the same, or it ends with 1.
set -u
ours=$(realpath "$1") theirs=$(realpath "$2") root=$(realpath "$3") times=${4:-3} native=${5:+$(realpath "$5")}
work=$(mktemp -d) bad=0 kinds=/proc/sys/fs/binfmt_misc
[ -e $kinds/register ] || mount -t binfmt_misc none $kinds || exit 1
# Whoever was there for this processor waits until the end.
others=$(grep -lsx 'magic 7f454c460201010000000000000000000200b700' $kinds/* | grep -v oxhive_try)
for o in $others; do echo 0 >"$o"; done
end() {
	[ -e $kinds/oxhive_try ] && echo -1 >$kinds/oxhive_try
	for o in $others; do echo 1 >"$o"; done
	umount "$root/proc"; [ -z "$native" ] || umount "$native/proc"; rm -rf "$work"
}
trap end EXIT
for r in "$root" ${native:+"$native"}; do
	mkdir -p "$r/proc" "$r/dev" "$r/tmp"
	mount -t proc none "$r/proc" || exit 1
	[ -c "$r/dev/null" ] || { mknod -m 666 "$r/dev/null" c 1 3; mknod -m 666 "$r/dev/urandom" c 1 9; }
done
with() {
	[ -e $kinds/oxhive_try ] && echo -1 >$kinds/oxhive_try
	printf '%s' ':oxhive_try:M::\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\xb7\x00:\xff\xff\xff\xff\xff\xff\xff\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff:'"$1:F" >$kinds/register
}
# Microseconds by the clock and of the processors, and thousands of bytes of the largest process, of a command and of all that it starts.
cat >"$work/cost" <<'END'
import resource, subprocess, sys, time
begin = time.monotonic()
code = subprocess.call(sys.argv[2:])
took, r = time.monotonic() - begin, resource.getrusage(resource.RUSAGE_CHILDREN)
open(sys.argv[1], "w").write(f"{took * 1e6:.0f} {(r.ru_utime + r.ru_stime) * 1e6:.0f} {r.ru_maxrss * 1.024:.0f}\n")
sys.exit(code)
END
one() {
	env -i PATH=/usr/bin:/usr/sbin HOME=/tmp LC_ALL=C PYTHONDONTWRITEBYTECODE=1 PYTHONHASHSEED=0 ${COUNTS:+OXHIVE_COUNTS=1} \
		python3 "$work/cost" "$work/took" timeout 900 chroot "${2:-$root}" /usr/bin/sh -c "$1" >"$work/out" 2>"$work/err"
	echo "ended with $?" >>"$work/out"
}
column() { awk -v n="$1" '{print $n}' "$2"; }
costs() { echo "$1: $(column 2 "$2" | middle) ms of processor, largest process $(column 3 "$2" | middle) MB"; }
middle() { sort -n | awk '{v[NR]=$1} END{printf "%.0f (%.0f-%.0f)", v[int((NR+1)/2)]/1000, v[1]/1000, v[NR]/1000}'; }
tee "$root/tmp/hello.c" ${native:+"$native/tmp/hello.c"} >/dev/null <<'END'
#include <stdio.h>
int main(void) { puts("hello"); return 0; }
END
# shellcheck disable=SC2016
declare -A what=(
	[true]='i=0; while [ $i -lt 200 ]; do /usr/bin/true; i=$((i+1)); done; echo $i'
	[many]='i=0; while [ $i -lt 40 ]; do ls -l /usr/bin | sort -k5n | head -$i | cut -c1-9 | md5sum; i=$((i+1)); done'
	[hello]='cd /tmp && gcc -O2 hello.c -o hello && ./hello'
	[python]='python3 -c "import json, decimal, email.message, http.client, unittest, argparse, asyncio; print(len(json.dumps(list(range(20000)))))"'
	[perl]='perl -MPOSIX -MData::Dumper -MFile::Find -e "my %n; find(sub { \$n{length} += tr/a-z// }, q(/usr/share)); print Dumper([map { \$n{\$_} } sort keys %n])" | md5sum'
	[pack]='tar -C /usr -cf - share/perl | xz -1 | xz -d | sha256sum'
	[sqlite]='cd /tmp && gcc -O1 -c sqlite3.c -o s.o && sha256sum s.o'
)
printf '%-8s %-24s %-24s %s\n' what ours theirs 'theirs / ours'
for k in true many hello python perl pack sqlite; do
	[ $k != sqlite ] || [ -e "$root/tmp/sqlite3.c" ] || continue
	: >"$work/o"; : >"$work/t"; : >"$work/n"; good=1
	for _ in $(seq "$times"); do
		with "$theirs"; one "${what[$k]}"; cat "$work/took" >>"$work/t"; cp "$work/out" "$work/right"
		with "$ours"; one "${what[$k]}"; cat "$work/took" >>"$work/o"
		[ "$(tail -1 "$work/right")" = "ended with 0" ] || { bad=1 good=0; echo "THE OTHER DOES NOT DO IT: $k: $(tail -c 300 "$work/right")"; break; }
		cmp -s "$work/out" "$work/right" || { bad=1 good=0; echo "NOT THE SAME: $k: $(head -c 300 "$work/out") / $(head -c 300 "$work/right") / $(head -c 600 "$work/err")"; break; }
		# Another processor makes another program, so what it answers is not compared.
		[ -z "$native" ] || { one "${what[$k]}" "$native"; [ "$(tail -1 "$work/out")" = "ended with 0" ] && cat "$work/took" >>"$work/n"; }
	done
	# There is no time of what was not done.
	[ $good = 1 ] || continue
	o=$(column 1 "$work/o" | middle) t=$(column 1 "$work/t" | middle)
	printf '%-8s %-24s %-24s %s\n' $k "$o" "$t" "$(awk -v a="${o%% *}" -v b="${t%% *}" 'BEGIN{if (a > 0) printf "%.2f", b / a}')"
	costs "  ours" "$work/o"; costs "  theirs" "$work/t"
	[ ! -s "$work/n" ] || { costs "  native" "$work/n"; echo "  native: $(column 1 "$work/n" | middle) ms by the clock"; }
	with "$ours"
	COUNTS=1 one "${what[$k]}"
	awk '/^translated: /{n++; r += $2; i += $4; b += $6; u += $8; j += $10} END{printf "  %d programs, %d regions, %d instructions, %.1f MB, %.0f ms translating, %d jumps out\n", n, r, i, b / 1e6, u / 1000, j}' "$work/err"
done
exit $bad
