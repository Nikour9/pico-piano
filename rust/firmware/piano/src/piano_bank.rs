//! The piano recordings in flash, checked before use.
use chip::{flash::Flash, pac};
use pico_piano_core::sample_bank::{SampleBank, SampleBankHeader};

/// Must match tools/piano/bank.py. The last 64 KB of the 4 MB chip are for settings.
const BANK_AT: u32 = 0x4_0000;
const BANK_END: u32 = chip::flash::SETTINGS_AT;
const HEADER_WORDS: usize = size_of::<SampleBankHeader>() / 4;

/// Returns None if there is no complete, undamaged bank.
pub fn open_checked(flash: &Flash, flash_bytes: u32, dma: &pac::DMA) -> Option<SampleBank> {
    if flash_bytes < BANK_END {
        return None;
    }
    let words = flash.words(BANK_AT, BANK_END);
    let bank = SampleBank::open(words)?;
    let header = bank.header();
    if header.total_bytes % 4 != 0 {
        return None;
    }
    let sounds = &words[HEADER_WORDS..header.total_bytes as usize / 4];
    (crc32(sounds, dma) == header.crc32).then_some(bank)
}

/// The DMA unit adds the checksum up as it copies the words to nowhere, faster than the CPU could.
fn crc32(words: &[u32], dma: &pac::DMA) -> u32 {
    const CRC32_REVERSED: u8 = 1;
    let mut sink = 0u32;
    let channel = dma.ch(0);
    // SAFETY: reads `words` and writes `sink`, and both outlive the wait below.
    unsafe {
        dma.sniff_ctrl().write(|w| {
            w.dmach().bits(0).calc().bits(CRC32_REVERSED);
            w.out_rev().set_bit().out_inv().set_bit().en().set_bit()
        });
        dma.sniff_data().write(|w| w.bits(0xFFFF_FFFF));
        channel.ch_read_addr().write(|w| w.bits(words.as_ptr() as u32));
        channel.ch_write_addr().write(|w| w.bits(&raw mut sink as u32));
        channel.ch_trans_count().write(|w| w.bits(words.len() as u32));
        channel.ch_ctrl_trig().write(|w| {
            w.data_size().size_word().incr_read().set_bit().incr_write().clear_bit();
            w.chain_to().bits(0).treq_sel().permanent().sniff_en().set_bit().en().set_bit()
        });
    }
    while channel.ch_ctrl_trig().read().busy().bit_is_set() {}
    let result = dma.sniff_data().read().bits();
    dma.sniff_ctrl().reset();
    // SAFETY: leaves no "finished" flag behind for the next user.
    dma.intr().write(|w| unsafe { w.bits(1) });
    core::hint::black_box(&sink);
    result
}
