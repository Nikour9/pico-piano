/* The whole program is copied from flash to RAM at start-up and runs there, so reading or
   writing the flash can never delay audio or key scanning. */
MEMORY {
  FLASH : ORIGIN = 0x10000000, LENGTH = 256K   /* the piano recordings begin right after */
  RAM   : ORIGIN = 0x20000000, LENGTH = 264K
}
ENTRY(reset)
EXTERN(BOOT2 VECTORS)
/* Core 0's stack grows down from the end of RAM. The first 8 KB there are two banks of their own,
   where the audio core never makes it wait. */
__stack_top = ORIGIN(RAM) + LENGTH(RAM);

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
ASSERT(__stack_top - __bss_end >= 32K, "too little RAM left for the stack")
ASSERT(SIZEOF(.boot2) == 256, "the boot code must be exactly 256 bytes")
