//! Turns a built firmware into the UF2 file that the board's USB drive takes.
//!
//! Usage: cargo run -p uf2 -- <firmware> <out.uf2>
use std::{collections::BTreeMap, env, error::Error, fs};

const FLASH: std::ops::Range<u32> = 0x1000_0000..0x1040_0000;
const PAGE: usize = 256;
const RP2040: u32 = 0xE48B_FF56;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let (Some(input), Some(output), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: uf2 <firmware> <out.uf2>".into());
    };
    let uf2 = pack(&pages(&fs::read(&input)?).ok_or("not a 32-bit firmware file")?);
    fs::write(&output, &uf2)?;
    println!("{output}: {} bytes of flash", uf2.len() / 2);
    Ok(())
}

/// The parts of an ELF file that go into flash, by page.
fn pages(elf: &[u8]) -> Option<BTreeMap<u32, [u8; PAGE]>> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(*elf.get(at..)?.first_chunk()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(*elf.get(at..)?.first_chunk()?));
    if elf.get(..6)? != b"\x7FELF\x01\x01" {
        return None;
    }
    let (table, entry_size, count) = (u32_at(28)?, u16_at(42)?, u16_at(44)?);
    let mut pages = BTreeMap::new();
    for i in 0..usize::from(count) {
        const LOAD: u32 = 1;
        let header = table as usize + i * usize::from(entry_size);
        let (kind, offset, address, size) =
            (u32_at(header)?, u32_at(header + 4)?, u32_at(header + 12)?, u32_at(header + 16)?);
        if kind != LOAD || size == 0 {
            continue;
        }
        if !FLASH.contains(&address) {
            return None;
        }
        for (i, &byte) in elf.get(offset as usize..(offset + size) as usize)?.iter().enumerate() {
            let at = address as usize + i;
            pages.entry((at - at % PAGE) as u32).or_insert([0; PAGE])[at % PAGE] = byte;
        }
    }
    (!pages.is_empty()).then_some(pages)
}

fn pack(pages: &BTreeMap<u32, [u8; PAGE]>) -> Vec<u8> {
    const HAS_FAMILY: u32 = 0x2000;
    let mut uf2 = Vec::with_capacity(pages.len() * 512);
    for (i, (&address, page)) in pages.iter().enumerate() {
        let head = [
            0x0A32_4655,
            0x9E5D_5157,
            HAS_FAMILY,
            address,
            PAGE as u32,
            i as u32,
            pages.len() as u32,
            RP2040,
        ];
        uf2.extend(head.iter().flat_map(|word| word.to_le_bytes()));
        uf2.extend(page);
        uf2.resize(i * 512 + 508, 0);
        uf2.extend(0x0AB1_6F30u32.to_le_bytes());
    }
    uf2
}
