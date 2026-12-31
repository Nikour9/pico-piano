//! Everything about the instrument that does not touch the chip, so it runs and is tested on a PC too.
#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod board;
pub mod contact_probe;
pub mod debounce;
pub mod hand_pedal;
pub mod hand_tracker;
pub mod keymap;
pub mod loops;
pub mod midi_in;
pub mod midi_out;
pub mod pc_audio;
pub mod sample_bank;
pub mod settings;
pub mod space;
pub mod spsc_queue;
pub mod synth;
pub mod tables;
pub mod theremin;
pub mod vl53l0x;
