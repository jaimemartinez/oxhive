# The guest of the tests that move a machine with its TPM: an UEFI program without a system.
# It looks for a value in the TPM and leaves it there if it is missing, extends PCR 16 once, and
# from then on it reads it over and over and compares it with what it was.
#
#   0x8000  how many times it was the same    0x8008  how many times it was not
#   0x8004  the value: 1 written now, 2 it was there, 3 neither
#
# as tpm-guest.S -o g.o && ld -Ttext=0x1000 g.o -o g.elf && objcopy -O binary g.elf tpm-guest.bin
.globl _start
_start:
    cli
    cld
    mov $0xfed40000, %ebx
    mov $0x8000, %ebp
    movl $1, 0x08(%rbx)             # locality 0
    xor %eax, %eax
    mov %eax, (%rbp)
    mov %eax, 4(%rbp)
    mov %eax, 8(%rbp)
    mov $2, %r12d
    lea nv_read(%rip), %rsi
    call run
    jz 1f
    lea nv_define(%rip), %rsi
    call run
    lea nv_write(%rip), %rsi
    call run
    mov $1, %r12d
    lea nv_read(%rip), %rsi
    call run
    jz 1f
    mov $3, %r12d
1:  lea pcr_extend(%rip), %rsi
    call run
    lea pcr_read(%rip), %rsi
    call run
    lea 0x80(%rbx), %rsi
    mov $0x8100, %edi
    mov $62, %ecx
    rep movsb
    mov %r12d, 4(%rbp)
2:  mov $20000, %ecx                # each look at the TPM holds QEMU for a moment
4:  pause
    loop 4b
    lea pcr_read(%rip), %rsi
    call run
    lea 0x80(%rbx), %rsi
    mov $0x8100, %edi
    mov $62, %ecx
    repe cmpsb
    je 3f
    incl 8(%rbp)
    jmp 2b
3:  incl (%rbp)
    jmp 2b

# The command at rsi. Zero if it went well.
run:
    movl $1, 0x40(%rbx)
1:  testl $1, 0x40(%rbx)
    jnz 1b
    mov 2(%rsi), %ecx
    bswap %ecx
    lea 0x80(%rbx), %rdi
    rep movsb
    movl $1, 0x4c(%rbx)
2:  pause
    testl $1, 0x4c(%rbx)
    jnz 2b
    mov 0x86(%rbx), %eax
    test %eax, %eax
    ret

# Commands of a TPM 2.0. The owner has no password.
nv_read:
    .byte 0x80,2, 0,0,0,0x23, 0,0,1,0x4e, 0x40,0,0,1, 1,0x50,0,1, 0,0,0,9, 0x40,0,0,9,0,0,0,0,0, 0,8, 0,0
nv_define:
    .byte 0x80,2, 0,0,0,0x2d, 0,0,1,0x2a, 0x40,0,0,1, 0,0,0,9, 0x40,0,0,9,0,0,0,0,0, 0,0
    .byte 0,14, 1,0x50,0,1, 0,0xb, 2,2,0,2, 0,0, 0,8
nv_write:
    .byte 0x80,2, 0,0,0,0x2b, 0,0,1,0x37, 0x40,0,0,1, 1,0x50,0,1, 0,0,0,9, 0x40,0,0,9,0,0,0,0,0, 0,8
    .ascii "the key!"
    .byte 0,0
pcr_extend:
    .byte 0x80,2, 0,0,0,0x41, 0,0,1,0x82, 0,0,0,16, 0,0,0,9, 0x40,0,0,9,0,0,0,0,0, 0,0,0,1, 0,0xb
    .ascii "a machine that goes on elsewhere"
pcr_read:
    .byte 0x80,1, 0,0,0,0x14, 0,0,1,0x7e, 0,0,0,1, 0,0xb, 3, 0,0,1
