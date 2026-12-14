//! What the writer holds for a compressed XISF image, measured by a counting allocator, where
//! the bytes it writes cannot tell: an 8 MiB `UInt16` image, a block many times the run
//! buffer, compressed whole on a sequential sink (§ Streaming and memory → What the writer
//! holds).
//!
//! - Every encoder is called slice to slice, so an unsplit block exists whole beside an output
//!   buffer of the codec's bound, `B(n)`, allocated once for the block and released when its
//!   image completes.
//! - Shuffled and supplied whole with no converter, the block is gathered into its shuffled
//!   form straight from the caller's samples: no image-sized copy comes first. Supplied in
//!   runs, or converted, it is accumulated first, and the accumulated image is released before
//!   the output buffer is allocated.
//! - Unshuffled, the block's input is released before its compressed form is copied into a
//!   segment of its exact length.
//! - Split, the writer holds one subblock buffer of `n` bytes and one output buffer `B(n)`,
//!   reused for every subblock, beside the stored subblocks: an unshuffled block's runs are
//!   converted straight into the subblock buffer, with no run buffer, and a shuffled block
//!   supplied whole is gathered from the caller's samples a subblock at a time, with no
//!   image-sized buffer.
//! - The peak is what `residency` states for the sequential sink.
//! - A held block is a list of segments, each of its own length: three subblocks, not a power
//!   of two, so that one buffer grown to hold them would end over their size.
//! - On a seekable sink, which writes the header last into a reservation, no stored block is
//!   held: each subblock is written from the output buffer as it is stored, and a block asked
//!   only to be checksummed streams through the run buffer, hashed as it goes. The peak is what
//!   `residency` states for the seekable sink.
//! - A digest is computed as each subblock is stored: a block asked to be checksummed and not
//!   compressed is held once, whole, and hashed where it lies, and a compressed one allocates
//!   what it does without a digest.
//! - An image in `Normal` storage is woven from its channels. Supplied whole with no converter, the
//!   transform strides the caller's planar buffer, whether the block is plain, or shuffled and
//!   gathered; in planar runs it is accumulated and released when the image completes; fed a
//!   row of every channel at a time, only that row is held. Each peak is what `residency`
//!   states.
//! - An embedded unit is held on either sink: its block once, as stored, and the header that
//!   carries it as text, encoded from the stored block into the one buffer the header is
//!   written from. The peak is what `residency` states, and for Base64 within 2.6 `S`.
//!
//! - Attached property blocks are stored by the opener, one at a time. Held with no codec, each
//!   is the description's own bytes and nothing copies it. Under a codec its stored form is
//!   built in one output buffer: a seekable sink is written each from it and holds none, and a
//!   held unit keeps every stored form to `finish`. Each peak is what `residency` states.
//!
//! One test, since the counter is the process's and the harness runs tests on parallel threads.

#![cfg(all(feature = "write", feature = "xisf"))]

#[path = "common/alloc.rs"]
mod alloc;

use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    Codec, Compression, Conversion, Document, Format, ImageSpec, PixelStorage, SampleConverter,
    SampleFormat, SampleSlice, SinkKind, Subblocks, Supply, WriteOptions, WriteReport, Writer,
};

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

/// A 2048 × 2048 `UInt16` image: an 8 MiB block, thirty-two run buffers.
const SIDE: u32 = 2048;

/// `S`: the block's bytes.
const S: u64 = SIDE as u64 * SIDE as u64 * 2;

/// What the measured region may hold beyond the buffers named: the plan, its report, the run
/// buffer and the encoder's own state, none of them sample-sized.
const SLACK: u64 = 1 << 20;

/// `B(S)` for LZ4, the codec's bound: 1.1 S + 20.
const LZ4_BOUND: u64 = S + S.div_ceil(10) + 20;

fn options(compression: Compression) -> WriteOptions {
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    WriteOptions::new(Format::Xisf)
        .with_creation_time(time)
        .with_compression(compression)
}

fn document() -> Document {
    Document::from(ImageSpec::new(SIDE, SIDE, 1, SampleFormat::U16).expect("sizes"))
}

/// Samples no encoder shrinks, so that no stored form is copied out of the output buffer.
fn noise() -> Vec<u16> {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    (0..S / 2)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u16
        })
        .collect()
}

/// Samples zlib shrinks to about half: a random low byte over a zero high one.
fn half() -> Vec<u16> {
    noise().into_iter().map(|v| v & 0xff).collect()
}

#[test]
fn the_writer_holds_what_a_compressed_block_needs() {
    let noise = noise();
    a_whole_shuffled_image_is_gathered_without_a_copy(&noise);
    a_normal_image_is_woven_within_its_residency(&noise);
    runs_and_conversions_are_accumulated_then_released(&noise);
    an_unsplit_input_goes_before_its_stored_form_is_copied();
    an_unsplit_output_buffer_goes_with_its_image();
    a_split_block_holds_one_subblock_and_one_output_buffer(&noise);
    a_held_block_is_a_list_of_segments(&noise);
    #[cfg(feature = "checksum")]
    a_digest_is_computed_as_the_block_is_stored(&noise);
    a_seekable_sink_holds_no_stored_block(&noise);
    an_aligned_unit_allocates_within_its_residency(&noise);
    an_embedded_unit_holds_its_block_and_its_text(&noise);
    property_blocks_are_stored_one_at_a_time();
    #[cfg(feature = "libzstd")]
    libzstd_allocates_within_its_residency(&noise);
}

/// Under `libzstd`, the context and the workspace libzstd allocates come from the global
/// allocator and are counted: at the first and last level of each `E` the plan states, a
/// shuffled image supplied whole to a seekable sink, the context created by the opener and the
/// workspace by the first compress call, peaks within what `residency` states for it. The
/// context and its workspace stay with the writer to `finish`, `E` for every later image.
#[cfg(feature = "libzstd")]
fn libzstd_allocates_within_its_residency(noise: &[u16]) {
    let ramp: Vec<u16> = (0..S / 2).map(|i| (i / 7) as u16).collect();
    for level in [1, 2, 3, 8, 9, 16, 17, 19] {
        for (kind, samples) in [("noise", noise), ("ramp", &ramp[..])] {
            let what = format!("zstd level {level}, {kind}");
            let options = options(
                Compression::new(Codec::Zstd)
                    .with_shuffle(true)
                    .with_level(level),
            );
            let plan = options.plan(&document());
            assert!(!plan.is_refused(), "{what}: {}", plan.report());
            let stated = plan.residency(SinkKind::Seekable, Supply::Whole).bytes();
            alloc::reset();
            let mut writer = plan.seekable(Discard::default()).expect("opens");
            writer
                .write_image(SampleSlice::U16(samples))
                .expect("writes");
            let (peak, live) = (alloc::peak() as u64, alloc::live() as u64);
            eprintln!("{what}: peak {peak}, held after {live}, stated {stated}");
            let (sink, report) = writer.finish().expect("finishes");
            assert_eq!(report.bytes_written(), Some(sink.end), "{what}");
            assert!(
                peak <= stated,
                "{what}: a peak of {peak} bytes, above the {stated} the seekable residency states"
            );
        }
    }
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

/// On a seekable sink the header is written last, into the reservation the opener wrote, so
/// no stored block waits for it. Under `Bytes(n)` of 64 KiB, unshuffled in runs and shuffled
/// supplied whole, what the write allocates is the subblock buffer, the output buffer and the
/// encoder calls, none of the stored subblocks, and once the image is complete it holds nothing
/// sample-sized. A block asked only to be checksummed streams through the run buffer, hashed as
/// it goes, and allocates nothing sample-sized at all. Each peak is within the seekable
/// residency, and each unit is the length the report states.
fn a_seekable_sink_holds_no_stored_block(noise: &[u16]) {
    const N: u64 = 64 << 10;
    let bound = N + N.div_ceil(10) + 20;
    let split = |shuffle| {
        options(
            Compression::new(Codec::Lz4)
                .with_shuffle(shuffle)
                .with_subblocks(Subblocks::Bytes(N as u32)),
        )
    };
    // One subblock buffer, one output buffer and, per subblock, one bare encoder call.
    let buffers = {
        let input: Vec<u8> = noise[..N as usize / 2]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let mut out = vec![0; bound as usize];
        alloc::reset();
        let _ = lz4_flex::block::compress_into(&input, &mut out);
        N + bound + S.div_ceil(N) * alloc::total() as u64
    };
    let mut cases = vec![
        ("lz4, split, runs", split(false), true, buffers),
        ("lz4, split, shuffled, whole", split(true), false, buffers),
    ];
    // Without the `checksum` feature a digest refuses the plan.
    let digested: &[bool] = if cfg!(feature = "checksum") {
        &[false, true]
    } else {
        &[]
    };
    for &runs in digested {
        let what = if runs {
            "digest, runs"
        } else {
            "digest, whole"
        };
        let digested = WriteOptions::new(Format::Xisf)
            .with_creation_time(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .with_checksum(astroframe::Checksum::Sha256);
        cases.push((what, digested, runs, 0));
    }
    for (what, options, runs, buffers) in cases {
        let plan = options.plan(&document());
        assert!(!plan.is_refused(), "{what}: {}", plan.report());
        let supply = if runs { Supply::Runs } else { Supply::Whole };
        let stated = plan.residency(SinkKind::Seekable, supply).bytes();
        let mut writer = plan.seekable(Discard::default()).expect("opens");
        alloc::reset();
        if runs {
            for (k, run) in noise.chunks(100_003).enumerate() {
                writer
                    .write_at(k * 100_003, SampleSlice::U16(run))
                    .expect("writes");
            }
        } else {
            writer.write_image(SampleSlice::U16(noise)).expect("writes");
        }
        let (total, peak, live) = (
            alloc::total() as u64,
            alloc::peak() as u64,
            alloc::live() as u64,
        );
        let (sink, report) = writer.finish().expect("finishes");
        assert_eq!(report.bytes_written(), Some(sink.end), "{what}");
        assert!(
            report.images()[0].stored_bytes().expect("a stored size") >= S,
            "{what}: noise does not shrink"
        );
        assert!(
            total <= buffers + SLACK,
            "{what}: {total} bytes allocated, above the {buffers} of its buffers: a stored \
             block was held"
        );
        assert!(
            live <= SLACK,
            "{what}: {live} bytes held once the image is complete: a stored block waits for \
             the header"
        );
        assert!(
            peak <= stated + SLACK,
            "{what}: a peak of {peak} bytes, above the {stated} the seekable residency states"
        );
    }
}

/// The zero bytes the alignment puts before and between blocks are sized by the caller, and a
/// writer buffer of their size is one `residency` reports. Aligned at 65,535, the longest gaps
/// there are, three small images allocate within what `residency` states on either sink,
/// plain, compressed and, with the `checksum` feature, digested, in every header layout mode;
/// and what the alignment adds to the bytes allocated, against the same write unaligned, is
/// what it adds to the residency. The gaps go out from no buffer of their size, and the one
/// allocation that holds one, the header reservation, is counted. The images are small so that
/// the gaps are most of the unit.
fn an_aligned_unit_allocates_within_its_residency(noise: &[u16]) {
    // What `residency` names no buffer for: the layout, the positions, the digests' text and
    // the report, a few KiB for three images and far under a gap of 64 KiB.
    const LAYOUT: u64 = 4 << 10;
    let side = 16;
    let samples = &noise[..side * side];
    let small = || ImageSpec::new(side as u32, side as u32, 1, SampleFormat::U16).expect("sizes");
    let mut document = Document::from(small());
    document.push(small());
    document.push(small());
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let plain = WriteOptions::new(Format::Xisf).with_creation_time(time);
    let lz4 = Compression::new(Codec::Lz4).with_subblocks(Subblocks::Whole);
    let mut cases = vec![("plain", plain.clone()), ("lz4, whole", options(lz4))];
    if cfg!(feature = "checksum") {
        cases.push(("digest", plain.with_checksum(astroframe::Checksum::Sha256)));
    }
    // The residency, the peak, the bytes allocated and the unit's length, at `alignment`.
    let measure = |options: &WriteOptions, sink: SinkKind, alignment: u16| {
        let plan = options
            .clone()
            .with_block_alignment(alignment)
            .plan(&document);
        assert!(!plan.is_refused(), "{}", plan.report());
        let stated = plan.residency(sink, Supply::Whole).bytes();
        alloc::reset();
        // Neither sink keeps what it is handed, which is the caller's memory.
        let report = if sink == SinkKind::Seekable {
            three(plan.seekable(Discard::default()).expect("opens"), samples)
        } else {
            three(plan.sequential(std::io::sink()).expect("opens"), samples)
        };
        let (peak, total) = (alloc::peak() as u64, alloc::total() as u64);
        (
            stated,
            peak,
            total,
            report.bytes_written().expect("a length"),
        )
    };
    for (what, options) in cases {
        for sink in [SinkKind::Seekable, SinkKind::Sequential] {
            let (stated, peak, total, end) = measure(&options, sink, u16::MAX);
            assert!(
                end > 2 * u64::from(u16::MAX),
                "{what}, {sink:?}: the unit of {end} bytes is not aligned"
            );
            assert!(
                peak <= stated + LAYOUT,
                "{what}, {sink:?}: a peak of {peak} bytes, above the {stated} the residency \
                 states and {LAYOUT} of layout"
            );
            let (unaligned, _, before, _) = measure(&options, sink, 0);
            let (added, stated_added) = (total.saturating_sub(before), stated - unaligned);
            assert!(
                added <= stated_added + LAYOUT,
                "{what}, {sink:?}: the alignment adds {added} bytes to what is allocated and \
                 {stated_added} to the residency: a gap is held in a buffer of its size"
            );
        }
    }
}

/// An embedded 1 MP `UInt16` image, supplied whole, on either sink, is a `Unit`: the writer
/// holds the stored block and the header that carries it as text, `H` about 1.34 `S` in Base64
/// and 2 `S` in Base16, and no second copy of either. The peak, measured to the end of
/// `finish`, is within what `residency` states, and that is within 2.6 `S` for Base64 (§ Peak
/// write memory). Split by LZ4 into subblocks of 64 KiB, its segments are stored through one
/// subblock buffer and one output buffer, as an attached held block's are, and the peak is
/// within the residency too.
fn an_embedded_unit_holds_its_block_and_its_text(noise: &[u16]) {
    /// What `residency` names no buffer for: the header measured without its text, the
    /// positions and the report, a few KiB for one image.
    const LAYOUT: u64 = 4 << 10;
    let side = 1024;
    let samples = &noise[..side * side];
    let s = 2 * (side * side) as u64;
    let document = Document::from(
        ImageSpec::new(side as u32, side as u32, 1, SampleFormat::U16).expect("sizes"),
    );
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for (location, text) in [
        (astroframe::BlockLocation::EmbeddedBase64, s.div_ceil(3) * 4),
        (astroframe::BlockLocation::EmbeddedBase16, 2 * s),
    ] {
        for (sink, split) in [
            (SinkKind::Seekable, false),
            (SinkKind::Sequential, false),
            (SinkKind::Seekable, true),
            (SinkKind::Sequential, true),
        ] {
            let what = format!("{location:?}, {sink:?}, split {split}");
            let mut options = WriteOptions::new(Format::Xisf)
                .with_creation_time(time)
                .with_location(location);
            if split {
                let lz4 = Compression::new(Codec::Lz4).with_subblocks(Subblocks::Bytes(64 << 10));
                options = options.with_compression(lz4);
            }
            let plan = options.plan(&document);
            assert!(!plan.is_refused(), "{what}: {}", plan.report());
            let residency = plan.residency(sink, Supply::Whole);
            assert!(
                matches!(residency, astroframe::Residency::Unit { .. }),
                "{what}: {residency:?}"
            );
            let stated = residency.bytes();
            alloc::reset();
            let written = if sink == SinkKind::Seekable {
                let mut writer = plan.seekable(Discard::default()).expect("opens");
                writer
                    .write_image(SampleSlice::U16(samples))
                    .expect("writes");
                let (discard, report) = writer.finish().expect("finishes");
                assert_eq!(report.bytes_written(), Some(discard.end), "{what}");
                discard.end
            } else {
                let mut writer = plan.sequential(std::io::sink()).expect("opens");
                writer
                    .write_image(SampleSlice::U16(samples))
                    .expect("writes");
                let (_, report) = writer.finish().expect("finishes");
                report.bytes_written().expect("a length")
            };
            let peak = alloc::peak() as u64;
            assert!(
                written > text,
                "{what}: the unit of {written} bytes holds the text"
            );
            assert!(
                peak >= s + text,
                "{what}: a peak of {peak} bytes, below the block and its text"
            );
            assert!(
                peak <= stated + LAYOUT,
                "{what}: a peak of {peak} bytes, above the {stated} the residency states"
            );
            if location == astroframe::BlockLocation::EmbeddedBase64 && !split {
                assert!(
                    10 * stated <= 26 * s,
                    "{what}: a residency of {stated} bytes, above 2.6 S of {s}"
                );
            }
        }
    }
}

/// `samples` written as each of three images, and the report.
fn three<W: std::io::Write>(mut writer: Writer<W>, samples: &[u16]) -> WriteReport {
    for _ in 0..3 {
        writer
            .write_image(SampleSlice::U16(samples))
            .expect("writes");
    }
    writer.finish().expect("finishes").1
}

/// Whole, shuffled, no converter: the writer allocates the shuffled block and one output
/// buffer, `S + B(S)` and no image-sized copy before them, and holds both at once, the block
/// whole beside the buffer. The peak is within the sequential residency.
fn a_whole_shuffled_image_is_gathered_without_a_copy(noise: &[u16]) {
    let options = options(Compression::new(Codec::Lz4).with_shuffle(true));
    let plan = options.plan(&document());
    let stated = plan.residency(SinkKind::Sequential, Supply::Whole).bytes();
    let mut writer = plan.sequential(std::io::sink()).expect("opens");
    alloc::reset();
    writer.write_image(SampleSlice::U16(noise)).expect("writes");
    let (total, peak) = (alloc::total() as u64, alloc::peak() as u64);
    writer.finish().expect("finishes");
    assert!(
        total <= S + LZ4_BOUND + SLACK,
        "a whole shuffled image allocated {total} bytes: more than the shuffled block and one \
         output buffer, {}",
        S + LZ4_BOUND
    );
    assert!(
        peak >= S + LZ4_BOUND,
        "the block and the output buffer were not held at once: a peak of {peak} bytes"
    );
    assert!(
        peak <= stated + SLACK,
        "a peak of {peak} bytes, above the {stated} the sequential residency states"
    );
}

/// `S` bytes in four channels of 1024 × 1024, in `Normal` storage, fed a row of every channel at
/// a time or not.
fn normal(feed: astroframe::FeedOrder) -> Document {
    let mut spec = ImageSpec::new(1024, 1024, 4, SampleFormat::U16)
        .expect("sizes")
        .with_feed_order(feed);
    spec.pixel_storage = Some(PixelStorage::Normal);
    Document::from(spec)
}

/// An image in `Normal` storage costs what `residency` says. Supplied whole with no converter
/// the woven block is made from the caller's planes, a few thousand samples at a time, with
/// nothing image-sized allocated, plain or shuffled and gathered (where the one shuffled block
/// and its output buffer are all there is). In planar runs it is accumulated, the whole image
/// held, and released when the image completes. Fed a row of every channel at a time, one row
/// is held and nothing image-sized.
fn a_normal_image_is_woven_within_its_residency(noise: &[u16]) {
    use astroframe::FeedOrder;
    let plain = WriteOptions::new(Format::Xisf)
        .with_creation_time(UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    // Whole: strided from the caller's buffer.
    let plan = plain.plan(&normal(FeedOrder::Planar));
    let stated = plan.residency(SinkKind::Sequential, Supply::Whole);
    assert!(matches!(stated, astroframe::Residency::Streaming { .. }));
    let mut writer = plan.sequential(std::io::sink()).expect("opens");
    alloc::reset();
    writer.write_image(SampleSlice::U16(noise)).expect("writes");
    let total = alloc::total() as u64;
    writer.finish().expect("finishes");
    assert!(
        total < SLACK,
        "a whole Normal image allocated {total} bytes: the caller's planes were copied"
    );

    // Shuffled and whole: gathered from the planes, with the block and one output buffer.
    let shuffled = options(Compression::new(Codec::Lz4).with_shuffle(true));
    let plan = shuffled.plan(&normal(FeedOrder::Planar));
    let stated = plan.residency(SinkKind::Sequential, Supply::Whole).bytes();
    let mut writer = plan.sequential(std::io::sink()).expect("opens");
    alloc::reset();
    writer.write_image(SampleSlice::U16(noise)).expect("writes");
    let (total, peak) = (alloc::total() as u64, alloc::peak() as u64);
    writer.finish().expect("finishes");
    assert!(
        total <= S + LZ4_BOUND + SLACK,
        "a whole shuffled Normal image allocated {total} bytes: more than the block and one \
         output buffer, {}",
        S + LZ4_BOUND
    );
    assert!(
        peak <= stated + SLACK,
        "a peak of {peak} bytes, above the {stated} the sequential residency states"
    );

    // Planar runs: accumulated, then released with the image.
    let plan = plain.plan(&normal(FeedOrder::Planar));
    let stated = plan.residency(SinkKind::Seekable, Supply::Runs);
    assert!(matches!(stated, astroframe::Residency::Image { .. }));
    let mut writer = plan.sequential(std::io::sink()).expect("opens");
    alloc::reset();
    for (k, run) in noise.chunks(100_003).enumerate() {
        writer
            .write_at(k * 100_003, SampleSlice::U16(run))
            .expect("writes");
    }
    let (total, peak, live) = (alloc::total() as u64, alloc::peak() as u64, alloc::live());
    writer.finish().expect("finishes");
    assert!(total >= S, "the image was not accumulated: {total} bytes");
    assert!(
        peak <= stated.bytes() + SLACK,
        "a peak of {peak} bytes, above the {} the residency states",
        stated.bytes()
    );
    assert!(
        live < SLACK as isize,
        "{live} bytes are still held once the image is complete"
    );

    // Rows: one row of every channel, the image never.
    let plan = plain.plan(&normal(FeedOrder::RowInterleaved));
    let stated = plan.residency(SinkKind::Seekable, Supply::Runs);
    assert!(matches!(stated, astroframe::Residency::Streaming { .. }));
    let mut writer = plan.sequential(std::io::sink()).expect("opens");
    let plane = 1024 * 1024;
    alloc::reset();
    for row in 0..1024 {
        for channel in 0..4 {
            let from = channel * plane + row * 1024;
            writer
                .write_at(from, SampleSlice::U16(&noise[from..from + 1024]))
                .expect("writes");
        }
    }
    let peak = alloc::peak() as u64;
    writer.finish().expect("finishes");
    assert!(
        peak <= stated.bytes(),
        "a peak of {peak} bytes, above the {} the residency states",
        stated.bytes()
    );
    assert!(
        peak >= 1024 * 4 * 2,
        "{peak} bytes: no row of every channel was held"
    );
}

/// In runs, or through a converter, a shuffled image is accumulated first: the accumulated
/// image and the shuffled block are both allocated, `2S + B(S)` in all, and the accumulated one
/// is gone before the output buffer is allocated, so the peak stays at the larger of `2S` and
/// `S + B(S)`, never all three.
fn runs_and_conversions_are_accumulated_then_released(noise: &[u16]) {
    let shuffled = Compression::new(Codec::Lz4).with_shuffle(true);
    let converted = options(shuffled).with_sample_converter(SampleConverter::new("xor", |_, _| {
        Conversion::map(|v: u16| v ^ 1)
    }));
    let at_most = (2 * S).max(S + LZ4_BOUND) + SLACK;
    for (what, options, runs) in [
        ("runs", options(shuffled), true),
        ("a converter", converted, false),
    ] {
        let plan = options.plan(&document());
        assert!(!plan.is_refused(), "{what}: {}", plan.report());
        let mut writer = plan.sequential(std::io::sink()).expect("opens");
        alloc::reset();
        if runs {
            for (k, run) in noise.chunks(100_003).enumerate() {
                writer
                    .write_at(k * 100_003, SampleSlice::U16(run))
                    .expect("writes");
            }
        } else {
            writer.write_image(SampleSlice::U16(noise)).expect("writes");
        }
        let (total, peak) = (alloc::total() as u64, alloc::peak() as u64);
        writer.finish().expect("finishes");
        assert!(
            total >= 2 * S + LZ4_BOUND,
            "{what}: {total} bytes allocated, short of an accumulated image, a shuffled block \
             and an output buffer"
        );
        assert!(
            peak <= at_most,
            "{what}: a peak of {peak} bytes, above {at_most}: the accumulated image outlived \
             the shuffle"
        );
    }
}

/// Unshuffled under zlib, unsplit, where `B(S)` is `S`: the input is released before the compressed
/// form is copied into its segment, so the peak is the input and the buffer, `2S`, not those
/// and the segment. The buffer goes with its image: once the first of two images is complete
/// the writer holds that image's segment and nothing sample-sized besides.
fn an_unsplit_input_goes_before_its_stored_form_is_copied() {
    let half = half();
    let mut document = document();
    document.push(ImageSpec::new(SIDE, SIDE, 1, SampleFormat::U16).expect("sizes"));
    // `Whole`: `Auto` cuts an unshuffled block at 4 MiB.
    let whole = Compression::new(Codec::Zlib).with_subblocks(Subblocks::Whole);
    let plan = options(whole).plan(&document);
    let mut writer = plan.sequential(std::io::sink()).expect("opens");
    alloc::reset();
    writer
        .write_image(SampleSlice::U16(&half))
        .expect("image 0");
    let (peak, live) = (alloc::peak() as u64, alloc::live() as u64);
    writer
        .write_image(SampleSlice::U16(&half))
        .expect("image 1");
    let (_, report) = writer.finish().expect("finishes");
    let stored = report.images()[0].stored_bytes().expect("a stored size");
    assert!(
        stored > 2 * SLACK && stored < S,
        "the fixture shrinks to about half: {stored} bytes"
    );
    assert!(
        peak <= 2 * S + SLACK,
        "a peak of {peak} bytes: the input, {S} bytes, outlived the copy of its {stored} \
         stored bytes"
    );
    assert!(
        live <= stored + SLACK,
        "{live} bytes held after image 0, above its {stored}-byte segment: the output buffer \
         outlived its image"
    );
}

/// Shuffled under zlib, which `Auto` leaves unsplit and where `B(S)` is `S`: the output buffer
/// goes with its image whether the shuffled block was gathered from an image supplied whole or
/// from one accumulated from runs. Once the first of two images is complete the writer holds
/// that image's segment and nothing sample-sized besides.
fn an_unsplit_output_buffer_goes_with_its_image() {
    let half = half();
    let mut document = document();
    document.push(ImageSpec::new(SIDE, SIDE, 1, SampleFormat::U16).expect("sizes"));
    let shuffled = Compression::new(Codec::Zlib).with_shuffle(true);
    for runs in [false, true] {
        let plan = options(shuffled).plan(&document);
        let mut writer = plan.sequential(std::io::sink()).expect("opens");
        let mut image = |what| {
            if runs {
                for (k, run) in half.chunks(100_003).enumerate() {
                    writer
                        .write_at(k * 100_003, SampleSlice::U16(run))
                        .expect(what);
                }
            } else {
                writer.write_image(SampleSlice::U16(&half)).expect(what);
            }
        };
        alloc::reset();
        image("image 0");
        let live = alloc::live() as u64;
        image("image 1");
        let (_, report) = writer.finish().expect("finishes");
        let stored = report.images()[0].stored_bytes().expect("a stored size");
        assert!(
            stored > 2 * SLACK && stored < S,
            "runs {runs}: the fixture shrinks to about half: {stored} bytes"
        );
        assert!(
            live <= stored + SLACK,
            "runs {runs}: {live} bytes held after image 0, above its {stored}-byte segment: the \
             output buffer outlived its image"
        );
    }
}

/// Under `Bytes(n)` of 64 KiB, unshuffled in runs and shuffled supplied whole: what the write
/// allocates beyond the stored subblocks is one subblock buffer, one output buffer of its bound
/// and, per subblock, what one bare encoder call allocates, so neither a run buffer nor an
/// image-sized buffer, nor an output buffer per subblock, is allocated; at its peak it holds
/// the subblocks stored so far, the two buffers and one call's state; and the peak is within
/// the sequential residency.
fn a_split_block_holds_one_subblock_and_one_output_buffer(noise: &[u16]) {
    const N: u64 = 64 << 10;
    // The segment list and the pairs grow by doubling, a few KiB for these 128 subblocks: far
    // under the 256 KiB run buffer, a second 72 KiB output buffer and the 8 MiB image this
    // would catch.
    const LISTS: u64 = 16 << 10;
    let bound = N + N.div_ceil(10) + 20;
    let subblocks = S.div_ceil(N);
    let call = {
        let input: Vec<u8> = noise[..N as usize / 2]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let mut out = vec![0; bound as usize];
        alloc::reset();
        let _ = lz4_flex::block::compress_into(&input, &mut out);
        alloc::total() as u64
    };
    let half = half();
    for (shuffle, samples, runs) in [(false, &half[..], true), (true, noise, false)] {
        let what = format!("shuffle {shuffle}, runs {runs}");
        let options = options(
            Compression::new(Codec::Lz4)
                .with_shuffle(shuffle)
                .with_subblocks(Subblocks::Bytes(N as u32)),
        );
        let plan = options.plan(&document());
        let supply = if runs { Supply::Runs } else { Supply::Whole };
        let stated = plan.residency(SinkKind::Sequential, supply).bytes();
        let mut writer = plan.sequential(std::io::sink()).expect("opens");
        alloc::reset();
        if runs {
            for (k, run) in samples.chunks(100_003).enumerate() {
                writer
                    .write_at(k * 100_003, SampleSlice::U16(run))
                    .expect("writes");
            }
        } else {
            writer
                .write_image(SampleSlice::U16(samples))
                .expect("writes");
        }
        let (total, peak, held) = (
            alloc::total() as u64,
            alloc::peak() as u64,
            alloc::live() as u64,
        );
        let (_, report) = writer.finish().expect("finishes");
        let stored = report.images()[0].stored_bytes().expect("a stored size");
        let beyond = N + bound + subblocks * call + LISTS;
        assert!(
            total <= stored + beyond,
            "{what}: {total} bytes allocated, above the {stored} stored and {beyond} of one \
             subblock buffer, one output buffer and {subblocks} encoder calls of {call}"
        );
        let at_once = N + bound + call + LISTS;
        assert!(
            peak <= held + at_once,
            "{what}: a peak of {peak} bytes, above the {held} held at the end and {at_once} of \
             one subblock buffer, one output buffer and one call"
        );
        assert!(
            peak <= stated + SLACK,
            "{what}: a peak of {peak} bytes, above the {stated} the sequential residency states"
        );
    }
}

/// A held block is a list of segments, each an allocation of its own length, never one buffer
/// grown to hold it (§ What the writer holds). Three subblocks of noise, which LZ4 leaves raw,
/// on a sequential sink, supplied whole and in runs: once the image is complete the writer holds
/// the stored block and nothing beside it, and its peak is within the sequential residency.
/// Three, not a power of two: a buffer grown by doubling to hold `2^k` equal subblocks ends at
/// exactly their size, while one grown to hold three ends a subblock over it, and the copy made
/// at each growth holds the old block beside the new.
fn a_held_block_is_a_list_of_segments(noise: &[u16]) {
    let n = S.div_ceil(3);
    assert_eq!(S.div_ceil(n), 3);
    let options = options(Compression::new(Codec::Lz4).with_subblocks(Subblocks::Bytes(n as u32)));
    for runs in [false, true] {
        let plan = options.plan(&document());
        assert!(!plan.is_refused(), "runs {runs}: {}", plan.report());
        let supply = if runs { Supply::Runs } else { Supply::Whole };
        let stated = plan.residency(SinkKind::Sequential, supply).bytes();
        let mut writer = plan.sequential(std::io::sink()).expect("opens");
        alloc::reset();
        if runs {
            for (k, run) in noise.chunks(100_003).enumerate() {
                writer
                    .write_at(k * 100_003, SampleSlice::U16(run))
                    .expect("writes");
            }
        } else {
            writer.write_image(SampleSlice::U16(noise)).expect("writes");
        }
        let (peak, held) = (alloc::peak() as u64, alloc::live() as u64);
        let (_, report) = writer.finish().expect("finishes");
        let stored = report.images()[0].stored_bytes().expect("a stored size");
        assert_eq!(stored, S, "runs {runs}: noise is stored raw");
        assert!(
            held <= stored + SLACK,
            "runs {runs}: {held} bytes held once the image is complete, above its {stored} \
             stored bytes: the block was grown in one buffer"
        );
        assert!(
            peak <= stated + SLACK,
            "runs {runs}: a peak of {peak} bytes, above the {stated} the sequential residency \
             states"
        );
    }
}

/// A digest over the stored block is computed as each subblock is placed, so the block is
/// hashed once and never held for the purpose. Plain, the block is held once, whole, for the
/// header that states its digest: what is allocated is the block, not a second copy of it, in
/// whole images and in runs, and the peak is within the sequential residency. Compressed, split
/// or not, a digest moves neither the bytes allocated nor the peak by anything
/// sample-sized.
#[cfg(feature = "checksum")]
fn a_digest_is_computed_as_the_block_is_stored(noise: &[u16]) {
    let digested = |options: WriteOptions| options.with_checksum(astroframe::Checksum::Sha3_512);
    let plain = digested(WriteOptions::new(Format::Xisf));
    for runs in [false, true] {
        let what = format!("plain, runs {runs}");
        let plan = plain.plan(&document());
        let supply = if runs { Supply::Runs } else { Supply::Whole };
        let stated = plan.residency(SinkKind::Sequential, supply).bytes();
        let mut writer = plan.sequential(std::io::sink()).expect("opens");
        alloc::reset();
        if runs {
            for (k, run) in noise.chunks(100_003).enumerate() {
                writer
                    .write_at(k * 100_003, SampleSlice::U16(run))
                    .expect("writes");
            }
        } else {
            writer.write_image(SampleSlice::U16(noise)).expect("writes");
        }
        let (total, peak) = (alloc::total() as u64, alloc::peak() as u64);
        writer.finish().expect("finishes");
        assert!(
            total <= S + SLACK,
            "{what}: {total} bytes allocated, above the one {S}-byte block a held unit stores"
        );
        assert!(
            peak <= stated + SLACK,
            "{what}: a peak of {peak} bytes, above the {stated} the sequential residency states"
        );
    }
    // Everything else a digest adds is its state, a few hundred bytes.
    let split = Compression::new(Codec::Lz4).with_subblocks(Subblocks::Bytes(64 << 10));
    let whole = Compression::new(Codec::Lz4).with_shuffle(true);
    for (what, compression) in [("lz4, split", split), ("lz4, shuffled", whole)] {
        let measure = |options: &WriteOptions| {
            let mut writer = options
                .plan(&document())
                .sequential(std::io::sink())
                .expect("opens");
            alloc::reset();
            writer.write_image(SampleSlice::U16(noise)).expect("writes");
            let figures = (alloc::total() as u64, alloc::peak() as u64);
            writer.finish().expect("finishes");
            figures
        };
        let without = measure(&options(compression));
        let with = measure(&digested(options(compression)));
        assert!(
            with.0 <= without.0 + SLACK / 8 && with.1 <= without.1 + SLACK / 8,
            "{what}: a digest moved the allocation from {without:?} to {with:?}"
        );
    }
}

/// Three attached property blocks of 1 MiB beside a one-sample image, which zlib shrinks to
/// about half. Held for a digest with no codec, the opener keeps each block as the caller's
/// `BlockBytes` and copies none: opening and writing allocate nothing block-sized. Under zlib
/// the opener stores them one at a time, each from one output buffer of the codec's bound: on
/// a seekable sink it writes each and holds none afterwards; held, it keeps each stored form,
/// and nothing else block-sized, to `finish`. Each peak is within the residency of the sink.
fn property_blocks_are_stored_one_at_a_time() {
    use astroframe::{BlockBytes, BlockDimensions, ByteOrder, Property, PropertyType};
    const P: u64 = 1 << 20;
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut spec = ImageSpec::new(1, 1, 1, SampleFormat::U16).expect("sizes");
    for k in 0..3 {
        let bytes: Vec<u8> = (0..P)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state & 0x0f) as u8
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
    let document = Document::from(spec);
    let opened = |plan: astroframe::WritePlan, sink: SinkKind| {
        assert!(plan.metadata_lossless(), "{}", plan.report());
        let supply = Supply::Whole;
        let stated = plan.residency(sink, supply).bytes();
        alloc::reset();
        let report = match sink {
            SinkKind::Sequential => {
                let mut writer = plan.sequential(std::io::sink()).expect("opens");
                let kept = alloc::live() as u64;
                writer.write_image(SampleSlice::U16(&[7])).expect("writes");
                let figures = (kept, alloc::total() as u64, alloc::peak() as u64);
                writer.finish().expect("finishes");
                figures
            }
            _ => {
                let mut writer = plan.seekable(Discard::default()).expect("opens");
                let kept = alloc::live() as u64;
                writer.write_image(SampleSlice::U16(&[7])).expect("writes");
                let figures = (kept, alloc::total() as u64, alloc::peak() as u64);
                writer.finish().expect("finishes");
                figures
            }
        };
        (stated, report)
    };
    #[cfg(feature = "checksum")]
    {
        let held = WriteOptions::new(Format::Xisf).with_checksum(astroframe::Checksum::Sha1);
        let (stated, (kept, total, peak)) = opened(held.plan(&document), SinkKind::Sequential);
        assert!(
            total <= SLACK,
            "held with no codec: {total} bytes allocated, a copy of a property block among them"
        );
        assert!(
            kept <= SLACK && peak <= stated + SLACK,
            "{kept} kept, a peak of {peak}"
        );
    }
    let zlib = options(Compression::new(Codec::Zlib));
    // `B(P)` for zlib, the codec's bound, with the encoder's state inside the slack.
    let bound = P + P.div_ceil(1000) + 64;
    let (stated, (kept, _, peak)) = opened(zlib.plan(&document), SinkKind::Seekable);
    assert!(
        kept <= SLACK,
        "seekable: {kept} bytes kept after the opener wrote the property blocks"
    );
    assert!(
        peak <= bound + SLACK,
        "seekable: a peak of {peak} bytes, more than one {bound}-byte output buffer"
    );
    assert!(
        peak <= stated + SLACK,
        "seekable: a peak of {peak}, residency {stated}"
    );
    let (stated, (kept, _, peak)) = opened(zlib.plan(&document), SinkKind::Sequential);
    assert!(
        (P..=3 * P / 4 * 3).contains(&kept),
        "held: {kept} bytes kept after opening, peak {peak}, not the three stored forms of about {} each",
        P / 2
    );
    assert!(
        peak <= kept + bound + SLACK,
        "held: a peak of {peak} bytes, more than the {kept} kept and one output buffer"
    );
    assert!(
        peak <= stated + SLACK,
        "held: a peak of {peak}, residency {stated}"
    );
}
