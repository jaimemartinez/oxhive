/* What a processor answers, one line for each case: OPERATION FROM ROUND A B C RESULT FLAGS, all of it but the names in hexadecimal.
 * It is built for each architecture and run by qemu-user, and `examples/probe.rs` says where ours is not the same.
 * FLAGS: 1 invalid, 2 divided by zero, 4 overflow, 8 underflow, 16 inexact. */
#include <fenv.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef float f32;
typedef double f64;
typedef uint32_t u32;
typedef uint64_t u64;
#ifdef QUAD
typedef QUAD f128;
typedef unsigned __int128 u128;
#endif

#ifdef VECTOR
#include <altivec.h>
#endif

#ifndef MANY
#define MANY 4000
#endif

static u64 seed;
static u64 chance(void) {
    u64 a = seed += 0x9E3779B97F4A7C15;
    a = (a ^ a >> 30) * 0xBF58476D1CE4E5B9;
    a = (a ^ a >> 27) * 0x94D049BB133111EB;
    return a ^ a >> 31;
}

static char line[256], *at;
static void hex(u64 high, u64 low) {
    char all[33];
    int n = 0;
    do {
        all[n++] = "0123456789abcdef"[low & 15];
        low = low >> 4 | high << 60;
        high >>= 4;
    } while (low | high);
    while (n) *at++ = all[--n];
    *at++ = ' ';
}
#ifdef QUAD
#define HEX(v) hex((u128)(v) >> 64, (u64)(v))
#else
#define HEX(v) hex(0, (u64)(v))
#endif

static unsigned flags(void) {
    int f = fetestexcept(FE_ALL_EXCEPT);
    return (f & FE_INVALID ? 1 : 0) | (f & FE_DIVBYZERO ? 2 : 0) | (f & FE_OVERFLOW ? 4 : 0) | (f & FE_UNDERFLOW ? 8 : 0) | (f & FE_INEXACT ? 16 : 0);
}

/* -DQUICK: with what each one has for small numbers to be zeros. */
static void quick(void) {
#ifdef QUICK
#if defined __mips__
    unsigned c;
    __asm__ volatile("cfc1 %0, $31" : "=r"(c));
    __asm__ volatile("ctc1 %0, $31" : : "r"(c | 1 << 24));
#elif defined __sh__
    unsigned c;
    __asm__ volatile("sts fpscr, %0" : "=r"(c));
    __asm__ volatile("lds %0, fpscr" : : "r"(c | 1 << 18));
#elif defined __alpha__
    u64 c;
    __asm__ volatile("excb\n.arch ev6\nmf_fpcr $f10\nftoit $f10, %0" : "=r"(c) : : "$f10");
    c |= (u64)1 << 48 | (u64)1 << 60 | (u64)1 << 61;
    __asm__ volatile(".arch ev6\nitoft %0, $f10\nmt_fpcr $f10\nexcb" : : "r"(c) : "$f10");
#elif defined __hppa__
    u32 c[2] __attribute__((aligned(8)));
    __asm__ volatile("fstd %%fr0, 0(%0)" : : "r"(c) : "memory");
    c[0] |= 1 << 5;
    __asm__ volatile("fldd 0(%0), %%fr0" : : "r"(c) : "memory");
#endif
#endif
}

static const struct { int what; char name; } rounds[] = {
    { FE_TONEAREST, 'e' }, { FE_TOWARDZERO, 'z' },
#ifdef FE_DOWNWARD
    { FE_DOWNWARD, 'd' },
#endif
#ifdef FE_UPWARD
    { FE_UPWARD, 'u' },
#endif
};

/* Numbers where something changes: exponent, and the first and last digits. */
#define NUMBERS(U, EXPONENT, DIGITS) \
    static U number_##U(int n) { \
        static const int parts[][2] = { { 0, 0 }, { 0, 1 }, { 0, 2 }, { 0, 3 }, { 1, 0 }, { 1, 2 }, { 2, 0 }, { 3, 0 }, { 3, 1 }, { 3, 2 }, { 4, 0 }, { 4, 1 }, { 5, 0 }, { 5, 2 }, { 6, 0 }, { 7, 0 }, { 7, 1 }, { 7, 4 }, { 7, 5 }, { 7, 2 } }; \
        const U one = 1, last = (one << EXPONENT) - 1, half = last >> 1, digits = (one << DIGITS) - 1; \
        U e, d; \
        if (n < 40) { \
            const U es[] = { 0, 1, half - DIGITS - 1, half, half + 1, half + 31, last - 1, last }; \
            const U ds[] = { 0, 1, digits, digits >> 1, one << (DIGITS - 1), one << (DIGITS - 1) | 5 }; \
            e = es[parts[n >> 1][0]], d = ds[parts[n >> 1][1]]; \
            return (U)(n & 1) << (EXPONENT + DIGITS) | e << DIGITS | d; \
        } \
        d = (U)chance() * (U)chance() ^ (sizeof(U) > 8 ? (U)chance() << (DIGITS / 2) : 0); \
        d ^= d >> (DIGITS / 2); \
        e = chance() & last; \
        if (chance() & 3) e = half - DIGITS / 2 + e % DIGITS; \
        if (!(chance() & 3)) d &= digits ^ digits >> 9; \
        return (U)(chance() & 1) << (EXPONENT + DIGITS) | (e ? e : 1) << DIGITS | (d & digits); \
    }
NUMBERS(u32, 8, 23)
NUMBERS(u64, 11, 52)
#ifdef QUAD
NUMBERS(u128, 15, 112)
#endif

/* All pairs of those 40, and some by chance; with three, each pair with some third ones. */
#define TRY(NAME, F, U, R, V, SOME, EXPRESSION) \
    for (unsigned r = 0; r < sizeof rounds / sizeof *rounds; r++) { \
        fesetround(rounds[r].what); \
        seed = 1; \
        for (int n = 0; n < 40 * 40 * SOME + MANY; n++) { \
            volatile union { F f; U u; } a, b, c; \
            volatile union { R f; V u; } z; \
            int m = n < 40 * 40 * SOME ? n : -1; \
            a.u = number_##U(m < 0 ? 99 : m % 40), b.u = number_##U(m < 0 ? 99 : m / 40 % 40), c.u = number_##U(m < 0 ? 99 : m / 40 / 40 * 5 % 40); \
            if (m >= 40 && SOME == 1 && !strchr(NAME, '2')) break; \
            feclearexcept(FE_ALL_EXCEPT); \
            quick(); \
            { F x = a.f, y = b.f, w = c.f; (void)y, (void)w; z.f = EXPRESSION; } \
            unsigned f = flags(); \
            at = line + sprintf(line, "%s %d %c ", NAME, (int)sizeof(F) * 8, rounds[r].name); \
            HEX(a.u); HEX(b.u); HEX(c.u); HEX(z.u); HEX(f); \
            at[-1] = '\n'; \
            fwrite(line, 1, at - line, stdout); \
        } \
    }
#define EACH(F, U) \
    TRY("add2", F, U, F, U, 1, x + y) TRY("sub2", F, U, F, U, 1, x - y) TRY("mul2", F, U, F, U, 1, x * y) TRY("div2", F, U, F, U, 1, x / y) \
    TRY("eq2", F, U, int, u32, 1, x == y) TRY("lt2", F, U, int, u32, 1, __builtin_isless(x, y)) TRY("i32", F, U, int32_t, u32, 1, (int32_t)x) TRY("i32", F, U, int32_t, u32, 2, (int32_t)x)

#ifdef VECTOR
/* Of the old vectors of POWER, the first of the four numbers. */
typedef __vector float four;
#define ONE(EXPRESSION) ({ four p = vec_splats(x), q = vec_splats(y), t = vec_splats(w); (void)q, (void)t; vec_extract(EXPRESSION, 0); })
#define ASM(LINE) ({ four o; __asm__ volatile(LINE : "=v"(o) : "v"(p), "v"(q), "v"(t)); o; })
#define ASM_WHOLE(LINE) ({ __vector unsigned int o; __asm__ volatile(LINE : "=v"(o) : "v"(p), "v"(q)); o; })
#endif

int main(void) {
    static char room[1 << 16];
    setvbuf(stdout, room, _IOFBF, sizeof room);
#ifdef VECTOR
    vec_mtvscr(vec_splats(0x10000u));
    TRY("add2", f32, u32, f32, u32, 1, ONE(ASM("vaddfp %0, %1, %2")))
    TRY("sub2", f32, u32, f32, u32, 1, ONE(ASM("vsubfp %0, %1, %2")))
    TRY("fma", f32, u32, f32, u32, 40, ONE(ASM("vmaddfp %0, %1, %2, %3")))
    TRY("eq2", f32, u32, u32, u32, 1, ONE(ASM_WHOLE("vcmpeqfp %0, %1, %2")) & 1)
    TRY("lt2", f32, u32, u32, u32, 1, ONE(ASM_WHOLE("vcmpgtfp %0, %2, %1")) & 1)
    TRY("i32", f32, u32, u32, u32, 2, ONE(ASM_WHOLE("vctsxs %0, %1, 0")))
    TRY("u32", f32, u32, u32, u32, 2, ONE(ASM_WHOLE("vctuxs %0, %1, 0")))
    return 0;
#endif
#ifndef __m68k__
    EACH(f32, u32)
    EACH(f64, u64)
    TRY("to32", f64, u64, f32, u32, 2, (f32)x)
    TRY("to64", f32, u32, f64, u64, 2, (f64)x)
#ifndef NO_ROOT
    TRY("sqrt", f32, u32, f32, u32, 2, __builtin_sqrtf(x))
    TRY("sqrt", f64, u64, f64, u64, 2, __builtin_sqrt(x))
#endif
#ifdef FMA
    TRY("fma", f32, u32, f32, u32, 40, __builtin_fmaf(x, y, w))
    TRY("fma", f64, u64, f64, u64, 40, __builtin_fma(x, y, w))
#endif
#ifdef WHOLE64
    TRY("i64", f32, u32, int64_t, u64, 2, (int64_t)x)
    TRY("i64", f64, u64, int64_t, u64, 2, (int64_t)x)
#endif
#ifdef UNSIGNED
    TRY("u32", f32, u32, uint32_t, u32, 2, (uint32_t)x)
    TRY("u32", f64, u64, uint32_t, u32, 2, (uint32_t)x)
    TRY("u64", f32, u32, uint64_t, u64, 2, (uint64_t)x)
    TRY("u64", f64, u64, uint64_t, u64, 2, (uint64_t)x)
#endif
#ifdef QUAD
    TRY("add2", f128, u128, f128, u128, 1, x + y)
    TRY("sub2", f128, u128, f128, u128, 1, x - y)
    TRY("mul2", f128, u128, f128, u128, 1, x * y)
    TRY("div2", f128, u128, f128, u128, 1, x / y)
    TRY("to64", f128, u128, f64, u64, 2, (f64)x)
    TRY("to128", f64, u64, f128, u128, 2, (f128)x)
#endif
#ifdef __riscv_vector
#define OF_VECTOR(NAME, F, U, WIDTH, LINE) \
    TRY(NAME, F, U, F, U, 2, ({ F o; asm volatile("vsetivli zero, 1, e" WIDTH ", m1, ta, ma\nvfmv.s.f v8, %1\n" LINE " v9, v8\nvfmv.f.s %0, v9" : "=f"(o) : "f"(x) : "v8", "v9"); o; }))
    OF_VECTOR("rec7", f32, u32, "32", "vfrec7.v") OF_VECTOR("rec7", f64, u64, "64", "vfrec7.v") OF_VECTOR("rsqrt7", f32, u32, "32", "vfrsqrt7.v") OF_VECTOR("rsqrt7", f64, u64, "64", "vfrsqrt7.v")
    /* Every entry of both tables: seven digits, and both kinds of exponent. */
    for (int n = 0; n < 256; n++) {
        union { f64 f; u64 u; } a = { .u = (u64)1023 << 52 ^ (u64)n << 45 }, z, y;
        asm volatile("vsetivli zero, 1, e64, m1, ta, ma\nvfmv.s.f v8, %2\nvfrec7.v v9, v8\nvfmv.f.s %0, v9\nvfrsqrt7.v v9, v8\nvfmv.f.s %1, v9" : "=f"(z.f), "=f"(y.f) : "f"(a.f) : "v8", "v9");
        printf("rec7 64 e %llx 0 0 %llx 0\nrsqrt7 64 e %llx 0 0 %llx 0\n", (long long)a.u, (long long)z.u, (long long)a.u, (long long)y.u);
    }
#endif
#endif
#if defined __m68k__ || defined __x86_64__
    /* 16 bits of sign and exponent, and 64 digits with the first one. */
#ifdef __m68k__
    typedef union { long double f; struct { uint16_t head, none; u64 digits; } u; } big;
#else
    typedef union { long double f; struct { u64 digits; uint16_t head, none; } u; } big;
#endif
    static const uint16_t heads[] = { 0, 1, 16383 - 64, 16382, 16383, 16384, 16383 + 31, 32766, 32767, 32767 };
    static const u64 digits[] = { 0, 1, ~0ull >> 1, 1ull << 63, 1ull << 63 | 1, ~0ull, 5ull << 61, 3ull << 62 | 5 };
#define BIG(NAME, EXPRESSION) \
    for (unsigned r = 0; r < 4; r++) { \
        fesetround(rounds[r].what); \
        seed = 1; \
        for (int n = 0; n < (strncmp(NAME, "known", 5) ? 160 * 160 : 1); n++) { \
            volatile big a, b, z; \
            int i = n % 160, j = n / 160; \
            a.u.none = b.u.none = 0; \
            a.u.head = heads[i % 10] | (i / 10 & 1) << 15, a.u.digits = digits[i / 20]; \
            b.u.head = heads[j % 10] | (j / 10 & 1) << 15, b.u.digits = digits[j / 20]; \
            if (n % 3 == 0) a.u.digits ^= chance() >> 1, b.u.digits ^= chance() >> 9; \
            /* Without its first digit there is no such number but with exponent 0, and what is done with it depends on each one. */ \
            if (a.u.head & 32767) a.u.digits |= 1ull << 63; \
            if (b.u.head & 32767) b.u.digits |= 1ull << 63; \
            feclearexcept(FE_ALL_EXCEPT); \
            { long double x = a.f, y = b.f; (void)y; z.f = EXPRESSION; } \
            unsigned f = flags(); \
            at = line + sprintf(line, "%s 80 %c ", NAME, rounds[r].name); \
            hex(a.u.head, a.u.digits); hex(b.u.head, b.u.digits); hex(0, 0); hex(z.u.head, z.u.digits); hex(0, f); \
            at[-1] = '\n'; \
            fwrite(line, 1, at - line, stdout); \
        } \
    }
#ifdef __x86_64__
    /* The 387. An angle that is too big stays as it is, and nothing is put after it: that is not tried. */
#define BEFORE(LINE) ({ long double o; __asm__ volatile(LINE : "=t"(o) : "0"(x), "u"(y)); o; })
#define ANGLE(LINE) ((a.u.head & 32767) < 16383 + 63 || (a.u.head & 32767) == 32767 ? BEFORE(LINE) : 0)
#define TAKES(LINE) ({ long double o; __asm__ volatile(LINE : "=t"(o) : "0"(x), "u"(y) : "st(1)"); o; })
#define APART(WHICH) ({ long double o, p; __asm__ volatile("fxtract" : "=t"(o), "=u"(p) : "0"(x)); WHICH; })
#define KEPT(LINE) ({ long double o; __asm__ volatile(LINE : "=t"(o)); o; })
    BIG("xsin", ANGLE("fsin")) BIG("xcos", ANGLE("fcos")) BIG("xtan", ANGLE("fptan\nfstp %%st(0)")) BIG("xpow", BEFORE("f2xm1")) BIG("xscale", BEFORE("fscale"))
    BIG("xsine", ANGLE("fsincos\nfstp %%st(0)")) BIG("xcosine", ANGLE("fsincos\nfstp %%st(1)"))
    BIG("xatan", TAKES("fpatan")) BIG("xlog", TAKES("fyl2x")) BIG("xlogp1", TAKES("fyl2xp1")) BIG("xdigits", APART(o)) BIG("xexponent", APART(p))
    BIG("known0", KEPT("fldl2t")) BIG("known1", KEPT("fldl2e")) BIG("known2", KEPT("fldpi")) BIG("known3", KEPT("fldlg2")) BIG("known4", KEPT("fldln2"))
#else
#define LINE(NAME) BIG(NAME, ({ long double o; __asm__ volatile(NAME "x %1, %0" : "=f"(o) : "f"(x)); o; }))
#define LINE2(NAME) BIG(NAME, ({ long double o = x; __asm__ volatile(NAME "x %1, %0" : "+f"(o) : "f"(y)); o; }))
    LINE("facos") LINE("fasin") LINE("fatan") LINE("fatanh") LINE("fcos") LINE("fsin") LINE("ftan") LINE("fcosh") LINE("fsinh") LINE("ftanh")
    LINE("fetox") LINE("fetoxm1") LINE("ftentox") LINE("ftwotox") LINE("flogn") LINE("flognp1") LINE("flog10") LINE("flog2") LINE("fgetexp") LINE("fgetman")
    LINE2("fscale") LINE2("fsglmul") LINE2("fsgldiv") LINE2("fmod") LINE2("frem")
#define KNOWN(AT) BIG("known" #AT, ({ long double o; __asm__ volatile("fmovecrx #" #AT ", %0" : "=f"(o)); o; }))
    KNOWN(0) KNOWN(11) KNOWN(12) KNOWN(13) KNOWN(14) KNOWN(15) KNOWN(48) KNOWN(49) KNOWN(50) KNOWN(51) KNOWN(52) KNOWN(53) KNOWN(54) KNOWN(55) KNOWN(56) KNOWN(57) KNOWN(58) KNOWN(59)
    KNOWN(60) KNOWN(61) KNOWN(62) KNOWN(63)
#endif
    BIG("add2", x + y) BIG("sub2", x - y) BIG("mul2", x * y) BIG("div2", x / y) BIG("sqrt", __builtin_sqrtl(x))
#endif
    return 0;
}
