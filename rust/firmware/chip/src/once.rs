use core::{
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

/// Memory with a fixed place whose only user takes it at start-up.
pub struct TakeOnce<T> {
    taken: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: `take` hands the value to one owner, possibly on the other core.
unsafe impl<T: Send> Sync for TakeOnce<T> {}

impl<T> TakeOnce<T> {
    pub const fn new(value: T) -> Self {
        Self { taken: AtomicBool::new(false), value: UnsafeCell::new(value) }
    }
    /// Panics the second time.
    #[allow(clippy::mut_from_ref)] // only ever one: see below
    pub fn take(&'static self) -> &'static mut T {
        let taken = critical_section::with(|_| {
            let before = self.taken.load(Relaxed);
            self.taken.store(true, Relaxed);
            before
        });
        assert!(!taken, "taken twice");
        // SAFETY: the flag let nobody through before, and lets nobody through again.
        unsafe { &mut *self.value.get() }
    }
}
