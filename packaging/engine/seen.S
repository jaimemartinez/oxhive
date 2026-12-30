/* A firmware of 64 KiB that writes to port 0xe9 all that a processor lets its guest see: first CPUID, with six words of 32 bits for each leaf that is not all zeros (the leaf, the one inside of it, EAX, EBX, ECX, EDX), then six
   that are all ones, and then three for each register of the model that can be read (its number, the low half, the high half), and three of all ones. seen.py builds it. */
    .code16
    .globl _start
_start:
    xorw %ax, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw $0x7c00, %sp
    cld
    movw $refused, 13 * 4
    movw %cs, 13 * 4 + 2
    movw $leaves, %si
range:
    lodsl %cs:(%si), %eax
    movl %eax, first
    lodsl %cs:(%si), %eax
    movl %eax, last
    lodsl %cs:(%si), %eax
    movl %eax, subs
    testl %eax, %eax
    jz registers
    pushw %si
1:  movl $0, first + 4
2:  movl first, %eax
    movl first + 4, %ecx
    cpuid
    movl %eax, first + 8
    movl %ebx, first + 12
    movl %ecx, first + 16
    movl %edx, first + 20
    orl %ebx, %eax
    orl %ecx, %eax
    orl %edx, %eax
    jz 3f
    movw $24, %cx
    call say
3:  incl first + 4
    movl first + 4, %eax
    cmpl subs, %eax
    jb 2b
    movl first, %eax
    incl first
    cmpl last, %eax
    jb 1b
    popw %si
    jmp range

registers:
    movw $24, %cx
    call ones
    movw $numbers, %si
4:  lodsl %cs:(%si), %eax
    movl %eax, first
    movl %eax, %ebx
    lodsl %cs:(%si), %eax
    movl %eax, last
    orl %ebx, %eax
    jz end
    pushw %si
5:  movb $0, wrong
    movl first, %ecx
    rdmsr
    cmpb $0, wrong
    jne 6f
    movl %eax, first + 4
    movl %edx, first + 8
    movw $12, %cx
    call say
6:  movl first, %eax
    incl first
    cmpl last, %eax
    jb 5b
    popw %si
    jmp 4b
end:
    movw $12, %cx
    call ones
1:  cli
    hlt
    jmp 1b

/* The first %cx bytes that there are at `first`. */
say:
    movw $first, %si
    movw $0xe9, %dx
    rep outsb
    ret
ones:
    movw $first, %di
    movb $0xff, %al
    pushw %cx
    rep stosb
    popw %cx
    jmp say

/* RDMSR is two bytes, and in this mode a fault leaves nothing else on the stack. */
refused:
    pushw %bp
    movw %sp, %bp
    addw $2, 2(%bp)
    movb $1, %ss:wrong
    popw %bp
    iretw

/* First leaf, last one, and how many inside. */
leaves:
    .long 0, 0xc, 8
    .long 0xd, 0xd, 64
    .long 0xe, 0x24, 16
    .long 0x40000000, 0x40000010, 1
    .long 0x40000100, 0x40000110, 1
    .long 0x80000000, 0x80000026, 8
    .long 0xc0000000, 0xc0000004, 1
    .long 0, 0, 0
/* First register and last one. */
numbers:
    .long 1, 0x1fff
    .long 0x40000000, 0x400001ff
    .long 0x4b564d00, 0x4b564d0f
    .long 0xc0000000, 0xc0001fff
    .long 0xc0010000, 0xc0011fff
    .long 0, 0

    .org 0xfff0
    ljmp $0xf000, $_start
    .org 0x10000
    .set first, 0x7e00
    .set last, 0x7e20
    .set subs, 0x7e24
    .set wrong, 0x7e28
