use crate::pac;

fn timer() -> &'static pac::timer::RegisterBlock {
    // SAFETY: only ever read, and reading these registers has no side effects.
    unsafe { &*pac::TIMER::ptr() }
}

/// Microseconds since the start. Wraps after 71 minutes: compare with `wrapping_sub`.
pub fn now_us() -> u32 {
    timer().timerawl().read().bits()
}

/// Microseconds since the start, for good.
pub fn uptime_us() -> u64 {
    let mut high = timer().timerawh().read().bits();
    loop {
        let low = now_us();
        let again = timer().timerawh().read().bits();
        if again == high {
            return u64::from(high) << 32 | u64::from(low);
        }
        high = again;
    }
}

/// Waits at least this long.
pub fn wait_us(us: u32) {
    let start = now_us();
    while now_us().wrapping_sub(start) <= us {}
}
