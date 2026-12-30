"""Copies again and again the disk of a Linux that writes, with what Oxhive asks QEMU for. That Linux is only the kernel of this
computer and one program. Each write has its number in a place of its own, and the machine is stopped before looking: what the copy lacks is lost.

    sudo packaging/trial/loses.py FOLDER old|corrected [--rehearse]

It needs KVM, gcc, cpio and zstd. With `corrected` it ends with 1 if anything is lost. With the old one it only tells how much.
"""
import json, os, re, shutil, socket, subprocess, sys, time
WORK, SOUND, SHORT = sys.argv[1], sys.argv[2] == "corrected", "--rehearse" in sys.argv
BLOCKS, STEP = 1 << (14 if SHORT else 17), 65536
WRITER = r'''
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/syscall.h>
#include <unistd.h>
static atomic_long turn;
static long blocks;
static int f;
static void *one(void *_) {
    char *buf, text[17];
    if (posix_memalign((void **)&buf, 4096, 4096)) return 0;
    for (;;) {
        long n = atomic_fetch_add(&turn, 1);
        if (n >= blocks) return 0;
        snprintf(text, sizeof text, "%016lx", n + 1);
        for (int i = 0; i < 4096; i += 16) memcpy(buf + i, text, 16);
        if (pwrite(f, buf, 4096, (n * 48271 + 7) % blocks * STEP) != 4096) printf("write %ld: %s\n", n, strerror(errno));
        usleep(4000);
    }
}
int main(int _, char **a) {
    char name[64];
    mount("dev", "/dev", "devtmpfs", 0, 0);
    int c = open("/dev/console", O_RDWR);
    dup2(c, 0), dup2(c, 1), dup2(c, 2);
    setvbuf(stdout, 0, _IOLBF, 0);
    for (int i = 0; snprintf(name, sizeof name, "/m%d.ko", i), !access(name, R_OK); i++) {
        int m = open(name, O_RDONLY);
        if (syscall(SYS_finit_module, m, "", 0) && errno != EEXIST) printf("%s: %s\n", name, strerror(errno));
    }
    for (int i = 0; (f = open("/dev/vda", O_RDWR | O_DIRECT)) < 0 && i < 100; i++) usleep(100000);
    if (f < 0) printf("no disk: %s\n", strerror(errno));
    else {
        blocks = atol(a[1]);
        printf("it writes\n");
        for (int i = 0; i < atoi(a[2]); i++) { pthread_t t; pthread_create(&t, 0, one, 0); }
    }
    for (;;) pause();
}
'''


def must(*a, **k):
    r = subprocess.run(a, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, **k)
    if r.returncode:
        raise SystemExit(f"{' '.join(a)}: {r.stdout.strip()}")
    return r.stdout.strip()


def system():
    """The first files of that Linux: the program, and what its kernel needs to see the disk."""
    at = f"{WORK}/first"
    shutil.rmtree(at, ignore_errors=True)
    os.makedirs(f"{at}/dev")
    with open(f"{WORK}/init.c", "w") as f:
        f.write(WRITER)
    must("gcc", "-O2", "-static", "-pthread", f"-DSTEP={STEP}L", "-o", f"{at}/init", f"{WORK}/init.c")
    needs = []
    for m in ("virtio_pci", "virtio_blk"):
        for line in must("modprobe", "--show-depends", m).splitlines():
            if line.startswith("insmod ") and (file := line.split()[1]) not in needs:
                needs.append(file)
    for i, file in enumerate(needs):
        tool = {".zst": ["zstd", "-dc"], ".xz": ["xz", "-dc"], ".gz": ["gzip", "-dc"]}.get(os.path.splitext(file)[1], ["cat"])
        with open(f"{at}/m{i}.ko", "wb") as f:
            subprocess.run([*tool, file], stdout=f, check=True)
    print("its kernel:", os.uname().release, "with", [os.path.basename(n) for n in needs], flush=True)
    must("sh", "-c", f"cd {at} && find . | cpio -o -H newc --quiet >{WORK}/first.cpio")


class Qmp:
    def __init__(self, path):
        end = time.time() + 30
        while True:
            try:
                self.s = socket.socket(socket.AF_UNIX)
                self.s.connect(path)
                break
            except OSError:
                self.s.close()
                if time.time() > end: raise
                time.sleep(0.2)
        self.f = self.s.makefile("rw")
        self.f.readline()
        self("qmp_capabilities")
    def __call__(self, command, **a):
        self.f.write(json.dumps({"execute": command, "arguments": a}) + "\n")
        self.f.flush()
        while True:
            line = self.f.readline()
            if not line: raise SystemExit(f"QEMU ended at {command}")
            v = json.loads(line)
            if "error" in v: raise SystemExit(f"{command}: {v['error']}")
            if "return" in v: return v["return"]


def numbers(path):
    """Every number that the disk has, wherever it is."""
    got = set()
    with open(path, "rb") as f:
        for e in json.loads(must("qemu-img", "map", "-U", "-f", "qcow2", "--output=json", path)):
            if e["data"] and "offset" in e:
                for at in range(0, e["length"], STEP):
                    f.seek(e["offset"] + at)
                    if (text := f.read(16)).strip(b"\0"):
                        got.add(int(text, 16) - 1)
    return got


def disk(name, path, small):
    # With so few tables in memory each step of the copy puts out one that was changed: it does not wait for the drive, so that it ends.
    cache = {"l2-cache-size": 65536, "l2-cache-entry-size": 4096} if small else {}
    return {"driver": "qcow2", "node-name": name, "discard": "unmap", "cache": {"direct": True, "no-flush": small}, "file": {"driver": "file", "filename": path}, **cache}


def one_disk(small, mode, rows):
    # The copy waits its turn among all that write, at each step.
    blocks, threads = (min(BLOCKS, 1 << 14), 8) if small else (BLOCKS, 64)
    source, target, at, serial = (f"{WORK}/{f}" for f in ("source.qcow2", "target.qcow2", "qmp", "serial.log"))
    for f in (source, target, at, serial):
        if os.path.exists(f): os.remove(f)
    must("qemu-img", "create", "-q", "-f", "qcow2", source, str(blocks * STEP))
    p = subprocess.Popen(["qemu-system-x86_64", "-machine", "q35,accel=kvm", "-cpu", "host", "-m", "1024", "-smp", "2", "-nodefaults", "-display", "none", "-qmp", f"unix:{at},server=on,wait=off",
        "-kernel", f"/boot/vmlinuz-{os.uname().release}", "-initrd", f"{WORK}/first.cpio", "-append", f"console=ttyS0 panic=-1 loglevel=4 -- {blocks} {threads}", "-serial", f"file:{serial}", "-no-reboot",
        "-blockdev", json.dumps(disk("disk1", source, small)), "-device", "virtio-blk-pci,drive=disk1"])
    try:
        q, end = Qmp(at), time.time() + 60
        while not q("query-blockstats")[0]["stats"]["wr_operations"]:
            if time.time() > end:
                raise SystemExit("its Linux never writes")
            time.sleep(0.2)
        top, turn, last = 0, 0, time.time() + 240
        while top < blocks * 0.9 and turn < (3 if SHORT else 15) and time.time() < last:
            turn += 1
            must("qemu-img", "create", "-q", "-f", "qcow2", target, str(blocks * STEP))
            q("blockdev-add", **disk("copy", target, False))
            q("blockdev-mirror", **{"job-id": "m", "device": "disk1", "target": "copy", "sync": "full", "copy-mode": mode, "on-source-error": "report", "on-target-error": "report"})
            job = lambda: next((j for j in q("query-block-jobs") if j["device"] == "m"), None)
            end = time.time() + 300
            while (j := job()) and not j["offset"]:
                if time.time() > end: raise SystemExit(f"the copy does not begin: {j}")
                time.sleep(0.05)
            time.sleep(1.5)
            # From here on nobody writes, and the copy has to become equal.
            q("stop")
            while not ((j := job()) and j["ready"] and j["offset"] == j["len"]):
                if not j or time.time() > end + 120: raise SystemExit(f"the copy did not end: {j}")
                time.sleep(0.05)
            q("block-job-cancel", device="m")
            while job(): time.sleep(0.05)
            q("blockdev-del", **{"node-name": "copy"})
            here, there = numbers(source), numbers(target)
            # In order, but the last ones, that several take at once.
            top = max(here, default=0)
            gaps, lost = [n for n in range(top - 256) if n not in here], sorted(here - there)
            if gaps: raise SystemExit(f"the source itself lacks {len(gaps)}: the trial is wrong")
            rows.append(len(lost))
            print(f"  copy {turn}: {len(here)} writes, {len(lost)} not in the copy {lost[:6]}", flush=True)
            os.remove(target)
            q("cont")
    except BaseException:
        if os.path.exists(serial):
            print("the last that its Linux said:\n" + open(serial, errors="replace").read()[-6000:], flush=True)
        raise
    finally:
        p.kill(), p.wait()
        said = open(serial, errors="replace").read() if os.path.exists(serial) else ""
        if wrong := re.findall(r"^write \d+: .*$", said, re.M):
            print("its Linux saw errors:", wrong[:5])


def main():
    os.makedirs(WORK, exist_ok=True)
    system()
    version, all_ = must("qemu-system-x86_64", "--version").splitlines()[0], 0
    table = []
    for small in (False, True):
        for mode in ("background", "write-blocking"):
            rows = []
            print(f"{'a cache of 64 KiB for the tables of the disk' if small else 'as Oxhive starts it'}, {mode}", flush=True)
            for _ in range(1 if SHORT else 2): one_disk(small, mode, rows)
            table.append((("small cache" if small else "as Oxhive starts it"), mode, len(rows), sum(map(bool, rows)), sum(rows)))
            all_ += sum(rows)
    if not all(r[2] for r in table):
        sys.exit("FAIL a case made no copy")
    print(version, "\ndisk, copy mode, copies, copies that lack something, writes lost")
    for r in table: print("  ", *r, sep=" | ")
    print("load", os.getloadavg(), "processors", os.cpu_count())
    if SOUND and all_: sys.exit("FAIL the corrected one loses writes too")
    print("it loses writes" if all_ else "nothing was lost" + ("" if SOUND else ": the fault was not provoked"))


main()
