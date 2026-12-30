/* Proves that ARM instructions give the same results in two builds of QEMU, or in QEMU and in a real
   processor: the same inputs in all of them, and a sum of all that each instruction leaves.

     exact               one line for each instruction: E NUMBER SUM SUM ... | INSTRUCTION, a sum for each mode
     exact NUMBER MODE   each case of one of them: C CASE inputs > v0 x4 nzcv fpsr

   A mode is a FPCR and a FPSR to start with: how it rounds, FZ, DN, and for half precision FZ16 and AHP.
   FPSR starts empty or with "inexact" there, since QEMU goes different ways. Build it with exact.S. */
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct test { const char *name; void (*run)(const void *in, void *out, uint64_t fpsr); uint64_t w; };
extern struct test __start_tests[], __stop_tests[];

#define CASES 4096
#define MODES 38
union in { uint8_t b[64]; uint64_t d[8]; };
static union in cases[5][CASES] __attribute__((aligned(16)));

static uint64_t state = 0x9e3779b97f4a7c15;
static uint64_t next(void) { state ^= state << 13; state ^= state >> 7; state ^= state << 17; return state * 0x2545f4914f6cdd1d; }

/* Built from the shape of the format, so that the three widths have the same ones. */
static uint64_t special(int w, int k) {
    int m = w == 8 ? 52 : w == 4 ? 23 : 10, bits = w * 8;
    uint64_t one = 1, sign = one << (bits - 1), inf = ((one << (bits - 1 - m)) - 1) << m, ulp = 1, min = one << m;
    uint64_t bias = (one << (bits - 2 - m)) - 1, unit = bias << m, half = one << (m - 1);
    const uint64_t v[16] = {
        0, ulp, min - 1, min, min + 1, unit, unit + 1, unit - 1, unit + min + half /* 3 */, unit - min /* 0.5 */,
        inf - 1, inf, inf + half + 5 /* quiet */, inf + 3 /* signalling */,
        (bias + bits / 2 - 1) << m /* near the ends of integers */, (bias + m) << m | 1,
    };
    return v[k & 15] | (k & 16 ? sign : 0);
}

/* Three numbers whose product is near the sum: there are the roundings, the cancellations and the small ones. */
static void related(int w, uint64_t v[3]) {
    int m = w == 8 ? 52 : w == 4 ? 23 : 10, bits = w * 8;
    int64_t top = (1ll << (bits - 1 - m)) - 1, bias = top >> 1, e[3];
    uint64_t r = next(), mask = (1ull << m) - 1;
    int64_t base[4] = { bias, bias / 2, bias + bias / 2, 2 };
    e[0] = base[r & 3] + (int64_t)(r >> 8 & 7) - 4;
    e[1] = ((r & 3) == 3 ? bias : base[r & 3]) + (int64_t)(r >> 12 & 7) - 4;
    e[2] = e[0] + e[1] - bias + ((r >> 16 & 1) ? (int64_t)(r >> 17 & 3) - 1 : (int64_t)(r >> 17 & 63) - 32);
    for (int i = 0; i < 3; i++) {
        uint64_t f = next(), s = next();
        f = (s & 7) == 0 ? 0 : (s & 7) == 1 ? mask : (s & 7) < 4 ? f & (3ull << (m - 2)) : (s & 7) == 4 ? f & 3 : f;
        e[i] = e[i] < 0 ? 0 : e[i] > top ? top : e[i];
        v[i] = (f & mask) | (uint64_t)e[i] << m | (s >> 9 & 1) << (bits - 1);
    }
}

static uint64_t whole(void) {
    static const uint64_t v[] = { 0, 1, -1, INT64_MAX, INT64_MIN, INT32_MAX, 1ull << 31, UINT32_MAX, (1ull << 24) + 1, (1ull << 53) + 1,
                                  (1ull << 54) - 1, 0x7fffffff80000000, 0xffffffff00000001, 0x7fffffffffffff00, 2049, 0x8000800080008000 };
    uint64_t r = next();
    return r & 3 ? next() >> (r >> 8 & 63) ^ (r >> 20 & 1 ? -1ull : 0) : v[r >> 8 & 15];
}

static void prepare(void) {
    for (int t = 0; t < 5; t++) for (int i = 0; i < CASES; i++) {
        union in *c = &cases[t][i];
        int w = (int[]){ 0, 1, 2, 4, 8 }[t];
        if (w < 2) { for (int k = 0; k < 8; k++) c->d[k] = w ? whole() : next(); continue; }
        for (int lane = 0; lane < 16 / w; lane++) {
            uint64_t v[4], r = next();
            related(w, v + 1); /* v1 by v2, and v3 or v0 */
            v[0] = v[3];
            if (!lane && i < 1024) { v[1] = special(w, i); v[2] = special(w, i / 32); v[0] = v[3] = special(w, i * 7 + i / 32 * 5); }
            else for (int k = 0; k < 4; k++, r >>= 8) if ((r & 7) == 0) v[k] = special(w, r >> 3); else if ((r & 7) == 1) v[k] = next();
            r = next();
            if (i >= 1024 && (r & 7) == 0) { /* Where the integers end, for the conversions. */
                int m = w == 8 ? 52 : w == 4 ? 23 : 10, at = (int[]){ 15, 16, 31, 32, 63, 64, 0, 1 }[r >> 3 & 7] - (int)(r >> 6 & 1);
                uint64_t bias = (1ull << (w * 8 - 2 - m)) - 1, f = next() & ((1ull << m) - 1);
                if (at <= (int)bias) v[1] = (r >> 7 & 1 ? f : r >> 8 & 1 ? 0 : (1ull << m) - 1) | (bias + at) << m | (r >> 9 & 1) << (w * 8 - 1);
            }
            for (int k = 0; k < 4; k++) memcpy(c->b + 16 * k + w * lane, &v[k], w);
        }
    }
}

static sigjmp_buf back;
static void absent(int s) { (void)s; siglongjmp(back, 1); }

int main(int argc, char **argv) {
    int n = __stop_tests - __start_tests, only = argc > 2 ? atoi(argv[1]) : -1, mode = argc > 2 ? atoi(argv[2]) : -1;
    signal(SIGILL, absent);
    prepare();
    for (int i = 0; i < n; i++) {
        const struct test *t = &__start_tests[i];
        if (only >= 0 && i != only) continue;
        uint64_t w = t->w > 8 ? t->w - 8 : t->w;
        const union in *in = cases[w == 8 ? 4 : w == 4 ? 3 : w];
        if (only < 0) printf("E %d", i);
        /* A processor without the instruction says so, and goes on with the next. */
        if (sigsetjmp(back, 1)) { __asm__ volatile("msr fpcr, xzr"); printf(" absent | %s\n", t->name); continue; }
        for (int m = 0; m < MODES; m++) {
            int f = m / 2;
            uint64_t fpcr = f < 16 ? (uint64_t)f << 22 : f == 16 ? 1 << 19 : f == 17 ? 3 << 19 | 1 << 25 : 1 << 26, sum = 0xcbf29ce484222325;
            if (only >= 0 && m != mode) continue;
            if (!w && m > 1) break;                          /* The modes say nothing to them. */
            if (f >= 16 && t->w != 2 && t->w < 9) break;
            for (int c = 0; c < CASES; c++) {
                uint64_t out[16] __attribute__((aligned(16))) = { 0 };
                __asm__ volatile("msr fpcr, %0" :: "r"(fpcr));
                t->run(&in[c], out, m & 1 ? 0x10 : 0);
                __asm__ volatile("msr fpcr, xzr");
                for (int k = 0; k < 5; k++) { sum = (sum ^ out[k]) * 0x100000001b3; sum ^= sum >> 29; }
                if (only >= 0) {
                    printf("C %d", c);
                    for (int k = 0; k < 8; k += 2) printf(" %016lx:%016lx", in[c].d[k + 1], in[c].d[k]);
                    printf(" > %016lx:%016lx %lx %lx %lx\n", out[1], out[0], out[2], out[3] >> 28, out[4]);
                }
            }
            if (only < 0) printf(" %08x", (uint32_t)(sum ^ sum >> 32));
        }
        if (only < 0) printf(" | %s\n", t->name);
    }
    puts("EXACT");
    return 0;
}
