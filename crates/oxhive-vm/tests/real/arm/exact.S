// The instructions that exact.c proves. Each one becomes a small function run(in, out, fpsr):
//   v0 to v3 come from `in`, x3 is the first half of v1, and FPSR starts as told;
//   v0, x4, the conditions and FPSR go to `out`. Its bytes from 64 on are free for the test.
// The first argument says what the numbers are: 8, 4 or 2 bytes of floating point, 1 integers, 0 any
// bits; 8 more when the half precision modes matter too.
    .arch armv8.3-a+crypto+fp16+fp16fml

.macro test w:req, insn:vararg
    .pushsection .rodata.names, "a"
7:  .asciz "\insn"
    .popsection
    .pushsection tests, "aw"
    .balign 8
    .quad 7b, 8f, \w
    .popsection
    .balign 16
8:  ldp q0, q1, [x0]
    ldp q2, q3, [x0, #32]
    ldr x3, [x0, #16]
    mov x4, #0
    msr nzcv, xzr
    msr fpsr, x2
    \insn
    mrs x5, nzcv
    mrs x6, fpsr
    str q0, [x1]
    stp x4, x5, [x1, #16]
    str x6, [x1, #32]
    ret
.endm

    .text

// Crypto. Also with the same register twice, and the pairs and chains that programs use.
.irp op, aese, aesd, aesmc, aesimc
    test 0, \op v0.16b, v1.16b
    test 0, \op v0.16b, v0.16b
.endr
.irp op, sha1c, sha1p, sha1m
    test 0, \op q0, s1, v2.4s
    test 0, \op q0, s0, v0.4s
    test 0, \op q0, s2, v2.4s
.endr
    test 0, sha1h s0, s1
    test 0, sha1h s0, s0
    test 0, sha1su0 v0.4s, v1.4s, v2.4s
    test 0, sha1su0 v0.4s, v0.4s, v0.4s
    test 0, sha1su1 v0.4s, v1.4s
    test 0, sha1su1 v0.4s, v0.4s
.irp op, sha256h, sha256h2
    test 0, \op q0, q1, v2.4s
    test 0, \op q0, q0, v1.4s
    test 0, \op q0, q1, v0.4s
    test 0, \op q0, q0, v0.4s
.endr
    test 0, sha256su0 v0.4s, v1.4s
    test 0, sha256su0 v0.4s, v0.4s
    test 0, sha256su1 v0.4s, v1.4s, v2.4s
    test 0, sha256su1 v0.4s, v0.4s, v1.4s
    test 0, sha256su1 v0.4s, v1.4s, v0.4s
    test 0, sha256su1 v0.4s, v0.4s, v0.4s
    test 0, pmull v0.1q, v1.1d, v2.1d
    test 0, pmull v0.1q, v0.1d, v1.1d
    test 0, pmull v0.1q, v0.1d, v0.1d
    test 0, pmull2 v0.1q, v1.2d, v2.2d
    test 0, pmull2 v0.1q, v0.2d, v0.2d
    test 0, pmull v0.8h, v1.8b, v2.8b
    test 0, pmull2 v0.8h, v1.16b, v2.16b
    test 0, pmul v0.16b, v1.16b, v2.16b
    test 0, pmul v0.8b, v1.8b, v2.8b

.macro aes_encrypt
    aese v0.16b, v1.16b
    aesmc v0.16b, v0.16b
    aese v0.16b, v2.16b
    aesmc v0.16b, v0.16b
    aese v0.16b, v3.16b
    eor v0.16b, v0.16b, v1.16b
.endm
.macro aes_decrypt
    aesd v0.16b, v1.16b
    aesimc v0.16b, v0.16b
    aesd v0.16b, v2.16b
    aesimc v0.16b, v0.16b
    aesd v0.16b, v3.16b
    eor v0.16b, v0.16b, v1.16b
.endm
// The two halves do not follow each other, or the second takes another register.
.macro aes_apart
    aese v0.16b, v1.16b
    aesmc v4.16b, v0.16b
    eor v0.16b, v0.16b, v4.16b
    aese v0.16b, v2.16b
    add x4, x4, x3
    aesmc v0.16b, v0.16b
.endm
// Two blocks at the same time, and a page of the program read in between.
.macro aes_two
    mov v4.16b, v3.16b
    aese v0.16b, v1.16b
    aese v4.16b, v1.16b
    aesmc v0.16b, v0.16b
    aesmc v4.16b, v4.16b
    ldr q5, [x0, #32]
    aese v0.16b, v5.16b
    aese v4.16b, v5.16b
    eor v0.16b, v0.16b, v4.16b
.endm
.macro sha256_rounds
    mov v4.16b, v0.16b
    sha256su0 v2.4s, v3.4s
    sha256h q0, q1, v2.4s
    sha256h2 q1, q4, v2.4s
    sha256su1 v2.4s, v3.4s, v1.4s
    mov v4.16b, v0.16b
    sha256h q0, q1, v3.4s
    sha256h2 q1, q4, v3.4s
    eor v0.16b, v0.16b, v1.16b
    eor v0.16b, v0.16b, v2.16b
.endm
.macro sha1_rounds
    sha1h s4, s0
    sha1c q0, s1, v2.4s
    sha1su0 v2.4s, v3.4s, v1.4s
    sha1su1 v2.4s, v3.4s
    sha1h s5, s0
    sha1p q0, s4, v2.4s
    sha1m q0, s5, v3.4s
.endm
.macro ghash
    ext v4.16b, v1.16b, v1.16b, #8
    pmull v5.1q, v1.1d, v2.1d
    pmull2 v6.1q, v1.2d, v2.2d
    pmull v7.1q, v4.1d, v2.1d
    pmull2 v4.1q, v4.2d, v2.2d
    eor v7.16b, v7.16b, v4.16b
    ext v5.16b, v5.16b, v6.16b, #8
    eor v5.16b, v5.16b, v7.16b
    eor v0.16b, v0.16b, v5.16b
.endm
    test 0, aes_encrypt
    test 0, aes_decrypt
    test 0, aes_apart
    test 0, aes_two
    test 0, sha256_rounds
    test 0, sha1_rounds
    test 0, ghash

// Scalar floating point.
.macro scalar w:req, r:req
.irp op, fadd, fsub, fmul, fdiv, fmax, fmin, fmaxnm, fminnm, fnmul, fabd, frecps, frsqrts, fmulx, fcmeq, fcmge, fcmgt, facge, facgt
    test \w, \op \r\()0, \r\()1, \r\()2
.endr
.irp op, fadd, fsub, fmul, fdiv
    test \w, \op \r\()0, \r\()0, \r\()1
    test \w, \op \r\()0, \r\()1, \r\()0
    test \w, \op \r\()0, \r\()0, \r\()0
.endr
.irp op, fmadd, fmsub, fnmadd, fnmsub
    test \w, \op \r\()0, \r\()1, \r\()2, \r\()3
    test \w, \op \r\()0, \r\()0, \r\()1, \r\()2
    test \w, \op \r\()0, \r\()1, \r\()1, \r\()0
    test \w, \op \r\()0, \r\()0, \r\()0, \r\()0
.endr
.irp op, fsqrt, fabs, fneg, fmov, frinta, frinti, frintm, frintn, frintp, frintx, frintz, frecpe, frsqrte, frecpx
    test \w, \op \r\()0, \r\()1
    test \w, \op \r\()0, \r\()0
.endr
.irp op, fcmeq, fcmge, fcmgt, fcmle, fcmlt
    test \w, \op \r\()0, \r\()1, #0.0
.endr
.irp op, fcmp, fcmpe
    test \w, \op \r\()1, \r\()2
    test \w, \op \r\()1, \r\()1
    test \w, \op \r\()1, #0.0
.endr
    test \w, fccmp \r\()1, \r\()2, #5, eq
    test \w, fccmp \r\()1, \r\()2, #5, ne
    test \w, fccmpe \r\()1, \r\()2, #10, ne
    test \w, fcsel \r\()0, \r\()1, \r\()2, eq
.irp op, fcvtas, fcvtau, fcvtms, fcvtmu, fcvtns, fcvtnu, fcvtps, fcvtpu, fcvtzs, fcvtzu
    test \w, \op x4, \r\()1
    test \w, \op w4, \r\()1
    test \w, \op \r\()0, \r\()1
.endr
.irp op, fcvtzs, fcvtzu
    test \w, \op x4, \r\()1, #13
    test \w, \op w4, \r\()1, #32
    test \w, \op \r\()0, \r\()1, #3
.endr
.endm
    scalar 8, d
    scalar 4, s
    scalar 2, h
.macro from_integer r:req
.irp op, scvtf, ucvtf
    test 9, \op \r\()0, x3
    test 9, \op \r\()0, w3
    test 9, \op \r\()0, x3, #7
    test 9, \op \r\()0, \r\()1
    test 9, \op \r\()0, \r\()1, #11
.endr
.endm
    from_integer d
    from_integer s
    from_integer h
    test 8, fcvt s0, d1
    test 16, fcvt h0, d1
    test 4, fcvt d0, s1
    test 12, fcvt h0, s1
    test 2, fcvt s0, h1
    test 2, fcvt d0, h1
    test 8, fcvtxn s0, d1
    test 8, fmov x4, d1
    test 8, fmov v0.d[1], x3

// Vectors.
.macro vector w:req, a:req, e:req, n:req
.irp op, fadd, fsub, fmul, fdiv, fmax, fmin, fmaxnm, fminnm, fabd, frecps, frsqrts, fmulx, fmla, fmls, faddp, fmaxp, fminp, fmaxnmp, fminnmp, fcmeq, fcmge, fcmgt, facge, facgt
    test \w, \op v0.\a, v1.\a, v2.\a
.endr
.irp op, fadd, fsub, fmul, fdiv, fmla, fmls, faddp
    test \w, \op v0.\a, v0.\a, v1.\a
    test \w, \op v0.\a, v1.\a, v0.\a
    test \w, \op v0.\a, v0.\a, v0.\a
.endr
.irp op, fmul, fmulx, fmla, fmls
    test \w, \op v0.\a, v1.\a, v2.\e[\n]
    test \w, \op v0.\a, v0.\a, v0.\e[0]
.endr
.irp op, fsqrt, fabs, fneg, frinta, frinti, frintm, frintn, frintp, frintx, frintz, frecpe, frsqrte, fcvtas, fcvtau, fcvtms, fcvtmu, fcvtns, fcvtnu, fcvtps, fcvtpu, fcvtzs, fcvtzu
    test \w, \op v0.\a, v1.\a
.endr
.irp op, fcmeq, fcmge, fcmgt, fcmle, fcmlt
    test \w, \op v0.\a, v1.\a, #0.0
.endr
    test \w, fcvtzs v0.\a, v1.\a, #5
    test \w, fcvtzu v0.\a, v1.\a, #5
    test 9, scvtf v0.\a, v1.\a
    test 9, ucvtf v0.\a, v1.\a
    test 9, scvtf v0.\a, v1.\a, #5
    test 9, ucvtf v0.\a, v1.\a, #5
    test \w, fcadd v0.\a, v1.\a, v2.\a, #90
    test \w, fcadd v0.\a, v1.\a, v2.\a, #270
    test \w, fcmla v0.\a, v1.\a, v2.\a, #0
    test \w, fcmla v0.\a, v1.\a, v2.\a, #90
    test \w, fcmla v0.\a, v1.\a, v2.\a, #180
.endm
    vector 8, 2d, d, 1
    vector 4, 4s, s, 3
    vector 4, 2s, s, 1
    vector 2, 8h, h, 7
    vector 2, 4h, h, 2
.irp op, fmla, fmls, fmul, fmulx
    test 8, \op d0, d1, v2.d[1]
    test 4, \op s0, s1, v2.s[3]
    test 2, \op h0, h1, v2.h[5]
.endr
.irp op, faddp, fmaxp, fminp, fmaxnmp, fminnmp
    test 8, \op d0, v1.2d
    test 4, \op s0, v1.2s
    test 2, \op h0, v1.2h
.endr
.irp op, fmaxv, fminv, fmaxnmv, fminnmv
    test 4, \op s0, v1.4s
    test 2, \op h0, v1.8h
    test 2, \op h0, v1.4h
.endr
    test 4, fcvtl v0.2d, v1.2s
    test 4, fcvtl2 v0.2d, v1.4s
    test 2, fcvtl v0.4s, v1.4h
    test 2, fcvtl2 v0.4s, v1.8h
    test 8, fcvtn v0.2s, v1.2d
    test 8, fcvtn2 v0.4s, v1.2d
    test 12, fcvtn v0.4h, v1.4s
    test 12, fcvtn2 v0.8h, v1.4s
    test 8, fcvtxn v0.2s, v1.2d
    test 8, fcvtxn2 v0.4s, v1.2d
.irp op, fmlal, fmlsl
    test 2, \op v0.4s, v1.4h, v2.4h
    test 2, \op\()2 v0.4s, v1.4h, v2.4h
.endr
.irp op, urecpe, ursqrte
    test 0, \op v0.4s, v1.4s
.endr

// Many values alive while the floating point may take its slow way, with memory in between: what a
// translator loses is a register, not a digit.
.macro crowded r:req, w:req
    mov x7, #3
    add x8, x3, #11
    mov x9, #1
    cmp x3, #0
    fmadd \r\()0, \r\()0, \r\()1, \r\()2
    adc x9, x9, x7
    add x7, x7, x3
    fadd \r\()4, \r\()3, \r\()0
    eor x8, x8, x7, ror #9
    str \r\()4, [x1, #64]
    ldr \r\()5, [x1, #64]
    fmul \r\()1, \r\()1, \r\()5
    cset x10, cs
    ldr x11, [x0, #40]
    fdiv \r\()6, \r\()1, \r\()2
    add x4, x7, x8
    fcmp \r\()6, \r\()4
    csel x11, x11, x4, vs
    fsub \r\()0, \r\()6, \r\()0
    eor x4, x4, x9, lsl #3
    fcsel \r\()0, \r\()0, \r\()1, mi
    add x4, x4, x10
    eor x4, x4, x11
.endm
.macro crowded_vector a:req
    mov x7, #5
    fmla v0.\a, v1.\a, v2.\a
    add x7, x7, x3
    fadd v4.\a, v0.\a, v3.\a
    str q4, [x1, #64]
    fmls v3.\a, v4.\a, v1.\a
    ldr x8, [x1, #72]
    fmul v2.\a, v2.\a, v3.\a
    eor x4, x7, x8
    faddp v0.\a, v2.\a, v4.\a
.endm
// A sum over the four, again and again: the flags add up on the way.
.macro loop_sum
    mov x7, #7
9:  fmadd d0, d1, d2, d0
    fmul d1, d1, d3
    fadd d2, d2, d0
    subs x7, x7, #1
    b.ne 9b
    fmov x4, d1
.endm
    test 8, crowded d, 8
    test 4, crowded s, 4
    test 2, crowded h, 2
    test 8, crowded_vector 2d
    test 4, crowded_vector 4s
    test 2, crowded_vector 8h
    test 8, loop_sum

    .section .note.GNU-stack, "", %progbits
