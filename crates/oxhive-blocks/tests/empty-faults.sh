#!/bin/bash
# Own
# A commit whose emptying fails, at each step and for each program: tests/empty-faults.sh OURS THEIRS. For test 098.
# After it, the disk has to read the same and the image has to be sound, and the original is asked, not only ours. What the original leaves is only told.
set -u
ours=$(realpath "$1") theirs=$(realpath "$2") bad=0 worse=0
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT; cd "$D" || exit 1

make() { # of clusters of $1, with a snapshot or not
  rm -f base top right
  "$theirs" create -q -f qcow2 -o cluster_size="$1" base 16M
  "$theirs" create -q -f qcow2 -o cluster_size="$1" -b base -F qcow2 top 16M
  "$io" -f qcow2 -c 'write -q -P 1 0 3M' -c 'write -q -P 2 9M 1M' base >/dev/null
  "$io" -f qcow2 -c 'write -q -P 3 1M 1M' -c 'write -q -z 2M 64k' -c 'write -q -P 4 12345 6789' -c 'write -q -P 5 15M 1M' top >/dev/null
  [ "$2" = yes ] && "$theirs" snapshot -c one top
  "$theirs" convert -O raw top right
  cp base base.was; cp top top.was
}

io=$(dirname "$theirs")/$(basename "$theirs" | sed 's/qemu-img/qemu-io/')
for cluster in 512 4k 64k; do
  for kept in no yes; do
    make $cluster $kept
    for event in l1_update empty_image_prepare reftable_update refblock_alloc; do
      for once in on off; do
        printf '[inject-error]\nevent = "%s"\nonce = "%s"\n' $event $once >rules
        for who in theirs ours; do
          cp base.was base; cp top.was top
          said=$("${!who}" commit -f qcow2 blkdebug:rules:top 2>&1); end=$?
          "$theirs" check -q -f qcow2 top >/dev/null 2>&1; a=$?
          "$ours" check -q -f qcow2 top >/dev/null 2>&1; b=$?
          "$theirs" compare -q -f raw -F qcow2 right top; c=$?
          "$ours" compare -q -f raw -F qcow2 right top; d=$?
          line="$who, clusters $cluster, snapshot $kept, $event, once $once: ended $end; check by theirs $a, by ours $b; same data by theirs $c, by ours $d"
          if [ $who = ours ] && { [ "$a$b$c$d" != 0000 ] || [ $end = 0 ]; }; then echo "WRONG: $line"; echo "$said"; bad=$((bad + 1)); fi
          if [ $who = theirs ] && [ "$a$b$c$d" != 0000 ]; then echo "$line"; worse=$((worse + 1)); fi
        done
      done
    done
  done
done
echo "of 48 faults: ours left something wrong $bad times, the original $worse"
[ $bad = 0 ]
