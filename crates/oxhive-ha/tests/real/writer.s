# A guest that is only a boot sector and that writes all the time to its own disk. Two of them on
# the same disk find each other out: what is there is not what this one wrote last.
#
#   sector 1: number of this start, and count of writes      sector 2: starts so far
#   sector 3: only written when somebody else has written
.code16
.globl _start
_start:
    xorw %ax, %ax
    movw %ax, %ds
    movw %ax, %es
    movw %ax, %ss
    movw $0x7c00, %sp
    movb %dl, drive
    movw $2, block
    call read
    incl 0x8000
    call write
    movl 0x8000, %ebx
    movw $1, block
    call read
    movl %ebx, 0x8000
    call write
again:
    call read
    cmpl %ebx, 0x8000
    jne two
    cmpl %ecx, 0x8004
    je same
    cmpb $0, first
    je two
same:
    movb $0, first
    movl 0x8004, %ecx
    incl %ecx
    movl %ecx, 0x8004
    call write
    pushl %ecx
    movb $0x86, %ah
    xorw %cx, %cx
    movw $20000, %dx
    int $0x15
    popl %ecx
    jmp again
two:
    movw $3, block
    movl $0x4f575421, 0x8000
    call write
stop:
    hlt
    jmp stop
read:
    movb $0x42, %ah
    jmp disk
write:
    movw $0x4300, %ax
disk:
    pushal
    movb drive, %dl
    movw $packet, %si
    int $0x13
    popal
    ret
drive: .byte 0
first: .byte 1
.balign 4
packet: .byte 16, 0
    .word 1, 0x8000, 0
block: .quad 1
.org 510
.word 0xaa55
