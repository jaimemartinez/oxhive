#!/bin/bash
# run.sh TARGET SECONDS KEPT: runs one target on what the runs before it found, and leaves in KEPT what this one adds.
#
# What was found in KEPT/found goes first, so a fault that is still there is seen in the first minute. The input of a fault stays in KEPT/found and is not
# printed: this output can be read by anybody, and the fault is not corrected yet.
set -euo pipefail
whole=1024
target=$1 seconds=$2 kept=$(mkdir -p "$3" && cd "$3" && pwd)
cd "$(dirname "$0")/.."
mkdir -p "$kept/corpus" "$kept/found" "fuzz/corpus/$target"
case $target in
# All that was found stays in memory while it runs, up to 256 KiB each, so the whole run needs more than one input may take.
qcow2) limits=(-max_len=262144 -timeout=30 -rss_limit_mb=512 -malloc_limit_mb=256) whole=2048 ;;
luks) limits=(-max_len=4096 -timeout=60 -rss_limit_mb=512 -malloc_limit_mb=64) ;;
nbd_*) limits=(-max_len=2048 -timeout=30 -rss_limit_mb=512 -malloc_limit_mb=128) ;;
*) limits=(-timeout=10 -rss_limit_mb=512 -malloc_limit_mb=64) ;;
esac
if [ "$target" = qcow2 ]; then
  n=0
  for o in cluster_size=512 cluster_size=512,refcount_bits=1 cluster_size=512,refcount_bits=64 cluster_size=16k,extended_l2=on cluster_size=512,compat=0.10 cluster_size=4k,lazy_refcounts=on; do
    n=$((n + 1)) f=$kept/corpus/seed$n
    qemu-img create -q -f qcow2 -o $o "$f" 300k
    qemu-io -c 'write -P 3 0 9k' -c 'write -z 20k 8k' "$f" >/dev/null
    case $o in *_bits=1*) ;; *) qemu-img snapshot -c one "$f" && qemu-io -c 'write -P 4 4k 3k' "$f" >/dev/null ;; esac
    case $o in *compat*) ;; *) qemu-img bitmap --add -g 512 "$f" b && qemu-io -c 'write -P 5 1k 1k' "$f" >/dev/null && qemu-img bitmap --add "$f" c ;; esac
    # An odd length has all writes looked at against every table.
    printf x | cat "$f" - >"${f}odd"
  done
fi
# What the checker of memory keeps after it was let go is not memory of the target.
export ASAN_OPTIONS=quarantine_size_mb=16
echo "$target: $(ls "$kept/corpus" | wc -l) inputs and $(ls "$kept/found" | wc -l) old faults"
cargo fuzz build "$target" >/tmp/built 2>&1 || { tail -30 /tmp/built; exit 1; }
bad=0
for f in "$kept"/found/*; do
  [ -e "$f" ] || continue
  if cargo fuzz run "$target" "$f" -- "${limits[@]}" >/dev/null 2>&1; then echo "corrected: $(basename "$f")"; rm "$f"; else echo "still there: $(basename "$f")"; bad=1; fi
done
if ! cargo fuzz run "$target" "$kept/corpus" -- -max_total_time="$seconds" -print_final_stats=1 "${limits[@]}" -rss_limit_mb=$whole >/tmp/log 2>&1; then bad=1; fi
grep -aE '^SUMMARY|stat::' /tmp/log || true
# What it kept in memory by itself, and what it took in all.
grep -a 'corp: ' /tmp/log | tail -1 | grep -o 'corp: .*' || true
# The same inputs with none of them kept: each one in a program of its own, and then many one after another in the same one. If only the second takes much, it is
# something that stays from one to the next.
program=$(find . -path "*release/$target" -type f -perm /1 | head -1)
if ! ASAN_OPTIONS=$ASAN_OPTIONS:detect_leaks=0 python3 - "$program" "$kept" "${limits[@]}" <<'END'; then bad=1; fi
import concurrent.futures, os, shutil, statistics, subprocess, sys
program, kept, *limits = sys.argv[1:]
corpus = os.path.join(kept, "corpus")
files = [os.path.join(corpus, f) for f in sorted(os.listdir(corpus))]
def peak(names):
    p = subprocess.Popen([program, *limits, *names], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    _, how, used = os.wait4(p.pid, 0)
    p.returncode = how
    return used.ru_maxrss >> 10, how != 0
with concurrent.futures.ThreadPoolExecutor(os.cpu_count()) as pool:
    alone = list(pool.map(lambda f: peak([f]), files))
print(f"{len(files)} inputs of {sum(map(os.path.getsize, files)) >> 20} MB. Each one alone: {statistics.median(a[0] for a in alone):.0f} MB, the largest {sorted((a[0] for a in alone), reverse=True)[:8]}, {sum(a[1] for a in alone)} failed")
for f, a in zip(files, alone):
    if a[1]: shutil.copy(f, os.path.join(kept, "found"))
bad = any(a[1] for a in alone)
for many in (50, 500):
    all = [peak(files[n : n + many]) for n in range(0, len(files), many)]
    print(f"{many} one after another: {statistics.median(a[0] for a in all):.0f} MB, the largest {max(a[0] for a in all)}, {sum(a[1] for a in all)} of {len(all)} failed")
    bad |= any(a[1] for a in all)
sys.exit(bad)
END
# What only fails after thousands of others is of the run and not of that input: it is said, and it is a fault of the round too, but there is nothing to keep.
for f in $(find "fuzz/artifacts/$target" -type f 2>/dev/null); do
  if cargo fuzz run "$target" "$f" -- "${limits[@]}" >/dev/null 2>&1; then echo "alone it does not fail: $(basename "$f" | cut -d- -f1)"; else cp "$f" "$kept/found/"; fi
done
# Only what each one adds, so that it does not grow for ever.
mkdir -p "$kept/less"
if cargo fuzz run "$target" -- -merge=1 "${limits[@]}" -rss_limit_mb=$whole "$kept/less" "$kept/corpus" >/dev/null 2>&1; then rm -rf "$kept/corpus" && mv "$kept/less" "$kept/corpus"; else rm -rf "$kept/less"; fi
echo "$target: $(ls "$kept/corpus" | wc -l) inputs and $(ls "$kept/found" | wc -l) faults are kept"
exit $bad
