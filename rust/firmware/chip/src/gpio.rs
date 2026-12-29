//! Pins. Every access is a single write to a set or clear register, so any code on either core
//! may use its own pins without disturbing others.
use crate::pac;

fn sio() -> &'static pac::sio::RegisterBlock {
    // SAFETY: used for the atomic set and clear registers and for reading inputs.
    unsafe { &*pac::SIO::ptr() }
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Function {
    I2c = 3,
    Sio = 5,
    Pio0 = 6,
}

pub fn set_function(pin: u8, function: Function) {
    // SAFETY: each pin has its own registers, and only its user calls this.
    let (pads, io) = unsafe { (&*pac::PADS_BANK0::ptr(), &*pac::IO_BANK0::ptr()) };
    pads.gpio(pin.into()).modify(|_, w| w.ie().set_bit().od().clear_bit());
    // SAFETY: the value is one of the chip's functions.
    io.gpio(pin.into()).gpio_ctrl().write(|w| unsafe { w.funcsel().bits(function as u8) });
}

fn mask(pin: u8) -> u32 {
    1 << pin
}

/// An input with its pull-up on. `pull_low` and `release` then drive it like an open drain.
pub fn input_pull_up(pin: u8) {
    release(pin);
    set(pin, false);
    set_function(pin, Function::Sio);
    pull_up(pin);
}

pub fn pull_up(pin: u8) {
    // SAFETY: as in `set_function`.
    let pads = unsafe { &*pac::PADS_BANK0::ptr() };
    pads.gpio(pin.into()).modify(|_, w| w.pue().set_bit().pde().clear_bit());
}

/// Drives the pin at the level last `set`.
pub fn drive(pin: u8) {
    // SAFETY: affects this pin only.
    sio().gpio_oe_set().write(|w| unsafe { w.bits(mask(pin)) });
}

pub fn release(pin: u8) {
    // SAFETY: affects this pin only.
    sio().gpio_oe_clr().write(|w| unsafe { w.bits(mask(pin)) });
}

pub fn set(pin: u8, high: bool) {
    // SAFETY: affects this pin only.
    if high {
        sio().gpio_out_set().write(|w| unsafe { w.bits(mask(pin)) });
    } else {
        sio().gpio_out_clr().write(|w| unsafe { w.bits(mask(pin)) });
    }
}

/// All pins, one bit each.
pub fn read_all() -> u32 {
    sio().gpio_in().read().bits()
}

pub fn is_low(pin: u8) -> bool {
    read_all() & mask(pin) == 0
}
