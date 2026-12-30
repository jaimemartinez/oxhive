/* A boot sector that writes what the processor says of itself to port 0xe9: for each leaf and subleaf, six words of 32 bits: the leaf, the subleaf, EAX,
   EBX, ECX and EDX. At the end it writes to port 0xf4, where isa-debug-exit ends the program. answers.py builds it and starts one machine for each model. */
    .code16
    .globl _start
_start:
    ljmp $0, $1f
1:  xorw %ax, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw $0x7c00, %sp
    cld
    movw $ranges, %si
range:
    lodsl
    movl %eax, leaf
    lodsl
    movl %eax, last
    lodsl
    movl %eax, subs
    testl %eax, %eax
    jz done
    pushw %si
1:  movl $0, sub
2:  movl leaf, %eax
    movl sub, %ecx
    cpuid
    movl %eax, answer
    movl %ebx, answer + 4
    movl %ecx, answer + 8
    movl %edx, answer + 12
    movw $leaf, %si
    movw $24, %cx
    movw $0xe9, %dx
    rep outsb
    incl sub
    movl sub, %eax
    cmpl subs, %eax
    jb 2b
    movl leaf, %eax
    incl leaf
    cmpl last, %eax
    jb 1b
    popw %si
    jmp range
done:
    movw $0xf4, %dx
    outb %al, %dx
1:  hlt
    jmp 1b
/* First leaf, last one, how many subleaves. */
ranges:
    .long 0, 0xc, 8
    .long 0xd, 0xd, 64
    .long 0xe, 0x24, 16
    .long 0x40000000, 0x40000010, 1
    .long 0x80000000, 0x80000026, 8
    .long 0xc0000000, 0xc0000004, 1
    .long 0, 0, 0
    .org 510
    .word 0xaa55
    .set leaf, 0x7e00
    .set sub, 0x7e04
    .set answer, 0x7e08
    .set last, 0x7e18
    .set subs, 0x7e1c
