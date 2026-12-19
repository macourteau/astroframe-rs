//! *Peak write memory meets the stated target*, the allocation form, and *An unsplit shuffled
//! block's residency is measured* among its rows: what the writer holds, measured by a counting
//! allocator, against what `WritePlan::residency` states and against each row's threshold.
//!
//! - The frame is a 25 MP mono `UInt16` image, 6144 × 4096 (50.3 MB), and a three-channel row
//!   uses the same width and height in three channels. Its samples are generated before the
//!   measured region and are the caller's; every sink keeps nothing.
//! - For each row of § Peak write memory, the measured peak, from the opener to the end of
//!   `finish`, is at most the `bytes` of `residency(sink, supply)`, that figure is at most the
//!   row's threshold, so a `residency` that overstates does not pass, and the class is the
//!   row's. A row that names no sink kind is measured on both.
//! - `E` is not read off the writer: one bare encoder call per codec and admitted level, on an
//!   incompressible subblock as large as the largest zstd window, gives `E_bare`, each
//!   compressed row is asserted with it, and the constant `residency` adds for `E` lies between
//!   `E_bare` and twice it.
//! - One shape asserts total allocation against the predicted output as the fuzz oracle counts
//!   it, `WRITE_MULTIPLE` times it plus the header-cap term.
//! - `WriteOptions::write_file` writes to a seekable sink (§ The API → Remaining surface
//!   decisions), so under `fits_checksum` its peak is the `Seekable` column, a run buffer and a
//!   header, and never the data unit the forward-only form holds while it sums it.
//! - The Table 11 flip is fused with the byte-order conversion in one pass (§ Sample
//!   encoding): `write_at` on such an image allocates nothing once the writer is open.
//!
//! One test, since the counter is the process's and the harness runs tests on parallel threads.

#![cfg(feature = "write")]

#[path = "common/alloc.rs"]
mod alloc;

#[cfg(feature = "xisf")]
#[path = "../fuzz/src/input.rs"]
mod input;

#[cfg(all(feature = "read", feature = "fits", feature = "xisf"))]
mod common;

use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    Document, FeedOrder, Format, ImageSpec, Residency, SampleFormat, SampleSlice, SinkKind, Supply,
    WriteOptions,
};

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

const WIDTH: u32 = 6144;
const HEIGHT: u32 = 4096;
/// The samples of one plane of the frame.
const PLANE: usize = WIDTH as usize * HEIGHT as usize;
/// `S` of the mono frame.
const S: u64 = PLANE as u64 * 2;
const MIB: u64 = 1 << 20;

/// `n` in every split row but the last: 4 MiB.
#[cfg(feature = "xisf")]
const N: u32 = 4 << 20;

/// The largest zstd window, 2^23 bytes at levels 17 to 19: the bare call's subblock is no
/// smaller, so each entry is the encoder's ceiling.
#[cfg(feature = "xisf")]
const BARE_SUBBLOCK: usize = 8 << 20;

fn time() -> std::time::SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

fn options(format: Format) -> WriteOptions {
    WriteOptions::new(format).with_creation_time(time())
}

fn frame(channels: u32, feed: FeedOrder) -> Document {
    Document::from(
        ImageSpec::new(WIDTH, HEIGHT, channels, SampleFormat::U16)
            .expect("sizes")
            .with_feed_order(feed),
    )
}

/// Samples no encoder shrinks.
fn noise(count: usize) -> Vec<u16> {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    (0..count)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u16
        })
        .collect()
}

/// A seekable sink that keeps nothing: it counts the bytes it is handed and where it stands.
#[derive(Default)]
struct Discard {
    position: u64,
    end: u64,
}

impl std::io::Write for Discard {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.position += bytes.len() as u64;
        self.end = self.end.max(self.position);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::io::Seek for Discard {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        self.position = match to {
            std::io::SeekFrom::Start(at) => at,
            std::io::SeekFrom::Current(by) => {
                self.position.checked_add_signed(by).expect("in range")
            }
            std::io::SeekFrom::End(by) => self.end.checked_add_signed(by).expect("in range"),
        };
        Ok(self.position)
    }
}

/// The class a row states.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Class {
    Streaming,
    Image,
    Unit,
}

fn class(residency: Residency) -> Class {
    match residency {
        Residency::Streaming { .. } => Class::Streaming,
        Residency::Image { .. } => Class::Image,
        Residency::Unit { .. } => Class::Unit,
        other => panic!("a residency class the table does not have: {other:?}"),
    }
}

/// One row of § Peak write memory on one sink and one supply.
struct Row<'a> {
    what: String,
    options: WriteOptions,
    document: &'a Document,
    samples: &'a [u16],
    sink: SinkKind,
    supply: Supply,
    class: Class,
    threshold: u64,
}

/// The row's assertions, and the measured peak and the stated `bytes`, which the run prints.
fn measure(row: Row<'_>) -> (u64, u64) {
    let Row {
        what,
        options,
        document,
        samples,
        sink,
        supply,
        class: want,
        threshold,
    } = row;
    let plan = options.plan(document);
    assert!(!plan.is_refused(), "{what}: {}", plan.report());
    let residency = plan.residency(sink, supply);
    let stated = residency.bytes();
    assert_eq!(class(residency), want, "{what}: {residency:?}");
    assert!(
        stated <= threshold,
        "{what}: residency states {stated} bytes, above the row's threshold of {threshold}"
    );
    alloc::reset();
    let written = match sink {
        SinkKind::Seekable => {
            let writer = plan.seekable(Discard::default()).expect("opens");
            let (sink, report) = supply_samples(writer, document, samples, supply);
            assert_eq!(report.bytes_written(), Some(sink.end), "{what}");
            sink.end
        }
        _ => {
            let writer = plan.sequential(std::io::sink()).expect("opens");
            let (_, report) = supply_samples(writer, document, samples, supply);
            report.bytes_written().expect("a length")
        }
    };
    let peak = alloc::peak() as u64;
    assert!(written > 0, "{what}");
    assert!(
        peak <= stated,
        "{what}: a peak of {peak} bytes, above the {stated} residency states"
    );
    eprintln!("{what}: peak {peak}, residency {stated}, threshold {threshold}");
    (peak, stated)
}

/// Every image of `document`, each `samples`, written whole or in runs: a row at a time in
/// planar order, or a row of every channel at a time for `RowInterleaved`.
fn supply_samples<W: std::io::Write>(
    mut writer: astroframe::Writer<W>,
    document: &Document,
    samples: &[u16],
    supply: Supply,
) -> (W, astroframe::WriteReport) {
    for spec in document.images() {
        let (width, height) = (spec.width() as usize, spec.height() as usize);
        let plane = width * height;
        let samples = &samples[..plane * spec.channels() as usize];
        if supply == Supply::Whole {
            writer
                .write_image(SampleSlice::U16(samples))
                .expect("writes");
            continue;
        }
        match spec.feed_order() {
            FeedOrder::RowInterleaved => {
                for row in 0..height {
                    for channel in 0..spec.channels() as usize {
                        let at = channel * plane + row * width;
                        writer
                            .write_at(at, SampleSlice::U16(&samples[at..at + width]))
                            .expect("writes");
                    }
                }
            }
            _ => {
                for (k, run) in samples.chunks(width).enumerate() {
                    writer
                        .write_at(k * width, SampleSlice::U16(run))
                        .expect("writes");
                }
            }
        }
    }
    writer.finish().expect("finishes")
}

#[test]
fn peak_write_memory_meets_the_stated_target() {
    let mono = noise(3 * PLANE);
    #[cfg(feature = "fits")]
    {
        write_file_holds_the_seekable_column(&mono[..PLANE]);
        write_at_allocates_nothing_after_open();
    }
    streaming_and_image_rows(&mono);
    #[cfg(feature = "xisf")]
    {
        let e = BareE::measure(&mono);
        e.bounds_the_stated_constants();
        compressed_rows(&mono, &e);
        embedded_and_property_block_rows(&mono, &e);
        total_allocation_is_within_the_fuzz_oracle(&mono);
    }
    #[cfg(all(feature = "read", feature = "fits", feature = "xisf"))]
    {
        drop(mono);
        a_hostile_source_written_to_xisf_holds_what_residency_states();
        a_streamed_copy_holds_what_the_reader_and_the_writer_state();
    }
}

/// Every image of `source`, chunk by chunk from a reader to `writer`, as
/// `astroframe convert` copies it.
#[cfg(all(feature = "read", feature = "fits", feature = "xisf"))]
fn copy<W: std::io::Write>(
    mut writer: astroframe::Writer<W>,
    source: &[u8],
) -> astroframe::WriteReport {
    let mut reader = astroframe::Reader::seekable(std::io::Cursor::new(source)).expect("opens");
    while reader.next_image().expect("advances") {
        let mut chunks = reader.chunks();
        while let Some(chunk) = chunks.next_chunk().expect("a chunk") {
            writer
                .write_at(chunk.range().start, chunk.samples())
                .expect("writes");
        }
    }
    writer.finish().expect("finishes").1
}

/// The two reports compose (§ Streaming and memory → What the writer holds): for each
/// conversion of its table, the reader's `Header::granularity()` and the writer's residency
/// class are the ones it states, and a copy, the reader's chunks to `write_at` as
/// `astroframe convert` runs it, peaks at most at what the reader alone peaks at over the same walk plus the
/// `bytes` of `residency(sink, Supply::Runs)`. The sources are hand-built 2048 × 2048 frames.
#[cfg(all(feature = "read", feature = "fits", feature = "xisf"))]
fn a_streamed_copy_holds_what_the_reader_and_the_writer_state() {
    use astroframe::{Codec, Compression, Granularity, Reader};
    use common::Hdu;
    use common::xisf::{Unit, le_u16, shuffle, zlib};
    use std::io::Cursor;
    const SIDE: u32 = 2048;
    let plane = SIDE as usize * SIDE as usize;
    let samples = noise(3 * plane);
    let mono = &samples[..plane];
    let fits = common::file(&[Hdu::primary()
        .image_2d(16, SIDE, SIDE)
        .unsigned_convention(16)
        .data_i16(&mono.iter().map(|&v| v as i16).collect::<Vec<_>>())]);
    let plain = Unit::new().image_u16(SIDE, SIDE, 1, mono).build();
    let normal = Unit::new()
        .attached(
            &format!(
                r#"<Image geometry="{SIDE}:{SIDE}:3" sampleFormat="UInt16" pixelStorage="Normal" {{loc}}/>"#
            ),
            le_u16(&samples),
        )
        .build();
    let shuffled = {
        let bytes = le_u16(mono);
        Unit::new()
            .attached(
                &format!(
                    r#"<Image geometry="{SIDE}:{SIDE}:1" sampleFormat="UInt16" compression="zlib+sh:{}:2" {{loc}}/>"#,
                    bytes.len()
                ),
                zlib(&shuffle(&bytes, 2)),
            )
            .build()
    };
    let fits_target = options(Format::Fits);
    let xisf_target = options(Format::Xisf);
    let shuffled_target =
        options(Format::Xisf).with_compression(Compression::new(Codec::Zlib).with_shuffle(true));
    let compressed_target = options(Format::Xisf).with_compression(Compression::new(Codec::Lz4));
    let seekable = SinkKind::Seekable;
    let cases = [
        (
            "FITS to FITS",
            &fits,
            &fits_target,
            seekable,
            Granularity::Rows,
            Class::Streaming,
        ),
        (
            "FITS to plain XISF",
            &fits,
            &xisf_target,
            seekable,
            Granularity::Rows,
            Class::Streaming,
        ),
        (
            "one-channel plain XISF to FITS",
            &plain,
            &fits_target,
            seekable,
            Granularity::Rows,
            Class::Streaming,
        ),
        (
            "FITS to shuffled XISF",
            &fits,
            &shuffled_target,
            seekable,
            Granularity::Rows,
            Class::Image,
        ),
        (
            "Normal XISF to FITS",
            &normal,
            &fits_target,
            seekable,
            Granularity::Rows,
            Class::Image,
        ),
        (
            "shuffled XISF to FITS",
            &shuffled,
            &fits_target,
            seekable,
            Granularity::WholeImage,
            Class::Streaming,
        ),
        (
            "FITS to compressed XISF on a pipe",
            &fits,
            &compressed_target,
            SinkKind::Sequential,
            Granularity::Rows,
            Class::Unit,
        ),
        (
            "shuffled XISF to compressed XISF on a pipe",
            &shuffled,
            &compressed_target,
            SinkKind::Sequential,
            Granularity::WholeImage,
            Class::Unit,
        ),
    ];
    for (what, source, options, sink, granularity, want) in cases {
        let mut reader = Reader::seekable(Cursor::new(&source[..])).expect("opens");
        let mut document = Document::new();
        while reader.next_image().expect("advances") {
            let header = reader.current_header().expect("a header");
            assert_eq!(header.granularity(), granularity, "{what}");
            document.push_header(&header).expect("pushes the header");
        }
        drop(reader);
        let plan = options.plan(&document);
        assert!(!plan.is_refused(), "{what}: {}", plan.report());
        let residency = plan.residency(sink, Supply::Runs);
        assert_eq!(class(residency), want, "{what}: {residency:?}");

        // The reader alone, over the walk the copy makes.
        alloc::reset();
        let mut reader = Reader::seekable(Cursor::new(&source[..])).expect("opens");
        while reader.next_image().expect("advances") {
            let mut chunks = reader.chunks();
            while let Some(chunk) = chunks.next_chunk().expect("a chunk") {
                std::hint::black_box(chunk.samples());
            }
        }
        drop(reader);
        let read = alloc::peak() as u64;

        alloc::reset();
        let report = match sink {
            SinkKind::Seekable => copy(plan.seekable(Discard::default()).expect("opens"), source),
            _ => copy(plan.sequential(std::io::sink()).expect("opens"), source),
        };
        let peak = alloc::peak() as u64;
        let stated = residency.bytes();
        eprintln!(
            "{what}: copy peak {peak}, reader alone {read}, residency {stated}, {} written",
            report.bytes_written().unwrap_or(0)
        );
        assert!(
            peak <= read + stated,
            "{what}: the copy peaked at {peak} bytes, above the reader's {read} and the {stated} \
             residency states"
        );
    }
}

/// The two shapes of § Hardening → What a hostile source can make the writer hold, read at
/// default `Limits` and written to an XISF target, which writes every document keyword under
/// every image and never emits `Reference`: a FITS file of 256 `IMAGE` extensions under a
/// primary of 4096 cards, and an XISF unit whose 256 distinct images each reach one `CONTINUE`
/// chain of a mebibyte through `Reference`. On either sink the peak, from the opener to the end
/// of `finish`, is at most what `residency` states.
#[cfg(all(feature = "read", feature = "fits", feature = "xisf"))]
fn a_hostile_source_written_to_xisf_holds_what_residency_states() {
    use common::Hdu;
    let fits = {
        let mut primary = Hdu::primary().card("BITPIX", "8").card("NAXIS", "0");
        // 4096 cards with `END`, the most the default `Limits` admit.
        for k in 0..4096 - 5 {
            primary = primary.card(&format!("K{k:07}"), &format!("{k}"));
        }
        primary = primary.card("EXTEND", "T");
        let mut hdus = vec![primary];
        for _ in 0..256 {
            hdus.push(
                Hdu::extension("IMAGE")
                    .image_2d(16, 1, 1)
                    .card("PCOUNT", "0")
                    .card("GCOUNT", "1")
                    .unsigned_convention(16)
                    .data_i16(&[7]),
            );
        }
        common::file(&hdus)
    };
    let xisf = {
        let pad = "v".repeat(1 << 19);
        let images = (0..256)
            .map(|i| {
                format!(
                    r#"<Image geometry="1:1:1" sampleFormat="UInt16" location="embedded"><Data encoding="base64">AAA=</Data><FITSKeyword name="U{i:05}" value="1" comment=""/><Reference ref="k0"/><Reference ref="k1"/></Image>"#
                )
            })
            .collect::<String>();
        common::xisf::Unit::new()
            .xml(&format!(
                r#"<FITSKeyword uid="k0" name="LONGSTR" value="'{pad}&amp;'" comment=""/><FITSKeyword uid="k1" name="CONTINUE" value="'{pad}'" comment=""/>{images}"#
            ))
            .build()
    };
    let (signed, unsigned) = ([7i16], [7u16]);
    for (what, bytes, samples) in [
        ("FITS, 256 extensions", fits, SampleSlice::I16(&signed)),
        ("XISF, 256 chains", xisf, SampleSlice::U16(&unsigned)),
    ] {
        let mut reader = astroframe::Reader::seekable(std::io::Cursor::new(&bytes)).expect("opens");
        let mut document = Document::new();
        while reader.next_image().expect("advances") {
            let header = reader.current_header().expect("a header");
            document.push_header(&header).expect("pushes the header");
        }
        drop(reader);
        assert_eq!(document.images().len(), 256, "{what}");
        for sink in [SinkKind::Seekable, SinkKind::Sequential] {
            let plan = options(Format::Xisf).plan(&document);
            assert!(!plan.is_refused(), "{what}: {}", plan.report());
            let stated = plan.residency(sink, Supply::Whole).bytes();
            alloc::reset();
            let report = if sink == SinkKind::Seekable {
                let mut writer = plan.seekable(Discard::default()).expect("opens");
                for _ in 0..256 {
                    writer.write_image(samples).expect("writes");
                }
                writer.finish().expect("finishes").1
            } else {
                let mut writer = plan.sequential(std::io::sink()).expect("opens");
                for _ in 0..256 {
                    writer.write_image(samples).expect("writes");
                }
                writer.finish().expect("finishes").1
            };
            let peak = alloc::peak() as u64;
            eprintln!(
                "{what} of {} bytes, {sink:?}: unit of {} bytes, peak {peak}, residency {stated}",
                bytes.len(),
                report.bytes_written().unwrap_or(0)
            );
            assert!(
                peak <= stated,
                "{what}, {sink:?}: a peak of {peak} bytes, above the {stated} residency states"
            );
        }
    }
}

/// The rows with no codec: `H + R` streams, `H + S + R` holds the image, and the
/// checksummed unit on a pipe holds its block.
fn streaming_and_image_rows(samples: &[u16]) {
    let both = [SinkKind::Sequential, SinkKind::Seekable];
    let s3 = 3 * S;
    let mut rows: Vec<(String, WriteOptions, Document, SinkKind, Class, u64)> = Vec::new();
    let mut formats = Vec::new();
    if cfg!(feature = "fits") {
        formats.push(Format::Fits);
    }
    if cfg!(feature = "xisf") {
        formats.push(Format::Xisf);
    }
    for &format in &formats {
        for sink in both {
            rows.push((
                format!("{format:?}, planar runs"),
                options(format),
                frame(1, FeedOrder::Planar),
                sink,
                Class::Streaming,
                2 * MIB,
            ));
            rows.push((
                format!("{format:?}, three channels fed RowInterleaved"),
                options(format),
                frame(3, FeedOrder::RowInterleaved),
                sink,
                Class::Image,
                s3 + s3.div_ceil(10) + 2 * MIB,
            ));
        }
    }
    if cfg!(feature = "fits") {
        let summed = options(Format::Fits).with_fits_checksum(true);
        rows.push((
            "FITS, fits_checksum".into(),
            summed.clone(),
            frame(1, FeedOrder::Planar),
            SinkKind::Seekable,
            Class::Streaming,
            2 * MIB,
        ));
        rows.push((
            "FITS, fits_checksum".into(),
            summed,
            frame(1, FeedOrder::Planar),
            SinkKind::Sequential,
            Class::Image,
            S + S.div_ceil(10) + 2 * MIB,
        ));
    }
    #[cfg(feature = "xisf")]
    {
        for sink in both {
            let mut normal = frame(3, FeedOrder::Planar);
            normal.images_mut()[0].pixel_storage = Some(astroframe::PixelStorage::Normal);
            rows.push((
                "XISF, Normal storage fed Planar".into(),
                options(Format::Xisf),
                normal,
                sink,
                Class::Image,
                s3 + s3.div_ceil(10) + 2 * MIB,
            ));
        }
        rows.push((
            "XISF, normalize attached".into(),
            options(Format::Xisf).with_sample_converter(astroframe::SampleConverter::normalize()),
            frame(1, FeedOrder::Planar),
            SinkKind::Seekable,
            Class::Streaming,
            2 * MIB,
        ));
        #[cfg(feature = "checksum")]
        {
            let sha1 = options(Format::Xisf).with_checksum(astroframe::Checksum::Sha1);
            rows.push((
                "XISF, SHA-1".into(),
                sha1.clone(),
                frame(1, FeedOrder::Planar),
                SinkKind::Seekable,
                Class::Streaming,
                2 * MIB,
            ));
            rows.push((
                "XISF, SHA-1".into(),
                sha1,
                frame(1, FeedOrder::Planar),
                SinkKind::Sequential,
                Class::Unit,
                S + S.div_ceil(10),
            ));
        }
    }
    for (what, options, document, sink, class, threshold) in rows {
        measure(Row {
            what: format!("{what}, {sink:?}, Runs"),
            options,
            document: &document,
            samples,
            sink,
            supply: Supply::Runs,
            class,
            threshold,
        });
    }
}

/// `E_bare` for each codec and admitted level: the peak of one bare encoder call into a supplied
/// output buffer, the input and that buffer allocated before the count and excluded.
#[cfg(feature = "xisf")]
struct BareE {
    zlib: [u64; 9],
    lz4: u64,
    #[cfg(feature = "libzstd")]
    zstd: [u64; 19],
}

#[cfg(feature = "xisf")]
impl BareE {
    fn measure(noise: &[u16]) -> BareE {
        let input: Vec<u8> = noise[..BARE_SUBBLOCK / 2]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let mut out = vec![0u8; 2 * BARE_SUBBLOCK];
        let zlib = std::array::from_fn(|k| {
            alloc::reset();
            let mut encoder = flate2::Compress::new(flate2::Compression::new(k as u32 + 1), true);
            let _ = encoder.compress(&input, &mut out, flate2::FlushCompress::Finish);
            drop(encoder);
            alloc::peak() as u64
        });
        alloc::reset();
        let mut table = lz4_flex::block::CompressTable::large();
        let _ = lz4_flex::block::compress_into_with_table(&input, &mut out, &mut table);
        drop(table);
        let lz4 = alloc::peak() as u64;
        #[cfg(feature = "libzstd")]
        let zstd = std::array::from_fn(|k| {
            alloc::reset();
            let mut context = zstd::bulk::Compressor::new(k as i32 + 1).expect("a context");
            let _ = context.compress_to_buffer(&input, &mut out[..]);
            drop(context);
            alloc::peak() as u64
        });
        let e = BareE {
            zlib,
            lz4,
            #[cfg(feature = "libzstd")]
            zstd,
        };
        for (k, e) in e.zlib.iter().enumerate() {
            eprintln!("E_bare zlib level {}: {e}", k + 1);
        }
        eprintln!("E_bare lz4: {}", e.lz4);
        #[cfg(feature = "libzstd")]
        for (k, e) in e.zstd.iter().enumerate() {
            eprintln!("E_bare zstd level {}: {e}", k + 1);
        }
        e
    }

    fn of(&self, codec: astroframe::Codec, level: Option<i32>) -> u64 {
        let at = |level: Option<i32>| level.unwrap_or(1) as usize - 1;
        match codec {
            astroframe::Codec::Zlib => self.zlib[at(level)],
            astroframe::Codec::Lz4 => self.lz4,
            #[cfg(feature = "libzstd")]
            astroframe::Codec::Zstd => self.zstd[at(level)],
            other => panic!("no bare encoder for {other:?} in this build"),
        }
    }

    /// The constant `residency` adds for `E` lies between `E_bare` and twice it, for each codec
    /// and admitted level. It is read off a one-sample image compressed whole on a seekable
    /// sink, `H + S + B(S) + E`, against the same image uncompressed, `H' + R`: the difference
    /// plus `R - S - B(S)` is `E` and what the compressed header bound adds, at least nothing
    /// and at most `HEADER_DELTA`.
    fn bounds_the_stated_constants(&self) {
        use astroframe::{Codec, Compression, Subblocks};
        /// What the compressed header bound adds to the plain one for a one-sample image: the
        /// `compression` attribute and the two generated properties, `XISF:CompressionCodecs`
        /// and `XISF:CompressionLevel`, a few hundred bytes of text and their numbers.
        const HEADER_DELTA: u64 = 4 << 10;
        const R: u64 = 256 << 10;
        let document = Document::from(ImageSpec::new(1, 1, 1, SampleFormat::U16).expect("sizes"));
        let plain = options(Format::Xisf)
            .plan(&document)
            .residency(SinkKind::Seekable, Supply::Whole)
            .bytes();
        let mut levels: Vec<(Codec, Option<i32>, u64)> =
            (1..=9).map(|level| (Codec::Zlib, Some(level), 2)).collect();
        // `B(2)`: 1.1 n + 20 rounded up for LZ4, `ZSTD_COMPRESSBOUND` for zstd.
        levels.push((Codec::Lz4, None, 23));
        #[cfg(feature = "libzstd")]
        levels.extend((1..=19).map(|level| (Codec::Zstd, Some(level), 65)));
        for (codec, level, bound) in levels {
            let mut compression = Compression::new(codec).with_subblocks(Subblocks::Whole);
            if let Some(level) = level {
                compression = compression.with_level(level);
            }
            let plan = options(Format::Xisf)
                .with_compression(compression)
                .plan(&document);
            assert!(!plan.is_refused(), "{codec:?} {level:?}: {}", plan.report());
            let compressed = plan.residency(SinkKind::Seekable, Supply::Whole).bytes();
            let most = compressed + R - plain - 2 - bound;
            let least = most.saturating_sub(HEADER_DELTA);
            let bare = self.of(codec, level);
            eprintln!("{codec:?} level {level:?}: E stated {least} to {most}, E_bare {bare}");
            assert!(
                least >= bare && most <= 2 * bare,
                "{codec:?} level {level:?}: residency adds {least} to {most} bytes for E, \
                 outside E_bare {bare} to twice it"
            );
        }
    }
}

/// The codec rows, each threshold with `E_bare` for the codec and its default level.
#[cfg(feature = "xisf")]
fn compressed_rows(mono: &[u16], e: &BareE) {
    use astroframe::{Codec, Compression, SampleConverter, Subblocks};
    let frame = frame(1, FeedOrder::Planar);
    let n = u64::from(N);
    let zlib = Compression::new(Codec::Zlib);
    let shuffled = zlib.with_shuffle(true);
    let split = shuffled.with_subblocks(Subblocks::Bytes(N));
    let e_zlib = e.of(Codec::Zlib, None);
    // The 12 MiB of the split rows is `n + B(n)` at 4 MiB, with margin for the allocator.
    let twelve = 12 * MIB;
    let tenth = |x: u64| x + x.div_ceil(10);
    let mut rows = vec![
        (
            "zlib, Auto (unshuffled)",
            options(Format::Xisf).with_compression(zlib),
            SinkKind::Seekable,
            Supply::Runs,
            Class::Streaming,
            twelve + e_zlib,
        ),
        (
            "zlib with shuffle, Bytes(n)",
            options(Format::Xisf).with_compression(split),
            SinkKind::Seekable,
            Supply::Whole,
            Class::Streaming,
            twelve + e_zlib,
        ),
        (
            "zlib with shuffle, Bytes(n)",
            options(Format::Xisf).with_compression(split),
            SinkKind::Seekable,
            Supply::Runs,
            Class::Image,
            tenth(S) + twelve + e_zlib,
        ),
        (
            "lz4, incompressible samples",
            options(Format::Xisf).with_compression(Compression::new(Codec::Lz4)),
            SinkKind::Sequential,
            Supply::Runs,
            Class::Unit,
            tenth(S) + twelve + e.of(Codec::Lz4, None),
        ),
    ];
    // *An unsplit shuffled block's residency is measured*: `S + B(S) + E`, under both supplies,
    // where `B(S)` is `S` for zlib.
    for supply in [Supply::Whole, Supply::Runs] {
        // Not a row of the table: the unsplit unshuffled block, for the equality below.
        rows.push((
            "zlib, Whole (unshuffled)",
            options(Format::Xisf).with_compression(zlib.with_subblocks(Subblocks::Whole)),
            SinkKind::Seekable,
            supply,
            Class::Image,
            tenth(2 * S) + e_zlib,
        ));
        rows.push((
            "zlib with shuffle, Auto",
            options(Format::Xisf).with_compression(shuffled),
            SinkKind::Seekable,
            supply,
            Class::Image,
            tenth(2 * S) + e_zlib,
        ));
        #[cfg(feature = "libzstd")]
        rows.push((
            "zstd with shuffle, Auto",
            options(Format::Xisf)
                .with_compression(Compression::new(Codec::Zstd).with_shuffle(true)),
            SinkKind::Seekable,
            supply,
            Class::Image,
            tenth(S + S + (S >> 8)) + e.of(Codec::Zstd, None),
        ));
        // A converted image is the `F32` the converter makes: its `S` is twice the frame's.
        rows.push((
            "zlib with shuffle, Bytes(n), normalize attached",
            options(Format::Xisf)
                .with_compression(split)
                .with_sample_converter(SampleConverter::normalize()),
            SinkKind::Seekable,
            supply,
            Class::Image,
            tenth(2 * S) + twelve + e_zlib,
        ));
    }
    assert!(n + n <= twelve);
    let mut unsplit = Vec::new();
    for (what, options, sink, supply, class, threshold) in rows {
        let (peak, stated) = measure(Row {
            what: format!("XISF, {what}, {sink:?}, {supply:?}"),
            options,
            document: &frame,
            samples: mono,
            sink,
            supply,
            class,
            threshold,
        });
        if what.ends_with("Auto") || (what.ends_with("(unshuffled)") && what.contains("Whole")) {
            eprintln!(
                "unsplit block, {what}, {supply:?}: peak {peak} = {:.3} S, residency {stated}",
                peak as f64 / S as f64
            );
            unsplit.push((what, supply, peak));
        }
    }
    // An unsplit block's accumulated image goes before its output buffer is allocated, so runs
    // cost what a whole image does.
    for &(what, supply, peak) in &unsplit {
        if supply == Supply::Runs {
            let whole = unsplit
                .iter()
                .find(|&&(w, s, _)| w == what && s == Supply::Whole)
                .map(|&(_, _, peak)| peak);
            assert_eq!(
                Some(peak),
                whole,
                "{what}: the peak under Supply::Runs is not the peak under Supply::Whole"
            );
        }
    }
}

/// The embedded Base64 row on a 1 MP image, and the two rows of three attached property blocks
/// of 1 MiB beside a 1 × 1 image.
#[cfg(feature = "xisf")]
fn embedded_and_property_block_rows(mono: &[u16], e: &BareE) {
    use astroframe::{
        BlockBytes, BlockDimensions, BlockLocation, ByteOrder, Codec, Compression, Property,
        PropertyType,
    };
    let side = 1024;
    let small = Document::from(ImageSpec::new(side, side, 1, SampleFormat::U16).expect("sizes"));
    let s = 2 * u64::from(side) * u64::from(side);
    for sink in [SinkKind::Sequential, SinkKind::Seekable] {
        measure(Row {
            what: format!("XISF, embedded Base64, 1 MP, {sink:?}, Whole"),
            options: options(Format::Xisf).with_location(BlockLocation::EmbeddedBase64),
            document: &small,
            samples: mono,
            sink,
            supply: Supply::Whole,
            class: Class::Unit,
            threshold: s * 26 / 10,
        });
    }

    const P: u64 = 1 << 20;
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut spec = ImageSpec::new(1, 1, 1, SampleFormat::U16).expect("sizes");
    for k in 0..3 {
        let bytes: Vec<u8> = (0..P)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect();
        let block = BlockBytes::new(
            bytes,
            BlockDimensions::Vector { length: P },
            ByteOrder::Little,
        );
        spec.properties_mut().push(Property::block(
            &format!("Pipeline:Part{k}"),
            PropertyType::UI8Vector,
            block,
        ));
    }
    let blocks = Document::from(spec);
    let zlib = options(Format::Xisf).with_compression(Compression::new(Codec::Zlib));
    let e_zlib = e.of(Codec::Zlib, None);
    let sum = 3 * P + 2;
    for (sink, class, threshold) in [
        (SinkKind::Seekable, Class::Streaming, 2 * MIB + e_zlib),
        // The 3 MiB is `n + B(n)` at 1 MiB in the proportion of the split rows' 12 MiB at 4.
        (
            SinkKind::Sequential,
            Class::Unit,
            sum + sum.div_ceil(10) + 3 * MIB + e_zlib,
        ),
    ] {
        measure(Row {
            what: format!("XISF, zlib, three 1 MiB property blocks, {sink:?}, Whole"),
            options: zlib.clone(),
            document: &blocks,
            samples: &mono[..1],
            sink,
            supply: Supply::Whole,
            class,
            threshold,
        });
    }
}

/// The shape counted as the fuzz oracle counts it: `plan`, the writer and `finish` together,
/// into a `Vec` sink, allocate at most `WRITE_MULTIPLE` times the predicted output, the sample
/// bytes and a header block for the image and one for the unit, plus the header-cap term. The
/// frame is shuffled under zlib, the configuration that holds the most.
#[cfg(feature = "xisf")]
fn total_allocation_is_within_the_fuzz_oracle(mono: &[u16]) {
    use astroframe::{Codec, Compression};
    let document = frame(1, FeedOrder::Planar);
    let options =
        options(Format::Xisf).with_compression(Compression::new(Codec::Zlib).with_shuffle(true));
    alloc::reset();
    let plan = options.plan(&document);
    let mut writer = plan.sequential(Vec::new()).expect("opens");
    writer
        .write_image(SampleSlice::U16(&mono[..PLANE]))
        .expect("writes");
    let (bytes, _) = writer.finish().expect("finishes");
    let total = alloc::total();
    let predicted = PLANE * 2 + 2 * 2880;
    let bound = input::write_bound(predicted);
    eprintln!(
        "total allocation {total} for a predicted output of {predicted}: {:.2} times it, \
         {} stored",
        total as f64 / predicted as f64,
        bytes.len()
    );
    assert!(
        total <= bound,
        "{total} bytes allocated for a predicted output of {predicted}, above the {bound} of \
         WRITE_MULTIPLE {} times it and the header-cap term",
        input::WRITE_MULTIPLE
    );
}

/// `write_file` under `fits_checksum` peaks at the `Seekable` residency, far below the data
/// unit; the forward-only form of the same write holds the data unit to sum it.
#[cfg(feature = "fits")]
fn write_file_holds_the_seekable_column(samples: &[u16]) {
    /// What the measured region may hold beyond the bound the plan states: the plan, its
    /// report and the path, none of them sample-sized.
    const SLACK: u64 = 1 << 20;
    let options = options(Format::Fits).with_fits_checksum(true);
    let document = frame(1, FeedOrder::Planar);
    let plan = options.plan(&document);
    let seekable = plan.residency(SinkKind::Seekable, Supply::Whole).bytes();
    let sequential = plan.residency(SinkKind::Sequential, Supply::Whole).bytes();
    assert!(
        seekable + SLACK < S,
        "{seekable} bytes stated for a seekable sink"
    );
    assert!(
        sequential >= S,
        "{sequential} bytes stated for a sequential sink"
    );
    let path =
        std::env::temp_dir().join(format!("astroframe-peak-write-{}.fits", std::process::id()));

    alloc::reset();
    let outcome = options.write_file(&path, &document, SampleSlice::U16(samples));
    let peak = alloc::peak() as u64;
    let (file, report) = outcome.expect("writes");
    drop(file);
    std::fs::remove_file(&path).expect("removes the file");
    assert_eq!(
        report.bytes_written(),
        Some(2880 + S.next_multiple_of(2880))
    );
    assert!(
        peak <= seekable + SLACK,
        "write_file peaked at {peak} bytes, above the {seekable} of the Seekable column and \
         {SLACK} of slack: the {S}-byte data unit was held"
    );

    // The forward-only form, which holds the data unit while it sums it.
    let plan = options.plan(&document);
    alloc::reset();
    let mut writer = plan.sequential(std::io::sink()).expect("opens");
    writer
        .write_image(SampleSlice::U16(samples))
        .expect("writes");
    let peak = alloc::peak() as u64;
    writer.finish().expect("finishes");
    assert!(peak >= S, "the sequential form peaked at {peak} bytes");
}

/// After the opener, `write_at` allocates nothing on an image of thirty-two run buffers fed in
/// runs larger than one, with the flip applied to every sample: the flip and the byte order are
/// one pass into the run buffer.
#[cfg(feature = "fits")]
fn write_at_allocates_nothing_after_open() {
    let document = Document::from(ImageSpec::new(2048, 2048, 1, SampleFormat::U16).expect("sizes"));
    let plan = options(Format::Fits).plan(&document);
    let samples: Vec<u16> = (0..2048 * 2048).map(|i| i as u16).collect();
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
