//! Saved settings: against a simulated flash chip whose power can fail at any moment.

mod common;

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use common::Random;
use pico_piano_core::settings::{
    AREA_BYTES, Flash, RecordBytes, SECTOR_BYTES, SaveTimer, Settings, SettingsStore,
};
use pico_piano_core::synth::Sound;

struct PowerCut;

/// Behaves like the real chip: programming only clears bits, erasing sets a whole sector.
#[derive(Clone)]
struct FakeFlash {
    bytes: Vec<u8>,
    wear: [u32; 16],
    cut_after: Option<u32>,        // bytes until the power fails
    stuck: std::ops::Range<usize>, // worn-out bytes that no longer change
    programs: u32,
    overwrote: bool,
}

impl FakeFlash {
    fn new() -> Self {
        Self {
            bytes: vec![0xFF; AREA_BYTES as usize],
            wear: [0; 16],
            cut_after: None,
            stuck: 0..0,
            programs: 0,
            overwrote: false,
        }
    }
    fn spend(&mut self) {
        match &mut self.cut_after {
            Some(0) => resume_unwind(Box::new(PowerCut)), // a panic without the message
            Some(left) => *left -= 1,
            None => {}
        }
    }
    fn erases(&self) -> u32 {
        self.wear.iter().sum()
    }
}

#[derive(Clone, Copy)]
struct Chip<'a>(&'a RefCell<FakeFlash>);

impl Flash for Chip<'_> {
    fn read(&self, offset: u32) -> RecordBytes {
        self.0.borrow().bytes[offset as usize..][..16].try_into().unwrap()
    }
    fn program(&mut self, offset: u32, bytes: &RecordBytes) {
        let mut f = self.0.borrow_mut();
        f.programs += 1;
        for (at, &byte) in (offset as usize..).zip(bytes) {
            f.spend();
            f.overwrote |= f.bytes[at] != 0xFF;
            if !f.stuck.contains(&at) {
                f.bytes[at] &= byte;
            }
        }
    }
    fn erase(&mut self, offset: u32) {
        assert_eq!(offset % SECTOR_BYTES, 0);
        let mut f = self.0.borrow_mut();
        f.wear[(offset / SECTOR_BYTES) as usize] += 1;
        for at in offset..offset + SECTOR_BYTES {
            f.spend();
            f.bytes[at as usize] = 0xFF;
        }
    }
}

fn store(flash: &RefCell<FakeFlash>) -> SettingsStore<Chip<'_>> {
    SettingsStore::new(Chip(flash))
}
fn opened(flash: &RefCell<FakeFlash>) -> SettingsStore<Chip<'_>> {
    let mut s = store(flash);
    s.open();
    s
}
/// False if the power failed on the way.
fn finishes(action: impl FnOnce()) -> bool {
    match catch_unwind(AssertUnwindSafe(action)) {
        Ok(()) => true,
        Err(e) if e.is::<PowerCut>() => false,
        Err(e) => resume_unwind(e),
    }
}
fn make(volume: u8, sound: Sound) -> Settings {
    Settings { volume, sound }
}
fn nth(n: u32) -> Settings {
    make((n % 101) as u8, Sound::ALL[(n / 7 % 4) as usize])
}

#[test]
fn remembers_the_newest() {
    let f = RefCell::new(FakeFlash::new());
    assert_eq!(store(&f).open(), None);
    assert_eq!(Settings::DEFAULT, make(50, Sound::Piano)); // what a new instrument starts with
    let mut s = opened(&f);
    assert!(s.save(make(35, Sound::Prisoner)) && s.save(make(40, Sound::Theremin)));
    assert_eq!(store(&f).open(), Some(make(40, Sound::Theremin)));
    assert_eq!(f.borrow().erases(), 0);
}

/// Bytes as the C++ firmware writes them, so that either can read what the other saved.
#[test]
fn record_layout_is_the_first_firmwares() {
    let f = RefCell::new(FakeFlash::new());
    opened(&f).save(make(50, Sound::Prisoner));
    let record = [0x50, 0x50, 0x53, 0x31, 1, 0, 0, 0, 50, 3, 0, 0, 0x70, 0x26, 0xB7, 0xC0];
    assert_eq!(f.borrow().bytes[..16], record);
}

#[test]
fn thousands_of_saves_wear_evenly() {
    let f = RefCell::new(FakeFlash::new());
    let mut random = Random(1);
    let mut n = 0;
    for _power_on in 0..2000 {
        let mut s = store(&f);
        assert_eq!(s.open(), (n != 0).then(|| nth(n)));
        let erased = f.borrow().erases();
        for _ in 0..random.below(41) {
            n += 1;
            assert!(s.save(nth(n)));
        }
        assert_eq!(f.borrow().erases(), erased); // never while the instrument is in use
        assert_eq!(s.saves(), n);
    }
    let f = f.borrow();
    let (least, most) = (f.wear.iter().min().unwrap(), f.wear.iter().max().unwrap());
    println!("{n} saves: each sector erased {least} to {most} times");
    assert!(most - least <= 1 && !f.overwrote);
}

/// Cuts the power at every byte of a save, and of the clean-up at the next start.
#[test]
fn a_power_cut_never_loses_the_settings() {
    let mut cuts = 0;
    for before in [1, 5, 255, 256, 257, 511, 512, 4000, 4095, 4096] {
        let base = RefCell::new(FakeFlash::new());
        let mut n = 0;
        while n < before {
            let mut s = opened(&base); // several sessions, as one cannot fill the area
            for _ in 0..1000.min(before - n) {
                n += 1;
                s.save(nth(n));
            }
        }
        for cut in 0..=16 {
            let f = base.clone();
            let old = nth(before);
            let fresh = make(99, old.sound);
            let mut s = opened(&f);
            f.borrow_mut().cut_after = Some(cut);
            let finished = finishes(|| assert!(s.save(fresh)));
            f.borrow_mut().cut_after = None;
            cuts += 1;
            let mut again = store(&f);
            let found = again.open();
            assert!(found == Some(fresh) || (!finished && found == Some(old)));
            assert!(again.save(make(1, Sound::Organ)));
            assert_eq!(store(&f).open(), Some(make(1, Sound::Organ)));
            assert!(!f.borrow().overwrote);
        }
        for cut in (0..AREA_BYTES).step_by(997) {
            let f = base.clone();
            f.borrow_mut().cut_after = Some(cut);
            let finished = finishes(|| {
                store(&f).open();
            });
            cuts += u32::from(!finished);
            f.borrow_mut().cut_after = None;
            assert_eq!(store(&f).open(), Some(nth(before)));
        }
    }
    println!("{cuts} power cuts survived");
}

#[test]
fn rubbish_and_damage_are_ignored() {
    let mut random = Random(2);
    let f = RefCell::new(FakeFlash::new());
    f.borrow_mut().bytes.fill_with(|| random.next() as u8);
    let mut s = store(&f);
    assert!(s.open().is_none() && f.borrow().erases() == 16);
    assert!(s.save(make(20, Sound::Organ)) && s.save(make(30, Sound::Piano)));
    for bit in 0..128 {
        // Any single wrong bit in the newest: use the one before.
        let g = f.clone();
        g.borrow_mut().bytes[16 + bit / 8] ^= 1 << (bit % 8);
        assert_eq!(store(&g).open(), Some(make(20, Sound::Organ)));
    }
}

#[test]
fn worn_out_spots_are_skipped() {
    let f = RefCell::new(FakeFlash { stuck: 16..40, ..FakeFlash::new() }); // the second and third records
    let mut s = opened(&f);
    assert!(s.save(make(10, Sound::Organ)) && s.save(make(20, Sound::Organ)));
    assert_eq!(store(&f).open(), Some(make(20, Sound::Organ)));

    let dead = RefCell::new(FakeFlash { stuck: 0..AREA_BYTES as usize, ..FakeFlash::new() });
    assert!(!opened(&dead).save(make(10, Sound::Organ)));
    assert_eq!(dead.borrow().programs, 3); // gives up, no endless loop
}

#[test]
fn a_full_area_refuses_until_restart() {
    let f = RefCell::new(FakeFlash::new());
    let mut s = opened(&f);
    let mut n = 0;
    while s.save(nth(n + 1)) {
        n += 1;
    }
    assert!(n == 4096 && s.room() == 0 && f.borrow().erases() == 0);
    let mut again = store(&f);
    assert_eq!(again.open(), Some(nth(n)));
    assert!(again.room() >= 3840);
    while again.save(nth(n + 1)) {
        n += 1;
    }
    assert!(again.room() == 0 && !f.borrow().overwrote); // stops short of what is in use
    assert_eq!(store(&f).open(), Some(nth(n)));
}

#[test]
fn saves_once_the_player_has_settled() {
    let piano = |volume| make(volume, Sound::Piano);
    let mut t = SaveTimer::new(piano(50));
    let mut now = 0xFFFF_FF00u32; // the clock wraps during this test
    assert!(!t.due(now));
    for v in [55, 60, 65, 70] {
        t.want(piano(v), now);
        now = now.wrapping_add(300_000);
        assert!(!t.due(now));
    }
    now += 700_000;
    assert!(t.due(now) && t.wanted() == piano(70));
    now = now.wrapping_add(0xFFFF_0000); // over an hour of waiting for silence
    assert!(t.due(now));
    t.done(true);
    assert!(!t.due(now) && t.stored() == piano(70));
    t.want(piano(75), now);
    t.want(piano(70), now); // there and back
    assert!(!t.due(now + 2_000_000));
    t.want(piano(80), now);
    now += 2_000_000;
    assert!(t.due(now));
    t.done(false);
    assert!(!t.due(now + 2_000_000) && t.stored() == piano(70));
    t.want(piano(83), now - 2_000_000);
    assert!(t.due(now)); // but a note still rings
    t.want(piano(85), now);
    assert!(!t.due(now + 999_999));
    assert!(t.due(now + 1_000_000));
    t.done(true);
    t.want(piano(90), now); // the next change waits its second again
    assert!(!t.due(now + 500_000) && t.due(now + 1_000_000));
}
