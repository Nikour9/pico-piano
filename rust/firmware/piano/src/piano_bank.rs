//! The piano recordings in flash, checked before use.
use core::sync::atomic::AtomicU32;

use chip::{flash::Flash, pac, time};
use pico_piano_core::sample_bank::{SampleBank, SampleBankHeader};

/// Must match tools/piano/bank.py. The last 64 KB of the 4 MB chip are for settings.
const BANK_AT: u32 = 0x4_0000;
const BANK_END: u32 = chip::flash::SETTINGS_AT;
const HEADER_WORDS: usize = size_of::<SampleBankHeader>() / 4;

/// Adds up the bank's checksum while everything else goes on. Until it is done, nothing may write to the
/// flash.
pub struct Check {
    running: bool,
    expected: u32,
    begun_us: u32,
    pub took_us: u32,
}

/// Channels 0 and 1 play the sound.
const CHANNEL: usize = 4;
static SINK: AtomicU32 = AtomicU32::new(0);

fn dma() -> &'static pac::dma::RegisterBlock {
    // SAFETY: `Check` uses its own channel, and the checksum unit, which nobody else does.
    unsafe { &*pac::DMA::ptr() }
}

/// Where the bank would be, or nothing if the chip is too small.
pub fn area(flash: &Flash) -> &'static [u32] {
    if flash.size < BANK_END { &[] } else { flash.words(BANK_AT, BANK_END) }
}

/// The bank, if it looks like one, and the check that will tell whether it is undamaged.
pub fn open(words: &'static [u32]) -> (Option<SampleBank>, Check) {
    let mut check = Check { running: false, expected: 0, begun_us: time::now_us(), took_us: 0 };
    let bank = SampleBank::open(words).filter(|bank| bank.header().total_bytes % 4 == 0);
    if let Some(bank) = &bank {
        check.expected = bank.header().crc32;
        check.start(&words[HEADER_WORDS..bank.header().total_bytes as usize / 4]);
    }
    (bank, check)
}

impl Check {
    /// The DMA unit adds the checksum up as it copies the words to nowhere, faster than the CPU could.
    fn start(&mut self, words: &'static [u32]) {
        const CRC32_REVERSED: u8 = 1;
        let (dma, channel) = (dma(), dma().ch(CHANNEL));
        // SAFETY: reads `words` and writes `SINK`, and both last forever.
        unsafe {
            dma.sniff_ctrl().write(|w| {
                w.dmach().bits(CHANNEL as u8).calc().bits(CRC32_REVERSED);
                w.out_rev().set_bit().out_inv().set_bit().en().set_bit()
            });
            dma.sniff_data().write(|w| w.bits(0xFFFF_FFFF));
            channel.ch_read_addr().write(|w| w.bits(words.as_ptr() as u32));
            channel.ch_write_addr().write(|w| w.bits(SINK.as_ptr() as u32));
            channel.ch_trans_count().write(|w| w.bits(words.len() as u32));
            channel.ch_ctrl_trig().write(|w| {
                w.data_size().size_word().incr_read().set_bit().incr_write().clear_bit();
                w.chain_to().bits(CHANNEL as u8).treq_sel().permanent().sniff_en().set_bit().en().set_bit()
            });
        }
        self.running = true;
    }

    pub fn running(&self) -> bool {
        self.running
    }

    /// Once, when it is done: whether the bank is undamaged.
    pub fn poll(&mut self) -> Option<bool> {
        if !self.running || dma().ch(CHANNEL).ch_ctrl_trig().read().busy().bit() {
            return None;
        }
        self.running = false;
        let good = dma().sniff_data().read().bits() == self.expected;
        dma().sniff_ctrl().reset();
        self.took_us = time::now_us().wrapping_sub(self.begun_us);
        Some(good)
    }
}
