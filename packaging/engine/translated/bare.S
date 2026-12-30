// Own
// The least program: it says a line and ends. No C library.
.globl _start
_start:
	mov $1, %eax
	mov $1, %edi
	lea text(%rip), %rsi
	mov $5, %edx
	syscall
	mov $60, %eax
	xor %edi, %edi
	syscall
.section .rodata
text:	.ascii "good\n"
