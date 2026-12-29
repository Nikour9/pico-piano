//! Key wiring, measured on the real keybed (data/matrix-capture.txt).
//!
//! Nine rows of six keys, left to right. The keybed has two column groups: the first three rows use
//! the low group, the rest use the high group. GP12 is the sixth column of both groups; that is the
//! real wiring, not a typo. Each key conducts only from column to row, so rows must be driven and
//! columns read.

use crate::board;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Position {
    /// GPIO driven low.
    pub row: u8,
    /// GPIO that reads low when the key is down.
    pub col: u8,
}

pub const ROWS: [u8; 9] = [21, 20, 1, 2, 0, 4, 3, 5, 6];
pub const COLUMNS: usize = 6;
const LOW_COLS: [u8; COLUMNS] = [22, 16, 17, 15, 14, 12];
const HIGH_COLS: [u8; COLUMNS] = [7, 8, 9, 10, 11, 12];
const LOW_GROUP_ROWS: usize = 3;

/// Key 0 is the leftmost.
pub const fn position(key: usize) -> Position {
    let row = key / COLUMNS;
    let col = key % COLUMNS;
    Position { row: ROWS[row], col: if row < LOW_GROUP_ROWS { LOW_COLS[col] } else { HIGH_COLS[col] } }
}

pub const fn note(key: usize) -> u8 {
    board::LOWEST_NOTE + key as u8
}
