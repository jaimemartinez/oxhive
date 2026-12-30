/* Which of its instructions of floating point an architecture runs, under qemu-user: a line for each one, `yes` or `no`. Only whether it is refused is looked at. */
#include <setjmp.h>
#include <signal.h>
#include <stdio.h>

static sigjmp_buf back;
static void no(int n) { (void)n; siglongjmp(back, 1); }
#define TRY(NAME, ...) do { if (sigsetjmp(back, 1)) printf("%s no\n", NAME); else { __VA_ARGS__; printf("%s yes\n", NAME); } } while (0)

int main(void) {
    signal(SIGILL, no);
    signal(SIGFPE, no);
    signal(SIGSEGV, no);
    setvbuf(stdout, 0, _IONBF, 0);
#ifdef __s390x__
#define S(TEXT) TRY(TEXT, __asm__ volatile(TEXT : : : "f0", "f1", "f2", "f3", "f4", "f5", "f6", "f7", "0", "1", "2", "3", "cc"))
    __asm__ volatile("lzdr %f0\nlzdr %f2\nlzdr %f4\nlzdr %f6");
    S("aer %%f0,%%f2"); S("adr %%f0,%%f2"); S("axr %%f0,%%f4"); S("aur %%f0,%%f2"); S("awr %%f0,%%f2"); S("ser %%f0,%%f2"); S("sdr %%f0,%%f2"); S("sxr %%f0,%%f4"); S("mer %%f0,%%f2"); S("meer %%f0,%%f2");
    S("mdr %%f0,%%f2"); S("mxr %%f0,%%f4"); S("mxdr %%f0,%%f2"); S("maer %%f0,%%f2,%%f4"); S("madr %%f0,%%f2,%%f4"); S("mayr %%f0,%%f2,%%f4"); S("myr %%f0,%%f2,%%f4"); S("her %%f0,%%f2"); S("hdr %%f0,%%f2"); S("der %%f0,%%f2"); S("ddr %%f0,%%f2");
    S("sqer %%f0,%%f2"); S("sqdr %%f0,%%f2"); S("sqxr %%f0,%%f4"); S("ledr %%f0,%%f2"); S("lexr %%f0,%%f4"); S("ldxr %%f0,%%f4"); S("lder %%f0,%%f2"); S("lxdr %%f0,%%f2"); S("lxer %%f0,%%f2");
    S("fier %%f0,%%f2"); S("fidr %%f0,%%f2"); S("fixr %%f0,%%f4"); S("cer %%f0,%%f2"); S("cdr %%f0,%%f2"); S("cxr %%f0,%%f4"); S("cefr %%f0,%%r2"); S("cdfr %%f0,%%r2"); S("cegr %%f0,%%r2"); S("cdgr %%f0,%%r2"); S("cxgr %%f0,%%r2");
    S("cfer %%r2,5,%%f0"); S("cfdr %%r2,5,%%f0"); S("cgdr %%r2,5,%%f0"); S("cgxr %%r2,5,%%f0"); S("thder %%f0,%%f2"); S("thdr %%f0,%%f2"); S("tbedr %%f0,5,%%f2"); S("tbdr %%f0,5,%%f2"); S("lcdr %%f0,%%f2"); S("lpdr %%f0,%%f2"); S("lndr %%f0,%%f2"); S("ltdr %%f0,%%f2");
    S("adtr %%f0,%%f2,%%f4"); S("axtr %%f0,%%f4,%%f0"); S("sdtr %%f0,%%f2,%%f4"); S("mdtr %%f0,%%f2,%%f4"); S("ddtr %%f0,%%f2,%%f4"); S("cdtr %%f0,%%f2"); S("cdgtr %%f0,%%r2"); S("cgdtr %%r2,5,%%f0"); S("qadtr %%f0,%%f2,%%f4,0"); S("rrdtr %%f0,%%f2,%%r2,0");
    S("fidtr %%f0,0,%%f2,0"); S("ldetr %%f0,%%f2,0"); S("ledtr %%f0,0,%%f2,0"); S("eedtr %%r2,%%f2"); S("esdtr %%r2,%%f2"); S("iedtr %%f0,%%f2,%%r2"); S("cudtr %%r2,%%f0"); S("cdutr %%f0,%%r2"); S("pfpo");
    S("adbr %%f0,%%f2");
#elif defined __powerpc64__
#define S(TEXT) TRY(TEXT, __asm__ volatile(TEXT : : : "fr0", "fr1", "fr2", "fr3", "fr4", "fr5", "r9", "cr1", "cr0"))
    __asm__ volatile("li 9,0\nmtfprd 0,9\nmtfprd 1,9\nmtfprd 2,9\nmtfprd 3,9\nmtfprd 4,9\nmtfprd 5,9" : : : "r9");
    S("dadd 0,2,4"); S("daddq 0,2,4"); S("dsub 0,2,4"); S("dmul 0,2,4"); S("ddiv 0,2,4"); S("dcmpo 0,2,4"); S("dcmpu 0,2,4"); S("dtstdc 0,2,1"); S("dtstdg 0,2,1"); S("dtstex 0,2,4"); S("dtstsf 0,2,4"); S("dquai 1,0,2,0");
    S("dqua 0,2,4,0"); S("drrnd 0,2,4,0"); S("drintx 0,0,2,0"); S("drintn 0,0,2,0"); S("dctdp 0,2"); S("dctqpq 0,2"); S("drsp 0,2"); S("drdpq 0,2"); S("dcffix 0,2"); S("dcffixq 0,2"); S("dctfix 0,2"); S("dctfixq 0,2");
    S("ddedpd 1,0,2"); S("denbcd 1,0,2"); S("dxex 0,2"); S("diex 0,2,4"); S("dscli 0,2,1"); S("dscri 0,2,1"); S("mtfsb1 29"); S("mtfsb0 29");
#elif defined __alpha__
#define S(TEXT) TRY(TEXT, __asm__ volatile(".arch ev67\n" TEXT : : : "$f0", "$f1", "$f2"))
    __asm__ volatile("fmov $f31,$f1\nfmov $f31,$f2" : : : "$f1", "$f2");
    S("addf $f1,$f2,$f0"); S("addg $f1,$f2,$f0"); S("subf $f1,$f2,$f0"); S("subg $f1,$f2,$f0"); S("mulf $f1,$f2,$f0"); S("mulg $f1,$f2,$f0"); S("divf $f1,$f2,$f0"); S("divg $f1,$f2,$f0"); S("sqrtf $f1,$f0"); S("sqrtg $f1,$f0");
    S("cmpgeq $f1,$f2,$f0"); S("cmpglt $f1,$f2,$f0"); S("cmpgle $f1,$f2,$f0"); S("cvtqf $f1,$f0"); S("cvtqg $f1,$f0"); S("cvtgq $f1,$f0"); S("cvtgf $f1,$f0"); S("cvtgd $f1,$f0"); S("cvtdg $f1,$f0"); S("adds/su $f1,$f2,$f0"); S("addt/sui $f1,$f2,$f0");
#endif
    return 0;
}
