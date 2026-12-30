/* The system inside of the machines that against.py measures: the only program of a Linux, or the other end of its network with an argument.
 * It obeys lines of its serial port and answers each one with a line that begins with "= ". No library but that of C, so that the same
 * thing runs in both engines and in any processor. */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <net/if.h>
#include <net/route.h>
#include <netinet/tcp.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/reboot.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>
#ifdef __x86_64__
#include <sys/io.h>
#endif

#define MIB (1u << 20)
#define MOST 64

static double now(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec / 1e9;
}

/* Of each thread, so that they do not wait for one another. */
static uint64_t next(uint64_t *s)
{
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    return *s;
}

static int smaller(const void *a, const void *b)
{
    float x = *(const float *)a, y = *(const float *)b;
    return (x > y) - (x < y);
}

struct job {
    int fd, writes, spread;
    size_t block;
    uint64_t size, seed, ops;
    double seconds, took;
    float *each;
    size_t kept;
    int error;
};

#define KEPT 200000

static void *disk_work(void *p)
{
    struct job *j = p;
    void *b;
    if (posix_memalign(&b, 4096, j->block)) {
        j->error = ENOMEM;
        return NULL;
    }
    memset(b, 0x5a, j->block);
    uint64_t blocks = j->size / j->block, at = next(&j->seed) % blocks;
    double began = now(), last = began, end = began + j->seconds;
    while (last < end) {
        at = j->spread ? next(&j->seed) % blocks : (at + 1) % blocks;
        ssize_t n = j->writes ? pwrite(j->fd, b, j->block, at * j->block) : pread(j->fd, b, j->block, at * j->block);
        if (n != (ssize_t)j->block) {
            j->error = n < 0 ? errno : EIO;
            break;
        }
        double t = now();
        if (j->kept < KEPT)
            j->each[j->kept++] = (t - last) * 1e6;
        last = t;
        j->ops++;
    }
    j->took = last - began;
    free(b);
    return NULL;
}

static void disk(const char *dev, size_t block, int writes, int spread, int deep, double seconds)
{
    struct job j[MOST] = {0};
    pthread_t t[MOST];
    int fd = open(dev, O_RDWR | O_DIRECT);
    off_t size = fd < 0 ? -1 : lseek(fd, 0, SEEK_END);
    if (size <= 0 || deep < 1 || deep > MOST) {
        printf("= error %s: %s\n", dev, strerror(errno));
        return;
    }
    for (int i = 0; i < deep; i++) {
        j[i] = (struct job){.fd = fd, .writes = writes, .spread = spread, .block = block, .size = size, .seed = 88172645463325252ull + i * 7919, .seconds = seconds, .each = malloc(KEPT * sizeof(float))};
        pthread_create(&t[i], NULL, disk_work, &j[i]);
    }
    uint64_t ops = 0;
    size_t kept = 0;
    double most = 0;
    int error = 0;
    float *all = malloc(deep * KEPT * sizeof(float));
    for (int i = 0; i < deep; i++) {
        pthread_join(t[i], NULL);
        ops += j[i].ops;
        most = j[i].took > most ? j[i].took : most;
        error = error ? error : j[i].error;
        memcpy(all + kept, j[i].each, j[i].kept * sizeof(float));
        kept += j[i].kept;
        free(j[i].each);
    }
    close(fd);
    if (error || !kept) {
        printf("= error %s: %s\n", dev, strerror(error));
    } else {
        qsort(all, kept, sizeof(float), smaller);
        printf("= {\"ops\": %llu, \"per_s\": %.1f, \"mb_per_s\": %.1f, \"us\": %.2f, \"us99\": %.2f}\n", (unsigned long long)ops, ops / most, ops * (double)block / most / 1e6, all[kept / 2], all[kept * 99 / 100]);
    }
    free(all);
}

/* How long it takes to ask something of a device that is a program: what the processor does by itself is not in it. */
static void door(unsigned port, long times)
{
#ifdef __x86_64__
    if (iopl(3)) {
        printf("= error iopl: %s\n", strerror(errno));
        return;
    }
    unsigned sum = 0;
    float *each = malloc(1000 * sizeof(float));
    for (int i = 0; i < 1000; i++) {
        double t = now();
        for (long k = 0; k < times / 1000; k++)
            sum += inb(port);
        each[i] = (now() - t) * 1e9 / (times / 1000);
    }
    qsort(each, 1000, sizeof(float), smaller);
    printf("= {\"ns\": %.0f, \"ns99\": %.0f, \"sum\": %u}\n", each[500], each[990], sum);
    free(each);
#else
    printf("= error there are no ports here (%u, %ld)\n", port, times);
#endif
}

/* What another processor has to be translated for. Each one gives how many times per second. */
static volatile double keep_float;
static volatile uint64_t keep_whole;

static void compute(double seconds)
{
    uint64_t n, s = 88172645463325252ull, sum;
    double end, began;
#define FOR(name, each, ...)                                                                                                                                                                                               \
    for (n = 0, began = now(), end = began + seconds; now() < end; n += each) {                                                                                                                                              \
        __VA_ARGS__                                                                                                                                                                                                          \
    }                                                                                                                                                                                                                       \
    printf("%s\"%s\": %.0f", name[0] == 'w' ? "= {" : ", ", name, n / (now() - began));
    FOR("whole", 100000, { sum = 0; for (int i = 0; i < 100000; i++) sum += next(&s) * 31 + (sum >> 3); keep_whole = sum; })
    FOR("float", 100000, { double x = 1.5; for (int i = 0; i < 100000; i++) x = x * 1.0000001 + 0.3 / (x + 1); keep_float = x; })
    static double a[4096], b[4096];
    FOR("vectors", 4096 * 16, { for (int k = 0; k < 16; k++) for (int i = 0; i < 4096; i++) a[i] = a[i] * 0.5 + b[i] + i; keep_float = a[77]; })
    static uint32_t order[1 << 18];
    for (uint32_t i = 0; i < 1 << 18; i++)
        order[i] = (i * 40503u + 12345u) & ((1 << 18) - 1);
    FOR("memory", 100000, { uint32_t at = keep_whole & 0xffff; for (int i = 0; i < 100000; i++) at = order[at] ^ (i & 0xff); keep_whole = at; })
    static uint8_t from[MIB], to[MIB];
    FOR("copies", 16, { for (int i = 0; i < 16; i++) { from[i]++; memcpy(to, from, MIB); __asm__ volatile("" : : "r"(to), "r"(from) : "memory"); } })
    FOR("branches", 100000, { sum = 0; for (int i = 0; i < 100000; i++) { uint64_t r = next(&s); if (r & 1) sum++; else if (r & 2) sum += 3; else if (r & 4) sum ^= r; else sum--; } keep_whole = sum; })
    FOR("calls", 1000, { for (int i = 0; i < 1000; i++) syscall(SYS_getppid); })
    FOR("faults", 256, { char *m = mmap(NULL, MIB, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0); madvise(m, MIB, MADV_NOHUGEPAGE); for (int i = 0; i < 256; i++) m[i * 4096] = 1; munmap(m, MIB); })
    printf("}\n");
}

static struct sockaddr_in at(const char *ip, int port)
{
    struct sockaddr_in a = {.sin_family = AF_INET, .sin_port = htons(port)};
    inet_pton(AF_INET, ip, &a.sin_addr);
    return a;
}

static void *echo(void *ip)
{
    int s = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in a = at(ip, 9001), from;
    char b[2048];
    if (bind(s, (void *)&a, sizeof a))
        perror("bind"), exit(1);
    for (;;) {
        socklen_t l = sizeof from;
        ssize_t n = recvfrom(s, b, sizeof b, 0, (void *)&from, &l);
        if (n > 0)
            sendto(s, b, n, 0, (void *)&from, l);
    }
}

/* The first letter says which way: s, the other one sends; r, it only takes. */
static void *stream(void *p)
{
    int c = (int)(intptr_t)p;
    static char b[256 << 10];
    char way;
    if (read(c, &way, 1) == 1)
        while ((way == 's' ? read(c, b, sizeof b) : send(c, b, sizeof b, MSG_NOSIGNAL)) > 0)
            ;
    close(c);
    return NULL;
}

static void serve(const char *ip)
{
    pthread_t t;
    pthread_create(&t, NULL, echo, (void *)ip);
    int s = socket(AF_INET, SOCK_STREAM, 0), yes = 1;
    struct sockaddr_in a = at(ip, 9000);
    setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
    if (bind(s, (void *)&a, sizeof a) || listen(s, 16))
        perror("bind"), exit(1);
    for (;;) {
        int c = accept(s, NULL, NULL);
        if (c >= 0 && !pthread_create(&t, NULL, stream, (void *)(intptr_t)c))
            pthread_detach(t);
    }
}

static void ping(const char *ip, double seconds)
{
    int s = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in a = at(ip, 9001);
    struct timeval wait = {.tv_usec = 200000};
    char b[64] = {0};
    size_t n = 0;
    uint64_t lost = 0;
    float *each = malloc(KEPT * sizeof(float));
    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &wait, sizeof wait);
    if (connect(s, (void *)&a, sizeof a)) {
        printf("= error %s\n", strerror(errno));
        return;
    }
    for (double end = now() + seconds, t; (t = now()) < end && n < KEPT;) {
        if (send(s, b, sizeof b, 0) < 0 || recv(s, b, sizeof b, 0) < 0)
            lost++;
        else
            each[n++] = (now() - t) * 1e6;
    }
    close(s);
    if (!n) {
        printf("= error nobody answered\n");
    } else {
        qsort(each, n, sizeof(float), smaller);
        printf("= {\"ops\": %zu, \"us\": %.2f, \"us99\": %.2f, \"lost\": %llu}\n", n, each[n / 2], each[n * 99 / 100], (unsigned long long)lost);
    }
    free(each);
}

static void flow(const char *ip, char way, double seconds)
{
    int s = socket(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in a = at(ip, 9000);
    static char b[256 << 10];
    uint64_t total = 0;
    if (connect(s, (void *)&a, sizeof a) || write(s, &way, 1) != 1) {
        printf("= error %s\n", strerror(errno));
        return;
    }
    double began = now(), end = began + seconds;
    while (now() < end) {
        ssize_t n = way == 's' ? write(s, b, sizeof b) : read(s, b, sizeof b);
        if (n <= 0)
            break;
        total += n;
    }
    printf("= {\"bytes\": %llu, \"mb_per_s\": %.1f}\n", (unsigned long long)total, total / (now() - began) / 1e6);
    close(s);
}

static void address(const char *ip)
{
    int s = socket(AF_INET, SOCK_DGRAM, 0);
    struct ifreq r = {0};
    struct sockaddr_in a = at(ip, 0), m = at("255.255.0.0", 0);
    strcpy(r.ifr_name, "eth0");
    memcpy(&r.ifr_addr, &a, sizeof a);
    int bad = ioctl(s, SIOCSIFADDR, &r);
    memcpy(&r.ifr_netmask, &m, sizeof m);
    bad |= ioctl(s, SIOCSIFNETMASK, &r);
    r.ifr_flags = IFF_UP | IFF_RUNNING;
    bad |= ioctl(s, SIOCSIFFLAGS, &r);
    printf(bad ? "= error %s\n" : "= {}\n", strerror(errno));
    close(s);
}

static void *dirty(void *p)
{
    size_t mib = (size_t)(intptr_t)p, total = 256 * (size_t)MIB;
    char *m = mmap(NULL, total, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    uint64_t s = 88172645463325252ull;
    for (size_t i = 0; i < total; i += 8)
        *(uint64_t *)(m + i) = next(&s);
    for (size_t at = 0;; ) {
        for (size_t i = 0; i < mib * MIB / 100; i += 4096, at = (at + 4096) % total)
            m[at]++;
        usleep(10000);
    }
}

static void modules(void)
{
    struct dirent **e;
    int n = scandir("/m", &e, NULL, alphasort);
    for (int i = 0; i < n; i++) {
        char p[300];
        snprintf(p, sizeof p, "/m/%s", e[i]->d_name);
        int fd = e[i]->d_name[0] == '.' ? -1 : open(p, O_RDONLY);
        if (fd >= 0 && syscall(SYS_finit_module, fd, "", 0) && errno != EEXIST)
            printf("a module does not enter: %s: %s\n", p, strerror(errno));
        if (fd >= 0)
            close(fd);
    }
}

int main(int count, char **args)
{
    if (count == 3 && !strcmp(args[1], "serve"))
        serve(args[2]);
    if (getpid() != 1)
        return 2;
    mkdir("/dev", 0755), mkdir("/proc", 0755);
    mount("dev", "/dev", "devtmpfs", 0, "");
    mount("proc", "/proc", "proc", 0, "");
    int c = open("/dev/console", O_RDWR);
    dup2(c, 0), dup2(c, 1), dup2(c, 2);
    struct termios t;
    tcgetattr(0, &t);
    t.c_lflag &= ~(ECHO | ICANON | ISIG);
    t.c_lflag |= ICANON;
    t.c_oflag &= ~OPOST;
    tcsetattr(0, TCSANOW, &t);
    setvbuf(stdout, NULL, _IOLBF, 0);
    modules();
    printf("= {\"up\": %.3f}\n", now());
    char line[256], a[64], b[64];
    int deep;
    long n;
    double seconds;
    while (fgets(line, sizeof line, stdin)) {
        if (sscanf(line, "disk %63s %ld %63s %d %lf", a, &n, b, &deep, &seconds) == 5)
            disk(a, n, b[0] == 'w', b[1] == 'r', deep, seconds);
        else if (sscanf(line, "door %i %ld", &deep, &n) == 2)
            door(deep, n);
        else if (sscanf(line, "compute %lf", &seconds) == 1)
            compute(seconds);
        else if (sscanf(line, "address %63s", a) == 1)
            address(a);
        else if (sscanf(line, "ping %63s %lf", a, &seconds) == 2)
            ping(a, seconds);
        else if (sscanf(line, "send %63s %lf", a, &seconds) == 2)
            flow(a, 's', seconds);
        else if (sscanf(line, "take %63s %lf", a, &seconds) == 2)
            flow(a, 'r', seconds);
        else if (sscanf(line, "dirty %ld", &n) == 1) {
            pthread_t p;
            pthread_create(&p, NULL, dirty, (void *)(intptr_t)n);
            printf("= {}\n");
        } else if (!strncmp(line, "off", 3)) {
            sync();
            reboot(RB_POWER_OFF);
        } else
            printf("= error it is not understood: %s", line);
        fflush(stdout);
    }
    reboot(RB_POWER_OFF);
}
