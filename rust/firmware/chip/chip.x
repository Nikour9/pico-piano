/* The whole program is copied from flash to RAM at start-up and runs there, so reading or
   writing the flash can never delay audio or key scanning. */
MEMORY {
  FLASH : ORIGIN = 0x10000000, LENGTH = 256K   /* the piano recordings begin right after */
  RAM   : ORIGIN = 0x20000000, LENGTH = 256K
  STACK : ORIGIN = 0x20040000, LENGTH = 8K     /* core 0; two banks the other core never uses */
}
ENTRY(reset)
EXTERN(BOOT2 VECTORS)
__stack_top = ORIGIN(STACK) + LENGTH(STACK);

SECTIONS {
  .boot2 ORIGIN(FLASH) : { KEEP(*(.boot2)) } > FLASH
  .start 0x10000100 : { LONG(__stack_top) LONG(reset | 1) KEEP(*(.start)) . = ALIGN(16); } > FLASH

  /* One section, so that flash and RAM hold it with the same layout. */
  .image ORIGIN(RAM) : {
    KEEP(*(.vectors))
    *(.text .text.*)
    . = ALIGN(4);
    *(.rodata .rodata.*)
    . = ALIGN(4);
    *(.data .data.*)
    . = ALIGN(16);
  } > RAM AT > FLASH
  __image_load = LOADADDR(.image);
  __image_start = ADDR(.image);
  __image_end = ADDR(.image) + SIZEOF(.image);

  .bss (NOLOAD) : {
    __bss_start = .;
    *(.bss .bss.*) *(COMMON)
    . = ALIGN(16);
    __bss_end = .;
  } > RAM

  /DISCARD/ : { *(.ARM.exidx .ARM.exidx.*) *(.ARM.extab.*) }
}
ASSERT(SIZEOF(.boot2) == 256, "the boot code must be exactly 256 bytes")
