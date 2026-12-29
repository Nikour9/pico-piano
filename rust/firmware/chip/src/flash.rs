//! The flash chip. While it is being written, or asked something, nobody can read it, so this
//! only works because the whole program runs from RAM. Interrupts stay on.
use core::sync::atomic::{Ordering::SeqCst, compiler_fence};

use crate::{hal::rom_data, pac, start::Boot2};

const MAPPED: u32 = 0x1000_0000;
/// The same bytes past the read cache: what the chip really holds.
const UNCACHED: u32 = 0x1300_0000;
/// The program and the recordings come before, and are never written while running.
pub const SETTINGS_AT: u32 = 0x3F_0000;
const SETTINGS_END: u32 = 0x40_0000;
pub const SECTOR_BYTES: u32 = 4096;
pub const PAGE_BYTES: usize = 256;

/// In RAM, unlike the original.
static FAST_READING: Boot2 = Boot2(rp2040_boot2::BOOT_LOADER_W25Q080);

pub struct Flash {
    /// The chip's size in bytes, or 0 if it gave no sensible answer.
    pub size: u32,
    /// Different for every board.
    pub unique_id: [u8; 8],
}

impl Flash {
    /// Asks the chip who it is. For that nobody may read it, so this belongs to the start.
    pub(crate) fn new() -> Self {
        let mut flash = Self { size: 0, unique_id: [0; 8] };
        let mut data = [0x9F, 0, 0, 0]; // JEDEC ID; the last byte is log2 of the size
        flash.command(&mut data);
        if (16..=24).contains(&data[3]) {
            flash.size = 1 << data[3];
        }
        let mut data = [0; 13]; // the command, four bytes of pause, the answer
        data[0] = 0x4B;
        flash.command(&mut data);
        flash.unique_id = core::array::from_fn(|i| data[5 + i]);
        flash
    }

    /// Words from the part that is never written while running.
    pub fn words(&self, from: u32, to: u32) -> &'static [u32] {
        assert!(from.is_multiple_of(4) && from <= to && to <= SETTINGS_AT);
        // SAFETY: mapped, aligned, and never written: see `check`.
        unsafe { core::slice::from_raw_parts((MAPPED + from) as *const u32, (to - from) as usize / 4) }
    }

    /// Reads from the settings area.
    pub fn read_settings<const N: usize>(&self, offset: u32) -> [u8; N] {
        let at = Self::check(offset, N as u32);
        // SAFETY: mapped memory; writing needs `&mut self`.
        unsafe { core::ptr::read_volatile((UNCACHED + at) as *const [u8; N]) }
    }

    /// Clears one sector of the settings area to ones. Takes 45 ms, or 400 at worst.
    ///
    /// # Safety
    /// Nothing may read the flash meanwhile, on either core or by DMA.
    pub unsafe fn erase_settings(&mut self, offset: u32) {
        assert!(offset.is_multiple_of(SECTOR_BYTES));
        let at = Self::check(offset, SECTOR_BYTES);
        const BLOCK_BYTES: u32 = 1 << 16;
        const ERASE_BLOCK: u8 = 0xD8;
        // SAFETY: inside the settings area, as `check` made sure.
        self.without_reading(|| unsafe {
            rom_data::flash_range_erase(at, SECTOR_BYTES as usize, BLOCK_BYTES, ERASE_BLOCK);
        });
    }

    /// Writes one page of the settings area. Can only turn ones into zeros.
    ///
    /// # Safety
    /// As for `erase_settings`.
    pub unsafe fn program_settings(&mut self, offset: u32, page: &[u8; PAGE_BYTES]) {
        assert!(offset.is_multiple_of(PAGE_BYTES as u32));
        let at = Self::check(offset, PAGE_BYTES as u32);
        // SAFETY: inside the settings area, as `check` made sure.
        self.without_reading(|| unsafe { rom_data::flash_range_program(at, page.as_ptr(), PAGE_BYTES) });
    }

    fn check(offset: u32, bytes: u32) -> u32 {
        assert!(offset <= SETTINGS_END - SETTINGS_AT - bytes);
        SETTINGS_AT + offset
    }

    /// Sends the bytes and replaces them by what came back.
    fn command(&mut self, data: &mut [u8]) {
        self.without_reading(|| {
            // SAFETY: nobody else uses these while reading is off.
            let (ssi, io) = unsafe { (&*pac::XIP_SSI::ptr(), &*pac::IO_QSPI::ptr()) };
            let select = |low: bool| {
                io.gpio_qspiss()
                    .gpio_ctrl()
                    .modify(|_, w| if low { w.outover().low() } else { w.outover().high() });
                let _ = io.gpio_qspiss().gpio_ctrl().read(); // wait until it has taken effect
            };
            select(true);
            let (mut sent, mut received) = (0, 0);
            while received < data.len() {
                let status = ssi.sr().read();
                // Never more under way than the queue holds, even if an interrupt comes between.
                if status.tfnf().bit() && sent < data.len() && sent - received < 14 {
                    // SAFETY: any byte may be sent.
                    ssi.dr0().write(|w| unsafe { w.bits(data[sent].into()) });
                    sent += 1;
                }
                if status.rfne().bit() {
                    data[received] = ssi.dr0().read().bits() as u8;
                    received += 1;
                }
            }
            select(false);
        });
    }

    fn without_reading(&mut self, work: impl FnOnce()) {
        // SAFETY: only this function changes them, and `&mut self` allows one at a time.
        let (pads, xip) = unsafe { (&*pac::PADS_QSPI::ptr(), &*pac::XIP_CTRL::ptr()) };
        let pad = |i: usize| pads.gpio_qspi_sclk().as_ptr().wrapping_add(i);
        // SAFETY: the pads' six registers are consecutive.
        let saved: [u32; 6] = core::array::from_fn(|i| unsafe { pad(i).read_volatile() });
        let cache = xip.ctrl().read().bits();
        compiler_fence(SeqCst);
        // SAFETY: the order the boot ROM's documentation asks for. The last call is a function
        // made to be run from RAM that sets up fast reading and returns.
        unsafe {
            rom_data::connect_internal_flash();
            rom_data::flash_exit_xip();
            work();
            rom_data::flash_flush_cache(); // also hands the chip-select pin back
            let start_reading: unsafe extern "C" fn() =
                core::mem::transmute(FAST_READING.0.as_ptr() as usize | 1);
            start_reading();
            for (i, value) in saved.into_iter().enumerate() {
                pad(i).write_volatile(value);
            }
            xip.ctrl().write(|w| w.bits(cache));
        }
        compiler_fence(SeqCst);
    }
}
