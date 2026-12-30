// Own
// Each instruction with many operands: a line with its name and the sum of what it gave, with its flags. Run by itself and translated, the lines have to be the same. With a name as argument, all that this one gave.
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

#define ALL 0x8d5
/* TEXT uses rax, rdx, rcx and the memory at rsi; MASK: the flags that the manual says that are left with something known. */
#define G(TEXT, MASK) do { begin(TEXT); for (int i = 0; i < 300; i++) { \
	u64 a = some(), d = some(), c = some(), f = (rnd() & ALL) | 2; u64 m[4] = {some(), some(), some(), some()}; \
	if (only && !strcmp(only, name)) printf("%d: %lx %lx %lx %lx [%lx %lx]\n", i, a, d, c, f, m[0], m[1]); \
	asm volatile("sub $128,%%rsp; push %3; popfq; " TEXT "; pushfq; pop %3; add $128,%%rsp" : "+a"(a), "+d"(d), "+c"(c), "+r"(f) : "S"(m) : "memory", "cc", "rbx"); \
	add(a); add(d); add(c); add(f & (MASK)); add(m[0]); add(m[1]); } end(); } while (0)
#define SIZES(OP, MASK) do { G(OP "b %%dl,%%al", MASK); G(OP "b %%dh,%%al", MASK); G(OP "w %%dx,%%ax", MASK); G(OP "l %%edx,%%eax", MASK); G(OP "q %%rdx,%%rax", MASK); \
	G(OP "b %%ah,(%%rsi)", MASK); G(OP "w %%dx,(%%rsi)", MASK); G(OP "l %%edx,(%%rsi)", MASK); G(OP "q %%rdx,(%%rsi)", MASK); G(OP "l (%%rsi),%%eax", MASK); G(OP "q (%%rsi),%%rdx", MASK); \
	G(OP "b $0x85,%%ah", MASK); G(OP "w $0x1234,%%ax", MASK); G(OP "l $-3,%%ecx", MASK); G(OP "q $0x12345678,%%rcx", MASK); G(OP "q $-5,8(%%rsi)", MASK); } while (0)
#define ONES(OP, MASK) do { G(OP "b %%ah", MASK); G(OP "w %%dx", MASK); G(OP "l %%ecx", MASK); G(OP "q %%rax", MASK); G(OP "b 3(%%rsi)", MASK); G(OP "l 4(%%rsi)", MASK); G(OP "q (%%rsi)", MASK); } while (0)
#define SHIFTS(OP, M1, MN) do { G(OP "b $1,%%al", M1); G(OP "l $1,%%eax", M1); G(OP "q $1,(%%rsi)", M1); G(OP "b $3,%%dh", MN); G(OP "w $5,%%ax", MN); G(OP "l $31,%%eax", MN); G(OP "q $33,%%rdx", MN); \
	G("and $31,%%ecx; " OP "l %%cl,%%eax", MN & ~0x10 & ~0x800); G("and $63,%%ecx; " OP "q %%cl,%%rdx", MN & ~0x10 & ~0x800); G("and $7,%%ecx; " OP "b %%cl,%%al", MN & ~0x10 & ~0x800); G("and $15,%%ecx; " OP "w %%cl,(%%rsi)", MN & ~0x10 & ~0x800); G(OP "l %%cl,%%edx", 0); } while (0)
#define CONDS(DO) DO("o") DO("no") DO("b") DO("ae") DO("e") DO("ne") DO("be") DO("a") DO("s") DO("ns") DO("p") DO("np") DO("l") DO("ge") DO("le") DO("g")
#define COND(C) G("set" C " %%al", ALL); G("set" C " (%%rsi)", ALL); G("cmov" C "l %%edx,%%eax", ALL); G("cmov" C "q (%%rsi),%%rcx", ALL); G("j" C " 1f; inc %%rax; 1:", 0); \
	G("cmpl %%edx,%%eax; set" C " %%cl", ALL); G("testq %%rdx,%%rax; j" C " 1f; not %%rcx; 1:", 0x8c5); G("subq %%rdx,%%rax; cmov" C " %%rax,%%rcx", ALL); G("decl %%eax; set" C " %%cl", ALL); G("btl %%edx,%%eax; set" C " %%cl", C[0] == 'b' && !C[1] ? 1 : 0);

/* TEXT uses xmm0, xmm1, rax, rcx and the vector at rsi. POINT: numbers with a point. */
#define V(TEXT, POINT, MASK) do { begin(TEXT); for (int i = 0; i < 300; i++) { \
	vec x, y, m; u64 a = some(), c = some(), f = 0; int p = POINT; fill(&x, p); fill(&y, p); fill(&m, p); \
	if (only && !strcmp(only, name)) printf("%d: %lx %lx, %lx %lx, %lx %lx, %lx %lx\n", i, x.q[1], x.q[0], y.q[1], y.q[0], m.q[1], m.q[0], a, c); \
	asm volatile("sub $128,%%rsp; movaps (%4),%%xmm0; movaps (%5),%%xmm1; xor %%edx,%%edx; " TEXT "; pushfq; pop %%rdx; movaps %%xmm0,(%4); movaps %%xmm1,(%5); add $128,%%rsp" : "+a"(a), "+c"(c), "+d"(f) : "S"(&m), "r"(&x), "r"(&y) : "memory", "cc", "xmm0", "xmm1", "xmm2"); \
	add(x.q[0]); add(x.q[1]); add(y.q[0]); add(a); add(c); add(f & (MASK)); add(m.q[0]); add(m.q[1]); } end(); } while (0)
static u64 point64(void) { union { double d; u64 q; } u; u64 r = rnd(); if (r % 4 == 0) u.d = points[(r >> 8) % (sizeof points / 8)]; else if (r % 4 == 1) u.q = rnd(); else u.d = (double)(int64_t)rnd() / (double)(1ull << (r >> 8 & 63)); return u.q; }
static u64 point32(void) { union { float f; uint32_t w; } u; u64 r = rnd(); if (r % 4 == 0) u.f = (float)points[(r >> 8) % (sizeof points / 8)]; else if (r % 4 == 1) u.w = rnd(); else u.f = (float)(int64_t)rnd() / (float)(1ull << (r >> 8 & 63)); return u.w; }
static void fill(vec *v, int p) { for (int i = 0; i < 2; i++) v->q[i] = p == 2 ? point64() : p == 1 ? point32() | point32() << 32 : some(); }
#define VV(OP, POINT) do { V(OP " %%xmm1,%%xmm0", POINT, 0); V(OP " (%%rsi),%%xmm0", POINT, 0); V(OP " %%xmm0,%%xmm0", POINT, 0); } while (0)

#define EACH(OP) VV(OP, 0);

static void whole(void)
{
	SIZES("add", ALL); SIZES("or", 0x8c5); SIZES("adc", ALL); SIZES("sbb", ALL); SIZES("and", 0x8c5); SIZES("sub", ALL); SIZES("xor", 0x8c5); SIZES("cmp", ALL); SIZES("mov", ALL);
	G("testb %%dl,%%ah", 0x8c5); G("testl %%edx,%%eax", 0x8c5); G("testq $0x1234567,(%%rsi)", 0x8c5); G("testb $1,%%al", 0x8c5);
	ONES("inc", ALL); ONES("dec", ALL); ONES("neg", ALL); ONES("not", ALL); ONES("mul", 0x801); ONES("imul", 0x801);
	SHIFTS("shl", 0x8c5, 0xc5); SHIFTS("shr", 0x8c5, 0xc5); SHIFTS("sar", 0x8c5, 0xc5); SHIFTS("rol", ALL, 0xd5); SHIFTS("ror", ALL, 0xd5); SHIFTS("rcl", ALL, 0xd5); SHIFTS("rcr", ALL, 0xd5);
	G("shld $5,%%edx,%%eax", 0xc5); G("shld $1,%%rdx,(%%rsi)", 0x8c5); G("shrd $35,%%rdx,%%rax", 0xc5); G("and $63,%%ecx; shrd %%cl,%%rdx,%%rax", 0); G("and $31,%%ecx; shld %%cl,%%edx,(%%rsi)", 0);
	G("imul %%edx,%%eax", 0x801); G("imul (%%rsi),%%rax", 0x801); G("imul $-77,%%rdx,%%rax", 0x801); G("imul $1000,%%dx,%%ax", 0x801);
	G("mov %%ecx,%%ecx; or $1,%%ecx; xor %%edx,%%edx; divl %%ecx", 0); G("or $1,%%rcx; xor %%edx,%%edx; divq %%rcx", 0); G("or $1,%%ecx; mov %%eax,%%eax; shr %%eax; cltd; idivl %%ecx", 0); G("or $3,%%rcx; shr %%rax; cqto; idivq %%rcx", 0); G("or $1,%%cl; mov $0,%%ah; divb %%cl", 0);
	G("movzbl %%ah,%%edx", ALL); G("movzwl (%%rsi),%%edx", ALL); G("movsbl %%dh,%%eax", ALL); G("movsbq (%%rsi),%%rax", ALL); G("movswq %%dx,%%rax", ALL); G("movslq %%edx,%%rax", ALL); G("movsbw %%dl,%%ax", ALL);
	G("cbtw", ALL); G("cwtl", ALL); G("cltq", ALL); G("cwtd", ALL); G("cltd", ALL); G("cqto", ALL);
	G("bswap %%eax", ALL); G("bswap %%rdx", ALL); G("xchg %%al,%%dh", ALL); G("xchg %%rdx,(%%rsi)", ALL); G("xchg %%ax,%%dx", ALL);
	G("bsf %%edx,%%eax", 0x40); G("bsr %%rdx,%%rax", 0x40); G("popcnt %%rdx,%%rax", ALL); G("popcnt (%%rsi),%%eax", ALL);
	G("bt %%edx,%%eax", 1); G("bts %%rdx,%%rax", 1); G("btr $13,%%eax", 1); G("btcq $44,(%%rsi)", 1); G("and $127,%%edx; bts %%rdx,(%%rsi)", 1); G("and $63,%%edx; sub $64,%%rdx; add $16,%%rsi; btc %%rdx,(%%rsi)", 1);
	G("lea 5(%%rax,%%rdx,4),%%rcx", ALL); G("lea -9(,%%rdx,8),%%ecx", ALL); G("lea (%%rax,%%rdx),%%cx", ALL); G("lea 100(%%eax,%%edx,2),%%rcx", ALL);
	G("xadd %%edx,%%eax", ALL); G("lock xadd %%rdx,(%%rsi)", ALL); G("lock xaddb %%dl,(%%rsi)", ALL); G("cmpxchg %%edx,%%ecx", ALL); G("lock cmpxchg %%rdx,(%%rsi)", ALL); G("mov (%%rsi),%%rax; lock cmpxchg %%rdx,(%%rsi)", ALL); G("lock cmpxchgw %%dx,(%%rsi)", ALL);
	G("mov %%rdx,%%rbx; lock cmpxchg8b (%%rsi)", ALL); G("mov (%%rsi),%%rax; mov 8(%%rsi),%%rdx; mov %%rcx,%%rbx; lock cmpxchg8b (%%rsi)", 0x40);
	G("lock addl %%edx,(%%rsi)", ALL); G("lock orq $1,(%%rsi)", 0x8c5); G("lock decq (%%rsi)", ALL); G("lock notb (%%rsi)", ALL); G("lock btsq $3,(%%rsi)", 1); G("lock negl (%%rsi)", ALL); G("lock sbbl %%edx,(%%rsi)", ALL);
	G("push %%rax; pop %%rdx", ALL); G("pushw %%ax; popw %%dx", ALL); G("push $-7; pop %%rax", ALL); G("pushq (%%rsi); popq 8(%%rsi)", ALL); G("push %%rax; pushfq; orl $0x801,(%%rsp); popfq; pop %%rdx", ALL);
	G("lahf", ALL); G("sahf", ALL); G("stc", ALL); G("clc", ALL); G("cmc", ALL);
}
static void strings(void)
{
	static unsigned char from[256], to[256];
	const char *n[] = {"movsb", "movsq", "stosl", "stosb", "cmpsb", "scasb", "lodsw", "back"};
	for (int k = 0; k < 8; k++) {
		begin(n[k]);
		for (int i = 0; i < 100; i++) {
			for (int j = 0; j < 256; j++) from[j] = j / 3, to[j] = j < (int)(rnd() % 200) ? j / 3 : rnd();
			u64 c = rnd() % 25, a = rnd(), f = 0; unsigned char *s = from + 8, *d = to + 8;
			switch (k) {
			case 0: asm volatile("rep movsb" : "+S"(s), "+D"(d), "+c"(c) :: "memory"); break;
			case 1: asm volatile("rep movsq" : "+S"(s), "+D"(d), "+c"(c) :: "memory"); break;
			case 2: asm volatile("rep stosl" : "+D"(d), "+c"(c) : "a"(a) : "memory"); break;
			case 3: asm volatile("rep stosb" : "+D"(d), "+c"(c) : "a"(a) : "memory"); break;
			case 4: asm volatile("cmp %%rax,%%rax; repe cmpsb; pushfq; pop %3" : "+S"(s), "+D"(d), "+c"(c), "=r"(f) :: "memory", "cc"); break;
			case 5: a = to[8 + rnd() % 30]; asm volatile("cmp %%rax,%%rax; repne scasb; pushfq; pop %2" : "+D"(d), "+c"(c), "=r"(f) : "a"(a) : "memory", "cc"); break;
			case 6: asm volatile("lodsw; lodsw" : "+S"(s), "+a"(a) :: "memory"); break;
			case 7: s += 100; d += 100; asm volatile("std; rep movsb; cld" : "+S"(s), "+D"(d), "+c"(c) :: "memory", "cc"); break;
			}
			add(s - from); add(d - to); add(c); add(a); add(f & ALL);
			for (int j = 0; j < 256; j++) add(to[j]);
		}
		end();
	}
}
static void vectors(void)
{
	EACH("paddb") EACH("paddw") EACH("paddd") EACH("paddq") EACH("psubb") EACH("psubw") EACH("psubd") EACH("psubq") EACH("paddsb") EACH("paddsw") EACH("paddusb") EACH("paddusw") EACH("psubsb") EACH("psubsw") EACH("psubusb") EACH("psubusw")
	EACH("pand") EACH("pandn") EACH("por") EACH("pxor") EACH("andps") EACH("andnpd") EACH("orps") EACH("xorpd") EACH("pcmpeqb") EACH("pcmpeqw") EACH("pcmpeqd") EACH("pcmpgtb") EACH("pcmpgtw") EACH("pcmpgtd")
	EACH("pmullw") EACH("pmulhw") EACH("pmulhuw") EACH("pmuludq") EACH("pmaddwd") EACH("psadbw") EACH("pavgb") EACH("pavgw") EACH("pminub") EACH("pmaxub") EACH("pminsw") EACH("pmaxsw")
	EACH("punpcklbw") EACH("punpcklwd") EACH("punpckldq") EACH("punpcklqdq") EACH("punpckhbw") EACH("punpckhwd") EACH("punpckhdq") EACH("punpckhqdq") EACH("packsswb") EACH("packssdw") EACH("packuswb")
	EACH("psllw") EACH("pslld") EACH("psllq") EACH("psrlw") EACH("psrld") EACH("psrlq") EACH("psraw") EACH("psrad") EACH("unpcklps") EACH("unpckhps") EACH("unpcklpd") EACH("unpckhpd")
	EACH("pshufb") EACH("phaddw") EACH("phaddd") EACH("phaddsw") EACH("phsubw") EACH("phsubd") EACH("pmaddubsw") EACH("psignb") EACH("psignw") EACH("psignd") EACH("pmulhrsw") EACH("pabsb") EACH("pabsw") EACH("pabsd")
	EACH("pcmpeqq") EACH("packusdw") EACH("pminsb") EACH("pminsd") EACH("pminuw") EACH("pminud") EACH("pmaxsb") EACH("pmaxsd") EACH("pmaxuw") EACH("pmaxud") EACH("pmulld") EACH("pmuldq") EACH("phminposuw")
	EACH("pmovsxbw") EACH("pmovsxbd") EACH("pmovsxbq") EACH("pmovsxwd") EACH("pmovsxwq") EACH("pmovsxdq") EACH("pmovzxbw") EACH("pmovzxbd") EACH("pmovzxbq") EACH("pmovzxwd") EACH("pmovzxwq") EACH("pmovzxdq")
	VV("pshufd $0x1b,", 0); VV("pshuflw $0x93,", 0); VV("pshufhw $0x4e,", 0); VV("shufps $0x72,", 0); VV("shufpd $1,", 0); VV("palignr $5,", 0); VV("pblendw $0x5a,", 0); VV("blendps $6,", 0); VV("blendpd $2,", 0); VV("mpsadbw $5,", 0);
	V("pblendvb %%xmm0,%%xmm1,%%xmm0", 0, 0); V("blendvps %%xmm0,(%%rsi),%%xmm1", 0, 0); V("blendvpd %%xmm0,(%%rsi),%%xmm1", 0, 0); V("ptest %%xmm1,%%xmm0", 0, 0x8d5); V("ptest (%%rsi),%%xmm0", 0, 0x8d5);
	V("psllw $3,%%xmm0", 0, 0); V("pslld $17,%%xmm0", 0, 0); V("psllq $40,%%xmm0", 0, 0); V("pslldq $5,%%xmm0", 0, 0); V("psrlw $3,%%xmm0", 0, 0); V("psrld $33,%%xmm0", 0, 0); V("psrlq $1,%%xmm0", 0, 0); V("psrldq $11,%%xmm0", 0, 0); V("psraw $4,%%xmm0", 0, 0); V("psrad $31,%%xmm0", 0, 0);
	V("movd %%eax,%%xmm0", 0, 0); V("movq %%rax,%%xmm0", 0, 0); V("movd %%xmm1,%%eax", 0, 0); V("movq %%xmm1,%%rcx", 0, 0); V("movq %%xmm1,%%xmm0", 0, 0); V("movq (%%rsi),%%xmm0", 0, 0); V("movq %%xmm0,8(%%rsi)", 0, 0); V("movd %%xmm0,4(%%rsi)", 0, 0);
	V("movaps (%%rsi),%%xmm0", 0, 0); V("movdqu 0(%%rsi),%%xmm0", 0, 0); V("movups %%xmm0,(%%rsi)", 0, 0); V("movdqa %%xmm1,%%xmm0", 0, 0); V("lddqu (%%rsi),%%xmm0", 0, 0); V("movntdq %%xmm0,(%%rsi)", 0, 0);
	V("movss %%xmm1,%%xmm0", 0, 0); V("movss 4(%%rsi),%%xmm0", 0, 0); V("movss %%xmm0,8(%%rsi)", 0, 0); V("movsd %%xmm1,%%xmm0", 0, 0); V("movsd 8(%%rsi),%%xmm0", 0, 0); V("movsd %%xmm0,(%%rsi)", 0, 0);
	V("movlps (%%rsi),%%xmm0", 0, 0); V("movhps 8(%%rsi),%%xmm0", 0, 0); V("movlps %%xmm0,8(%%rsi)", 0, 0); V("movhps %%xmm0,(%%rsi)", 0, 0); V("movhlps %%xmm1,%%xmm0", 0, 0); V("movlhps %%xmm1,%%xmm0", 0, 0);
	VV("movddup", 0); VV("movsldup", 0); VV("movshdup", 0); V("pmovmskb %%xmm0,%%eax", 0, 0); V("movmskps %%xmm0,%%eax", 0, 0); V("movmskpd %%xmm0,%%ecx", 0, 0);
	V("pinsrw $3,%%eax,%%xmm0", 0, 0); V("pinsrw $6,(%%rsi),%%xmm0", 0, 0); V("pextrw $5,%%xmm0,%%eax", 0, 0); V("pextrw $5,%%xmm0,2(%%rsi)", 0, 0); V("pinsrb $9,%%ecx,%%xmm0", 0, 0); V("pinsrb $9,1(%%rsi),%%xmm0", 0, 0); V("pinsrd $2,%%eax,%%xmm0", 0, 0); V("pinsrq $1,(%%rsi),%%xmm0", 0, 0);
	V("pextrb $7,%%xmm0,%%eax", 0, 0); V("pextrb $7,%%xmm0,(%%rsi)", 0, 0); V("pextrd $3,%%xmm0,%%eax", 0, 0); V("pextrq $1,%%xmm0,%%rax", 0, 0); V("pextrq $1,%%xmm0,(%%rsi)", 0, 0); V("extractps $2,%%xmm0,%%eax", 0, 0); V("insertps $0x9a,%%xmm1,%%xmm0", 0, 0); V("insertps $0xda,(%%rsi),%%xmm0", 0, 0);
}
#define PS(OP) VV(OP "ps", 1);
#define PD(OP) VV(OP "pd", 2);
#define SS(OP) VV(OP "ss", 1);
#define SD(OP) VV(OP "sd", 2);
#define FOUR(OP) PS(OP) PD(OP) SS(OP) SD(OP)
static void points_(void)
{
	FOUR("add") FOUR("sub") FOUR("mul") FOUR("div") FOUR("min") FOUR("max") FOUR("sqrt") PS("hadd") PD("hadd") PS("hsub") PD("hsub") PS("addsub") PD("addsub")
	FOUR("cmpeq") FOUR("cmplt") FOUR("cmpunord") FOUR("cmpnle") FOUR("cmpord")
	VV("roundps $1,", 1); VV("roundpd $2,", 2); VV("roundss $3,", 1); VV("roundsd $0,", 2); VV("rcpps", 1); VV("rsqrtss", 1);
	V("ucomiss %%xmm1,%%xmm0", 1, 0x8d5); V("comisd (%%rsi),%%xmm0", 2, 0x8d5); V("ucomisd %%xmm0,%%xmm0", 2, 0x8d5);
	VV("cvtps2pd", 1); VV("cvtpd2ps", 2); VV("cvtss2sd", 1); VV("cvtsd2ss", 2); VV("cvtdq2ps", 0); VV("cvtdq2pd", 0); VV("cvtps2dq", 1); VV("cvttps2dq", 1); VV("cvtpd2dq", 2); VV("cvttpd2dq", 2);
	V("cvtsi2ss %%eax,%%xmm0", 1, 0); V("cvtsi2sdq %%rcx,%%xmm0", 2, 0); V("cvtsi2sdl (%%rsi),%%xmm0", 0, 0); V("cvtss2si %%xmm0,%%eax", 1, 0); V("cvttsd2si %%xmm0,%%rax", 2, 0); V("cvttss2si (%%rsi),%%rcx", 1, 0); V("cvtsd2si (%%rsi),%%ecx", 2, 0);
	V("movl $0x3f80,-4(%%rsp); ldmxcsr -4(%%rsp); cvtsd2si %%xmm0,%%rax; divsd %%xmm1,%%xmm0; stmxcsr -4(%%rsp); movl -4(%%rsp),%%ecx; movl $0x1f80,-4(%%rsp); ldmxcsr -4(%%rsp)", 2, 0);
	V("fldl (%%rsi); fldl 8(%%rsi); faddp; fstpl (%%rsi)", 2, 0); V("fldl (%%rsi); fmuls 8(%%rsi); fsqrt; fstpl 8(%%rsi)", 2, 0); V("fildll (%%rsi); fildl 8(%%rsi); fxch; fdivrp; fistpll (%%rsi)", 0, 0);
	V("fldl (%%rsi); fldl 8(%%rsi); fucomip %%st(1),%%st; fstp %%st(0)", 2, 0x45); V("fldl (%%rsi); fxam; fnstsw %%ax; fstp %%st(0)", 2, 0); V("fldt (%%rsi); fld1; fsubrp; fstpt (%%rsi)", 0, 0);
}
#define M(OP) V("movq (%%rsi),%%mm0; movq 8(%%rsi),%%mm1; " OP " %%mm1,%%mm0; movq %%mm0,(%%rsi); " OP " 8(%%rsi),%%mm1; movq %%mm1,8(%%rsi); emms", 0, 0);
#define M1(TEXT) V("movq (%%rsi),%%mm0; movq 8(%%rsi),%%mm1; " TEXT "; movq %%mm0,(%%rsi); emms", 0, 0);
#define T(N) VV("pcmpistrm $" #N ",", 0); V("pcmpistri $" #N ",%%xmm1,%%xmm0", 0, 0x8d5); V("pcmpestri $" #N ",%%xmm1,%%xmm0", 0, 0x8d5); V("mov $5,%%eax; mov $-7,%%edx; pcmpestrm $" #N ",%%xmm1,%%xmm0", 0, 0x8d5); \
	V("pand (%%rsi),%%xmm1; pcmpistri $" #N ",%%xmm1,%%xmm0", 0, 0x8d5); V("pshufb %%xmm1,%%xmm0; mov $3,%%eax; mov $16,%%edx; pcmpestri $" #N ",%%xmm0,%%xmm1", 0, 0x8d5);
static void more(void)
{
	M("paddb") M("paddsw") M("paddq") M("psubd") M("psubusb") M("pand") M("pandn") M("pxor") M("pcmpeqw") M("pcmpgtb") M("pmullw") M("pmulhuw") M("pmaddwd") M("pmuludq") M("psadbw") M("pavgb") M("pminub") M("pmaxsw") M("punpcklbw") M("punpckhdq") M("packsswb") M("packuswb") M("psllw") M("psrad") M("psrlq")
	M("pshufb") M("phaddw") M("pabsd") M("psignw") M("pmulhrsw") M("palignr $3,") M("pshufw $0x1b,")
	M1("psllw $3,%%mm0") M1("psrad $31,%%mm0") M1("psrlq $40,%%mm0") M1("pmovmskb %%mm0,%%eax") M1("pinsrw $2,%%ecx,%%mm0") M1("pinsrw $5,(%%rsi),%%mm0") M1("pextrw $3,%%mm1,%%eax") M1("movd %%ecx,%%mm0") M1("movq %%mm1,%%rax") M1("movd %%mm1,%%eax") M1("movntq %%mm1,8(%%rsi)")
	M1("movq2dq %%mm1,%%xmm0") M1("movdq2q %%xmm1,%%mm0") M1("cvtpi2ps %%mm1,%%xmm0") M1("cvtpi2pd %%mm1,%%xmm0") M1("push %%rdi; mov %%rsi,%%rdi; maskmovq %%mm1,%%mm0; pop %%rdi") M1("push %%rdi; mov %%rsi,%%rdi; maskmovdqu %%xmm1,%%xmm0; pop %%rdi")
	V("cvtps2pi %%xmm1,%%mm0; movq %%mm0,(%%rsi); emms", 1, 0); V("cvttps2pi (%%rsi),%%mm0; movq %%mm0,(%%rsi); emms", 1, 0); V("cvtpd2pi %%xmm1,%%mm0; movq %%mm0,(%%rsi); emms", 2, 0); V("cvttpd2pi (%%rsi),%%mm0; movq %%mm0,(%%rsi); emms", 2, 0);
	EACH("pcmpgtq") EACH("aesenc") EACH("aesenclast") EACH("aesdec") EACH("aesdeclast") EACH("aesimc") EACH("aeskeygenassist $0x1b,") EACH("pclmulqdq $0x00,") EACH("pclmulqdq $0x11,") EACH("pclmulqdq $0x10,")
	T(0x00) T(0x01) T(0x02) T(0x04) T(0x05) T(0x07) T(0x08) T(0x0a) T(0x0c) T(0x0d) T(0x10) T(0x14) T(0x18) T(0x1a) T(0x30) T(0x31) T(0x34) T(0x3a) T(0x3c) T(0x40) T(0x44) T(0x49) T(0x4c) T(0x5a) T(0x70) T(0x74) T(0x7b)
	G("crc32b %%dl,%%eax", ALL); G("crc32w (%%rsi),%%eax", ALL); G("crc32l %%edx,%%eax", ALL); G("crc32q (%%rsi),%%rax", ALL); G("crc32b %%dh,%%ecx", ALL);
	G("mov %%rbp,%%rbx; enter $16,$0; mov %%rbp,%%rax; sub %%rsp,%%rax; leave; mov %%rbx,%%rbp; mov %%rsp,%%rbx", ALL & 0); G("mov %%rbp,%%rbx; lea 16(%%rsi),%%rbp; enter $8,$3; mov (%%rbp),%%rax; mov -8(%%rbp),%%rdx; sub %%rbp,-24(%%rbp); mov -24(%%rbp),%%rcx; leave; mov %%rbx,%%rbp; sub %%rsi,%%rax", 0);
}
int main(int argc, char **argv)
{
	only = argc > 1 ? argv[1] : 0;
	whole();
	CONDS(COND)
	strings();
	vectors();
	points_();
	more();
	return 0;
}
