//! What the writer holds, measured by a counting allocator, where the bytes it writes cannot
//! tell: an image whose data unit is many times the run buffer, written whole.
//!
//! - `WriteOptions::write_file` writes to a seekable sink (§ The API → Remaining surface
//!   decisions), so under `fits_checksum` its peak is the `Seekable` column of § Streaming and
//!   memory → What the writer holds, a run buffer and a header, and never the data unit the
//!   forward-only form holds while it sums it. Both forms write the same bytes, so only memory
//!   tells them apart.
//! - The Table 11 flip is fused with the byte-order conversion in one pass (§ Sample
//!   encoding): `write_at` on such an image allocates nothing once the writer is open, so no
//!   second buffer stands between the samples and the run buffer.
//!
//! One test, since the counter is the process's and the harness runs tests on parallel threads.

#![cfg(all(feature = "write", feature = "fits"))]

#[path = "common/alloc.rs"]
mod alloc;

use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    Document, Format, ImageSpec, SampleFormat, SampleSlice, SinkKind, Supply, WriteOptions,
};

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

/// A 2048 × 2048 `UInt16` image: an 8 MiB data unit, thirty-two run buffers.
const SIDE: u32 = 2048;

/// What the measured region may hold beyond the bound the plan states: the plan, its report
/// and the path, none of them sample-sized.
const SLACK: u64 = 1 << 20;

fn options() -> WriteOptions {
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    WriteOptions::new(Format::Fits).with_creation_time(time)
}

fn document() -> Document {
    Document::from(ImageSpec::new(SIDE, SIDE, 1, SampleFormat::U16).expect("sizes"))
}

#[test]
fn the_writer_holds_what_its_sink_kind_states() {
    write_file_holds_the_seekable_column();
    write_at_allocates_nothing_after_open();
}

/// `write_file` under `fits_checksum` peaks at the `Seekable` residency, far below the data
/// unit; the forward-only form of the same write holds the data unit to sum it.
fn write_file_holds_the_seekable_column() {
    let options = options().with_fits_checksum(true);
    let document = document();
    let unit = u64::from(SIDE) * u64::from(SIDE) * 2;
    let plan = options.plan(&document);
    let seekable = plan.residency(SinkKind::Seekable, Supply::Whole).bytes();
    let sequential = plan.residency(SinkKind::Sequential, Supply::Whole).bytes();
    assert!(
        seekable + SLACK < unit,
        "{seekable} bytes stated for a seekable sink"
    );
    assert!(
        sequential >= unit,
        "{sequential} bytes stated for a sequential sink"
    );
    let samples: Vec<u16> = (0..unit / 2).map(|i| i as u16).collect();
    let path =
        std::env::temp_dir().join(format!("astroframe-peak-write-{}.fits", std::process::id()));

    alloc::reset();
    let outcome = options.write_file(&path, &document, SampleSlice::U16(&samples));
    let peak = alloc::peak() as u64;
    let (file, report) = outcome.expect("writes");
    drop(file);
    std::fs::remove_file(&path).expect("removes the file");
    assert_eq!(
        report.bytes_written(),
        Some(2880 + unit.next_multiple_of(2880))
    );
    assert!(
        peak <= seekable + SLACK,
        "write_file peaked at {peak} bytes, above the {seekable} of the Seekable column and \
         {SLACK} of slack: the {unit}-byte data unit was held"
    );

    // The forward-only form, which holds the data unit while it sums it.
    let plan = options.plan(&document);
    alloc::reset();
    let mut writer = plan.sequential(std::io::sink()).expect("opens");
    writer
        .write_image(SampleSlice::U16(&samples))
        .expect("writes");
    let peak = alloc::peak() as u64;
    writer.finish().expect("finishes");
    assert!(peak >= unit, "the sequential form peaked at {peak} bytes");
}

/// After the opener, `write_at` allocates nothing on an image of thirty-two run buffers fed in
/// runs larger than one, with the flip applied to every sample: the flip and the byte order are
/// one pass into the run buffer.
fn write_at_allocates_nothing_after_open() {
    let document = document();
    let plan = options().plan(&document);
    let samples: Vec<u16> = (0..u64::from(SIDE) * u64::from(SIDE))
        .map(|i| i as u16)
        .collect();
    let mut writer = plan.sequential(std::io::sink()).expect("opens");
    let run = 300_000;

    alloc::reset();
    for (k, piece) in samples.chunks(run).enumerate() {
        writer
            .write_at(k * run, SampleSlice::U16(piece))
            .expect("writes");
    }
    let total = alloc::total();
    writer.finish().expect("finishes");
    assert_eq!(
        total, 0,
        "write_at allocated {total} bytes after the opener on a flipped image"
    );
}
