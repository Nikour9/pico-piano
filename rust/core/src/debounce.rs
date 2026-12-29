//! Debouncing for the keys and the GP13 button.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Press,
    Release,
}

/// Fast to press, slow to release: a press only has to outlast a noise spike, while a release waits
/// until contact bounce is over. Call at 2 kHz.
#[derive(Clone, Copy)]
pub struct KeyDebouncer {
    count: u8,
    down: bool,
}

impl KeyDebouncer {
    pub const PRESS_SCANS: u8 = 2; // 0.25 to 0.5 ms, at 4000 scans a second
    pub const RELEASE_SCANS: u8 = 32; // 8 ms

    pub const fn new() -> Self {
        Self { count: 0, down: false }
    }

    #[inline]
    pub fn update(&mut self, closed: bool) -> Option<Edge> {
        if closed == self.down {
            self.count = 0;
            return None;
        }
        self.count += 1;
        if self.count < if self.down { Self::RELEASE_SCANS } else { Self::PRESS_SCANS } {
            return None;
        }
        self.count = 0;
        self.down = closed;
        Some(if closed { Edge::Press } else { Edge::Release })
    }

    pub fn down(&self) -> bool {
        self.down
    }
}

impl Default for KeyDebouncer {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonEvent {
    Tap,
    Hold,
}

/// Tap fires on release. Hold fires as soon as the level has been low without any interruption for
/// `HOLD_US`, and suppresses the tap.
#[derive(Default)]
pub struct Button {
    changed_us: u32,
    started: bool,
    raw: bool,
    pressed: bool,
    held: bool,
    armed: bool, // ignore a button already held at power-on
}

impl Button {
    pub const STABLE_US: u32 = 35_000;
    pub const HOLD_US: u32 = 1_000_000;

    pub fn update(&mut self, low: bool, now_us: u32) -> Option<ButtonEvent> {
        if low != self.raw || !self.started {
            self.raw = low;
            self.changed_us = now_us;
            self.started = true;
        }
        let stable = now_us.wrapping_sub(self.changed_us);
        if stable >= Self::STABLE_US && self.raw != self.pressed {
            self.pressed = self.raw;
            if self.pressed {
                self.held = false;
            } else {
                let tap = self.armed && !self.held;
                self.armed = true;
                if tap {
                    return Some(ButtonEvent::Tap);
                }
            }
        }
        if !self.pressed && !self.raw && stable >= Self::STABLE_US {
            self.armed = true;
        }
        if self.armed && self.pressed && self.raw && !self.held && stable >= Self::HOLD_US {
            self.held = true;
            return Some(ButtonEvent::Hold);
        }
        None
    }

    /// While pressed, the button can act as a shift for the keys. Calling `use_as_shift()` cancels
    /// this press's tap and hold.
    pub fn pressed(&self) -> bool {
        self.pressed && self.armed
    }
    pub fn use_as_shift(&mut self) {
        self.held = true;
    }
}
