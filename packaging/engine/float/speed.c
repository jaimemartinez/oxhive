/* The loops of `examples/speed.rs`, for qemu-user: what an operation of a guest takes. */
#include <fenv.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

#define TURNS 4000000
static double all64[1024];
static float all32[1024];
#ifdef QUAD
static QUAD all128[1024];
#endif

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1e9 + t.tv_nsec;
}

/* EMPTY is the loop without the operations: it is taken away. */
#define TIME(NAME, T, ALL, EXPRESSION) { \
    T a = ALL[0]; \
    volatile T keep; \
    double from = now(); \
    for (int n = 0; n < TURNS; n++) { T b = ALL[n & 1023], c = ALL[(n + 1) & 1023]; __asm__ volatile("" : : "m"(ALL)); (void)b, (void)c; a = EXPRESSION; if (CLEAN) feclearexcept(FE_ALL_EXCEPT); } \
    double each = (now() - from) / TURNS; \
    keep = a; (void)keep; \
    printf("%s %.2f\n", NAME, each); }
#define EACH(BITS, T, ALL, ROOT, FUSED) \
    TIME("empty" BITS, T, ALL, b) \
    TIME("add" BITS, T, ALL, (a + b) - c) TIME("mul" BITS, T, ALL, a * b / b) TIME("sqrt" BITS, T, ALL, ROOT(a * b)) TIME("fma" BITS, T, ALL, FUSED(c, b, a) - c * b)

int main(void) {
    uint64_t seed = 1;
    for (int n = 0; n < 1024; n++) {
        seed = seed * 6364136223846793005 + 1442695040888963407;
        uint64_t bits = seed >> 12 | (uint64_t)0x3FF << 52;
        memcpy(&all64[n], &bits, 8);
        all32[n] = all64[n];
#ifdef QUAD
        all128[n] = all64[n];
#endif
    }
#define CLEAN 0
    EACH("32", float, all32, __builtin_sqrtf, __builtin_fmaf)
    EACH("64", double, all64, __builtin_sqrt, __builtin_fma)
    fesetround(FE_UPWARD);
    EACH("64-up", double, all64, __builtin_sqrt, __builtin_fma)
    fesetround(FE_TONEAREST);
#ifdef QUAD
    TIME("empty128", QUAD, all128, b) TIME("add128", QUAD, all128, (a + b) - c) TIME("mul128", QUAD, all128, a * b / b)
#endif
    return 0;
}
