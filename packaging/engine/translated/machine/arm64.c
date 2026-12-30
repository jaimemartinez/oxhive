// Own
/* Asks a processor of ARM64, without any system, for what a kernel counts on. It runs in `examples/bare.rs` and in the board `virt` of the original, that has to say the same: one line for each thing that is wrong, and "all good" or how many. */
typedef unsigned long u64;
typedef unsigned int u32;
#define SERIAL ((volatile u32 *)0x09000000)
#define rd(r) ({ u64 v_; asm volatile("mrs %0, " #r : "=r"(v_)); v_; })
#define wr(r, v) asm volatile("msr " #r ", %x0" :: "rZ"((u64)(v)))
#define isb() asm volatile("isb")
#define dsb() asm volatile("dsb ish")
#define N 4
/* The controller of interrupts of the board, version 2; the virtual timer is its 27. */
#define GIC ((volatile u32 *)0x08000000)
#define GIC_CPU ((volatile u32 *)0x08010000)
#define TIMER 27
static void interrupts(void) { GIC[0] = 1; GIC[0x100 / 4] = 1 << TIMER; GIC_CPU[1] = 0xff; GIC_CPU[0] = 1; }
asm(".arch_extension fp");

asm(".section .first,\"ax\"\n"
    ".globl _start\n"
    "_start: adrp x1, stacks\n add x1, x1, :lo12:stacks\n add sp, x1, #0x4000\n b first\n"
    ".globl second\n"
    "second: adrp x1, stacks\n add x1, x1, :lo12:stacks\n add x2, x0, #1\n lsl x2, x2, #14\n add sp, x1, x2\n b other\n"
    ".text\n.balign 2048\n.globl vectors\nvectors:\n"
    ".macro v n\n.balign 128\n sub sp, sp, #288\n stp x0, x1, [sp]\n stp x2, x3, [sp, #16]\n mov x1, #\\n\n b all\n.endm\n"
    "v 0\nv 1\nv 2\nv 3\nv 4\nv 5\nv 6\nv 7\nv 8\nv 9\nv 10\nv 11\nv 12\nv 13\nv 14\nv 15\n"
    "all: stp x4, x5, [sp, #32]\n stp x6, x7, [sp, #48]\n stp x8, x9, [sp, #64]\n stp x10, x11, [sp, #80]\n stp x12, x13, [sp, #96]\n stp x14, x15, [sp, #112]\n"
    " stp x16, x17, [sp, #128]\n stp x18, x19, [sp, #144]\n stp x20, x21, [sp, #160]\n stp x22, x23, [sp, #176]\n stp x24, x25, [sp, #192]\n stp x26, x27, [sp, #208]\n"
    " stp x28, x29, [sp, #224]\n mrs x2, elr_el1\n mrs x3, spsr_el1\n stp x30, x2, [sp, #240]\n str x3, [sp, #256]\n mov x0, sp\n bl exception\n"
    " ldp x30, x2, [sp, #240]\n ldr x3, [sp, #256]\n msr elr_el1, x2\n msr spsr_el1, x3\n"
    " ldp x4, x5, [sp, #32]\n ldp x6, x7, [sp, #48]\n ldp x8, x9, [sp, #64]\n ldp x10, x11, [sp, #80]\n ldp x12, x13, [sp, #96]\n ldp x14, x15, [sp, #112]\n"
    " ldp x16, x17, [sp, #128]\n ldp x18, x19, [sp, #144]\n ldp x20, x21, [sp, #160]\n ldp x22, x23, [sp, #176]\n ldp x24, x25, [sp, #192]\n ldp x26, x27, [sp, #208]\n"
    " ldp x28, x29, [sp, #224]\n ldp x2, x3, [sp, #16]\n ldp x0, x1, [sp]\n add sp, sp, #288\n eret\n"
    ".globl to_user\nto_user: stp x29, x30, [sp, #-16]!\n stp x19, x20, [sp, #-16]!\n mov x19, sp\n adrp x20, kernel_sp\n str x19, [x20, :lo12:kernel_sp]\n"
    " msr sp_el0, x1\n msr elr_el1, x0\n msr spsr_el1, xzr\n eret\n"
    ".globl from_user\nfrom_user: adrp x20, kernel_sp\n ldr x19, [x20, :lo12:kernel_sp]\n mov sp, x19\n ldp x19, x20, [sp], #16\n ldp x29, x30, [sp], #16\n ret\n");
extern char vectors[], second[];
void to_user(u64 pc, u64 sp);
extern char from_user[];
u64 kernel_sp;
char stacks[N << 14] __attribute__((aligned(16384)));

static u64 l1[512] __attribute__((aligned(4096))), l2[512] __attribute__((aligned(4096))), l3[512] __attribute__((aligned(4096)));
static char pages[4][4096] __attribute__((aligned(4096)));
static int bad;

static void put(const char *s) { while (*s) *SERIAL = *s++; }
static void hex(u64 v) { put("0x"); for (int i = 60; i >= 0; i -= 4) if (v >> i || !i) *SERIAL = "0123456789abcdef"[v >> i & 15]; }
static void is(const char *what, u64 got, u64 want)
{
	if (got == want) return;
	bad++;
	put("WRONG "); put(what); put(": "); hex(got); put(", and not "); hex(want); put("\n");
}

/* The last exception, and how many interrupts. */
static volatile u64 kind, esr, far, elr, spsr, ticks[N];
/* `r`: x0 to x30, where it goes back and with what state. `k`: which of the 16 vectors. */
void exception(u64 *r, u64 k)
{
	u64 e = rd(esr_el1);
	if ((k & 3) == 1) {
		u32 n = GIC_CPU[3];
		wr(cntv_ctl_el0, 0);
		isb();
		GIC_CPU[4] = n;
		if (n == TIMER) ticks[rd(mpidr_el1) & 3]++;
		return;
	}
	kind = k; esr = e; far = rd(far_el1); elr = r[31]; spsr = r[32];
	if (e >> 26 == 0x15) {
		/* svc 9 of a program ends it. */
		if ((e & 0xffff) == 9) { r[31] = (u64)from_user; r[32] = 0x3c5; }
		return;
	}
	/* What does not execute goes back to who called. */
	if (e >> 26 == 0x21) { r[31] = r[30]; return; }
	r[31] += 4;
}

static u64 *entry(int i) { return &l3[i]; }
#define AT 0x40200000ul
#define PAGE(i) (AT + (i) * 4096ul)
#define NORMAL (3 | 1 << 10 | 3 << 8 | 1 << 2)
#define READ_ONLY (1ul << 7)
#define USER (1ul << 6)
#define UXN (1ul << 54)
#define PXN (1ul << 53)
static void map(int i, void *to, u64 how) { *entry(i) = (u64)to | NORMAL | how; dsb(); asm volatile("tlbi vaae1is, %0" :: "r"(PAGE(i) >> 12)); dsb(); isb(); }

static void tables(void)
{
	wr(mair_el1, 0xff00ul | 0);
	/* 0: a device, 1: normal */
	l1[0] = 0 | 1 | 1 << 10 | UXN | PXN;
	l1[1] = (u64)l2 | 3;
	for (u64 i = 0; i < 32; i++) l2[i] = (0x40000000ul + (i << 21)) | 1 | 1 << 10 | 3 << 8 | 1 << 2;
	l2[1] = (u64)l3 | 3;
	dsb();
}
static void on(void)
{
	wr(ttbr0_el1, (u64)l1); wr(ttbr1_el1, (u64)l1);
	wr(tcr_el1, 25 | 25ul << 16 | 2ul << 30 | 2ul << 32 | 1ul << 36 | 1ul << 37 | 0x3500 | 0x35000000);
	isb();
	asm volatile("tlbi vmalle1; dsb ish; isb");
	wr(sctlr_el1, rd(sctlr_el1) | 1 | 1 << 2 | 1 << 12 | 1 << 15 | 1 << 26);
	isb();
}
#define HIGH(p) ((u64)(p) - 0x40000000ul + 0xffffff8040000000ul)

static u64 load(u64 at) { u64 v = 0; asm volatile("ldr %0, [%1]" : "+r"(v) : "r"(at) : "memory"); return v; }
static void store(u64 at, u64 v) { asm volatile("str %0, [%1]" :: "r"(v), "r"(at) : "memory"); }
#define none() (esr = 0, kind = 99)

static u64 smc_(u64 f, u64 a, u64 b, u64 c)
{
	register u64 x0 asm("x0") = f, x1 asm("x1") = a, x2 asm("x2") = b, x3 asm("x3") = c;
	asm volatile("hvc 0" : "+r"(x0) : "r"(x1), "r"(x2), "r"(x3) : "memory");
	return x0;
}

/* What a program of the level 0 does, by itself in a page. */
asm(".section .rodata\n.balign 4\nuser_code: svc 7\n mov x9, sp\n ldr x10, [x1]\n mrs x11, sctlr_el1\n msr daifset, 2\n dc zva, x2\n mrs x12, ctr_el0\n svc 9\nuser_end:\n.text\n");
extern u32 user_code[], user_end[];

static volatile u32 lock_, ready, go_, stop_;
static volatile u64 total;
static volatile u64 zeros;
static void add_many(void)
{
	for (int i = 0; i < 20000; i++) {
		u32 a, b;
		asm volatile("1: ldaxr %w0, [%2]\n cbnz %w0, 1b\n stxr %w1, %w3, [%2]\n cbnz %w1, 1b" : "=&r"(a), "=&r"(b) : "r"(&lock_), "r"(1) : "memory");
		total = total + 1;
		asm volatile("stlr wzr, [%0]" :: "r"(&lock_) : "memory");
	}
}
static void both(void)
{
	asm volatile("1: ldaxr w0, [%0]\n add w0, w0, 1\n stlxr w1, w0, [%0]\n cbnz w1, 1b" :: "r"(&ready) : "x0", "x1", "memory");
}
static void timer(int me, u64 far_)
{
	u64 n = ticks[me];
	wr(cntv_tval_el0, far_);
	wr(cntv_ctl_el0, 1);
	isb();
	/* It sleeps with them closed, so that none comes between the look and the sleep. */
	while (ticks[me] == n) asm volatile("wfi\n msr daifclr, 2\n isb\n msr daifset, 2");
}

void other(u64 me)
{
	wr(cpacr_el1, 3 << 20); wr(vbar_el1, vectors);
	on();
	interrupts();
	both();
	while (!go_) ;
	add_many();
	both();
	/* The page 3 is one or the other, and what is seen there is never 0. */
	while (!stop_) if (load(PAGE(3)) == 0) zeros = zeros + 1;
	timer(me, 1000);
	both();
	smc_(0x84000002, 0, 0, 0);
}

void first(void)
{
	wr(vbar_el1, vectors);
	is("level", rd(currentel), 4);
	is("daif", rd(daif), 0x3c0);
	is("vectors off", (none(), ({ asm volatile("fmov d0, x0" ::: "x0"); esr; })), 0x1fe00000);
	wr(cpacr_el1, 3 << 20); isb();
	none(); asm volatile("fmov d0, x0"); is("vectors on", esr, 0);
	none(); asm volatile("brk 5"); is("brk", esr, 0xf2000005); is("where from", kind, 4);
	none(); asm volatile("udf 1"); is("udf", esr, 0x02000000);
	none(); asm volatile("svc 3"); is("svc", esr, 0x56000003);
	is("psci", smc_(0x84000000, 0, 0, 0) >= 0x10000, 1);
	wr(sp_el0, 1234); is("sp of 0", rd(sp_el0), 1234);

	tables();
	map(0, pages[0], UXN | PXN); map(1, pages[1], READ_ONLY | UXN | PXN); map(3, pages[2], UXN | PXN);
	on();
	/* The same memory by the upper half. */
	store(PAGE(0), 77); is("high", load(HIGH(pages[0])), 77);
	store(HIGH(PAGE(0)) + 8, 78); is("low", load(PAGE(0) + 8), 78);
	none(); load(PAGE(2)); is("missing", esr, 0x96000007); is("its address", far, PAGE(2));
	none(); store(PAGE(2) + 8, 1); is("missing, written", esr, 0x96000047); is("its address", far, PAGE(2) + 8);
	none(); load(PAGE(1)); is("read only", esr, 0);
	none(); store(PAGE(1), 1); is("read only, written", esr, 0x9600004f);
	none(); load(0x80000000); is("no table", esr, 0x96000005);
	none(); load(1ul << 45); is("too high", esr, 0x96000004);
	none(); store(PAGE(1) - 4, ~0ul); is("across", esr, 0x9600004f); is("the first is as it was", *(volatile u32 *)(PAGE(1) - 4), 0);
	is("with a tag", load(0x5aul << 56 | PAGE(0)), 77);
	none(); asm volatile("ldtr x0, [%0]" :: "r"(PAGE(0)) : "x0"); is("ldtr", esr, 0x9600000f);
	map(2, pages[0], USER | UXN | PXN); none(); { u64 v; asm volatile("ldtr %0, [%1]" : "=r"(v) : "r"(PAGE(2))); is("ldtr of a program", v, 77); }
	none(); asm volatile("ldxr x0, [%0]" :: "r"(PAGE(0) + 4) : "x0"); is("not aligned", esr, 0x96000021); is("its address", far, PAGE(0) + 4);
	asm volatile("at s1e1r, %0; isb" :: "r"(PAGE(0) + 0x123)); is("at", rd(par_el1) & 0xfffffffff001, (u64)pages[0]);
	asm volatile("at s1e1w, %0; isb" :: "r"(PAGE(1))); is("at, wrong", rd(par_el1) & 0x7f, 0x1f);
	none(); asm volatile("adr x30, 1f\n br %0\n1:" :: "r"(PAGE(0)) : "x30"); is("does not execute", esr, 0x8600000f); is("its address", far, PAGE(0));

	/* The page changes, and it is said. */
	*(u64 *)pages[1] = 5;
	for (int i = 0; i < 100; i++) { map(2, pages[i & 1], UXN | PXN); is("changed", load(PAGE(2)), i & 1 ? 5 : 77); }

	/* Code that changes by another address. */
	map(2, pages[3], 0); map(4, pages[3], READ_ONLY | UXN);
	for (u32 i = 0; i < 100; i++) {
		volatile u32 *c = (u32 *)PAGE(2);
		c[0] = 0x52800000 | i << 5; c[1] = 0xd65f03c0;
		asm volatile("dc cvau, %0; dsb ish; ic ivau, %0; dsb ish; isb" :: "r"(c));
		is("new code", ((u32 (*)(void))PAGE(4))(), i);
	}

	/* A program. */
	for (int i = 0; user_code + i < user_end; i++) ((u32 *)PAGE(2))[i] = user_code[i];
	asm volatile("dc cvau, %0; dsb ish; ic ivau, %0; dsb ish; isb" :: "r"(PAGE(2)));
	map(5, pages[3], READ_ONLY | USER | PXN);
	none();
	to_user(PAGE(5), 0x1230);
	is("program", esr, 0x56000009); is("from below", kind, 8); is("its sp", rd(sp_el0), 0x1230);
	is("its place", elr, PAGE(5) + 4 * (user_end - user_code)); is("its state", spsr & 0x3ff, 0);

	/* The timer. */
	interrupts();
	for (int i = 0; i < 50; i++) timer(0, 2000);
	is("ticks", ticks[0], 50);

	/* The others. */
	for (int i = 1; i < N; i++) is("start", smc_(0xc4000003, i, (u64)second, i), 0);
	is("start again", smc_(0xc4000003, 1, (u64)second, 1), -4ul);
	is("start one that there is not", smc_(0xc4000003, 77, (u64)second, 1), -2ul);
	while (ready != N - 1) ;
	/* What they look at after adding is there before. */
	*(volatile u64 *)HIGH(pages[2]) = 1; *(volatile u64 *)HIGH(pages[1]) = 1; dsb();
	go_ = 1;
	add_many();
	while (ready != 2 * (N - 1)) ;
	is("all add", total, N * 20000);
	for (int i = 0; i < 2000; i++) {
		map(3, pages[1 + (i & 1)], UXN | PXN);
		volatile u64 *old = (u64 *)HIGH(pages[2 - (i & 1)]);
		*old = 0; dsb(); *old = 1; dsb();
	}
	stop_ = 1;
	while (ready != 3 * (N - 1)) ;
	is("old pages seen", zeros, 0);
	for (int i = 1; i < N; i++) is("tick of another", ticks[i], 1);
	if (bad) { hex(bad); put(" wrong\n"); } else put("all good\n");
	smc_(0x84000008, 0, 0, 0);
	for (;;) ;
}
