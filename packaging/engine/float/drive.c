/* Joins Berkeley TestFloat 3 (its cases and its comparison) and SoftFloat 3 (the right answer) to our floating point.
 *
 *   drive OPERATION KIND ROUND AFTER DIGITS EXACT LEVEL SEED SECONDS
 *
 * KIND: 0 SSE, 1 x87, 2 ARM, 3 ARM with its default NaN, 4 RISC-V, the one that SoftFloat was built for. ROUND and AFTER: the numbers of SoftFloat.
 * It writes how many cases it did, and ends with 1 if one was not as it should. After SECONDS it stops where it is; without OPERATION it lists them. */
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <signal.h>
#include <unistd.h>
#include "platform.h"
#include "fail.h"
#include "softfloat.h"
#include "functions.h"
#include "genCases.h"
#include "verCases.h"
#include "testLoops.h"

void ours_begin(uint32_t kind, uint32_t round, uint32_t after, uint32_t digits);
uint32_t ours_flags(void);
uint64_t ours(uint32_t what, uint32_t from, uint32_t to, const void *a, const void *b, const void *c, void *z, uint32_t round, uint32_t exact);
void ours_from(uint32_t is_signed, uint64_t from, uint32_t to, void *z);

enum { ADD, SUB, MUL, DIV, REM, SQRT, MULADD, ROUND, CONVERT, EQ = 10, LE, LT, EQ_SIGNALING, LE_QUIET, LT_QUIET, TO_UI = 20, TO_I };
/* What an operation depends on. */
enum { R = 1, T = 2, P = 4, G = 8, THREE = 16 };

static uint_fast8_t round_now;
static bool exact_now;

/* 16, 32 and 64 bits go by value; 80 and 128 by their place. */
#define V2(F, N, n, W) static F##_t our_##N##_##n(F##_t a, F##_t b) { F##_t z; ours(W, BITS_##N, 0, &a, &b, 0, &z, 0, 0); return z; } \
    static void do_##N##_##n(void) { test_abz_##N(N##_##n, our_##N##_##n); }
#define M2(F, N, n, W) static void our_##N##_##n(const F##_t *a, const F##_t *b, F##_t *z) { ours(W, BITS_##N, 0, a, b, 0, z, 0, 0); } \
    static void do_##N##_##n(void) { test_abz_##N(N##M_##n, our_##N##_##n); }
#define VC(F, N, n, W) static bool our_##N##_##n(F##_t a, F##_t b) { return ours(W, BITS_##N, 0, &a, &b, 0, 0, 0, 0); } \
    static void do_##N##_##n(void) { test_ab_##N##_z_bool(N##_##n, our_##N##_##n); }
#define MC(F, N, n, W) static bool our_##N##_##n(const F##_t *a, const F##_t *b) { return ours(W, BITS_##N, 0, a, b, 0, 0, 0, 0); } \
    static void do_##N##_##n(void) { test_ab_##N##_z_bool(N##M_##n, our_##N##_##n); }
#define VI(F, N, t, C, W, B) static C our_##N##_to_##t(F##_t a, uint_fast8_t r, bool e) { return (C)ours(W, BITS_##N, B, &a, 0, 0, 0, r, e); } \
    static void do_##N##_to_##t(void) { test_a_##N##_z_##t##_rx(N##_to_##t, our_##N##_to_##t, round_now, exact_now); }
#define MI(F, N, t, C, W, B) static C our_##N##_to_##t(const F##_t *a, uint_fast8_t r, bool e) { return (C)ours(W, BITS_##N, B, a, 0, 0, 0, r, e); } \
    static void do_##N##_to_##t(void) { test_a_##N##_z_##t##_rx(N##M_to_##t, our_##N##_to_##t, round_now, exact_now); }
#define VF(F, N, t, C, G) static F##_t our_##t##_to_##N(C a) { F##_t z; ours_from(G, a, BITS_##N, &z); return z; } \
    static void do_##t##_to_##N(void) { test_a_##t##_z_##N(t##_to_##N, our_##t##_to_##N); }
#define MF(F, N, t, C, G) static void our_##t##_to_##N(C a, F##_t *z) { ours_from(G, a, BITS_##N, z); } \
    static void do_##t##_to_##N(void) { test_a_##t##_z_##N(t##_to_##N##M, our_##t##_to_##N); }
#define V1(F, N) static F##_t our_##N##_sqrt(F##_t a) { F##_t z; ours(SQRT, BITS_##N, 0, &a, 0, 0, &z, 0, 0); return z; } \
    static void do_##N##_sqrt(void) { test_az_##N(N##_sqrt, our_##N##_sqrt); } \
    static F##_t our_##N##_roundToInt(F##_t a, uint_fast8_t r, bool e) { F##_t z; ours(ROUND, BITS_##N, 0, &a, 0, 0, &z, r, e); return z; } \
    static void do_##N##_roundToInt(void) { test_az_##N##_rx(N##_roundToInt, our_##N##_roundToInt, round_now, exact_now); }
#define M1(F, N) static void our_##N##_sqrt(const F##_t *a, F##_t *z) { ours(SQRT, BITS_##N, 0, a, 0, 0, z, 0, 0); } \
    static void do_##N##_sqrt(void) { test_az_##N(N##M_sqrt, our_##N##_sqrt); } \
    static void our_##N##_roundToInt(const F##_t *a, uint_fast8_t r, bool e, F##_t *z) { ours(ROUND, BITS_##N, 0, a, 0, 0, z, r, e); } \
    static void do_##N##_roundToInt(void) { test_az_##N##_rx(N##M_roundToInt, our_##N##_roundToInt, round_now, exact_now); }
#define V3(F, N) static F##_t our_##N##_mulAdd(F##_t a, F##_t b, F##_t c) { F##_t z; ours(MULADD, BITS_##N, 0, &a, &b, &c, &z, 0, 0); return z; } \
    static void do_##N##_mulAdd(void) { test_abcz_##N(N##_mulAdd, our_##N##_mulAdd); }
#define CONVERT_VV(F, N, H, O) static H##_t our_##N##_to_##O(F##_t a) { H##_t z; ours(CONVERT, BITS_##N, BITS_##O, &a, 0, 0, &z, 0, 0); return z; } \
    static void do_##N##_to_##O(void) { test_a_##N##_z_##O(N##_to_##O, our_##N##_to_##O); }
#define CONVERT_VM(F, N, H, O) static void our_##N##_to_##O(F##_t a, H##_t *z) { ours(CONVERT, BITS_##N, BITS_##O, &a, 0, 0, z, 0, 0); } \
    static void do_##N##_to_##O(void) { test_a_##N##_z_##O(N##_to_##O##M, our_##N##_to_##O); }
#define CONVERT_MV(F, N, H, O) static H##_t our_##N##_to_##O(const F##_t *a) { H##_t z; ours(CONVERT, BITS_##N, BITS_##O, a, 0, 0, &z, 0, 0); return z; } \
    static void do_##N##_to_##O(void) { test_a_##N##_z_##O(N##M_to_##O, our_##N##_to_##O); }
#define CONVERT_MM(F, N, H, O) static void our_##N##_to_##O(const F##_t *a, H##_t *z) { ours(CONVERT, BITS_##N, BITS_##O, a, 0, 0, z, 0, 0); } \
    static void do_##N##_to_##O(void) { test_a_##N##_z_##O(N##M_to_##O##M, our_##N##_to_##O); }

#define BITS_f16 16
#define BITS_f32 32
#define BITS_f64 64
#define BITS_bf16 17 /* its name here */
#define BITS_extF80 80
#define BITS_f128 128

#define EACH_OF(X, F, N) X(F, N, add, ADD) X(F, N, sub, SUB) X(F, N, mul, MUL) X(F, N, div, DIV) X(F, N, rem, REM)
#define EACH_COMPARED(X, F, N) X(F, N, eq, EQ) X(F, N, le, LE) X(F, N, lt, LT) X(F, N, eq_signaling, EQ_SIGNALING) X(F, N, le_quiet, LE_QUIET) X(F, N, lt_quiet, LT_QUIET)
#define EACH_WHOLE(X, F, N) X(F, N, ui32, uint_fast32_t, TO_UI, 32) X(F, N, ui64, uint_fast64_t, TO_UI, 64) X(F, N, i32, int_fast32_t, TO_I, 32) X(F, N, i64, int_fast64_t, TO_I, 64)
#define EACH_FROM(X, F, N) X(F, N, ui32, uint32_t, 0) X(F, N, ui64, uint64_t, 0) X(F, N, i32, int32_t, 1) X(F, N, i64, int64_t, 1)

EACH_OF(V2, float16, f16) EACH_OF(V2, float32, f32) EACH_OF(V2, float64, f64) EACH_OF(M2, extFloat80, extF80) EACH_OF(M2, float128, f128)
EACH_COMPARED(VC, float16, f16) EACH_COMPARED(VC, float32, f32) EACH_COMPARED(VC, float64, f64) EACH_COMPARED(MC, extFloat80, extF80) EACH_COMPARED(MC, float128, f128)
EACH_WHOLE(VI, float16, f16) EACH_WHOLE(VI, float32, f32) EACH_WHOLE(VI, float64, f64) EACH_WHOLE(MI, extFloat80, extF80) EACH_WHOLE(MI, float128, f128)
EACH_FROM(VF, float16, f16) EACH_FROM(VF, float32, f32) EACH_FROM(VF, float64, f64) EACH_FROM(MF, extFloat80, extF80) EACH_FROM(MF, float128, f128)
#ifndef NO_BFLOAT16
V2(bfloat16, bf16, add, ADD) V2(bfloat16, bf16, sub, SUB) V2(bfloat16, bf16, mul, MUL) V2(bfloat16, bf16, div, DIV)
VC(bfloat16, bf16, eq, EQ) VC(bfloat16, bf16, le, LE) VC(bfloat16, bf16, lt, LT)
VI(bfloat16, bf16, ui32, uint_fast32_t, TO_UI, 32) VI(bfloat16, bf16, i32, int_fast32_t, TO_I, 32) VF(bfloat16, bf16, ui32, uint32_t, 0) VF(bfloat16, bf16, i32, int32_t, 1)
static bfloat16_t our_bf16_sqrt(bfloat16_t a) { bfloat16_t z; ours(SQRT, BITS_bf16, 0, &a, 0, 0, &z, 0, 0); return z; }
static void do_bf16_sqrt(void) { test_az_bf16(bf16_sqrt, our_bf16_sqrt); }
CONVERT_VV(bfloat16, bf16, float32, f32) CONVERT_VV(bfloat16, bf16, float64, f64) CONVERT_VV(float32, f32, bfloat16, bf16) CONVERT_VV(float64, f64, bfloat16, bf16)
V3(bfloat16, bf16)
#endif
V1(float16, f16) V1(float32, f32) V1(float64, f64) M1(extFloat80, extF80) M1(float128, f128)
V3(float16, f16) V3(float32, f32) V3(float64, f64)
static void our_f128_mulAdd(const float128_t *a, const float128_t *b, const float128_t *c, float128_t *z) { ours(MULADD, 128, 0, a, b, c, z, 0, 0); }
static void do_f128_mulAdd(void) { test_abcz_f128(f128M_mulAdd, our_f128_mulAdd); }
CONVERT_VV(float16, f16, float32, f32) CONVERT_VV(float16, f16, float64, f64) CONVERT_VM(float16, f16, extFloat80, extF80) CONVERT_VM(float16, f16, float128, f128)
CONVERT_VV(float32, f32, float16, f16) CONVERT_VV(float32, f32, float64, f64) CONVERT_VM(float32, f32, extFloat80, extF80) CONVERT_VM(float32, f32, float128, f128)
CONVERT_VV(float64, f64, float16, f16) CONVERT_VV(float64, f64, float32, f32) CONVERT_VM(float64, f64, extFloat80, extF80) CONVERT_VM(float64, f64, float128, f128)
CONVERT_MV(extFloat80, extF80, float16, f16) CONVERT_MV(extFloat80, extF80, float32, f32) CONVERT_MV(extFloat80, extF80, float64, f64) CONVERT_MM(extFloat80, extF80, float128, f128)
CONVERT_MV(float128, f128, float16, f16) CONVERT_MV(float128, f128, float32, f32) CONVERT_MV(float128, f128, float64, f64) CONVERT_MM(float128, f128, extFloat80, extF80)

#define L(n, d) { #n, do_##n, d },
#define LIST(N, p) L(N##_add, R|T|p) L(N##_sub, R|T|p) L(N##_mul, R|T|p) L(N##_div, R|T|p) L(N##_rem, 0) L(N##_sqrt, R|p) L(N##_roundToInt, G) \
    L(N##_eq, 0) L(N##_le, 0) L(N##_lt, 0) L(N##_eq_signaling, 0) L(N##_le_quiet, 0) L(N##_lt_quiet, 0) \
    L(N##_to_ui32, G) L(N##_to_ui64, G) L(N##_to_i32, G) L(N##_to_i64, G) L(ui32_to_##N, R) L(ui64_to_##N, R) L(i32_to_##N, R) L(i64_to_##N, R)
static const struct { const char *name; void (*run)(void); int depends; } all[] = {
    LIST(f16, 0) LIST(f32, 0) LIST(f64, 0) LIST(extF80, P) LIST(f128, 0)
#ifndef NO_BFLOAT16
    L(bf16_add, R|T) L(bf16_sub, R|T) L(bf16_mul, R|T) L(bf16_div, R|T) L(bf16_sqrt, R) L(bf16_mulAdd, R|T|THREE) L(bf16_eq, 0) L(bf16_le, 0) L(bf16_lt, 0)
    L(bf16_to_ui32, G) L(bf16_to_i32, G) L(ui32_to_bf16, R) L(i32_to_bf16, R) L(bf16_to_f32, 0) L(bf16_to_f64, 0) L(f32_to_bf16, R|T) L(f64_to_bf16, R|T)
#endif
    L(f16_mulAdd, R|T|THREE) L(f32_mulAdd, R|T|THREE) L(f64_mulAdd, R|T|THREE) L(f128_mulAdd, R|T|THREE)
    L(f16_to_f32, 0) L(f16_to_f64, 0) L(f16_to_extF80, 0) L(f16_to_f128, 0) L(f32_to_f16, R|T) L(f32_to_f64, 0) L(f32_to_extF80, 0) L(f32_to_f128, 0)
    L(f64_to_f16, R|T) L(f64_to_f32, R|T) L(f64_to_extF80, 0) L(f64_to_f128, 0) L(extF80_to_f16, R|T) L(extF80_to_f32, R|T) L(extF80_to_f64, R|T) L(extF80_to_f128, 0)
    L(f128_to_f16, R|T) L(f128_to_f32, R|T) L(f128_to_f64, R|T) L(f128_to_extF80, R|T)
};

static uint_fast8_t our_flags(void) { return ours_flags(); }
static void enough(int signal) { (void)signal; verCases_stop = true; }

int main(int argc, char **argv) {
    fail_programName = "drive";
    if (argc < 2) {
        for (size_t i = 0; i < sizeof all / sizeof *all; i++) {
            int d = all[i].depends;
            printf("%s%s%s%s%s%s\n", all[i].name, d & R ? " round" : "", d & T ? " tiny" : "", d & P ? " digits" : "", d & G ? " given" : "", d & THREE ? " three" : "");
        }
        return 0;
    }
    if (argc != 10) fail("OPERATION KIND ROUND AFTER DIGITS EXACT LEVEL SEED SECONDS");
    int n[8];
    for (int i = 0; i < 8; i++) n[i] = atoi(argv[i + 2]);
    ours_begin(n[0], n[1], n[2], n[3]);
    softfloat_roundingMode = round_now = n[1];
    softfloat_detectTininess = n[2];
    extF80_roundingPrecision = n[3];
    exact_now = n[4];
    genCases_setLevel(n[5]);
    srand(n[6]);
    testLoops_trueFlagsPtr = &softfloat_exceptionFlags;
    testLoops_subjFlagsFunction = our_flags;
    verCases_functionNamePtr = argv[1];
    verCases_maxErrorCount = 20;
    /* With three numbers, SoftFloat chooses the NaN in an order that no processor has, but where only one can come out. */
    verCases_checkNaNs = !strstr(argv[1], "mulAdd") || n[0] >= 3;
    verCases_checkInvInts = true;
    signal(SIGALRM, enough);
    alarm(n[7]);
    for (size_t i = 0; i < sizeof all / sizeof *all; i++)
        if (!strcmp(all[i].name, argv[1])) {
            all[i].run();
            verCases_exitWithStatus();
        }
    fail("there is no %s", argv[1]);
}
