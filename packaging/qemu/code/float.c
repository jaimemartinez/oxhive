/*
 * Several numbers at once in the processor of the node, with the conditions
 * of float64_gen2 and float64_muladd for all of them: rounding to nearest,
 * "inexact" already there, each operand zero or normal, and a result above
 * the smallest normal and not infinite, so that there is no flag to raise.
 * Else nothing is written, and each number goes the usual way.
 */
#ifdef __x86_64__
#include "host/cpuinfo.h"
#include <immintrin.h>
#include <float.h>

#define ATTR_VFP __attribute__((target("avx,fma")))

static inline bool fast_vfp(float_status *s, uint32_t desc)
{
    return (cpuinfo & CPUINFO_FMA) &&
           simd_oprsz(desc) == 16 && simd_maxsz(desc) == 16 &&
           s->float_rounding_mode == float_round_nearest_even &&
           (s->float_exception_flags & float_flag_inexact);
}

/* An infinity passes here, but not in what comes out of it. */
#define VFP_CHECKS(S, V, MIN)                                                \
static inline V ATTR_VFP vfp_in_##S(V x)                                     \
{                                                                            \
    V a = _mm_andnot_p##S(_mm_set1_p##S(-0.0), x);                           \
    return _mm_or_p##S(_mm_cmp_p##S(a, _mm_set1_p##S(MIN), _CMP_GE_OQ),      \
                       _mm_cmp_p##S(a, _mm_setzero_p##S(), _CMP_EQ_OQ));     \
}                                                                            \
static inline bool ATTR_VFP vfp_out_##S(void *vd, V r, V ok)                 \
{                                                                            \
    V a = _mm_andnot_p##S(_mm_set1_p##S(-0.0), r);                           \
    ok = _mm_and_p##S(ok, _mm_cmp_p##S(a, _mm_set1_p##S(MIN), _CMP_GT_OQ));  \
    ok = _mm_and_p##S(ok, _mm_cmp_p##S(a, _mm_set1_p##S(__builtin_inff()),           \
                                       _CMP_LT_OQ));                         \
    if (unlikely(_mm_movemask_p##S(ok) != (16 / sizeof(r[0]) == 2 ? 3 : 15))) { \
        return false;                                                        \
    }                                                                        \
    _mm_storeu_p##S(vd, r);                                                  \
    return true;                                                             \
}
VFP_CHECKS(d, __m128d, DBL_MIN)
VFP_CHECKS(s, __m128, FLT_MIN)

#define VFP_2(NAME, OP, S, V)                                                \
static bool ATTR_VFP fast_##NAME(void *vd, void *vn, void *vm)               \
{                                                                            \
    V n = _mm_loadu_p##S(vn), m = _mm_loadu_p##S(vm);                        \
    return vfp_out_##S(vd, _mm_##OP##_p##S(n, m),                            \
                       _mm_and_p##S(vfp_in_##S(n), vfp_in_##S(m)));          \
}
VFP_2(gvec_fadd_d, add, d, __m128d)
VFP_2(gvec_fsub_d, sub, d, __m128d)
VFP_2(gvec_fmul_d, mul, d, __m128d)
VFP_2(gvec_fadd_s, add, s, __m128)
VFP_2(gvec_fsub_s, sub, s, __m128)
VFP_2(gvec_fmul_s, mul, s, __m128)

#define VFP_3(NAME, OP, S, V)                                                \
static bool ATTR_VFP fast_##NAME(void *vd, void *vn, void *vm)               \
{                                                                            \
    V d = _mm_loadu_p##S(vd), n = _mm_loadu_p##S(vn);                        \
    V m = _mm_loadu_p##S(vm);                                                \
    V ok = _mm_and_p##S(vfp_in_##S(n), vfp_in_##S(m));                       \
    return vfp_out_##S(vd, _mm_##OP##_p##S(n, m, d),                         \
                       _mm_and_p##S(ok, vfp_in_##S(d)));                     \
}
VFP_3(gvec_vfma_d, fmadd, d, __m128d)
VFP_3(gvec_vfms_d, fnmadd, d, __m128d)
VFP_3(gvec_vfma_s, fmadd, s, __m128)
VFP_3(gvec_vfms_s, fnmadd, s, __m128)

#define FAST_VFP(NAME, vd, vn, vm, stat, desc) \
    (fast_vfp(stat, desc) && fast_##NAME(vd, vn, vm))
#else
#define FAST_VFP(NAME, vd, vn, vm, stat, desc) false
#endif

#define DO_3OP_FAST(NAME, FUNC, TYPE)                                        \
void HELPER(NAME)(void *vd, void *vn, void *vm,                              \
                  float_status *stat, uint32_t desc)                         \
{                                                                            \
    intptr_t i, oprsz = simd_oprsz(desc);                                    \
    TYPE *d = vd, *n = vn, *m = vm;                                          \
    if (FAST_VFP(NAME, vd, vn, vm, stat, desc)) {                            \
        return;                                                              \
    }                                                                        \
    for (i = 0; i < oprsz / sizeof(TYPE); i++) {                             \
        d[i] = FUNC(n[i], m[i], stat);                                       \
    }                                                                        \
    clear_tail(d, oprsz, simd_maxsz(desc));                                  \
}

#define DO_MULADD_FAST(NAME, FUNC, TYPE)                                     \
void HELPER(NAME)(void *vd, void *vn, void *vm,                              \
                  float_status *stat, uint32_t desc)                         \
{                                                                            \
    intptr_t i, oprsz = simd_oprsz(desc);                                    \
    TYPE *d = vd, *n = vn, *m = vm;                                          \
    if (FAST_VFP(NAME, vd, vn, vm, stat, desc)) {                            \
        return;                                                              \
    }                                                                        \
    for (i = 0; i < oprsz / sizeof(TYPE); i++) {                             \
        d[i] = FUNC(d[i], n[i], m[i], stat);                                 \
    }                                                                        \
    clear_tail(d, oprsz, simd_maxsz(desc));                                  \
}

