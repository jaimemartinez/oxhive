#!/bin/bash
# Own
# translated.sh OURS THEIRS [TIMES]: how long the same static programs take by themselves, with OURS (the program with the architecture, if it needs it) and with THEIRS (qemu-user of Debian), by turns on this same computer.
# It writes, for each one, the median and the spread (the least and the most) in milliseconds, and how many times faster ours is. All have to answer the same, or it says so and ends with 1.
set -u
here=$(cd "$(dirname "$0")" && pwd)/translated
ours=$1 theirs=$2 times=${3:-7} cc=${CC:-gcc} native=${NATIVE-yes}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
$cc -O2 -static -o "$work/work" "$here/work.c" -lm || exit 1
now() { echo $(($(date +%s%N) / 1000)); }
one() { local a b; a=$(now); "$@" >"$work/out" 2>"$work/err"; b=$(now); echo $((b - a)); }
middle() { sort -n | awk '{v[NR]=$1} END{printf "%.1f (%.1f-%.1f)", v[int((NR+1)/2)]/1000, v[1]/1000, v[NR]/1000}'; }
bad=0
printf '%-10s %-26s %-26s %-26s %s\n' what native ours theirs 'theirs / ours'
for what in start loop sort call hash memory point vector text switch; do
	: >"$work/n"; : >"$work/o"; : >"$work/t"
	for i in $(seq "$times"); do
		if [ -n "$native" ]; then one "$work/work" $what >>"$work/n"; cp "$work/out" "$work/right"; fi
		# shellcheck disable=SC2086
		one $theirs "$work/work" $what >>"$work/t"; [ -n "$native" ] || cp "$work/out" "$work/right"
		# shellcheck disable=SC2086
		one $ours "$work/work" $what >>"$work/o"
		cmp -s "$work/out" "$work/right" || { bad=1; echo "NOT THE SAME: $what: $(head -c 200 "$work/out") $(head -c 300 "$work/err")"; break; }
	done
	o=$(middle <"$work/o") t=$(middle <"$work/t")
	printf '%-10s %-26s %-26s %-26s %s\n' $what "$([ -n "$native" ] && middle <"$work/n")" "$o" "$t" "$(awk -v a="${o%% *}" -v b="${t%% *}" 'BEGIN{if (a > 0) printf "%.2f", b / a}')"
done
exit $bad
