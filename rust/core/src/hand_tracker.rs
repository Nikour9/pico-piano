//! Turns raw distance readings into a steady hand position.
//!
//! A hand appears after two readings that agree and is gone after two misses. One wild reading is
//! ignored. Smoothing is strong while the hand is still and light while it moves (the "One Euro"
//! filter), so held notes are calm and quick moves are not late.

use crate::vl53l0x::DistanceReading;

#[derive(Default)]
pub struct HandTracker {
    last_us: u32,
    raw: f32,
    mm: f32,
    speed: f32,
    candidate: Option<f32>,
    present: bool,
    misses: u8,
}

impl HandTracker {
    pub const NEAR_MM: f32 = 60.0;
    pub const FAR_MM: f32 = 420.0;
    /// A little past `FAR_MM`, so the edge cannot chatter.
    pub const LEAVE_MM: f32 = 440.0;
    /// More than a hand moves between two readings.
    pub const JUMP_MM: f32 = 80.0;
    pub const STALE_US: u32 = 100_000;
    const STILL_HZ: f32 = 1.5;
    const SPEED_GAIN: f32 = 0.03;
    const SPEED_HZ: f32 = 2.0;

    pub fn update(&mut self, r: &DistanceReading) {
        let mm = f32::from(r.mm);
        let dt = (r.time_us.wrapping_sub(self.last_us) as f32 * 1e-6).clamp(0.005, 0.1);
        self.last_us = r.time_us;
        if !r.valid || mm > if self.present { Self::LEAVE_MM } else { Self::FAR_MM } {
            self.candidate = None;
            if self.present {
                self.misses += 1;
                if self.misses >= 2 {
                    self.present = false;
                }
            }
            return;
        }
        self.misses = 0;
        if !self.present || (mm - self.raw).abs() >= Self::JUMP_MM {
            if self.candidate.is_some_and(|c| (mm - c).abs() < Self::JUMP_MM) {
                self.present = true;
                self.candidate = None;
                self.raw = mm;
                self.mm = mm;
                self.speed = 0.0;
            } else {
                self.candidate = Some(mm);
            }
            return;
        }
        self.candidate = None;
        let speed = (mm - self.raw) / dt;
        self.raw = mm;
        self.speed += smoothing(Self::SPEED_HZ, dt) * (speed - self.speed);
        self.mm += smoothing(Self::STILL_HZ + Self::SPEED_GAIN * self.speed.abs(), dt) * (mm - self.mm);
    }

    /// Call regularly: a sensor that stops talking means no hand.
    pub fn tick(&mut self, now_us: u32) {
        if self.present && now_us.wrapping_sub(self.last_us) as i32 > Self::STALE_US as i32 {
            self.present = false;
        }
    }

    pub fn present(&self) -> bool {
        self.present
    }
    pub fn mm(&self) -> f32 {
        self.mm
    }
    /// Millimetres per second.
    pub fn speed(&self) -> f32 {
        self.speed
    }
}

#[allow(clippy::approx_constant)] // the value it was tuned with
fn smoothing(hz: f32, dt: f32) -> f32 {
    let x = 6.2832 * hz * dt;
    x / (1.0 + x)
}
