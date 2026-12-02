//! Heap-allocation accounting.
//!
//! With the `allocation-stats` feature, a counting global allocator records
//! every allocation and reallocation and attributes it to the operation that
//! was running on the current thread (see [`AllocationScope`]). Without the
//! feature, scopes compile to nothing and the system allocator is used.
//!
//! # What is counted
//!
//! * `alloc_events` / `alloc_bytes`: fresh allocations and their sizes.
//! * `realloc_events`: calls that resized an existing block.
//! * `realloc_growth_bytes`: how much those calls grew blocks. A shrink adds
//!   nothing.
//! * `requested_bytes = alloc_bytes + realloc_growth_bytes`: the new heap
//!   memory the program asked for.
//! * `legacy_requested_bytes`: the earlier definition, which added the *full*
//!   new size of every reallocation. A buffer grown 1 → 2 → 4 → 8 KiB counted
//!   2 + 4 + 8 = 14 KiB for the reallocations instead of the 7 KiB of growth, so
//!   it overstated traffic for code that grows buffers in steps.
//!
//! Allocations made by C libraries (GMP) bypass the Rust allocator and are not
//! counted.

#[cfg(feature = "allocation-stats")]
use std::alloc::{GlobalAlloc, Layout, System};
#[cfg(feature = "allocation-stats")]
use std::cell::Cell;
#[cfg(feature = "allocation-stats")]
use std::sync::atomic::{AtomicUsize, Ordering};

/// The operation responsible for an allocation.
#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum AllocationCategory {
    #[cfg(feature = "allocation-stats")]
    Unscoped,
    BinarySplitLeaf,
    BinarySplitMerge,
    FinalArithmetic,
    Formatting,
}

#[cfg(feature = "allocation-stats")]
pub(crate) const ALLOCATION_CATEGORIES: [AllocationCategory; 5] = [
    AllocationCategory::Unscoped,
    AllocationCategory::BinarySplitLeaf,
    AllocationCategory::BinarySplitMerge,
    AllocationCategory::FinalArithmetic,
    AllocationCategory::Formatting,
];

#[cfg(feature = "allocation-stats")]
const CATEGORY_COUNT: usize = ALLOCATION_CATEGORIES.len();

#[cfg(feature = "allocation-stats")]
impl AllocationCategory {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Unscoped => "unscoped_runtime",
            Self::BinarySplitLeaf => "binary_split_leaf_arithmetic",
            Self::BinarySplitMerge => "recursive_merge_arithmetic",
            Self::FinalArithmetic => "final_arithmetic",
            Self::Formatting => "decimal_formatting",
        }
    }
}

/// Attributes allocations on the current thread to a category until dropped,
/// then restores the previous category.
#[cfg(feature = "allocation-stats")]
pub(crate) struct AllocationScope(AllocationCategory);

#[cfg(not(feature = "allocation-stats"))]
pub(crate) struct AllocationScope;

#[cfg(feature = "allocation-stats")]
impl AllocationScope {
    pub(crate) fn new(category: AllocationCategory) -> Self {
        let previous = CURRENT_CATEGORY.with(|current| current.replace(category));
        Self(previous)
    }
}

#[cfg(not(feature = "allocation-stats"))]
impl AllocationScope {
    pub(crate) fn new(_category: AllocationCategory) -> Self {
        Self
    }
}

#[cfg(feature = "allocation-stats")]
impl Drop for AllocationScope {
    fn drop(&mut self) {
        let _ = CURRENT_CATEGORY.try_with(|current| current.set(self.0));
    }
}

#[cfg(feature = "allocation-stats")]
thread_local! {
    static CURRENT_CATEGORY: Cell<AllocationCategory> =
        const { Cell::new(AllocationCategory::Unscoped) };
}

#[cfg(feature = "allocation-stats")]
struct CountingAllocator;

#[cfg(feature = "allocation-stats")]
#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[cfg(feature = "allocation-stats")]
static ALLOC_EVENTS: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "allocation-stats")]
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "allocation-stats")]
static REALLOC_EVENTS: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "allocation-stats")]
static REALLOC_GROWTH_BYTES: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "allocation-stats")]
static REALLOC_NEW_SIZE_BYTES: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "allocation-stats")]
static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "allocation-stats")]
static PEAK_LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "allocation-stats")]
static CATEGORY_EVENTS: [AtomicUsize; CATEGORY_COUNT] =
    [const { AtomicUsize::new(0) }; CATEGORY_COUNT];
#[cfg(feature = "allocation-stats")]
static CATEGORY_REQUESTED_BYTES: [AtomicUsize; CATEGORY_COUNT] =
    [const { AtomicUsize::new(0) }; CATEGORY_COUNT];

#[cfg(feature = "allocation-stats")]
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            let size = layout.size();
            ALLOC_EVENTS.fetch_add(1, Ordering::Relaxed);
            ALLOC_BYTES.fetch_add(size, Ordering::Relaxed);
            record_category(size);
            add_live(size);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        if !pointer.is_null() {
            LIVE_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        unsafe { System.dealloc(pointer, layout) };
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new_pointer = unsafe { System.realloc(pointer, layout, new_size) };
        if !new_pointer.is_null() {
            let old_size = layout.size();
            let growth = new_size.saturating_sub(old_size);
            REALLOC_EVENTS.fetch_add(1, Ordering::Relaxed);
            REALLOC_GROWTH_BYTES.fetch_add(growth, Ordering::Relaxed);
            REALLOC_NEW_SIZE_BYTES.fetch_add(new_size, Ordering::Relaxed);
            record_category(growth);
            if new_size >= old_size {
                add_live(growth);
            } else {
                LIVE_BYTES.fetch_sub(old_size - new_size, Ordering::Relaxed);
            }
        }
        new_pointer
    }
}

#[cfg(feature = "allocation-stats")]
fn record_category(requested: usize) {
    let category = CURRENT_CATEGORY
        .try_with(|current| current.get() as usize)
        .unwrap_or(AllocationCategory::Unscoped as usize);
    CATEGORY_EVENTS[category].fetch_add(1, Ordering::Relaxed);
    CATEGORY_REQUESTED_BYTES[category].fetch_add(requested, Ordering::Relaxed);
}

#[cfg(feature = "allocation-stats")]
fn add_live(size: usize) {
    let live = LIVE_BYTES.fetch_add(size, Ordering::Relaxed) + size;
    PEAK_LIVE_BYTES.fetch_max(live, Ordering::Relaxed);
}

/// Counters for one measured interval. Category events include both fresh
/// allocations and reallocations; category bytes use `requested_bytes`
/// semantics.
#[cfg(feature = "allocation-stats")]
#[derive(Clone, Copy)]
pub(crate) struct AllocationMetrics {
    pub alloc_events: usize,
    pub alloc_bytes: usize,
    pub realloc_events: usize,
    pub realloc_growth_bytes: usize,
    pub realloc_new_size_bytes: usize,
    pub starting_live_bytes: usize,
    pub peak_live_bytes: usize,
    pub category_events: [usize; CATEGORY_COUNT],
    pub category_requested_bytes: [usize; CATEGORY_COUNT],
}

#[cfg(feature = "allocation-stats")]
impl AllocationMetrics {
    /// New heap memory requested: fresh allocations plus reallocation growth.
    pub fn requested_bytes(&self) -> usize {
        self.alloc_bytes + self.realloc_growth_bytes
    }

    /// The pre-fix metric, which counted each reallocation's full new size.
    pub fn legacy_requested_bytes(&self) -> usize {
        self.alloc_bytes + self.realloc_new_size_bytes
    }

    pub fn peak_growth_bytes(&self) -> usize {
        self.peak_live_bytes
            .saturating_sub(self.starting_live_bytes)
    }
}

/// Zeroes the counters and returns a token for [`AllocationTracker::finish`].
#[cfg(feature = "allocation-stats")]
pub(crate) struct AllocationTracker {
    starting_live_bytes: usize,
}

#[cfg(feature = "allocation-stats")]
impl AllocationTracker {
    pub fn start() -> Self {
        for counter in [
            &ALLOC_EVENTS,
            &ALLOC_BYTES,
            &REALLOC_EVENTS,
            &REALLOC_GROWTH_BYTES,
            &REALLOC_NEW_SIZE_BYTES,
        ] {
            counter.store(0, Ordering::Relaxed);
        }
        for counter in CATEGORY_EVENTS.iter().chain(&CATEGORY_REQUESTED_BYTES) {
            counter.store(0, Ordering::Relaxed);
        }
        let current = LIVE_BYTES.load(Ordering::Relaxed);
        PEAK_LIVE_BYTES.store(current, Ordering::Relaxed);
        Self {
            starting_live_bytes: current,
        }
    }

    pub fn finish(self) -> AllocationMetrics {
        AllocationMetrics {
            alloc_events: ALLOC_EVENTS.load(Ordering::Relaxed),
            alloc_bytes: ALLOC_BYTES.load(Ordering::Relaxed),
            realloc_events: REALLOC_EVENTS.load(Ordering::Relaxed),
            realloc_growth_bytes: REALLOC_GROWTH_BYTES.load(Ordering::Relaxed),
            realloc_new_size_bytes: REALLOC_NEW_SIZE_BYTES.load(Ordering::Relaxed),
            starting_live_bytes: self.starting_live_bytes,
            peak_live_bytes: PEAK_LIVE_BYTES.load(Ordering::Relaxed),
            category_events: std::array::from_fn(|i| CATEGORY_EVENTS[i].load(Ordering::Relaxed)),
            category_requested_bytes: std::array::from_fn(|i| {
                CATEGORY_REQUESTED_BYTES[i].load(Ordering::Relaxed)
            }),
        }
    }
}
