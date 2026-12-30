/* Makes the two threads of a QEMU meet while it takes its first control connection: the main one
 * stops between watching the connection and noting that it does, and the one of the control does
 * not begin until then. It changes nothing of what they do, only when. In /etc/ld.so.preload it does
 * nothing to other programs. For two-readers.py, or for the tests of Oxhive:
 *     gcc -shared -fPIC -O1 -Wall -o two-readers.so two-readers.c */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <poll.h>
#include <stddef.h>
#include <string.h>
#include <sys/epoll.h>
#include <time.h>
#include <unistd.h>

typedef struct _GSource GSource;
typedef struct _GMainContext GMainContext;
static volatile int here;

static void rest(int ms) {
    struct timespec t = { ms / 1000, ms % 1000 * 1000000L };
    nanosleep(&t, 0);
}

/* The rest of the threads of QEMU do not wait for files. */
static void meet(void) {
    if (gettid() != getpid() && !strncmp(program_invocation_short_name, "qemu-system", 11))
        for (int i = 0; i < 300 && !here; i++) rest(10);
}

unsigned g_source_attach(GSource *s, GMainContext *c) {
    static unsigned (*real)(GSource *, GMainContext *);
    static const char *(*name)(GSource *);
    if (!real) {
        real = dlsym(RTLD_NEXT, "g_source_attach");
        name = dlsym(RTLD_NEXT, "g_source_get_name");
    }
    const char *n = name(s);
    int first = !strncmp(program_invocation_short_name, "qemu-system", 11) && gettid() == getpid() && !here && n && !strncmp(n, "chardev-iowatch", 15);
    unsigned r = real(s, c);
    if (first) {
        here = 1;
        rest(300);
    }
    return r;
}

int ppoll(struct pollfd *f, nfds_t n, const struct timespec *t, const sigset_t *m) {
    static int (*real)(struct pollfd *, nfds_t, const struct timespec *, const sigset_t *);
    if (!real) real = dlsym(RTLD_NEXT, "ppoll");
    int r = real(f, n, t, m);
    if (r > 0) meet();
    return r;
}

int epoll_wait(int e, struct epoll_event *v, int n, int t) {
    static int (*real)(int, struct epoll_event *, int, int);
    if (!real) real = dlsym(RTLD_NEXT, "epoll_wait");
    int r = real(e, v, n, t);
    if (r > 0) meet();
    return r;
}
