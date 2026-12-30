#ifdef __x86_64__
static void ATTR_CLMUL_ACCEL fast_pmull_q(void *vd, void *vn, void *vm, bool hi)
{
    __m128i n = _mm_loadu_si128(vn), m = _mm_loadu_si128(vm);

    _mm_storeu_si128(vd, hi ? _mm_clmulepi64_si128(n, m, 0x11)
                            : _mm_clmulepi64_si128(n, m, 0x00));
}
#endif

