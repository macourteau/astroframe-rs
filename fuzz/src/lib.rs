//! The fuzz oracle, and the counting allocator it needs.
//!
//! **The oracle is not merely "it didn't crash".** Each target asserts that the call returns
//! rather than panicking or aborting, that it terminates, and that total allocation stays
//! under a bound. The caps are deliberately *not* that bound: summing them would admit a
//! gigabyte of allocation from a twenty-byte input and assert almost nothing.
//!
//! Measuring total allocation needs a counting global allocator, which needs `unsafe impl`.
//! It lives **here, in the fuzz crate, not in the library**, so the library's
//! `#![forbid(unsafe_code)]` is unaffected.

pub mod carried;
pub mod copy_lenient;
pub mod input;
pub mod write;

pub use input::{
    ALLOC_MULTIPLE, WRITE_MULTIPLE, accumulate_implied, bound, limits, options,
    property_blocks_bound,
};

pub mod common;

/// The counter as the shared oracle files reach it, under the names `tests/common/alloc.rs`
/// gives them in the replay lane.
pub mod alloc {
    use std::sync::atomic::Ordering;

    /// Zero the running total.
    pub fn reset() {
        super::ALLOCATED.store(0, Ordering::Relaxed);
    }

    /// Bytes allocated since [`reset`].
    pub fn total() -> usize {
        super::ALLOCATED.load(Ordering::Relaxed)
    }
}

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use astroframe::{Reader, Source};

static ALLOCATED: AtomicUsize = AtomicUsize::new(0);

/// A `System` allocator that keeps a running total of bytes handed out.
pub struct Counting;

// SAFETY: every method forwards to `System`, which upholds the `GlobalAlloc` contract; the
// only addition is an atomic counter, which cannot affect the returned pointers.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    /// Counts the **growth**, not the whole new block.
    ///
    /// A `Vec` doubling from 4 MB to 8 MB is charged 4 MB here, and the 4 MB it already held
    /// was charged when it was allocated — so the running total is what the program has ever
    /// asked for, counted once per byte. Charging `new_size` would double-count every byte
    /// carried across a growth and make the oracle's figure depend on how many times a buffer
    /// happened to be resized rather than on how much it holds.
    ///
    /// § Fuzzing describes the same measurement as one where "every reallocation copy counted".
    /// That sentence is loose about this accounting; the conclusion it draws is unaffected,
    /// because the arena's doubling was charged the same way under both readings — a linear
    /// pass over the header's `<` count still replaces log-many growth charges with one.
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATED.fetch_add(new_size.saturating_sub(layout.size()), Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Reset the counter and return a token that reads the total afterwards.
pub fn start_counting() -> AllocationRun {
    ALLOCATED.store(0, Ordering::Relaxed);
    AllocationRun
}

/// Reads the running allocation total.
pub struct AllocationRun;

impl AllocationRun {
    /// Total bytes allocated since [`start_counting`].
    pub fn total(&self) -> usize {
        ALLOCATED.load(Ordering::Relaxed)
    }
}

/// Fetch every block-valued property each image's header reports, in document order.
///
/// Every `Block` value is fetched, a description reached through several `<Reference>`
/// elements once per occurrence, since that repetition is what the total cap exists to bound.
/// The result is dropped at once: the oracle counts what was allocated, not what is held.
/// Errors are outcomes, as in [`walk_headers`], and a failed fetch does not end the walk.
pub fn fetch_every_block<S: Source>(reader: &mut Reader<S>) {
    while matches!(reader.next_image(), Ok(true)) {
        let Ok(header) = reader.current_header() else {
            break;
        };
        for property in header.properties().iter() {
            if let Some(block) = property.value().as_block() {
                let _ = reader.read_property_block(block);
            }
        }
    }
}

/// Assert the oracle for a run that has finished.
pub fn assert_within(run: &AllocationRun, bound: usize, target: &str, input_len: usize) {
    let total = run.total();
    assert!(
        total <= bound,
        "{target}: allocated {total} bytes from a {input_len}-byte input, above the {bound} \
         byte bound. Presume this is a bug in the allocation, not a bad bound: name the \
         buffer that allocated and show why it is legitimate before touching ALLOC_MULTIPLE."
    );
}

/// Walk every image of a seekable source, header-only.
///
/// Errors are outcomes, not failures — the contract being that malformed input produces an
/// `Err` rather than a panic, a hang, or unbounded allocation.
pub fn walk_headers(data: &[u8]) {
    let Ok(mut reader) = options(data).seekable(std::io::Cursor::new(data)) else {
        return;
    };
    let mut advances = 0;
    while advances < 1024 {
        match reader.next_image() {
            Ok(true) => {}
            Ok(false) | Err(_) => return,
        }
        let _ = reader.current_header();
        advances += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use astroframe::Limits;

    /// A seed's leading zeros are exactly what the option draw takes, so the document after
    /// them is read from its first byte, for either target.
    #[test]
    fn default_options_take_their_stated_bytes() {
        let mut seed = vec![0u8; input::DEFAULT_OPTIONS];
        seed.push(0xAB);
        for format in [astroframe::Format::Fits, astroframe::Format::Xisf] {
            let mut cursor = input::Input::new(&seed);
            let options = input::write_options(&mut cursor, format, input::Draw::Anything);
            assert_eq!(cursor.byte(), 0xAB, "{format:?}");
            assert_eq!(options.conformance, astroframe::Conformance::Strict);
            assert_eq!(options.compression, None);
        }
    }

    /// The general bound carries no property-block term: `xisf_header` and the `decode_*`
    /// targets keep the bound they had before `xisf_property_blocks` existed.
    #[test]
    fn the_general_bound_carries_no_property_block_term() {
        let header = limits().xml_header_bytes as usize;
        assert_eq!(bound(0), header);
        assert_eq!(bound(1000), ALLOC_MULTIPLE * 1000 + header);
    }

    /// `xisf_property_blocks`'s bound is the general one plus three times the total cap.
    #[test]
    fn the_property_blocks_bound_adds_three_times_the_total_cap() {
        let total = limits().property_blocks_total_bytes as usize;
        assert_eq!(property_blocks_bound(1000), bound(1000) + 3 * total);
    }

    /// Both property-block caps are tightened, and the term they set stays small beside the
    /// header-cap term, so the target's oracle is still dominated by what it shares with the
    /// others.
    #[test]
    fn both_property_block_caps_are_tightened_below_the_header_term() {
        let shipped = Limits::default();
        let fuzz = limits();
        assert!(fuzz.property_block_bytes < shipped.property_block_bytes);
        assert!(fuzz.property_blocks_total_bytes < shipped.property_blocks_total_bytes);
        assert!(fuzz.property_block_bytes <= fuzz.property_blocks_total_bytes);
        assert!(3 * fuzz.property_blocks_total_bytes <= fuzz.xml_header_bytes / 4);
    }

    /// One occurrence is charged at most the decoded-output cap, since `read_image()` refuses a
    /// larger destination before allocating it.
    #[test]
    fn one_occurrence_is_capped_by_the_decoded_output_cap() {
        let cap = limits().decoded_output_bytes as usize;
        assert_eq!(accumulate_implied(0, 4096, 4096, 4, 4), cap);
    }

    /// Every occurrence is charged, not one ceiling over the run: `<Reference>` makes an
    /// occurrence twenty bytes of input and each `read_image()` call allocates its own
    /// destination.
    #[test]
    fn every_occurrence_is_charged() {
        let cap = limits().decoded_output_bytes as usize;
        let mut total = 0usize;
        for _ in 0..5 {
            total = accumulate_implied(total, 4096, 4096, 4, 4);
        }
        assert_eq!(total, 5 * cap);
    }

    /// A geometry small enough that the cap does not bind must accumulate exactly, so the cap
    /// is not silently swallowing the legitimate case it exists to bound. `sample_bytes` is floored at 4 (the normalized
    /// `f32` width), matching the general bound's own widest-legitimate-expansion reasoning.
    #[test]
    fn small_geometry_accumulates_exactly_below_the_cap() {
        let total = accumulate_implied(0, 10, 10, 1, 2);
        assert_eq!(total, 10 * 10 * 4);
        let total = accumulate_implied(total, 10, 10, 1, 2);
        assert_eq!(total, 2 * 10 * 10 * 4);
    }

    /// `width * height * channels` overflows `u32` arithmetic at declared values well within
    /// what a hostile header can spell, and must saturate rather than wrap or panic.
    #[test]
    fn a_hostile_declaration_does_not_overflow() {
        let total = accumulate_implied(0, u32::MAX, u32::MAX, u32::MAX, u32::MAX);
        assert_eq!(total, limits().decoded_output_bytes as usize);
    }
}
