// The first program of a guest that is moved while it works (moves.py). It writes in all of its memory without rest and looks at what it wrote before; it looks at the clocks from every processor; and each second it says so.
// If it has disks of VirtIO it writes the same in all of them, looks at what it wrote before, and says what is safe in them since the last fsync.
//     gcc -O2 -static -pthread -o moves-guest moves.c
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/sysinfo.h>
#include <time.h>
#include <unistd.h>

#define WORDS 512
static uint64_t *all;
static size_t pages, share;
// Microseconds that are waited after each page: `calm=N`.
static unsigned calm;
static atomic_ulong bad, written, last;

static uint64_t now(int which) {
    struct timespec t;
    clock_gettime(which, &t);
    return t.tv_sec * 1000000000ull + t.tv_nsec;
}
static uint64_t mix(uint64_t x) {
    x = (x ^ x >> 30) * 0xbf58476d1ce4e5b9ull;
    x = (x ^ x >> 27) * 0x94d049bb133111ebull;
    return x ^ x >> 31;
}
static void wrong(const char *what, uint64_t a, uint64_t b, uint64_t c) {
    if (atomic_fetch_add(&bad, 1) < 20) printf("=bad %s %llu %llu %llu\n", what, (unsigned long long)a, (unsigned long long)b, (unsigned long long)c);
}

// Each one has its part of the memory. The first word of a page says how many times it was written, and the others come out of that and of the place.
static void *works(void *arg) {
    size_t me = (size_t)arg;
    cpu_set_t on;
    CPU_ZERO(&on);
    CPU_SET(me, &on);
    if (sched_setaffinity(0, sizeof on, &on)) wrong("processor", me, 0, 0);
    uint32_t *turns = calloc(share, sizeof *turns);
    double kept = 0;
    for (uint64_t n = 0;; n++) {
        size_t i = mix(n * 64 + me) % share, page = me * share + i;
        uint64_t *p = all + page * WORDS, turn = turns[i];
        for (int w = 0; w < WORDS; w++) {
            uint64_t want = turn ? w ? mix(turn << 40 ^ (uint64_t)page << 9 ^ w) : turn : 0;
            if (p[w] != want) {
                wrong("page", page, w, p[w] ^ want);
                break;
            }
        }
        turns[i] = ++turn;
        p[0] = turn;
        for (int w = 1; w < WORDS; w++) p[w] = mix(turn << 40 ^ (uint64_t)page << 9 ^ w);
        // What is only in the registers of the floating point.
        kept += 1;
        if (kept != (double)(n + 1)) wrong("number", n, 0, 0);
        atomic_fetch_add(&written, 1);
        if (calm) usleep(calm);
        // The time of all of them never goes back.
        uint64_t before = atomic_load(&last), t = now(CLOCK_MONOTONIC);
        if (t < before) wrong("time", before, t, me);
        while (before < t && !atomic_compare_exchange_weak(&last, &before, t)) {}
    }
    return NULL;
}

// The write `n` goes to the block mix(n) of them, and says its number and its place in each sector.
#define BLOCKS 16384
#define DISKS 4
static int disks[DISKS], many;
// Which guest it is, if several use the same disks one after another: `epoch=N` in the line of the kernel.
static uint64_t epoch;
static atomic_ulong safe, done;
static void block(uint64_t *b, uint64_t n, uint64_t at) {
    for (int w = 0; w < WORDS; w++) b[w] = w % 8 == 0 ? n : w % 8 == 1 ? at : w % 8 == 2 ? (uint64_t)w : w % 8 == 3 ? epoch : 0;
}
static void *writes(void *arg) {
    static uint64_t is[BLOCKS];
    uint64_t *b = aligned_alloc(4096, 4096), *want = aligned_alloc(4096, 4096);
    for (uint64_t n = 1;; n++) {
        uint64_t at = mix(n) % BLOCKS;
        for (int d = 0; d < many; d++) {
            if (is[at]) {
                block(want, is[at], at);
                if (pread(disks[d], b, 4096, at * 4096) != 4096) wrong("read", d, at, errno);
                else if (memcmp(b, want, 4096)) wrong("disk", d, at, b[0]);
            }
            block(b, n, at);
            if (pwrite(disks[d], b, 4096, at * 4096) != 4096) wrong("write", d, at, errno);
        }
        is[at] = n;
        atomic_store(&done, n);
        if (n % 16 == 0) {
            int good = 1;
            for (int d = 0; d < many; d++) if (fsync(disks[d])) good = 0, wrong("fsync", d, n, errno);
            if (good) atomic_store(&safe, n);
        }
    }
    return arg;
}
// The modules that are in its disk of the start, in their order, and the disks after them.
static void find(void) {
    for (int m = 0;; m++) {
        char name[32];
        snprintf(name, sizeof name, "/m/%02d.ko", m);
        int f = open(name, O_RDONLY);
        if (f < 0) break;
        if (syscall(SYS_finit_module, f, "", 0)) wrong("module", m, errno, 0);
        close(f);
    }
    if (access("/m/00.ko", F_OK)) return;
    for (int d = 0; d < DISKS; d++) {
        char name[16];
        snprintf(name, sizeof name, "/dev/vd%c", 'a' + d);
        for (int wait = 0; wait < (d ? 1 : 500) && access(name, F_OK); wait++) usleep(10000);
        if ((disks[many] = open(name, O_RDWR | O_DIRECT)) >= 0) many++;
    }
}

int main(void) {
    mkdir("/dev", 0755), mkdir("/proc", 0755), mkdir("/sys", 0755);
    mount("dev", "/dev", "devtmpfs", 0, NULL), mount("proc", "/proc", "proc", 0, NULL), mount("sys", "/sys", "sysfs", 0, NULL);
    int c = open("/dev/console", O_RDWR);
    if (c >= 0) dup2(c, 0), dup2(c, 1), dup2(c, 2);
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (getenv("calm")) calm = atoi(getenv("calm"));
    if (getenv("epoch")) epoch = strtoull(getenv("epoch"), NULL, 10);
    find();
    struct sysinfo i;
    sysinfo(&i);
    size_t cpus = get_nprocs();
    share = i.totalram / 2 / 4096 / cpus, pages = share * cpus;
    all = mmap(NULL, pages * 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (all == MAP_FAILED) return 1;
    for (size_t n = 0; n < cpus; n++) {
        pthread_t t;
        pthread_create(&t, NULL, works, (void *)n);
    }
    if (many) {
        pthread_t t;
        pthread_create(&t, NULL, writes, NULL);
    }
    for (uint64_t n = 1;; n++) {
        struct timespec one = {1, 0};
        uint64_t began = now(CLOCK_MONOTONIC);
        nanosleep(&one, NULL);
        char clock[32] = "";
        int f = open("/sys/devices/system/clocksource/clocksource0/current_clocksource", O_RDONLY);
        if (f >= 0) read(f, clock, sizeof clock - 1), close(f);
        clock[strcspn(clock, "\n")] = 0;
        if (many) printf("=disks %d safe %lu done %lu\n", many, atomic_load(&safe), atomic_load(&done));
        printf("=turn %llu cpus %zu pages %zu written %lu bad %lu slept %llu ms clock %s\n", (unsigned long long)n, cpus, pages, atomic_load(&written), atomic_load(&bad), (unsigned long long)(now(CLOCK_MONOTONIC) - began) / 1000000, clock);
    }
}
