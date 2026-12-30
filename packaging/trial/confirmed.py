#!/usr/bin/env python3
"""What a server of drives had confirmed, and lost, when its power goes and the kernel of the node connects to it again by itself.

    sudo packaging/trial/confirmed.py --image system.img [--turns N] [--work DIR] [--rehearse] PART...

    KIND:SERVER   iscsi:cached, nvme:cached and smb:cached: the usual one of Linux, that confirms a write once it has it in its memory
                  iscsi:through: it confirms nothing before its drive kept it
                  iscsi:kept, nvme:kept: its drive loses nothing in a cut, as one with a battery
                  zfs:cached: ZFS in the node, with sync=always, over the drive of iscsi:cached

Oxhive is not here: only the kernel, connected with the settings that Oxhive gives it, and QEMU. In each cut several write at once in the
same drive, each one in its own way, 4 KiB here and there. What was confirmed to each one is in the memory of the node, whose power never
goes. After the cut everything is closed and opened again, and all of it is looked for. What each way does:

    flush     a write and a flush, in the drive itself
    fua       each write with O_DSYNC, in the drive itself: the kernel has to send it with FUA, which is one request and not two
    file      a write and a flush, in a file that has all its blocks
    marked    the same, in a file marked as synchronous (chattr +S)
    disk      a write and a flush in a disk of a machine (qcow2), given by QEMU as Oxhive does, with cache=none
    directs   the same disk with cache=directsync
    sync      the same as `disk`, in a disk that has all its blocks and is marked
    grows     the same as `sync`, in one that gets its blocks as it is written

What loses something with `cached` and nothing with `through` and `kept` proves where it was lost. The lines SEEN say what a person would
notice in each way: old data without a word, an error, or nothing missing. Then, with nobody else, what each way costs
is measured, and what each one asks of the drive is counted by the kernel."""
import argparse, importlib.util, json, os, re, shutil, sys, time, traceback

sys.dont_write_bytecode = True
import servers
from servers import HERE, REHEARSE, Disk, Failed, Servers, check, host, pace, say, until

_s = importlib.util.spec_from_file_location("drives", f"{HERE}/separate-drives.py")
drives = importlib.util.module_from_spec(_s)
_s.loader.exec_module(drives)

broke, lost = [], []

# Several at once, because what can be lost is what is between a write and its flush in that moment.
WRITER = r"""
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <unistd.h>
#define HANDS 8
#define PLACES 8192
static long kept[PLACES], total, errors, stuck;
static int fd, more, flush, whole;
static volatile int stop;
static long step;
static pthread_mutex_t one = PTHREAD_MUTEX_INITIALIZER;
/* Far from each other, and not in a row. */
static off_t at(long i) { return (off_t)(i * 5 % PLACES) * step; }
static void *hand(void *w) {
    long me = (long)w, i, n;
    int tries;
    char *b = aligned_alloc(4096, 16384);
    static long next[HANDS];
    while (!stop) {
        i = next[me]++ % (PLACES / HANDS) * HANDS + me;
        n = kept[i] + 1, tries = 0;
        memset(b, 0, 16384);
        sprintf(b, "%ld %ld", i, n), sprintf(b + 2048, "%ld %ld", i, n);
        /* It is not confirmed until it goes well, and it is tried until then. */
        while (pwrite(fd, b, 4096, at(i)) != 4096 || (flush && fdatasync(fd))) {
            pthread_mutex_lock(&one); if (!errors++) printf("error %s\n", strerror(errno)), fflush(stdout); pthread_mutex_unlock(&one);
            usleep(200000);
            /* ZFS reads a piece of 16 KiB to change 4 of it, and if its sum is not right that fails for ever. A whole one is written without reading it. */
            if (whole && ++tries >= 10 && pwrite(fd, b, 16384, at(i)) == 16384 && !fdatasync(fd)) { __sync_fetch_and_add(&stuck, 1); break; }
        }
        kept[i] = n;
        __sync_fetch_and_add(&total, 1);
    }
    free(b);
    return 0;
}
int main(int c, char **v) {
    /* file, step in KiB, whether it flushes, more flags */
    pthread_t t[HANDS];
    sigset_t all;
    int s;
    long i, place, n, n2, missing, unread;
    char *b = aligned_alloc(4096, 4096), *f = v[4];
    step = atol(v[2]) * 1024, flush = atoi(v[3]);
    more = strchr(f, 'd') ? O_DSYNC : strchr(f, 's') ? O_SYNC : 0;
    whole = !!strchr(f, 'w');
    sigemptyset(&all), sigaddset(&all, SIGUSR1), sigaddset(&all, SIGUSR2);
    sigprocmask(SIG_BLOCK, &all, 0);
    for (;;) {
        if ((fd = open(v[1], O_RDWR | O_DIRECT | more)) < 0) return printf("cannot open: %s\n", strerror(errno)), 1;
        char *l = malloc(65536); int len = 0;
        for (i = missing = unread = 0, *l = 0; i < PLACES; i++) {
            if (!kept[i]) continue;
            memset(b, 0, 4096);
            place = n = n2 = 0;
            if (pread(fd, b, 4096, at(i)) != 4096) unread++;
            sscanf(b, "%ld %ld", &place, &n), sscanf(b + 2048, "%*d %ld", &n2);
            /* A later one may be there, that was not confirmed yet. */
            if (place != i || n < kept[i] || n2 != n) {
                if (missing++ < 8) len += sprintf(l + len, " %ld:%ld<%ld", i, place == i ? n : -1, kept[i]);
                /* Told once. */
                kept[i] = place == i && n2 == n ? n : 0;
            }
        }
        printf("looked confirmed=%ld missing=%ld unread=%ld which=%s;\n", total, missing, unread, l), fflush(stdout);
        free(l);
        sigwait(&all, &s);
        stop = 0;
        for (i = 0; i < HANDS; i++) pthread_create(&t[i], 0, hand, (void *)i);
        /* Somebody asks how it goes with the other one. */
        for (;;) { struct timespec w = {0, 300000000}; s = sigtimedwait(&all, 0, &w); printf("now %ld\n", total), fflush(stdout); if (s == SIGUSR1) break; }
        stop = 1;
        for (i = 0; i < HANDS; i++) pthread_join(t[i], 0);
        close(fd);
        printf("stuck %ld\nclosed\n", stuck), fflush(stdout);
        sigwait(&all, &s);
    }
}
"""


class Writer:
    """In the node. `open` and `shut` are what is done around it to its file."""

    def __init__(self, b, name, file, step=128, flush=True, more="-"):
        self.b, self.name, self.file, self.args = b, name, file, f"{step} {int(flush)} {more}"
        self.lost, self.cuts, self.unread = 0, 0, 0

    def begin(self):
        self.b.sh(f"systemd-run -q --unit w-{self.name} -p StandardOutput=file:/run/w-{self.name} -p KillMode=process /usr/local/sbin/writer {self.file} {self.args}")
        self.looked(1)

    def says(self):
        return self.b.sh(f"cat /run/w-{self.name}")

    def signal(self, n):
        self.b.sh(f"systemctl kill -s USR{n} w-{self.name}")

    def confirmed(self):
        n = re.findall(r"^now (\d+)", self.says(), re.M)
        return int(n[-1]) if n else 0

    def looked(self, times, limit=200):
        def there():
            text = self.says()
            if "cannot open" in text:
                raise Failed(text[-200:])
            l = re.findall(r"^looked confirmed=(\d+) missing=(\d+) unread=(\d+) which=(.*);$", text, re.M)
            return len(l) >= times and l[-1]
        n, missing, unread, which = until(f"{self.name} looks", there, limit)
        return int(n), int(missing), int(unread), which


def attach(b, nas, kind):
    """As crates/oxhive-shares/src/block.rs does."""
    if kind == "iscsi":
        p = f"iscsiadm -m node -T {drives.TARGET} -p {nas.ip}:3260"
        b.sh(f"{p} -o new >/dev/null; for k in node.startup=manual node.session.timeo.replacement_timeout=-1 node.session.auth.authmethod=CHAP "
             f"node.session.auth.username=trial node.session.auth.password={drives.CHAP}; do {p} -o update -n ${{k%%=*}} -v ${{k#*=}} || exit 1; done; {p} --login", 90)
        dev = until("the drive of iSCSI", lambda: b.sh("ls /dev/disk/by-path/*-iscsi-*-lun-0 | head -n 1 | xargs -r readlink -f"), 60)
    else:
        # Without a number of its own, the kernel gives that name the one that it already has with another, and refuses it.
        b.sh(f"modprobe nvme-tcp; echo -n 'transport=tcp,traddr={nas.ip},trsvcid=4420,nqn={drives.NQN},hostnqn=nqn.2024-01.com.example:node,hostid=6f3c1c58-7a0e-4a35-9d1b-2f6f0a4e9b11,ctrl_loss_tmo=-1,reconnect_delay=3,keep_alive_tmo=10' >/dev/nvme-fabrics || {{ dmesg | tail -n 5; exit 1; }}")
        dev = until("the drive of NVMe", lambda: b.sh("for d in /sys/block/nvme*n*; do [ -b /dev/${d##*/} ] && echo /dev/${d##*/}; done | head -n 1"), 60)
    n = os.path.basename(dev)
    say(f"{kind}: {dev}, cache: {b.sh(f'cat /sys/block/{n}/queue/write_cache')}, FUA: {b.sh(f'cat /sys/block/{n}/queue/fua')}; "
        + b.run("dmesg | grep -E 'Write cache|nvme' | tail -n 2")[1].strip())
    return dev


def ask_through(b, dev):
    """Whether the server can be told from here to confirm nothing before it is kept, which would be the whole cure."""
    n = os.path.basename(dev)
    f = b.sh(f"ls /sys/block/{n}/device/scsi_disk/*/cache_type 2>/dev/null || true")
    if f:
        code, text = b.run(f"echo 'write through' >{f}; r=$?; cat {f}; exit $r")
        say(f"MEASURE the server is asked to have no cache: {'it accepts' if not code else 'it refuses'}: {text.strip()[-200:]}")
        b.run(f"echo 'write back' >{f}")
    else:
        # The feature 6 of the standard is its volatile write cache.
        code, text = b.run(f"nvme set-feature /dev/{n} -f 6 -v 0; r=$?; nvme get-feature /dev/{n} -f 6; exit $r")
        say(f"MEASURE the server is asked to have no cache: {'it accepts' if not code else 'it refuses'}: {text.strip()[-300:]}")


def part(kind, server):
    what = f"{kind} {server}:"
    over = "zfs" if kind == "zfs" else "smb" if kind == "smb" else "ext4"
    net = "iscsi" if kind == "zfs" else kind
    kept = server == "kept"
    below = {"cached": "plain", "through": "through", "kept": "kept"}[server]
    disks = {"nas": [Disk("12G", **({} if kept else {"forgets": 0.0}))]}
    with Servers(["nas", "b"], image=A.image, work=f"{A.work}/servers", disks=disks, memory=3072) as s:
        nas, b = s
        drives.raise_nas(nas, net, below)
        drives.extra_modules(b)
        b.packages("qemu-utils", "fio", *{"iscsi": ["open-iscsi"], "nvme": ["nvme-cli"], "smb": ["cifs-utils"]}[net], *(["zfsutils-linux"] if over == "zfs" else []))
        say(what, "node:", b.sh("uname -r; qemu-nbd --version | head -n 1").replace("\n", ", "), "server:", nas.sh("uname -r"))
        b.put(f"{A.work}/writer", "/usr/local/sbin/writer")
        b.sh("chmod 755 /usr/local/sbin/writer; modprobe nbd nbds_max=8")
        W = {}
        ways(b, nas, net, over, W, what)
        for w in W.values():
            w.begin()
        lost_any = 0
        for turn in range(A.turns):
            for w in W.values():
                w.signal(2)
            # Not always at the same moment.
            time.sleep(3 + turn * 1.7 % 5)
            nas.cut_power()
            before = {n: w.confirmed() for n, w in W.items()}
            time.sleep(2)
            nas.start()
            try:
                until("all of them write again", lambda: all(w.confirmed() > before[n] for n, w in W.items()), 240, 1)
            finally:
                if over == "zfs":
                    say(what, f"MEASURE {turn}: the pool:", b.run("timeout 20 zpool status tank | grep -E 'state:|status:|errors:|sd'")[1].strip())
            for w in W.values():
                w.signal(1)
            until("all of them have closed", lambda: all(w.says().count("closed") == turn + 1 for w in W.values()), 120)
            if over == "zfs":
                say(what, f"MEASURE {turn}: pieces that could not be changed until they were written whole, in all:", {n: re.findall(r"^stuck (\d+)", w.says(), re.M)[-1] for n, w in W.items()})
            b.sh(CLOSE, 200)
            if over == "ext4":
                code, text = b.run(f"e2fsck -fn {P3}", 200)
                check(code == 0, what, f"{turn}: the file system has no faults", "" if code == 0 else text[-300:]) if server != "cached" else say(what, f"MEASURE {turn}: the file system {'has no faults' if code == 0 else 'HAS FAULTS: ' + text[-300:]}")
            code, text = b.run("echo 3 >/proc/sys/vm/drop_caches; " + OPEN, 200)
            if code:
                check(server == "cached" and over == "zfs", what, f"{turn}: what was closed can be opened again", text[-400:])
                return say(what, f"RESULT the cut {turn} left it so that it does not open any more")
            for w in W.values():
                w.signal(2)
            said = {}
            for n, w in W.items():
                total, missing, unread, which = w.looked(turn + 2)
                w.lost += missing
                w.unread += unread
                w.cuts += missing > 0
                lost_any += missing
                said[n] = f"{missing} of {total}" + (f" ({which.strip()})" if missing else "")
                if unread and server == "cached":
                    # What ZFS does with a piece whose sum is not right: it says it, and does not give it.
                    say(what, f"MEASURE {turn}: {n}: {unread} of the missing ones give an error when they are read, so they are noticed")
                elif unread:
                    check(False, what, f"{turn}: {n}: {unread} could not be read")
            say(what, f"cut {turn}: confirmed and missing:", said)
            if images := [f for f in IMAGES if f]:
                bad = {i: t[-200:] for i in images if (r := b.run(f"qemu-img check -U -f qcow2 {i}", 200))[0] not in (0, 3) and (t := r[1])}
                say(what, f"MEASURE {turn}: the disks {'have no faults' if not bad else f'HAVE FAULTS: {bad}'}")
        for n, w in W.items():
            say(what, f"RESULT {n}: {w.lost} confirmed writes missing, in {w.cuts} of {A.turns} cuts; {w.confirmed()} were confirmed;", re.findall(r"^error .*", w.says(), re.M))
        for n, w in W.items():
            old = w.lost - w.unread
            sees = [f"old data or none, without any error ({old} writes)"] * (old > 0) + [f"an error when it is read ({w.unread} writes)"] * (w.unread > 0)
            told = "" if not re.search(r"^error ", w.says(), re.M) else "; and an error while it wrote"
            say(what, f"SEEN {n}: {' and '.join(sees) or 'nothing is missing'}, in {w.cuts} of {A.turns} cuts, {w.confirmed()} confirmed{told}")
        if server != "cached":
            check(lost_any == 0, what, "a server that keeps what it confirms loses nothing in any way of writing")
        elif not lost_any:
            if not REHEARSE:
                broke.append(what)
            say("short" if REHEARSE else "BROKE", what, "nothing was lost in any way of writing, so it is not known what cures it")
        elif over == "ext4":
            for n in ("fua", "marked", "sync"):
                check(W[n].lost == 0, what, f"{n}: nothing that was confirmed is missing")
            for n in ("flush", "file", "disk", "directs", "grows"):
                say(what, f"MEASURE {n}: {'it loses' if W[n].lost else 'nothing seen, which does not prove that it cannot'}")
        if server == "cached" and (bad := [n for n, w in W.items() if w.lost]):
            # Without a failure, because these servers are here to lose something. Nobody should take that for nothing missing.
            lost.append(f"{what} {', '.join(bad)}")
        # With `cached` what is lost was in the memory of the server, and the ones above say it. With `through` its drive also has a cache,
        # but it is flushed after each write, so a cut seldom finds something in it: that these cuts lose things is what `cached` proves.
        if not kept:
            say(what, "MEASURE what the drive under the server lost in each cut:", re.findall(r"^power cut: (\d+) blocks lost of (\d+)", nas.disks[0].says(), re.M))
        for w in W.values():
            b.sh(f"systemctl kill -s KILL w-{w.name}")
        if over != "zfs":
            b.sh(OFF, 200)
            # What writes there only to be lost.
            nas.run("systemctl stop noise0")
            price(b, nas, what, over)


P3, OPEN, OFF, CLOSE, IMAGES = "", "", "true", "", []


def ways(b, nas, net, over, W, what):
    """Prepares each one, and what opens and closes them."""
    global P3, OPEN, OFF, CLOSE, IMAGES
    P3 = ""
    IMAGES = []
    nbd = lambda i, cache, f: f"qemu-nbd --fork -c /dev/nbd{i} -f qcow2 --cache={cache} --discard=unmap /mnt/d/{f}"
    # Until the kernel has its size.
    ready = lambda *n: " || exit 1; for i in " + " ".join(map(str, n)) + "; do for t in $(seq 100); do [ \"$(cat /sys/block/nbd$i/size)\" != 0 ] && break; sleep 0.1; done; [ \"$(cat /sys/block/nbd$i/size)\" != 0 ] || exit 1; done"
    off = lambda *n: "; ".join(f"qemu-nbd -d /dev/nbd{i} >/dev/null; for t in $(seq 300); do pgrep -xa qemu-nbd | grep -q 'nbd{i} ' || break; sleep 0.1; done" for i in n)
    if net == "smb":
        b.sh("mkdir -p /mnt/d; cat >/root/smb; chmod 600 /root/smb", input=f"username=keeper\npassword={drives.PASSWORD}\n")
        mount = f"mount -t cifs //{nas.ip}/machines /mnt/d -o credentials=/root/smb,vers=3.1.1,hard"
        b.sh(mount + " && dd if=/dev/zero of=/mnt/d/file bs=1M count=1024 conv=fsync status=none && cp /mnt/d/file /mnt/d/marked && "
             "qemu-img create -q -f qcow2 /mnt/d/disk 1G && qemu-img create -q -f qcow2 /mnt/d/directs 1G && qemu-img create -q -f qcow2 -o preallocation=full /mnt/d/price 1G", 600)
        OPEN = f"{mount} && {nbd(0, 'none', 'disk')} && {nbd(1, 'directsync', 'directs')}" + ready(0, 1)
        OFF = off(0, 1)
        CLOSE = OFF + "; umount /mnt/d"
        b.sh("umount /mnt/d || exit 1; " + OPEN)
        # To the server, O_SYNC says at the opening that nothing is confirmed before it is kept.
        W.update({n: Writer(b, n, f, **k) for n, f, k in (("file", "/mnt/d/file", {}), ("marked", "/mnt/d/marked", {"flush": False, "more": "s"}), ("disk", "/dev/nbd0", {}), ("directs", "/dev/nbd1", {}))})
        return
    dev = attach(b, nas, net)
    ask_through(b, dev)
    if over == "zfs":
        b.sh(f"zpool create -O mountpoint=/mnt/z -O sync=always -O recordsize=16k -O compression=off tank {dev} && zfs create -V 1100M -b 16k -o sync=always tank/v && udevadm settle && truncate -s 1G /mnt/z/file", 200)
        OPEN, CLOSE = "zpool import -d /dev tank && udevadm settle && sleep 1", "zpool export tank"
        W.update({"file": Writer(b, "file", "/mnt/z/file", more="w"), "volume": Writer(b, "volume", "/dev/zvol/tank/v", more="w")})
        return
    sep = "p" if dev[-1].isdigit() else ""
    b.sh(f"set -e; printf 'size=1100M\\nsize=1100M\\n,\\n' | sfdisk -q -X gpt {dev} && udevadm settle", 60)
    P3 = f"{dev}{sep}3"
    mount = f"mount -o noatime {P3} /mnt/d"
    b.sh(f"set -e; mkfs.ext4 -q {P3}; mkdir -p /mnt/d; {mount}; cd /mnt/d; for f in file marked; do dd if=/dev/zero of=$f bs=1M count=1024 oflag=direct status=none; done; "
         "for f in disk directs grows; do qemu-img create -q -f qcow2 $f 1G; done; qemu-img create -q -f qcow2 -o preallocation=full sync 1G; chattr +S marked sync grows; lsattr; sync", 900)
    images = [("none", "disk"), ("directsync", "directs"), ("none", "sync"), ("none", "grows")]
    IMAGES = [f"/mnt/d/{f}" for _, f in images]
    OPEN = mount + "".join(f" && {nbd(i, c, f)}" for i, (c, f) in enumerate(images)) + ready(*range(4))
    OFF = off(*range(4))
    CLOSE = OFF + "; umount /mnt/d"
    b.sh("umount /mnt/d || exit 1; " + OPEN)
    W["flush"] = Writer(b, "flush", f"{dev}{sep}1")
    W["fua"] = Writer(b, "fua", f"{dev}{sep}2", flush=False, more="d")
    for n in ("file", "marked"):
        W[n] = Writer(b, n, f"/mnt/d/{n}")
    for i, (_, n) in enumerate(images):
        W[n] = Writer(b, n, f"/dev/nbd{i}")


def counted(server, event, f):
    """What reaches the drives of a server while `f` is done: W write, F first a flush or a flush alone, and F at the end FUA."""
    t = f"/sys/kernel/tracing/events/block/{event}/trigger"
    server.sh(f"echo 'hist:keys=dev,rwbs' >{t}")
    try:
        r = f()
        text = server.sh(f"cat {os.path.dirname(t)}/hist")
    finally:
        server.run(f"echo '!hist:keys=dev,rwbs' >{t}")
    seen = {}
    for dev, rwbs, n in re.findall(r"dev:\s*(\d+), rwbs: *(\S+)\s*\} hitcount:\s*(\d+)", text):
        major = int(dev) >> 20
        # What goes to the drives, and not what goes through nbd, which is asked again below.
        if major != 43:
            seen[f"{major}:{int(dev) & 0xfffff} {rwbs}"] = int(n)
    return r, dict(sorted(seen.items(), key=lambda x: -x[1])[:8]) or text[-300:]


def price(b, nas, what, over):
    """One disk with all its blocks, given each way, one after another, alone."""
    seconds = pace(8, 1)
    image = "/mnt/d/price" if over == "smb" else "/mnt/d/sync"
    for way, cache, mark in (("today", "none", "-S"), ("directsync", "directsync", "-S"), *([] if over == "smb" else [("marked", "none", "+S")])):
        b.run("qemu-nbd -d /dev/nbd6; sleep 1")
        b.sh(("" if over == "smb" else f"chattr {mark} {image}; ") + f"qemu-nbd --fork -c /dev/nbd6 -f qcow2 --cache={cache} {image}; sleep 1")
        for order in ("randwrite", "write"):
            for flush in (0, 1):
                for depth in (1, 16):
                    if REHEARSE and depth != 1:
                        continue
                    run = lambda: b.sh(f"fio --name=x --filename=/dev/nbd6 --rw={order} --bs=4k --direct=1 --ioengine=libaio --iodepth={depth} --fdatasync={flush} --size=900M --time_based --runtime={seconds} --output-format=json", 120)
                    (out, there), here = counted(b, "block_rq_issue", lambda: counted(nas, "block_bio_queue", run))
                    w = json.loads(out[out.index("{"):])["jobs"][0]["write"]
                    say(what, f"PRICE {way:10} {order:9} {'with a flush after each' if flush else 'without flushes':23} {depth:2} at once: {w['iops']:7.0f} a second, {w['clat_ns']['mean'] / 1e6:6.2f} ms, 99%: {w['clat_ns'].get('percentile', {}).get('99.000000', 0) / 1e6:6.2f} ms")
                    if depth == 1:
                        say(what, f"ASKED {way} {order} flush={flush}: the node asks {here}; in the server {there}")
    b.run("qemu-nbd -d /dev/nbd6")


if __name__ == "__main__":
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument("--image", required=True)
    a.add_argument("--work", default="/var/tmp/confirmed")
    a.add_argument("--turns", type=int, default=pace(20, 2))
    a.add_argument("--rehearse", action="store_true", help="all the steps, with two cuts and little measuring")
    a.add_argument("parts", nargs="+")
    A = a.parse_args()
    A.image, A.work = os.path.abspath(A.image), os.path.abspath(A.work)
    drives.A = A
    shutil.rmtree(A.work, ignore_errors=True)
    os.makedirs(A.work)
    with open(f"{A.work}/writer.c", "w") as f:
        f.write(WRITER)
    host("gcc", "-O1", "-Wall", "-static", "-pthread", "-o", f"{A.work}/writer", f"{A.work}/writer.c")
    for p in A.parts:
        print(f"\n=== {p}", flush=True)
        try:
            part(*p.split(":"))
        except (Exception, SystemExit) as e:
            traceback.print_exc()
            broke.append(p)
            say("BROKE", p, e)
    for l in lost:
        say("END: CONFIRMED WRITES WERE LOST, as expected of a server that confirms from its memory:", l)
    say(f"END: {len(servers.failed)} failed, {len(broke)} proved nothing")
    sys.exit(1 if servers.failed else 2 if broke else 0)
