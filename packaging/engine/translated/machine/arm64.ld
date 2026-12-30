/* Own */
SECTIONS {
	. = 0x40080000;
	.text : { *(.first) *(.text*) *(.rodata*) }
	.data : { *(.data*) }
	.bss : { *(.bss*) *(COMMON) }
	/DISCARD/ : { *(.note*) *(.comment) *(.eh_frame*) }
	ASSERT(. < 0x40200000, "it has to end before its own pages")
}
