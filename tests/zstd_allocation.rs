//! Criterion *Allocation from the description is fallible*, its `libzstd` half: libzstd's own
//! allocations go through the Rust global allocator, and one the allocator refuses is `Io` with
//! `ErrorKind::OutOfMemory` from the call that asked, never absorbed by the raw fallback.
//!
//! The allocator here refuses one request in libzstd's shape: the `with-rust-allocator` shim
//! asks for every block at an alignment of 16, which nothing else these writes allocate asks
//! for. It is armed per thread, so the harness's parallel threads do not refuse one another's
//! requests. Creating libzstd's context allocates the context alone, and the first compress call
//! allocates the workspace, so a refusal armed after the opener is the first request made inside
//! a compress call, and one armed before it is the context's.
//!
//! A refused request returns null and nothing unwinds: a shim that aborted or unwound through C
//! would take this binary down rather than fail an assertion.

#![cfg(feature = "libzstd")]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    Codec, Compression, Document, Error, Format, ImageSpec, SampleFormat, SampleSlice, WriteOptions,
};
use common::kind;
use common::sinks::{Call, Recording};

thread_local! {
    /// Whether the next request at libzstd's alignment, on this thread, is refused.
    static ARMED: Cell<bool> = const { Cell::new(false) };
}

/// The requests refused, on every thread.
static REFUSED: AtomicUsize = AtomicUsize::new(0);

/// The alignment of every request libzstd's allocator shim makes.
const ZSTD_ALIGN: usize = 16;

/// `System`, refusing the one request armed on the calling thread.
struct Refusing;

impl Refusing {
    fn refuses(layout: Layout) -> bool {
        layout.align() == ZSTD_ALIGN && ARMED.with(|armed| armed.replace(false))
    }
}

// SAFETY: every method forwards to `System`, which upholds the `GlobalAlloc` contract, except
// that an armed request returns null, which the contract allows any allocation to return.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Refusing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if Refusing::refuses(layout) {
            REFUSED.fetch_add(1, Ordering::Relaxed);
            return std::ptr::null_mut();
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if Refusing::refuses(layout) {
            REFUSED.fetch_add(1, Ordering::Relaxed);
            return std::ptr::null_mut();
        }
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Refusing = Refusing;

/// Refuses the next request at libzstd's alignment made on this thread.
fn arm() {
    ARMED.with(|armed| armed.set(true));
}

/// Whether an armed refusal is still waiting: no request at libzstd's alignment came.
fn armed() -> bool {
    ARMED.with(Cell::get)
}

fn zstd() -> WriteOptions {
    WriteOptions::new(Format::Xisf)
        .with_creation_time(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        .with_compression(Compression::new(Codec::Zstd))
}

/// A 256 × 256 `UInt16` image, one subblock under `Auto`, which every level shrinks.
fn document() -> Document {
    Document::from(ImageSpec::new(256, 256, 1, SampleFormat::U16).expect("sizes"))
}

/// A ramp with no zero sample, so that no run of its bytes is the reservation's zeros.
fn ramp() -> Vec<u16> {
    (0..256 * 256).map(|i| (i / 64 + 1) as u16).collect()
}

fn out_of_memory(error: &Error) -> bool {
    matches!(error, Error::Io(e) if e.kind() == io::ErrorKind::OutOfMemory)
}

/// The first request made inside a compress call is refused: the write call that was
/// compressing returns `Io` with `OutOfMemory`; every later call on the writer, `finish`
/// included, is `InvalidRequest`; and the sink holds no subblock stored raw in its place, nor
/// anything else, past the header's reservation the opener wrote. The same document then writes
/// on a writer whose requests are granted.
#[test]
fn zstd_refused_workspace_is_out_of_memory() {
    let samples = ramp();
    let (sink, log) = Recording::new();
    let mut writer = zstd().plan(&document()).seekable(sink).expect("opens");
    let (held, calls) = {
        let log = log.borrow();
        (log.bytes.clone(), log.calls.len())
    };
    assert!(
        held.iter().all(|&b| b == 0),
        "the opener writes the reservation"
    );

    let before = REFUSED.load(Ordering::Relaxed);
    arm();
    let error = writer
        .write_image(SampleSlice::U16(&samples))
        .expect_err("the workspace is refused");
    assert!(!armed(), "libzstd asked for no workspace");
    assert!(REFUSED.load(Ordering::Relaxed) > before);
    assert!(out_of_memory(&error), "{error:?}");

    {
        let log = log.borrow();
        assert_eq!(
            log.calls.len(),
            calls,
            "the sink was called after the refusal"
        );
        assert_eq!(log.bytes, held, "the sink holds more than the reservation");
        let raw: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
        assert!(
            !log.bytes.windows(64).any(|w| w == &raw[..64]),
            "a subblock is stored raw"
        );
    }
    let later = writer
        .write_image(SampleSlice::U16(&samples))
        .expect_err("poisoned");
    assert_eq!(kind(&later), "InvalidRequest", "{later}");
    let later = writer
        .write_at(0, SampleSlice::U16(&samples[..1]))
        .expect_err("poisoned");
    assert_eq!(kind(&later), "InvalidRequest", "{later}");
    let later = writer.finish().expect_err("poisoned");
    assert_eq!(kind(&later), "InvalidRequest", "{later}");
    assert!(
        !log.borrow().calls[calls..]
            .iter()
            .any(|c| matches!(c, Call::Write(_) | Call::Seek(_))),
        "a poisoned writer wrote"
    );

    let (bytes, report) = zstd()
        .write(Vec::new(), &document(), SampleSlice::U16(&samples))
        .expect("granted, it writes");
    assert!(report.images()[0].compression().is_some());
    assert!(bytes.len() < samples.len() * 2, "the block shrank");
}

/// The context's own allocation refused: every opener returns `Io` with `OutOfMemory`, the
/// sink untouched, since the opener creates the context before it writes a byte. The seekable
/// opener asks where the sink stands first, a seek that moves nothing.
#[test]
fn a_refused_context_is_io_from_the_opener_with_the_sink_untouched() {
    for seekable in [false, true] {
        let (sink, log) = Recording::new();
        let plan = zstd().plan(&document());
        assert!(!plan.is_refused(), "{}", plan.report());
        arm();
        let opened = match seekable {
            true => plan.seekable(sink).map(drop),
            false => plan.sequential(sink).map(drop),
        };
        assert!(!armed(), "seekable {seekable}: no context was created");
        let error = opened.expect_err("the context is refused");
        assert!(out_of_memory(&error), "seekable {seekable}: {error:?}");
        let log = log.borrow();
        let asked = match seekable {
            true => vec![Call::Seek(io::SeekFrom::Current(0))],
            false => Vec::new(),
        };
        assert_eq!(
            log.calls, asked,
            "seekable {seekable}: the sink was touched"
        );
        assert!(
            log.bytes.is_empty() && log.position == 0,
            "seekable {seekable}"
        );
    }
}
