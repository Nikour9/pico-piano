//! The board's form of the tables. The loops themselves are compared on the chip, see `firmware/loops`.

use pico_piano_core::loops::plain::read;
use pico_piano_core::tables::{ORGAN, OVERTONES, SINE, TABLE_BITS, TABLE_SIZE, THEREMIN, pack};

/// What `loops::thumb` does, with the phase inverted.
fn read_packed(packed: &[u32; TABLE_SIZE], inverted: u32) -> i32 {
    let word = packed[(inverted >> (32 - TABLE_BITS)) as usize] as i32;
    let low_half = i32::from(word as i16);
    low_half.wrapping_mul(inverted as i32 >> 6).wrapping_add(word) >> 16
}

/// Every entry with every fraction. The lowest 6 bits of a phase count in neither form.
#[test]
fn packed_tables_read_the_same_everywhere() {
    for table in [&SINE, &ORGAN, &THEREMIN, &OVERTONES] {
        let packed = pack(table);
        for at in 0..1u32 << 26 {
            let phase = at << 6;
            assert_eq!(read_packed(&packed, !phase), read(table, phase), "phase {phase:#x}");
        }
    }
}
