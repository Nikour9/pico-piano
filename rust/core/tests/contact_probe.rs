use pico_piano_core::board::{MATRIX_MASK, MATRIX_PINS};
use pico_piano_core::contact_probe::{ContactFrame, ContactProbe, Episode};

const OPEN: ContactFrame = [0; MATRIX_PINS.len()];

fn frame_of(closed: &[(u8, u8)]) -> ContactFrame {
    let mut frame = OPEN;
    for &(driven, sensed) in closed {
        frame[MATRIX_PINS.iter().position(|&p| p == driven).unwrap()] |= 1 << sensed;
    }
    frame
}

/// Feeds frames 600 us apart, like the real scan.
struct Rig {
    probe: ContactProbe,
    now: u32,
    episodes: Vec<Episode>,
}

impl Rig {
    fn new(now: u32) -> Self {
        Self { probe: ContactProbe::new(), now, episodes: Vec::new() }
    }
    fn feed(&mut self, frame: &ContactFrame, scans: u32) {
        for _ in 0..scans {
            self.episodes.extend(self.probe.update(frame, self.now));
            self.now = self.now.wrapping_add(600);
        }
    }
}

#[test]
fn one_press_is_one_episode() {
    let mut r = Rig::new(1000);
    r.feed(&frame_of(&[(21, 22)]), 100);
    assert!(r.probe.active() && r.episodes.is_empty());
    r.feed(&OPEN, 40);
    assert_eq!(r.episodes.len(), 1);
    let [contact] = r.episodes[0].contacts() else { panic!("one contact expected") };
    assert_eq!((contact.driven, contact.sensed), (21, 22));
    assert_eq!(r.episodes[0].duration_us, 99 * 600);
    r.feed(&OPEN, 100);
    assert_eq!(r.episodes.len(), 1);
}

#[test]
fn glitch_is_ignored() {
    let mut r = Rig::new(1000);
    for _ in 0..20 {
        r.feed(&frame_of(&[(21, 22)]), u32::from(ContactProbe::CONFIRM_SCANS) - 1);
        r.feed(&OPEN, 1);
    }
    r.feed(&OPEN, 100);
    assert!(r.episodes.is_empty());
}

#[test]
fn bounce_stays_one_episode() {
    let mut r = Rig::new(1000);
    let key = frame_of(&[(0, 7)]);
    for (frame, scans) in [(&key, 5), (&OPEN, 4), (&key, 50), (&OPEN, 3), (&key, 2), (&OPEN, 40)] {
        r.feed(frame, scans);
    }
    assert_eq!(r.episodes.len(), 1);
    assert_eq!(r.episodes[0].contacts().len(), 1);
}

#[test]
fn second_contact_is_timed() {
    let mut r = Rig::new(1000);
    r.feed(&frame_of(&[(0, 7)]), 10);
    r.feed(&frame_of(&[(0, 7), (0, 14)]), 50);
    r.feed(&OPEN, 40);
    assert_eq!(r.episodes.len(), 1);
    let contacts = r.episodes[0].contacts();
    assert_eq!(contacts.len(), 2);
    assert_eq!((contacts[1].sensed, contacts[1].delay_us), (14, 6000));
}

#[test]
fn separate_presses_are_separate() {
    let mut r = Rig::new(1000);
    for _ in 0..49 {
        r.feed(&frame_of(&[(0, 7)]), 20);
        r.feed(&OPEN, 40);
    }
    assert_eq!(r.episodes.len(), 49);
}

#[test]
fn baseline_short_is_masked() {
    let mut r = Rig::new(1000);
    let stuck = frame_of(&[(12, 14)]);
    r.probe.set_baseline(stuck);
    r.feed(&stuck, 100);
    assert!(!r.probe.active());
    r.feed(&frame_of(&[(12, 14), (21, 22)]), 20);
    r.feed(&stuck, 40);
    assert_eq!(r.episodes.len(), 1);
    assert_eq!(r.episodes[0].contacts().len(), 1);
}

#[test]
fn overflow_is_reported() {
    let mut r = Rig::new(1000);
    let mut frame = OPEN;
    frame[0] = MATRIX_MASK & !1;
    r.feed(&frame, 20);
    r.feed(&OPEN, 40);
    assert_eq!(r.episodes.len(), 1);
    assert_eq!(r.episodes[0].contacts().len(), Episode::MAX_CONTACTS);
    assert!(r.episodes[0].overflow);
}

#[test]
fn survives_timer_wrap() {
    let mut r = Rig::new(u32::MAX - 3000);
    r.feed(&frame_of(&[(21, 22)]), 50);
    r.feed(&OPEN, 40);
    assert_eq!(r.episodes.len(), 1);
    assert_eq!(r.episodes[0].duration_us, 49 * 600);
}
