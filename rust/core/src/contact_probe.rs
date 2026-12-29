//! Turns raw matrix scans into "episodes": everything that touched between one all-open moment and the
//! next. Pressing one key gives one episode, whatever the wiring behind it turns out to be.

use crate::board::MATRIX_PINS;

const N: usize = MATRIX_PINS.len();

/// `frame[i]` is the GPIO bitmask that read low while `MATRIX_PINS[i]` was driven low.
pub type ContactFrame = [u32; N];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Contact {
    pub driven: u8,
    pub sensed: u8,
    /// After the first contact of the episode.
    pub delay_us: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Episode {
    contacts: [Contact; Self::MAX_CONTACTS],
    count: u8,
    /// More contacts than we could store.
    pub overflow: bool,
    pub start_us: u32,
    pub duration_us: u32,
}

impl Episode {
    pub const MAX_CONTACTS: usize = 12;
    pub const EMPTY: Self = Self {
        contacts: [Contact { driven: 0, sensed: 0, delay_us: 0 }; Self::MAX_CONTACTS],
        count: 0,
        overflow: false,
        start_us: 0,
        duration_us: 0,
    };
    pub fn contacts(&self) -> &[Contact] {
        &self.contacts[..usize::from(self.count)]
    }
}

pub struct ContactProbe {
    baseline: ContactFrame,
    run: [[u8; N]; N],
    first_seen: [[u32; N]; N],
    episode: Episode,
    last_closed_us: u32,
    active: bool,
    finished: bool,
}

impl ContactProbe {
    /// A contact counts once it is seen in this many consecutive scans.
    pub const CONFIRM_SCANS: u8 = 3;
    /// An episode ends after everything has been open for this long.
    pub const RELEASE_US: u32 = 15_000;

    pub const fn new() -> Self {
        Self {
            baseline: [0; N],
            run: [[0; N]; N],
            first_seen: [[0; N]; N],
            episode: Episode::EMPTY,
            last_closed_us: 0,
            active: false,
            finished: false,
        }
    }

    /// Contacts present in `frame` are ignored from now on (e.g. a wiring short).
    pub fn set_baseline(&mut self, frame: ContactFrame) {
        self.baseline = frame;
        self.reset();
    }
    pub fn baseline(&self) -> &ContactFrame {
        &self.baseline
    }
    pub fn active(&self) -> bool {
        self.active
    }

    /// Feed one scan. Returns an episode when it has just finished.
    pub fn update(&mut self, raw: &ContactFrame, now_us: u32) -> Option<Episode> {
        if self.finished {
            self.reset();
        }

        let mut any_closed = false;
        for d in 0..N {
            let closed = raw[d] & !self.baseline[d];
            any_closed |= closed != 0;
            for s in 0..N {
                let on = closed >> MATRIX_PINS[s] & 1 != 0;
                let run = &mut self.run[d][s];
                if !on {
                    if *run < Self::CONFIRM_SCANS {
                        *run = 0; // confirmed contacts stay latched
                    }
                    continue;
                }
                if *run >= Self::CONFIRM_SCANS {
                    continue;
                }
                if *run == 0 {
                    self.first_seen[d][s] = now_us;
                }
                *run += 1;
                if *run == Self::CONFIRM_SCANS {
                    self.add(MATRIX_PINS[d], MATRIX_PINS[s], self.first_seen[d][s]);
                }
            }
        }

        if !self.active {
            return None;
        }
        if any_closed {
            self.last_closed_us = now_us;
            return None;
        }
        if now_us.wrapping_sub(self.last_closed_us) < Self::RELEASE_US {
            return None;
        }
        self.episode.duration_us = self.last_closed_us.wrapping_sub(self.episode.start_us);
        self.finished = true;
        self.active = false;
        Some(self.episode)
    }

    fn reset(&mut self) {
        self.run = [[0; N]; N];
        self.episode = Episode::EMPTY;
        self.active = false;
        self.finished = false;
    }

    fn add(&mut self, driven: u8, sensed: u8, seen_us: u32) {
        if !self.active {
            self.active = true;
            self.episode.start_us = seen_us;
            self.last_closed_us = seen_us;
        }
        // Confirmation order can differ from closing order by a scan or two.
        let delta = seen_us.wrapping_sub(self.episode.start_us) as i32;
        let Some(slot) = self.episode.contacts.get_mut(usize::from(self.episode.count)) else {
            self.episode.overflow = true;
            return;
        };
        *slot = Contact { driven, sensed, delay_us: delta.max(0) as u32 };
        self.episode.count += 1;
    }
}

impl Default for ContactProbe {
    fn default() -> Self {
        Self::new()
    }
}
