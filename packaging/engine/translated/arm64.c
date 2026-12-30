// Own
// Each instruction of ARM64 with many operands: a line with its name and the sum of what it gave, with its flags. Run by itself and translated, the lines have to be the same. With a name as argument, all that this one gave.
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef uint64_t u64;
typedef struct { u64 q[2]; } __attribute__((aligned(16))) vec;

static u64 seed = 88172645463325252ull;
static u64 rnd(void) { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; return seed; }
static const u64 edges[] = {0, 1, 2, 7, 8, 31, 32, 33, 63, 64, 0x7f, 0x80, 0xff, 0x7fff, 0x8000, 0xffff, 0x7fffffff, 0x80000000, 0xffffffff, 0x7fffffffffffffff, 0x8000000000000000, ~0ull, ~1ull};
static u64 some(void) { u64 r = rnd(); return r % 3 ? rnd() >> (r >> 8 & 63) : edges[(r >> 8) % (sizeof edges / 8)]; }
static const double points[] = {0.0, -0.0, 1.0, -1.0, 0.5, 1.5, 2.5, 1e300, -1e300, 1e-300, 1e-320, 1.0 / 0.0, -1.0 / 0.0, 3.0, 1e10, 2147483648.0, 9.3e18};
static const char *only;
static u64 sum;
static const char *name;
static void begin(const char *n) { name = n; sum = 0; }
static void add(u64 v) { sum = (sum ^ v) * 0x100000001b3ull; sum ^= sum >> 29; if (only && !strcmp(only, name)) printf("  %016lx\n", v); }
static void end(void) { if (!only) printf("%-40s %016lx\n", name, sum); }


/* TEXT uses x0, x1, x2, the flags and the memory at x3. */
#define G(TEXT) do { begin(TEXT); for (int i = 0; i < 300; i++) { \
	u64 a0 = some(), b0 = some(), c0 = some(), f = rnd() & 0xf0000000; u64 m[8] = {some(), some(), some(), some()}; \
	if (only && !strcmp(only, name)) printf("%d: %lx %lx %lx %lx [%lx %lx %lx]\n", i, a0, b0, c0, f, m[0], m[1], m[2]); \
	register u64 a asm("x0") = a0; register u64 b asm("x1") = b0; register u64 c asm("x2") = c0; register u64 *p asm("x3") = m + 1; \
	asm volatile("msr nzcv, %4\n" TEXT "\nmrs %4, nzcv" : "+r"(a), "+r"(b), "+r"(c), "+r"(p), "+r"(f) :: "memory", "cc", "x4", "x5", "x6", "x7", "x30"); \
	u64 z = p - m; u64 all[] = {a, b, c, z, f, m[0], m[1], m[2], m[3]}; for (int k = 0; k < 9; k++) add(all[k]); } end(); } while (0)
#define WX(OP, REST) do { G(OP " w0, w1" REST); G(OP " x0, x1" REST); } while (0)
#define TWO(OP) do { G(OP " w0, w1, w2"); G(OP " x0, x1, x2"); } while (0)
#define ARITH(OP) do { TWO(OP); G(OP " w0, w1, w2, lsl #3"); G(OP " x0, x1, x2, lsl #35"); G(OP " w0, w1, w2, lsr #7"); G(OP " x0, x1, x2, lsr #1"); G(OP " w0, w1, w2, asr #31"); G(OP " x0, x1, x2, asr #63"); } while (0)
#define ADDS(OP) do { ARITH(OP); WX(OP, ", #1"); WX(OP, ", #4095"); WX(OP, ", #5, lsl #12"); G(OP " x0, x1, w2, uxtb"); G(OP " x0, x1, w2, sxth #2"); G(OP " x0, x1, w2, uxtw #3"); G(OP " x0, x1, x2, sxtx #4"); G(OP " w0, w1, w2, sxtb #1"); G(OP " x0, xzr, x2"); G(OP " x0, x1, xzr"); } while (0)
#define LOGIC(OP) do { ARITH(OP); G(OP " w0, w1, w2, ror #9"); G(OP " x0, x1, x2, ror #40"); } while (0)
#define MASKS(OP) do { G(OP " w0, w1, #0xff"); G(OP " x0, x1, #0x7ffffffffffffffe"); G(OP " x0, x1, #0x5555555555555555"); G(OP " w0, w1, #0xf000000f"); } while (0)
#define CONDS(DO) DO("eq") DO("ne") DO("cs") DO("cc") DO("mi") DO("pl") DO("vs") DO("vc") DO("hi") DO("ls") DO("ge") DO("lt") DO("gt") DO("le")
#define COND(C) G("csel x0, x1, x2, " C); G("csinc w0, w1, w2, " C); G("csinv x0, x1, x2, " C); G("csneg w0, w1, w2, " C); G("cset x0, " C); G("csetm w0, " C); G("b." C " 1f\nadd x0, x0, #1\n1:"); G("cmp x0, x1\nb." C " 1f\nmvn x2, x2\n1:"); G("cmp w0, #7\ncset w1, " C); \
	G("cmn w0, w1\ncsel w2, w0, w1, " C); G("tst x0, x1\ncset x2, " C); G("ccmp x0, x1, #5, " C); G("ccmp w0, #3, #10, " C); G("ccmn w0, w1, #0, " C); G("ccmn x0, #30, #15, " C); G("adds x0, x0, x1\nadc x2, x2, xzr\nb." C " 1f\nneg x1, x1\n1:"); \
	V("fcsel d0, d1, d2, " C, 2); V("fcmp d0, d1\ncset x0, " C, 2); V("fcmpe s0, #0.0\nb." C " 1f\nmov x1, #9\n1:", 1); V("fcmp s0, s1\nb." C " 1f\nmov x1, #9\n1:", 1); V("fccmp s0, s1, #6, " C, 1); V("fccmpe d0, d1, #9, " C, 2);

/* TEXT uses v0 to v3, x0, x1 and the memory at x3. POINT: numbers with a point, of 16, 32 and 64 bits. */
#define V(TEXT, POINT) do { begin(TEXT); for (int i = 0; i < 300; i++) { \
	vec v[4]; u64 m[10]; for (int k = 0; k < 4; k++) fill(&v[k], POINT); for (int k = 0; k < 10; k++) m[k] = some(); u64 s = 0, f = rnd() & 0xf0000000, a0 = some(); \
	if (only && !strcmp(only, name)) printf("%d: %lx %lx, %lx %lx, %lx %lx, %lx\n", i, v[0].q[1], v[0].q[0], v[1].q[1], v[1].q[0], v[2].q[1], v[2].q[0], a0); \
	register u64 a asm("x0") = a0; register u64 b asm("x1") = i % 17; register u64 *p asm("x3") = m; \
	asm volatile("msr nzcv, %4\nmsr fpsr, xzr\nldp q0, q1, [%5]\nldp q2, q3, [%5, #32]\n" TEXT "\nstp q0, q1, [%5]\nstp q2, q3, [%5, #32]\nmrs %3, fpsr\nmrs %4, nzcv" : "+r"(a), "+r"(b), "+r"(p), "+r"(s), "+r"(f) : "r"(v) : "memory", "cc", "v0", "v1", "v2", "v3", "x4", "x5"); \
	u64 all[] = {a, b, s, f, p - m}; for (int k = 0; k < 4; k++) { add(v[k].q[0]); add(v[k].q[1]); } for (int k = 0; k < 5; k++) add(all[k]); for (int k = 0; k < 10; k++) add(m[k]); } end(); } while (0)
static u64 point64(void) { union { double d; u64 q; } u; u64 r = rnd(); if (r % 4 == 0) u.d = points[(r >> 8) % (sizeof points / 8)]; else if (r % 4 == 1) u.q = rnd(); else if (r % 64 == 2) u.q = 0x7ff0000000000001ull | rnd() << 52; else u.d = (double)(int64_t)rnd() / (double)(1ull << (r >> 8 & 63)); return u.q; }
static u64 point32(void) { union { float f; uint32_t w; } u; u64 r = rnd(); if (r % 4 == 0) u.f = (float)points[(r >> 8) % (sizeof points / 8)]; else if (r % 4 == 1) u.w = rnd(); else if (r % 64 == 2) u.w = 0x7f800001u | (uint32_t)rnd() << 22; else u.f = (float)(int64_t)rnd() / (float)(1ull << (r >> 8 & 63)); return u.w; }
/* Those where the two forms of 16 bits end, and what is next to them. */
static const double ends[] = {65504, 65519, 65520, 65536, 131008, 131023, 131024, 131040, 131072, 6.103515625e-05, 6.097555160522461e-05, 6.100535392761230e-05, 5.960464477539063e-08, 2.980232238769531e-08, 8.940696716308594e-08, 1e-9, 1e6, 2048.5, 1.00048828125, 1.0 / 0.0};
static u64 end64(void) { union { double d; u64 q; } u; u64 r = rnd(); if (r % 8 == 0) return point64(); u.d = ends[(r >> 8) % (sizeof ends / 8)]; u.q += (r >> 16) % 3; u.q -= (r >> 24) % 3; return u.q | (r >> 32 & 1) << 63; }
static u64 end32(void) { union { float f; uint32_t w; } u; u64 r = rnd(); if (r % 8 == 0) return point32(); u.f = (float)ends[(r >> 8) % (sizeof ends / 8)]; u.w += (r >> 16) % 3; u.w -= (r >> 24) % 3; return u.w | (r >> 32 & 1) << 31; }
static void fill(vec *v, int p) { for (int i = 0; i < 2; i++) v->q[i] = p == 5 ? end64() : p == 4 ? end32() | end32() << 32 : p == 2 ? point64() : p == 1 ? point32() | point32() << 32 : p == 3 ? rnd() : some(); }
#define B3(OP) V(OP " v0.16b, v1.16b, v2.16b", 0); V(OP " v0.8b, v1.8b, v2.8b", 0)
#define H3(OP) V(OP " v0.8h, v1.8h, v2.8h", 0); V(OP " v0.4h, v1.4h, v2.4h", 0)
#define S3(OP) V(OP " v0.4s, v1.4s, v2.4s", 0); V(OP " v0.2s, v1.2s, v2.2s", 0)
#define D3(OP) V(OP " v0.2d, v1.2d, v2.2d", 0)
#define BHS(OP) do { B3(OP); H3(OP); S3(OP); } while (0)
#define BHSD(OP) do { BHS(OP); D3(OP); } while (0)
#define B2(OP) V(OP " v0.16b, v1.16b", 0); V(OP " v0.8b, v1.8b", 0)
#define H2(OP) V(OP " v0.8h, v1.8h", 0); V(OP " v0.4h, v1.4h", 0)
#define S2(OP) V(OP " v0.4s, v1.4s", 0); V(OP " v0.2s, v1.2s", 0)
#define BHS1(OP) do { B2(OP); H2(OP); S2(OP); } while (0)
#define BHSD1(OP) do { BHS1(OP); V(OP " v0.2d, v1.2d", 0); } while (0)
#define LONG(OP) do { V(OP " v0.8h, v1.8b, v2.8b", 0); V(OP "2 v0.8h, v1.16b, v2.16b", 0); V(OP " v0.4s, v1.4h, v2.4h", 0); V(OP "2 v0.4s, v1.8h, v2.8h", 0); V(OP " v0.2d, v1.2s, v2.2s", 0); V(OP "2 v0.2d, v1.4s, v2.4s", 0); } while (0)
#define WIDE(OP) do { V(OP " v0.8h, v1.8h, v2.8b", 0); V(OP "2 v0.4s, v1.4s, v2.8h", 0); V(OP " v0.2d, v1.2d, v2.2s", 0); } while (0)
#define NARROW3(OP) do { V(OP " v0.8b, v1.8h, v2.8h", 0); V(OP "2 v0.8h, v1.4s, v2.4s", 0); V(OP " v0.2s, v1.2d, v2.2d", 0); } while (0)
#define NARROW(OP) do { V(OP " v0.8b, v1.8h", 0); V(OP "2 v0.16b, v1.8h", 0); V(OP " v0.4h, v1.4s", 0); V(OP "2 v0.4s, v1.2d", 0); } while (0)
#define RIGHT(OP) do { V(OP " v0.16b, v1.16b, #3", 0); V(OP " v0.8b, v1.8b, #8", 0); V(OP " v0.8h, v1.8h, #1", 0); V(OP " v0.4h, v1.4h, #16", 0); V(OP " v0.4s, v1.4s, #13", 0); V(OP " v0.2s, v1.2s, #32", 0); V(OP " v0.2d, v1.2d, #64", 0); V(OP " d0, d1, #7", 0); } while (0)
#define LEFT(OP) do { V(OP " v0.16b, v1.16b, #3", 0); V(OP " v0.8b, v1.8b, #0", 0); V(OP " v0.8h, v1.8h, #15", 0); V(OP " v0.4s, v1.4s, #13", 0); V(OP " v0.2d, v1.2d, #63", 0); V(OP " d0, d1, #7", 0); } while (0)
#define TOHALF(OP) do { V(OP " v0.8b, v1.8h, #3", 0); V(OP "2 v0.8h, v1.4s, #16", 0); V(OP " v0.2s, v1.2d, #1", 0); } while (0)
#define ONE4(OP) do { V(OP " b0, b1, b2", 0); V(OP " h0, h1, h2", 0); V(OP " s0, s1, s2", 0); V(OP " d0, d1, d2", 0); } while (0)
#define ACROSS(OP) do { V(OP " b0, v1.16b", 0); V(OP " b0, v1.8b", 0); V(OP " h0, v1.8h", 0); V(OP " s0, v1.4s", 0); } while (0)
#define P3(OP) do { V(OP " s0, s1, s2", 1); V(OP " d0, d1, d2", 2); V(OP " v0.4s, v1.4s, v2.4s", 1); V(OP " v0.2s, v1.2s, v2.2s", 1); V(OP " v0.2d, v1.2d, v2.2d", 2); V(OP " d0, d0, d1", 2); V(OP " d0, d1, d0", 2); } while (0)
#define PV3(OP) do { V(OP " v0.4s, v1.4s, v2.4s", 1); V(OP " v0.2s, v1.2s, v2.2s", 1); V(OP " v0.2d, v1.2d, v2.2d", 2); } while (0)
#define P1(OP) do { V(OP " s0, s1", 1); V(OP " d0, d1", 2); PV1(OP); } while (0)
#define PV1(OP) do { V(OP " v0.4s, v1.4s", 1); V(OP " v0.2s, v1.2s", 1); V(OP " v0.2d, v1.2d", 2); } while (0)
#define ZERO(OP) do { V(OP " s0, s1, #0.0", 1); V(OP " d0, d1, #0.0", 2); V(OP " v0.4s, v1.4s, #0.0", 1); V(OP " v0.2d, v1.2d, #0.0", 2); } while (0)
#define TOWHOLE(OP) do { P1(OP); V(OP " w0, s1", 1); V(OP " x0, s1", 1); V(OP " w0, d1", 2); V(OP " x0, d1", 2); } while (0)
#define OPS16(DO) DO("add") DO("clr") DO("eor") DO("set")

static void whole(void)
{
	ADDS("add"); ADDS("adds"); ADDS("sub"); ADDS("subs"); TWO("adc"); TWO("adcs"); TWO("sbc"); TWO("sbcs");
	LOGIC("and"); LOGIC("ands"); LOGIC("orr"); LOGIC("eor"); LOGIC("bic"); LOGIC("bics"); LOGIC("orn"); LOGIC("eon"); MASKS("and"); MASKS("ands"); MASKS("orr"); MASKS("eor");
	G("movz x0, #0x1234, lsl #32"); G("movn x0, #0x1234, lsl #16"); G("movn w0, #0x1234"); G("movk x0, #0x1234, lsl #48"); G("movk w0, #0xffff"); G("mov w0, w1"); G("adr x0, 1f\nadr x1, 2f\nsub x0, x1, x0\nmov x1, xzr\n1: nop\n2: nop");
	WX("ubfx", ", #3, #7"); WX("sbfx", ", #9, #11"); WX("lsl", ", #5"); WX("lsr", ", #31"); WX("asr", ", #17"); WX("ubfiz", ", #4, #13"); WX("sbfiz", ", #14, #8"); WX("bfi", ", #7, #20"); WX("bfxil", ", #11, #5"); WX("ror", ", #13"); G("bfi x0, xzr, #9, #30"); G("sxtb w0, w1"); G("sxtb x0, w1"); G("sxth x0, w1"); G("sxtw x0, w1"); G("uxtb w0, w1"); G("uxth w0, w1");
	G("extr w0, w1, w2, #5"); G("extr x0, x1, x2, #63"); G("extr x0, x1, x2, #0"); TWO("lsl"); TWO("lsr"); TWO("asr"); TWO("ror"); TWO("mul"); TWO("mneg"); TWO("udiv"); TWO("sdiv"); G("mov x2, #0\nudiv x0, x1, x2"); G("mov w2, #0\nsdiv w0, w1, w2"); G("mov x1, #1\nlsl x1, x1, #63\nmov x2, #-1\nsdiv x0, x1, x2"); G("mov w1, #0x80000000\nmov w2, #-1\nsdiv w0, w1, w2");
	G("madd w0, w1, w2, w0"); G("madd x0, x1, x2, x0"); G("msub w0, w1, w2, w0"); G("msub x0, x1, x2, x0"); G("smaddl x0, w1, w2, x0"); G("umaddl x0, w1, w2, x0"); G("smsubl x0, w1, w2, x0"); G("umsubl x0, w1, w2, x0"); G("smulh x0, x1, x2"); G("umulh x0, x1, x2"); G("umulh x2, x1, x2");
	WX("rbit", ""); WX("clz", ""); WX("cls", ""); WX("rev", ""); WX("rev16", ""); G("rev32 x0, x1");
	G("crc32b w0, w1, w2"); G("crc32h w0, w1, w2"); G("crc32w w0, w1, w2"); G("crc32x w0, w1, x2"); G("crc32cb w0, w1, w2"); G("crc32ch w0, w1, w2"); G("crc32cw w0, w1, w2"); G("crc32cx w0, w1, x2");
	G("cbz w0, 1f\nmov x1, #1\n1:"); G("cbnz x0, 1f\nmov x1, #1\n1:"); G("tbz x0, #0, 1f\nmov x1, #1\n1:"); G("tbnz x0, #40, 1f\nmov x1, #1\n1:"); G("tbz w0, #31, 1f\nmov x1, #1\n1:"); G("bl 1f\nmov x1, #1\nb 2f\n1: mov x0, #3\nret\n2: mov x30, xzr"); G("adr x4, 1f\nbr x4\nmov x1, #1\n1:"); G("adr x30, 1f\nblr x30\nmov x1, #1\n1:"); G("and x4, x0, #15\n1: add x1, x1, x2\nsubs x4, x4, #1\nb.hi 1b");
	CONDS(COND)
}
static void memory(void)
{
	G("ldr x0, [x3]"); G("ldr w0, [x3, #4]"); G("ldrb w0, [x3, #3]"); G("ldrh w0, [x3, #6]"); G("ldrsb w0, [x3]"); G("ldrsb x0, [x3]"); G("ldrsh w0, [x3]"); G("ldrsh x0, [x3]"); G("ldrsw x0, [x3]"); G("ldur x0, [x3, #-7]"); G("ldursw x0, [x3, #-3]"); G("ldr x0, [x3], #8"); G("ldr x0, [x3, #8]!"); G("ldrb w0, [x3, #-1]!\nadd x3, x3, #1");
	G("and x1, x1, #15\nldr x0, [x3, x1]"); G("and x1, x1, #1\nldr x0, [x3, x1, lsl #3]"); G("and w1, w1, #3\nneg w1, w1\nldrh w0, [x3, w1, sxtw #1]"); G("and x1, x1, #3\nldr w0, [x3, w1, uxtw #2]"); G("and x1, x1, #7\nldrsb x0, [x3, x1, sxtx]");
	G("str x0, [x3]"); G("str w0, [x3, #4]"); G("strb w0, [x3, #3]"); G("strh w0, [x3, #6]"); G("stur x0, [x3, #-7]"); G("str x0, [x3], #8"); G("str x0, [x3, #8]!"); G("str xzr, [x3]"); G("and x1, x1, #1\nstr x0, [x3, x1, lsl #3]");
	G("ldp x0, x1, [x3]"); G("ldp w0, w1, [x3, #-8]"); G("ldpsw x0, x1, [x3]"); G("stp x0, x1, [x3]"); G("stp w0, w1, [x3, #4]"); G("stp x0, x1, [x3, #-8]!"); G("ldp x0, x1, [x3], #8"); G("ldnp x0, x1, [x3]");
	G("ldar x0, [x3]"); G("ldarb w0, [x3]"); G("ldarh w0, [x3]"); G("stlr x0, [x3]"); G("stlrb w0, [x3]"); G("ldxr x0, [x3]\nstxr w1, x2, [x3]"); G("ldaxr w0, [x3]\nstlxr w1, w2, [x3]"); G("ldxrb w0, [x3]\nstxrb w1, w2, [x3]"); G("ldxrh w0, [x3]\nstxrh w1, w2, [x3]"); G("clrex\nstxr w1, x2, [x3]"); G("ldxr x0, [x3]\nclrex\nstxr w1, x2, [x3]");
	G("add x4, x3, #8\nand x4, x4, #~15\nldxp x0, x1, [x4]\nstxp w5, x2, x0, [x4]\nmov w1, w5"); G("ldxp w0, w1, [x3]\nstxp w5, w2, w0, [x3]\nmov w1, w5");
#define LSE(OP) G("ld" OP " x0, x1, [x3]"); G("ld" OP "al w0, w1, [x3]"); G("ld" OP "ab w0, w1, [x3]"); G("ld" OP "lh w0, w1, [x3]"); G("ld" OP " x0, xzr, [x3]");
	OPS16(LSE) LSE("smax") LSE("smin") LSE("umax") LSE("umin")
	G("swp x0, x1, [x3]"); G("swpalb w0, w1, [x3]"); G("cas x0, x1, [x3]"); G("ldr x0, [x3]\ncasal x0, x1, [x3]"); G("ldrb w0, [x3]\ncasb w0, w1, [x3]"); G("casah w0, w1, [x3]"); G("add x4, x3, #8\nand x4, x4, #~15\nldp x0, x1, [x4]\nmov x6, x2\nmov x7, x0\ncasp x0, x1, x6, x7, [x4]"); G("dmb ish\ndsb sy\nisb\nprfm pldl1keep, [x3]\nnop\nyield");
	V("ldr q0, [x3, #16]", 0); V("ldr d0, [x3, #8]", 0); V("ldr s0, [x3, #4]", 0); V("ldr h0, [x3, #2]", 0); V("ldr b0, [x3, #1]", 0); V("ldur q0, [x3, #5]", 0); V("str q1, [x3]", 0); V("str d1, [x3, #8]", 0); V("str s1, [x3, #4]", 0); V("str h1, [x3]", 0); V("str b1, [x3, #3]", 0); V("ldp q0, q1, [x3, #16]", 0); V("ldp d0, d1, [x3], #16", 0); V("ldp s0, s1, [x3]", 0); V("stp q0, q1, [x3]", 0); V("stp d0, d1, [x3, #16]!", 0); V("stp s0, s1, [x3]", 0); V("ldr q0, [x3], #16", 0); V("and x1, x1, #3\nldr q0, [x3, x1, lsl #4]", 0);
	V("ld1 {v0.16b}, [x3]", 0); V("ld1 {v0.8b, v1.8b}, [x3]", 0); V("ld1 {v0.4s, v1.4s, v2.4s}, [x3], #48", 0); V("ld1 {v0.2d, v1.2d, v2.2d, v3.2d}, [x3], x1", 0); V("st1 {v0.16b, v1.16b}, [x3]", 0); V("st1 {v0.4h}, [x3], #8", 0); V("st1 {v0.2d, v1.2d, v2.2d, v3.2d}, [x3]", 0);
#define MANY(T) V("ld2 {v0." T ", v1." T "}, [x3]", 0); V("ld3 {v0." T ", v1." T ", v2." T "}, [x3]", 0); V("ld4 {v0." T ", v1." T ", v2." T ", v3." T "}, [x3]", 0); V("st2 {v0." T ", v1." T "}, [x3]", 0); V("st3 {v0." T ", v1." T ", v2." T "}, [x3]", 0); V("st4 {v0." T ", v1." T ", v2." T ", v3." T "}, [x3]", 0);
	MANY("16b") MANY("8b") MANY("8h") MANY("4h") MANY("4s") MANY("2s") MANY("2d")
	V("ld1 {v0.b}[5], [x3]", 0); V("ld1 {v0.h}[7], [x3], #2", 0); V("ld1 {v0.s}[1], [x3]", 0); V("ld1 {v0.d}[1], [x3], x1", 0); V("st1 {v0.b}[15], [x3]", 0); V("st1 {v0.d}[0], [x3]", 0); V("ld2 {v0.h, v1.h}[3], [x3]", 0); V("ld3 {v0.s, v1.s, v2.s}[2], [x3], #12", 0); V("ld4 {v0.b, v1.b, v2.b, v3.b}[9], [x3]", 0); V("st2 {v0.d, v1.d}[1], [x3]", 0); V("st4 {v0.h, v1.h, v2.h, v3.h}[1], [x3], #8", 0); V("ld1r {v0.16b}, [x3]", 0); V("ld1r {v0.4s}, [x3], #4", 0); V("ld1r {v0.1d}, [x3]", 0); V("ld2r {v0.8h, v1.8h}, [x3]", 0); V("ld4r {v0.2s, v1.2s, v2.2s, v3.2s}, [x3]", 0);
}
static void vectors(void)
{
	BHSD("add"); BHSD("sub"); BHSD("addp"); BHS("mul"); BHS("mla"); BHS("mls"); BHSD("cmeq"); BHSD("cmtst"); BHSD("cmgt"); BHSD("cmge"); BHSD("cmhi"); BHSD("cmhs"); BHS("smax"); BHS("smin"); BHS("umax"); BHS("umin"); BHS("smaxp"); BHS("sminp"); BHS("umaxp"); BHS("uminp"); BHS("sabd"); BHS("uabd"); BHS("saba"); BHS("uaba"); BHS("shadd"); BHS("uhadd"); BHS("srhadd"); BHS("urhadd"); BHS("shsub"); BHS("uhsub");
	BHSD("sqadd"); BHSD("uqadd"); BHSD("sqsub"); BHSD("uqsub"); BHSD("sshl"); BHSD("ushl"); BHSD("sqshl"); BHSD("uqshl"); BHSD("srshl"); BHSD("urshl"); BHSD("sqrshl"); BHSD("uqrshl"); H3("sqdmulh"); S3("sqdmulh"); H3("sqrdmulh"); S3("sqrdmulh"); B3("pmul");
	B3("and"); B3("bic"); B3("orr"); B3("orn"); B3("eor"); B3("bsl"); B3("bit"); B3("bif"); ONE4("sqadd"); ONE4("uqsub"); ONE4("sqshl"); ONE4("uqrshl"); V("add d0, d1, d2", 0); V("sub d0, d1, d2", 0); V("cmgt d0, d1, d2", 0); V("ushl d0, d1, d2", 0); V("sqdmulh h0, h1, h2", 0); V("sqrdmulh s0, s1, s2", 0);
	LONG("saddl"); LONG("uaddl"); LONG("ssubl"); LONG("usubl"); LONG("sabdl"); LONG("uabdl"); LONG("sabal"); LONG("uabal"); LONG("smull"); LONG("umull"); LONG("smlal"); LONG("umlal"); LONG("smlsl"); LONG("umlsl"); WIDE("saddw"); WIDE("uaddw"); WIDE("ssubw"); WIDE("usubw"); NARROW3("addhn"); NARROW3("raddhn"); NARROW3("subhn"); NARROW3("rsubhn"); V("sqdmull v0.4s, v1.4h, v2.4h", 0); V("sqdmlal2 v0.2d, v1.4s, v2.4s", 0); V("sqdmlsl v0.4s, v1.4h, v2.4h", 0); V("sqdmull d0, s1, s2", 0); V("sqdmlal s0, h1, h2", 0); V("pmull v0.8h, v1.8b, v2.8b", 0); V("pmull2 v0.8h, v1.16b, v2.16b", 0);
	BHSD1("abs"); BHSD1("neg"); BHSD1("sqabs"); BHSD1("sqneg"); BHSD1("suqadd"); BHSD1("usqadd"); BHS1("cls"); BHS1("clz"); B2("cnt"); B2("mvn"); B2("rbit"); B2("rev64"); H2("rev64"); S2("rev64"); B2("rev32"); H2("rev32"); B2("rev16"); NARROW("xtn"); NARROW("sqxtn"); NARROW("uqxtn"); NARROW("sqxtun"); V("sqxtn b0, h1", 0); V("uqxtn s0, d1", 0); V("abs d0, d1", 0); V("sqneg h0, h1", 0);
	V("cmgt v0.4s, v1.4s, #0", 0); V("cmge v0.16b, v1.16b, #0", 0); V("cmeq v0.8h, v1.8h, #0", 0); V("cmle v0.2d, v1.2d, #0", 0); V("cmlt v0.8b, v1.8b, #0", 0); V("cmlt d0, d1, #0", 0); V("shll v0.8h, v1.8b, #8", 0); V("shll2 v0.2d, v1.4s, #32", 0); V("saddlp v0.8h, v1.16b", 0); V("uaddlp v0.1d, v1.2s", 0); V("sadalp v0.4s, v1.8h", 0); V("uadalp v0.4h, v1.8b", 0);
	ACROSS("addv"); ACROSS("smaxv"); ACROSS("sminv"); ACROSS("umaxv"); ACROSS("uminv"); V("saddlv h0, v1.16b", 0); V("uaddlv d0, v1.4s", 0); V("addp d0, v1.2d", 0);
	RIGHT("sshr"); RIGHT("ushr"); RIGHT("ssra"); RIGHT("usra"); RIGHT("srshr"); RIGHT("urshr"); RIGHT("srsra"); RIGHT("ursra"); RIGHT("sri"); LEFT("shl"); LEFT("sli"); LEFT("sqshl"); LEFT("uqshl"); LEFT("sqshlu"); TOHALF("shrn"); TOHALF("rshrn"); TOHALF("sqshrn"); TOHALF("sqrshrn"); TOHALF("uqshrn"); TOHALF("uqrshrn"); TOHALF("sqshrun"); TOHALF("sqrshrun"); V("sshll v0.8h, v1.8b, #3", 0); V("ushll2 v0.2d, v1.4s, #0", 0); V("sshll2 v0.4s, v1.8h, #15", 0); V("sqshrn b0, h1, #2", 0);
	V("mul v0.8h, v1.8h, v2.h[5]", 0); V("mla v0.4s, v1.4s, v2.s[3]", 0); V("mls v0.4h, v1.4h, v2.h[0]", 0); V("smull v0.4s, v1.4h, v2.h[7]", 0); V("umlal2 v0.2d, v1.4s, v2.s[1]", 0); V("smlsl v0.2d, v1.2s, v2.s[2]", 0); V("sqdmulh v0.8h, v1.8h, v2.h[3]", 0); V("sqrdmulh s0, s1, v2.s[1]", 0); V("sqdmull2 v0.4s, v1.8h, v2.h[2]", 0); V("sqdmlal d0, s1, v2.s[3]", 0);
	V("tbl v0.16b, {v1.16b}, v2.16b", 0); V("tbl v0.8b, {v1.16b, v2.16b}, v3.8b", 0); V("tbx v0.16b, {v1.16b, v2.16b, v3.16b}, v0.16b", 0); V("tbl v0.16b, {v0.16b, v1.16b, v2.16b, v3.16b}, v1.16b", 0); V("movi v3.16b, #31\nand v2.16b, v2.16b, v3.16b\ntbx v0.16b, {v1.16b}, v2.16b", 3); V("ext v0.16b, v1.16b, v2.16b, #5", 0); V("ext v0.8b, v1.8b, v2.8b, #3", 0);
	BHSD("zip1"); BHSD("zip2"); BHSD("uzp1"); BHSD("uzp2"); BHSD("trn1"); BHSD("trn2");
	V("dup v0.16b, w0", 0); V("dup v0.4h, w0", 0); V("dup v0.2d, x0", 0); V("dup v0.4s, v1.s[2]", 0); V("dup v0.8b, v1.b[9]", 0); V("mov d0, v1.d[1]", 0); V("mov b0, v1.b[7]", 0); V("mov v0.b[3], w0", 0); V("mov v0.d[1], x0", 0); V("mov v0.h[6], v1.h[2]", 0); V("mov v0.s[0], v1.s[3]", 0); V("umov w0, v1.b[11]", 0); V("umov x0, v1.d[1]", 0); V("smov w0, v1.b[1]", 0); V("smov x0, v1.h[5]", 0); V("smov x0, v1.s[3]", 0);
	V("movi v0.16b, #0x5a", 0); V("movi v0.4s, #7, lsl #24", 0); V("movi v0.2s, #7, msl #16", 0); V("mvni v0.8h, #9, lsl #8", 0); V("movi v0.2d, #0xff00ff0000ffff00", 0); V("movi d0, #0xff000000000000ff", 0); V("orr v0.4s, #0x80, lsl #8", 0); V("bic v0.8h, #0x81", 0); V("fmov v0.4s, #1.5", 0); V("fmov v0.2d, #-31.0", 0);
}
static void with_point(void)
{
	P3("fadd"); P3("fsub"); P3("fmul"); P3("fdiv"); P3("fmax"); P3("fmin"); P3("fmaxnm"); P3("fminnm"); P3("fabd"); P3("fmulx"); P3("fcmeq"); P3("fcmge"); P3("fcmgt"); P3("facge"); P3("facgt"); P3("frecps"); P3("frsqrts"); PV3("fmla"); PV3("fmls"); PV3("faddp"); PV3("fmaxp"); PV3("fminp"); PV3("fmaxnmp"); PV3("fminnmp"); V("fnmul d0, d1, d2", 2); V("fnmul s0, s1, s2", 1);
	V("fmadd s0, s1, s2, s3", 1); V("fmadd d0, d1, d2, d3", 2); V("fmsub d0, d1, d2, d3", 2); V("fnmadd d0, d1, d2, d3", 2); V("fnmsub s0, s1, s2, s3", 1); V("fnmsub d0, d1, d2, d3", 2);
	P1("fabs"); P1("fneg"); P1("fsqrt"); P1("frintn"); P1("frintm"); P1("frintp"); P1("frintz"); P1("frinta"); P1("frintx"); P1("frinti"); P1("frecpe"); P1("frsqrte"); V("frecpx s0, s1", 1); V("frecpx d0, d1", 2); V("urecpe v0.4s, v1.4s", 3); V("ursqrte v0.4s, v1.4s", 3); ZERO("fcmgt"); ZERO("fcmge"); ZERO("fcmeq"); ZERO("fcmle"); ZERO("fcmlt");
	TOWHOLE("fcvtzs"); TOWHOLE("fcvtzu"); TOWHOLE("fcvtns"); TOWHOLE("fcvtnu"); TOWHOLE("fcvtms"); TOWHOLE("fcvtmu"); TOWHOLE("fcvtps"); TOWHOLE("fcvtpu"); TOWHOLE("fcvtas"); TOWHOLE("fcvtau"); P1("scvtf"); P1("ucvtf");
	V("scvtf d0, x0", 0); V("scvtf d0, w0", 0); V("scvtf s0, x0", 0); V("scvtf s0, w0", 0); V("ucvtf d0, x0", 0); V("ucvtf d0, w0", 0); V("ucvtf s0, x0", 0); V("ucvtf s0, w0", 0); V("scvtf d0, x0, #13", 0); V("ucvtf s0, w0, #32", 0); V("fcvtzs x0, d1, #9", 2); V("fcvtzu w0, s1, #20", 1); V("scvtf v0.4s, v1.4s, #11", 0); V("ucvtf d0, d1, #64", 0); V("fcvtzs v0.2d, v1.2d, #30", 2); V("fcvtzu s0, s1, #3", 1);
	V("fcvt d0, s1", 1); V("fcvt s0, d1", 2); V("fcvt h0, s1", 1); V("fcvt h0, d1", 2); V("fcvt s0, h1", 3); V("fcvt d0, h1", 3); V("fcvtl v0.2d, v1.2s", 1); V("fcvtl2 v0.4s, v1.8h", 3); V("fcvtn v0.2s, v1.2d", 2); V("fcvtn2 v0.4s, v1.2d", 2); V("fcvtn v0.4h, v1.4s", 1); V("fcvtxn v0.2s, v1.2d", 2); V("fcvtxn s0, d1", 2);
	V("fmov d0, x0", 0); V("fmov s0, w0", 0); V("fmov x0, d1", 0); V("fmov w0, s1", 0); V("fmov v0.d[1], x0", 0); V("fmov x0, v1.d[1]", 0); V("fmov d0, d1", 0); V("fmov s0, s1", 0); V("fmov d0, #0.5", 0); V("fcmp d0, d1", 2); V("fcmpe s0, s1", 1);
	V("faddp s0, v1.2s", 1); V("faddp d0, v1.2d", 2); V("fmaxnmp d0, v1.2d", 2); V("fmaxv s0, v1.4s", 1); V("fminnmv s0, v1.4s", 1); V("fmul v0.4s, v1.4s, v2.s[1]", 1); V("fmla v0.2d, v1.2d, v2.d[1]", 2); V("fmls s0, s1, v2.s[3]", 1); V("fmulx d0, d1, v2.d[0]", 2);
}
static void ciphers(void)
{
	V("aese v0.16b, v1.16b", 3); V("aesd v0.16b, v1.16b", 3); V("aesmc v0.16b, v1.16b", 3); V("aesimc v0.16b, v1.16b", 3); V("pmull v0.1q, v1.1d, v2.1d", 3); V("pmull2 v0.1q, v1.2d, v2.2d", 3); V("sha1c q0, s1, v2.4s", 3); V("sha1p q0, s1, v2.4s", 3); V("sha1m q0, s1, v2.4s", 3); V("sha1h s0, s1", 3); V("sha1su0 v0.4s, v1.4s, v2.4s", 3); V("sha1su1 v0.4s, v1.4s", 3); V("sha256h q0, q1, v2.4s", 3); V("sha256h2 q0, q1, v2.4s", 3); V("sha256su0 v0.4s, v1.4s", 3); V("sha256su1 v0.4s, v1.4s, v2.4s", 3); V("sdot v0.4s, v1.16b, v2.16b", 3); V("udot v0.2s, v1.8b, v2.8b", 3); V("sdot v0.2s, v1.8b, v2.4b[1]", 3); V("udot v0.4s, v1.16b, v2.4b[3]", 3);
}
/* The same with other ways to round, and of saying what is small or not a number. */
static void ways(void)
{
#define WAY(BITS, OP, P) V("mov x4, #" BITS "\nmsr fpcr, x4\n" OP "\nmsr fpcr, xzr", P)
#define ALLWAYS(B) WAY(B, "fadd d0, d1, d2", 2); WAY(B, "fadd s0, s1, s2", 1); WAY(B, "fmul v0.4s, v1.4s, v2.4s", 1); WAY(B, "fdiv d0, d1, d2", 2); WAY(B, "fsqrt s0, s1", 1); WAY(B, "fmadd d0, d1, d2, d3", 2); WAY(B, "fcvt s0, d1", 2); WAY(B, "fcvt d0, s1", 1); WAY(B, "frinti d0, d1", 2); WAY(B, "fcvtzs w0, d1", 2); WAY(B, "scvtf s0, x0", 0); WAY(B, "fcmp s0, s1", 1); WAY(B, "frecpe s0, s1", 1); WAY(B, "fmax d0, d1, d2", 2); WAY(B, "mrs x0, fpcr", 0);
#define HALVES(B) WAY(B, "fcvt h0, s1", 4); WAY(B, "fcvt h0, d1", 5); WAY(B, "fcvt s0, h1", 3); WAY(B, "fcvt d0, h1", 3); WAY(B, "fcvtn v0.4h, v1.4s", 4); WAY(B, "fcvtl v0.4s, v1.4h", 3);
	HALVES("0x0") HALVES("0x400000") HALVES("0x800000") HALVES("0xc00000") HALVES("0x1000000") HALVES("0x2000000")
	HALVES("0x4000000") HALVES("0x4400000") HALVES("0x4800000") HALVES("0x4c00000") HALVES("0x5000000") HALVES("0x6000000")
	ALLWAYS("0x400000") ALLWAYS("0x800000") ALLWAYS("0xc00000") ALLWAYS("0x1000000") ALLWAYS("0x2000000")
}

int main(int argc, char **argv)
{
	only = argc > 1 ? argv[1] : 0;
	whole(); memory(); vectors(); with_point(); ciphers(); ways();
	return 0;
}
