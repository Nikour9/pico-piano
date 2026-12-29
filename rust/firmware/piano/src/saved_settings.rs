//! Keeps the player's settings in flash, writing only while nothing reads it.
use chip::{
    flash::{Flash, PAGE_BYTES, SECTOR_BYTES, SETTINGS_AT},
    time,
};
use pico_piano_core::settings::{
    self, AREA_BYTES, RECORD_BYTES, RecordBytes, SaveTimer, Settings, SettingsStore,
};

const _: () = {
    assert!(settings::SECTOR_BYTES == SECTOR_BYTES);
    assert!((PAGE_BYTES as u32).is_multiple_of(RECORD_BYTES)); // a record never crosses a page
};

struct Area(Flash);

impl settings::Flash for Area {
    fn read(&self, offset: u32) -> RecordBytes {
        self.0.read_settings(offset)
    }
    fn program(&mut self, offset: u32, bytes: &RecordBytes) {
        // The chip takes whole pages. Ones leave what is already there as it is.
        let mut page = [0xFF; PAGE_BYTES];
        let within = offset as usize % PAGE_BYTES;
        page[within..within + bytes.len()].copy_from_slice(bytes);
        // SAFETY: `SavedSettings::poll` promises it.
        unsafe { self.0.program_settings(offset - within as u32, &page) }
    }
    fn erase(&mut self, offset: u32) {
        // SAFETY: `SavedSettings::poll` promises it.
        unsafe { self.0.erase_settings(offset) }
    }
}

pub struct SavedSettings {
    store: SettingsStore<Area>,
    timer: SaveTimer,
    on: bool,
    failed: bool,
    write_max_us: u32,
}

impl SavedSettings {
    pub fn open(flash: Flash, flash_bytes: u32) -> Self {
        let mut store = SettingsStore::new(Area(flash));
        let on = flash_bytes >= SETTINGS_AT + AREA_BYTES; // a smaller chip would wrap around
        let stored = if on { store.open().unwrap_or_default() } else { Settings::DEFAULT };
        Self { store, timer: SaveTimer::new(stored), on, failed: false, write_max_us: 0 }
    }

    /// Will be written once it has stayed the same for a second.
    pub fn remember(&mut self, settings: Settings, now_us: u32) {
        self.timer.want(settings, now_us);
    }

    /// Writes if it is time to.
    ///
    /// # Safety
    /// If `flash_is_free` says so, nothing may read the flash until this returns.
    pub unsafe fn poll(&mut self, now_us: u32, flash_is_free: impl FnOnce() -> bool) {
        if !self.on || !self.timer.due(now_us) || !flash_is_free() {
            return;
        }
        let begin = time::now_us();
        let ok = self.store.save(self.timer.wanted());
        self.write_max_us = self.write_max_us.max(time::now_us().wrapping_sub(begin));
        self.failed = !ok;
        self.timer.done(ok);
    }

    pub fn stored(&self) -> Settings {
        self.timer.stored()
    }
    pub fn state(&self) -> &'static str {
        match self {
            Self { on: false, .. } => "off",
            _ if self.timer.waiting() => "waiting",
            Self { failed: true, .. } => "failed",
            _ => "ok",
        }
    }
    pub fn saves(&self) -> u32 {
        self.store.saves()
    }
    pub fn room(&self) -> u32 {
        self.store.room()
    }
    pub fn write_max_us(&self) -> u32 {
        self.write_max_us
    }
}
