/* The same work for an ARM guest, for an ordinary one and for the node itself. Built with -static, so
   that nothing of the system where it runs changes it.

     work NAME THREADS SECONDS [FILE | ADDRESS PORT]   prints "R NAME VALUE UNIT"
     work time NAME PROGRAM ...                        the seconds that the program takes
     work serve PORT                                   the other side of the network, on the node */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <fcntl.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define MIB (1024 * 1024)
#define die(what) do { perror(what); _exit(1); } while (0)

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

static double seconds;
static char **args;
static pthread_barrier_t gate;
static _Atomic uint64_t shared;
static volatile uint64_t sink;
static volatile double fsink;

/* Each piece of work does one round and says how much it was. `me` keeps what it needs between rounds. */
struct me { int n; void *a; size_t len; uint64_t x; int fd[4]; };

static uint64_t next(uint64_t *x) { *x ^= *x << 13; *x ^= *x >> 7; *x ^= *x << 17; return *x; }

/* Sorting and a table: branches, loads and arithmetic, as most programs. */
static int cmp(const void *a, const void *b) {
    uint32_t x = *(const uint32_t *)a, y = *(const uint32_t *)b;
    return x < y ? -1 : x > y;
}
static double integer(struct me *m) {
    static __thread uint32_t v[4096], t[1024];
    uint64_t h = 0xcbf29ce484222325;
    for (int i = 0; i < 4096; i++) v[i] = next(&m->x);
    qsort(v, 4096, 4, cmp);
    for (int k = 0; k < 8; k++)
        for (int i = 0; i < 4096; i++) { h = (h ^ v[i]) * 0x100000001b3; t[h >> 54] += h & 1 ? v[i] : (uint32_t)i; }
    sink = h + t[5];
    return 1;
}

/* Products of matrices, which the compiler turns into vector instructions. */
static double floating(struct me *m) {
    static __thread double a[64][64], b[64][64], c[64][64];
    for (int i = 0; i < 64; i++) for (int j = 0; j < 64; j++) { a[i][j] = i + j * .5; b[i][j] = i - j * .25; c[i][j] = 0; }
    for (int i = 0; i < 64; i++) for (int k = 0; k < 64; k++) for (int j = 0; j < 64; j++) c[i][j] += a[i][k] * b[k][j];
    fsink = c[7][9] + m->n;
    return 1;
}

/* Many small functions: each one signs and checks its return address where the processor has that. */
static __attribute__((noinline)) unsigned fib(unsigned n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
static double calls(struct me *m) { sink = fib(20) + m->n; return 21891; }

static double copy(struct me *m) {
    if (!m->a) { m->a = malloc(64 * MIB); if (!m->a) die("malloc"); memset(m->a, 1, 64 * MIB); }
    memcpy(m->a, (char *)m->a + 32 * MIB, 32 * MIB);
    sink = *(char *)m->a;
    return 32;
}

/* Jumps through 64 MiB, a page each time: what the translation of addresses costs. */
static double chase(struct me *m) {
    size_t n = 64 * MIB / 64;
    uint64_t *p = m->a;
    if (!p) {
        p = m->a = malloc(64 * MIB);
        if (!p) die("malloc");
        for (size_t i = 0; i < n; i++) p[i * 8] = i;
        for (size_t i = n - 1; i; i--) { size_t j = next(&m->x) % i; uint64_t t = p[i * 8]; p[i * 8] = p[j * 8]; p[j * 8] = t; }
        m->x = 0;
    }
    for (int i = 0; i < 10000; i++) m->x = p[m->x * 8];
    sink = m->x;
    return 10000;
}

static double calls_system(struct me *m) { for (int i = 0; i < 1000; i++) syscall(SYS_getppid); (void)m; return 1000; }

static double forks(struct me *m) {
    pid_t p = fork();
    if (p < 0) die("fork");
    if (!p) _exit(0);
    waitpid(p, 0, 0);
    (void)m;
    return 1;
}

static double execs(struct me *m) {
    pid_t p = fork();
    int st;
    if (p < 0) die("fork");
    if (!p) { execl(args[0], "work", "nothing", (char *)0); _exit(1); }
    waitpid(p, &st, 0);
    if (st) { fprintf(stderr, "exec of %s failed\n", args[0]); _exit(1); }
    (void)m;
    return 1;
}

/* A byte that goes to another process and comes back: the scheduler and the interrupts between processors. */
static double switches(struct me *m) {
    char c = 0;
    if (!m->fd[1]) {
        if (pipe(m->fd) || pipe(m->fd + 2)) die("pipe");
        if (!fork()) { close(m->fd[1]); close(m->fd[2]); while (read(m->fd[0], &c, 1) == 1 && write(m->fd[3], &c, 1) == 1); _exit(0); }
        close(m->fd[0]); close(m->fd[3]);
    }
    for (int i = 0; i < 10; i++) if (write(m->fd[1], &c, 1) != 1 || read(m->fd[2], &c, 1) != 1) die("pipe");
    return 10;
}

static double atomics(struct me *m) { for (int i = 0; i < 1000; i++) atomic_fetch_add(&shared, 1); (void)m; return 1000; }

/* Straight to the drive of the machine, without the memory of its system. */
static double disk(struct me *m, int writes, size_t len) {
    if (!m->a) {
        if ((m->fd[0] = open(args[4], (writes ? O_WRONLY : O_RDONLY) | O_DIRECT)) < 0) die(args[4]);
        m->len = lseek(m->fd[0], 0, SEEK_END);
        if (m->len < 256 * MIB || posix_memalign(&m->a, 65536, len)) { fprintf(stderr, "%s is too small\n", args[4]); _exit(1); }
        memset(m->a, 0x5a, len);
        m->n = 0;
    }
    off_t at = len == MIB ? (off_t)(m->n++ % (m->len / MIB)) * MIB : (off_t)(next(&m->x) % (m->len / len) * len);
    if ((writes ? pwrite(m->fd[0], m->a, len, at) : pread(m->fd[0], m->a, len, at)) != (ssize_t)len) die("drive");
    return 1;
}
static double seqread(struct me *m) { return disk(m, 0, MIB); }
static double seqwrite(struct me *m) { return disk(m, 1, MIB); }
/* 4 KiB is what databases ask for. The drive accepts it also with larger pages. */
static double randread(struct me *m) { return disk(m, 0, 4096); }
static double randwrite(struct me *m) { return disk(m, 1, 4096); }

static int dial(char kind) {
    struct sockaddr_in a = { .sin_family = AF_INET, .sin_port = htons(atoi(args[5])) };
    int one = 1, s = socket(AF_INET, SOCK_STREAM, 0);
    inet_pton(AF_INET, args[4], &a.sin_addr);
    if (s < 0 || connect(s, (void *)&a, sizeof a)) die("connect");
    setsockopt(s, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
    if (write(s, &kind, 1) != 1) die("send");
    return s;
}
static double net(struct me *m, char kind) {
    if (!m->a) { m->a = calloc(1, 128 * 1024); m->fd[0] = dial(kind); }
    ssize_t n = kind == 'S' ? write(m->fd[0], m->a, 128 * 1024) : read(m->fd[0], m->a, 128 * 1024);
    if (n <= 0) die("network");
    return n * 8 / 1e6;
}
static double netsend(struct me *m) { return net(m, 'S'); }
static double netreceive(struct me *m) { return net(m, 'R'); }
static double netround(struct me *m) {
    char c = 0;
    if (!m->a) { m->a = m; m->fd[0] = dial('P'); }
    if (write(m->fd[0], &c, 1) != 1 || read(m->fd[0], &c, 1) != 1) die("network");
    return 1;
}

/* Pages of a web server, one after the other on the same connection. The first says how long they all are. */
static double web(struct me *m) {
    static const char ask[] = "GET /page.html HTTP/1.1\r\nHost: a\r\n\r\n";
    char b[16384];
    if (!m->a) {
        m->a = m;
        struct sockaddr_in a = { .sin_family = AF_INET, .sin_port = htons(atoi(args[5])) };
        int one = 1;
        inet_pton(AF_INET, args[4], &a.sin_addr);
        if ((m->fd[0] = socket(AF_INET, SOCK_STREAM, 0)) < 0 || connect(m->fd[0], (void *)&a, sizeof a)) die("connect");
        setsockopt(m->fd[0], IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
        if (write(m->fd[0], ask, sizeof ask - 1) < 0) die("send");
        usleep(500000);
        ssize_t n = read(m->fd[0], b, sizeof b);
        if (n < 12 || memcmp(b + 9, "200", 3)) { fprintf(stderr, "no page\n"); _exit(1); }
        m->len = n;
        return 1;
    }
    if (write(m->fd[0], ask, sizeof ask - 1) < 0) die("send");
    for (size_t left = m->len; left;) {
        ssize_t n = read(m->fd[0], b, left);
        if (n <= 0) die("page");
        left -= n;
    }
    return 1;
}

static const struct { const char *name; double (*f)(struct me *); const char *unit; } all[] = {
    { "integer", integer, "rounds/s" }, { "float", floating, "rounds/s" }, { "calls", calls, "calls/s" },
    { "copy", copy, "MiB/s" }, { "chase", chase, "loads/s" }, { "syscall", calls_system, "calls/s" },
    { "fork", forks, "forks/s" }, { "exec", execs, "programs/s" }, { "switch", switches, "turns/s" },
    { "atomic", atomics, "sums/s" }, { "seqread", seqread, "MiB/s" }, { "seqwrite", seqwrite, "MiB/s" },
    { "randread", randread, "reads/s" }, { "randwrite", randwrite, "writes/s" }, { "send", netsend, "Mbit/s" },
    { "receive", netreceive, "Mbit/s" }, { "round", netround, "turns/s" }, { "web", web, "pages/s" },
};

struct job { int which, n; double done, took; };

static void *thread(void *p) {
    struct job *j = p;
    struct me m = { .n = j->n, .x = 0x9e3779b97f4a7c15u * (j->n + 1) };
    all[j->which].f(&m); /* The first round prepares and lets the code be translated. */
    pthread_barrier_wait(&gate);
    double began = now(), t;
    do j->done += all[j->which].f(&m); while ((t = now()) - began < seconds);
    j->took = t - began;
    return 0;
}

static void serve(int port) {
    struct sockaddr_in a = { .sin_family = AF_INET, .sin_port = htons(port) };
    int one = 1, l = socket(AF_INET, SOCK_STREAM, 0);
    static char buf[256 * 1024];
    signal(SIGCHLD, SIG_IGN);
    signal(SIGPIPE, SIG_IGN);
    setsockopt(l, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
    if (bind(l, (void *)&a, sizeof a) || listen(l, 16)) die("serve");
    for (;;) {
        int s = accept(l, 0, 0);
        if (s < 0) continue;
        if (!fork()) {
            char k;
            setsockopt(s, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
            if (read(s, &k, 1) != 1) _exit(0);
            if (k == 'S') while (read(s, buf, sizeof buf) > 0);
            if (k == 'R') while (write(s, buf, sizeof buf) > 0);
            if (k == 'P') while (read(s, &k, 1) == 1 && write(s, &k, 1) == 1);
            _exit(0);
        }
        close(s);
    }
}

int main(int argc, char **argv) {
    args = argv;
    if (argc == 2 && !strcmp(argv[1], "nothing")) return 0;
    if (argc == 3 && !strcmp(argv[1], "serve")) serve(atoi(argv[2]));
    if (argc > 3 && !strcmp(argv[1], "time")) {
        double began = now();
        int st;
        pid_t p = fork();
        if (!p) { execvp(argv[3], argv + 3); die(argv[3]); }
        if (p < 0 || waitpid(p, &st, 0) != p || st) { fprintf(stderr, "%s failed\n", argv[3]); return 1; }
        printf("R %s %.3f s\n", argv[2], now() - began);
        return 0;
    }
    if (argc < 4) { fprintf(stderr, "see the beginning of work.c\n"); return 2; }
    int threads = atoi(argv[2]);
    seconds = atof(argv[3]);
    for (size_t w = 0; w < sizeof all / sizeof *all; w++) {
        if (strcmp(all[w].name, argv[1])) continue;
        if ((w >= 10 && argc < 5) || (w >= 14 && argc < 6) || threads < 1 || threads > 64) return 2;
        pthread_t id[64];
        struct job j[64] = { 0 };
        double rate = 0;
        pthread_barrier_init(&gate, 0, threads);
        for (int i = 0; i < threads; i++) { j[i].which = w; j[i].n = i; if (pthread_create(&id[i], 0, thread, &j[i])) die("thread"); }
        for (int i = 0; i < threads; i++) { pthread_join(id[i], 0); rate += j[i].done / j[i].took; }
        printf("R %s%s %.3f %s\n", argv[1], threads > 1 ? "-all" : "", rate, all[w].unit);
        return 0;
    }
    fprintf(stderr, "no work called %s\n", argv[1]);
    return 2;
}
