//! What the fuzz targets read their input as, and the bounds they hold it to: the fuzz `Limits`,
//! the two allocation multiples, and the hand-written decoder of the write targets' structured
//! input.
//!
//! **One file, compiled twice.** The fuzz crate compiles it as `astroframe_fuzz::input`, and
//! `tests/fuzz_replay.rs` includes it by path, so the stable replay lane decodes a corpus file
//! exactly as the nightly target that grew it did, under the same limits and the same bounds.
//! It names nothing beyond `astroframe` and `std`: an `arbitrary`-derived input would put that
//! crate in the library's dev-dependencies, and a seed written for it could not be read.
//!
//! The decoder is a forgiving cursor. It takes a byte, a number of bytes or a length-prefixed
//! string, and at the end of the input it answers zero and the empty string, so every input
//! decodes to something and a truncated one to its prefix's meaning. A choice is a byte reduced
//! modulo the number of values, and the first value of every list is the default, so the bytes
//! a seed leaves out leave the options at their defaults.

#![allow(dead_code)] // the replay lane and each target use a different subset

use astroframe::Limits;
#[cfg(feature = "write")]
use astroframe::{
    BlockBytes, BlockDimensions, BlockLocation, ByteOrder, Cfa, Checksum, Codec, ColorSpace,
    Compression, Conformance, Conversion, DisplayChannels, DisplayFunction, Document, FeedOrder,
    FitsLayout, FitsStringPadding, Format, ImageSpec, ImageType, Keyword, Orientation,
    PixelStorage, Property, PropertyType, Resolution, ResolutionUnit, SampleConverter,
    SampleFormat, SampleRange, Samples, Subblocks, WriteOptions,
};
#[cfg(feature = "read")]
use astroframe::{DecodeOptions, EqualLengthSubblocks};
#[cfg(feature = "write")]
use std::sync::Arc;
#[cfg(feature = "write")]
use std::time::{Duration, SystemTime};

// ------------------------------------------------------------------ limits and bounds

/// Where the general allocation bound comes from, which bounds a target's **read half** alone.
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
///   bound in force, which is the one spelling a record like this cannot afford. That
///   presumption is most of what the number is for. A failing run is evidence about the code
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

/// The **write half's** multiple: `plan`, the writer and `finish` together allocate at most
/// this many times the output the plan predicts, plus the header-cap term ([`write_bound`]).
///
/// Input length is the wrong base for the write half. Output is legitimately a product of the
/// image count and the document keyword count (an XISF unit writes every document keyword under
/// every image), so a bound on the input would fail correct code or be loosened until it
/// asserted nothing. The base is what the plan's document places: [`predicted_output`].
///
/// The figure is measured. Over the seven write targets' seeds and the inputs a 60-second run
/// of each grew, no write allocated more than the header-cap term plus 2.8 times its
/// prediction, and that one was the LZ4 encoder's table made per subblock, since held. Their
/// outputs stay below the header-cap term, so the multiple was measured on documents past it as
/// well: 1 to 1.4 times for plain samples on either target, 2 under an XISF digest or a shuffle,
/// 3 under FITS `CHECKSUM`, 5 for Base16 text with a digest, and 14.1 for the most a header
/// costs, 20,000 duplicate-named FITS keywords of quotes under `Lenient`, each with its
/// findings. It is made of these buffers, each a multiple of the prediction:
///
/// - the plan's document, a clone of the caller's with every keyword and property;
/// - the report, a finding per item that has one, each with its detail text;
/// - the rendered header: FITS cards, or the XISF header rendered twice (once to measure, once
///   to write) with every text escaped, up to six bytes a character for a `"`;
/// - the stored image under a shuffle or a digest, held whole, with the shuffle's own copy;
/// - an encoder's output buffer of the stored bound, and the Base64 or Base16 text of an
///   embedded block, at two bytes a byte;
/// - the sink, a `Vec` grown by doubling, which is the whole output again.
///
/// It is changed under the conditions [`ALLOC_MULTIPLE`] states, which run one way only: a
/// failure is presumed to be a bug in the writer's allocation, and a raise names the buffer.
pub const WRITE_MULTIPLE: usize = 16;

/// The `Limits` every target constructs its `Reader` with, and the `WriteOptions::limits` every
/// write target plans under — **far tighter than the shipped defaults**.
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
/// **Of the geometry caps, only these two move.** The pair is one number in two units — 2¹⁸
/// samples at `f32` is exactly 2²⁰ bytes — so neither trips before the other on normalized
/// output. The other fuzz-reachable buffers follow the same geometry rather than needing their
/// own tightening: at 2¹⁸ samples the whole-image scratch is at most 2 MiB for the widest
/// sample type and the stored block at most 4 MiB, that cap being the geometry-implied size ×
/// 2. Both sit under the header-cap term on their own.
///
/// **The zstd window is the one buffer that does not follow the geometry**, so it moves too.
/// Its size is declared by the frame header, and at the shipped 8 MiB it equals the bound's
/// whole header-cap term: a 798-byte input whose second subblock's frame declared exactly that
/// window had it reserved outright when the reused decoder was reset, and everything else on
/// top pushed the run over the bound. 2²⁰ is the decoded-output cap again — no window the
/// fuzz reader could legitimately need is larger than the output it may produce.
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
#[cfg(feature = "read")]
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
/// `property_blocks_total_bytes` cap in force. `transcode` and `copy_lenient` fetch every block
/// as that target does, so their read half carries the same allowance.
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

/// The write half's bound: `WRITE_MULTIPLE × predicted_output + header_cap`.
pub fn write_bound(predicted: usize) -> usize {
    WRITE_MULTIPLE
        .saturating_mul(predicted)
        .saturating_add(limits().xml_header_bytes as usize)
}

/// Fold one image occurrence's declared geometry onto a geometry-implied term: what reading
/// that occurrence's samples may allocate for its destination.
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

// ------------------------------------------------------------------ the cursor

/// A forgiving cursor over the input: every read succeeds, and past the end it reads zero.
pub struct Input<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Input<'a> {
    pub fn new(data: &'a [u8]) -> Input<'a> {
        Input { data, at: 0 }
    }

    /// Whether every byte has been taken.
    pub fn is_empty(&self) -> bool {
        self.at >= self.data.len()
    }

    /// The bytes not yet taken.
    pub fn rest(&self) -> &'a [u8] {
        &self.data[self.at.min(self.data.len())..]
    }

    /// The next byte, or 0 at the end.
    pub fn byte(&mut self) -> u8 {
        let b = self.data.get(self.at).copied().unwrap_or(0);
        self.at = self.at.saturating_add(1);
        b
    }

    /// A choice among `n` values, `n` at least 1: the next byte modulo `n`.
    pub fn below(&mut self, n: usize) -> usize {
        usize::from(self.byte()) % n.max(1)
    }

    /// One of `items`, the first at the end of the input.
    pub fn pick<T: Clone>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())].clone()
    }

    /// The low bit of the next byte.
    pub fn flag(&mut self) -> bool {
        self.byte() & 1 == 1
    }

    /// Up to `n` bytes, fewer at the end.
    pub fn bytes(&mut self, n: usize) -> &'a [u8] {
        let from = self.at.min(self.data.len());
        let to = from.saturating_add(n).min(self.data.len());
        self.at = self.at.saturating_add(n);
        &self.data[from..to]
    }

    /// A little-endian number of `N` bytes, zero-filled past the end.
    fn le<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0u8; N];
        let got = self.bytes(N);
        out[..got.len()].copy_from_slice(got);
        out
    }

    pub fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.le())
    }

    pub fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.le())
    }

    pub fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.le())
    }

    /// A length-prefixed run of bytes: a length byte, and when it is 255 a `u16` length after
    /// it, so a seed spells a long text without a long prefix.
    pub fn raw(&mut self) -> &'a [u8] {
        let n = match self.byte() {
            255 => usize::from(self.u16()),
            n => usize::from(n),
        };
        self.bytes(n)
    }

    /// A length-prefixed string. Bytes that are not UTF-8 become U+FFFD, and every other
    /// character, controls and non-characters included, is taken as it is spelled.
    pub fn text(&mut self) -> String {
        String::from_utf8_lossy(self.raw()).into_owned()
    }

    /// A float: one of the values every rule about floats reads, or eight bytes of bits.
    pub fn f64(&mut self) -> f64 {
        const SPECIAL: [f64; 11] = [
            0.0,
            1.0,
            -0.0,
            -1.0,
            0.5,
            65_535.0,
            32_768.0,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            1e300,
        ];
        match self.below(SPECIAL.len() + 1) {
            i if i < SPECIAL.len() => SPECIAL[i],
            _ => f64::from_bits(self.u64()),
        }
    }
}

// ------------------------------------------------------------------ options

/// What [`write_options`] may draw.
#[cfg(feature = "write")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Draw {
    /// Every value of every field, those the plan refuses as ill formed among them, and caller
    /// converters as well as the built-in ones.
    Anything,
    /// The values a caller who copies files states: no setting of the other format away from
    /// its default, none ill formed in itself, and only the built-in converters. Under this
    /// draw an `InvalidRequest` can come only from the file, which is a failure.
    ForAFile,
}

/// The sample formats, in `SampleFormat`'s order.
#[cfg(feature = "write")]
pub const FORMATS: [SampleFormat; 9] = [
    SampleFormat::U8,
    SampleFormat::U16,
    SampleFormat::U32,
    SampleFormat::U64,
    SampleFormat::I16,
    SampleFormat::I32,
    SampleFormat::I64,
    SampleFormat::F32,
    SampleFormat::F64,
];

/// The times the writer can be told: an ordinary one, the last second of year 9999, the first
/// of year 0000, and under [`Draw::Anything`] one either side of that range.
#[cfg(feature = "write")]
fn creation_time(input: &mut Input<'_>, draw: Draw) -> SystemTime {
    let epoch = SystemTime::UNIX_EPOCH;
    let stated = [
        epoch + Duration::from_secs(1_700_000_000),
        epoch + Duration::from_secs(253_402_300_799),
        epoch - Duration::from_secs(62_167_219_200),
        epoch + Duration::from_secs(253_402_300_800),
        epoch - Duration::from_secs(62_167_219_201),
    ];
    let n = if draw == Draw::Anything { 5 } else { 3 };
    stated[input.below(n)]
}

/// A compression setting for an XISF target. Under [`Draw::ForAFile`] the level is inside the
/// codec's range or unstated, and a stated subblock size is from 1 to 2^30.
#[cfg(feature = "write")]
fn compression(input: &mut Input<'_>, draw: Draw) -> Compression {
    let codec = input.pick(&[Codec::Zlib, Codec::Lz4, Codec::Zstd]);
    let mut c = Compression::new(codec).with_shuffle(input.flag());
    match (draw, input.below(3)) {
        (_, 0) => {}
        (Draw::Anything, _) => c = c.with_level(i32::from(input.byte() as i8)),
        (Draw::ForAFile, _) => match codec {
            Codec::Zlib => c = c.with_level(1 + input.below(9) as i32),
            Codec::Zstd => c = c.with_level(1 + input.below(19) as i32),
            _ => {}
        },
    }
    let subblocks = match input.below(3) {
        0 => Subblocks::Auto,
        1 => Subblocks::Whole,
        _ => {
            let n = input.u32();
            match draw {
                Draw::Anything => Subblocks::Bytes(n),
                Draw::ForAFile => Subblocks::Bytes(1 + n % (1 << 30)),
            }
        }
    };
    c.with_subblocks(subblocks)
}

/// The fuzz [`limits`], each cap lowered to a small drawn value a quarter of the time: what
/// `write_structured` plans under, so that a small document meets every cap.
#[cfg(feature = "write")]
pub fn small_limits(input: &mut Input<'_>) -> Limits {
    let mut l = limits();
    let lower = |input: &mut Input<'_>, cap: u64| -> u64 {
        if input.below(4) == 1 {
            u64::from(input.u16())
        } else {
            cap
        }
    };
    l.xml_header_bytes = lower(input, l.xml_header_bytes);
    l.xml_elements = lower(input, l.xml_elements);
    l.attribute_value_bytes = lower(input, l.attribute_value_bytes);
    l.keyword_value_bytes = lower(input, l.keyword_value_bytes);
    l.stored_block_multiple = lower(input, l.stored_block_multiple);
    l.stored_block_floor_bytes = lower(input, l.stored_block_floor_bytes);
    l.zstd_window_bytes = lower(input, l.zstd_window_bytes);
    l.property_block_bytes = lower(input, l.property_block_bytes);
    l.property_blocks_total_bytes = lower(input, l.property_blocks_total_bytes);
    l.fits_header_bytes = lower(input, l.fits_header_bytes);
    l.total_samples = lower(input, l.total_samples);
    l.decoded_output_bytes = lower(input, l.decoded_output_bytes);
    l.materialized_bytes = lower(input, l.materialized_bytes);
    l.skipped_block_bytes = lower(input, l.skipped_block_bytes);
    let lower32 = |input: &mut Input<'_>, cap: u32| -> u32 {
        if input.below(4) == 1 {
            u32::from(input.byte())
        } else {
            cap
        }
    };
    l.xml_depth = lower32(input, l.xml_depth);
    l.subblock_count = lower32(input, l.subblock_count);
    l.attributes_per_element = lower32(input, l.attributes_per_element);
    l.fits_header_cards = lower32(input, l.fits_header_cards);
    l.hdus_per_advance = lower32(input, l.hdus_per_advance);
    l.images_per_source = lower32(input, l.images_per_source);
    l
}

/// Every option of a write to `format`, drawn from `input`: conformance, each block setting and
/// each FITS setting, the creator statements, the creation time, and the converters. The limits
/// are the fuzz [`limits`]; a caller lowers them after.
///
/// Under [`Draw::Anything`] a setting of the other format is drawn away from its default one
/// time in eight, so the plan's step 2a is reached without drowning every plan in it.
#[cfg(feature = "write")]
pub fn write_options(input: &mut Input<'_>, format: Format, draw: Draw) -> WriteOptions {
    let o = WriteOptions::new(format)
        .with_conformance(input.pick(&[Conformance::Strict, Conformance::Lenient]));
    let o = settings(input, draw, o);
    let o = metadata_converters(input, draw, o);
    sample_converters(input, draw, o)
}

/// The options of a `Lenient` same-format copy, which states no converter by definition: every
/// other setting of `format`, drawn as [`Draw::ForAFile`] draws it, and none this build cannot
/// write. The copy guarantee is the build's: a zstd block, which the fuzz crate's build has no
/// encoder for, or a digest in a build without `checksum`, is refused at step 2b, a refusal of
/// the setting and not of the file. Such a draw is written uncompressed or without the digest.
#[cfg(feature = "write")]
pub fn copy_options(input: &mut Input<'_>, format: Format) -> WriteOptions {
    let o = WriteOptions::new(format).with_conformance(Conformance::Lenient);
    let mut o = settings(input, Draw::ForAFile, o);
    if o.compression.is_some_and(|c| c.codec == Codec::Zstd) && !cfg!(feature = "libzstd") {
        o.compression = None;
    }
    if !cfg!(feature = "checksum") {
        o.checksum = None;
    }
    o
}

/// Every setting but conformance and the converters: the fuzz [`limits`], the creation time,
/// each block setting and each FITS setting, and the creator statements.
///
/// Both formats' settings are drawn whatever the target, so a seed spends the same bytes on
/// them for either, and a target that plans one input for both formats reads it alike. Only the
/// target's own are applied, and under [`Draw::Anything`] the other format's one time in eight.
#[cfg(feature = "write")]
fn settings(input: &mut Input<'_>, draw: Draw, o: WriteOptions) -> WriteOptions {
    let format = o.format;
    let mut o = o
        .with_limits(limits())
        .with_creation_time(creation_time(input, draw));
    let other = input.below(8) == 7 && draw == Draw::Anything;
    let mut x = WriteOptions::new(Format::Xisf);
    if input.flag() {
        x = x.with_compression(compression(input, draw));
    }
    if let Some(checksum) = input.pick(&[
        None,
        Some(Checksum::Sha1),
        Some(Checksum::Sha256),
        Some(Checksum::Sha512),
        Some(Checksum::Sha3_256),
        Some(Checksum::Sha3_512),
    ]) {
        x = x.with_checksum(checksum);
    }
    x = x
        .with_byte_order(input.pick(&[ByteOrder::Little, ByteOrder::Big]))
        .with_location(input.pick(&[
            BlockLocation::Attachment,
            BlockLocation::EmbeddedBase64,
            BlockLocation::EmbeddedBase16,
        ]));
    match input.below(3) {
        0 => {}
        1 => x = x.with_block_alignment(input.pick(&[1, 8, 16, 4096])),
        _ => x = x.with_block_alignment(input.u16()),
    }
    match input.below(3) {
        0 => {}
        1 => x = x.with_max_inline_block_bytes(input.pick(&[16, 4096, 65_535])),
        _ => x = x.with_max_inline_block_bytes(input.u16()),
    }
    for creator in 0..2 {
        if input.flag() {
            let mut text = input.text();
            if draw == Draw::ForAFile && (text.is_empty() || !text.chars().all(xml_char)) {
                text = "a creator".to_owned();
            }
            x = match creator {
                0 => x.with_creator_application(text),
                _ => x.with_creator_os(text),
            };
        }
    }
    let layout = input.pick(&[
        FitsLayout::Derived,
        FitsLayout::PrimaryImage,
        FitsLayout::Extensions,
    ]);
    let padding = input.pick(&[FitsStringPadding::Eight, FitsStringPadding::Natural]);
    let sums = input.flag();
    if format == Format::Xisf || other {
        o.compression = x.compression;
        o.checksum = x.checksum;
        o.byte_order = x.byte_order;
        o.location = x.location;
        o.block_alignment = x.block_alignment;
        o.max_inline_block_bytes = x.max_inline_block_bytes;
        o.creator_application = x.creator_application;
        o.creator_os = x.creator_os;
    }
    if format == Format::Fits || other {
        o = o
            .with_fits_layout(layout)
            .with_fits_string_padding(padding)
            .with_fits_checksum(sums);
    }
    o
}

/// How many bytes [`write_options`] takes under [`Draw::Anything`] when each is zero: every
/// option at its default and no converter. A seed that states only its document starts with
/// this many zeros.
pub const DEFAULT_OPTIONS: usize = 19;

/// XML 1.0's `Char` production, which the creator statements must keep to.
#[cfg(feature = "write")]
fn xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}')
        || c >= '\u{10000}'
}

/// Each built-in sample converter, attached on a bit of the input, plain or `where_refused`
/// on the next; under [`Draw::Anything`] a caller's converter after them, one of the answers a
/// caller's `prepare` can give, a `map` of another input type among them.
#[cfg(feature = "write")]
fn sample_converters(input: &mut Input<'_>, draw: Draw, mut o: WriteOptions) -> WriteOptions {
    let built_in: [fn() -> SampleConverter; 3] = [
        SampleConverter::normalize,
        SampleConverter::physical_f32,
        SampleConverter::physical_f64,
    ];
    for make in built_in {
        if input.flag() {
            let converter = if input.flag() {
                make().where_refused()
            } else {
                make()
            };
            o = o.with_sample_converter(converter);
        }
    }
    if draw == Draw::Anything {
        let caller = match input.below(6) {
            0 => None,
            1 => Some(SampleConverter::new("decline", |_, _| {
                Conversion::decline("a fuzzed decline")
            })),
            2 => Some(SampleConverter::new("unchanged", |_, _| {
                Conversion::unchanged()
            })),
            3 => Some(SampleConverter::new("bytes", |_, _| {
                Conversion::map(|v: u8| v)
            })),
            4 => Some(SampleConverter::new("bounded", |image, _| {
                match image.sample_format() {
                    SampleFormat::U16 => Conversion::map(|v: u16| f32::from(v))
                        .with_bounds(SampleRange::new(0.0, 65_535.0).expect("a range")),
                    _ => Conversion::unchanged(),
                }
            })),
            _ => Some(SampleConverter::new("widen", |image, _| {
                match image.sample_format() {
                    SampleFormat::U8 => Conversion::map(|v: u8| u16::from(v)),
                    SampleFormat::I16 => Conversion::map(|v: i16| i32::from(v)),
                    _ => Conversion::unchanged(),
                }
            })),
        };
        if let Some(converter) = caller {
            o = o.with_sample_converter(converter);
        }
    }
    o
}

/// One edit a metadata converter drawn from the input makes.
#[cfg(feature = "write")]
#[derive(Clone)]
enum Edit {
    /// Push a keyword at document scope.
    DocumentKeyword(Keyword),
    /// Push a keyword under every image.
    ImageKeyword(Keyword),
    /// Push a property under every image.
    ImageProperty(Property),
    /// Pop the last keyword and property of every scope.
    Pop,
    /// Reverse every list.
    Reverse,
    /// State a range on every image.
    Bounds(Option<SampleRange>),
    /// Flip the first byte of every block.
    Blocks,
    /// Set every attribute of every image to drawn values.
    Attributes(Box<ImageSpec>),
    /// Add an image, which no converter may do.
    Grow,
    /// Change every image's sample format, which no converter may do either.
    Retype(SampleFormat),
}

/// Up to two metadata converters, each a list of edits interpreted from the input. Under
/// [`Draw::ForAFile`] none breaks its contract: no image is added and no geometry, sample format
/// or scaling changes.
#[cfg(feature = "write")]
fn metadata_converters(input: &mut Input<'_>, draw: Draw, mut o: WriteOptions) -> WriteOptions {
    for n in 0..input.below(3) {
        let mut edits = Vec::new();
        for _ in 0..1 + input.below(3) {
            let kinds = if draw == Draw::Anything { 10 } else { 8 };
            edits.push(match input.below(kinds) {
                0 => Edit::DocumentKeyword(keyword(input)),
                1 => Edit::ImageKeyword(keyword(input)),
                2 => Edit::ImageProperty(property(input)),
                3 => Edit::Pop,
                4 => Edit::Reverse,
                5 => Edit::Bounds(range(input)),
                6 => Edit::Blocks,
                7 => {
                    let mut spec = ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("one sample");
                    attributes(input, &mut spec);
                    Edit::Attributes(Box::new(spec))
                }
                8 => Edit::Grow,
                _ => Edit::Retype(input.pick(&FORMATS)),
            });
        }
        o = o.with_metadata_converter(format!("edits {n}"), move |d, _| apply(&edits, d));
    }
    o
}

/// A metadata converter's edits, in order.
#[cfg(feature = "write")]
fn apply(edits: &[Edit], d: &mut Document) {
    for edit in edits {
        match edit {
            Edit::DocumentKeyword(k) => d.keywords_mut().push(k.clone()),
            Edit::ImageKeyword(k) => {
                for image in d.images_mut() {
                    image.keywords_mut().push(k.clone());
                }
            }
            Edit::ImageProperty(p) => {
                for image in d.images_mut() {
                    image.properties_mut().push(p.clone());
                }
            }
            Edit::Pop => {
                d.keywords_mut().pop();
                d.properties_mut().pop();
                for image in d.images_mut() {
                    image.keywords_mut().pop();
                    image.properties_mut().pop();
                }
            }
            Edit::Reverse => {
                d.keywords_mut().reverse();
                d.properties_mut().reverse();
                for image in d.images_mut() {
                    image.keywords_mut().reverse();
                    image.properties_mut().reverse();
                }
            }
            Edit::Bounds(range) => {
                for image in d.images_mut() {
                    image.bounds = *range;
                }
            }
            Edit::Blocks => {
                let flip = |list: &mut Vec<Property>| {
                    for p in list {
                        if let Some(bytes) = p.value().as_bytes() {
                            let mut copy = bytes.as_slice().to_vec();
                            if let Some(first) = copy.first_mut() {
                                *first ^= 0xFF;
                            }
                            let new = BlockBytes::new(copy, bytes.dimensions(), bytes.byte_order());
                            *p = p.clone().with_bytes(new);
                        }
                    }
                };
                flip(d.properties_mut());
                for image in d.images_mut() {
                    flip(image.properties_mut());
                }
            }
            Edit::Attributes(from) => {
                for image in d.images_mut() {
                    image.bounds = from.bounds;
                    image.color_space = from.color_space;
                    image.pixel_storage = from.pixel_storage;
                    image.offset = from.offset;
                    image.orientation = from.orientation.clone();
                    image.image_type = from.image_type.clone();
                    image.id = from.id.clone();
                    image.uuid = from.uuid.clone();
                    image.cfa = from.cfa.clone();
                    image.resolution = from.resolution.clone();
                    image.display_function = from.display_function;
                }
            }
            Edit::Grow => d.push(ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("one sample")),
            Edit::Retype(format) => {
                for image in d.images_mut() {
                    if let Ok(retyped) = image.clone().with_sample_format(*format) {
                        *image = retyped;
                    }
                }
            }
        }
    }
}

// ------------------------------------------------------------------ the description

/// A range from two drawn floats, `None` where `SampleRange::new` refuses the pair.
#[cfg(feature = "write")]
pub fn range(input: &mut Input<'_>) -> Option<SampleRange> {
    let lo = input.f64();
    let hi = input.f64();
    SampleRange::new(lo, hi)
}

/// A keyword of each serialization, with text of any shape.
#[cfg(feature = "write")]
pub fn keyword(input: &mut Input<'_>) -> Keyword {
    let kind = input.below(3);
    let name = input.text();
    let value = input.text();
    let keyword = match kind {
        0 => Keyword::string(&name, &value),
        1 => Keyword::literal(&name, &value),
        _ => Keyword::commentary(&name, &value),
    };
    if input.flag() {
        keyword.with_comment(&input.text())
    } else {
        keyword
    }
}

/// The canonical type names, which a drawn name is one of half the time.
#[cfg(feature = "write")]
const TYPE_NAMES: [&str; 20] = [
    "String",
    "Int32",
    "UInt8",
    "Int128",
    "UInt128",
    "Float32",
    "Float64",
    "Boolean",
    "Complex64",
    "TimePoint",
    "UI8Vector",
    "I16Vector",
    "UI32Vector",
    "F32Vector",
    "F64Vector",
    "C64Vector",
    "UI8Matrix",
    "F64Matrix",
    "Int16",
    "UInt64",
];

/// A property: an identifier, a type, and a text value or the bytes of a block with its
/// dimensions and byte order, then a format and a comment.
#[cfg(feature = "write")]
pub fn property(input: &mut Input<'_>) -> Property {
    let id = input.text();
    let name = if input.flag() {
        input.text()
    } else {
        input.pick(&TYPE_NAMES).to_owned()
    };
    let property_type = PropertyType::classify(&name);
    let mut property = if input.flag() {
        let bytes = input.raw().to_vec();
        let dimensions = match input.below(4) {
            0 => BlockDimensions::Unspecified,
            1 => BlockDimensions::Vector {
                length: bytes.len() as u64,
            },
            2 => BlockDimensions::Vector {
                length: u64::from(input.u16()),
            },
            _ => BlockDimensions::Matrix {
                rows: u64::from(input.byte()),
                columns: u64::from(input.byte()),
            },
        };
        let order = input.pick(&[ByteOrder::Little, ByteOrder::Big]);
        Property::block(
            &id,
            property_type,
            BlockBytes::new(bytes, dimensions, order),
        )
    } else {
        Property::new(&id, property_type, &input.text())
    };
    if input.flag() {
        property = property.with_format(&input.text());
    }
    if input.flag() {
        property = property.with_comment(&input.text());
    }
    property
}

/// A display channel set of drawn floats.
#[cfg(feature = "write")]
fn channels(input: &mut Input<'_>) -> DisplayChannels {
    DisplayChannels {
        red_gray: input.f64(),
        green: input.f64(),
        blue: input.f64(),
        lightness: input.f64(),
    }
}

/// Each of the eleven attributes, stated or not on a bit, with text outside every grammar
/// reachable.
#[cfg(feature = "write")]
pub fn attributes(input: &mut Input<'_>, image: &mut ImageSpec) {
    let text = |input: &mut Input<'_>| Arc::<str>::from(input.text());
    if input.flag() {
        image.bounds = range(input);
    }
    if input.flag() {
        image.color_space =
            Some(input.pick(&[ColorSpace::Gray, ColorSpace::Rgb, ColorSpace::CieLab]));
    }
    if input.flag() {
        image.pixel_storage = Some(input.pick(&[PixelStorage::Planar, PixelStorage::Normal]));
    }
    if input.flag() {
        image.offset = Some(input.f64());
    }
    if input.flag() {
        image.orientation = Some(Orientation::classify(&input.text()));
    }
    if input.flag() {
        image.image_type = Some(ImageType::classify(&input.text()));
    }
    if input.flag() {
        image.id = Some(text(input));
    }
    if input.flag() {
        image.uuid = Some(text(input));
    }
    if input.flag() {
        let pattern = input.text();
        let (width, height) = (u32::from(input.byte()), u32::from(input.byte()));
        let cfa = Cfa::new(&pattern, width, height);
        image.cfa = Some(if input.flag() {
            cfa.with_name(&input.text())
        } else {
            cfa
        });
    }
    if input.flag() {
        let (h, v) = (input.f64(), input.f64());
        image.resolution = Some(Resolution::new(
            h,
            v,
            ResolutionUnit::classify(&input.text()),
        ));
    }
    if input.flag() {
        image.display_function = Some(
            DisplayFunction::default()
                .with_midtones(channels(input))
                .with_shadows(channels(input))
                .with_highlights(channels(input))
                .with_low_range(channels(input))
                .with_high_range(channels(input)),
        );
    }
}

/// An image of at most 16 × 16 × 4 samples of any format, its scaling pair of any bits where
/// `with_fits_scaling` takes it, its feed order, attributes, keywords and properties.
#[cfg(feature = "write")]
pub fn image(input: &mut Input<'_>) -> ImageSpec {
    let format = input.pick(&FORMATS);
    let width = 1 + input.below(16) as u32;
    let height = 1 + input.below(16) as u32;
    let channels = 1 + input.below(4) as u32;
    let mut image = ImageSpec::new(width, height, channels, format).expect("a small image");
    if input.flag() {
        let (bscale, bzero) = (input.f64(), input.f64());
        if let Ok(scaled) = image.clone().with_fits_scaling(bscale, bzero) {
            image = scaled;
        }
    }
    if input.flag() {
        image = image.with_feed_order(FeedOrder::RowInterleaved);
    }
    attributes(input, &mut image);
    for _ in 0..input.below(4) {
        image.keywords_mut().push(keyword(input));
    }
    for _ in 0..input.below(3) {
        image.properties_mut().push(property(input));
    }
    image
}

/// A document of up to three images, with document keywords and properties. No image at all is
/// the empty document, which the plan refuses.
#[cfg(feature = "write")]
pub fn document(input: &mut Input<'_>) -> Document {
    let mut document = Document::new();
    for _ in 0..input.below(4) {
        document.push(image(input));
    }
    for _ in 0..input.below(4) {
        document.keywords_mut().push(keyword(input));
    }
    for _ in 0..input.below(3) {
        document.properties_mut().push(property(input));
    }
    document
}

/// `count` samples of `format` from `bytes`, cycled, so every bit pattern of the type, a
/// float's NaN payloads and negative zero among them, is reachable. No bytes give zeros.
#[cfg(feature = "write")]
pub fn samples(format: SampleFormat, count: usize, bytes: &[u8]) -> Samples {
    let width = format.bytes() as usize;
    let at = |i: usize| -> [u8; 8] {
        let mut out = [0u8; 8];
        if !bytes.is_empty() {
            for (k, b) in out.iter_mut().take(width).enumerate() {
                *b = bytes[(i * width + k) % bytes.len()];
            }
        }
        out
    };
    let mut out = Samples::zeroed(format, count);
    match &mut out {
        Samples::U8(v) => v.iter_mut().enumerate().for_each(|(i, s)| *s = at(i)[0]),
        Samples::U16(v) => v
            .iter_mut()
            .enumerate()
            .for_each(|(i, s)| *s = u16::from_le_bytes(at(i)[..2].try_into().expect("two"))),
        Samples::U32(v) => v
            .iter_mut()
            .enumerate()
            .for_each(|(i, s)| *s = u32::from_le_bytes(at(i)[..4].try_into().expect("four"))),
        Samples::U64(v) => v
            .iter_mut()
            .enumerate()
            .for_each(|(i, s)| *s = u64::from_le_bytes(at(i))),
        Samples::I16(v) => v
            .iter_mut()
            .enumerate()
            .for_each(|(i, s)| *s = i16::from_le_bytes(at(i)[..2].try_into().expect("two"))),
        Samples::I32(v) => v
            .iter_mut()
            .enumerate()
            .for_each(|(i, s)| *s = i32::from_le_bytes(at(i)[..4].try_into().expect("four"))),
        Samples::I64(v) => v
            .iter_mut()
            .enumerate()
            .for_each(|(i, s)| *s = i64::from_le_bytes(at(i))),
        Samples::F32(v) => v.iter_mut().enumerate().for_each(|(i, s)| {
            *s = f32::from_bits(u32::from_le_bytes(at(i)[..4].try_into().expect("four")))
        }),
        Samples::F64(v) => v
            .iter_mut()
            .enumerate()
            .for_each(|(i, s)| *s = f64::from_bits(u64::from_le_bytes(at(i)))),
    }
    out
}

// ------------------------------------------------------------------ seeds

/// The inverse of [`Input`], for writing a seed by hand: each call appends what the decoder
/// call of the same name takes, so a seed reads as the sequence of choices it makes.
#[derive(Default)]
pub struct Seed(pub Vec<u8>);

impl Seed {
    pub fn new() -> Seed {
        Seed(Vec::new())
    }

    /// A choice: the value's index in its list.
    pub fn byte(mut self, b: u8) -> Seed {
        self.0.push(b);
        self
    }

    pub fn u16(mut self, v: u16) -> Seed {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn u32(mut self, v: u32) -> Seed {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }

    /// A length-prefixed run, as [`Input::raw`] takes it.
    pub fn raw(mut self, bytes: &[u8]) -> Seed {
        if bytes.len() < 255 {
            self.0.push(bytes.len() as u8);
        } else {
            self.0.push(255);
            self.0.extend_from_slice(
                &u16::try_from(bytes.len())
                    .expect("a u16 length")
                    .to_le_bytes(),
            );
        }
        self.0.extend_from_slice(bytes);
        self
    }

    pub fn text(self, text: &str) -> Seed {
        self.raw(text.as_bytes())
    }

    /// Bytes appended as they are.
    pub fn bytes(mut self, bytes: &[u8]) -> Seed {
        self.0.extend_from_slice(bytes);
        self
    }
}
