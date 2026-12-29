//! Pitch bend from the PC, in semitones.

/// Follows the messages that set the range, which is 2 semitones until the PC says otherwise.
pub struct BendIn {
    parameter: [u8; 2],
    range: u8,
    wheel: i32,
}

impl BendIn {
    const NONE: [u8; 2] = [127, 127];
    const MOST: u8 = 24;

    pub const fn new() -> Self {
        Self { parameter: Self::NONE, range: 2, wheel: 0 }
    }

    /// A controller message. Returns the new bend if it changes.
    pub fn controller(&mut self, number: u8, value: u8) -> Option<i16> {
        match number {
            101 => self.parameter[0] = value,
            100 => self.parameter[1] = value,
            98 | 99 => self.parameter = Self::NONE, // another kind of parameter
            6 if self.parameter == [0, 0] => {
                self.range = value.min(Self::MOST);
                return Some(self.semitones());
            }
            121 => {
                (self.parameter, self.wheel) = (Self::NONE, 0);
                return Some(0);
            }
            _ => {}
        }
        None
    }
    pub fn wheel(&mut self, low: u8, high: u8) -> i16 {
        self.wheel = (i32::from(high & 127) << 7 | i32::from(low & 127)) - 8192;
        self.semitones()
    }
    /// Q8.
    fn semitones(&self) -> i16 {
        ((self.wheel * i32::from(self.range) + 16) >> 5) as i16
    }
}

impl Default for BendIn {
    fn default() -> Self {
        Self::new()
    }
}
