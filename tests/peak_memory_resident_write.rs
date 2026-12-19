//! *Peak write memory meets the stated target* — the resident-memory form.
//!
//! The allocation form, in `tests/peak_memory_write.rs`, is the gate and runs on every push.
//! This one is **invoked by hand**, for the reason `tests/peak_memory_resident.rs` gives: what
//! the operating system holds means something only on a quiet machine, so no lane runs it and
//! `CLAUDE.md` carries the invocation.
//!
//! Each conversion is the load of `astroframe convert` (`cli/src/convert.rs`): the 25 MP frame
//! read from a real FITS file, its header pushed into a `Document`, planned, and its samples
//! copied chunk by chunk from a reader to a writer on a real file. Above the process baseline,
//! the FITS and uncompressed XISF targets stay within 0.25 `S`, and shuffled `zstd` within the
//! shuffled `Auto` row's threshold, 1.1 (`S` + `B(S)`) + `E`, plus 0.25 `S`, streamed or by
//! `read_samples` then `write_image`. The `zstd` half needs the `libzstd` feature.
//!
//! Linux only. It **skips cleanly** elsewhere and says so, since `/proc` is where the figure
//! comes from; run it with `--nocapture` so a skip and a measurement can be told apart.

#![cfg(all(
    feature = "read",
    feature = "write",
    feature = "fits",
    feature = "xisf"
))]

mod common;

use astroframe::{Document, Format, Reader, WriteOptions};
use common::Hdu;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

const WIDTH: u32 = 6144;
const HEIGHT: u32 = 4096;
/// `S`: the frame's sample bytes.
const S: usize = WIDTH as usize * HEIGHT as usize * 2;

/// Current resident set size in bytes, or `None` where `/proc` does not provide it.
fn resident_bytes() -> Option<usize> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kb: usize = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// Run `body` while sampling RSS, and return its result and the peak.
fn peak_during<T, F: FnOnce() -> T>(body: F) -> (T, usize) {
    let stop = Arc::new(AtomicBool::new(false));
    let peak = Arc::new(AtomicUsize::new(resident_bytes().unwrap_or(0)));
    let sampler = {
        let stop = stop.clone();
        let peak = peak.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(rss) = resident_bytes() {
                    peak.fetch_max(rss, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        })
    };
    let out = body();
    stop.store(true, Ordering::Relaxed);
    let _ = sampler.join();
    (out, peak.load(Ordering::Relaxed))
}

/// A file removed when it goes out of scope.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    Scratch(std::env::temp_dir().join(format!(
        "astroframe-rss-write-{}-{name}",
        std::process::id()
    )))
}

fn options(format: Format) -> WriteOptions {
    WriteOptions::new(format).with_creation_time(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
}

/// The header pass of `astroframe convert`: every position's header pushed into a document.
fn document(source: &Path) -> Document {
    let mut reader = Reader::open(source).expect("opens the source");
    let mut document = Document::new();
    while reader.next_image().expect("advances") {
        let header = reader.current_header().expect("a header");
        document.push_header(&header).expect("pushes the header");
    }
    document
}

/// One streamed conversion of `source` under `options` to the file at `to`, measured from a
/// baseline taken once the reader and the writer are open: its peak above that baseline.
fn streamed(source: &Path, options: &WriteOptions, to: &Path) -> usize {
    let plan = options.plan(&document(source));
    assert!(!plan.is_refused(), "{}", plan.report());
    let mut reader = Reader::open(source).expect("opens the source");
    let mut writer = plan
        .seekable(std::fs::File::create(to).expect("creates the output"))
        .expect("opens the writer");
    let baseline = resident_bytes().expect("rss");
    let (_, peak) = peak_during(|| {
        while reader.next_image().expect("advances") {
            let mut chunks = reader.chunks();
            while let Some(chunk) = chunks.next_chunk().expect("a chunk") {
                writer
                    .write_at(chunk.range().start, chunk.samples())
                    .expect("writes");
            }
        }
        writer.finish().expect("finishes")
    });
    peak.saturating_sub(baseline)
}

/// `source` read whole by `read_samples`, then written by `write_image`. The baseline is taken
/// with the samples resident, since they are the caller's: what the bound grades is the writer.
#[cfg(feature = "libzstd")]
fn whole(source: &Path, options: &WriteOptions, to: &Path) -> usize {
    let plan = options.plan(&document(source));
    assert!(!plan.is_refused(), "{}", plan.report());
    let mut reader = Reader::open(source).expect("opens the source");
    assert!(reader.next_image().expect("advances"));
    let samples = reader.read_samples().expect("reads the samples");
    drop(reader);
    let mut writer = plan
        .seekable(std::fs::File::create(to).expect("creates the output"))
        .expect("opens the writer");
    let baseline = resident_bytes().expect("rss");
    let (_, peak) = peak_during(|| {
        writer.write_image(samples.as_slice()).expect("writes");
        writer.finish().expect("finishes")
    });
    peak.saturating_sub(baseline)
}

fn check(what: &str, above: usize, allowed: usize) {
    // Printed because a bound satisfied by measuring nothing is a pass that means nothing.
    println!(
        "{what}: {above} bytes above the baseline, {:.3} S, allowed {allowed}",
        above as f64 / S as f64
    );
    assert!(
        above <= allowed,
        "{what}: peaked {above} bytes above the baseline, above the {allowed} allowed"
    );
}

/// `#[ignore]`d so the per-push `test` job does not run it; see the module documentation.
#[test]
#[ignore = "resident-memory measurement; maintainer-local, needs a quiet machine"]
fn peak_resident_write_memory_meets_the_stated_target() {
    if resident_bytes().is_none() {
        println!("skipping: resident-memory measurement needs /proc, so this runs on Linux only");
        return;
    }
    let source = scratch("source.fits");
    {
        let stored: Vec<i16> = (0..S / 2)
            .map(|i| ((i.wrapping_mul(2_654_435_761) >> 7) as u16 as i32 - 32768) as i16)
            .collect();
        let bytes = common::file(&[Hdu::primary()
            .image_2d(16, WIDTH, HEIGHT)
            .unsigned_convention(16)
            .data_i16(&stored)]);
        std::fs::write(&source.0, &bytes).expect("writes the source");
    }
    let quarter = S / 4;
    for (what, format, name) in [
        ("FITS to FITS, streamed", Format::Fits, "out.fits"),
        ("FITS to XISF, streamed", Format::Xisf, "out.xisf"),
    ] {
        let to = scratch(name);
        check(what, streamed(&source.0, &options(format), &to.0), quarter);
    }
    #[cfg(feature = "libzstd")]
    {
        use astroframe::{Codec, Compression};
        let zstd = options(Format::Xisf)
            .with_compression(Compression::new(Codec::Zstd).with_shuffle(true));
        // The shuffled `Auto` row's threshold at level 1: `B(S)` is libzstd's bound, and `E` the
        // 582,704 bytes `tests/peak_memory_write.rs` measures for one bare level-1 call.
        let bound = S + (S >> 8);
        let row = (S + bound) * 11 / 10 + 582_704;
        let to = scratch("zstd.xisf");
        check(
            "FITS to shuffled zstd XISF, streamed",
            streamed(&source.0, &zstd, &to.0),
            row + quarter,
        );
        check(
            "FITS to shuffled zstd XISF, read_samples then write_image",
            whole(&source.0, &zstd, &to.0),
            row + quarter,
        );
    }
    #[cfg(not(feature = "libzstd"))]
    println!("skipping the shuffled zstd conversions: they need the libzstd feature");
}
