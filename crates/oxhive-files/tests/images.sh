#!/bin/bash
# Makes disks as Linux makes them, with the sums of their files, for tests/images.rs.
# Needs root, because it mounts what it has just made: tests/images.sh FOLDER
set -eu
out=$(realpath "$1"); cd "$out"
m=$out/mnt; mkdir -p "$m"
finish() { mountpoint -q "$m" && umount "$m"; [ -n "${vg:-}" ] && vgchange -qan "$vg" >/dev/null 2>&1; for l in ${loops:-}; do losetup -d "$l"; done; return 0; }
trap finish EXIT

fill() { # FOLDER LINKS
    mkdir -p "$1/etc/deep/er/still" "$1/empty" "$1/many" "$1/names"
    echo "root:x:0:0" > "$1/etc/passwd"
    : > "$1/empty-file"
    head -c 3000 /dev/urandom > "$1/etc/deep/small"
    head -c 5000001 /dev/urandom > "$1/etc/deep/er/still/large"
    for i in $(seq 1 "${MANY:-3000}"); do echo "file $i" > "$1/many/a file with a long enough name, number $i.txt"; done
    echo ñandú > "$1/names/ñandú 漢字.txt"
    # With gaps, one at the end.
    truncate -s 20M "$1/sparse"
    for at in 1 7 8 12; do dd if=/dev/urandom of="$1/sparse" bs=64k count=1 seek=$((at * 16)) conv=notrunc status=none; done
    # In many pieces.
    for i in $(seq 1 150); do dd if=/dev/urandom of="$1/pieces" bs=4k count=1 seek=$((i * 2)) conv=notrunc status=none; done
    if [ "$2" = yes ]; then
        ln -s ../etc/passwd "$1/names/short link"
        ln -s "/$(printf 'x%.0s' $(seq 1 200))" "$1/names/long link"
        ln "$1/etc/passwd" "$1/names/hard link"
    fi
}
sums() { (cd "$1" && find . -type f -print0 | sort -z | xargs -0 sha256sum) > "$2.sums"; }
one() { # NAME DEVICE LINKS OPTIONS
    mount ${4:+-o $4} "$2" "$m"; fill "$m" "$3"; sync; sums "$m" "$1"; umount "$m"
}
image() { truncate -s "$2" "$1.img"; }

for kind in "ext4 ext4 -q" "ext3 ext3 -q" "ext2 ext2 -q -b 1024" "ext4-1k ext4 -q -b 1024 -O ^64bit,^metadata_csum" "ext4-meta ext4 -q -O meta_bg,^resize_inode"; do
    set -- $kind; n=$1 t=$2; shift 2
    image $n 200M; mkfs.$t "$@" -L "$n" $n.img; one $n $n.img yes loop
done
for kind in "xfs" "xfs-v4 -m crc=0,finobt=0,reflink=0,bigtime=0,inobtcount=0,rmapbt=0" "xfs-dir -n size=16384" "xfs-1k -b size=1024"; do
    set -- $kind; n=$1; shift
    image $n 400M; mkfs.xfs -q "$@" -L "${n:0:12}" $n.img; one $n $n.img yes loop
done
image ntfs 200M; mkfs.ntfs -q -F -L ntfs ntfs.img 2>/dev/null; one ntfs ntfs.img no loop
image ntfs-packed 200M; mkfs.ntfs -q -F -C -L packed ntfs-packed.img 2>/dev/null
mount -o loop,compression ntfs-packed.img "$m"; MANY=200 fill "$m" no
seq 1 400000 > "$m/numbers"; { seq 1 30000; head -c 100000 /dev/urandom; head -c 300000 /dev/zero; seq 1 90000; } > "$m/mixed"
sums "$m" ntfs-packed; umount "$m"
for bits in 12 16 32; do
    image fat$bits $([ $bits = 12 ] && echo 30M || echo 300M); mkfs.vfat -F $bits $([ $bits = 12 ] && echo "-s 16") -n FAT$bits fat$bits.img >/dev/null; MANY=300 one fat$bits fat$bits.img no loop,utf8
done

# Still mounted, with the last changes only in the journal.
mkfs.ext4 -q -L journal journal-live.img 200M 2>/dev/null || true
mount -o loop,commit=300 journal-live.img "$m"; fill "$m" yes; sync
for i in $(seq 1 500); do echo "late $i" > "$m/many/late $i"; done; rm "$m"/many/*"number 1"*; mkdir "$m/late"; head -c 70000 /dev/urandom > "$m/late/file"
sync -f "$m/late/file"; sums "$m" journal; sync; echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || true
dd if="$(findmnt -no SOURCE "$m")" of=journal.img bs=1M iflag=direct status=none
umount "$m"; rm journal-live.img

# Two disks: partitions, and a volume of LVM over both.
truncate -s 300M lvm.0.img; truncate -s 200M lvm.1.img
sgdisk -n 1:0:+50M -t 1:ef00 -n 2:0:0 -t 2:8e00 lvm.0.img >/dev/null
a=$(losetup -fP --show lvm.0.img); loops=$a; b=$(losetup -f --show lvm.1.img); loops="$a $b"
mkfs.vfat -n EFI "${a}p1" >/dev/null; vg=protect_files_test
vgcreate -q $vg "${a}p2" "$b" >/dev/null; lvcreate -qy -l 90%VG -n root $vg >/dev/null; lvcreate -qy -l 100%FREE -n rest $vg >/dev/null
mkfs.ext4 -q /dev/$vg/root; one lvm /dev/$vg/root yes; vgchange -qan $vg >/dev/null; losetup -d "$a" "$b"; loops= vg=

# The old partitions, one of them inside another.
truncate -s 300M mbr.img; printf ',50M,c\n,,5\n,100M,83\n,,83\n' | sfdisk -q mbr.img
a=$(losetup -fP --show mbr.img); loops=$a; mkfs.ext4 -q "${a}p6"; one mbr "${a}p6" yes; losetup -d "$a"; loops=
chmod a+rw ./*.img ./*.sums
