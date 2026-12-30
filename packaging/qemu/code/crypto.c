/*
 * One instruction of the node, or a few, for each one of ARM. The registers
 * have 16 bytes unless there is SVE, which goes the general way.
 */
#ifdef __x86_64__
#include "host/cpuinfo.h"
#include <immintrin.h>

#define FAST_AES(desc)  (HAVE_AES_ACCEL && simd_maxsz(desc) == 16)
#define FAST_SHA(desc)  (likely(cpuinfo & CPUINFO_SHA) && \
                         simd_maxsz(desc) == 16)
#define ATTR_SHA        __attribute__((target("sha,sse4.1,ssse3")))
#define GET(p)          _mm_loadu_si128((const __m128i *)(p))
#define PUT(p, x)       _mm_storeu_si128((__m128i *)(p), x)

static void ATTR_AES_ACCEL fast_aese(void *vd, void *vn, void *vm)
{
    PUT(vd, _mm_aesenclast_si128(_mm_xor_si128(GET(vn), GET(vm)),
                                 _mm_setzero_si128()));
}

static void ATTR_AES_ACCEL fast_aesd(void *vd, void *vn, void *vm)
{
    PUT(vd, _mm_aesdeclast_si128(_mm_xor_si128(GET(vn), GET(vm)),
                                 _mm_setzero_si128()));
}

static void ATTR_AES_ACCEL fast_aesmc(void *vd, void *vm)
{
    __m128i z = _mm_setzero_si128();

    PUT(vd, _mm_aesenc_si128(_mm_aesdeclast_si128(GET(vm), z), z));
}

static void ATTR_AES_ACCEL fast_aesimc(void *vd, void *vm)
{
    PUT(vd, _mm_aesimc_si128(GET(vm)));
}

/*
 * Four rounds. ARM keeps a b c d and e f g h, from the lowest word up; the
 * node wants f e b a and h g d c.
 */
static inline void ATTR_SHA sha256_rounds(__m128i abcd, __m128i efgh,
                                          __m128i wk, __m128 *x, __m128 *y)
{
    __m128 p = _mm_castsi128_ps(abcd), q = _mm_castsi128_ps(efgh);
    __m128i feba = _mm_castps_si128(
        _mm_shuffle_ps(q, p, _MM_SHUFFLE(0, 1, 0, 1)));
    __m128i hgdc = _mm_castps_si128(
        _mm_shuffle_ps(q, p, _MM_SHUFFLE(2, 3, 2, 3)));

    hgdc = _mm_sha256rnds2_epu32(hgdc, feba, wk);
    feba = _mm_sha256rnds2_epu32(feba, hgdc, _mm_unpackhi_epi64(wk, wk));
    *x = _mm_castsi128_ps(feba);
    *y = _mm_castsi128_ps(hgdc);
}

static void ATTR_SHA fast_sha256h(void *vd, void *vn, void *vm)
{
    __m128 x, y;

    sha256_rounds(GET(vd), GET(vn), GET(vm), &x, &y);
    PUT(vd, _mm_castps_si128(_mm_shuffle_ps(x, y, _MM_SHUFFLE(2, 3, 2, 3))));
}

static void ATTR_SHA fast_sha256h2(void *vd, void *vn, void *vm)
{
    __m128 x, y;

    sha256_rounds(GET(vn), GET(vd), GET(vm), &x, &y);
    PUT(vd, _mm_castps_si128(_mm_shuffle_ps(x, y, _MM_SHUFFLE(0, 1, 0, 1))));
}

static void ATTR_SHA fast_sha256su0(void *vd, void *vm)
{
    PUT(vd, _mm_sha256msg1_epu32(GET(vd), GET(vm)));
}

static void ATTR_SHA fast_sha256su1(void *vd, void *vn, void *vm)
{
    __m128i m = GET(vm);
    __m128i t = _mm_add_epi32(GET(vd), _mm_alignr_epi8(m, GET(vn), 4));

    PUT(vd, _mm_sha256msg2_epu32(t, m));
}

#undef GET
#undef PUT
#else
#define FAST_AES(desc)  false
#define FAST_SHA(desc)  false
#define fast_aese(d, n, m)      g_assert_not_reached()
#define fast_aesd(d, n, m)      g_assert_not_reached()
#define fast_aesmc(d, m)        g_assert_not_reached()
#define fast_aesimc(d, m)       g_assert_not_reached()
#define fast_sha256h(d, n, m)   g_assert_not_reached()
#define fast_sha256h2(d, n, m)  g_assert_not_reached()
#define fast_sha256su0(d, m)    g_assert_not_reached()
#define fast_sha256su1(d, n, m) g_assert_not_reached()
#endif

