//! Checks the key map against the presses recorded on the real instrument.

use std::collections::HashSet;

use pico_piano_core::board::{KEY_COUNT, MATRIX_MASK};
use pico_piano_core::keymap;

#[test]
fn map_agrees_with_the_recorded_presses() {
    let capture = include_str!("../../../data/matrix-capture.txt");
    let mut key = 0;
    for line in capture.lines().filter(|l| l.starts_with("EP ")).take(KEY_COUNT) {
        let contacts = line.split_once(':').expect("a colon before the contacts").1.trim();
        assert_eq!(contacts.matches('>').count(), 1, "exactly one contact per key: {line}");
        let (row, rest) = contacts.split_once('>').unwrap();
        let col = rest.split('@').next().unwrap();
        let expected = keymap::position(key);
        assert_eq!((row.parse(), col.parse()), (Ok(expected.row), Ok(expected.col)), "key {}", key + 1);
        key += 1;
    }
    assert_eq!(key, KEY_COUNT);
}

#[test]
fn every_key_is_a_different_pair_of_matrix_pins() {
    let positions: Vec<_> = (0..KEY_COUNT).map(keymap::position).map(|p| (p.row, p.col)).collect();
    assert_eq!(positions.iter().collect::<HashSet<_>>().len(), KEY_COUNT);
    assert!(positions.iter().all(|&(row, col)| MATRIX_MASK >> row & 1 == 1 && MATRIX_MASK >> col & 1 == 1));
    assert_eq!((keymap::note(0), keymap::note(KEY_COUNT - 1)), (36, 84));
}
