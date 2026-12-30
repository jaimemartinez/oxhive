/* What the decimal numbers of POWER and those of the VAX in Alpha give under qemu-user, a line for each case: OPERATION WIDTH WAY A B RESULT FLAGS, numbers in hexadecimal.
 * `examples/formats.rs` says where ours is not the same. FLAGS are the first 32 bits of FPSCR, or in Alpha the code of the signal, and then there is no result. */
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef uint64_t u64;
typedef struct { u64 high, low; } u128;

static u64 seed = 1;
static u64 chance(void) {
    u64 a = seed += 0x9E3779B97F4A7C15;
    a = (a ^ a >> 30) * 0xBF58476D1CE4E5B9;
    a = (a ^ a >> 27) * 0x94D049BB133111EB;
    return a ^ a >> 31;
}
static void say(const char *what, int width, int way, u128 a, u128 b, u128 z, unsigned flags) {
    printf("%s %d %d %llx%016llx %llx%016llx %llx%016llx %x\n", what, width, way, (long long)a.high, (long long)a.low, (long long)b.high, (long long)b.low, (long long)z.high, (long long)z.low, flags);
}

#ifdef __powerpc64__
/* Rows of ten bits: by chance, zeros, nines, a five and zeros after it, and the last ones only. A number of 64 bits is in `high`. */
static u128 number(int width) {
    int groups = width == 64 ? 5 : 11, more = width == 64 ? 8 : 12;
    unsigned __int128 all = 0;
    int kind = chance() % 8, from = chance() % (groups + 1);
    for (int n = groups; n--;) all = all << 10 | (kind == 0 ? 0 : kind == 1 ? 0xFF : kind == 2 ? (n == from ? 0x280 : 0) : kind == 3 ? (n < from ? chance() & 1023 : 0) : kind == 4 ? (n < from ? 0 : chance() & 1023) : chance() & 1023);
    int half = width == 64 ? 398 : 6176, last = 2 * half - (width == 64 ? 29 : 65), power;
    switch (chance() % 8) {
        case 0: power = chance() % (last + 1); break;
        case 1: power = chance() % 40; break;
        case 2: power = last - chance() % 40; break;
        default: power = half - 20 + chance() % 40;
    }
    unsigned digit = chance() % 3 ? chance() % 10 : 0;
    unsigned first = digit < 8 ? (unsigned)(power >> more) << 3 | digit : 24 | (unsigned)(power >> more) << 1 | (digit & 1);
    unsigned after = power & ((1 << more) - 1);
    if (chance() % 24 == 0) first = 30 | (chance() & 1), after = chance() & ((1 << more) - 1);
    all |= (unsigned __int128)((u64)(chance() & 1) << (5 + more) | (u64)first << more | after) << (10 * groups);
    if (width == 64) all <<= 64;
    return (u128){ all >> 64, all };
}
#define ALL(NAME, WIDTH, FIRST, LINE) \
    for (int way = 0; way < 8; way++) for (int n = 0; n < 4000; n++) { \
        u128 a = FIRST, b = number(WIDTH), z = { 0, 0 }; \
        u64 flags = 0, zero = 0; \
        static u64 drn; \
        drn = (u64)way << 32; \
        __asm__ volatile("lfd 0,0(%[d])\nmtfsf 255,0,1,0\nlfd 2,0(%[a])\nlfd 3,8(%[a])\nlfd 4,0(%[b])\nlfd 5,8(%[b])\nlfd 0,0(%[o])\nfmr 1,0\n" LINE "\nstfd 0,0(%[z])\nstfd 1,8(%[z])\nmffs 0\nstfd 0,0(%[f])" \
            : : [a] "b"(&a), [b] "b"(&b), [z] "b"(&z), [f] "b"(&flags), [d] "b"(&drn), [o] "b"(&zero) : "fr0", "fr1", "fr2", "fr3", "fr4", "fr5", "cr1", "r9", "memory"); \
        say(NAME, WIDTH, way, a, b, z, flags); \
    }
#define COMPARED "\nmfcr 9\nstd 9,0(%[z])\nld 9,0(%[z])\nrldicl 9,9,40,60\nstd 9,0(%[z])\nlfd 0,0(%[z])\nli 9,0\nstd 9,0(%[z])\nlfd 1,0(%[z])"
static u128 whole(void) { return (u128){ chance() & 1 ? chance() : (u64)((int64_t)chance() >> (chance() & 63)), 0 }; }
/* Digits of four bits, with something that is not one now and then, and a sign or a digit at the end. */
static u128 row(void) {
    u128 r = { 0, 0 };
    for (int n = 0; n < 32; n++) {
        u64 one = chance() % 80 ? chance() % 10 : chance() & 15;
        r.high = r.high << 4 | r.low >> 60, r.low = r.low << 4 | one;
    }
    if (chance() & 1) r.low = (r.low & ~15ull) | (10 + chance() % 6), r.high = (r.high & ~15ull) | (10 + chance() % 6);
    return r;
}
static u128 power(void) {
    static const u64 some[] = { 0, 1, 398, 767, 768, 12287, 12288, ~0ull, ~1ull, ~2ull, ~3ull, 1ull << 63, 6176, 100, 700, 1ull << 32 };
    return (u128){ some[chance() & 15], 0 };
}
int main(void) {
#define N64 number(64)
#define N128 number(128)
    ALL("add", 64, N64, "dadd 0,2,4") ALL("sub", 64, N64, "dsub 0,2,4") ALL("mul", 64, N64, "dmul 0,2,4") ALL("div", 64, N64, "ddiv 0,2,4") ALL("like", 64, N64, "dqua 0,4,2,3")
    ALL("add", 128, N128, "daddq 0,2,4") ALL("sub", 128, N128, "dsubq 0,2,4") ALL("mul", 128, N128, "dmulq 0,2,4") ALL("div", 128, N128, "ddivq 0,2,4") ALL("like", 128, N128, "dquaq 0,4,2,3")
    ALL("whole", 64, N64, "drintx 0,0,2,3") ALL("near", 64, N64, "drintn 0,0,2,3") ALL("whole", 128, N128, "drintxq 0,0,2,3") ALL("near", 128, N128, "drintnq 0,0,2,3")
    ALL("to32", 64, N64, "drsp 0,2") ALL("to64", 128, N128, "drdpq 0,2") ALL("longer", 64, N64, "dctqpq 0,2")
    ALL("longer", 32, ((u128){ number(64).high >> 32, 0 }), "dctdp 0,2")
    ALL("int", 64, N64, "dctfix 0,2") ALL("int", 128, N128, "dctfixq 0,2") ALL("ofint", 64, whole(), "dcffix 0,2") ALL("ofint", 128, whole(), "dcffixq 0,2")
    ALL("digits", 64, N64, "lfd 4,0(%[b])\nstfd 2,0(%[z])\ndrrnd 0,4,2,3") ALL("digits", 128, N128, "drrndq 0,4,2,3")
    ALL("less", 64, N64, "dcmpo 1,2,4" COMPARED) ALL("compare", 64, N64, "dcmpu 1,2,4" COMPARED) ALL("less", 128, N128, "dcmpoq 1,2,4" COMPARED) ALL("compare", 128, N128, "dcmpuq 1,2,4" COMPARED)
    /* Those that take a number apart and put it together. */
    ALL("left3", 64, N64, "dscli 0,2,3") ALL("left17", 128, N128, "dscliq 0,2,17") ALL("left16", 64, N64, "dscli 0,2,16") ALL("right5", 64, N64, "dscri 0,2,5") ALL("right20", 128, N128, "dscriq 0,2,20") ALL("right40", 128, N128, "dscriq 0,2,40")
    ALL("row0", 64, N64, "ddedpd 0,0,2") ALL("row2", 64, N64, "ddedpd 2,0,2") ALL("row3", 64, N64, "ddedpd 3,0,2") ALL("row0", 128, N128, "ddedpdq 0,0,2") ALL("row2", 128, N128, "ddedpdq 2,0,2") ALL("row3", 128, N128, "ddedpdq 3,0,2")
    ALL("ofrow0", 64, row(), "denbcd 0,0,2") ALL("ofrow1", 64, row(), "denbcd 1,0,2") ALL("ofrow0", 128, row(), "denbcdq 0,0,2") ALL("ofrow1", 128, row(), "denbcdq 1,0,2")
    ALL("power", 64, N64, "dxex 0,2") ALL("power", 128, N128, "dxexq 0,2")
    ALL("ofpower", 64, power(), "diex 0,2,4") ALL("ofpower", 128, power(), "diexq 0,2,4")
    ALL("tstex", 64, N64, "dtstex 1,2,4" COMPARED) ALL("tstex", 128, N128, "dtstexq 1,2,4" COMPARED) ALL("tstsf", 64, N64, "dtstsf 1,4,2" COMPARED) ALL("tstsf", 128, N128, "dtstsfq 1,4,2" COMPARED)
#define CLASS(BIT, WIDTH, Q) ALL("class" #BIT, WIDTH, number(WIDTH), "dtstdc" Q " 1,2," #BIT COMPARED)
    CLASS(1, 64, "") CLASS(2, 64, "") CLASS(4, 64, "") CLASS(8, 64, "") CLASS(16, 64, "") CLASS(32, 64, "")
    CLASS(1, 128, "q") CLASS(2, 128, "q") CLASS(4, 128, "q") CLASS(8, 128, "q") CLASS(16, 128, "q") CLASS(32, 128, "q")
    return 0;
}
#else
static sigjmp_buf back;
static volatile int code;
static void trap(int n, siginfo_t *i, void *c) { (void)n, (void)c; code = i->si_code; siglongjmp(back, 1); }
/* `short`: with the exponent and the digits of an F, that has the last 29 bits in zero. */
static u64 number(int brief) {
    u64 e, d = chance() >> 12;
    switch (chance() % 8) {
        case 0: e = chance() & 2047; break;
        case 1: e = chance() % 3; break;
        case 2: e = 2047 - chance() % 3; break;
        default: e = 1024 - 30 + chance() % 60;
    }
    if (brief && chance() % 4) e = chance() % 4 ? 1024 - 15 + chance() % 30 : 897 + chance() % 255;
    switch (chance() % 6) {
        case 0: d = 0; break;
        case 1: d = ~0ull >> 12; break;
        case 2: d = 1ull << (chance() % 52); break;
        case 3: d &= ~0ull << (chance() % 52); break;
    }
    if (brief) d &= ~0ull << 29;
    return (chance() & 1) << 63 | e << 52 | (d & ~0ull >> 12);
}
#define ONE(NAME, WAY, BRIEF, FIRST, LINE) \
    for (int n = 0; n < 30000; n++) { \
        volatile union { u64 u; double f; } a, b, z; \
        a.u = FIRST, b.u = number(BRIEF), z.u = 0, code = 0; \
        if (!sigsetjmp(back, 1)) { double o; __asm__ volatile(".arch ev67\n" LINE "\ntrapb" : "=&f"(o) : "f"(a.f), "f"(b.f)); z.f = o; } \
        say(NAME, BRIEF ? 32 : 64, WAY, (u128){ 0, a.u }, (u128){ 0, b.u }, (u128){ 0, z.u }, code); \
    }
#define BOTH(NAME, BRIEF, FIRST, OP, TAKES) ONE(NAME, 0, BRIEF, FIRST, OP " " TAKES) ONE(NAME, 1, BRIEF, FIRST, OP "/c " TAKES)
#define TWO "%1,%2,%0"
#define SINGLE "%1,%0"
int main(void) {
    struct sigaction s = { .sa_sigaction = trap, .sa_flags = SA_SIGINFO };
    sigaction(SIGFPE, &s, 0);
    sigaction(SIGILL, &s, 0);
    BOTH("add", 1, number(1), "addf", TWO) BOTH("add", 0, number(0), "addg", TWO) BOTH("sub", 1, number(1), "subf", TWO) BOTH("sub", 0, number(0), "subg", TWO)
    BOTH("mul", 1, number(1), "mulf", TWO) BOTH("mul", 0, number(0), "mulg", TWO) BOTH("div", 1, number(1), "divf", TWO) BOTH("div", 0, number(0), "divg", TWO)
    BOTH("sqrt", 1, number(1), "sqrtf", SINGLE) BOTH("sqrt", 0, number(0), "sqrtg", SINGLE) BOTH("to32", 1, number(0), "cvtgf", SINGLE)
    BOTH("ofint", 1, chance() >> (chance() & 63), "cvtqf", SINGLE) BOTH("ofint", 0, chance() >> (chance() & 63), "cvtqg", SINGLE) BOTH("int", 0, number(0), "cvtgq", SINGLE)
    ONE("equal", 0, 0, number(0), "cmpgeq " TWO) ONE("less", 0, 0, number(0), "cmpglt " TWO) ONE("lessequal", 0, 0, number(0), "cmpgle " TWO)
    return 0;
}
#endif
