//! The process heap, counted. Nothing above this crate owns an
//! allocator, so the count is here: one `#[global_allocator]` around
//! `System` and three atomics. It counts the whole process, Modules
//! and Client included, as `/proc/<pid>/status` does.
//!
//! Each thread counts for itself and adds that to the three now and then.
//! Were they written at each allocation, threads that allocate at once
//! would wait for each other: 4 us for one with 16 threads, not 60 ns.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::Cell;
use core::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::alloc::System;

use crate::Heap;

/// Bytes handed out and not given back. Less than none for a moment, where
/// one thread gives back what another has not added yet.
static LIVE: AtomicI64 = AtomicI64::new(0);
/// The largest `LIVE` ever reached.
static PEAK: AtomicI64 = AtomicI64::new(0);
/// Allocations made since the process began.
static ALLOCS: AtomicU64 = AtomicU64::new(0);

/// The most that a thread keeps to itself, in bytes and in allocations.
const BYTES: u64 = 64 << 10;
const TIMES: u64 = 1024;

/// What a thread has counted and not added yet.
struct Own {
    live: Cell<i64>,
    allocs: Cell<u64>,
}

// It never allocates through the allocator it is used in, as the
// documentation of `GlobalAlloc` says.
std::thread_local! {
    static OWN: Own = const {
        Own { live: Cell::new(0), allocs: Cell::new(0) }
    };
}

impl Own {
    fn count(&self, bytes: i64, allocs: u64) {
        self.live.set(self.live.get() + bytes);
        self.allocs.set(self.allocs.get() + allocs);
        if self.live.get().unsigned_abs() >= BYTES || self.allocs.get() >= TIMES
        {
            self.add();
        }
    }

    fn add(&self) {
        add(self.live.take(), self.allocs.take());
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        self.add();
    }
}

fn add(bytes: i64, allocs: u64) {
    let live = LIVE.fetch_add(bytes, Ordering::Relaxed) + bytes;
    PEAK.fetch_max(live, Ordering::Relaxed);
    ALLOCS.fetch_add(allocs, Ordering::Relaxed);
}

/// What the three counters hold now, all of this thread's own among it and
/// up to [`BYTES`] less or more of each other. `Relaxed` throughout: each
/// number is a reading of the heap, not a lock on it.
pub fn heap() -> Heap {
    let _ = OWN.try_with(Own::add);
    let bytes = |counter: &AtomicI64| {
        u64::try_from(counter.load(Ordering::Relaxed)).unwrap_or(0)
    };
    let live = bytes(&LIVE);
    Heap {
        live,
        // Another thread may have raised the one and not the other yet.
        peak: bytes(&PEAK).max(live),
        allocs: ALLOCS.load(Ordering::Relaxed),
    }
}

/// Count what was handed out, or given back with a size below 0.
fn counted(bytes: i64, allocs: u64) {
    // A thread that ends has dropped its own before its last blocks.
    if OWN.try_with(|own| own.count(bytes, allocs)).is_err() {
        add(bytes, allocs);
    }
}

/// A size as the counters hold one.
fn signed(size: usize) -> i64 {
    i64::try_from(size).unwrap_or(i64::MAX)
}

fn grew(size: usize) {
    counted(signed(size), 1);
}

fn shrank(size: usize) {
    counted(-signed(size), 0);
}

/// `System`, with what it hands out and takes back counted around it.
struct Counting;

#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let block = unsafe { System.alloc(layout) };
        if !block.is_null() {
            grew(layout.size());
        }
        block
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let block = unsafe { System.alloc_zeroed(layout) };
        if !block.is_null() {
            grew(layout.size());
        }
        block
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        unsafe { System.dealloc(block, layout) };
        shrank(layout.size());
    }

    unsafe fn realloc(
        &self,
        block: *mut u8,
        layout: Layout,
        size: usize,
    ) -> *mut u8 {
        let moved = unsafe { System.realloc(block, layout, size) };
        if !moved.is_null() {
            shrank(layout.size());
            grew(size);
        }
        moved
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;
