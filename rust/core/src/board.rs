//! Wiring of the MT-68 retrofit. The only place GPIO numbers are written down.

/// Every GPIO wired to the keybed, in ascending order. The probe treats them all alike; which are
/// rows and which are columns is a result, not an assumption.
pub const MATRIX_PINS: [u8; 20] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 15, 16, 17, 20, 21, 22];

pub const BUTTON_PIN: u8 = 13; // to GND, active low
pub const LED_PIN: u8 = 25;
pub const SDA_PIN: u8 = 18; // distance sensor
pub const SCL_PIN: u8 = 19;
pub const BCLK_PIN: u8 = 26; // LRCLK is the next pin, GP27
pub const DATA_PIN: u8 = 28;
pub const KEY_COUNT: usize = 49;
pub const LOWEST_NOTE: u8 = 36;

pub const MATRIX_MASK: u32 = {
    let mut mask = 0;
    let mut i = 0;
    while i < MATRIX_PINS.len() {
        mask |= 1 << MATRIX_PINS[i];
        i += 1;
    }
    mask
};

const _: () = assert!(MATRIX_MASK & (1 << BUTTON_PIN) == 0, "button must not be driven by the matrix");
