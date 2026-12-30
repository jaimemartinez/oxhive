// Own
// As x86.c, for the instructions with a VEX prefix: those of 128 and 256 bits, the products with a sum, and those of bits. The processor that runs it has to have AVX2, FMA, F16C, BMI1, BMI2 and ADX.
#define main others
#include "x86.c"
#undef main

typedef struct { vec v[2]; } __attribute__((aligned(32))) both;
/* TEXT uses ymm0, ymm1, rax, rcx and the vector at rsi; what is given is ymm0. What was in ymm0 and ymm2 before is known. */
#define Y(TEXT, POINT, MASK) do { begin(TEXT); for (int i = 0; i < 200; i++) { \
	both x, y, m; u64 a = some(), c = some(), f = 0; int p = POINT; for (int k = 0; k < 2; k++) { fill(&x.v[k], p); fill(&y.v[k], p); fill(&m.v[k], p); } \
	if (only && !strcmp(only, name)) printf("%d: %lx %lx %lx %lx, %lx %lx %lx %lx, %lx %lx %lx %lx, %lx %lx\n", i, x.v[1].q[1], x.v[1].q[0], x.v[0].q[1], x.v[0].q[0], y.v[1].q[1], y.v[1].q[0], y.v[0].q[1], y.v[0].q[0], m.v[1].q[1], m.v[1].q[0], m.v[0].q[1], m.v[0].q[0], a, c); \
	asm volatile("sub $128,%%rsp; vmovaps (%4),%%ymm0; vmovaps (%5),%%ymm1; vmovdqu 1(%5),%%xmm2; xor %%edx,%%edx; " TEXT "; pushfq; pop %%rdx; vmovaps %%ymm0,(%4); vmovaps %%ymm1,(%5); vzeroupper; add $128,%%rsp" : "+a"(a), "+c"(c), "+d"(f) : "S"(&m), "r"(&x), "r"(&y) : "memory", "cc", "xmm0", "xmm1", "xmm2", "xmm9", "xmm12"); \
	for (int k = 0; k < 2; k++) for (int j = 0; j < 2; j++) add(x.v[k].q[j]), add(y.v[k].q[j]), add(m.v[k].q[j]); \
	add(a); add(c); add(f & (MASK)); } end(); } while (0)
#define X3(OP, POINT) do { Y(OP " %%xmm1,%%xmm0,%%xmm0", POINT, 0); Y(OP " (%%rsi),%%xmm1,%%xmm0", POINT, 0); } while (0)
#define Y3(OP, POINT) do { X3(OP, POINT); Y(OP " %%ymm0,%%ymm1,%%ymm0", POINT, 0); Y(OP " (%%rsi),%%ymm1,%%ymm0", POINT, 0); Y("vmovaps %%ymm1,%%ymm12; vmovaps (%%rsi),%%ymm9; " OP " %%ymm12,%%ymm0,%%ymm9; vmovaps %%ymm9,%%ymm0", POINT, 0); } while (0)
#define X2(OP, POINT) do { Y(OP " %%xmm1,%%xmm0", POINT, 0); Y(OP " (%%rsi),%%xmm0", POINT, 0); } while (0)
#define Y2(OP, POINT) do { X2(OP, POINT); Y(OP " %%ymm1,%%ymm0", POINT, 0); Y(OP " (%%rsi),%%ymm0", POINT, 0); } while (0)
/* The source is one of 128 bits, or less. */
#define W2(OP, POINT) do { X2(OP, POINT); Y(OP " %%xmm1,%%ymm0", POINT, 0); Y(OP " (%%rsi),%%ymm0", POINT, 0); } while (0)
#define E3(OP) Y3(OP, 0);
#define P4(OP) Y3(OP "ps", 1); Y3(OP "pd", 2); X3(OP "ss", 1); X3(OP "sd", 2);
#define FUSED(OP) FUSED1(OP "132") FUSED1(OP "213") FUSED1(OP "231")
#define FUSED1(OP) P4(OP)
#define BY(OP) FUSED2(OP "132") FUSED2(OP "213") FUSED2(OP "231")
#define FUSED2(OP) Y3(OP "ps", 1); Y3(OP "pd", 2);
#define N(K) X3("vcmpps $" #K ",", 1); Y3("vcmppd $" #K ",", 2); X3("vcmpss $" #K ",", 1); X3("vcmpsd $" #K ",", 2);

static void numbers(void)
{
	P4("vadd") P4("vsub") P4("vmul") P4("vdiv") P4("vmin") P4("vmax") X3("vsqrtss", 1); X3("vsqrtsd", 2); Y2("vsqrtps", 1); Y2("vsqrtpd", 2);
	Y3("vhaddps", 1); Y3("vhaddpd", 2); Y3("vhsubps", 1); Y3("vhsubpd", 2); Y3("vaddsubps", 1); Y3("vaddsubpd", 2);
	N(0) N(1) N(2) N(3) N(4) N(5) N(6) N(7) N(8) N(9) N(10) N(11) N(12) N(13) N(14) N(15) N(16) N(21) N(24) N(27) N(28) N(31)
	Y2("vroundps $1,", 1); Y2("vroundpd $2,", 2); X3("vroundss $3,", 1); X3("vroundsd $0,", 2); Y3("vdpps $0x71,", 1); X3("vdppd $0x31,", 2);
	W2("vcvtps2pd", 1); Y("vcvtpd2ps %%xmm1,%%xmm0", 2, 0); Y("vcvtpd2ps %%ymm1,%%xmm0", 2, 0); Y("vcvtpd2psy (%%rsi),%%xmm0", 2, 0); Y("vcvttpd2dq %%ymm1,%%xmm0", 2, 0); Y("vcvtpd2dq %%ymm1,%%xmm0", 2, 0); W2("vcvtdq2pd", 0);
	Y2("vcvtdq2ps", 0); Y2("vcvtps2dq", 1); Y2("vcvttps2dq", 1); X3("vcvtss2sd", 1); X3("vcvtsd2ss", 2);
	Y("vcvtsi2ss %%eax,%%xmm1,%%xmm0", 1, 0); Y("vcvtsi2sdq %%rcx,%%xmm1,%%xmm0", 2, 0); Y("vcvtsi2sdl (%%rsi),%%xmm1,%%xmm0", 0, 0); Y("vcvttsd2si %%xmm0,%%rax", 2, 0); Y("vcvtss2si (%%rsi),%%ecx", 1, 0);
	Y("vucomisd %%xmm1,%%xmm0", 2, 0x8d5); Y("vcomiss (%%rsi),%%xmm0", 1, 0x8d5); Y("vtestps %%ymm1,%%ymm0", 1, 0x8d5); Y("vtestpd (%%rsi),%%ymm0", 2, 0x8d5); Y("vtestpd %%xmm1,%%xmm0", 2, 0x8d5);
	FUSED("vfmadd") FUSED("vfmsub") FUSED("vfnmadd") FUSED("vfnmsub") BY("vfmaddsub") BY("vfmsubadd")
	W2("vcvtph2ps", 0); Y("vcvtps2ph $0,%%ymm1,%%xmm0", 1, 0); Y("vcvtps2ph $1,%%xmm1,%%xmm0", 1, 0); Y("vcvtps2ph $2,%%ymm1,(%%rsi)", 1, 0); Y("vcvtps2ph $3,%%xmm1,(%%rsi)", 1, 0); Y("vcvtps2ph $4,%%ymm1,%%xmm0", 1, 0);
}
static void wholes(void)
{
	E3("vpaddb") E3("vpaddw") E3("vpaddd") E3("vpaddq") E3("vpsubb") E3("vpsubq") E3("vpaddsw") E3("vpsubusb") E3("vpand") E3("vpandn") E3("vpor") E3("vpxor") E3("vandps") E3("vxorpd") E3("vandnps") E3("vpcmpeqb") E3("vpcmpgtd") E3("vpcmpeqq")
	E3("vpmullw") E3("vpmulhuw") E3("vpmuludq") E3("vpmuldq") E3("vpmulld") E3("vpmaddwd") E3("vpsadbw") E3("vpavgb") E3("vpminsw") E3("vpmaxud") E3("vpmaddubsw") E3("vpmulhrsw") E3("vpsignb") E3("vphaddd") E3("vphsubw")
	E3("vpunpcklbw") E3("vpunpckhdq") E3("vpunpcklqdq") E3("vunpckhps") E3("vunpcklpd") E3("vpacksswb") E3("vpackuswb") E3("vpackusdw") E3("vpshufb") E3("vpsllvd") E3("vpsllvq") E3("vpsrlvd") E3("vpsrlvq") E3("vpsravd") E3("vpermilps") E3("vpermilpd")
	Y3("vpalignr $5,", 0); Y3("vpblendw $0x5a,", 0); Y3("vblendps $0x96,", 0); Y3("vblendpd $0x9,", 0); Y3("vpblendd $0x69,", 0); Y3("vmpsadbw $0x2d,", 0); Y3("vshufps $0x72,", 0); Y3("vshufpd $0x9,", 0);
	Y2("vpabsb", 0); Y2("vpabsd", 0); Y2("vpshufd $0x1b,", 0); Y2("vpshuflw $0x93,", 0); Y2("vpshufhw $0x4e,", 0); Y2("vmovddup", 0); Y2("vmovsldup", 0); Y2("vmovshdup", 0); Y2("vpermilps $0x93,", 0); Y2("vpermilpd $0x6,", 0);
	W2("vpmovsxbw", 0); W2("vpmovsxbd", 0); W2("vpmovsxbq", 0); W2("vpmovsxwd", 0); W2("vpmovsxwq", 0); W2("vpmovsxdq", 0); W2("vpmovzxbw", 0); W2("vpmovzxbd", 0); W2("vpmovzxbq", 0); W2("vpmovzxwd", 0); W2("vpmovzxwq", 0); W2("vpmovzxdq", 0);
	W2("vpbroadcastb", 0); W2("vpbroadcastw", 0); W2("vpbroadcastd", 0); W2("vpbroadcastq", 0); X2("vbroadcastss", 0); Y("vbroadcastss %%xmm1,%%ymm0", 0, 0); Y("vbroadcastsd 8(%%rsi),%%ymm0", 0, 0); Y("vbroadcastf128 (%%rsi),%%ymm0", 0, 0); Y("vbroadcasti128 16(%%rsi),%%ymm0", 0, 0);
	Y("vpsllw $3,%%ymm1,%%ymm0", 0, 0); Y("vpslldq $5,%%ymm1,%%ymm0", 0, 0); Y("vpsrlq $40,%%ymm1,%%ymm0", 0, 0); Y("vpsrad $31,%%xmm1,%%xmm0", 0, 0); Y("vpsrldq $11,%%ymm1,%%ymm0", 0, 0); Y("vpslld %%xmm0,%%ymm1,%%ymm0", 0, 0); Y("vpand %%xmm2,%%xmm2,%%xmm2; vpsrldq $15,%%xmm2,%%xmm2; vpsrlw %%xmm2,%%ymm1,%%ymm0", 0, 0); Y("vpsraw (%%rsi),%%ymm1,%%ymm0", 0, 0);
	Y("vpermd %%ymm1,%%ymm0,%%ymm0", 0, 0); Y("vpermps (%%rsi),%%ymm0,%%ymm0", 0, 0); Y("vpermq $0x1b,%%ymm1,%%ymm0", 0, 0); Y("vpermpd $0x72,(%%rsi),%%ymm0", 0, 0); Y("vperm2f128 $0x21,%%ymm1,%%ymm0,%%ymm0", 0, 0); Y("vperm2i128 $0x83,(%%rsi),%%ymm1,%%ymm0", 0, 0);
	Y("vinsertf128 $1,%%xmm1,%%ymm0,%%ymm0", 0, 0); Y("vinserti128 $0,(%%rsi),%%ymm1,%%ymm0", 0, 0); Y("vextractf128 $1,%%ymm1,%%xmm0", 0, 0); Y("vextracti128 $1,%%ymm1,(%%rsi)", 0, 0); Y("vextracti128 $0,%%ymm1,%%xmm0", 0, 0);
	Y("vpblendvb %%ymm0,(%%rsi),%%ymm1,%%ymm0", 0, 0); Y("vblendvps %%ymm1,%%ymm0,%%ymm1,%%ymm0", 0, 0); Y("vblendvpd %%xmm0,(%%rsi),%%xmm1,%%xmm0", 0, 0); Y("vptest %%ymm1,%%ymm0", 0, 0x8d5); Y("vptest %%ymm0,%%ymm0", 0, 0x8d5); Y("vptest (%%rsi),%%xmm0", 0, 0x8d5);
	Y("vpmovmskb %%ymm0,%%eax", 0, 0); Y("vpmovmskb %%xmm0,%%ecx", 0, 0); Y("vmovmskps %%ymm0,%%eax", 0, 0); Y("vmovmskpd %%ymm1,%%ecx", 0, 0);
	Y("vmovd %%eax,%%xmm0", 0, 0); Y("vmovq %%rcx,%%xmm0", 0, 0); Y("vmovd %%xmm1,%%eax", 0, 0); Y("vmovq %%xmm1,%%rax", 0, 0); Y("vmovq %%xmm1,%%xmm0", 0, 0); Y("vmovq (%%rsi),%%xmm0", 0, 0); Y("vmovq %%xmm0,8(%%rsi)", 0, 0);
	Y("vmovss %%xmm1,%%xmm0,%%xmm0", 0, 0); Y("vmovss 4(%%rsi),%%xmm0", 0, 0); Y("vmovsd %%xmm0,8(%%rsi)", 0, 0); Y("vmovsd %%xmm1,%%xmm0,%%xmm0", 0, 0); Y("vmovlps 8(%%rsi),%%xmm1,%%xmm0", 0, 0); Y("vmovhpd (%%rsi),%%xmm1,%%xmm0", 0, 0); Y("vmovhlps %%xmm1,%%xmm0,%%xmm0", 0, 0); Y("vmovlhps %%xmm1,%%xmm0,%%xmm0", 0, 0); Y("vmovhps %%xmm0,(%%rsi)", 0, 0);
	Y("vmovdqa %%xmm1,%%xmm0", 0, 0); Y("vmovdqu %%ymm0,(%%rsi)", 0, 0); Y("vmovntdq %%ymm0,(%%rsi)", 0, 0); Y("vlddqu (%%rsi),%%ymm0", 0, 0); Y("vmovntdqa (%%rsi),%%ymm0", 0, 0); Y("vmovups %%xmm0,8(%%rsi)", 0, 0); Y("vzeroupper", 0, 0); Y("vzeroall", 0, 0); Y("paddd %%xmm1,%%xmm0", 0, 0);
	Y("vpinsrb $9,%%eax,%%xmm1,%%xmm0", 0, 0); Y("vpinsrw $6,(%%rsi),%%xmm1,%%xmm0", 0, 0); Y("vpinsrd $2,%%ecx,%%xmm1,%%xmm0", 0, 0); Y("vpinsrq $1,(%%rsi),%%xmm1,%%xmm0", 0, 0); Y("vpextrb $7,%%xmm0,%%eax", 0, 0); Y("vpextrw $5,%%xmm0,%%ecx", 0, 0); Y("vpextrq $1,%%xmm0,(%%rsi)", 0, 0); Y("vextractps $2,%%xmm0,%%eax", 0, 0); Y("vinsertps $0x9a,%%xmm1,%%xmm0,%%xmm0", 0, 0); Y("vinsertps $0xda,(%%rsi),%%xmm1,%%xmm0", 0, 0); Y("vphminposuw %%xmm1,%%xmm0", 0, 0);
	Y("vmaskmovps (%%rsi),%%ymm1,%%ymm0", 0, 0); Y("vmaskmovpd (%%rsi),%%xmm1,%%xmm0", 0, 0); Y("vpmaskmovd %%ymm0,%%ymm1,(%%rsi)", 0, 0); Y("vpmaskmovq %%xmm0,%%xmm1,(%%rsi)", 0, 0); Y("vpmaskmovq (%%rsi),%%ymm1,%%ymm0", 0, 0);
	Y("vpslld $29,%%ymm1,%%ymm12; vpsrld $29,%%ymm12,%%ymm12; vpslld $31,%%ymm1,%%ymm9; vpgatherdd %%ymm9,(%%rsi,%%ymm12,4),%%ymm0; vmovdqa %%ymm9,%%ymm1", 0, 0);
	Y("vpsrlq $62,%%ymm1,%%ymm12; vpsllq $63,%%ymm1,%%ymm9; vgatherqpd %%ymm9,(%%rsi,%%ymm12,8),%%ymm0; vmovdqa %%ymm9,%%ymm1", 0, 0);
	Y("vpsrlq $61,%%ymm1,%%ymm12; vpsllq $63,%%xmm1,%%xmm9; vpgatherqd %%xmm9,(%%rsi,%%ymm12,4),%%xmm0; vmovdqa %%ymm9,%%ymm1", 0, 0);
	Y("vpsrld $30,%%xmm1,%%xmm12; vpsllq $63,%%ymm1,%%ymm9; vpgatherdq %%ymm9,(%%rsi,%%xmm12,8),%%ymm0; vmovdqa %%ymm9,%%ymm1", 0, 0);
}
#define G2(OP, MASK) G(OP "l %%edx,%%ecx,%%eax", MASK); G(OP "q %%rdx,%%rcx,%%rax", MASK); G(OP "q (%%rsi),%%rcx,%%rax", MASK)
static void bits(void)
{
	G2("andn", 0x8c1); G2("pdep", ALL); G2("pext", ALL); G2("mulx", ALL);
	G("blsil %%edx,%%eax", 0x8c1); G("blsiq (%%rsi),%%rax", 0x8c1); G("blsrl %%edx,%%eax", 0x8c1); G("blsrq %%rdx,%%rax", 0x8c1); G("blsmskl %%edx,%%eax", 0x8c1); G("blsmskq %%rdx,%%rax", 0x8c1); G("blsrl %%eax,%%eax", 0x8c1);
	G("bzhil %%ecx,%%edx,%%eax", 0x8c1); G("bzhiq %%rcx,%%rdx,%%rax", 0x8c1); G("bextrl %%ecx,%%edx,%%eax", 0x841); G("bextrq %%rcx,(%%rsi),%%rax", 0x841); G("and $0x3f3f,%%ecx; bextrq %%rcx,%%rdx,%%rax", 0x841);
	G("shlxl %%ecx,%%edx,%%eax", ALL); G("shlxq %%rcx,(%%rsi),%%rax", ALL); G("shrxl %%ecx,%%edx,%%eax", ALL); G("shrxq %%rcx,%%rdx,%%rax", ALL); G("sarxl %%ecx,%%edx,%%eax", ALL); G("sarxq %%rcx,%%rdx,%%rax", ALL); G("rorx $7,%%edx,%%eax", ALL); G("rorx $43,(%%rsi),%%rax", ALL);
	G("adcxl %%edx,%%eax", ALL); G("adcxq (%%rsi),%%rax", ALL); G("adoxl %%edx,%%eax", ALL); G("adoxq %%rdx,%%rax", ALL); G("adoxq %%rdx,%%rax; adcxq %%rcx,%%rax; adoxl %%ecx,%%edx", ALL);
	G("movbe (%%rsi),%%eax", ALL); G("movbe (%%rsi),%%rdx", ALL); G("movbe (%%rsi),%%ax", ALL); G("movbe %%rcx,(%%rsi)", ALL); G("movbe %%dx,(%%rsi)", ALL);
	G("tzcntl %%edx,%%eax", 0x41); G("tzcntq (%%rsi),%%rax", 0x41); G("lzcntl %%edx,%%eax", 0x41); G("lzcntq %%rdx,%%rax", 0x41); G("tzcntw %%dx,%%ax", 0x41); G("lzcntw %%dx,%%ax", 0x41);
}
int main(int argc, char **argv)
{
	only = argc > 1 ? argv[1] : 0;
	bits();
	wholes();
	numbers();
	return 0;
}
