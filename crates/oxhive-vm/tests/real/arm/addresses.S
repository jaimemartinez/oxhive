/* What addresses.c cannot say in C: the start, the exceptions and each access that may fail. */
.text
.global _start
_start:
    adrp    x1, stacks
    add     x1, x1, :lo12:stacks
    add     sp, x1, #16384
    bl      machine
    b       .

/* Where PSCI starts the other processor, still without MMU. */
.global second
second:
    adrp    x1, stacks
    add     x1, x1, :lo12:stacks
    add     sp, x1, #32768
    bl      other
    b       .

/* Leaves. What fails comes back here as -1, to whoever called. */
.global first_access, last_access
first_access:
.global get
get:    ldr     x0, [x0]
        ret
.global get_as_user
get_as_user:
        ldtr    x0, [x0]
        ret
.global put
put:    str     x1, [x0]
        mov     x0, #0
        ret
last_access:

/* A block that goes on in the address itself, so that the address of the next block comes from a register. */
.global call
call:   str     x30, [sp, #-16]!
        blr     x0
        ldr     x30, [sp], #16
        ret

/* The same address as a program. It comes back through its svc, or its fault, still with our stack. */
.global call_as_user
call_as_user:
        msr     elr_el1, x0
        mov     x1, #0x3c0
        msr     spsr_el1, x1
        eret

.global psci
psci:   hvc     #0
        ret

.macro vector to
    .balign 128
    b       \to
.endm
.balign 2048
.global vectors
vectors:
    .rept 4
    vector  unexpected
    .endr
    vector  same
    .rept 3
    vector  unexpected
    .endr
    vector  lower
    .rept 7
    vector  unexpected
    .endr

same:
    mrs     x9, esr_el1
    lsr     x10, x9, #26
    cmp     x10, #0x21              /* fetch */
    b.eq    1f
    cmp     x10, #0x25              /* data */
    b.ne    unexpected
    mrs     x10, elr_el1
    adr     x11, first_access
    cmp     x10, x11
    b.lo    unexpected
    adr     x11, last_access
    cmp     x10, x11
    b.hs    unexpected
1:  mov     x0, #-1
    msr     elr_el1, x30
    eret

lower:
    mrs     x9, esr_el1
    lsr     x10, x9, #26
    cmp     x10, #0x15              /* svc */
    b.eq    2f
    cmp     x10, #0x20
    b.eq    1f
    cmp     x10, #0x24
    b.ne    unexpected
1:  mov     x0, #-1
2:  ret

unexpected:
    mrs     x0, esr_el1
    mrs     x1, elr_el1
    mrs     x2, far_el1
    bl      stop
    b       .
