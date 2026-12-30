// The first program of a guest that is moved while it works (moves.py). It writes in all of its memory without rest and looks at what it wrote before; it looks at the clocks from every processor; and each second it says so.
//     gcc -O2 -static -pthread -o moves-guest moves.c
#define _GNU_SOURCE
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
#include <sys/sysinfo.h>
#include <time.h>
#include <unistd.h>

#define WORDS 512
static uint64_t *all;
static size_t pages, share;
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
        // The time of all of them never goes back.
        uint64_t before = atomic_load(&last), t = now(CLOCK_MONOTONIC);
        if (t < before) wrong("time", before, t, me);
        while (before < t && !atomic_compare_exchange_weak(&last, &before, t)) {}
    }
    return NULL;
}

int main(void) {
    mkdir("/dev", 0755), mkdir("/proc", 0755), mkdir("/sys", 0755);
    mount("dev", "/dev", "devtmpfs", 0, NULL), mount("proc", "/proc", "proc", 0, NULL), mount("sys", "/sys", "sysfs", 0, NULL);
    int c = open("/dev/console", O_RDWR);
    if (c >= 0) dup2(c, 0), dup2(c, 1), dup2(c, 2);
    setvbuf(stdout, NULL, _IOLBF, 0);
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
    for (uint64_t n = 1;; n++) {
        struct timespec one = {1, 0};
        uint64_t began = now(CLOCK_MONOTONIC);
        nanosleep(&one, NULL);
        char clock[32] = "";
        int f = open("/sys/devices/system/clocksource/clocksource0/current_clocksource", O_RDONLY);
        if (f >= 0) read(f, clock, sizeof clock - 1), close(f);
        clock[strcspn(clock, "\n")] = 0;
        printf("=turn %llu cpus %zu pages %zu written %lu bad %lu slept %llu ms clock %s\n", (unsigned long long)n, cpus, pages, atomic_load(&written), atomic_load(&bad), (unsigned long long)(now(CLOCK_MONOTONIC) - began) / 1000000, clock);
    }
}
