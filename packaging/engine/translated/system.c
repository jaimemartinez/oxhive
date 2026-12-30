// Own
// What a program asks of the kernel: threads, signals, memory that changes what it is, code that is written while it runs, children. It says a line for each thing, always the same ones.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <setjmp.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/ipc.h>
#include <sys/mman.h>
#include <sys/select.h>
#include <sys/shm.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <time.h>
#include <ucontext.h>
#include <unistd.h>

#define SAY(...) (printf(__VA_ARGS__), fflush(stdout))

static atomic_long together;
static long guarded;
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t turn = PTHREAD_COND_INITIALIZER;
static int whose;
static _Thread_local long own;

static void *adds(void *a)
{
	for (long i = 0; i < 100000; i++) {
		atomic_fetch_add(&together, 1);
		pthread_mutex_lock(&lock); guarded++; pthread_mutex_unlock(&lock);
		own += (long)a;
	}
	return (void *)own;
}
static void *turns(void *a)
{
	for (int i = 0; i < 200; i++) {
		pthread_mutex_lock(&lock);
		while (whose != (int)(long)a) pthread_cond_wait(&turn, &lock);
		whose ^= 1; pthread_cond_broadcast(&turn);
		pthread_mutex_unlock(&lock);
	}
	return 0;
}
static void *nothing(void *a) { return a; }
static void threads(void)
{
	pthread_t t[8]; long sum = 0; void *r;
	for (long i = 0; i < 8; i++) pthread_create(&t[i], 0, adds, (void *)i);
	for (int i = 0; i < 8; i++) { pthread_join(t[i], &r); sum += (long)r; }
	SAY("threads %ld %ld %ld\n", (long)together, guarded, sum);
	for (long i = 0; i < 2; i++) pthread_create(&t[i], 0, turns, (void *)i);
	for (int i = 0; i < 2; i++) pthread_join(t[i], 0);
	int n = 0;
	for (int i = 0; i < 500; i++) { pthread_create(&t[0], 0, nothing, &n); pthread_join(t[0], &r); n += r == &n; }
	SAY("turns %d, one after another %d\n", whose, n);
}

/* One writes two things in order, another looks at them in the other order. */
static atomic_int first, second, bad, stop;
static void *looks(void *a) { while (!stop) { int s = atomic_load_explicit(&second, memory_order_acquire), f = atomic_load_explicit(&first, memory_order_relaxed); if (f < s) bad++; } return a; }
static void order(void)
{
	pthread_t t; pthread_create(&t, 0, looks, 0);
	for (int i = 1; i < 300000; i++) { atomic_store_explicit(&first, i, memory_order_relaxed); atomic_store_explicit(&second, i, memory_order_release); }
	stop = 1; pthread_join(t, 0); SAY("order %d\n", bad);
}

static volatile sig_atomic_t seen, code; static void *volatile where; static sigjmp_buf back; static volatile long depth;
static void jumps(int n, siginfo_t *i, void *c) { (void)c; seen = n; code = i->si_code; where = i->si_addr; siglongjmp(back, 1); }
static void counts(int n) { seen += n; }
static void nests(int n) { (void)n; if (++depth < 5) raise(SIGUSR2); }
static void on_other(int n) { char c; seen = n; where = &c; }
static void hook(int n, void (*f)(int, siginfo_t *, void *), void (*g)(int), int flags) { struct sigaction a = {.sa_flags = flags | (f ? SA_SIGINFO : 0)}; if (f) a.sa_sigaction = f; else a.sa_handler = g; sigaction(n, &a, 0); }

static long page;
static void faults(void)
{
	char *p = mmap(0, 3 * page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
	hook(SIGSEGV, jumps, 0, 0); hook(SIGBUS, jumps, 0, 0); hook(SIGILL, jumps, 0, 0); hook(SIGFPE, jumps, 0, 0); hook(SIGTRAP, jumps, 0, 0);
	munmap(p + page, page); mprotect(p + 2 * page, page, PROT_READ);
	volatile long keep = 5;
	if (!sigsetjmp(back, 1)) { keep = 6; p[page + 3] = 1; }
	SAY("nothing there %d %d %ld %ld\n", seen, code, (long)((char *)where - p - page), keep);
	if (!sigsetjmp(back, 1)) p[2 * page + 9] = 1;
	SAY("not to be written %d %d %ld\n", seen, code, (long)((char *)where - p - 2 * page));
	if (!sigsetjmp(back, 1)) ((void (*)(void))(p + 64))();
	SAY("not to be run %d %d %ld\n", seen, code, (long)((char *)where - p));
	char name[] = "/tmp/shortXXXXXX"; int fd = mkstemp(name); unlink(name); if (write(fd, "abc", 3) != 3) return;
	char *q = mmap(0, 2 * page, PROT_READ, MAP_SHARED, fd, 0);
	if (!sigsetjmp(back, 1)) { seen = q[0]; SAY("a file %d\n", seen); seen = q[page]; }
	SAY("beyond its end %d %d %ld\n", seen, code, (long)((char *)where - q));
	if (!sigsetjmp(back, 1)) __builtin_trap();
	SAY("not an instruction %d\n", seen);
	errno = 0; void *volatile no = (void *)16; long r = write(1, no, 4); SAY("a wrong address for the kernel %ld %d\n", r, errno == EFAULT);
}

static void rings(int n, siginfo_t *i, void *c)
{
	(void)n; (void)i; ucontext_t *u = c; seen = 1;
#ifdef __x86_64__
	u->uc_mcontext.gregs[REG_RAX] = 77; u->uc_mcontext.gregs[REG_RIP] += 2;
#else
	u->uc_mcontext.regs[0] = 77; u->uc_mcontext.pc += 4;
#endif
}
/* One like it does not come over the one that is being served, though thousands are sent; and of those that are queued none is lost, nor changes its place. */
static pthread_t served; static volatile int in_it, over, sent_all; static volatile long came_, last_, moved;
static void alone_(int n, siginfo_t *i, void *c)
{
	(void)c; if (in_it) over++;
	in_it = 1; if (n == SIGRTMIN) { if (i->si_value.sival_int != last_ + 1) moved++; last_ = i->si_value.sival_int; came_++; }
	for (volatile int k = 0; k < 300; k++) ; in_it = 0;
}
static void *sends(void *x)
{
	for (int i = 0; i < 30000; i++) pthread_kill(served, SIGUSR1);
	for (int i = 1; i <= 3000; i++) while (pthread_sigqueue(served, SIGRTMIN, (union sigval){.sival_int = i})) usleep(50);
	sent_all = 1; return x;
}
static void one_at_a_time(void)
{
	pthread_t t; volatile double d = 1; served = pthread_self(); hook(SIGUSR1, alone_, 0, SA_RESTART); hook(SIGRTMIN, alone_, 0, SA_RESTART);
	/* Neither of the two comes over the other. */
	struct sigaction a; for (int i = 0; i < 2; i++) { int n = i ? SIGRTMIN : SIGUSR1; sigaction(n, 0, &a); sigaddset(&a.sa_mask, SIGUSR1); sigaddset(&a.sa_mask, SIGRTMIN); sigaction(n, &a, 0); }
	pthread_create(&t, 0, sends, 0); for (long k = 0; !sent_all || (came_ < 3000 && k < 2000000000); k++) d = d * 1.0000001 + 0.25;
	pthread_join(t, 0); SAY("one at a time %d, queued %ld, moved %ld\n", over, came_, moved);
}
static void signals(void)
{
	hook(SIGUSR1, 0, counts, SA_RESTART); seen = 0; raise(SIGUSR1); raise(SIGUSR1); SAY("signals %d\n", seen);
	sigset_t s, o; sigemptyset(&s); sigaddset(&s, SIGUSR1); sigprocmask(SIG_BLOCK, &s, &o);
	seen = 0; raise(SIGUSR1); raise(SIGUSR1); int before = seen; sigset_t w; sigpending(&w); sigprocmask(SIG_SETMASK, &o, 0);
	SAY("kept %d %d %d\n", before, sigismember(&w, SIGUSR1), seen);
	hook(SIGUSR2, 0, nests, SA_NODEFER); raise(SIGUSR2); SAY("one in another %ld\n", depth);
	stack_t t = {.ss_sp = malloc(1 << 16), .ss_size = 1 << 16}; sigaltstack(&t, 0); hook(SIGUSR2, 0, on_other, SA_ONSTACK); raise(SIGUSR2);
	SAY("in another stack %d\n", (char *)where > (char *)t.ss_sp && (char *)where < (char *)t.ss_sp + t.ss_size);
	hook(SIGILL, rings, 0, 0); long r = 0;
#ifdef __x86_64__
	asm volatile("mov $1, %%rax; ud2; mov %%rax, %0" : "=r"(r) :: "rax");
#else
	asm volatile("mov x0, #1; .word 0; mov %0, x0" : "=r"(r) :: "x0");
#endif
	SAY("changed by its function %ld\n", r);
	/* Many while it works: nothing may change under it. */
	hook(SIGALRM, 0, counts, SA_RESTART); seen = 0;
	struct itimerval i = {{0, 500}, {0, 500}}, z = {{0, 0}, {0, 0}}; setitimer(ITIMER_REAL, &i, 0);
	uint64_t h = 1; double d = 1; for (long k = 0; k < 30000000; k++) { h = h * 6364136223846793005ull + (k & h >> 60 ? 3 : 1); if (!(k & 15)) d = d * 1.0000001 + 0.25; }
	setitimer(ITIMER_REAL, &z, 0); SAY("while it works %lx %.10g %d\n", (unsigned long)h, d, seen > 100);
	/* A wait that is cut, and one that is made again. */
	hook(SIGALRM, 0, counts, 0); i.it_interval.tv_usec = 0; i.it_value.tv_usec = 20000; int p[2]; char c; if (pipe(p)) return;
	setitimer(ITIMER_REAL, &i, 0); errno = 0; r = read(p[0], &c, 1); SAY("cut %ld %d\n", r, errno == EINTR);
	struct timeval tv = {5, 0}; fd_set f; FD_ZERO(&f); FD_SET(p[0], &f); setitimer(ITIMER_REAL, &i, 0); r = select(p[0] + 1, &f, 0, 0, &tv); SAY("cut %ld %d\n", r, errno == EINTR);
	hook(SIGALRM, 0, counts, SA_RESTART); setitimer(ITIMER_REAL, &i, 0);
	if (!fork()) { usleep(60000); r = write(p[1], "k", 1); _exit(0); }
	r = read(p[0], &c, 1); wait(0); SAY("made again %ld %c\n", r, c);
	sigemptyset(&s); sigaddset(&s, SIGUSR1); sigprocmask(SIG_BLOCK, &s, &o); raise(SIGUSR1); seen = 0; sigsuspend(&o); SAY("waited for %d\n", seen); sigprocmask(SIG_SETMASK, &o, 0);
}

static void children(void)
{
	int s; pid_t c = fork(); if (!c) _exit(33); waitpid(c, &s, 0); SAY("child %d %d\n", WIFEXITED(s), WEXITSTATUS(s));
	c = fork(); if (!c) { signal(SIGTERM, SIG_DFL); raise(SIGTERM); _exit(1); } waitpid(c, &s, 0); SAY("ended by %d\n", WTERMSIG(s));
	c = fork(); if (!c) { int n = 0; pthread_t t; for (int i = 0; i < 20; i++) { pthread_create(&t, 0, nothing, &n); pthread_join(t, 0); n++; } _exit(n); } waitpid(c, &s, 0); SAY("child with threads %d\n", WEXITSTATUS(s));
	FILE *f = popen("echo said", "r"); char b[64] = ""; if (f) { if (!fgets(b, 64, f)) b[0] = 0; pclose(f); } SAY("another program %s", b);
}

typedef int (*made)(int);
static void write_code(void *p, int n)
{
#ifdef __x86_64__
	unsigned char c[] = {0x8d, 0x87, n, 0, 0, 0, 0xc3}; memcpy(p, c, sizeof c);
#else
	uint32_t c[] = {0x11000000 | n << 10, 0xd65f03c0}; memcpy(p, c, sizeof c); __builtin___clear_cache((char *)p, (char *)p + 8);
#endif
}
static void code_that_changes(void)
{
	char *p = mmap(0, 2 * page, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0); long sum = 0;
	for (int i = 0; i < 2000; i++) { write_code(p + (i % 7) * 16, i % 100); sum += ((made)(p + (i % 7) * 16))(i); }
	SAY("code that changes %ld\n", sum);
	mprotect(p, page, PROT_READ | PROT_WRITE); write_code(p, 9); mprotect(p, page, PROT_READ | PROT_EXEC); SAY("with permissions %d\n", ((made)p)(1));
	int fd = memfd_create("c", 0); if (ftruncate(fd, page)) return;
	char *w = mmap(0, page, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0); write_code(w, 21); char *q = mmap(p, page, PROT_READ | PROT_EXEC, MAP_SHARED | MAP_FIXED, fd, 0);
	SAY("in its place %d %d\n", q == p, ((made)q)(1));
	int s[2]; if (pipe(s)) return; char b[16]; write_code(b, 50); p = mmap(0, page, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0); write_code(p, 1); int one = ((made)p)(1);
	if (write(s[1], b, 16) != 16 || read(s[0], p, 16) != 16) return;
	__builtin___clear_cache(p, p + 16); SAY("written by the kernel %d %d\n", one, ((made)p)(1));
}

/* A signal may come while something is read to be translated: thousands of functions that are run once, with a clock that rings all the time. */
static volatile int rung;
static void rung_(int n) { (void)n; rung = 1; }
static void new_code_and_signals(void)
{
	long done = 0; signal(SIGALRM, rung_); struct itimerval t = {{0, 60}, {0, 60}}, no = {{0, 0}, {0, 0}}; setitimer(ITIMER_REAL, &t, 0);
	for (int i = 0; i < 60; i++) {
		char *p = mmap(0, page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0); if (p == MAP_FAILED) break;
#ifdef __x86_64__
		int each = 4; for (int k = 0; k < page; k++) p[k] = (char)0xc3;
#else
		int each = 4; for (int k = 0; k < page / 4; k++) ((uint32_t *)p)[k] = 0xd65f03c0;
#endif
		__builtin___clear_cache(p, p + page); mprotect(p, page, PROT_READ | PROT_EXEC);
		for (int k = 0; k < page; k += each, done++) ((void (*)(void))(p + k))();
		munmap(p, page);
	}
	setitimer(ITIMER_REAL, &no, 0); signal(SIGALRM, SIG_DFL); SAY("new code and signals %ld %d\n", done, rung);
}

/* Code whose data are in its own page: each write is where something was translated from, and that is itself. */
static void code_beside_its_data(void)
{
	char *p = mmap(0, page, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0); if (p == MAP_FAILED) return;
#ifdef __x86_64__
	/* mov ecx, 64; again: inc dword [p + 64]; dec ecx; jnz again; mov eax, [p + 64]; ret */
	unsigned char c[] = {0xb9, 64, 0, 0, 0, 0xff, 5, 53, 0, 0, 0, 0xff, 0xc9, 0x75, 0xf6, 0x8b, 5, 43, 0, 0, 0, 0xc3};
#else
	/* adr x1, p + 64; mov w2, 64; again: ldr w0, [x1]; add w0, w0, 1; str w0, [x1]; subs w2, w2, 1; b.ne again; ret */
	uint32_t c[] = {0x10000201, 0x52800802, 0xb9400020, 0x11000400, 0xb9000020, 0x71000442, 0x54ffff81, 0xd65f03c0};
#endif
	memcpy(p, c, sizeof c); __builtin___clear_cache(p, p + sizeof c); int n = 0;
	for (int i = 0; i < 5; i++) n = ((int (*)(void))p)();
	SAY("code beside its data %d\n", n);
#ifdef __x86_64__
	/* mov dword [the number of the next one], edi; mov eax, 0; ret */
	unsigned char d[] = {0x89, 0x3d, 1, 0, 0, 0, 0xb8, 0, 0, 0, 0, 0xc3}; memcpy(p + 128, d, sizeof d); long sum = 0;
	for (int i = 0; i < 40; i++) sum = sum * 3 + ((made)(p + 128))(i);
	SAY("the next instruction %ld\n", sum);
#endif
	munmap(p, page);
}

static void memory(void)
{
	char *p = mmap(0, 4 * page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0); p[0] = 1; p[4 * page - 1] = 2;
	char *q = mremap(p, 4 * page, 64 * page, MREMAP_MAYMOVE); SAY("larger %d %d %d\n", q[0], q[4 * page - 1], q[60 * page]);
	madvise(q, page, MADV_DONTNEED); SAY("emptied %d\n", q[0]);
	SAY("a hole %d\n", mprotect(q + 63 * page, page, PROT_NONE) == 0 && munmap(q + 62 * page, page) == 0 && mprotect(q + 61 * page, 3 * page, PROT_READ) == -1 && errno == ENOMEM);
	char *b = sbrk(0); sbrk(1 << 20); b[0] = 3; b[(1 << 20) - 1] = 4; sbrk(-(1 << 20)); SAY("break %d\n", sbrk(0) == b);
	int id = shmget(IPC_PRIVATE, page, IPC_CREAT | 0600); char *s = shmat(id, 0, 0); if (s != (char *)-1) { s[0] = 7; if (!fork()) { s[1] = s[0] + 1; _exit(0); } wait(0); SAY("shared %d\n", s[1]); shmdt(s); } shmctl(id, IPC_RMID, 0);
	FILE *f = fopen("/proc/self/maps", "r"); char l[600]; int stack = 0, exec = 0; while (f && fgets(l, 600, f)) { stack += !!strstr(l, "[stack]"); exec += !!strstr(l, "r-xp"); } SAY("maps %d %d\n", stack, exec > 0);
	ssize_t n = readlink("/proc/self/exe", l, 599); l[n > 0 ? n : 0] = 0; char *base = strrchr(l, '/'); SAY("itself %s\n", base ? base : "?");
}

static void files(void)
{
	char name[] = "/tmp/systemXXXXXX"; int fd = mkstemp(name); struct stat a, b; if (write(fd, "0123456789", 10) != 10) return; fstat(fd, &a); stat(name, &b);
	SAY("file %ld %o %d %d\n", (long)a.st_size, a.st_mode & 07777, a.st_ino == b.st_ino, a.st_nlink == 1); unlink(name);
	int e = epoll_create1(0), p[2]; if (pipe2(p, O_NONBLOCK)) return;
	struct epoll_event v[2] = {{.events = EPOLLIN, .data.u64 = 0x1122334455667788}}; epoll_ctl(e, EPOLL_CTL_ADD, p[0], v); if (write(p[1], "x", 1) != 1) return; int r = epoll_wait(e, v, 2, 100);
	SAY("events %d %x %lx %d\n", r, v[0].events, (unsigned long)v[0].data.u64, (fcntl(p[0], F_GETFL) & O_NONBLOCK) != 0);
	r = open("/tmp", O_RDONLY | O_DIRECTORY); int t = open("/proc/self/exe", O_RDONLY | O_DIRECTORY); SAY("flags %d %d\n", r >= 0, t == -1 && errno == ENOTDIR);
	struct timespec x, y; clock_gettime(CLOCK_MONOTONIC, &x); usleep(2000); clock_gettime(CLOCK_MONOTONIC, &y); SAY("clock %d\n", (y.tv_sec - x.tv_sec) * 1000000000L + y.tv_nsec - x.tv_nsec > 1900000);
	struct utsname u; uname(&u); SAY("machine %s\n", u.machine);
}

int main(void)
{
	page = sysconf(_SC_PAGESIZE);
	threads(); order(); faults(); signals(); one_at_a_time(); children(); code_that_changes(); new_code_and_signals(); code_beside_its_data(); memory(); files();
	return 0;
}
