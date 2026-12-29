//! A hand near the sensor holds the piano's sustain pedal down.

use crate::hand_tracker::HandTracker;

#[derive(Default)]
pub struct HandPedal {
    down: bool,
    blocked: bool,
}

impl HandPedal {
    // Two distances, so a hand resting near one of them cannot make the pedal flutter.
    pub const DOWN_MM: f32 = 250.0;
    pub const UP_MM: f32 = 300.0;

    /// No hand, or no working sensor, always means pedal up.
    pub fn update(&mut self, hand: &HandTracker) -> bool {
        let limit = if self.down || self.blocked { Self::UP_MM } else { Self::DOWN_MM };
        let near = hand.present() && hand.mm() < limit;
        if !near {
            self.blocked = false;
        }
        self.down = near && !self.blocked;
        self.down
    }
    pub fn lift(&mut self) {
        self.down = false;
    }
    /// Up until the hand has moved away.
    pub fn panic(&mut self) {
        self.down = false;
        self.blocked = true;
    }
}
