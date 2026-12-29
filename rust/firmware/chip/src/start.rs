//! From power-on to `main`: boot code, copy to RAM, interrupt table.
use core::arch::global_asm;

use rp2040_hal::pac;

use crate::crash::crashed;

/// Word-aligned, because a copy of it is also run from RAM (see `flash`).
#[repr(C, align(4))]
pub(crate) struct Boot2(pub [u8; 256]);

/// The first 256 bytes of flash. The chip's boot ROM checks and runs them; they set the flash
/// up for fast reading and go on to the table at the start of `.start`.
#[used]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".boot2")]
static BOOT2: Boot2 = Boot2(rp2040_boot2::BOOT_LOADER_W25Q080);

unsafe extern "C" {
    fn main() -> !;
    fn PWM_IRQ_WRAP();
}

#[derive(Clone, Copy)]
#[repr(C)]
union Vector {
    code: unsafe extern "C" fn(),
    empty: usize,
}

#[used]
#[unsafe(no_mangle)]
#[unsafe(link_section = ".vectors")]
static VECTORS: [Vector; 48] = {
    let mut table = [Vector { code: crashed }; 48];
    table[0] = Vector { empty: 0 }; // the stack is set already
    table[16 + pac::Interrupt::PWM_IRQ_WRAP as usize] = Vector { code: PWM_IRQ_WRAP };
    table
};

// Runs from flash. Every address and length is a multiple of 16.
global_asm!(
    ".section .start, \"ax\"",
    ".global reset",
    ".thumb_func",
    "reset:",
    // The crystal needs 64 ms to settle, so start it before the copy (`start_clocks` waits for the rest).
    "ldr r0, =0x40024000", // XOSC
    "ldr r1, =0xAA0",      // 1 to 15 MHz
    "str r1, [r0, #0x00]",
    "ldr r1, =46 * 64", // in 256ths of the crystal's cycles, as rp2040-hal works it out
    "str r1, [r0, #0x0C]",
    "ldr r1, =0xFABAA0", // on
    "str r1, [r0, #0x00]",
    // Until then everything runs from the ring oscillator, about 6.5 MHz and at most 12. Divided by 2
    // instead of 16 that is at most 96 MHz, within what the chip and the flash allow.
    "ldr r0, =0x40060010", // ROSC divider
    "ldr r1, =0xAA0 + 2",
    "str r1, [r0]",
    "ldr r0, =__image_load",
    "ldr r1, =__image_start",
    "ldr r2, =__image_end",
    "2: ldmia r0!, {{r3, r4, r5, r6}}",
    "stmia r1!, {{r3, r4, r5, r6}}",
    "cmp r1, r2",
    "blo 2b",
    "ldr r1, =__bss_start",
    "ldr r2, =__bss_end",
    "movs r3, #0",
    "3: cmp r1, r2",
    "bhs 4f",
    "stmia r1!, {{r3}}",
    "b 3b",
    "4: ldr r0, =0xE000ED08", // the interrupt table is now the one in RAM
    "ldr r1, =__image_start",
    "str r1, [r0]",
    "ldr r0, ={main}",
    "blx r0",
    ".pool",
    main = sym main,
);
