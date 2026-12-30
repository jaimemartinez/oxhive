// Own
// Every instruction with a VEX prefix that a processor with AVX2, FMA, F16C, BMI1, BMI2, AES, PCLMULQDQ, SHA, VAES and VPCLMULQDQ has, each with a few numbers. One that is not known does not stop the others: it is said by its name.
#include <setjmp.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

typedef struct { uint64_t v[11][4], from[8], a, b, c, d, flags; } __attribute__((aligned(32))) all;
static all in, out;
__attribute__((used)) static uint32_t round_ = 0x1f80;
static sigjmp_buf back;
static void wrong(int s) { siglongjmp(back, s); }
static uint64_t some(void) { static uint64_t s = 88172645463325252; s ^= s << 13; s ^= s >> 7; s ^= s << 17; return s; }

/* rsi: memory that is read and written; rcx: a good MXCSR; rdi: as rsi, for the one that asks for it. */
asm(".text\nenter:\n"
	"push %rbx\n mov %rdi,%r8\n"
	"vmovaps (%r8),%ymm0\n vmovaps 32(%r8),%ymm1\n vmovaps 64(%r8),%ymm2\n vmovaps 96(%r8),%ymm3\n vmovaps 128(%r8),%ymm4\n vmovaps 160(%r8),%ymm10\n vmovaps 192(%r8),%ymm11\n"
	"lea 352(%r8),%rsi\n mov %rsi,%rdi\n lea round_(%rip),%rcx\n ldmxcsr (%rcx)\n mov %rdx,%r9\n mov 416(%r8),%rax\n mov 424(%r8),%rbx\n mov 440(%r8),%rdx\n"
	"push $0x202\n popfq\n jmp *%r9\n"
	"leave_:\n pushfq\n pop 448(%r8)\n"
	"vmovaps %ymm0,(%r8)\n vmovaps %ymm1,32(%r8)\n vmovaps %ymm2,64(%r8)\n vmovaps %ymm3,96(%r8)\n vmovaps %ymm4,128(%r8)\n vmovaps %ymm10,160(%r8)\n vmovaps %ymm11,192(%r8)\n"
	"mov %rax,416(%r8)\n mov %rbx,424(%r8)\n mov %rdx,440(%r8)\n vzeroupper\n pop %rbx\n ret\n");
void enter(all *, void *, void *);

/* Name, what is done, and the flags that the manual says. */
#define EACH \
	O("sha1nexte %xmm2,%xmm1", 0) O("sha1nexte (%rsi),%xmm10", 0) O("sha1msg1 %xmm2,%xmm1", 0) O("sha1msg1 (%rsi),%xmm10", 0) \
	O("sha1msg2 %xmm2,%xmm1", 0) O("sha1msg2 (%rsi),%xmm10", 0) O("sha256rnds2 %xmm2,%xmm1", 0) O("sha256rnds2 (%rsi),%xmm10", 0) \
	O("sha256msg1 %xmm2,%xmm1", 0) O("sha256msg1 (%rsi),%xmm10", 0) O("sha256msg2 %xmm2,%xmm1", 0) O("sha256msg2 (%rsi),%xmm10", 0) \
	O("sha1rnds4 $0,%xmm2,%xmm1", 0) O("sha1rnds4 $1,%xmm2,%xmm1", 0) O("sha1rnds4 $2,%xmm2,%xmm1", 0) O("sha1rnds4 $3,%xmm2,%xmm1", 0) \
	O("sha1rnds4 $2,(%rsi),%xmm10", 0) O("vaesenc %ymm2,%ymm1,%ymm0", 0) O("vaesenc (%rsi),%ymm11,%ymm10", 0) O("vaesenclast %ymm2,%ymm1,%ymm0", 0) \
	O("vaesenclast (%rsi),%ymm11,%ymm10", 0) O("vaesdec %ymm2,%ymm1,%ymm0", 0) O("vaesdec (%rsi),%ymm11,%ymm10", 0) O("vaesdeclast %ymm2,%ymm1,%ymm0", 0) \
	O("vaesdeclast (%rsi),%ymm11,%ymm10", 0) O("vpclmulqdq $0,%ymm2,%ymm1,%ymm0", 0) O("vpclmulqdq $1,%ymm2,%ymm1,%ymm0", 0) O("vpclmulqdq $16,%ymm2,%ymm1,%ymm0", 0) \
	O("vpclmulqdq $17,%ymm2,%ymm1,%ymm0", 0) \
	O("vaddpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vaddpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vaddpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vaddpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vaddps %xmm2,%xmm1,%xmm0", 0x8d5) O("vaddps (%rsi),%xmm11,%xmm10", 0x8d5) O("vaddps %ymm2,%ymm1,%ymm0", 0x8d5) O("vaddps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vaddsubpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vaddsubpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vaddsubpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vaddsubpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vaddsubps %xmm2,%xmm1,%xmm0", 0x8d5) O("vaddsubps (%rsi),%xmm11,%xmm10", 0x8d5) O("vaddsubps %ymm2,%ymm1,%ymm0", 0x8d5) O("vaddsubps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vandnpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vandnpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vandnpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vandnpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vandnps %xmm2,%xmm1,%xmm0", 0x8d5) O("vandnps (%rsi),%xmm11,%xmm10", 0x8d5) O("vandnps %ymm2,%ymm1,%ymm0", 0x8d5) O("vandnps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vandpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vandpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vandpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vandpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vandps %xmm2,%xmm1,%xmm0", 0x8d5) O("vandps (%rsi),%xmm11,%xmm10", 0x8d5) O("vandps %ymm2,%ymm1,%ymm0", 0x8d5) O("vandps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vdivpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vdivpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vdivpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vdivpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vdivps %xmm2,%xmm1,%xmm0", 0x8d5) O("vdivps (%rsi),%xmm11,%xmm10", 0x8d5) O("vdivps %ymm2,%ymm1,%ymm0", 0x8d5) O("vdivps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vhaddpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vhaddpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vhaddpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vhaddpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vhaddps %xmm2,%xmm1,%xmm0", 0x8d5) O("vhaddps (%rsi),%xmm11,%xmm10", 0x8d5) O("vhaddps %ymm2,%ymm1,%ymm0", 0x8d5) O("vhaddps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vhsubpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vhsubpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vhsubpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vhsubpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vhsubps %xmm2,%xmm1,%xmm0", 0x8d5) O("vhsubps (%rsi),%xmm11,%xmm10", 0x8d5) O("vhsubps %ymm2,%ymm1,%ymm0", 0x8d5) O("vhsubps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vmaxpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vmaxpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vmaxpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vmaxpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vmaxps %xmm2,%xmm1,%xmm0", 0x8d5) O("vmaxps (%rsi),%xmm11,%xmm10", 0x8d5) O("vmaxps %ymm2,%ymm1,%ymm0", 0x8d5) O("vmaxps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vminpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vminpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vminpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vminpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vminps %xmm2,%xmm1,%xmm0", 0x8d5) O("vminps (%rsi),%xmm11,%xmm10", 0x8d5) O("vminps %ymm2,%ymm1,%ymm0", 0x8d5) O("vminps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vmulpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vmulpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vmulpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vmulpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vmulps %xmm2,%xmm1,%xmm0", 0x8d5) O("vmulps (%rsi),%xmm11,%xmm10", 0x8d5) O("vmulps %ymm2,%ymm1,%ymm0", 0x8d5) O("vmulps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vorpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vorpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vorpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vorpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vorps %xmm2,%xmm1,%xmm0", 0x8d5) O("vorps (%rsi),%xmm11,%xmm10", 0x8d5) O("vorps %ymm2,%ymm1,%ymm0", 0x8d5) O("vorps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vsubpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vsubpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vsubpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vsubpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vsubps %xmm2,%xmm1,%xmm0", 0x8d5) O("vsubps (%rsi),%xmm11,%xmm10", 0x8d5) O("vsubps %ymm2,%ymm1,%ymm0", 0x8d5) O("vsubps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vunpckhpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vunpckhpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vunpckhpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vunpckhpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vunpckhps %xmm2,%xmm1,%xmm0", 0x8d5) O("vunpckhps (%rsi),%xmm11,%xmm10", 0x8d5) O("vunpckhps %ymm2,%ymm1,%ymm0", 0x8d5) O("vunpckhps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vunpcklpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vunpcklpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vunpcklpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vunpcklpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vunpcklps %xmm2,%xmm1,%xmm0", 0x8d5) O("vunpcklps (%rsi),%xmm11,%xmm10", 0x8d5) O("vunpcklps %ymm2,%ymm1,%ymm0", 0x8d5) O("vunpcklps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vxorpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vxorpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vxorpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vxorpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vxorps %xmm2,%xmm1,%xmm0", 0x8d5) O("vxorps (%rsi),%xmm11,%xmm10", 0x8d5) O("vxorps %ymm2,%ymm1,%ymm0", 0x8d5) O("vxorps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpermilpd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpermilpd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpermilpd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpermilpd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpermilps %xmm2,%xmm1,%xmm0", 0x8d5) O("vpermilps (%rsi),%xmm11,%xmm10", 0x8d5) O("vpermilps %ymm2,%ymm1,%ymm0", 0x8d5) O("vpermilps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpackssdw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpackssdw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpackssdw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpackssdw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpacksswb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpacksswb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpacksswb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpacksswb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpackusdw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpackusdw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpackusdw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpackusdw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpackuswb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpackuswb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpackuswb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpackuswb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpaddb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpaddb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpaddb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpaddb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpaddd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpaddd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpaddd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpaddd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpaddq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpaddq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpaddq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpaddq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpaddsb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpaddsb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpaddsb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpaddsb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpaddsw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpaddsw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpaddsw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpaddsw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpaddusb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpaddusb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpaddusb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpaddusb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpaddusw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpaddusw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpaddusw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpaddusw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpaddw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpaddw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpaddw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpaddw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpand %xmm2,%xmm1,%xmm0", 0x8d5) O("vpand (%rsi),%xmm11,%xmm10", 0x8d5) O("vpand %ymm2,%ymm1,%ymm0", 0x8d5) O("vpand (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpandn %xmm2,%xmm1,%xmm0", 0x8d5) O("vpandn (%rsi),%xmm11,%xmm10", 0x8d5) O("vpandn %ymm2,%ymm1,%ymm0", 0x8d5) O("vpandn (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpavgb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpavgb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpavgb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpavgb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpavgw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpavgw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpavgw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpavgw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpcmpeqb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpcmpeqb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpcmpeqb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpcmpeqb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpcmpeqd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpcmpeqd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpcmpeqd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpcmpeqd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpcmpeqq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpcmpeqq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpcmpeqq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpcmpeqq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpcmpeqw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpcmpeqw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpcmpeqw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpcmpeqw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpcmpgtb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpcmpgtb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpcmpgtb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpcmpgtb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpcmpgtd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpcmpgtd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpcmpgtd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpcmpgtd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpcmpgtq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpcmpgtq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpcmpgtq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpcmpgtq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpcmpgtw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpcmpgtw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpcmpgtw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpcmpgtw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vphaddd %xmm2,%xmm1,%xmm0", 0x8d5) O("vphaddd (%rsi),%xmm11,%xmm10", 0x8d5) O("vphaddd %ymm2,%ymm1,%ymm0", 0x8d5) O("vphaddd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vphaddsw %xmm2,%xmm1,%xmm0", 0x8d5) O("vphaddsw (%rsi),%xmm11,%xmm10", 0x8d5) O("vphaddsw %ymm2,%ymm1,%ymm0", 0x8d5) O("vphaddsw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vphaddw %xmm2,%xmm1,%xmm0", 0x8d5) O("vphaddw (%rsi),%xmm11,%xmm10", 0x8d5) O("vphaddw %ymm2,%ymm1,%ymm0", 0x8d5) O("vphaddw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vphsubd %xmm2,%xmm1,%xmm0", 0x8d5) O("vphsubd (%rsi),%xmm11,%xmm10", 0x8d5) O("vphsubd %ymm2,%ymm1,%ymm0", 0x8d5) O("vphsubd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vphsubsw %xmm2,%xmm1,%xmm0", 0x8d5) O("vphsubsw (%rsi),%xmm11,%xmm10", 0x8d5) O("vphsubsw %ymm2,%ymm1,%ymm0", 0x8d5) O("vphsubsw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vphsubw %xmm2,%xmm1,%xmm0", 0x8d5) O("vphsubw (%rsi),%xmm11,%xmm10", 0x8d5) O("vphsubw %ymm2,%ymm1,%ymm0", 0x8d5) O("vphsubw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmaddubsw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmaddubsw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmaddubsw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmaddubsw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmaddwd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmaddwd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmaddwd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmaddwd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmaxsb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmaxsb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmaxsb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmaxsb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmaxsd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmaxsd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmaxsd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmaxsd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmaxsw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmaxsw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmaxsw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmaxsw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmaxub %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmaxub (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmaxub %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmaxub (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmaxud %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmaxud (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmaxud %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmaxud (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmaxuw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmaxuw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmaxuw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmaxuw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpminsb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpminsb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpminsb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpminsb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpminsd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpminsd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpminsd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpminsd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpminsw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpminsw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpminsw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpminsw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpminub %xmm2,%xmm1,%xmm0", 0x8d5) O("vpminub (%rsi),%xmm11,%xmm10", 0x8d5) O("vpminub %ymm2,%ymm1,%ymm0", 0x8d5) O("vpminub (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpminud %xmm2,%xmm1,%xmm0", 0x8d5) O("vpminud (%rsi),%xmm11,%xmm10", 0x8d5) O("vpminud %ymm2,%ymm1,%ymm0", 0x8d5) O("vpminud (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpminuw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpminuw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpminuw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpminuw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmuldq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmuldq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmuldq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmuldq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmulhrsw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmulhrsw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmulhrsw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmulhrsw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmulhuw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmulhuw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmulhuw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmulhuw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmulhw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmulhw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmulhw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmulhw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmulld %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmulld (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmulld %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmulld (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmullw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmullw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmullw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmullw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpmuludq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpmuludq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpmuludq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpmuludq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpor %xmm2,%xmm1,%xmm0", 0x8d5) O("vpor (%rsi),%xmm11,%xmm10", 0x8d5) O("vpor %ymm2,%ymm1,%ymm0", 0x8d5) O("vpor (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsadbw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsadbw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsadbw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsadbw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpshufb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpshufb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpshufb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpshufb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsignb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsignb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsignb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsignb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsignd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsignd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsignd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsignd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsignw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsignw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsignw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsignw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsllvd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsllvd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsllvd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsllvd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsllvq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsllvq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsllvq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsllvq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsravd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsravd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsravd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsravd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsrlvd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsrlvd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsrlvd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsrlvd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsrlvq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsrlvq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsrlvq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsrlvq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsubb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsubb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsubb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsubb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsubd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsubd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsubd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsubd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsubq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsubq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsubq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsubq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsubsb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsubsb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsubsb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsubsb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsubsw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsubsw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsubsw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsubsw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsubusb %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsubusb (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsubusb %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsubusb (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsubusw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsubusw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsubusw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsubusw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsubw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsubw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsubw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpsubw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpunpckhbw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpunpckhbw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpunpckhbw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpunpckhbw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpunpckhdq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpunpckhdq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpunpckhdq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpunpckhdq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpunpckhqdq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpunpckhqdq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpunpckhqdq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpunpckhqdq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpunpckhwd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpunpckhwd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpunpckhwd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpunpckhwd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpunpcklbw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpunpcklbw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpunpcklbw %ymm2,%ymm1,%ymm0", 0x8d5) O("vpunpcklbw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpunpckldq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpunpckldq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpunpckldq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpunpckldq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpunpcklqdq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpunpcklqdq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpunpcklqdq %ymm2,%ymm1,%ymm0", 0x8d5) O("vpunpcklqdq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpunpcklwd %xmm2,%xmm1,%xmm0", 0x8d5) O("vpunpcklwd (%rsi),%xmm11,%xmm10", 0x8d5) O("vpunpcklwd %ymm2,%ymm1,%ymm0", 0x8d5) O("vpunpcklwd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpxor %xmm2,%xmm1,%xmm0", 0x8d5) O("vpxor (%rsi),%xmm11,%xmm10", 0x8d5) O("vpxor %ymm2,%ymm1,%ymm0", 0x8d5) O("vpxor (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vaddss %xmm2,%xmm1,%xmm0", 0x8d5) O("vaddss (%rsi),%xmm11,%xmm10", 0x8d5) O("vaddsd %xmm2,%xmm1,%xmm0", 0x8d5) O("vaddsd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vdivss %xmm2,%xmm1,%xmm0", 0x8d5) O("vdivss (%rsi),%xmm11,%xmm10", 0x8d5) O("vdivsd %xmm2,%xmm1,%xmm0", 0x8d5) O("vdivsd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vmaxss %xmm2,%xmm1,%xmm0", 0x8d5) O("vmaxss (%rsi),%xmm11,%xmm10", 0x8d5) O("vmaxsd %xmm2,%xmm1,%xmm0", 0x8d5) O("vmaxsd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vminss %xmm2,%xmm1,%xmm0", 0x8d5) O("vminss (%rsi),%xmm11,%xmm10", 0x8d5) O("vminsd %xmm2,%xmm1,%xmm0", 0x8d5) O("vminsd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vmulss %xmm2,%xmm1,%xmm0", 0x8d5) O("vmulss (%rsi),%xmm11,%xmm10", 0x8d5) O("vmulsd %xmm2,%xmm1,%xmm0", 0x8d5) O("vmulsd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vsubss %xmm2,%xmm1,%xmm0", 0x8d5) O("vsubss (%rsi),%xmm11,%xmm10", 0x8d5) O("vsubsd %xmm2,%xmm1,%xmm0", 0x8d5) O("vsubsd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vsqrtss %xmm2,%xmm1,%xmm0", 0x8d5) O("vsqrtss (%rsi),%xmm11,%xmm10", 0x8d5) O("vsqrtsd %xmm2,%xmm1,%xmm0", 0x8d5) O("vsqrtsd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vrcpss %xmm2,%xmm1,%xmm0", 0x8d5) O("vrcpss (%rsi),%xmm11,%xmm10", 0x8d5) O("vrsqrtss %xmm2,%xmm1,%xmm0", 0x8d5) O("vrsqrtss (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vcvtss2sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vcvtss2sd (%rsi),%xmm11,%xmm10", 0x8d5) O("vcvtsd2ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vcvtsd2ss (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vaesenc %xmm2,%xmm1,%xmm0", 0x8d5) O("vaesenc (%rsi),%xmm11,%xmm10", 0x8d5) O("vaesenclast %xmm2,%xmm1,%xmm0", 0x8d5) O("vaesenclast (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vaesdec %xmm2,%xmm1,%xmm0", 0x8d5) O("vaesdec (%rsi),%xmm11,%xmm10", 0x8d5) O("vaesdeclast %xmm2,%xmm1,%xmm0", 0x8d5) O("vaesdeclast (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfmadd132ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd132ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmadd132sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd132sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfmadd213ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd213ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmadd213sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd213sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfmadd231ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd231ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmadd231sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd231sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfmsub132ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub132ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsub132sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub132sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfmsub213ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub213ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsub213sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub213sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfmsub231ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub231ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsub231sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub231sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfnmadd132ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd132ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmadd132sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd132sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfnmadd213ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd213ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmadd213sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd213sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfnmadd231ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd231ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmadd231sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd231sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfnmsub132ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub132ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmsub132sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub132sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfnmsub213ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub213ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmsub213sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub213sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfnmsub231ss %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub231ss (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmsub231sd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub231sd (%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vfmadd132ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd132ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmadd132ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmadd132ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmadd132pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd132pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmadd132pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmadd132pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmadd213ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd213ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmadd213ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmadd213ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmadd213pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd213pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmadd213pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmadd213pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmadd231ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd231ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmadd231ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmadd231ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmadd231pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmadd231pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmadd231pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmadd231pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsub132ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub132ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsub132ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsub132ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsub132pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub132pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsub132pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsub132pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsub213ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub213ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsub213ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsub213ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsub213pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub213pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsub213pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsub213pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsub231ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub231ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsub231ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsub231ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsub231pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsub231pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsub231pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsub231pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmadd132ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd132ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmadd132ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmadd132ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmadd132pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd132pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmadd132pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmadd132pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmadd213ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd213ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmadd213ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmadd213ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmadd213pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd213pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmadd213pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmadd213pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmadd231ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd231ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmadd231ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmadd231ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmadd231pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmadd231pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmadd231pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmadd231pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmsub132ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub132ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmsub132ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmsub132ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmsub132pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub132pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmsub132pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmsub132pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmsub213ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub213ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmsub213ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmsub213ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmsub213pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub213pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmsub213pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmsub213pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmsub231ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub231ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmsub231ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmsub231ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfnmsub231pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfnmsub231pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfnmsub231pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfnmsub231pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmaddsub132ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmaddsub132ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmaddsub132ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmaddsub132ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmaddsub132pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmaddsub132pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmaddsub132pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmaddsub132pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmaddsub213ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmaddsub213ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmaddsub213ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmaddsub213ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmaddsub213pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmaddsub213pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmaddsub213pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmaddsub213pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmaddsub231ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmaddsub231ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmaddsub231ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmaddsub231ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmaddsub231pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmaddsub231pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmaddsub231pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmaddsub231pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsubadd132ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsubadd132ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsubadd132ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsubadd132ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsubadd132pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsubadd132pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsubadd132pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsubadd132pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsubadd213ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsubadd213ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsubadd213ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsubadd213ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsubadd213pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsubadd213pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsubadd213pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsubadd213pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsubadd231ps %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsubadd231ps (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsubadd231ps %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsubadd231ps (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vfmsubadd231pd %xmm2,%xmm1,%xmm0", 0x8d5) O("vfmsubadd231pd (%rsi),%xmm11,%xmm10", 0x8d5) O("vfmsubadd231pd %ymm2,%ymm1,%ymm0", 0x8d5) O("vfmsubadd231pd (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vmovapd %xmm2,%xmm0", 0x8d5) O("vmovapd (%rsi),%xmm10", 0x8d5) O("vmovapd %ymm2,%ymm0", 0x8d5) O("vmovapd (%rsi),%ymm10", 0x8d5) \
	O("vmovaps %xmm2,%xmm0", 0x8d5) O("vmovaps (%rsi),%xmm10", 0x8d5) O("vmovaps %ymm2,%ymm0", 0x8d5) O("vmovaps (%rsi),%ymm10", 0x8d5) \
	O("vmovdqa %xmm2,%xmm0", 0x8d5) O("vmovdqa (%rsi),%xmm10", 0x8d5) O("vmovdqa %ymm2,%ymm0", 0x8d5) O("vmovdqa (%rsi),%ymm10", 0x8d5) \
	O("vmovdqu %xmm2,%xmm0", 0x8d5) O("vmovdqu (%rsi),%xmm10", 0x8d5) O("vmovdqu %ymm2,%ymm0", 0x8d5) O("vmovdqu (%rsi),%ymm10", 0x8d5) \
	O("vmovupd %xmm2,%xmm0", 0x8d5) O("vmovupd (%rsi),%xmm10", 0x8d5) O("vmovupd %ymm2,%ymm0", 0x8d5) O("vmovupd (%rsi),%ymm10", 0x8d5) \
	O("vmovups %xmm2,%xmm0", 0x8d5) O("vmovups (%rsi),%xmm10", 0x8d5) O("vmovups %ymm2,%ymm0", 0x8d5) O("vmovups (%rsi),%ymm10", 0x8d5) \
	O("vmovddup %xmm2,%xmm0", 0x8d5) O("vmovddup (%rsi),%xmm10", 0x8d5) O("vmovddup %ymm2,%ymm0", 0x8d5) O("vmovddup (%rsi),%ymm10", 0x8d5) \
	O("vmovshdup %xmm2,%xmm0", 0x8d5) O("vmovshdup (%rsi),%xmm10", 0x8d5) O("vmovshdup %ymm2,%ymm0", 0x8d5) O("vmovshdup (%rsi),%ymm10", 0x8d5) \
	O("vmovsldup %xmm2,%xmm0", 0x8d5) O("vmovsldup (%rsi),%xmm10", 0x8d5) O("vmovsldup %ymm2,%ymm0", 0x8d5) O("vmovsldup (%rsi),%ymm10", 0x8d5) \
	O("vsqrtpd %xmm2,%xmm0", 0x8d5) O("vsqrtpd (%rsi),%xmm10", 0x8d5) O("vsqrtpd %ymm2,%ymm0", 0x8d5) O("vsqrtpd (%rsi),%ymm10", 0x8d5) \
	O("vsqrtps %xmm2,%xmm0", 0x8d5) O("vsqrtps (%rsi),%xmm10", 0x8d5) O("vsqrtps %ymm2,%ymm0", 0x8d5) O("vsqrtps (%rsi),%ymm10", 0x8d5) \
	O("vrcpps %xmm2,%xmm0", 0x8d5) O("vrcpps (%rsi),%xmm10", 0x8d5) O("vrcpps %ymm2,%ymm0", 0x8d5) O("vrcpps (%rsi),%ymm10", 0x8d5) \
	O("vrsqrtps %xmm2,%xmm0", 0x8d5) O("vrsqrtps (%rsi),%xmm10", 0x8d5) O("vrsqrtps %ymm2,%ymm0", 0x8d5) O("vrsqrtps (%rsi),%ymm10", 0x8d5) \
	O("vpabsb %xmm2,%xmm0", 0x8d5) O("vpabsb (%rsi),%xmm10", 0x8d5) O("vpabsb %ymm2,%ymm0", 0x8d5) O("vpabsb (%rsi),%ymm10", 0x8d5) \
	O("vpabsd %xmm2,%xmm0", 0x8d5) O("vpabsd (%rsi),%xmm10", 0x8d5) O("vpabsd %ymm2,%ymm0", 0x8d5) O("vpabsd (%rsi),%ymm10", 0x8d5) \
	O("vpabsw %xmm2,%xmm0", 0x8d5) O("vpabsw (%rsi),%xmm10", 0x8d5) O("vpabsw %ymm2,%ymm0", 0x8d5) O("vpabsw (%rsi),%ymm10", 0x8d5) \
	O("vptest %xmm2,%xmm0", 0x8d5) O("vptest (%rsi),%xmm10", 0x8d5) O("vptest %ymm2,%ymm0", 0x8d5) O("vptest (%rsi),%ymm10", 0x8d5) \
	O("vtestpd %xmm2,%xmm0", 0x8d5) O("vtestpd (%rsi),%xmm10", 0x8d5) O("vtestpd %ymm2,%ymm0", 0x8d5) O("vtestpd (%rsi),%ymm10", 0x8d5) \
	O("vtestps %xmm2,%xmm0", 0x8d5) O("vtestps (%rsi),%xmm10", 0x8d5) O("vtestps %ymm2,%ymm0", 0x8d5) O("vtestps (%rsi),%ymm10", 0x8d5) \
	O("vcvtdq2ps %xmm2,%xmm0", 0x8d5) O("vcvtdq2ps (%rsi),%xmm10", 0x8d5) O("vcvtdq2ps %ymm2,%ymm0", 0x8d5) O("vcvtdq2ps (%rsi),%ymm10", 0x8d5) \
	O("vcvtps2dq %xmm2,%xmm0", 0x8d5) O("vcvtps2dq (%rsi),%xmm10", 0x8d5) O("vcvtps2dq %ymm2,%ymm0", 0x8d5) O("vcvtps2dq (%rsi),%ymm10", 0x8d5) \
	O("vcvttps2dq %xmm2,%xmm0", 0x8d5) O("vcvttps2dq (%rsi),%xmm10", 0x8d5) O("vcvttps2dq %ymm2,%ymm0", 0x8d5) O("vcvttps2dq (%rsi),%ymm10", 0x8d5) \
	O("vphminposuw %xmm2,%xmm0", 0x8d5) O("vphminposuw (%rsi),%xmm10", 0x8d5) O("vaesimc %xmm2,%xmm0", 0x8d5) O("vaesimc (%rsi),%xmm10", 0x8d5) \
	O("vcomisd %xmm2,%xmm0", 0x8d5) O("vcomisd (%rsi),%xmm10", 0x8d5) O("vcomiss %xmm2,%xmm0", 0x8d5) O("vcomiss (%rsi),%xmm10", 0x8d5) \
	O("vucomisd %xmm2,%xmm0", 0x8d5) O("vucomisd (%rsi),%xmm10", 0x8d5) O("vucomiss %xmm2,%xmm0", 0x8d5) O("vucomiss (%rsi),%xmm10", 0x8d5) \
	O("vmovq %xmm2,%xmm0", 0x8d5) O("vmovq (%rsi),%xmm10", 0x8d5) O("vcvtdq2pd %xmm2,%xmm0", 0x8d5) O("vcvtdq2pd (%rsi),%xmm10", 0x8d5) \
	O("vcvtdq2pd %xmm2,%ymm0", 0x8d5) O("vcvtdq2pd (%rsi),%ymm10", 0x8d5) O("vcvtps2pd %xmm2,%xmm0", 0x8d5) O("vcvtps2pd (%rsi),%xmm10", 0x8d5) \
	O("vcvtps2pd %xmm2,%ymm0", 0x8d5) O("vcvtps2pd (%rsi),%ymm10", 0x8d5) O("vcvtph2ps %xmm2,%xmm0", 0x8d5) O("vcvtph2ps (%rsi),%xmm10", 0x8d5) \
	O("vcvtph2ps %xmm2,%ymm0", 0x8d5) O("vcvtph2ps (%rsi),%ymm10", 0x8d5) O("vpbroadcastb %xmm2,%xmm0", 0x8d5) O("vpbroadcastb (%rsi),%xmm10", 0x8d5) \
	O("vpbroadcastb %xmm2,%ymm0", 0x8d5) O("vpbroadcastb (%rsi),%ymm10", 0x8d5) O("vpbroadcastd %xmm2,%xmm0", 0x8d5) O("vpbroadcastd (%rsi),%xmm10", 0x8d5) \
	O("vpbroadcastd %xmm2,%ymm0", 0x8d5) O("vpbroadcastd (%rsi),%ymm10", 0x8d5) O("vpbroadcastq %xmm2,%xmm0", 0x8d5) O("vpbroadcastq (%rsi),%xmm10", 0x8d5) \
	O("vpbroadcastq %xmm2,%ymm0", 0x8d5) O("vpbroadcastq (%rsi),%ymm10", 0x8d5) O("vpbroadcastw %xmm2,%xmm0", 0x8d5) O("vpbroadcastw (%rsi),%xmm10", 0x8d5) \
	O("vpbroadcastw %xmm2,%ymm0", 0x8d5) O("vpbroadcastw (%rsi),%ymm10", 0x8d5) O("vbroadcastss %xmm2,%xmm0", 0x8d5) O("vbroadcastss (%rsi),%xmm10", 0x8d5) \
	O("vbroadcastss %xmm2,%ymm0", 0x8d5) O("vbroadcastss (%rsi),%ymm10", 0x8d5) O("vpmovsxbd %xmm2,%xmm0", 0x8d5) O("vpmovsxbd (%rsi),%xmm10", 0x8d5) \
	O("vpmovsxbd %xmm2,%ymm0", 0x8d5) O("vpmovsxbd (%rsi),%ymm10", 0x8d5) O("vpmovsxbq %xmm2,%xmm0", 0x8d5) O("vpmovsxbq (%rsi),%xmm10", 0x8d5) \
	O("vpmovsxbq %xmm2,%ymm0", 0x8d5) O("vpmovsxbq (%rsi),%ymm10", 0x8d5) O("vpmovsxbw %xmm2,%xmm0", 0x8d5) O("vpmovsxbw (%rsi),%xmm10", 0x8d5) \
	O("vpmovsxbw %xmm2,%ymm0", 0x8d5) O("vpmovsxbw (%rsi),%ymm10", 0x8d5) O("vpmovsxdq %xmm2,%xmm0", 0x8d5) O("vpmovsxdq (%rsi),%xmm10", 0x8d5) \
	O("vpmovsxdq %xmm2,%ymm0", 0x8d5) O("vpmovsxdq (%rsi),%ymm10", 0x8d5) O("vpmovsxwd %xmm2,%xmm0", 0x8d5) O("vpmovsxwd (%rsi),%xmm10", 0x8d5) \
	O("vpmovsxwd %xmm2,%ymm0", 0x8d5) O("vpmovsxwd (%rsi),%ymm10", 0x8d5) O("vpmovsxwq %xmm2,%xmm0", 0x8d5) O("vpmovsxwq (%rsi),%xmm10", 0x8d5) \
	O("vpmovsxwq %xmm2,%ymm0", 0x8d5) O("vpmovsxwq (%rsi),%ymm10", 0x8d5) O("vpmovzxbd %xmm2,%xmm0", 0x8d5) O("vpmovzxbd (%rsi),%xmm10", 0x8d5) \
	O("vpmovzxbd %xmm2,%ymm0", 0x8d5) O("vpmovzxbd (%rsi),%ymm10", 0x8d5) O("vpmovzxbq %xmm2,%xmm0", 0x8d5) O("vpmovzxbq (%rsi),%xmm10", 0x8d5) \
	O("vpmovzxbq %xmm2,%ymm0", 0x8d5) O("vpmovzxbq (%rsi),%ymm10", 0x8d5) O("vpmovzxbw %xmm2,%xmm0", 0x8d5) O("vpmovzxbw (%rsi),%xmm10", 0x8d5) \
	O("vpmovzxbw %xmm2,%ymm0", 0x8d5) O("vpmovzxbw (%rsi),%ymm10", 0x8d5) O("vpmovzxdq %xmm2,%xmm0", 0x8d5) O("vpmovzxdq (%rsi),%xmm10", 0x8d5) \
	O("vpmovzxdq %xmm2,%ymm0", 0x8d5) O("vpmovzxdq (%rsi),%ymm10", 0x8d5) O("vpmovzxwd %xmm2,%xmm0", 0x8d5) O("vpmovzxwd (%rsi),%xmm10", 0x8d5) \
	O("vpmovzxwd %xmm2,%ymm0", 0x8d5) O("vpmovzxwd (%rsi),%ymm10", 0x8d5) O("vpmovzxwq %xmm2,%xmm0", 0x8d5) O("vpmovzxwq (%rsi),%xmm10", 0x8d5) \
	O("vpmovzxwq %xmm2,%ymm0", 0x8d5) O("vpmovzxwq (%rsi),%ymm10", 0x8d5) O("vblendpd $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vblendpd $1,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vblendpd $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vblendpd $27,%xmm2,%xmm1,%xmm0", 0x8d5) O("vblendpd $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vblendpd $0,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vblendpd $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vblendpd $17,%ymm2,%ymm1,%ymm0", 0x8d5) O("vblendpd $27,%ymm2,%ymm1,%ymm0", 0x8d5) O("vblendpd $6,(%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vblendps $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vblendps $1,%xmm2,%xmm1,%xmm0", 0x8d5) O("vblendps $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vblendps $27,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vblendps $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vblendps $0,%ymm2,%ymm1,%ymm0", 0x8d5) O("vblendps $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vblendps $17,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vblendps $27,%ymm2,%ymm1,%ymm0", 0x8d5) O("vblendps $6,(%rsi),%ymm11,%ymm10", 0x8d5) O("vcmppd $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmppd $1,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vcmppd $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmppd $27,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmppd $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vcmppd $0,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vcmppd $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vcmppd $17,%ymm2,%ymm1,%ymm0", 0x8d5) O("vcmppd $27,%ymm2,%ymm1,%ymm0", 0x8d5) O("vcmppd $6,(%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vcmpps $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmpps $1,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmpps $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmpps $27,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vcmpps $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vcmpps $0,%ymm2,%ymm1,%ymm0", 0x8d5) O("vcmpps $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vcmpps $17,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vcmpps $27,%ymm2,%ymm1,%ymm0", 0x8d5) O("vcmpps $6,(%rsi),%ymm11,%ymm10", 0x8d5) O("vdpps $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vdpps $1,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vdpps $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vdpps $27,%xmm2,%xmm1,%xmm0", 0x8d5) O("vdpps $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vdpps $0,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vdpps $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vdpps $17,%ymm2,%ymm1,%ymm0", 0x8d5) O("vdpps $27,%ymm2,%ymm1,%ymm0", 0x8d5) O("vdpps $6,(%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vmpsadbw $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vmpsadbw $1,%xmm2,%xmm1,%xmm0", 0x8d5) O("vmpsadbw $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vmpsadbw $27,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vmpsadbw $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vmpsadbw $0,%ymm2,%ymm1,%ymm0", 0x8d5) O("vmpsadbw $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vmpsadbw $17,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vmpsadbw $27,%ymm2,%ymm1,%ymm0", 0x8d5) O("vmpsadbw $6,(%rsi),%ymm11,%ymm10", 0x8d5) O("vpalignr $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpalignr $1,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vpalignr $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpalignr $27,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpalignr $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vpalignr $0,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vpalignr $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vpalignr $17,%ymm2,%ymm1,%ymm0", 0x8d5) O("vpalignr $27,%ymm2,%ymm1,%ymm0", 0x8d5) O("vpalignr $6,(%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpblendd $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpblendd $1,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpblendd $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpblendd $27,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vpblendd $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vpblendd $0,%ymm2,%ymm1,%ymm0", 0x8d5) O("vpblendd $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vpblendd $17,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vpblendd $27,%ymm2,%ymm1,%ymm0", 0x8d5) O("vpblendd $6,(%rsi),%ymm11,%ymm10", 0x8d5) O("vpblendw $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpblendw $1,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vpblendw $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpblendw $27,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpblendw $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vpblendw $0,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vpblendw $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vpblendw $17,%ymm2,%ymm1,%ymm0", 0x8d5) O("vpblendw $27,%ymm2,%ymm1,%ymm0", 0x8d5) O("vpblendw $6,(%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vshufpd $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vshufpd $1,%xmm2,%xmm1,%xmm0", 0x8d5) O("vshufpd $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vshufpd $27,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vshufpd $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vshufpd $0,%ymm2,%ymm1,%ymm0", 0x8d5) O("vshufpd $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vshufpd $17,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vshufpd $27,%ymm2,%ymm1,%ymm0", 0x8d5) O("vshufpd $6,(%rsi),%ymm11,%ymm10", 0x8d5) O("vshufps $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vshufps $1,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vshufps $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vshufps $27,%xmm2,%xmm1,%xmm0", 0x8d5) O("vshufps $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vshufps $0,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vshufps $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vshufps $17,%ymm2,%ymm1,%ymm0", 0x8d5) O("vshufps $27,%ymm2,%ymm1,%ymm0", 0x8d5) O("vshufps $6,(%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vcmpsd $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmpsd $1,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmpsd $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmpsd $27,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vcmpsd $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vcmpss $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmpss $1,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmpss $17,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vcmpss $27,%xmm2,%xmm1,%xmm0", 0x8d5) O("vcmpss $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vdppd $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vdppd $1,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vdppd $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vdppd $27,%xmm2,%xmm1,%xmm0", 0x8d5) O("vdppd $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vroundsd $0,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vroundsd $1,%xmm2,%xmm1,%xmm0", 0x8d5) O("vroundsd $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vroundsd $27,%xmm2,%xmm1,%xmm0", 0x8d5) O("vroundsd $6,(%rsi),%xmm11,%xmm10", 0x8d5) \
	O("vroundss $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vroundss $1,%xmm2,%xmm1,%xmm0", 0x8d5) O("vroundss $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vroundss $27,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vroundss $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vinsertps $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vinsertps $1,%xmm2,%xmm1,%xmm0", 0x8d5) O("vinsertps $17,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vinsertps $27,%xmm2,%xmm1,%xmm0", 0x8d5) O("vinsertps $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vpclmulqdq $0,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpclmulqdq $1,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vpclmulqdq $17,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpclmulqdq $27,%xmm2,%xmm1,%xmm0", 0x8d5) O("vpclmulqdq $6,(%rsi),%xmm11,%xmm10", 0x8d5) O("vpermilpd $0,%xmm2,%xmm0", 0x8d5) \
	O("vpermilpd $2,%xmm2,%xmm0", 0x8d5) O("vpermilpd $74,%xmm2,%xmm0", 0x8d5) O("vpermilpd $9,(%rsi),%xmm10", 0x8d5) O("vpermilpd $0,%ymm2,%ymm0", 0x8d5) \
	O("vpermilpd $2,%ymm2,%ymm0", 0x8d5) O("vpermilpd $74,%ymm2,%ymm0", 0x8d5) O("vpermilpd $9,(%rsi),%ymm10", 0x8d5) O("vpermilps $0,%xmm2,%xmm0", 0x8d5) \
	O("vpermilps $2,%xmm2,%xmm0", 0x8d5) O("vpermilps $74,%xmm2,%xmm0", 0x8d5) O("vpermilps $9,(%rsi),%xmm10", 0x8d5) O("vpermilps $0,%ymm2,%ymm0", 0x8d5) \
	O("vpermilps $2,%ymm2,%ymm0", 0x8d5) O("vpermilps $74,%ymm2,%ymm0", 0x8d5) O("vpermilps $9,(%rsi),%ymm10", 0x8d5) O("vpshufd $0,%xmm2,%xmm0", 0x8d5) \
	O("vpshufd $2,%xmm2,%xmm0", 0x8d5) O("vpshufd $74,%xmm2,%xmm0", 0x8d5) O("vpshufd $9,(%rsi),%xmm10", 0x8d5) O("vpshufd $0,%ymm2,%ymm0", 0x8d5) \
	O("vpshufd $2,%ymm2,%ymm0", 0x8d5) O("vpshufd $74,%ymm2,%ymm0", 0x8d5) O("vpshufd $9,(%rsi),%ymm10", 0x8d5) O("vpshufhw $0,%xmm2,%xmm0", 0x8d5) \
	O("vpshufhw $2,%xmm2,%xmm0", 0x8d5) O("vpshufhw $74,%xmm2,%xmm0", 0x8d5) O("vpshufhw $9,(%rsi),%xmm10", 0x8d5) O("vpshufhw $0,%ymm2,%ymm0", 0x8d5) \
	O("vpshufhw $2,%ymm2,%ymm0", 0x8d5) O("vpshufhw $74,%ymm2,%ymm0", 0x8d5) O("vpshufhw $9,(%rsi),%ymm10", 0x8d5) O("vpshuflw $0,%xmm2,%xmm0", 0x8d5) \
	O("vpshuflw $2,%xmm2,%xmm0", 0x8d5) O("vpshuflw $74,%xmm2,%xmm0", 0x8d5) O("vpshuflw $9,(%rsi),%xmm10", 0x8d5) O("vpshuflw $0,%ymm2,%ymm0", 0x8d5) \
	O("vpshuflw $2,%ymm2,%ymm0", 0x8d5) O("vpshuflw $74,%ymm2,%ymm0", 0x8d5) O("vpshuflw $9,(%rsi),%ymm10", 0x8d5) O("vroundpd $0,%xmm2,%xmm0", 0x8d5) \
	O("vroundpd $1,%xmm2,%xmm0", 0x8d5) O("vroundpd $2,%xmm2,%xmm0", 0x8d5) O("vroundpd $3,%xmm2,%xmm0", 0x8d5) O("vroundpd $4,%xmm2,%xmm0", 0x8d5) \
	O("vroundpd $8,%xmm2,%xmm0", 0x8d5) O("vroundpd $12,%xmm2,%xmm0", 0x8d5) O("vroundpd $9,(%rsi),%xmm10", 0x8d5) O("vroundpd $0,%ymm2,%ymm0", 0x8d5) \
	O("vroundpd $1,%ymm2,%ymm0", 0x8d5) O("vroundpd $2,%ymm2,%ymm0", 0x8d5) O("vroundpd $3,%ymm2,%ymm0", 0x8d5) O("vroundpd $4,%ymm2,%ymm0", 0x8d5) \
	O("vroundpd $8,%ymm2,%ymm0", 0x8d5) O("vroundpd $12,%ymm2,%ymm0", 0x8d5) O("vroundpd $9,(%rsi),%ymm10", 0x8d5) O("vroundps $0,%xmm2,%xmm0", 0x8d5) \
	O("vroundps $1,%xmm2,%xmm0", 0x8d5) O("vroundps $2,%xmm2,%xmm0", 0x8d5) O("vroundps $3,%xmm2,%xmm0", 0x8d5) O("vroundps $4,%xmm2,%xmm0", 0x8d5) \
	O("vroundps $8,%xmm2,%xmm0", 0x8d5) O("vroundps $12,%xmm2,%xmm0", 0x8d5) O("vroundps $9,(%rsi),%xmm10", 0x8d5) O("vroundps $0,%ymm2,%ymm0", 0x8d5) \
	O("vroundps $1,%ymm2,%ymm0", 0x8d5) O("vroundps $2,%ymm2,%ymm0", 0x8d5) O("vroundps $3,%ymm2,%ymm0", 0x8d5) O("vroundps $4,%ymm2,%ymm0", 0x8d5) \
	O("vroundps $8,%ymm2,%ymm0", 0x8d5) O("vroundps $12,%ymm2,%ymm0", 0x8d5) O("vroundps $9,(%rsi),%ymm10", 0x8d5) O("vpcmpestri $0,%xmm2,%xmm0", 0x8d5) \
	O("vpcmpestri $2,%xmm2,%xmm0", 0x8d5) O("vpcmpestri $74,%xmm2,%xmm0", 0x8d5) O("vpcmpestri $9,(%rsi),%xmm10", 0x8d5) O("vpcmpestrm $0,%xmm2,%xmm0", 0x8d5) \
	O("vpcmpestrm $2,%xmm2,%xmm0", 0x8d5) O("vpcmpestrm $74,%xmm2,%xmm0", 0x8d5) O("vpcmpestrm $9,(%rsi),%xmm10", 0x8d5) O("vpcmpistri $0,%xmm2,%xmm0", 0x8d5) \
	O("vpcmpistri $2,%xmm2,%xmm0", 0x8d5) O("vpcmpistri $74,%xmm2,%xmm0", 0x8d5) O("vpcmpistri $9,(%rsi),%xmm10", 0x8d5) O("vpcmpistrm $0,%xmm2,%xmm0", 0x8d5) \
	O("vpcmpistrm $2,%xmm2,%xmm0", 0x8d5) O("vpcmpistrm $74,%xmm2,%xmm0", 0x8d5) O("vpcmpistrm $9,(%rsi),%xmm10", 0x8d5) O("vaeskeygenassist $0,%xmm2,%xmm0", 0x8d5) \
	O("vaeskeygenassist $2,%xmm2,%xmm0", 0x8d5) O("vaeskeygenassist $74,%xmm2,%xmm0", 0x8d5) O("vaeskeygenassist $9,(%rsi),%xmm10", 0x8d5) O("vpslld %xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vpslld (%rsi),%xmm11,%xmm10", 0x8d5) O("vpslld $0,%xmm2,%xmm0", 0x8d5) O("vpslld $7,%xmm2,%xmm0", 0x8d5) O("vpslld $63,%xmm2,%xmm0", 0x8d5) \
	O("vpslld %xmm2,%ymm1,%ymm0", 0x8d5) O("vpslld (%rsi),%ymm11,%ymm10", 0x8d5) O("vpslld $0,%ymm2,%ymm0", 0x8d5) O("vpslld $7,%ymm2,%ymm0", 0x8d5) \
	O("vpslld $63,%ymm2,%ymm0", 0x8d5) O("vpsllq %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsllq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsllq $0,%xmm2,%xmm0", 0x8d5) \
	O("vpsllq $7,%xmm2,%xmm0", 0x8d5) O("vpsllq $63,%xmm2,%xmm0", 0x8d5) O("vpsllq %xmm2,%ymm1,%ymm0", 0x8d5) O("vpsllq (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsllq $0,%ymm2,%ymm0", 0x8d5) O("vpsllq $7,%ymm2,%ymm0", 0x8d5) O("vpsllq $63,%ymm2,%ymm0", 0x8d5) O("vpsllw %xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vpsllw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsllw $0,%xmm2,%xmm0", 0x8d5) O("vpsllw $7,%xmm2,%xmm0", 0x8d5) O("vpsllw $63,%xmm2,%xmm0", 0x8d5) \
	O("vpsllw %xmm2,%ymm1,%ymm0", 0x8d5) O("vpsllw (%rsi),%ymm11,%ymm10", 0x8d5) O("vpsllw $0,%ymm2,%ymm0", 0x8d5) O("vpsllw $7,%ymm2,%ymm0", 0x8d5) \
	O("vpsllw $63,%ymm2,%ymm0", 0x8d5) O("vpsrad %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsrad (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsrad $0,%xmm2,%xmm0", 0x8d5) \
	O("vpsrad $7,%xmm2,%xmm0", 0x8d5) O("vpsrad $63,%xmm2,%xmm0", 0x8d5) O("vpsrad %xmm2,%ymm1,%ymm0", 0x8d5) O("vpsrad (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsrad $0,%ymm2,%ymm0", 0x8d5) O("vpsrad $7,%ymm2,%ymm0", 0x8d5) O("vpsrad $63,%ymm2,%ymm0", 0x8d5) O("vpsraw %xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vpsraw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsraw $0,%xmm2,%xmm0", 0x8d5) O("vpsraw $7,%xmm2,%xmm0", 0x8d5) O("vpsraw $63,%xmm2,%xmm0", 0x8d5) \
	O("vpsraw %xmm2,%ymm1,%ymm0", 0x8d5) O("vpsraw (%rsi),%ymm11,%ymm10", 0x8d5) O("vpsraw $0,%ymm2,%ymm0", 0x8d5) O("vpsraw $7,%ymm2,%ymm0", 0x8d5) \
	O("vpsraw $63,%ymm2,%ymm0", 0x8d5) O("vpsrld %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsrld (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsrld $0,%xmm2,%xmm0", 0x8d5) \
	O("vpsrld $7,%xmm2,%xmm0", 0x8d5) O("vpsrld $63,%xmm2,%xmm0", 0x8d5) O("vpsrld %xmm2,%ymm1,%ymm0", 0x8d5) O("vpsrld (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsrld $0,%ymm2,%ymm0", 0x8d5) O("vpsrld $7,%ymm2,%ymm0", 0x8d5) O("vpsrld $63,%ymm2,%ymm0", 0x8d5) O("vpsrlq %xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vpsrlq (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsrlq $0,%xmm2,%xmm0", 0x8d5) O("vpsrlq $7,%xmm2,%xmm0", 0x8d5) O("vpsrlq $63,%xmm2,%xmm0", 0x8d5) \
	O("vpsrlq %xmm2,%ymm1,%ymm0", 0x8d5) O("vpsrlq (%rsi),%ymm11,%ymm10", 0x8d5) O("vpsrlq $0,%ymm2,%ymm0", 0x8d5) O("vpsrlq $7,%ymm2,%ymm0", 0x8d5) \
	O("vpsrlq $63,%ymm2,%ymm0", 0x8d5) O("vpsrlw %xmm2,%xmm1,%xmm0", 0x8d5) O("vpsrlw (%rsi),%xmm11,%xmm10", 0x8d5) O("vpsrlw $0,%xmm2,%xmm0", 0x8d5) \
	O("vpsrlw $7,%xmm2,%xmm0", 0x8d5) O("vpsrlw $63,%xmm2,%xmm0", 0x8d5) O("vpsrlw %xmm2,%ymm1,%ymm0", 0x8d5) O("vpsrlw (%rsi),%ymm11,%ymm10", 0x8d5) \
	O("vpsrlw $0,%ymm2,%ymm0", 0x8d5) O("vpsrlw $7,%ymm2,%ymm0", 0x8d5) O("vpsrlw $63,%ymm2,%ymm0", 0x8d5) O("vpslldq $0,%xmm2,%xmm0", 0x8d5) \
	O("vpslldq $3,%xmm2,%xmm0", 0x8d5) O("vpslldq $17,%xmm2,%xmm0", 0x8d5) O("vpslldq $0,%ymm2,%ymm0", 0x8d5) O("vpslldq $3,%ymm2,%ymm0", 0x8d5) \
	O("vpslldq $17,%ymm2,%ymm0", 0x8d5) O("vpsrldq $0,%xmm2,%xmm0", 0x8d5) O("vpsrldq $3,%xmm2,%xmm0", 0x8d5) O("vpsrldq $17,%xmm2,%xmm0", 0x8d5) \
	O("vpsrldq $0,%ymm2,%ymm0", 0x8d5) O("vpsrldq $3,%ymm2,%ymm0", 0x8d5) O("vpsrldq $17,%ymm2,%ymm0", 0x8d5) O("vblendvpd %xmm3,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vblendvpd %xmm3,(%rsi),%xmm11,%xmm10", 0x8d5) O("vblendvpd %ymm3,%ymm2,%ymm1,%ymm0", 0x8d5) O("vblendvpd %ymm3,(%rsi),%ymm11,%ymm10", 0x8d5) O("vblendvps %xmm3,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vblendvps %xmm3,(%rsi),%xmm11,%xmm10", 0x8d5) O("vblendvps %ymm3,%ymm2,%ymm1,%ymm0", 0x8d5) O("vblendvps %ymm3,(%rsi),%ymm11,%ymm10", 0x8d5) O("vpblendvb %xmm3,%xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vpblendvb %xmm3,(%rsi),%xmm11,%xmm10", 0x8d5) O("vpblendvb %ymm3,%ymm2,%ymm1,%ymm0", 0x8d5) O("vpblendvb %ymm3,(%rsi),%ymm11,%ymm10", 0x8d5) O("vmaskmovps (%rsi),%xmm1,%xmm0", 0x8d5) \
	O("vmaskmovps %xmm2,%xmm1,(%rsi)", 0x8d5) O("vmaskmovps (%rsi),%ymm1,%ymm0", 0x8d5) O("vmaskmovps %ymm2,%ymm1,(%rsi)", 0x8d5) O("vmaskmovpd (%rsi),%xmm1,%xmm0", 0x8d5) \
	O("vmaskmovpd %xmm2,%xmm1,(%rsi)", 0x8d5) O("vmaskmovpd (%rsi),%ymm1,%ymm0", 0x8d5) O("vmaskmovpd %ymm2,%ymm1,(%rsi)", 0x8d5) O("vpmaskmovd (%rsi),%xmm1,%xmm0", 0x8d5) \
	O("vpmaskmovd %xmm2,%xmm1,(%rsi)", 0x8d5) O("vpmaskmovd (%rsi),%ymm1,%ymm0", 0x8d5) O("vpmaskmovd %ymm2,%ymm1,(%rsi)", 0x8d5) O("vpmaskmovq (%rsi),%xmm1,%xmm0", 0x8d5) \
	O("vpmaskmovq %xmm2,%xmm1,(%rsi)", 0x8d5) O("vpmaskmovq (%rsi),%ymm1,%ymm0", 0x8d5) O("vpmaskmovq %ymm2,%ymm1,(%rsi)", 0x8d5) O("vmovapd %xmm2,(%rsi)", 0x8d5) \
	O("vmovapd %ymm2,(%rsi)", 0x8d5) O("vmovaps %xmm2,(%rsi)", 0x8d5) O("vmovaps %ymm2,(%rsi)", 0x8d5) O("vmovdqa %xmm2,(%rsi)", 0x8d5) \
	O("vmovdqa %ymm2,(%rsi)", 0x8d5) O("vmovdqu %xmm2,(%rsi)", 0x8d5) O("vmovdqu %ymm2,(%rsi)", 0x8d5) O("vmovupd %xmm2,(%rsi)", 0x8d5) \
	O("vmovupd %ymm2,(%rsi)", 0x8d5) O("vmovups %xmm2,(%rsi)", 0x8d5) O("vmovups %ymm2,(%rsi)", 0x8d5) O("vmovntdq %xmm2,(%rsi)", 0x8d5) \
	O("vmovntdq %ymm2,(%rsi)", 0x8d5) O("vmovntpd %xmm2,(%rsi)", 0x8d5) O("vmovntpd %ymm2,(%rsi)", 0x8d5) O("vmovntps %xmm2,(%rsi)", 0x8d5) \
	O("vmovntps %ymm2,(%rsi)", 0x8d5) O("vlddqu (%rsi),%xmm0", 0x8d5) O("vlddqu (%rsi),%ymm0", 0x8d5) O("vmovntdqa (%rsi),%xmm0", 0x8d5) \
	O("vmovntdqa (%rsi),%ymm0", 0x8d5) O("vmovlpd (%rsi),%xmm1,%xmm0", 0x8d5) O("vmovlpd %xmm2,(%rsi)", 0x8d5) O("vmovlps (%rsi),%xmm1,%xmm0", 0x8d5) \
	O("vmovlps %xmm2,(%rsi)", 0x8d5) O("vmovhpd (%rsi),%xmm1,%xmm0", 0x8d5) O("vmovhpd %xmm2,(%rsi)", 0x8d5) O("vmovhps (%rsi),%xmm1,%xmm0", 0x8d5) \
	O("vmovhps %xmm2,(%rsi)", 0x8d5) O("vmovhlps %xmm2,%xmm1,%xmm0", 0x8d5) O("vmovlhps %xmm2,%xmm1,%xmm0", 0x8d5) O("vmovss %xmm2,%xmm1,%xmm0", 0x8d5) \
	O("vmovsd %xmm2,%xmm1,%xmm0", 0x8d5) O("vmovss (%rsi),%xmm0", 0x8d5) O("vmovss %xmm2,(%rsi)", 0x8d5) O("vmovsd (%rsi),%xmm0", 0x8d5) \
	O("vmovsd %xmm2,(%rsi)", 0x8d5) O("vmovd (%rsi),%xmm0", 0x8d5) O("vmovd %xmm2,(%rsi)", 0x8d5) O("vmovq (%rsi),%xmm0", 0x8d5) \
	O("vmovq %xmm2,(%rsi)", 0x8d5) O("vmovd %eax,%xmm0", 0x8d5) O("vmovq %rax,%xmm0", 0x8d5) O("vmovd %xmm2,%eax", 0x8d5) \
	O("vmovq %xmm2,%rax", 0x8d5) O("vmovmskpd %xmm2,%eax", 0x8d5) O("vmovmskpd %ymm2,%eax", 0x8d5) O("vmovmskps %xmm2,%eax", 0x8d5) \
	O("vmovmskps %ymm2,%eax", 0x8d5) O("vpmovmskb %xmm2,%eax", 0x8d5) O("vpmovmskb %ymm2,%eax", 0x8d5) O("vcvtpd2dq %xmm2,%xmm0", 0x8d5) \
	O("vcvtpd2dqx (%rsi),%xmm10", 0x8d5) O("vcvtpd2dq %ymm2,%xmm0", 0x8d5) O("vcvtpd2dqy (%rsi),%xmm10", 0x8d5) O("vcvttpd2dq %xmm2,%xmm0", 0x8d5) \
	O("vcvttpd2dqx (%rsi),%xmm10", 0x8d5) O("vcvttpd2dq %ymm2,%xmm0", 0x8d5) O("vcvttpd2dqy (%rsi),%xmm10", 0x8d5) O("vcvtpd2ps %xmm2,%xmm0", 0x8d5) \
	O("vcvtpd2psx (%rsi),%xmm10", 0x8d5) O("vcvtpd2ps %ymm2,%xmm0", 0x8d5) O("vcvtpd2psy (%rsi),%xmm10", 0x8d5) O("vcvtsd2si %xmm2,%eax", 0x8d5) \
	O("vcvtsd2si (%rsi),%eax", 0x8d5) O("vcvtsd2si %xmm2,%rax", 0x8d5) O("vcvtsd2si (%rsi),%rax", 0x8d5) O("vcvttsd2si %xmm2,%eax", 0x8d5) \
	O("vcvttsd2si (%rsi),%eax", 0x8d5) O("vcvttsd2si %xmm2,%rax", 0x8d5) O("vcvttsd2si (%rsi),%rax", 0x8d5) O("vcvtss2si %xmm2,%eax", 0x8d5) \
	O("vcvtss2si (%rsi),%eax", 0x8d5) O("vcvtss2si %xmm2,%rax", 0x8d5) O("vcvtss2si (%rsi),%rax", 0x8d5) O("vcvttss2si %xmm2,%eax", 0x8d5) \
	O("vcvttss2si (%rsi),%eax", 0x8d5) O("vcvttss2si %xmm2,%rax", 0x8d5) O("vcvttss2si (%rsi),%rax", 0x8d5) O("vcvtsi2sdl %eax,%xmm1,%xmm0", 0x8d5) \
	O("vcvtsi2sdq %rax,%xmm1,%xmm0", 0x8d5) O("vcvtsi2sdl (%rsi),%xmm1,%xmm0", 0x8d5) O("vcvtsi2sdq (%rsi),%xmm1,%xmm0", 0x8d5) O("vcvtsi2ssl %eax,%xmm1,%xmm0", 0x8d5) \
	O("vcvtsi2ssq %rax,%xmm1,%xmm0", 0x8d5) O("vcvtsi2ssl (%rsi),%xmm1,%xmm0", 0x8d5) O("vcvtsi2ssq (%rsi),%xmm1,%xmm0", 0x8d5) O("vcvtps2ph $0,%xmm2,%xmm0", 0x8d5) \
	O("vcvtps2ph $0,%xmm2,(%rsi)", 0x8d5) O("vcvtps2ph $1,%xmm2,%xmm0", 0x8d5) O("vcvtps2ph $1,%xmm2,(%rsi)", 0x8d5) O("vcvtps2ph $2,%xmm2,%xmm0", 0x8d5) \
	O("vcvtps2ph $2,%xmm2,(%rsi)", 0x8d5) O("vcvtps2ph $3,%xmm2,%xmm0", 0x8d5) O("vcvtps2ph $3,%xmm2,(%rsi)", 0x8d5) O("vcvtps2ph $4,%xmm2,%xmm0", 0x8d5) \
	O("vcvtps2ph $4,%xmm2,(%rsi)", 0x8d5) O("vcvtps2ph $0,%ymm2,%xmm0", 0x8d5) O("vcvtps2ph $0,%ymm2,(%rsi)", 0x8d5) O("vcvtps2ph $1,%ymm2,%xmm0", 0x8d5) \
	O("vcvtps2ph $1,%ymm2,(%rsi)", 0x8d5) O("vcvtps2ph $2,%ymm2,%xmm0", 0x8d5) O("vcvtps2ph $2,%ymm2,(%rsi)", 0x8d5) O("vcvtps2ph $3,%ymm2,%xmm0", 0x8d5) \
	O("vcvtps2ph $3,%ymm2,(%rsi)", 0x8d5) O("vcvtps2ph $4,%ymm2,%xmm0", 0x8d5) O("vcvtps2ph $4,%ymm2,(%rsi)", 0x8d5) O("vbroadcastf128 (%rsi),%ymm0", 0x8d5) \
	O("vextractf128 $0,%ymm2,%xmm0", 0x8d5) O("vextractf128 $0,%ymm2,(%rsi)", 0x8d5) O("vinsertf128 $0,%xmm2,%ymm1,%ymm0", 0x8d5) O("vinsertf128 $0,(%rsi),%ymm1,%ymm0", 0x8d5) \
	O("vextractf128 $1,%ymm2,%xmm0", 0x8d5) O("vextractf128 $1,%ymm2,(%rsi)", 0x8d5) O("vinsertf128 $1,%xmm2,%ymm1,%ymm0", 0x8d5) O("vinsertf128 $1,(%rsi),%ymm1,%ymm0", 0x8d5) \
	O("vperm2f128 $0,%ymm2,%ymm1,%ymm0", 0x8d5) O("vperm2f128 $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vperm2f128 $19,%ymm2,%ymm1,%ymm0", 0x8d5) O("vperm2f128 $40,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vperm2f128 $129,%ymm2,%ymm1,%ymm0", 0x8d5) O("vperm2f128 $3,(%rsi),%ymm1,%ymm0", 0x8d5) O("vbroadcasti128 (%rsi),%ymm0", 0x8d5) O("vextracti128 $0,%ymm2,%xmm0", 0x8d5) \
	O("vextracti128 $0,%ymm2,(%rsi)", 0x8d5) O("vinserti128 $0,%xmm2,%ymm1,%ymm0", 0x8d5) O("vinserti128 $0,(%rsi),%ymm1,%ymm0", 0x8d5) O("vextracti128 $1,%ymm2,%xmm0", 0x8d5) \
	O("vextracti128 $1,%ymm2,(%rsi)", 0x8d5) O("vinserti128 $1,%xmm2,%ymm1,%ymm0", 0x8d5) O("vinserti128 $1,(%rsi),%ymm1,%ymm0", 0x8d5) O("vperm2i128 $0,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vperm2i128 $1,%ymm2,%ymm1,%ymm0", 0x8d5) O("vperm2i128 $19,%ymm2,%ymm1,%ymm0", 0x8d5) O("vperm2i128 $40,%ymm2,%ymm1,%ymm0", 0x8d5) O("vperm2i128 $129,%ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vperm2i128 $3,(%rsi),%ymm1,%ymm0", 0x8d5) O("vbroadcastsd %xmm2,%ymm0", 0x8d5) O("vbroadcastsd (%rsi),%ymm0", 0x8d5) O("vpermd %ymm2,%ymm1,%ymm0", 0x8d5) \
	O("vpermd (%rsi),%ymm1,%ymm0", 0x8d5) O("vpermps %ymm2,%ymm1,%ymm0", 0x8d5) O("vpermps (%rsi),%ymm1,%ymm0", 0x8d5) O("vpermq $0x4b,%ymm2,%ymm0", 0x8d5) \
	O("vpermq $0x1e,(%rsi),%ymm0", 0x8d5) O("vpermpd $0x4b,%ymm2,%ymm0", 0x8d5) O("vpermpd $0x1e,(%rsi),%ymm0", 0x8d5) O("vpextrb $1,%xmm2,%eax", 0x8d5) \
	O("vpextrb $1,%xmm2,(%rsi)", 0x8d5) O("vpextrw $1,%xmm2,%eax", 0x8d5) O("vpextrw $1,%xmm2,(%rsi)", 0x8d5) O("vpextrd $1,%xmm2,%eax", 0x8d5) \
	O("vpextrd $1,%xmm2,(%rsi)", 0x8d5) O("vpextrq $1,%xmm2,%rax", 0x8d5) O("vpextrq $1,%xmm2,(%rsi)", 0x8d5) O("vextractps $1,%xmm2,%eax", 0x8d5) \
	O("vextractps $1,%xmm2,(%rsi)", 0x8d5) O("vpinsrb $1,%eax,%xmm1,%xmm0", 0x8d5) O("vpinsrb $1,(%rsi),%xmm1,%xmm0", 0x8d5) O("vpinsrw $1,%eax,%xmm1,%xmm0", 0x8d5) \
	O("vpinsrw $1,(%rsi),%xmm1,%xmm0", 0x8d5) O("vpinsrd $1,%eax,%xmm1,%xmm0", 0x8d5) O("vpinsrd $1,(%rsi),%xmm1,%xmm0", 0x8d5) O("vpinsrq $1,%rax,%xmm1,%xmm0", 0x8d5) \
	O("vpinsrq $1,(%rsi),%xmm1,%xmm0", 0x8d5) O("vpgatherdd %xmm3,(%rsi,%xmm4,4),%xmm0", 0x8d5) O("vpgatherdd %xmm3,8(%rsi,%xmm4,1),%xmm10", 0x8d5) O("vpgatherdd %ymm3,(%rsi,%ymm4,4),%ymm0", 0x8d5) \
	O("vpgatherdd %ymm3,8(%rsi,%ymm4,1),%ymm10", 0x8d5) O("vgatherdps %xmm3,(%rsi,%xmm4,4),%xmm0", 0x8d5) O("vgatherdps %xmm3,8(%rsi,%xmm4,1),%xmm10", 0x8d5) O("vgatherdps %ymm3,(%rsi,%ymm4,4),%ymm0", 0x8d5) \
	O("vgatherdps %ymm3,8(%rsi,%ymm4,1),%ymm10", 0x8d5) O("vpgatherdq %xmm3,(%rsi,%xmm4,8),%xmm0", 0x8d5) O("vpgatherdq %xmm3,8(%rsi,%xmm4,1),%xmm10", 0x8d5) O("vpgatherdq %ymm3,(%rsi,%xmm4,8),%ymm0", 0x8d5) \
	O("vpgatherdq %ymm3,8(%rsi,%xmm4,1),%ymm10", 0x8d5) O("vgatherdpd %xmm3,(%rsi,%xmm4,8),%xmm0", 0x8d5) O("vgatherdpd %xmm3,8(%rsi,%xmm4,1),%xmm10", 0x8d5) O("vgatherdpd %ymm3,(%rsi,%xmm4,8),%ymm0", 0x8d5) \
	O("vgatherdpd %ymm3,8(%rsi,%xmm4,1),%ymm10", 0x8d5) O("vpgatherqd %xmm3,(%rsi,%xmm4,4),%xmm0", 0x8d5) O("vpgatherqd %xmm3,8(%rsi,%xmm4,1),%xmm10", 0x8d5) O("vpgatherqd %xmm3,(%rsi,%ymm4,4),%xmm0", 0x8d5) \
	O("vpgatherqd %xmm3,8(%rsi,%ymm4,1),%xmm10", 0x8d5) O("vgatherqps %xmm3,(%rsi,%xmm4,4),%xmm0", 0x8d5) O("vgatherqps %xmm3,8(%rsi,%xmm4,1),%xmm10", 0x8d5) O("vgatherqps %xmm3,(%rsi,%ymm4,4),%xmm0", 0x8d5) \
	O("vgatherqps %xmm3,8(%rsi,%ymm4,1),%xmm10", 0x8d5) O("vpgatherqq %xmm3,(%rsi,%xmm4,8),%xmm0", 0x8d5) O("vpgatherqq %xmm3,8(%rsi,%xmm4,1),%xmm10", 0x8d5) O("vpgatherqq %ymm3,(%rsi,%ymm4,8),%ymm0", 0x8d5) \
	O("vpgatherqq %ymm3,8(%rsi,%ymm4,1),%ymm10", 0x8d5) O("vgatherqpd %xmm3,(%rsi,%xmm4,8),%xmm0", 0x8d5) O("vgatherqpd %xmm3,8(%rsi,%xmm4,1),%xmm10", 0x8d5) O("vgatherqpd %ymm3,(%rsi,%ymm4,8),%ymm0", 0x8d5) \
	O("vgatherqpd %ymm3,8(%rsi,%ymm4,1),%ymm10", 0x8d5) O("vmaskmovdqu %xmm1,%xmm2", 0x8d5) O("vldmxcsr (%rcx)", 0x8d5) O("vstmxcsr (%rsi)", 0x8d5) \
	O("vzeroupper", 0x8d5) O("vzeroall", 0x8d5) O("andn %eax,%edx,%ebx", 0x8c1) O("andn %rax,%rdx,%rbx", 0x8c1) \
	O("pdep %eax,%edx,%ebx", 0x8d5) O("pdep %rax,%rdx,%rbx", 0x8d5) O("pext %eax,%edx,%ebx", 0x8d5) O("pext %rax,%rdx,%rbx", 0x8d5) \
	O("mulx %eax,%edx,%ebx", 0x8d5) O("mulx %rax,%rdx,%rbx", 0x8d5) O("bextr %eax,%edx,%ebx", 0x841) O("bextr %rax,%rdx,%rbx", 0x841) \
	O("bzhi %eax,%edx,%ebx", 0x8c1) O("bzhi %rax,%rdx,%rbx", 0x8c1) O("sarx %eax,%edx,%ebx", 0x8d5) O("sarx %rax,%rdx,%rbx", 0x8d5) \
	O("shlx %eax,%edx,%ebx", 0x8d5) O("shlx %rax,%rdx,%rbx", 0x8d5) O("shrx %eax,%edx,%ebx", 0x8d5) O("shrx %rax,%rdx,%rbx", 0x8d5) \
	O("blsi %eax,%ebx", 0x8c1) O("blsi %rax,%rbx", 0x8c1) O("blsmsk %eax,%ebx", 0x8c1) O("blsmsk %rax,%rbx", 0x8c1) \
	O("blsr %eax,%ebx", 0x8c1) O("blsr %rax,%rbx", 0x8c1) O("lzcnt %eax,%ebx", 0x41) O("lzcnt %rax,%rbx", 0x41) \
	O("tzcnt %eax,%ebx", 0x41) O("tzcnt %rax,%rbx", 0x41) O("popcnt %eax,%ebx", 0x8d5) O("popcnt %rax,%rbx", 0x8d5) \
	O("rorx $5,%eax,%ebx", 0x8d5) O("rorx $37,%rax,%rbx", 0x8d5) O("adcx %rax,%rbx", 0x8d5) O("adox %eax,%ebx", 0x8d5) \
	O("movbe (%rsi),%rbx", 0x8d5) O("movbe %eax,(%rsi)", 0x8d5)

#define O(TEXT, MASK) "9: " TEXT "\n jmp leave_\n .section .rodata\n .quad 9b\n .text\n"
asm(".section .rodata\n .balign 8\nplaces:\n .text\n" EACH);
#undef O
#define O(TEXT, MASK) {TEXT, MASK},
static const struct { const char *name; unsigned mask; } names[] = {EACH};
extern void *const places[];

int main(int n, char **a)
{
	struct sigaction s = {.sa_handler = wrong, .sa_flags = SA_NODEFER};
	sigaction(SIGILL, &s, 0); sigaction(SIGSEGV, &s, 0); sigaction(SIGFPE, &s, 0);
	static const uint64_t odd[] = {0, 0x3ff0000000000000, 0x3f8000003f800000, 0x7fc000007f800000, 0x7ff8000000000000, 0xbff8000000000000, 0x4b0000004e800001, 0x7ff0000000000000, 0x8000000080000000, 0x3c0000007bff0001};
	for (unsigned i = 0; i < sizeof names / sizeof *names; i++) {
		uint64_t sum = 0; int bad = 0;
		if (n > 1 && strcmp(a[1], names[i].name)) continue;
		for (int k = 0; k < 24 && !bad; k++) {
			uint64_t *w = (uint64_t *)&in;
			for (unsigned j = 0; j < sizeof in / 8; j++) w[j] = k & 1 && some() & 1 ? odd[some() % 10] : k % 3 ? some() : some() & 0x47ff47ff47ff47ff;
			/* Places for those that read from several. */
			for (int j = 0; j < 4; j++) in.v[4][j] = strstr(names[i].name, "gatherd") ? 0x0000000100000002 * (j & 1) : (uint64_t)j;
			out = in; bad = sigsetjmp(back, 1);
			if (!bad) enter(&out, 0, places[i]);
			out.flags &= names[i].mask; w = (uint64_t *)&out;
			for (unsigned j = 0; j < sizeof out / 8 && !bad; j++) sum = (sum ^ w[j]) * 0x9e3779b97f4a7c15, sum ^= sum >> 29;
			if (n > 1) { printf("%d:", k); for (int j = 0; j < 8; j++) printf(" %016lx", out.v[j / 4 * 5][3 - j % 4]); printf(" %lx %lx %lx\n", out.a, out.b, out.flags); }
		}
		if (bad) printf("%s: signal %d\n", names[i].name, bad); else printf("%s %016lx\n", names[i].name, sum);
	}
	return 0;
}
