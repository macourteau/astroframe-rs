//! *Peak decode memory meets the stated target* — the allocation half.
//!
//! The criterion has **two forms, because a check no lane runs lets the regression it exists
//! to catch merge green**: an allocation bound on every push (this file), and a
//! resident-memory measurement invoked by hand, where a quiet machine makes it meaningful
//! (`tests/peak_memory_resident.rs`).
//!
//! Both express the same thing as a multiple of the **destination buffer**. The destination
//! is allocated before the measured region begins, so what is counted here is everything the
//! decode allocates *on top of* it — which is the interesting quantity and the one that
//! separates a streaming decode from one that materializes the file.
//!
//! **The peak is not the only quantity, and the last shape in the file measures the other
//! one.** § Fuzzing's oracle counts every allocation rather than the high-water mark, so a
//! buffer released at each subblock boundary and built again at the next is free to the peak
//! and charged in full to the oracle. That shape is bounded against the **input** rather than
//! against the destination, since what it asserts is `docs/intentional-patterns.md`'s rule
//! about allocations sized by a cap.
//!
//! Without this, an implementation that buffers the whole file passes every other criterion
//! while missing the entire point of tier 2.
//!
//! **Both measurements live in one `#[test]`, deliberately.** A `#[global_allocator]` counts
//! the whole process, and the test harness runs `#[test]`s on parallel threads — so a second
//! test building its fixture lands in the counter this one just reset. Measured that way the
//! compressed case reported 60 MB against a model of 9 MB, which looks exactly like a decoder
//! defect and is not one. One test, run sequentially, is what makes the number mean
//! something.

// The reading API exists under `read`; without it this file compiles to nothing.
#![cfg(feature = "read")]

#[path = "common/alloc.rs"]
mod alloc;
mod common;

use astroframe::{DecodeOptions, EqualLengthSubblocks, Reader};
use common::Hdu;
use common::xisf::{Unit, lz4, repeating_u16, shuffle, zlib, zstd_raw};
use std::io::Cursor;

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

/// A 25 MP mono frame — large enough that the ratios below mean something.
const WIDTH: u32 = 6144;
const HEIGHT: u32 = 4096;

/// Write a fixture to a scratch file and hand back its path.
///
/// A real file rather than an in-memory `Cursor`: a 52 MB fixture held in memory would be
/// counted as decode cost and the measurement would say nothing.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(name: &str, bytes: &[u8]) -> Scratch {
        let path =
            std::env::temp_dir().join(format!("astroframe-{name}-{}.bin", std::process::id()));
        std::fs::write(&path, bytes).expect("write the scratch fixture");
        Scratch(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Both rows of the peak-memory table, measured one after the other in a single test.
///
/// The unstreamed path costs about **2.05×** the output for an integer frame, holding
/// the raw bytes, a full typed intermediate and the `f32` output at once — 2 + 2 + 4 bytes per
/// pixel. Row-streaming removes both leading terms, which is the measured halving this
/// asserts.
///
/// The threshold is loose enough to absorb allocator behaviour and a decode buffer, and tight
/// enough that **materializing the file would fail it**: the fixture is 52 MB against a 26 MB
/// allowance.
#[test]
fn peak_decode_memory_meets_the_stated_target() {
    fits_row();
    compressed_xisf_row();
    subblocked_lz4_row();
    a_held_subblock_is_one_subblock_and_not_the_image();
    // Both framed codecs, because each carries a codec state of its own across the split; and
    // each again with every other subblock uncompressed, under both readings of one.
    type Compress = dyn Fn(&[u8]) -> Vec<u8>;
    type Shape = fn(&str, &Compress, Split) -> (usize, usize);
    let codecs: [(&str, &Compress); 2] = [("zlib", &zlib), ("zstd", &zstd_raw)];
    let paths: [(&str, Shape); 2] = [
        ("streaming", a_subblock_costs_the_subblock_and_not_the_cap),
        // The materializing path, which is a second walk over the same split.
        (
            "materialized",
            a_materialized_subblock_costs_the_subblock_and_not_the_cap,
        ),
    ];
    for (path, shape) in paths {
        for (codec, compress) in codecs {
            shape(codec, compress, Split::Compressed);
            let strict = shape(codec, compress, Split::RawEveryOther(Strict));
            let attempted = shape(codec, compress, Split::RawEveryOther(Try));
            the_attempts_cost_nothing_per_refusal(path, codec, strict, attempted);
        }
    }
    a_read_costs_one_read_and_not_the_occurrence_count();
    a_held_subblock_is_released_before_a_larger_one_is_sized();
    a_kept_working_set_is_released_before_a_larger_one_is_sized();
}

/// Incompressible bytes, so a compressed block is about as long as its data.
fn noise(len: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

/// Within one read, a held subblock's buffers are released before the next subblock's are
/// sized whenever either has to grow.
///
/// The shape is the one that inverts the two halves: a first subblock of 8 MiB of zeros, whose
/// stored bytes are tiny, then 4 MiB of noise stored at about its own length. Holding the first
/// subblock's 8 MiB output while the second's 4 MiB of stored bytes is sized puts both on top
/// of each other — 12.6 MB, against the 8.4 MB of decoding each subblock from nothing. The
/// bound is the larger subblock's stored and decompressed bytes together, plus the two row
/// buffers and a little for the codec.
fn a_held_subblock_is_released_before_a_larger_one_is_sized() {
    let (width, height) = (1024u32, 12_288u32);
    let first = vec![0u8; 8 << 20];
    let second = noise(4 << 20);
    let (c1, c2) = (lz4(&first), lz4(&second));
    let list = format!("{},{}:{},{}", c1.len(), first.len(), c2.len(), second.len());
    let template = format!(
        r#"<Image geometry="{width}:{height}:1" sampleFormat="UInt8" compression="lz4:{}" subblocks="{list}" {{loc}}/>"#,
        first.len() + second.len()
    );
    let largest_pair = (c1.len() + first.len()).max(c2.len() + second.len());
    let unit = Unit::new().attached(&template, [c1, c2].concat()).build();

    let mut dst = astroframe::Samples::zeroed(astroframe::SampleFormat::U8, first.len() * 3 / 2);
    let mut reader = Reader::seekable(Cursor::new(&unit)).expect("open");
    assert!(reader.next_image().expect("advance"));
    alloc::reset();
    reader.read_samples_into(&mut dst).expect("decode");
    let used = alloc::peak();
    let allowed = largest_pair + 2 * width as usize + (64 << 10);
    assert!(
        used <= allowed,
        "a two-subblock LZ4 read peaked at {used} bytes above its destination, over the \
         {allowed} its larger subblock's stored and decompressed bytes allow. A held \
         subblock kept while the next one's buffers are sized lands here."
    );
}

/// Across reads, nothing an earlier read left is still held while a later read sizes a buffer
/// larger than the kept one.
///
/// Two shuffled zlib blocks, so both are materialized whole: A is 8 MiB of zeros, stored tiny,
/// and B 4 MiB of noise, stored at about 4 MiB. Keeping A's 8 MiB block while B's stored bytes
/// are sized puts both on top of each other. The bound is the larger of the two reads' peaks,
/// each measured on a reader that has read nothing before it.
fn a_kept_working_set_is_released_before_a_larger_one_is_sized() {
    let width = 1024u32;
    let image = |uid: &str, height: u32, data: &[u8]| {
        (
            format!(
                r#"<Image uid="{uid}" geometry="{width}:{height}:1" sampleFormat="UInt8" compression="zlib+sh:{}:1" {{loc}}/>"#,
                data.len()
            ),
            zlib(data),
        )
    };
    let (a, a_stored) = image("a", 8192, &vec![0u8; 8 << 20]);
    let (b, b_stored) = image("b", 4096, &noise(4 << 20));
    let unit = Unit::new()
        .attached(&a, a_stored)
        .attached(&b, b_stored)
        .build();

    let mut dst = vec![0.0f32; 8 << 20];
    let mut alone = Vec::new();
    for position in 0..2 {
        let mut reader = Reader::seekable(Cursor::new(&unit)).expect("open");
        for _ in 0..=position {
            assert!(reader.next_image().expect("advance"));
        }
        let len = reader.destination_len().expect("a length");
        alloc::reset();
        reader.read_image_into(&mut dst[..len]).expect("decode");
        alone.push(alloc::peak());
    }

    let mut reader = Reader::seekable(Cursor::new(&unit)).expect("open");
    alloc::reset();
    while reader.next_image().expect("advance") {
        let len = reader.destination_len().expect("a length");
        reader.read_image_into(&mut dst[..len]).expect("decode");
    }
    let used = alloc::peak();
    let allowed = alone[0].max(alone[1]);
    assert!(
        used <= allowed,
        "reading A then B on one reader peaked at {used} bytes above the destination, over \
         the {allowed} the larger of the two peaks on a reader that read nothing before. A \
         working set kept while a later read sizes a larger buffer lands here."
    );
}

/// Reading one block again costs nothing it did not cost the first time, on every path a read
/// can take.
///
/// A read is an occurrence: `<Reference>` makes one `<Image>` as many positions as `Images per
/// source` allows, twenty bytes of input each, and each position decodes the block afresh. A
/// working set built per read — a codec state, an input window, collected output, a
/// materialized block — is therefore a per-occurrence allocation sized by the read rather than
/// by those twenty bytes, which `docs/intentional-patterns.md` rules out. Measured before the
/// working set was kept across reads, a 512 × 512 `UInt16` image cost 45 875 bytes a read on
/// zlib, 928 459 on zstd and 528 403 on LZ4; 255 references to the zlib one allocated 13.1 MB
/// against the fuzz oracle's 8.6 MB.
///
/// Only the reads are counted, the header walk being `tests/header_alloc.rs`'s subject, and the
/// destination is allocated before them. The figure asserted is the marginal cost of an
/// occurrence between 8 and 64 of them, against 64 bytes: what is left per read is a fixed
/// handful, and the smallest working set in question — zlib's inflate state — is 43 KB.
fn a_read_costs_one_read_and_not_the_occurrence_count() {
    const COUNTS: [usize; 2] = [8, 64];
    const PER_OCCURRENCE: usize = 64;
    let (width, height) = (64u32, 64u32);
    let raw = common::xisf::le_u16(&repeating_u16((width * height) as usize));
    let len = raw.len();
    let (front, back) = raw.split_at(len / 2);
    let list = format!(
        "{},{}:{},{}",
        lz4(front).len(),
        front.len(),
        lz4(back).len(),
        back.len()
    );
    // One per path a read can take: the two streamed codecs, LZ4 held whole and held a
    // subblock at a time, and a shuffled block decompressed whole through the codec state.
    let shapes: [(&str, String, Vec<u8>); 5] = [
        (
            "zlib, streamed",
            format!(r#"compression="zlib:{len}""#),
            zlib(&raw),
        ),
        (
            "zstd, streamed",
            format!(r#"compression="zstd:{len}""#),
            zstd_raw(&raw),
        ),
        (
            "lz4, materialized",
            format!(r#"compression="lz4:{len}""#),
            lz4(&raw),
        ),
        (
            "lz4, a subblock held",
            format!(r#"compression="lz4:{len}" subblocks="{list}""#),
            [lz4(front), lz4(back)].concat(),
        ),
        (
            "zlib+sh, materialized",
            format!(r#"compression="zlib+sh:{len}:2""#),
            zlib(&shuffle(&raw, 2)),
        ),
    ];
    for (what, attrs, stored) in shapes {
        let mut totals = Vec::new();
        for count in COUNTS {
            let template = format!(
                r#"<Image uid="im" geometry="{width}:{height}:1" sampleFormat="UInt16" {attrs} {{loc}}/>"#
            );
            let unit = Unit::new()
                .attached(&template, stored.clone())
                .xml(&r#"<Reference ref="im"/>"#.repeat(count - 1))
                .build();
            let mut dst = vec![0.0f32; (width * height) as usize];
            let mut reader = Reader::seekable(Cursor::new(&unit)).expect("open");
            alloc::reset();
            let mut reads = 0;
            while reader.next_image().expect("advance") {
                reader.read_image_into(&mut dst).expect("decode");
                reads += 1;
            }
            let used = alloc::total();
            assert_eq!(reads, count, "{what}: every reference is an occurrence");
            totals.push(used);
        }
        let per = (totals[1] - totals[0]) / (COUNTS[1] - COUNTS[0]);
        assert!(
            per <= PER_OCCURRENCE,
            "{what}: {} reads allocated {} bytes and {} reads {}, {per} bytes for each further \
             read of the same block, above {PER_OCCURRENCE}. A working set built per read is \
             sized by the read rather than by the occurrence's twenty bytes of input.",
            COUNTS[0],
            totals[0],
            COUNTS[1],
            totals[1]
        );
    }
}

/// What `TryDecompress` adds over the default on the same block must not grow with the split.
///
/// The 2× bound in each shape is too loose to see a failed attempt that allocates a little:
/// formatting a refusal's message alone, with no `io::Error` box beside it, took the streaming
/// zlib shape to 1.43× and the materialized one from 1.13× to 1.43× — both under 2×. The
/// difference between the two readings is exact instead. Under the option every uncompressed
/// subblock is held, stored and decompressed, which costs the same bytes however the block is
/// split; a refused attempt costs nothing. So the extra allocation at 4096 subblocks may exceed
/// the extra at 8 by less than one byte per subblock, and a per-refusal allocation of any size
/// is over it 2048 times.
fn the_attempts_cost_nothing_per_refusal(
    path: &str,
    codec: &str,
    (strict_narrow, strict_wide): (usize, usize),
    (try_narrow, try_wide): (usize, usize),
) {
    let narrow = try_narrow.saturating_sub(strict_narrow);
    let wide = try_wide.saturating_sub(strict_wide);
    let allowed = narrow + 4096;
    assert!(
        wide <= allowed,
        "on the {path} {codec} shape, TryDecompress cost {narrow} bytes over the default split 8 \
         ways and {wide} split 4096 ways, above the {allowed} one byte per subblock allows. A \
         refused attempt that allocates — a formatted message, a boxed io::Error — lands here."
    );
}

use EqualLengthSubblocks::{TryDecompress as Try, Uncompressed as Strict};

/// How a cumulative shape divides its block.
///
/// Every subblock compressed is the shape the rule was found on. Every other one uncompressed
/// (§10.6.1) is the alternation a decoder that rebuilt its codec state around a raw subblock
/// would pay for at each boundary — 2048 times at the cap — and under
/// `EqualLengthSubblocks::TryDecompress` each of those raw subblocks is also an *attempt* that
/// fails, which is free only if a failed attempt allocates nothing.
#[derive(Clone, Copy, Debug)]
enum Split {
    Compressed,
    RawEveryOther(EqualLengthSubblocks),
}

impl Split {
    fn options(self) -> DecodeOptions {
        match self {
            Split::Compressed => DecodeOptions::default(),
            Split::RawEveryOther(reading) => {
                DecodeOptions::default().with_equal_length_subblocks(reading)
            }
        }
    }

    /// The stored bytes and the `subblocks` list of `block` cut into `parts`.
    fn build(
        self,
        block: &[u8],
        parts: usize,
        compress: &dyn Fn(&[u8]) -> Vec<u8>,
    ) -> (Vec<u8>, String) {
        // Split over the *compression*, per §10.6: each piece is compressed on its own.
        let part = block.len() / parts;
        let mut stored = Vec::new();
        let mut list = Vec::new();
        for (i, chunk) in block.chunks(part).enumerate() {
            let c = match self {
                Split::RawEveryOther(_) if i % 2 == 0 => chunk.to_vec(),
                _ => compress(chunk),
            };
            list.push(format!("{},{}", c.len(), chunk.len()));
            stored.extend_from_slice(&c);
        }
        (stored, list.join(":"))
    }

    /// The streaming floor such a split reports: `Rows`, unless an attempt needs its subblock
    /// held.
    fn streaming_floor(self, parts: usize) -> astroframe::Granularity {
        match self {
            Split::RawEveryOther(Try) => astroframe::Granularity::Block {
                subblocks: parts as u32,
            },
            _ => astroframe::Granularity::Rows,
        }
    }
}

fn fits_row() {
    let samples = WIDTH as usize * HEIGHT as usize;
    let stored: Vec<i16> = (0..samples)
        .map(|i| ((i % 65536) as i32 - 32768) as i16)
        .collect();
    let bytes = common::file(&[Hdu::primary()
        .image_2d(16, WIDTH, HEIGHT)
        .unsigned_convention(16)
        .data_i16(&stored)]);
    assert!(
        bytes.len() > 50_000_000,
        "the fixture must be big enough for the bound to bite"
    );
    let scratch = Scratch::new("peak-fits", &bytes);
    drop(bytes);

    let mut dst = vec![0.0f32; samples];
    let destination_bytes = dst.len() * 4;

    let mut reader = Reader::open(&scratch.0).expect("open the fixture");
    assert!(reader.next_image().expect("advance"));

    alloc::reset();
    reader.read_image_into(&mut dst).expect("decode");
    let used = alloc::total();

    // 1.25x the destination, minus the destination itself.
    let allowed = destination_bytes / 4;
    assert!(
        used <= allowed,
        "FITS decode allocated {used} bytes above a {destination_bytes}-byte destination; the \
         1.25x target allows {allowed}. A decode that materialized the {} byte file would land \
         here.",
        std::fs::metadata(&scratch.0).map(|m| m.len()).unwrap_or(0)
    );
    assert_eq!(dst[0].to_bits(), 0x0000_0000);
}

/// The compressed row of the peak-memory table.
///
/// Deliberately worse than the FITS figure, because that is what this codec costs: a bare LZ4
/// block must be fully resident before it decompresses, so the peak is stored block +
/// decompressed block + destination. The model gives 2.0× at 2 + 2 + 4 bytes per pixel and
/// the threshold carries the rest as margin for the allocator and for the compressed block's
/// excess over its uncompressed size, which is bounded only by the stored-block cap. **A
/// threshold no implementation can fail would defeat the criterion's purpose.**
fn compressed_xisf_row() {
    let width = 2048u32;
    let height = 2048u32;
    let samples = width as usize * height as usize;
    let data = repeating_u16(samples);
    let raw = common::xisf::le_u16(&data);
    let compressed = lz4(&raw);

    let template = format!(
        r#"<Image geometry="{width}:{height}:1" sampleFormat="UInt16" compression="lz4:{}" {{loc}}/>"#,
        raw.len()
    );
    let unit = Unit::new().attached(&template, compressed).build();

    let mut dst = vec![0.0f32; samples];
    let destination_bytes = dst.len() * 4;

    let mut reader = Reader::seekable(Cursor::new(&unit)).expect("open");
    assert!(reader.next_image().expect("advance"));

    alloc::reset();
    reader.read_image_into(&mut dst).expect("decode");
    let used = alloc::total();

    // 2.6x the destination, minus the destination itself.
    let allowed = destination_bytes * 8 / 5;
    assert!(
        used <= allowed,
        "compressed XISF decode allocated {used} bytes above a {destination_bytes}-byte \
         destination; the 2.6x target allows {allowed}"
    );
}

/// The `lz4` **+ `subblocks`** row, which under the default reading is the only way `Block`
/// granularity is reachable at all — `a_held_subblock_is_one_subblock_and_not_the_image` is the
/// other, under `EqualLengthSubblocks::TryDecompress`. LZ4 has no framing, so the split is what makes anything smaller than the whole block
/// decodable, and § Streaming puts this row's peak at *one subblock, compressed and
/// decompressed* rather than the whole image.
///
/// Reporting `Block` while materializing the whole block would pass every other criterion —
/// the pixels come out right either way — so the reported floor is only worth something if
/// something measures it. The threshold is set below what the monolithic path costs on the
/// same fixture, which is what makes it discriminate rather than merely hold.
fn subblocked_lz4_row() {
    const PARTS: usize = 8;
    let width = 2048u32;
    let height = 2048u32;
    let samples = width as usize * height as usize;
    let raw = common::xisf::le_u16(&repeating_u16(samples));

    // Split over the *compression*, per §10.6: each piece is compressed on its own.
    let part = raw.len() / PARTS;
    let mut stored = Vec::new();
    let mut list = Vec::new();
    for chunk in raw.chunks(part) {
        let c = lz4(chunk);
        list.push(format!("{},{}", c.len(), chunk.len()));
        stored.extend_from_slice(&c);
    }
    let list = list.join(":");

    let template = format!(
        r#"<Image geometry="{width}:{height}:1" sampleFormat="UInt16" compression="lz4:{}" subblocks="{list}" {{loc}}/>"#,
        raw.len()
    );
    let unit = Unit::new().attached(&template, stored).build();

    let mut dst = vec![0.0f32; samples];
    let destination_bytes = dst.len() * 4;

    let mut reader = Reader::seekable(Cursor::new(&unit)).expect("open");
    assert!(reader.next_image().expect("advance"));
    assert!(
        matches!(
            reader.current_header().expect("a header").granularity(),
            astroframe::Granularity::Block { subblocks, .. } if subblocks == PARTS as u32
        ),
        "the fixture must actually reach the Block floor for the bound below to mean anything"
    );

    alloc::reset();
    reader.read_image_into(&mut dst).expect("decode");
    // The **peak**, not the cumulative total: the two are identical for a single-pass decode
    // but not for this one, whose whole point is that the same buffer serves each subblock in
    // turn. Measured cumulatively, holding one subblock and holding all eight cost the same.
    let used = alloc::peak();

    // One decompressed subblock is destination_bytes / 16: `raw` is `u16` at half the
    // destination's `f32` width, and one subblock is one of `PARTS`. The threshold allows
    // 1.5x that, absorbing the stored (compressed) buffer and allocator overhead, while
    // staying below what holding the outgoing and incoming subblocks' buffers together costs
    // — the finding-7 regression this bound exists to catch, measured at destination_bytes /
    // ~7.95 on this fixture.
    let allowed = destination_bytes * 3 / 32;
    assert!(
        used <= allowed,
        "subblocked LZ4 decode allocated {used} bytes above a {destination_bytes}-byte \
         destination; holding one of {PARTS} subblocks at a time allows {allowed}. A decode \
         that holds the outgoing subblock's buffers alongside the incoming one's lands here."
    );
}

/// The row `EqualLengthSubblocks::TryDecompress` adds: a framed codec's block holding equal-length
/// subblocks, each of which the attempt needs resident, reports `Block` — and the peak has to be
/// what that promises, one subblock compressed and decompressed, as `subblocked_lz4_row`
/// measures for LZ4. Materializing the block for one such subblock would decode the same pixels
/// and cost about the destination's half again.
fn a_held_subblock_is_one_subblock_and_not_the_image() {
    const PARTS: usize = 8;
    let width = 2048u32;
    let height = 2048u32;
    let samples = width as usize * height as usize;
    let levels = repeating_u16(samples);
    let raw = common::xisf::le_u16(&levels);

    // Every subblock stored uncompressed, so every one is attempted and falls back.
    let part = raw.len() / PARTS;
    let list = vec![format!("{part},{part}"); PARTS].join(":");
    let template = format!(
        r#"<Image geometry="{width}:{height}:1" sampleFormat="UInt16" compression="zlib:{}" subblocks="{list}" {{loc}}/>"#,
        raw.len()
    );
    let unit = Unit::new().attached(&template, raw.clone()).build();

    let mut dst = vec![0.0f32; samples];
    let destination_bytes = dst.len() * 4;

    let options = DecodeOptions::default().with_equal_length_subblocks(Try);
    let mut reader = options.seekable(Cursor::new(&unit)).expect("open");
    assert!(reader.next_image().expect("advance"));
    assert_eq!(
        reader.current_header().expect("a header").granularity(),
        astroframe::Granularity::Block {
            subblocks: PARTS as u32
        },
        "the fixture must reach the Block floor for the bound below to mean anything"
    );

    alloc::reset();
    reader.read_image_into(&mut dst).expect("decode");
    // The peak, for the reason `subblocked_lz4_row` gives.
    let used = alloc::peak();

    // The same bound as the LZ4 row: one decompressed subblock is destination_bytes / 16, and
    // the held stored copy beside it is the same size again here, every subblock being stored
    // at its own length.
    let allowed = destination_bytes * 3 / 16;
    assert!(
        used <= allowed,
        "a zlib block of {PARTS} held subblocks allocated {used} bytes above a \
         {destination_bytes}-byte destination; holding one at a time allows {allowed}"
    );
    let expect = common::xisf::expected_u16(&levels);
    assert!(
        dst.iter()
            .zip(&expect)
            .all(|(a, b)| a.to_bits() == b.to_bits()),
        "the held subblocks did not decode to their stored bytes"
    );
}

/// The **cumulative** half of the same criterion, on the subblock axis: what a decode
/// allocates over a block must be sized by that block's stored bytes, never by
/// `Subblock count`.
///
/// The two measures come apart exactly here, which is why this shape exists beside
/// `subblocked_lz4_row`. §10.6 restarts the codec at every subblock boundary, so anything a
/// boundary builds runs `subblocks` times — and a decode that releases each piece before
/// building the next has a flat *peak* however many pieces there are. § Fuzzing's oracle counts
/// every allocation rather than the peak, and `docs/intentional-patterns.md` states the rule
/// that count enforces: **no per-occurrence allocation may be sized by a cap**. A per-subblock
/// input window of a fixed 256 KiB satisfies the peak bound above and violates that one, at
/// 4096 × 256 KiB from a hundred kilobytes of input.
///
/// So the assertion is made twice over, and the second is the discriminating one:
///
/// * against the fuzz oracle's own bound, `32 × input + 8 MiB`, which is what a fuzz run
///   would report; and
/// * against the **same block split more ways** — the subblock count rises by 512× while the
///   pixels and the geometry stay as they were, so an honest decode's total barely moves. A
///   shape at one subblock count cannot say this: allocation linear in the split passes any
///   single-point bound loose enough to hold at all.
///
/// Run for both framed codecs. Each carries a codec state across the split — a
/// `flate2::Decompress` is about 43 KB to construct and a `ruzstd::FrameDecoder` about 9.5 KB
/// — so "one state per subblock" is a separate way to reach the same defect on each, and one
/// codec's shape does not hold the other's. LZ4 is not here: its buffers are sized from the
/// subblock already, which is what `subblocked_lz4_row` measures.
fn a_subblock_costs_the_subblock_and_not_the_cap(
    codec: &str,
    compress: &dyn Fn(&[u8]) -> Vec<u8>,
    split: Split,
) -> (usize, usize) {
    // 4096 is the `Subblock count` cap, so the wide point is the worst a file may ask for.
    const SPLITS: [usize; 2] = [8, 4096];
    const PER_SUBBLOCK: usize = 64;

    let samples = SPLITS[1] * PER_SUBBLOCK / 2;
    let width = PER_SUBBLOCK as u32 / 2;
    let height = SPLITS[1] as u32;
    let raw = common::xisf::le_u16(&repeating_u16(samples));

    let mut totals = Vec::new();
    for parts in SPLITS {
        let (stored, list) = split.build(&raw, parts, compress);
        let template = format!(
            r#"<Image geometry="{width}:{height}:1" sampleFormat="UInt16" compression="{codec}:{}" subblocks="{list}" {{loc}}/>"#,
            raw.len()
        );
        let unit = Unit::new().attached(&template, stored).build();
        let input_bytes = unit.len();

        let mut dst = vec![0.0f32; samples];
        let mut reader = split.options().seekable(Cursor::new(&unit)).expect("open");
        assert!(reader.next_image().expect("advance"));
        assert_eq!(
            reader.current_header().expect("a header").granularity(),
            split.streaming_floor(parts),
            "§ Streaming puts a framed codec plus subblocks at `Rows`, or at `Block` where an \
             attempt holds a subblock; a fixture reporting anything else is not on the \
             streaming subblock path this measures"
        );

        alloc::reset();
        reader.read_image_into(&mut dst).expect("decode");
        // The cumulative total, not the peak: a buffer released at each boundary and built
        // again at the next is invisible to `peak()` and is the whole subject here.
        let used = alloc::total();

        // The fuzz oracle's own bound, restated so the two cannot drift — `32 × input_length
        // + xml_header_bytes`, at § Fuzzing's `ALLOC_MULTIPLE` and the shipped 8 MiB cap.
        let allowed = 32 * input_bytes + (8 << 20);
        assert!(
            used <= allowed,
            "a {codec} block split {parts} ways ({split:?}) allocated {used} bytes from a \
             {input_bytes}-byte input, above the fuzz oracle's {allowed}. A per-subblock \
             input window or codec state sized by `Subblock count` rather than by the \
             subblock lands here."
        );
        totals.push(used);
    }

    let (narrow, wide) = (totals[0], totals[1]);
    // Twice the narrow split's total: far under the 512× the split itself rises by, and far
    // over the variation between one codec state and the same one reset. A per-subblock cost
    // sized by anything but the subblock cannot fit under it.
    let allowed = narrow * 2;
    assert!(
        wide <= allowed,
        "splitting the same {codec} block ({split:?}) from {} into {} subblocks took \
         allocation from {narrow} to {wide} bytes, above the {allowed} a flat per-subblock \
         cost allows. Allocation that grows with the split is sized by the cap rather than by \
         the subblock.",
        SPLITS[0],
        SPLITS[1]
    );
    (narrow, wide)
}

/// The same cumulative bound on the **materializing** path, which walks the subblock list a
/// second time and reaches it from an ordinary file rather than an exotic one.
///
/// `a_subblock_costs_the_subblock_and_not_the_cap` measures the streaming decoder, and a
/// subblocked block is not always streamed: § Streaming's floors compose to `WholeImage` when
/// the split is joined by byte shuffling, because the shuffle spans the whole pre-split block,
/// and equally when a checksum covers the stored block the split does not divide. Both are
/// combinations a writer picks for reasons of its own, so the block-at-a-time decoder walks the
/// same `Subblock count` boundaries — and `docs/intentional-patterns.md`'s rule is about the
/// walk, not about which decoder performs it.
///
/// The shape is the streaming one's, and it asserts the same two things: the fuzz oracle's
/// `32 × input + 8 MiB`, and the same block split 512 times more ways. What differs is the
/// fixture's `+sh`, which is what puts the decode on this path, and the granularity assertion
/// that keeps it there — a fixture that drifted back to `Rows` would pass by measuring the
/// decoder this shape is not for.
fn a_materialized_subblock_costs_the_subblock_and_not_the_cap(
    codec: &str,
    compress: &dyn Fn(&[u8]) -> Vec<u8>,
    split: Split,
) -> (usize, usize) {
    // 4096 is the `Subblock count` cap, so the wide point is the worst a file may ask for.
    const SPLITS: [usize; 2] = [8, 4096];
    const PER_SUBBLOCK: usize = 64;

    let samples = SPLITS[1] * PER_SUBBLOCK / 2;
    let width = PER_SUBBLOCK as u32 / 2;
    let height = SPLITS[1] as u32;
    let levels = repeating_u16(samples);
    let raw = common::xisf::le_u16(&levels);
    // §10.6.3 shuffles the block as a whole, *before* the split, so the fixture shuffles once
    // and then divides the result — which is exactly why the split buys the decoder nothing
    // and the granularity floor is `WholeImage`.
    let shuffled = shuffle(&raw, 2);

    let mut totals = Vec::new();
    for parts in SPLITS {
        let (stored, list) = split.build(&shuffled, parts, compress);
        let template = format!(
            r#"<Image geometry="{width}:{height}:1" sampleFormat="UInt16" compression="{codec}+sh:{}:2" subblocks="{list}" {{loc}}/>"#,
            raw.len()
        );
        let unit = Unit::new().attached(&template, stored).build();
        let input_bytes = unit.len();

        let mut dst = vec![0.0f32; samples];
        let mut reader = split.options().seekable(Cursor::new(&unit)).expect("open");
        assert!(reader.next_image().expect("advance"));
        assert_eq!(
            reader.current_header().expect("a header").granularity(),
            astroframe::Granularity::WholeImage,
            "a shuffled subblocked block is materialized; a fixture reporting anything else \
             is on the streaming path the shape above already measures"
        );

        alloc::reset();
        reader.read_image_into(&mut dst).expect("decode");
        // The cumulative total, not the peak: a codec state released at each boundary and
        // built again at the next is invisible to `peak()` and is the whole subject here.
        let used = alloc::total();

        // The pixels, because a bound met by a decode that unshuffles the wrong bytes says
        // nothing. `to_bits`, per the repository's rule about sign-of-zero.
        let expect = common::xisf::expected_u16(&levels);
        assert!(
            dst.iter()
                .zip(&expect)
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "the {codec} fixture split {parts} ways ({split:?}) did not round-trip through the \
             shuffle"
        );

        // The fuzz oracle's own bound, restated so the two cannot drift — `32 × input_length
        // + xml_header_bytes`, at § Fuzzing's `ALLOC_MULTIPLE` and the shipped 8 MiB cap.
        let allowed = 32 * input_bytes + (8 << 20);
        assert!(
            used <= allowed,
            "a materialized {codec} block split {parts} ways ({split:?}) allocated {used} bytes from a \
             {input_bytes}-byte input, above the fuzz oracle's {allowed}. A codec state built \
             per subblock rather than carried across the block lands here."
        );
        totals.push(used);
    }

    let (narrow, wide) = (totals[0], totals[1]);
    // Twice the narrow split's total: far under the 512× the split itself rises by, and far
    // over the variation between one codec state and the same one reset. A per-subblock cost
    // sized by anything but the subblock cannot fit under it.
    let allowed = narrow * 2;
    assert!(
        wide <= allowed,
        "splitting the same materialized {codec} block ({split:?}) from {} into {} subblocks took \
         allocation from {narrow} to {wide} bytes, above the {allowed} a flat per-subblock \
         cost allows. Allocation that grows with the split is sized by the cap rather than by \
         the subblock.",
        SPLITS[0],
        SPLITS[1]
    );
    (narrow, wide)
}
