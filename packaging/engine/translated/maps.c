// Own
// Memory with code that comes, changes and goes while other threads are in it, all the signals that there are, and what a program is again when it runs itself. It says a line for each thing, always the same ones.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define SAY(...) (printf(__VA_ARGS__), fflush(stdout))
#define PAGE 4096
#define RWX (PROT_READ | PROT_WRITE | PROT_EXEC)

#if defined(__x86_64__)
// mov eax, N; ret
static int gives(uint8_t *p, int n) { p[0] = 0xb8; memcpy(p + 1, &n, 4); p[5] = 0xc3; return 6; }
static void turns(uint8_t *p) { atomic_store((_Atomic uint16_t *)p, 0xfeeb); }
static void back(uint8_t *p) { atomic_store((_Atomic uint16_t *)p, 0xc3c3); }
#else
static int gives(uint8_t *p, int n) { uint32_t c[] = { 0x52800000 | (n & 0xffff) << 5, 0xd65f03c0 }; memcpy(p, c, 8); return 8; }
static void turns(uint8_t *p) { atomic_store((_Atomic uint32_t *)p, 0x14000000); }
static void back(uint8_t *p) { atomic_store((_Atomic uint32_t *)p, 0xd65f03c0); }
#endif
static void clean(void *p, int n) { __builtin___clear_cache((char *)p, (char *)p + n); }

static atomic_int stop;

static void *code(size_t len)
{
	void *p = mmap(0, len, RWX, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	if (p == MAP_FAILED) { SAY("no memory for code: %d\n", errno); exit(1); }
	return p;
}

static void *comes_and_goes(void *x)
{
	long bad = 0;
	for (int i = 0; i < 2000; i++) {
		uint8_t *p = code(PAGE);
		int n = (int)(long)x * 2000 + i & 0x7fff;
		clean(p, gives(p, n));
		bad += ((int (*)(void))p)() != n;
		munmap(p, PAGE);
	}
	return (void *)bad;
}

static void *nothing(void *x) { return x; }

static void *threads(void *x)
{
	for (int i = 0; i < 200; i++) {
		pthread_t t;
		if (pthread_create(&t, 0, nothing, x)) return (void *)1;
		pthread_join(t, 0);
	}
	return 0;
}

static void *without_end(void *x)
{
	long n = 0, bad = 0;
	for (; !stop; n++) {
		uint8_t *p = code(PAGE);
		clean(p, gives(p, n & 0x7fff));
		bad += ((int (*)(void))p)() != (n & 0x7fff);
		munmap(p, PAGE);
	}
	return (void *)bad;
}

static void *goes_round(void *p) { ((void (*)(void))p)(); return 0; }

static uint8_t *shared;
static void *calls(void *x)
{
	long bad = 0;
	while (!stop) {
		int n = ((int (*)(void))shared)();
		bad += n < 1 || n > 2;
	}
	return (void *)bad;
}

/* Pages whose permissions change all the time, but for what each one is sure to have by its number: with the bit 7 it can be read, with the 8 read and written, with the 9 executed. */
#define MANY 1024
static uint8_t *many;
static long executes(uint32_t k) { k = k % MANY | 512; return ((int (*)(void))(many + k * PAGE))() != (int)k; }
static long writes(uint32_t k)
{
	uint8_t *p = many + (k % MANY | 256) * PAGE;
	*(volatile uint32_t *)p = *(volatile uint32_t *)p;
	return syscall(SYS_clock_gettime, CLOCK_REALTIME, p + PAGE - 16) != 0;
}
static int nowhere;
static long reads(uint32_t k) { uint8_t *p = many + (k % MANY | 128) * PAGE; return (((volatile uint8_t *)p)[0] | p[3]) == 0 || write(nowhere, p, 1) != 1; }
static long changes(uint32_t k)
{
	static __thread uint32_t s = 5;
	uint32_t a = (s = s * 1664525 + 1013904223) >> 9 & 1023, b = (s = s * 1664525 + 1013904223) >> 9 & 1023, sure = 0;
	if (a > b) { k = a; a = b; b = k; }
	for (k = a >> 7; k <= b >> 7; k++) sure |= (k & 1 ? PROT_READ : 0) | (k & 2 ? PROT_READ | PROT_WRITE : 0) | (k & 4 ? PROT_EXEC : 0);
	return mprotect(many + a * PAGE, (b - a + 1) * PAGE, sure | (s >> 22 & 7)) != 0;
}
static void *does(void *what)
{
	long bad = 0;
	for (int i = 0; what == changes ? i < 10000 : !stop; i++) bad += ((long (*)(uint32_t))what)(i);
	return (void *)bad;
}
static long permissions(void)
{
	static long (*const what[5])(uint32_t) = { executes, writes, reads, changes, changes };
	pthread_t t[5];
	void *r;
	long bad = 0;
	many = code(MANY * PAGE);
	nowhere = open("/dev/null", O_WRONLY);
	for (int k = 0; k < MANY; k++) gives(many + k * PAGE, k);
	clean(many, MANY * PAGE);
	stop = 0;
	for (int i = 0; i < 5; i++) pthread_create(&t[i], 0, does, what[i]);
	for (int i = 4; i >= 0; i--) { if (i == 2) stop = 1; pthread_join(t[i], &r); bad += (long)r; }
	stop = 0;
	close(nowhere);
	munmap(many, MANY * PAGE);
	return bad;
}

static volatile sig_atomic_t seen, times;
static void sees(int n) { seen = n; times++; }
static void *address;
static void where(int n, siginfo_t *i, void *u) { address = i->si_addr; seen = i->si_code; _exit(40 + n); }

static int child_with(int n, int how)
{
	int s;
	pid_t c = fork();
	if (!c) { signal(n, how ? SIG_IGN : SIG_DFL); raise(n); _exit(3); }
	waitpid(c, &s, 0);
	return s;
}

static void maps(void)
{
	char *p = mmap(0, 8 * PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0), *q;
	munmap(p + 2 * PAGE, PAGE);
	munmap(p + 5 * PAGE, PAGE);
	q = mmap(p + 2 * PAGE, PAGE, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	SAY("a hole that is asked for: %d\n", q == p + 2 * PAGE);
	q = mmap(p + 5 * PAGE, 3 * PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
	SAY("over what there is: %d\n", q == p + 5 * PAGE);
	q = mmap(p, PAGE, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	SAY("where there is something: %d\n", q != MAP_FAILED && q != p);
	q = mmap(p, PAGE, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE, -1, 0);
	SAY("without replacing: %d %d\n", q == MAP_FAILED, errno);
	q = mmap(p + 1, PAGE, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
	SAY("not of a page: %d %d\n", q == MAP_FAILED, errno);
	q = mmap(p + 1, PAGE, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	SAY("near something: %d\n", q != MAP_FAILED && !((uintptr_t)q & 4095));
	for (int i = 0; i < 8; i++) munmap(p + i * PAGE, PAGE);
	// Low, high, and very large.
	static const uintptr_t at[] = { 0x10000000, 0x7ff000000, 0x100000000000, 0x7f0000000000 };
	for (int i = 0; i < 4; i++) {
		q = mmap((void *)at[i], 3 * PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE, -1, 0);
		if (q != MAP_FAILED) { q[2 * PAGE] = 1; munmap(q, 3 * PAGE); }
		SAY("at %lx: %d\n", (long)at[i], q == (char *)at[i]);
	}
	q = mmap(0, 1ul << 40, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
	SAY("a very large one: %d %d\n", q != MAP_FAILED, q == MAP_FAILED || !munmap(q, 1ul << 40));
	for (int i = 0; i < 300; i++) {
		size_t len = (i % 17 + 1) * PAGE;
		q = mmap(0, len, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
		if (q == MAP_FAILED || q[len - 1]) { SAY("the %d is not good\n", i); break; }
		memset(q, 1, len);
		if (i % 3) munmap(q, len);
	}
	// A file, and what is after its end.
	char name[] = "/tmp/oxhive-maps-XXXXXX";
	int f = mkstemp(name);
	unlink(name);
	for (int i = 0; i < 3 * PAGE / 4; i++) if (write(f, &i, 4) != 4) exit(1);
	if (ftruncate(f, 3 * PAGE - 512)) exit(1);
	int *w = mmap(0, 3 * PAGE, PROT_READ, MAP_PRIVATE, f, 0);
	SAY("a file: %d %d %d\n", w[5], w[PAGE], w[3 * PAGE / 4 - 1]);
	w = mmap(0, PAGE, PROT_READ | PROT_WRITE, MAP_SHARED, f, 2 * PAGE);
	SAY("in the middle: %d\n", w[1]);
	w[1] = 77;
	w = mmap(0, 2 * PAGE, PROT_READ, MAP_PRIVATE, f, PAGE);
	SAY("shared: %d\n", w[PAGE / 4 + 1]);
	w = mmap(0, PAGE, PROT_READ, MAP_PRIVATE, f, 512);
	SAY("a place that is not of a page: %d %d\n", w == MAP_FAILED, errno);
	w = mmap(0, 0, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	SAY("no size: %d %d\n", w == MAP_FAILED, errno);
	w = mmap(0, PAGE, PROT_READ, MAP_PRIVATE, 999, 0);
	SAY("no file: %d %d\n", w == MAP_FAILED, errno);
	int r = munmap((void *)0x12345, PAGE);
	SAY("to take away what is not of a page: %d %d\n", r, errno);
	r = mprotect((void *)0x20000000, PAGE, PROT_READ);
	SAY("to change nothing: %d %d\n", r, errno);
}

int main(int count, char **args)
{
	pthread_t t[4];
	void *r;
	long bad = 0;
	if (count > 1) {
		SAY("again with %s and %s\n", args[1], getenv("OXHIVE_TEST"));
		return 9;
	}
	maps();
	for (long i = 0; i < 4; i++) pthread_create(&t[i], 0, comes_and_goes, (void *)i);
	for (int i = 0; i < 4; i++) { pthread_join(t[i], &r); bad += (long)r; }
	SAY("code that comes and goes: %ld bad\n", bad);
	for (long i = 0; i < 4; i++) pthread_create(&t[i], 0, i & 1 ? threads : comes_and_goes, 0);
	for (int i = 0; i < 4; i++) { pthread_join(t[i], &r); bad += (long)r; }
	SAY("with threads that come and go: %ld bad\n", bad);
	pthread_create(&t[0], 0, without_end, 0);
	struct timespec from, to;
	clock_gettime(CLOCK_MONOTONIC, &from);
	for (int i = 0; i < 5; i++) bad += (long)threads(0);
	clock_gettime(CLOCK_MONOTONIC, &to);
	stop = 1;
	pthread_join(t[0], &r);
	stop = 0;
	SAY("a thousand threads: %ld bad\n", bad + (long)r);
	fprintf(stderr, "a thousand threads: %ld ms\n", (to.tv_sec - from.tv_sec) * 1000 + (to.tv_nsec - from.tv_nsec) / 1000000);
	clock_gettime(CLOCK_MONOTONIC, &from);
	for (int i = 0; i < 10; i++) bad += permissions();
	clock_gettime(CLOCK_MONOTONIC, &to);
	SAY("permissions that change: %ld bad\n", bad);
	fprintf(stderr, "permissions that change: %ld ms\n", (to.tv_sec - from.tv_sec) * 1000 + (to.tv_nsec - from.tv_nsec) / 1000000);
	uint8_t *p = code(PAGE);
	for (int i = 0; i < 50; i++) {
		turns(p); clean(p, 4);
		for (int k = 0; k < 3; k++) pthread_create(&t[k], 0, goes_round, p);
		usleep(1000);
		back(p); clean(p, 4);
		for (int k = 0; k < 3; k++) pthread_join(t[k], 0);
	}
	SAY("a loop that another one breaks\n");
	// A function that is written while others call it.
	shared = p;
	gives(p, 1); clean(p, 8);
	for (int k = 0; k < 3; k++) pthread_create(&t[k], 0, calls, 0);
	for (int i = 0; i < 3000; i++) clean(p, gives(p, 1 + (i & 1)));
	stop = 1;
	for (int k = 0; k < 3; k++) { pthread_join(t[k], &r); bad += (long)r; }
	SAY("a function that is changed: %ld bad\n", bad);
	struct sigaction a = { .sa_handler = sees }, was;
	for (int n = SIGRTMIN; n <= SIGRTMAX; n++) {
		sigaction(n, &a, &was);
		raise(n);
		int s = child_with(n, 0), i = child_with(n, 1);
		if (seen != n || times != 1 || !WIFSIGNALED(s) || WTERMSIG(s) != n || i != 3 << 8)
			SAY("the signal %d: seen %d, %d times, a child with %x and %x\n", n, seen, times, s, i);
		times = 0;
	}
	SAY("signals from %d to %d\n", SIGRTMIN, SIGRTMAX);
	sigset_t set;
	sigemptyset(&set); sigaddset(&set, SIGRTMAX);
	sigprocmask(SIG_BLOCK, &set, 0);
	for (int i = 0; i < 5; i++) kill(getpid(), SIGRTMAX);
	sigprocmask(SIG_UNBLOCK, &set, 0);
	SAY("all of them are kept: %d\n", times);
	setenv("OXHIVE_TEST", "this", 1);
	int s;
	if (!fork()) { execl("/proc/self/exe", args[0], "word", (char *)0); _exit(1); }
	wait(&s);
	SAY("it ended with %d\n", WEXITSTATUS(s));
#if defined(__x86_64__) && !defined(SAME)
	long secs = ((long (*)(long *))0xffffffffff600400)(0);
	SAY("old calls: %d\n", labs(secs - time(0)) < 3);
	struct sigaction w = { .sa_sigaction = where, .sa_flags = SA_SIGINFO };
	for (int i = 0; i < 2; i++) {
		if (!fork()) {
			sigaction(SIGSEGV, &w, 0);
			((long (*)(long *))(i ? 0xffffffffff600123 : 0xffffffffff600400))((long *)8);
			_exit(1);
		}
		wait(&s);
		SAY("one that is not good: %d\n", WEXITSTATUS(s));
	}
#define SEGMENT(n, name) { long v = -1, l = -1, k = -1; uint8_t z, y, x; __asm__("mov %%" name ", %0; lar %w0, %1; setz %3; lsl %w0, %2; setz %4; verw %w0; setz %5" : "+r"(v), "+r"(l), "+r"(k), "=r"(z), "=r"(y), "=r"(x) :: "cc"); SAY("%s: %lx %lx %lx %d%d%d\n", name, v & 0xffff, l, k, z, y, x); }
	SEGMENT(0, "cs") SEGMENT(1, "ss") SEGMENT(2, "ds") SEGMENT(3, "es")
	long v = 0x2b, u;
	__asm__("mov %w1, %%es; mov %%es, %0; push %1; pop %%gs; mov %%gs, %1" : "=r"(u), "+r"(v));
	SAY("put: %lx %lx\n", u & 0xffff, v & 0xffff);
	static const uint8_t list[256] = { [7] = 99 };
	int c = 0x1207;
	__asm__("xlat" : "+a"(c) : "b"(list));
	SAY("xlat: %x\n", c);
	__asm__ volatile("mov %%rsp, %0; mov %%ss, %1; push %1; push %0; pushf; mov %%cs, %1; push %1; lea 1f(%%rip), %1; push %1; iretq; 1:" : "=&r"(u), "=&r"(v) :: "memory", "cc");
	SAY("iret\n");
#endif
	return 0;
}
