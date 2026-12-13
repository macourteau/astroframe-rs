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

pub mod copy_lenient;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use astroframe::{DecodeOptions, EqualLengthSubblocks, Limits, Reader, Source};

/// Where the general allocation bound comes from.
///
/// On a seekable source the geometry-versus-length check already bounds an uncompressed image
/// by the bytes the input contains, so the widest legitimate expansion left on every target
/// but `decode_alloc` is a `UInt8` frame normalized to `f32` — exactly 4×, with the native
/// samples beneath it bounded by the input length. **Eight is that figure with one doubling
/// of slack.** The general bound carries no room for decompression or for a large image
/// because the target that needs that room, `decode_alloc`, carries its own geometry-implied
/// term instead.
///
/// One interaction follows from the derivation and is stated so it is not met as a surprise:
/// the 4× ceiling rests on the input length bounding the stored image, which a **compressed**
/// block breaks, its decompressed size being bounded by the caps rather than by the input.
/// Where that bites, the knob is the [`limits`] this crate passes — **not** this number.
///
/// # Changing it is not tuning, and the conditions run one way only
///
/// - **A failure at the current value is presumed to be a bug in the allocation, not a bad
///   bound.** "The current value", not a figure: a stale number here would misdescribe the
///   bound in force, which is the one spelling a record like this cannot afford. That presumption is most of what the number is for. A failing run is evidence about the code
///   until someone shows otherwise, and the burden of showing otherwise sits with whoever
///   wants the bound raised.
/// - **Raising it requires naming the buffer that allocated and showing why that allocation
///   is legitimate.** A general argument — that the bound seemed too tight, that some
///   headroom is prudent, that the failure looked unrelated — is not a justification. Name
///   the buffer, or the bound stands.
/// - **The justification is recorded in the design document**, beside the paragraph that
///   fixes this number. Not in a commit message, where the next person to reach for it will
///   not find it, and where a sequence of raises leaves no single place that shows it was a
///   sequence.
///
/// The hazard is not one wrong number. It is a bound that ratchets loose one
/// individually-reasonable step at a time — each raise justified on its own, none of them
/// looking like the moment the oracle stopped asserting anything, and the requirement to
/// justify being exactly what makes every step feel principled.
///
/// **The bound is 32, not the 8 a pixel-path derivation gives.** Eight
/// is derived from the pixel path alone — a `UInt8` frame normalized to `f32` is exactly 4×,
/// doubled for slack — and header parsing was never in it. A DOM's cost is per *element*, not
/// per byte: `<Reference ref="k"/>` is twenty source bytes and about five hundred allocated
/// once a node, its attribute list, the metadata it materializes and the amortized growth of
/// the vectors holding them are counted. That is ~25× on header-dense input, structurally,
/// with nothing left to remove. Thirty-two is that figure with slack.
///
/// The three conditions above are met rather than waived. The presumption that a failure is a
/// bug in the allocation was honoured first and at length: interning the XML strings into one
/// arena, packing a keyword's three texts into one allocation, not building occurrences past
/// `Images per source`, sharing a keyword reached through many references, and sharing root
/// `Metadata` rather than cloning it per image together took the worst shape from 2.08 GB to
/// 24 MB. The buffers are named in § Fuzzing. And the raise still catches every defect this
/// crate has actually had: those shapes ran at 2080×, 262× and 127× input length, all of them
/// an order of magnitude above the new bound.
pub const ALLOC_MULTIPLE: usize = 32;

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

/// The `Limits` every target constructs its `Reader` with — **far tighter than the shipped
/// defaults**.
///
/// Small limits are what a fuzz target should use whatever the oracle asserts: many fast
/// iterations exploring parser state space find more than a few large ones exercising
/// allocation volume, and large-geometry behaviour belongs to the caps tests and the local
/// corpus rather than to the fuzzer. Without them a twenty-byte input declaring 2²⁸ samples
/// allocates a gigabyte and *passes*, which libFuzzer's default RSS limit and any realistic
/// corpus throughput make unworkable.
///
/// This is § The caps being tightened by its first caller rather than a fuzz-only constant:
/// the fuzz crate passes a `Limits` like anyone else and the shipped defaults are unchanged.
///
/// **Of the geometry caps, only these two move.** The pair is one number in two units — 2¹⁸ samples at `f32` is
/// exactly 2²⁰ bytes — so neither trips before the other on normalized output. The other
/// fuzz-reachable buffers follow the same geometry rather than needing their own tightening:
/// at 2¹⁸ samples the whole-image scratch is at most 2 MiB for the widest sample type and the
/// stored block at most 4 MiB, that cap being the geometry-implied size × 2. Both sit under
/// the header-cap term on their own.
///
/// **The zstd window is the one buffer that does not follow the geometry**, so it moves too.
/// Its size is declared by the frame header, and at the shipped 8 MiB it equals the bound's
/// whole header-cap term: a 798-byte input whose second subblock's frame declared exactly that
/// window had it reserved outright when the reused decoder was reset, and everything else on
/// top pushed the run over the bound. 2²⁰ is the decoded-output cap again —
/// no window the fuzz reader could legitimately need is larger than the output it may produce.
///
/// **The two property-block caps move for the reason the geometry caps do**, and by the same
/// cut: 2¹⁸ bytes for one block is the geometry pair's 2¹⁸ samples, and the total is two such
/// blocks. `xisf_property_blocks` is allowed three times the total on top of the general bound
/// ([`property_blocks_bound`]), so at the shipped 256 MiB its allowance would be 768 MiB and
/// assert nothing. At 2¹⁹ the term is 1.5 MiB, small beside the 8 MiB header-cap term. Neither
/// cap governs a pixel buffer, so no other target's bound moves with them.
pub fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.total_samples = 1 << 18;
    limits.decoded_output_bytes = 1 << 20;
    limits.zstd_window_bytes = 1 << 20;
    limits.property_block_bytes = 1 << 18;
    limits.property_blocks_total_bytes = 1 << 19;
    limits
}

/// The `DecodeOptions` every target constructs its `Reader` with: [`limits`], and the reading
/// of an XISF subblock whose two lengths are equal, chosen by the input.
///
/// `EqualLengthSubblocks::TryDecompress` is a second path through every subblock walk — the
/// attempt, the fallback, a framed block held a subblock at a time — so a fuzzer held to the
/// default never reaches it. The **low bit of the input's last byte** picks it, rather than a
/// byte taken off the front, so every seed keeps its meaning: the front of an input is the
/// format signature the corpus was built to start from, and a mutation of the last byte is a
/// single bit flip away from the other reading.
pub fn options(input: &[u8]) -> DecodeOptions {
    let reading = match input.last() {
        Some(byte) if byte & 1 == 1 => EqualLengthSubblocks::TryDecompress,
        _ => EqualLengthSubblocks::Uncompressed,
    };
    DecodeOptions::from(limits()).with_equal_length_subblocks(reading)
}

/// The general allocation bound: `ALLOC_MULTIPLE × input_length + header_cap`.
///
/// The header-cap term is there because a twenty-byte input may legitimately declare a header
/// the reader grows toward.
pub fn bound(input_len: usize) -> usize {
    ALLOC_MULTIPLE
        .saturating_mul(input_len)
        .saturating_add(limits().xml_header_bytes as usize)
}

/// `xisf_property_blocks`'s bound: the general [`bound`] plus three times the
/// `property_blocks_total_bytes` cap in force.
///
/// Three times the total is what one reader's lifetime of fetches may allocate: a fetch holds
/// at most three buffers (stored, decompressed, unshuffled), each no larger than the charge it
/// was admitted under, and the charges of every admitted fetch sum to at most the total. The
/// header walk is the general bound's, unchanged. The bound is **per reader**: the target
/// measures its seekable walk and its forward-only walk separately, each parsing the header
/// once, as every other target's one walk does.
pub fn property_blocks_bound(input_len: usize) -> usize {
    let total = usize::try_from(limits().property_blocks_total_bytes).unwrap_or(usize::MAX);
    bound(input_len).saturating_add(total.saturating_mul(3))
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

/// Fold one image occurrence's declared geometry onto `decode_alloc`'s geometry-implied term.
///
/// The design document's words for the term are **"the geometry-implied size"** "on top of"
/// the general [`bound`], and it is **per occurrence**: `read_image()` allocates its own
/// destination on every call, sized from the validated geometry before the decode can find
/// anything wrong with the block, so each occurrence it is called on is one destination the
/// caller asked for. `<Reference>` makes an occurrence cost twenty bytes of input, which is
/// why the term cannot be one ceiling over the whole run: 255 references to one compressed
/// image returned 255 legitimate 1 MiB images, and 24 to an image whose read is refused
/// allocated 24 destinations — each far over a 16 MiB sum that the input's length was
/// supposed to have paid for.
///
/// Each occurrence is capped by the decoded-output cap the fuzz [`limits`] set, because that
/// cap is what refuses a destination larger than it before the allocation. The sum therefore
/// ends at `Images per source` such destinations, which is what an input of that many
/// occurrences may legitimately ask `read_image()` for.
///
/// `width`, `height` and `channels` are declared, attacker-controlled `u32`s, so the sample
/// count is computed in `u64` with `saturating_mul` rather than `*`. Three `u32`s reach 2^96
/// and `u64` holds 2^64, so `*` panics under the debug assertions `cargo-fuzz` builds with —
/// an oracle that aborts on a hostile input reports a crash the library did not have.
/// `Geometry::total_samples` saturates for the same reason and one more: on the library side
/// a wrap would also walk the declaration through the total-samples cap. This oracle once
/// cited that function as already safe, when it was the code that made it safe.
pub fn accumulate_implied(
    total: usize,
    width: u32,
    height: u32,
    channels: u32,
    sample_bytes: u32,
) -> usize {
    let samples = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(u64::from(channels));
    let geometry_bytes = samples.saturating_mul(u64::from(sample_bytes.max(4)));
    let occurrence = geometry_bytes.min(limits().decoded_output_bytes);
    total.saturating_add(usize::try_from(occurrence).unwrap_or(usize::MAX))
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
