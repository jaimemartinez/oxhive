// The only program of the guest of these trials, which is its init: it writes memory and disk without rest and says how both are.
//
// Each page of its memory has the number of the pass in which it was written, and before it is written again that number is looked
// at: a page that is older than it should, or of another place, is found within one pass. Half of the memory is written once and
// only looked at. The blocks of the disk are the same, written past the cache of the guest.
//
// Its settings come in the command line of the kernel: use=MIB (what it uses) rate=MIB (per second, 0 without rest) disk=0|1 jump=0|1 (only
// reads here and there, which is where small pages cost the most) free=MIB (takes that much when it is told `free`, and gives it back).
// Every millisecond it sends a packet to 10.9.0.1:9000 and on 10.9.0.2:7 it gives back whatever it is told.
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/fs.h>
#include <net/if.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

#define PAGE 4096
#define WORDS (PAGE / 8)
static uint64_t mib = 256, rate, disk, jump, spare;
static volatile uint64_t filled;
static volatile uint64_t passes, wrong, looked, written, blocks, disk_wrong, disk_passes;
static char first[200] = "-";

static uint64_t now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1000000000ull + t.tv_nsec; }
static uint64_t mix(uint64_t x) { x ^= x >> 31; x *= 0x7fb5d329728ea185ull; x ^= x >> 27; return x * 0x81dadef4bc2dd44dull; }

static void fill(uint64_t *p, uint64_t place, uint64_t pass) {
    p[0] = place; p[1] = pass;
    uint64_t x = mix(place * 1000003 + pass + 1);
    for (int i = 2; i < WORDS; i++) p[i] = x += 0x9e3779b97f4a7c15ull;
}
static int is(const uint64_t *p, uint64_t place, uint64_t pass) {
    if (p[0] != place || p[1] != pass) return 0;
    uint64_t x = mix(place * 1000003 + pass + 1);
    for (int i = 2; i < WORDS; i++) if (p[i] != (x += 0x9e3779b97f4a7c15ull)) return 0;
    return 1;
}

static void *memory(void *_) {
    uint64_t n = mib * 256, half = n / 2;
    uint64_t *m = mmap(0, n * PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (m == MAP_FAILED) { wrong = 1; strcpy(first, "no-memory"); return 0; }
    uint64_t t = now();
    for (uint64_t i = 0; i < n; i++) fill(m + i * WORDS, i, 0);
    filled = (now() - t) / 1000000;
    looked = 1;
    for (uint64_t x = 88172645463325252ull, sum = 0; jump;) {
        // Each place depends on what was read in the one before, so that the processor cannot go ahead.
        for (int i = 0; i < 4096; i++) { x ^= x << 13; x ^= x >> 7; x ^= x << 17; sum += m[((x + (sum & 1)) % n) * WORDS + (x >> 40) % WORDS]; }
        written += 4096; passes = 2 + (written >> 20) + (sum == 1);
    }
    for (uint64_t pass = 1;; pass++) {
        uint64_t began = now();
        for (uint64_t i = 0; i < half; i++) {
            uint64_t *p = m + i * WORDS;
            if (!is(p, i, pass - 1)) { if (!wrong++) snprintf(first, sizeof first, "page:%lu:has:%lu/%lu:wanted:%lu", i, p[0], p[1], pass - 1); }
            fill(p, i, pass);
            written++;
            if (rate && i % 256 == 255) {
                int64_t ahead = (int64_t)((i / 256 + 1) * 1000000000ull / rate) - (int64_t)(now() - began);
                if (ahead > 0) { struct timespec t = {ahead / 1000000000, ahead % 1000000000}; nanosleep(&t, 0); }
            }
        }
        // What is not written, a part in each pass so that it does not take the time of the others.
        for (uint64_t i = half + pass % 16; i < n; i += 16) if (!is(m + i * WORDS, i, 0)) { if (!wrong++) snprintf(first, sizeof first, "quiet-page:%lu", i); }
        passes = pass;
    }
}

static void *drive(void *_) {
    int f = open("/dev/vda", O_RDWR | O_DIRECT);
    uint64_t *b, *r, size = 0;
    if (f < 0 || ioctl(f, BLKGETSIZE64, &size) || posix_memalign((void **)&b, PAGE, 1 << 18) || posix_memalign((void **)&r, PAGE, 1 << 18)) { disk_wrong = 1; return 0; }
    // 256 MiB of it in pieces of 256 KiB.
    uint64_t n = (size < (256ull << 20) ? size : (256ull << 20)) >> 18;
    for (uint64_t pass = 1;; pass++) {
        for (uint64_t i = 0; i < n; i++) {
            if (pass > 1) {
                if (pread(f, r, 1 << 18, i << 18) != 1 << 18) disk_wrong++;
                else for (int j = 0; j < 64; j++) if (!is(r + j * WORDS, i * 64 + j, pass - 1)) disk_wrong++;
            }
            for (int j = 0; j < 64; j++) fill(b + j * WORDS, i * 64 + j, pass);
            if (pwrite(f, b, 1 << 18, i << 18) != 1 << 18) disk_wrong++;
            blocks++;
            if (i % 16 == 15 && fdatasync(f)) disk_wrong++;
        }
        disk_passes = pass;
    }
}

static void *echo(void *_) {
    int l = socket(AF_INET, SOCK_STREAM, 0), one = 1;
    setsockopt(l, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    struct sockaddr_in a = {.sin_family = AF_INET, .sin_port = htons(7), .sin_addr.s_addr = INADDR_ANY};
    bind(l, (void *)&a, sizeof a); listen(l, 8);
    for (;;) {
        int c = accept(l, 0, 0); char t[4096]; ssize_t k;
        while ((k = read(c, t, sizeof t)) > 0) {
            if (k >= 4 && !memcmp(t, "free", 4)) {
                char *m = mmap(0, spare << 20, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
                for (uint64_t i = 0; m != MAP_FAILED && i < spare << 20; i += PAGE) m[i] = 1;
                if (write(c, "full", 4) != 4 || read(c, t, sizeof t) <= 0) break;
                munmap(m, spare << 20); k = 4;
            }
            for (ssize_t at = 0, w; at < k; at += w) if ((w = write(c, t + at, k - at)) <= 0) break;
        }
        close(c);
    }
}

static void address(void) {
    int s = socket(AF_INET, SOCK_DGRAM, 0); struct ifreq r; memset(&r, 0, sizeof r); strcpy(r.ifr_name, "eth0");
    struct sockaddr_in *a = (void *)&r.ifr_addr; a->sin_family = AF_INET;
    inet_pton(AF_INET, "10.9.0.2", &a->sin_addr); if (ioctl(s, SIOCSIFADDR, &r)) perror("address");
    inet_pton(AF_INET, "255.255.255.0", &a->sin_addr); ioctl(s, SIOCSIFNETMASK, &r);
    ioctl(s, SIOCGIFFLAGS, &r); r.ifr_flags |= IFF_UP; if (ioctl(s, SIOCSIFFLAGS, &r)) perror("up");
}

int main(void) {
    mkdir("/proc", 0755); mkdir("/dev", 0755);
    mount("p", "/proc", "proc", 0, 0); mount("d", "/dev", "devtmpfs", 0, 0);
    int k = open("/dev/console", O_RDWR); if (k >= 0) { dup2(k, 0); dup2(k, 1); dup2(k, 2); }
    char name[64];
    for (int i = 0; i < 40; i++) { snprintf(name, sizeof name, "/modules/%02d.ko", i); int f = open(name, O_RDONLY); if (f < 0) break; if (syscall(SYS_finit_module, f, "", 0) && errno != EEXIST) perror(name); close(f); }
    char line[2048] = {0}; int f = open("/proc/cmdline", O_RDONLY); if (read(f, line, sizeof line - 1) < 0) perror("cmdline"); close(f);
    for (char *t = strtok(line, " \n"); t; t = strtok(0, " \n")) { sscanf(t, "use=%lu", &mib); sscanf(t, "jump=%lu", &jump); sscanf(t, "free=%lu", &spare); sscanf(t, "rate=%lu", &rate); sscanf(t, "disk=%lu", &disk); }
    for (int i = 0; i < 100 && !if_nametoindex("eth0"); i++) usleep(50000);
    address();
    pthread_t t; pthread_create(&t, 0, echo, 0); pthread_create(&t, 0, memory, 0); if (disk) pthread_create(&t, 0, drive, 0);
    int s = socket(AF_INET, SOCK_DGRAM, 0); struct sockaddr_in to = {.sin_family = AF_INET, .sin_port = htons(9000)}; inet_pton(AF_INET, "10.9.0.1", &to.sin_addr);
    printf("ready\n");
    for (uint64_t n = 1;; n++) {
        char b[512]; int len = snprintf(b, sizeof b, "%lu %lu %lu %lu %lu %lu %lu %lu %lu %s", n, looked, passes, written, wrong, blocks, disk_passes, disk_wrong, filled, first);
        sendto(s, b, len, 0, (void *)&to, sizeof to); usleep(1000);
    }
}
