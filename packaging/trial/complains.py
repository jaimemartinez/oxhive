#!/usr/bin/env python3
"""A guest that makes its QEMU complain as fast as it can does not fill the drive of the node with it, and QEMU leaves no dump of its memory.

    sudo packaging/trial/complains.py --throwaway --work FOLDER

The guest is a kernel of Debian and one program, which tells its disk nonsense, resets it and begins again. QEMU writes a line each time.
It also needs gcc, cpio, grub-pc-bin, grub-common, xorriso and dpkg-dev. Only for a computer that is thrown away after."""
import argparse, glob, os, shutil, subprocess, sys, time

sys.dont_write_bytecode = True
import cards, machines
import installed as t
from installed import check, sh, wait
from machines import title

ID, MOST = 310, 4 << 20
GUEST = r"""
#include <fcntl.h>
#include <glob.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <unistd.h>
#define R(t, at) (*(volatile t *)(at))
static int text(const char *dir, const char *name) {
    char p[300], b[32] = "";
    snprintf(p, sizeof p, "%s/%s", dir, name);
    int f = open(p, O_RDONLY); read(f, b, 31); close(f);
    return strtol(b, 0, 16);
}
int main(void) {
    mount("p", "/proc", "proc", 0, 0); mount("s", "/sys", "sysfs", 0, 0); mount("d", "/dev", "devtmpfs", 0, 0);
    int c = open("/dev/console", O_RDWR); dup2(c, 0); dup2(c, 1); dup2(c, 2);
    glob_t g; char p[300];
    glob("/sys/bus/pci/devices/*", 0, 0, &g);
    for (size_t i = 0; i < g.gl_pathc; i++) {
        char *dir = g.gl_pathv[i];
        int id = text(dir, "device");
        if (text(dir, "vendor") != 0x1af4 || (id != 0x1001 && id != 0x1042)) continue;
        /* Its driver lets go of it. */
        snprintf(p, sizeof p, "%s/driver/unbind", dir);
        int f = open(p, O_WRONLY); write(f, strrchr(dir, '/') + 1, 12); close(f);
        snprintf(p, sizeof p, "%s/enable", dir);
        f = open(p, O_WRONLY); write(f, "1", 1); close(f);
        snprintf(p, sizeof p, "%s/config", dir);
        f = open(p, O_RDWR);
        uint8_t k[256]; pread(f, k, 256, 0);
        /* It may write and read in the memory by itself. */
        uint16_t order = R(uint16_t, k + 4) | 6; pwrite(f, &order, 2, 4);
        uint8_t *common = 0, *notify = 0; uint32_t times = 0;
        for (int at = k[0x34]; at; at = k[at + 1]) {
            if (k[at] != 9 || (k[at + 3] != 1 && k[at + 3] != 2)) continue;
            snprintf(p, sizeof p, "%s/resource%d", dir, k[at + 4]);
            int r = open(p, O_RDWR);
            uint32_t off = R(uint32_t, k + at + 8);
            uint8_t *m = mmap(0, 0x4000, PROT_READ | PROT_WRITE, MAP_SHARED, r, 0);
            if (m == MAP_FAILED) { perror(p); continue; }
            if (k[at + 3] == 1) common = m + off;
            else notify = m + off, times = R(uint32_t, k + at + 16);
        }
        uint8_t *page = mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_LOCKED | MAP_POPULATE, -1, 0);
        uint64_t where = 0;
        pread(open("/proc/self/pagemap", O_RDONLY), &where, 8, (uintptr_t)page / 4096 * 8);
        where = (where & ((1ull << 55) - 1)) * 4096;
        printf("ready %p %p %llx\n", common, notify, (unsigned long long)where);
        if (!common || !notify || !where) continue;
        /* More requests than fit in the queue. */
        R(uint16_t, page + 1024 + 2) = 0xffff;
        for (long n = 0;; n++) {
            R(uint8_t, common + 20) = 0;
            while (R(uint8_t, common + 20)) ;
            R(uint8_t, common + 20) = 3;
            R(uint32_t, common + 8) = 1; R(uint32_t, common + 12) = 1;
            R(uint8_t, common + 20) = 11;
            R(uint16_t, common + 22) = 0;
            R(uint16_t, common + 24) = 16;
            for (int q = 0; q < 3; q++) {
                R(uint32_t, common + 32 + q * 8) = where + q * 1024;
                R(uint32_t, common + 36 + q * 8) = where >> 32;
            }
            R(uint16_t, common + 28) = 1;
            R(uint8_t, common + 20) = 15;
            R(uint16_t, notify + R(uint16_t, common + 30) * times) = 0;
            for (int w = 0; w < 100000 && !(R(uint8_t, common + 20) & 0x40); w++) ;
            if (n % 10000 == 0) printf("%ld\n", n);
        }
    }
    printf("there is no disk\n");
    for (;;) sleep(100);
}
"""


def disc(work):
    root = f"{work}/iso/boot/grub"
    os.makedirs(root)
    os.makedirs(f"{work}/i")
    with open(f"{work}/guest.c", "w") as f:
        f.write(GUEST)
    cards.must("gcc", "-O1", "-w", "-static", "-o", f"{work}/i/init", f"{work}/guest.c")
    cards.must("sh", "-c", f"cd {work}/i && mkdir dev proc sys && find . | cpio -o -H newc --quiet | gzip > {work}/iso/initrd")
    # Only its kernel: installing it would change this computer.
    cards.must("sh", "-c", f"cd {work} && apt-get download $(apt-cache depends linux-image-cloud-amd64 | sed -n 's/.*Depends: \\(linux-image[^ ]*\\)$/\\1/p' | head -1) && dpkg -x linux-image*.deb k")
    shutil.copy(glob.glob(f"{work}/k/boot/vmlinuz-*")[0], f"{work}/iso/vmlinuz")
    with open(f"{root}/grub.cfg", "w") as f:
        f.write("set timeout=0\nmenuentry x {\n linux /vmlinuz quiet iomem=relaxed console=tty0 console=ttyS0\n initrd /initrd\n}\n")
    cards.must("grub-mkrescue", "-o", "/var/lib/oxhive/iso/complains.iso", f"{work}/iso")
    sh("chown", "oxhive:", "/var/lib/oxhive/iso/complains.iso")


def main(a):
    disc(a.work)
    api = machines.Node()
    api.login()
    settings = {"name": "complains", "firmware": "bios", "cores": 1, "memory_mib": 256, "iso": "complains.iso", "boot": "cdrom", "networks": []}
    api.do("POST", "/vms", {"id": ID, "settings": settings, "disks": [{"size_gib": 1, "bus": "virtio"}]})
    api.turn(ID, "start")
    title("its dumps")
    pid = wait(lambda: sh("pgrep", "-f", f"qemu-system.*/vms/{ID}/")).split()[0]
    limit = next(l for l in open(f"/proc/{pid}/limits") if l.startswith("Max core"))
    check(int(limit.split()[4]) <= 1 and int(limit.split()[5]) <= 1, "it cannot leave its memory in the drive:", limit.strip())
    title("its complaints")
    log = f"{cards.MACHINES}/{ID}/qemu.log"
    took = lambda: os.stat(log).st_blocks * 512
    # In a node that is a virtual machine it writes some KiB each second.
    if not check(wait(lambda: took() > MOST, 1500), "the guest can fill it", took()):
        print(open(log, errors="replace").read()[-2000:])
        return
    most = said = last = 0
    end = time.monotonic() + a.seconds
    while time.monotonic() < end:
        now = took()
        most, said, last = max(most, now), said + max(0, now - last), now
        time.sleep(0.2)
    each = said / a.seconds
    print(f"    it said {each / 2**20:.2f} MiB each second, {each * 86400 / 2**30:.0f} GiB in a day; the most that its log took was {most / 2**20:.1f} MiB")
    # What fits, and what it says until somebody looks again.
    check(most < MOST + 12 * each + (1 << 20), "it stays small")
    text = open(log, errors="replace").read()
    print("   ", text[-300:])
    check("was too long" in text[:200] and "\0" not in text and text.count("\n") > 100, "and it still has the last that was said")
    check(api.vm(ID)["status"] == "running", "the machine goes on")
    api.remove(ID)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--throwaway", action="store_true", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("--seconds", type=int, default=60)
    try:
        main(p.parse_args())
    except (SystemExit, LookupError, TypeError, ValueError, OSError, StopIteration, subprocess.SubprocessError) as e:
        check(False, type(e).__name__, e)
    print(f"{len(t.failed)} failed")
    sys.exit(bool(t.failed))
