//! What a crash leaves behind for the next start, in the watchdog's registers: they survive a restart.
//! The board restarts at once, so a broken note does not drone on until the watchdog bites.
use core::{arch::global_asm, panic::Location};

use crate::{pac, watchdog};

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    Panic = 1,
    Fault = 2,
    /// The main loop stood still. `pc` is where.
    Hang = 3,
}

#[derive(Clone, Copy)]
pub struct Crash {
    pub kind: Kind,
    pub core: u8,
    /// Of the exception: 3 is a hard fault, 16 and up an interrupt nobody asked for.
    pub exception: u8,
    pub pc: u32,
    pub lr: u32,
    pub sp: u32,
    /// For a panic.
    pub place: Option<&'static Location<'static>>,
}

const MARK: u32 = 0xC4A5_0000;

unsafe extern "C" {
    static __image_start: u8;
    static __image_end: u8;
}

fn registers() -> &'static pac::watchdog::RegisterBlock {
    // SAFETY: scratch registers 1 to 3 and 5 to 7 are used only here.
    unsafe { &*pac::WATCHDOG::ptr() }
}

/// Remembers the crash. The first one counts: it may be the cause of the next.
fn record(kind: Kind, exception: u32, pc: u32, lr: u32, sp: u32) {
    let w = registers();
    if w.scratch1().read().bits() >> 16 == MARK >> 16 {
        return;
    }
    // SAFETY: a register that only says which core this is.
    let core = unsafe { &*pac::SIO::ptr() }.cpuid().read().bits();
    let head = MARK | (kind as u32) << 12 | core << 8 | exception & 0xFF;
    // SAFETY: plain storage.
    unsafe {
        w.scratch2().write(|w| w.bits(pc));
        w.scratch3().write(|w| w.bits(lr));
        w.scratch5().write(|w| w.bits(sp));
        w.scratch6().write(|w| w.bits(head ^ pc ^ lr ^ sp)); // tells a record from old noise
        w.scratch1().write(|w| w.bits(head));
    }
}

/// The record of the last run, if there is one. Forgets it.
pub(crate) fn take() -> Option<Crash> {
    let w = registers();
    let (head, pc) = (w.scratch1().read().bits(), w.scratch2().read().bits());
    let (lr, sp) = (w.scratch3().read().bits(), w.scratch5().read().bits());
    // SAFETY: plain storage.
    unsafe { w.scratch1().write(|w| w.bits(0)) };
    if head & 0xFFFF_0000 != MARK || w.scratch6().read().bits() != head ^ pc ^ lr ^ sp {
        return None;
    }
    let kind = match head >> 12 & 15 {
        1 => Kind::Panic,
        2 => Kind::Fault,
        3 => Kind::Hang,
        _ => return None,
    };
    let place = if kind == Kind::Panic { place(pc) } else { None };
    Some(Crash { kind, core: (head >> 8 & 15) as u8, exception: head as u8, pc, lr, sp, place })
}

/// The text of a panic's place is part of the program, so its address still holds. Checked all the same.
fn place(at: u32) -> Option<&'static Location<'static>> {
    let image = &raw const __image_start as u32..&raw const __image_end as u32;
    let inside = |from: u32, bytes: u32| from >= image.start && from < image.end && image.end - from >= bytes;
    if !at.is_multiple_of(4) || !inside(at, size_of::<Location>() as u32) {
        return None;
    }
    // SAFETY: inside the program's own constants, and only shown.
    let place = unsafe { &*(at as *const Location<'static>) };
    let file = place.file();
    (inside(file.as_ptr() as u32, file.len() as u32) && file.len() < 100 && file.is_ascii()).then_some(place)
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let place = info.location().map_or(0, |place| core::ptr::from_ref(place) as u32);
    record(Kind::Panic, 0, place, 0, crate::cortex_m::register::msp::read());
    watchdog::restart_now()
}

/// Called with a stack of its own, since a broken one may be the reason.
extern "C" fn fault(frame: u32, exception: u32) -> ! {
    // The processor put eight words there: r0 to r3, r12, lr, pc, flags.
    let good = frame.is_multiple_of(4) && (0x2000_0000..0x2004_2000 - 32).contains(&frame);
    // SAFETY: inside the memory.
    let word = |i: u32| if good { unsafe { ((frame + 4 * i) as *const u32).read_volatile() } } else { 0 };
    record(Kind::Fault, exception, word(6), word(5), frame);
    watchdog::restart_now()
}

unsafe extern "C" {
    /// For the interrupt table: every fault, and every interrupt nobody asked for.
    pub(crate) fn crashed();
}
global_asm!(
    ".section .text.crashed, \"ax\"",
    ".global crashed",
    ".thumb_func",
    "crashed:",
    "cpsid i",
    "mrs r0, msp",
    "mrs r1, ipsr",
    "ldr r2, =CRASH_STACK + 256",
    "msr msp, r2",
    "bl {fault}",
    ".pool",
    ".section .bss.CRASH_STACK, \"aw\", %nobits",
    ".balign 8",
    "CRASH_STACK: .space 256",
    ".text",
    fault = sym fault,
);

/// For an interrupt that sees that the main loop stands still. `frame`: what it interrupted.
pub fn note_hang(frame: &[u32; 8]) {
    record(Kind::Hang, 0, frame[6], frame[5], core::ptr::from_ref(frame) as u32);
}
