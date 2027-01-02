//! The count of the heap. Alone in its process, for it is the process's.
#![cfg(feature = "std")]

use reovim_host::mem::heap;

/// A reading has all that its own thread did, to the byte, and what other
/// threads did once they have ended.
#[test]
fn every_thread_is_counted() {
    // The thread that runs the tests has not added all of its own, and a sum
    // below 0 reads as 0.
    let base = std::hint::black_box(Vec::<u8>::with_capacity(1 << 20));
    let before = heap();
    let mut block = std::hint::black_box(Vec::<u8>::with_capacity(100));
    let held = heap();
    assert_eq!(held.live, before.live + 100);
    assert_eq!(held.allocs, before.allocs + 1);
    block.reserve_exact(1000);
    assert_eq!(heap().live, before.live + 1000);
    drop(block);
    assert_eq!(heap().live, before.live);

    // Far less for each than a thread keeps to itself while it runs.
    let blocks: Vec<_> = (0..200)
        .map(|_| std::thread::spawn(|| Vec::<u8>::with_capacity(1000)))
        .map(|thread| thread.join().unwrap())
        .collect();
    let all = heap();
    assert!(all.live >= before.live + 200_000, "{all:?} {before:?}");
    assert!(all.allocs >= before.allocs + 200);
    assert!(all.peak >= all.live);
    drop(blocks);
    let left = heap().live.abs_diff(before.live);
    assert!(left < 20_000, "{left} bytes stay counted");
    drop(base);
}
