#!/bin/bash
# Without any program but those of the system: an NVMe over TCP drive with ext4 whose server leaves, and the connection deleted while it
# tries to connect again. Only for a computer that is thrown away. Needs root, nvme-tcp, nvmet-tcp.
#   nvme-delete-hang.sh TIMES [SECONDS BETWEEN THE CUT AND THE DELETION, 12] [cut: put the server back after so many seconds, 30]
set -u
times=${1:-10} wait=${2:-12} back=${3:-30} nqn=nqn.2024-01.com.example:hang w=$(mktemp -d)
cfg=/sys/kernel/config/nvmet
for m in nvmet nvmet-tcp nvme-tcp ext4; do modprobe $m || exit 2; done
mountpoint -q /sys/kernel/config || mount -t configfs none /sys/kernel/config
uname -r; echo "multipath: $(cat /sys/module/nvme_core/parameters/multipath 2>&1)"
truncate -s 256M "$w/disk"; mkfs.ext4 -q -F -O mmp -E lazy_itable_init=0,lazy_journal_init=0 "$w/disk"
ip netns add hang; ip link add hang0 type veth peer name hang1; ip link set hang1 netns hang
ip addr add 10.213.78.1/24 dev hang0; ip link set hang0 up
ip netns exec hang ip addr add 10.213.78.2/24 dev hang1; ip netns exec hang ip link set hang1 up; ip netns exec hang ip link set lo up
mkdir -p $cfg/subsystems/$nqn/namespaces/1 $cfg/ports/7702
echo 1 >$cfg/subsystems/$nqn/attr_allow_any_host
echo -n "$w/disk" >$cfg/subsystems/$nqn/namespaces/1/device_path; echo 1 >$cfg/subsystems/$nqn/namespaces/1/enable
cd $cfg/ports/7702; echo tcp >addr_trtype; echo ipv4 >addr_adrfam; echo 10.213.78.2 >addr_traddr; echo 4420 >addr_trsvcid
nsenter --net=/run/netns/hang ln -s $cfg/subsystems/$nqn $cfg/ports/7702/subsystems/$nqn; cd /; mkdir "$w/m"
where() { for c in /sys/class/nvme/nvme*; do [ "$(cat $c/subsysnqn 2>/dev/null)" = $nqn ] && echo $c; done; }
for i in $(seq "$times"); do
    echo -n "transport=tcp,traddr=10.213.78.2,trsvcid=4420,nqn=$nqn,ctrl_loss_tmo=-1,reconnect_delay=3,keep_alive_tmo=10" >/dev/nvme-fabrics || exit 2
    sleep 2; c=$(where); d=$(ls -d "$c"/nvme*n1 /sys/class/nvme-subsystem/*/nvme*n1 2>/dev/null | sed 's|.*/||' | while read -r x; do [ -b /dev/$x ] && [ "$(blockdev --getsize64 /dev/$x)" = 268435456 ] && echo $x; done | head -1)
    [ $i = 1 ] && echo "drive $d, scheduler: $(cat /sys/block/$d/queue/scheduler), hardware queues: $(ls /sys/block/$d/mq 2>/dev/null | wc -l)"
    mount -o noinit_itable,no_prefetch_block_bitmaps /dev/$d "$w/m" || { echo "FAIL $i: it could not be mounted"; exit 1; }
    head -c 3000000 /dev/urandom >"$w/m/file"
    ip netns exec hang ip link set hang1 down; sleep "$wait"
    echo "$i: state before the deletion: $(cat $c/state)"
    (echo 1 >$c/delete_controller) & p=$!
    sleep "$back"; ip netns exec hang ip link set hang1 up
    t=$SECONDS; while [ -d /proc/$p ] && [ $((SECONDS - t)) -lt 400 ]; do sleep 1; done
    if [ -d /proc/$p ]; then
        echo "FAIL $i: the deletion did not end in 400 s, state: $(cat $c/state)"; grep . /proc/$p/stack
        mount -t debugfs none /sys/kernel/debug 2>/dev/null
        for q in /sys/kernel/debug/block/nvme*; do echo "== $q"; for f in state requeue_list hctx*/state hctx*/dispatch hctx*/busy hctx*/tags sched/*_list; do for g in $q/$f; do [ -s $g ] || [ -r $g ] && sed "s|^|${g#$q/}: |" $g; done; done 2>/dev/null | head -60; done
        echo w >/proc/sysrq-trigger; dmesg | tail -200; exit 1
    fi
    echo "ok $i: deleted, $((SECONDS - t + back)) s"; umount "$w/m"; sleep 1
    # Its file is as after a power cut: the mark of MMP is cleared, because nobody else has it.
    e2fsck -fy "$w/disk" >/dev/null 2>&1; tune2fs -f -E clear_mmp "$w/disk" >/dev/null 2>&1
done
echo "all ended well"
