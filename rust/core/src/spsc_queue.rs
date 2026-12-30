//! Lock-free queue for one producer and one consumer (two cores, or an interrupt and the main loop).

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// `N` must be a power of two. Put one in a `static` and call `split()` once.
pub struct SpscQueue<T, const N: usize> {
    items: UnsafeCell<[MaybeUninit<T>; N]>,
    head: AtomicU32,
    tail: AtomicU32,
    taken: AtomicBool,
}

// SAFETY: `split()` hands out one producer and one consumer, once. The producer only writes slots the
// consumer has finished with, and the consumer only reads slots the producer has published.
unsafe impl<T: Send, const N: usize> Sync for SpscQueue<T, N> {}

impl<T: Copy, const N: usize> SpscQueue<T, N> {
    pub const fn new() -> Self {
        assert!(N.is_power_of_two(), "capacity must be a power of two");
        Self {
            items: UnsafeCell::new([const { MaybeUninit::uninit() }; N]),
            head: AtomicU32::new(0),
            tail: AtomicU32::new(0),
            taken: AtomicBool::new(false),
        }
    }

    /// The two ends. Panics if called twice. Call before a second core or an interrupt can.
    pub fn split(&self) -> (Producer<'_, T, N>, Consumer<'_, T, N>) {
        // Load and store: the Cortex-M0+ has no atomic swap.
        assert!(!self.taken.load(Ordering::Acquire), "queue already in use");
        self.taken.store(true, Ordering::Release);
        (Producer { queue: self }, Consumer { queue: self })
    }

    fn slot(&self, index: u32) -> *mut MaybeUninit<T> {
        // SAFETY: the masked index is within the array.
        unsafe { self.items.get().cast::<MaybeUninit<T>>().add(index as usize & (N - 1)) }
    }
}

impl<T: Copy, const N: usize> Default for SpscQueue<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Producer<'a, T, const N: usize> {
    queue: &'a SpscQueue<T, N>,
}

impl<T: Copy, const N: usize> Producer<'_, T, N> {
    /// Returns false, storing nothing, when full.
    #[inline]
    pub fn push(&mut self, item: T) -> bool {
        let head = self.queue.head.load(Ordering::Relaxed);
        if head.wrapping_sub(self.queue.tail.load(Ordering::Acquire)) as usize == N {
            return false;
        }
        // SAFETY: not full, so the consumer is done with this slot, and we are the only producer.
        unsafe { (*self.queue.slot(head)).write(item) };
        self.queue.head.store(head.wrapping_add(1), Ordering::Release);
        true
    }

    /// At least this many more items fit.
    pub fn room(&self) -> usize {
        let head = self.queue.head.load(Ordering::Relaxed);
        N - head.wrapping_sub(self.queue.tail.load(Ordering::Acquire)) as usize
    }
}

pub struct Consumer<'a, T, const N: usize> {
    queue: &'a SpscQueue<T, N>,
}

impl<T: Copy, const N: usize> Consumer<'_, T, N> {
    /// At least this many items can be taken.
    pub fn waiting(&self) -> usize {
        let tail = self.queue.tail.load(Ordering::Relaxed);
        self.queue.head.load(Ordering::Acquire).wrapping_sub(tail) as usize
    }

    #[inline]
    pub fn pop(&mut self) -> Option<T> {
        let tail = self.queue.tail.load(Ordering::Relaxed);
        if tail == self.queue.head.load(Ordering::Acquire) {
            return None;
        }
        // SAFETY: not empty, so the producer has filled this slot and will not touch it until `tail` moves.
        let item = unsafe { (*self.queue.slot(tail)).assume_init_read() };
        self.queue.tail.store(tail.wrapping_add(1), Ordering::Release);
        Some(item)
    }
}
