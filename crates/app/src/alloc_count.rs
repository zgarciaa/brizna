//! Counts heap allocations made on the UI thread (feature `alloc-count`), to
//! check that steady-state frames allocate nothing. Every frame that
//! allocates is logged to stderr with its count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    // Const-initialized `Cell`s without `Drop` use native TLS, so reading
    // them from the allocator never allocates.
    static TRACKED: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<u64> = const { Cell::new(0) };
    static FRAMES: Cell<u64> = const { Cell::new(0) };
}

fn bump() {
    // `try_with`: TLS may already be gone while a thread exits.
    let _ = TRACKED.try_with(|t| {
        if t.get() {
            let _ = COUNT.try_with(|c| c.set(c.get() + 1));
        }
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        bump();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        bump();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        bump();
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Starts counting allocations made on the calling thread.
pub fn track_this_thread() {
    TRACKED.with(|t| t.set(true));
}

/// Allocations counted on this thread so far; pass it to `frame_end`.
pub fn frame_start() -> u64 {
    COUNT.with(Cell::get)
}

/// Logs the frame if it allocated since `start`.
pub fn frame_end(start: u64) {
    let n = COUNT.with(Cell::get) - start;
    let frame = FRAMES.with(|f| {
        f.set(f.get() + 1);
        f.get()
    });
    if n > 0 {
        eprintln!("alloc-count: frame {frame}: {n} allocations");
    }
}
