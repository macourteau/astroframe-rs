//! The cheap half of fuzzing: replay, on **stable**.
//!
//! `cargo-fuzz` needs a nightly toolchain for its sanitizer flags while this crate's floor is
//! stable 1.88, so the exploratory lane is pinned to nightly and is allowed to lag. Keeping
//! this half on stable is what makes that separation affordable — the seeds are fed through
//! the same public entry points by a plain loop, no nightly required, and a reintroduced
//! crash fails the build on every push.
//!
//! Two sources of seeds:
//!
//! 1. **Synthetic seeds built here**, so the lane asserts something from its first run rather
//!    than waiting for the fuzzer to find a crash. Seeds come from the fixture builders and
//!    never from real frames — a fuzz corpus is the easiest place for observatory coordinates
//!    to get committed by accident.
//! 2. **Every file under `fuzz/corpus/` and `fuzz/artifacts/`**, when present. Every crash the
//!    fuzzer finds is committed as a regression seed once fixed, and this is what replays it.
//!
//! **And it asserts the allocation bound, not merely that the call returns.** Half the seeds
//! here exist for allocation defects — a keyword reached through many references, a chain
//! shared across images, a primary header reported by many extensions — and a lane that only
//! checks for a panic asserts nothing about any of them. The seeds are small, so the bound
//! they clear is not the interesting part; what matters is that the *nightly* oracle's
//! arithmetic runs on every push, over the committed corpus, on stable. A seed grown by the
//! fuzzer into a real multiplication fails here as it would fail there.
//!
//! **Everything runs in one `#[test]`**, deliberately, for the reason `tests/header_alloc.rs`
//! gives: a `#[global_allocator]` counts the whole process and the harness runs `#[test]`s on
//! parallel threads, so a second test allocating anywhere lands in the counter this one just
//! reset.

// The reading API exists under `read`; without it this file compiles to nothing.
#![cfg(feature = "read")]

#[path = "common/alloc.rs"]
mod alloc;
mod common;

use astroframe::{DecodeOptions, EqualLengthSubblocks, Limits, Reader, Samples, Source};
use common::Hdu;
use common::xisf::{
    PropertyBlock, Stored, Unit, base64, le_u16, lz4, raw_unit, repeating_u16, shuffle, zlib,
    zstd_raw,
};
use std::io::Cursor;
use std::ops::ControlFlow;

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

/// `fuzz/src/lib.rs`'s `ALLOC_MULTIPLE`, kept in step by hand — the fuzz crate is not a
/// dependency of the test crate, the same seam `tests/header_alloc.rs` documents.
const ALLOC_MULTIPLE: usize = 32;

/// `fuzz/src/lib.rs`'s `bound()`: `ALLOC_MULTIPLE x input_length + xml_header_bytes`. The
/// header-cap term is there because a twenty-byte input may legitimately declare a header the
/// reader grows toward.
fn bound(input_len: usize) -> usize {
    ALLOC_MULTIPLE
        .saturating_mul(input_len)
        .saturating_add(limits().xml_header_bytes as usize)
}

/// `fuzz/src/lib.rs`'s `property_blocks_bound()`: the general bound plus three times the
/// `property_blocks_total_bytes` cap in force, which is what one reader's lifetime of fetches
/// may allocate.
fn property_blocks_bound(input_len: usize) -> usize {
    let total = usize::try_from(limits().property_blocks_total_bytes).unwrap_or(usize::MAX);
    bound(input_len).saturating_add(total.saturating_mul(3))
}

/// `fuzz/src/lib.rs`'s `accumulate_implied`, for the one lane that is allowed it:
/// `read_image()` allocates its destination on every call, so its bound carries the
/// geometry-implied size of every occurrence on top of the general one, each capped by the
/// decoded-output cap that refuses a larger destination before allocating it.
fn accumulate_implied(total: usize, width: u32, height: u32, channels: u32, bytes: u32) -> usize {
    let samples = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(u64::from(channels));
    let geometry_bytes = samples.saturating_mul(u64::from(bytes.max(4)));
    let occurrence = geometry_bytes.min(limits().decoded_output_bytes);
    total.saturating_add(usize::try_from(occurrence).unwrap_or(usize::MAX))
}

/// `fuzz/src/lib.rs`'s `assert_within`, with its message: a failure is a bug in the
/// allocation until someone names the buffer and shows otherwise.
fn assert_within(total: usize, bound: usize, target: &str, input_len: usize) {
    assert!(
        total <= bound,
        "{target}: allocated {total} bytes from a {input_len}-byte input, above the {bound} \
         byte bound. Presume this is a bug in the allocation, not a bad bound: name the \
         buffer that allocated and show why it is legitimate before touching ALLOC_MULTIPLE."
    );
}

/// The tightened caps every fuzz target constructs its `Reader` with. Kept identical to the
/// fuzz crate's `limits()` so a seed behaves the same in both.
fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.total_samples = 1 << 18;
    limits.decoded_output_bytes = 1 << 20;
    limits.zstd_window_bytes = 1 << 20;
    limits.property_block_bytes = 1 << 18;
    limits.property_blocks_total_bytes = 1 << 19;
    limits
}

/// The fuzz crate's `options()`: [`limits`], and the reading of an equal-length XISF subblock
/// the input's last byte picks.
fn options(data: &[u8]) -> DecodeOptions {
    let reading = match data.last() {
        Some(byte) if byte & 1 == 1 => EqualLengthSubblocks::TryDecompress,
        _ => EqualLengthSubblocks::Uncompressed,
    };
    DecodeOptions::from(limits()).with_equal_length_subblocks(reading)
}

/// A `Read` with no `Seek`, matching the `decode_sequential` target's source.
struct Forward<'a> {
    data: &'a [u8],
    at: usize,
}

impl std::io::Read for Forward<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = (self.data.len() - self.at).min(buf.len());
        buf[..n].copy_from_slice(&self.data[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// Drive one seed through every entry point the targets reach, one measured lane at a time.
///
/// The contract is that malformed input produces an `Err`, never a panic, a hang, or
/// unbounded allocation — so an error here is an outcome, not a failure. What each lane
/// asserts is that the call *returns* and that it stayed inside the bound its target asserts.
///
/// **One lane per target rather than one pass doing everything.** The lanes have different
/// bounds — `read_image()` sizes its own destination and is allowed the geometry-implied term
/// — and summing three lanes' allocation against the loosest of their three bounds is both
/// weaker than any of them and able to fail on a shape none of them would.
///
/// **Under both readings of an equal-length subblock**, not only the one the targets would pick
/// from the seed's last byte: a seed is a starting point for a mutator that flips that bit, so
/// both paths through its subblock walk are what it seeds.
fn replay(data: &[u8]) {
    let picked = options(data);
    let other = match picked.equal_length_subblocks {
        EqualLengthSubblocks::Uncompressed => EqualLengthSubblocks::TryDecompress,
        _ => EqualLengthSubblocks::Uncompressed,
    };
    for options in [picked, picked.with_equal_length_subblocks(other)] {
        header_lane(data, &options);
        decode_any_lane(data, &options);
        decode_alloc_lane(data, &options);
        decode_sequential_lane(data, &options);
        property_blocks_lane(data, &options);
    }
}

/// The prefix `fits_header` prepends to its input, byte for byte.
const FITS_PREFIX: &[u8] = b"SIMPLE  ";

/// The signature `xisf_header` prepends, and the length of the whole preamble it writes:
/// signature, declared header length, reserved.
const XISF_SIGNATURE: &[u8] = b"XISF0100";
const XISF_PREAMBLE: usize = 16;

/// What `fits_header` and `xisf_header` actually hand to the parser: their own prefix, then
/// the corpus file.
///
/// Both targets prepend the format's signature so the fuzzer spends its budget on card and
/// XML parsing rather than on rediscovering a signature `decode_any` already explores. Their
/// corpora therefore hold what the target adds *to*: a seed carrying the signature itself is
/// parsed doubled — the FITS card grid shifted eight bytes out of alignment for the whole
/// file, the XISF header region opening with a second literal signature so the XML parse
/// fails at byte zero. [`seed_the_fuzz_corpus`] strips the prefix on the way in, and these
/// put it back so the replay lane sees the bytes the fuzz target sees.
///
/// The sibling case is `xisf_block`, whose corpus is raw units although its target takes a
/// tuple; that mismatch is deliberate and is reasoned about where the seeds are written.
fn wrap_as_fits_header(seed: &[u8]) -> Vec<u8> {
    let mut input = Vec::with_capacity(seed.len() + FITS_PREFIX.len());
    input.extend_from_slice(FITS_PREFIX);
    input.extend_from_slice(seed);
    input
}

/// See [`wrap_as_fits_header`].
fn wrap_as_xisf_header(seed: &[u8]) -> Vec<u8> {
    let mut input = Vec::with_capacity(seed.len() + XISF_PREAMBLE);
    input.extend_from_slice(XISF_SIGNATURE);
    input.extend_from_slice(&(seed.len() as u32).to_le_bytes());
    input.extend_from_slice(&[0u8; 4]);
    input.extend_from_slice(seed);
    input
}

/// The inverse of [`wrap_as_fits_header`], and a no-op on a seed that never carried the
/// prefix — the degenerate inputs are seeded as they are.
fn strip_fits_header(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(FITS_PREFIX).unwrap_or(bytes)
}

/// The inverse of [`wrap_as_xisf_header`], which drops any data unit along with the preamble.
///
/// The target declares a header length covering its whole input, so a block beyond the XML
/// would be declared as part of the header rather than as the block it is. Keeping the header
/// region alone is what makes the wrap exact: `xisf_header` rebuilds the same unit the seed
/// described, header-only, which is the whole of what that target parses.
fn strip_xisf_header(bytes: &[u8]) -> &[u8] {
    let Some(rest) = bytes.strip_prefix(XISF_SIGNATURE) else {
        return bytes;
    };
    let Some(declared) = rest.get(..4) else {
        return bytes;
    };
    let declared = u32::from_le_bytes(declared.try_into().expect("a four-byte slice")) as usize;
    let region = &bytes[XISF_PREAMBLE.min(bytes.len())..];
    &region[..declared.min(region.len())]
}

/// `fits_header` / `xisf_header`: the walk with no pixel read at all, which is where every
/// header-multiplication seed here does its work and the cheapest place to catch one.
fn header_lane(data: &[u8], options: &DecodeOptions) {
    alloc::reset();
    if let Ok(mut reader) = options.seekable(Cursor::new(data)) {
        let mut advances = 0;
        while advances < 1024 {
            match reader.next_image() {
                Ok(true) => advances += 1,
                Ok(false) | Err(_) => break,
            }
            let _ = reader.current_header();
        }
    }
    assert_within(
        alloc::total(),
        bound(data.len()),
        "walk_headers",
        data.len(),
    );
}

/// `decode_any` and `xisf_block`: a seekable source read into an `f32` destination the caller
/// sizes from the parsed header and holds across images, and as native samples the way
/// `xisf_block` reads them — into one held `Samples` where the image matches it, and through
/// the chunk cursor where it does not.
fn decode_any_lane(data: &[u8], options: &DecodeOptions) {
    alloc::reset();
    if let Ok(mut reader) = options.seekable(Cursor::new(data)) {
        let mut dst: Vec<f32> = Vec::new();
        let mut samples: Option<Samples> = None;
        let mut advances = 0;
        while matches!(reader.next_image(), Ok(true)) && advances < 256 {
            advances += 1;
            let Ok(h) = reader.current_header() else {
                break;
            };
            if let (Some(w), Some(ht), Some(c)) = (h.width(), h.height(), h.channels()) {
                let len = (w as u64 * ht as u64 * c as u64).min(1 << 18) as usize;
                dst.clear();
                dst.resize(len, 0.0);
                let _ = reader.read_image_into(&mut dst);
                if let Some(f) = h.sample_format() {
                    let held = samples.get_or_insert_with(|| Samples::zeroed(f, len));
                    if held.format() == f && held.len() == len {
                        let _ = reader.read_samples_into(held);
                    } else {
                        let _ = reader.for_each_chunk(|_| ControlFlow::Continue(()));
                    }
                }
            }
        }
    }
    assert_within(alloc::total(), bound(data.len()), "decode_any", data.len());
}

/// `decode_alloc`: the allocating `read_image()`, whose bound carries the geometry-implied
/// size the declared-versus-stored gap can produce.
fn decode_alloc_lane(data: &[u8], options: &DecodeOptions) {
    alloc::reset();
    let mut implied = 0usize;
    if let Ok(mut reader) = options.seekable(Cursor::new(data)) {
        let mut advances = 0;
        while matches!(reader.next_image(), Ok(true)) && advances < 256 {
            advances += 1;
            if let Ok(h) = reader.current_header()
                && let (Some(w), Some(ht), Some(c), Some(f)) =
                    (h.width(), h.height(), h.channels(), h.sample_format())
            {
                implied = accumulate_implied(implied, w, ht, c, f.bytes());
            }
            let _ = reader.read_image();
        }
    }
    assert_within(
        alloc::total(),
        bound(data.len()).saturating_add(implied),
        "decode_alloc",
        data.len(),
    );
}

/// `decode_sequential`: the forward-only source, whose read-and-discard skipping and
/// no-known-length size checks no other target reaches.
fn decode_sequential_lane(data: &[u8], options: &DecodeOptions) {
    alloc::reset();
    if let Ok(mut reader) = options.sequential(Forward { data, at: 0 }) {
        let mut dst: Vec<f32> = Vec::new();
        let mut advances = 0;
        while matches!(reader.next_image(), Ok(true)) && advances < 256 {
            advances += 1;
            let Ok(h) = reader.current_header() else {
                break;
            };
            if let (Some(w), Some(ht), Some(c)) = (h.width(), h.height(), h.channels()) {
                let len = (w as u64 * ht as u64 * c as u64).min(1 << 18) as usize;
                dst.clear();
                dst.resize(len, 0.0);
                let _ = reader.read_image_into(&mut dst);
            }
        }
    }
    assert_within(
        alloc::total(),
        bound(data.len()),
        "decode_sequential",
        data.len(),
    );
}

/// `fuzz/src/lib.rs`'s `fetch_every_block`: every `Block` value each header reports, in
/// document order, each occurrence fetched. Returns how many fetches succeeded, so a property
/// seed can be shown to reach the fetch rather than being turned away before it.
fn fetch_every_block<S: Source>(reader: &mut Reader<S>) -> usize {
    let mut fetched = 0;
    while matches!(reader.next_image(), Ok(true)) {
        let Ok(header) = reader.current_header() else {
            break;
        };
        for property in header.properties().iter() {
            if let Some(block) = property.value().as_block()
                && reader.read_property_block(block).is_ok()
            {
                fetched += 1;
            }
        }
    }
    fetched
}

/// `xisf_property_blocks`, criterion *Fuzzing* of the property-blocks design: the fetch through
/// a seekable and then a forward-only source, each reader measured on its own against the
/// general bound plus three times the total cap.
/// Returns the successful fetches of the seekable walk.
fn property_blocks_lane(data: &[u8], options: &DecodeOptions) -> usize {
    alloc::reset();
    let mut fetched = 0;
    if let Ok(mut reader) = options.seekable(Cursor::new(data)) {
        fetched = fetch_every_block(&mut reader);
    }
    assert_within(
        alloc::total(),
        property_blocks_bound(data.len()),
        "xisf_property_blocks (seekable)",
        data.len(),
    );

    alloc::reset();
    if let Ok(mut reader) = options.sequential(Forward { data, at: 0 }) {
        fetch_every_block(&mut reader);
    }
    assert_within(
        alloc::total(),
        property_blocks_bound(data.len()),
        "xisf_property_blocks (forward-only)",
        data.len(),
    );
    fetched
}

/// Seeds built here rather than committed, so no opaque blob enters the repository and no
/// real frame can leak into the corpus.
fn synthetic_seeds() -> Vec<(String, Vec<u8>)> {
    let mut seeds: Vec<(String, Vec<u8>)> = Vec::new();

    let levels: Vec<i16> = (0u16..64).map(|l| (l as i32 - 32768) as i16).collect();
    seeds.push((
        "fits/unsigned16".into(),
        common::file(&[Hdu::primary()
            .image_2d(16, 8, 8)
            .unsigned_convention(16)
            .data_i16(&levels)]),
    ));
    seeds.push((
        "fits/naxis0-primary".into(),
        common::file(&[Hdu::primary().card("BITPIX", "8").card("NAXIS", "0")]),
    ));
    seeds.push((
        "fits/nonconforming".into(),
        common::file(&[Hdu::nonconforming_primary()]),
    ));
    // The data-unit extent that ends past `u64` — `Malformed` on the second advance, and an
    // `attempt to add with overflow` panic before `consume_current` used `checked_add`.
    //
    // Seeded even though the fuzzer cannot rediscover it: the trigger is one specific 19-digit
    // decimal constant, and no mutation of a neighbouring value reaches it. What the seed buys
    // is the *shape* — a declined position followed by a second advance over an enormous
    // declared extent — which a mutator can vary in the digits it does reach. The assertion
    // that actually holds the fix is
    // `fits_declines::a_data_unit_whose_extent_ends_past_u64_is_malformed_on_the_next_advance`.
    seeds.push((
        "fits/data-unit-extent-past-u64".into(),
        common::file(&[Hdu::primary()
            .card("BITPIX", "16")
            .card("NAXIS", "1")
            .card("NAXIS1", "9223372036854774368")]),
    ));

    let data = repeating_u16(64);
    seeds.push((
        "xisf/uncompressed".into(),
        Unit::new().image_u16(8, 8, 1, &data).build(),
    ));
    // **A block split into subblocks**, which no other seed carries. §10.6 restarts the codec
    // at every boundary, so the whole per-subblock cost — the input window and the codec state
    // both — runs a number of times bounded by `Subblock count` rather than by the input, and a
    // mutator that never assembles a `subblocks` attribute never reaches that loop at all.
    // Eight is small on purpose: what the seed buys is the shape, a `c,u` pair list agreeing
    // with the stored bytes behind it, and the count is the part a mutator can raise.
    let (subblocked, list) = {
        let raw = le_u16(&repeating_u16(64));
        let mut stored = Vec::new();
        let mut list = Vec::new();
        for chunk in raw.chunks(raw.len() / 8) {
            let c = zlib(chunk);
            list.push(format!("{},{}", c.len(), chunk.len()));
            stored.extend_from_slice(&c);
        }
        (stored, list.join(":"))
    };
    seeds.push((
        "xisf/subblocked-zlib".into(),
        Unit::new()
            .attached(
                &format!(
                    r#"<Image geometry="8:8:1" sampleFormat="UInt16" compression="zlib:128" subblocks="{list}" {{loc}}/>"#
                ),
                subblocked,
            )
            .build(),
    ));
    // **Uncompressed subblocks among compressed ones** (§10.6.1), the shape whose two readings
    // diverge: copied under the default, attempted and fallen back on under `TryDecompress`,
    // which also holds each one whole. Every other pair is stored at its own length.
    let (alternating, list) = {
        let raw = le_u16(&repeating_u16(64));
        let mut stored = Vec::new();
        let mut list = Vec::new();
        for (i, chunk) in raw.chunks(raw.len() / 8).enumerate() {
            let c = if i % 2 == 0 {
                chunk.to_vec()
            } else {
                zlib(chunk)
            };
            list.push(format!("{},{}", c.len(), chunk.len()));
            stored.extend_from_slice(&c);
        }
        (stored, list.join(":"))
    };
    seeds.push((
        "xisf/uncompressed-subblocks".into(),
        Unit::new()
            .attached(
                &format!(
                    r#"<Image geometry="8:8:1" sampleFormat="UInt16" compression="zlib:128" subblocks="{list}" {{loc}}/>"#
                ),
                alternating,
            )
            .build(),
    ));
    // **An equal-length pair that is a zstd frame header**, declaring a window above the cap:
    // sixteen bytes of data under the default and a `LimitExceeded` attempt under
    // `TryDecompress`, beside a raw-block frame longer than its data.
    let (window, list) = {
        let raw = le_u16(&repeating_u16(64));
        let mut stored = vec![0x28, 0xb5, 0x2f, 0xfd, 0x00, 20 << 3];
        stored.resize(16, 0x5a);
        let tail = zstd_raw(&raw[16..]);
        let list = format!("16,16:{},{}", tail.len(), raw.len() - 16);
        stored.extend_from_slice(&tail);
        (stored, list)
    };
    seeds.push((
        "xisf/equal-length-zstd-window".into(),
        Unit::new()
            .attached(
                &format!(
                    r#"<Image geometry="8:8:1" sampleFormat="UInt16" compression="zstd:128" subblocks="{list}" {{loc}}/>"#
                ),
                window,
            )
            .build(),
    ));
    // **A second subblock's zstd frame declaring a window exactly at the shipped 8 MiB cap**,
    // which the fuzzer found. Inside the cap, so it is honoured, and on its own it fills the
    // bound's whole header-cap term. It takes two frames: `ruzstd` grows a fresh decoder's
    // window as output arrives, but resetting the decoder for a later frame — which the
    // subblock walk does, reusing one decoder — reserves the declared window outright. Not
    // single-segment, so the window is the declared one rather than the content size; `0x68`
    // is exponent 13, mantissa 0 — 2^(10+13) bytes.
    let (at_cap, list) = {
        let raw = le_u16(&repeating_u16(64));
        let head = zstd_raw(&raw[..64]);
        let mut tail = vec![0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x68];
        let block_header: u32 = (64 << 3) | 1; // last block, Raw_Block
        tail.extend_from_slice(&block_header.to_le_bytes()[..3]);
        tail.extend_from_slice(&raw[64..]);
        let list = format!("{},64:{},64", head.len(), tail.len());
        let mut stored = head;
        stored.extend_from_slice(&tail);
        (stored, list)
    };
    seeds.push((
        "xisf/zstd-window-at-default-cap".into(),
        Unit::new()
            .attached(
                &format!(
                    r#"<Image geometry="8:8:1" sampleFormat="UInt16" compression="zstd:128" subblocks="{list}" {{loc}}/>"#
                ),
                at_cap,
            )
            .build(),
    ));
    seeds.push((
        "xisf/header-only".into(),
        Unit::new().image_u16(8, 8, 1, &data).build_header_only(),
    ));
    seeds.push((
        "xisf/no-image".into(),
        Unit::new().xml("<Metadata/>").build(),
    ));
    seeds.push((
        "xisf/short-preamble".into(),
        raw_unit(b"XISF0100", 0, "", &[]),
    ));
    seeds.push((
        "xisf/bad-signature".into(),
        raw_unit(
            b"XISF0200",
            65,
            "<?xml version=\"1.0\"?><xisf version=\"1.0\"/>",
            &[],
        ),
    ));

    // **The multiplication shapes**, small. Every allocation defect this crate has had was of
    // one form — header text multiplied by a count bounded by a cap rather than by the input —
    // and all four were built by hand from reading the code,
    // while 52 million fuzzed cases found none. They need structure a mutator reaches slowly:
    // a `uid`, a matching `ref`, and then many references. Seeded at a small count, the
    // mutator can raise the count; unseeded it never assembles the shape at all.
    let big = "v".repeat(512);
    seeds.push((
        "xisf/keyword-by-many-references".into(),
        Unit::new()
            .xml(&format!(
                r#"<FITSKeyword uid="k" name="N" value="{big}" comment=""/><Image geometry="1:1:1" sampleFormat="UInt16" location="embedded"><Data encoding="base64">AAA=</Data>{}</Image>"#,
                r#"<Reference ref="k"/>"#.repeat(24)
            ))
            .build(),
    ));
    seeds.push((
        "xisf/image-by-many-references".into(),
        Unit::new()
            .xml(&format!(
                r#"<Image uid="im" id="{big}" geometry="1:1:1" sampleFormat="UInt16" location="embedded"><Data encoding="base64">AAA=</Data></Image>{}"#,
                r#"<Reference ref="im"/>"#.repeat(24)
            ))
            .build(),
    ));
    // **The same image, declaring more samples than the total-samples cap admits.** The
    // library reports each occurrence's geometry and refuses each read at the cap before a
    // pixel buffer exists, so what multiplies here is the *harness's* destination: sized from
    // the header and clamped to the cap, it is 1 MiB of `f32` per occurrence. The fuzzer
    // reached this from the seed above — nine occurrences, 9.5 MB against an 8.4 MB bound,
    // of which the library's share was 90 kB — so the targets hold one destination across
    // images, as a caller decoding a sequence does.
    seeds.push((
        "xisf/over-cap-image-by-many-references".into(),
        Unit::new()
            .xml(&format!(
                r#"<Image uid="im" geometry="512:1024:1" sampleFormat="UInt16" location="embedded"><Data encoding="base64">AAA=</Data></Image>{}"#,
                r#"<Reference ref="im"/>"#.repeat(24)
            ))
            .build(),
    ));
    // **A compressed image inside the caps, read once per occurrence.** Every read decodes
    // legitimately, so whatever a read builds for itself — the codec state and the buffers
    // around it — is built once per occurrence, a count `Images per source` bounds rather than
    // the input. The subject is the repetition, so the occurrences are one image repeated. On
    // `decode_alloc` each occurrence also returns its own `Image`, which is what that target's
    // per-occurrence term exists for.
    //
    // 157 × 157 is the smallest side at which the 256 returned images outgrow a single 16 MiB
    // ceiling over the run, so the seed still fails the oracle that summed the term that way —
    // 25 626 805 bytes against 25 346 944. The rebuilt-per-read working set fails `decode_any`
    // at any size, its inflate state being a fixed 43 KB a read. Larger sides cost the fuzzer
    // throughput for nothing: 512 × 512 took 1.9 s an execution.
    seeds.push((
        "xisf/compressed-image-by-many-references".into(),
        Unit::new()
            .attached(
                r#"<Image uid="im" geometry="157:157:1" sampleFormat="UInt16" compression="zlib:49298" {loc}/>"#,
                zlib(&vec![0u8; 157 * 157 * 2]),
            )
            .xml(&r#"<Reference ref="im"/>"#.repeat(255))
            .build(),
    ));
    // **An image inside the caps whose read is refused, repeated.** `read_image()` sizes its
    // destination from the validated geometry — 2¹⁸ samples, 1 MiB of `f32` — before the
    // decode finds that the embedded block holds two bytes where the geometry implies 524 288,
    // so every occurrence allocates its destination and returns none. The fuzzer reached it from
    // `xisf/over-cap-image-by-many-references` in under a minute: 25 271 586 bytes from 747,
    // against a bound that summed the occurrences under one 16 MiB ceiling.
    seeds.push((
        "xisf/refused-image-by-many-references".into(),
        Unit::new()
            .xml(&format!(
                r#"<Image uid="im" geometry="256:1024:1" sampleFormat="UInt16" location="embedded"><Data encoding="base64">AAA=</Data></Image>{}"#,
                r#"<Reference ref="im"/>"#.repeat(24)
            ))
            .build(),
    ));
    // **Distinct images alternating between two eight-byte sample formats**, each declaring
    // more samples than the cap admits. A native destination is typed by format, so a harness
    // holding one across images still built a fresh 2 MiB one per image here: 16.9 MB from
    // 1068 bytes. The images are distinct because the subject is the change of format, which
    // repeating one image never makes.
    seeds.push((
        "xisf/distinct-images-alternating-sample-format".into(),
        Unit::new()
            .xml(
                &(0..8)
                    .map(|i| {
                        let format = if i % 2 == 0 { "Float64" } else { "UInt64" };
                        format!(
                            r#"<Image geometry="5:1999999999:1" sampleFormat="{format}" location="embedded"><Data encoding="base64">AAA=</Data></Image>"#
                        )
                    })
                    .collect::<String>(),
            )
            .build(),
    ));
    seeds.push((
        "xisf/root-metadata-and-images".into(),
        Unit::new()
            .xml(&format!(
                r#"<Metadata><Property id="X" type="String" value="{big}"/></Metadata>{}"#,
                r#"<Image geometry="1:1:1" sampleFormat="UInt16" location="embedded"><Data encoding="base64">AAA=</Data><Property id="own" type="String" value="o"/></Image>"#.repeat(8)
            ))
            .build(),
    ));
    seeds.push((
        "xisf/continue-chain".into(),
        Unit::new()
            .xml(&format!(
                r#"<Image geometry="1:1:1" sampleFormat="UInt16" location="embedded"><Data encoding="base64">AAA=</Data><FITSKeyword name="LONGSTR" value="'aaaa&amp;'" comment=""/>{}</Image>"#,
                r#"<FITSKeyword name="CONTINUE" value="'aaaa&amp;'" comment=""/>"#.repeat(24)
            ))
            .build(),
    ));

    // **The two-multiplier shapes**, small. The four above each grow one count; these are
    // products of two, which is what every instance of the class has actually been, and 28.5
    // million executions found neither. Both need structure a mutator cannot assemble from
    // nothing — several distinct images agreeing on the same `ref`, or a primary header
    // followed by well-formed extension headers on block boundaries — so they are seeded with
    // both counts small and the mutator left to raise either.
    // The images carry a keyword of their own, which is what makes them **distinct**. Eight
    // repetitions of one image is the shape a memo hits however it is keyed, so the seed as
    // repetition seeded the mutator *away* from the defect: keyed on the whole image's record
    // sequence, the assembly was shared across identical images and rebuilt per image the
    // moment one keyword differed — 982x the input at 256 images, and nothing at all at 8
    // identical ones.
    let images: String = (0..8)
        .map(|i| {
            format!(
                r#"<Image geometry="1:1:1" sampleFormat="UInt16" location="embedded"><Data encoding="base64">AAA=</Data><FITSKeyword name="U{i:05}" value="1" comment=""/><Reference ref="k0"/><Reference ref="k1"/></Image>"#
            )
        })
        .collect();
    seeds.push((
        "xisf/shared-continue-chain-across-images".into(),
        Unit::new()
            .xml(&format!(
                r#"<FITSKeyword uid="k0" name="LONGSTR" value="'{big}&amp;'" comment=""/><FITSKeyword uid="k1" name="CONTINUE" value="'{big}'" comment=""/>{images}"#
            ))
            .build(),
    ));
    {
        let mut primary = Hdu::primary().card("BITPIX", "8").card("NAXIS", "0");
        for i in 0..24 {
            primary = primary.commentary("HISTORY", &format!("card {i:06}"));
        }
        let mut hdus = vec![primary];
        for _ in 0..8 {
            hdus.push(
                Hdu::extension("IMAGE")
                    .card("BITPIX", "8")
                    .card("NAXIS", "2")
                    .card("NAXIS1", "0")
                    .card("NAXIS2", "1")
                    .card("PCOUNT", "0")
                    .card("GCOUNT", "1"),
            );
        }
        seeds.push((
            "fits/primary-cards-and-extensions".into(),
            common::file(&hdus),
        ));
    }
    {
        // The other FITS product: an inherited `ROWORDER` whose value a `CONTINUE` chain
        // assembles, applied by every extension. The continuation cards are raw because a
        // conforming `CONTINUE` record carries no value indicator.
        let text = "A".repeat(60);
        let mut primary = Hdu::primary()
            .card("BITPIX", "8")
            .card("NAXIS", "0")
            .card("ROWORDER", &format!("'{text}&'"));
        for _ in 0..8 {
            primary = primary.raw(format!("CONTINUE  '{text}&'").as_bytes());
        }
        primary = primary.raw(b"CONTINUE  'z'");
        let mut hdus = vec![primary];
        for _ in 0..8 {
            hdus.push(
                Hdu::extension("IMAGE")
                    .card("BITPIX", "8")
                    .card("NAXIS", "2")
                    .card("NAXIS1", "0")
                    .card("NAXIS2", "1")
                    .card("PCOUNT", "0")
                    .card("GCOUNT", "1")
                    .card("INHERIT", "T"),
            );
        }
        seeds.push(("fits/inherited-roworder-chain".into(), common::file(&hdus)));
    }
    // Three files a copy reaches, for `copy_lenient`, whose oracle needs positions the reader
    // accepts: the decline-shaped seeds above give it nothing to copy. Every keyword form a
    // conforming header holds; the records of the rules `Conformance` moves, beside a float
    // extension; an image-holding primary whose scaled extension asks for `INHERIT`.
    seeds.push((
        "fits/copy-every-form".into(),
        common::file(&[Hdu::primary()
            .image_2d(16, 2, 2)
            .unsigned_convention(16)
            .card("OBJECT", "'M31     '")
            .card_with_comment("EXPTIME", "300.0", "[s] exposure")
            .raw(b"BARE    = 1/tight")
            .card("OBJECT", "'M31'")
            .raw(
                b"LONG    = 'abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmno&'",
            )
            .raw(b"CONTINUE  'pqrstuvwxyz' / the long one")
            .raw(b"HIERARCH ESO DET CHIP = 'CCD-1' / the chip")
            .commentary("HISTORY", "calibrated")
            .raw(b"        blank-name commentary")
            .card("CHECKSUM", "'0000000000000000'")
            .data_i16(&[-32768, -1, 0, 32767])]),
    ));
    seeds.push((
        "fits/copy-lenient-rules".into(),
        common::file(&[
            Hdu::primary()
                .image_2d(16, 2, 1)
                .raw(b"NAXIS01 =                    1")
                .raw(b"GROUPS  =                    F")
                .raw(b"TFORM1  = 'J       '")
                .raw(b"OBJECT  =                   42")
                .raw(b"OBJECT  = M31")
                .raw(b"a  b    =                    1")
                .raw(b"PLAIN   =                    1")
                .raw(b"CONTINUE  plain")
                .data_i16(&[1, -2]),
            Hdu::extension("IMAGE")
                .image_2d(-32, 2, 1)
                .card("PCOUNT", "0")
                .card("GCOUNT", "1")
                .card("BLANK", "5")
                .data_f32(&[1.5, -0.0]),
        ]),
    ));
    // The two shapes `copy_lenient` found, as `tests/fits_copy.rs` builds them: a name the
    // name field holds beside a comment its `HIERARCH` record does not, and a later `BLANK` the
    // reader does not consult.
    seeds.push((
        "fits/copy-name-field-comment".into(),
        common::file(&[Hdu::primary()
            .image_2d(8, 1, 1)
            .raw(
                format!(
                    "ET CHIP = /CCD-1' / the chip{}HISTORY calibr",
                    " ".repeat(38)
                )
                .as_bytes(),
            )
            .data_u8(&[7])]),
    ));
    seeds.push((
        "fits/copy-later-blank".into(),
        common::file(&[Hdu::primary()
            .image_2d(16, 2, 1)
            .card("BLANK", "5")
            .raw(b"BLANK   =                    5                        *")
            .data_i16(&[1, -2])]),
    ));
    seeds.push((
        "fits/copy-inherit-behind-an-image".into(),
        common::file(&[
            Hdu::primary().image_2d(8, 2, 1).data_u8(&[1, 2]),
            Hdu::extension("IMAGE")
                .image_2d(16, 2, 1)
                .card("PCOUNT", "0")
                .card("GCOUNT", "1")
                .card("INHERIT", "T")
                .card("BSCALE", "2.0")
                .card("BZERO", "10.0")
                .data_i16(&[3, -4]),
        ]),
    ));

    // Two XISF units a copy reaches, for `copy_lenient`: every keyword form, property scope
    // and image attribute this version's XISF writer writes; and the rules `Conformance` moves,
    // beside a string ending in a blank a `CONTINUE` chain kept and a property whose value sits
    // at a URL.
    seeds.push((
        "xisf/copy-every-form".into(),
        Unit::new()
            .xml(concat!(
                r#"<Metadata><Property id="XISF:CreationTime" type="TimePoint" value="2026-01-01T00:00:00Z"/>"#,
                r#"<Property id="XISF:Title" type="String">T</Property></Metadata>"#
            ))
            .attached_blocks(
                concat!(
                    r#"<Image geometry="2:2:3" sampleFormat="UInt16" bounds="0:1000" colorSpace="RGB" imageType="Light" offset="-0" orientation="90;flip" id="frame" uuid="0f8fad5b-d9cb-469f-a165-70867728950e" {loc}>"#,
                    r#"<FITSKeyword name="OBJECT" value="'O''Brien'" comment="the target"/>"#,
                    r#"<FITSKeyword name="EXPTIME" value="300.0" comment=""/>"#,
                    r#"<FITSKeyword name="HISTORY" value="" comment="calibrated"/>"#,
                    r#"<Property id="Instrument:Camera:Name" type="String">cam&#9;1</Property>"#,
                    r#"<Property id="Instrument:ExposureTime" type="Float32" value="300" format="%.1f" comment="s"/>"#,
                    r#"<ColorFilterArray pattern="RGGB" width="2" height="2" name="Bayer"/>"#,
                    r#"<Resolution horizontal="300" vertical="300" unit="cm"/>"#,
                    r#"<DisplayFunction m="0.25:0.5:0.125:1" s="0:0:0:0" h="1:1:1:1" l="0:0:0:0" r="1:1:1:1"/>"#,
                    r#"</Image>"#,
                    r#"<Image geometry="2:1:1" sampleFormat="Float32" bounds="0:1" {loc1}/>"#
                ),
                vec![le_u16(&(0..12).collect::<Vec<u16>>()), vec![0, 0, 0, 0, 0, 0, 128, 63]],
            )
            .build(),
    ));
    // The second also holds the block-valued rows: a block in each location, big-endian ones of
    // one and of two bytes, a matrix and a compressed one, and the block rows `Conformance`
    // moves (a `String` block that is not UTF-8 or holds 0x00, a zero-length one, one under a
    // scalar type, one under a type the specification does not define), beside a block in
    // `Metadata`.
    let packed = zlib(&shuffle(&(0u8..32).collect::<Vec<u8>>(), 2));
    let blocks = [
        PropertyBlock::new(
            r#"id="Pipeline:Big" type="UI16Vector" length="3" byteOrder="big""#,
            &[0, 1, 0, 2, 0, 3],
            Stored::Attachment,
        ),
        PropertyBlock::new(
            r#"id="Pipeline:Bytes" type="UI8Vector" length="3" byteOrder="big""#,
            &[9, 8, 7],
            Stored::InlineBase64,
        ),
        PropertyBlock::new(
            r#"id="Pipeline:Matrix" type="UI8Matrix" rows="2" columns="2""#,
            &[1, 2, 3, 4],
            Stored::EmbeddedHex,
        ),
        PropertyBlock::new(
            r#"id="Pipeline:Packed" type="UI16Vector" length="16" compression="zlib+sh:32:2""#,
            &packed,
            Stored::Attachment,
        ),
        PropertyBlock::new(
            r#"id="Pipeline:Latin" type="String""#,
            &[0x63, 0xe9],
            Stored::InlineHex,
        ),
        PropertyBlock::new(
            r#"id="Pipeline:Nul" type="String""#,
            &[0x61, 0, 0x62],
            Stored::EmbeddedBase64,
        ),
        PropertyBlock::new(
            r#"id="Pipeline:Empty" type="String""#,
            &[],
            Stored::InlineBase64,
        ),
        PropertyBlock::new(
            r#"id="Pipeline:Scalar" type="Float64""#,
            &1.5f64.to_le_bytes(),
            Stored::Attachment,
        ),
        PropertyBlock::new(
            r#"id="Pipeline:Custom" type="Custom" rows="1" columns="3""#,
            &[5, 6, 7],
            Stored::InlineBase64,
        ),
    ];
    // Text the reader accepted from a header that is not well-formed XML: U+0001 in a property
    // identifier and in a keyword value, each item left out whole, and in a keyword's and a
    // property's comment, each comment left out alone, beside a clean keyword and property
    // that reread as stated.
    seeds.push((
        "xisf/copy-non-char-identifier".into(),
        Unit::new()
            .attached(
                concat!(
                    r#"<Image geometry="2:1:1" sampleFormat="UInt8" {loc}>"#,
                    "<Property id=\"Instrument:Camera\u{1}Name\" type=\"String\">cam</Property>",
                    r#"<Property id="Instrument:Camera:Gain" type="Float32" value="1.5"/>"#,
                    "<Property id=\"Instrument:Filter\" type=\"String\" comment=\"lum\u{1}\">L</Property>",
                    "<FITSKeyword name=\"OBJECT\" value=\"'M\u{1}31'\" comment=\"target\"/>",
                    r#"<FITSKeyword name="EXPTIME" value="300" comment="s"/>"#,
                    "<FITSKeyword name=\"FILTER\" value=\"'L'\" comment=\"lum\u{1}\"/>",
                    r#"</Image>"#
                ),
                vec![1, 2],
            )
            .build(),
    ));
    // The same text in an image attribute, the image `id`: the plan is refused, `TargetFormat`,
    // and nothing is written.
    seeds.push((
        "xisf/copy-non-char-attribute".into(),
        Unit::new()
            .attached(
                concat!(
                    "<Image geometry=\"2:1:1\" sampleFormat=\"UInt8\" id=\"fr\u{1}ame\" {loc}>",
                    r#"<FITSKeyword name="EXPTIME" value="300" comment="s"/>"#,
                    r#"</Image>"#
                ),
                vec![1, 2],
            )
            .build(),
    ));
    seeds.push((
        "xisf/copy-lenient-rules".into(),
        Unit::new()
            .xml(&format!(
                r#"<Metadata><Property id="Pipeline:Thumbnail" type="UI8Vector" length="4" location="inline:base64">{}</Property></Metadata>"#,
                base64(&[1, 2, 3, 4])
            ))
            .image_with_children(
                r#"geometry="2:1:1" sampleFormat="UInt8" colorSpace="RGB" id="1 bad""#,
                concat!(
                    r#"<FITSKeyword name="low.er" value="1" comment="caf&#233;"/>"#,
                    r#"<FITSKeyword name="" value="" comment="blank name"/>"#,
                    r#"<FITSKeyword name="COMMENT" value="5" comment="c"/>"#,
                    r#"<FITSKeyword name="LONG" value="'tail  &amp;'" comment=""/>"#,
                    r#"<FITSKeyword name="CONTINUE" value="''" comment=""/>"#,
                    r#"<Property id="P:X" type="Int8" value="300"/>"#,
                    r#"<Property id="P:X" type="String" location="url(https://example.invalid/x)"/>"#,
                ),
                vec![1, 2],
                &blocks,
            )
            .build(),
    ));
    // **Property blocks**, for `xisf_property_blocks`. A mutator assembles none of these from
    // nothing: a `type` naming a block, a `location` whose form agrees with where the bytes
    // are, and for an attachment a position past the header that the fixed point solves.
    //
    // One of each location form on one image, the attachment after the pixel block, beside a
    // shuffled zlib block whose attributes the fetch parses.
    let payload: Vec<u8> = (0u8..48).collect();
    let packed = zlib(&shuffle(&payload, 4));
    let mut forms: Vec<PropertyBlock> = Stored::ALL
        .iter()
        .enumerate()
        .map(|(i, &stored)| {
            PropertyBlock::new(&format!(r#"id="P{i}" type="String""#), &payload, stored)
        })
        .collect();
    forms.push(PropertyBlock::new(
        r#"id="Z" type="UI32Vector" length="12" compression="zlib+sh:48:4""#,
        &packed,
        Stored::Attachment,
    ));
    seeds.push((
        "xisf/property-block-every-form".into(),
        Unit::new()
            .image_with_properties(
                r#"geometry="4:3:1" sampleFormat="UInt16""#,
                le_u16(&common::xisf::samples()),
                &forms,
            )
            .build(),
    ));
    // **An attachment ahead of the pixel block and one behind it**, so the forward-only walk
    // reads the first and refuses the second while the seekable walk reads both.
    seeds.push((
        "xisf/property-block-attachments-out-of-order".into(),
        Unit::new()
            .attached_blocks(
                r#"<Image geometry="4:3:1" sampleFormat="UInt16" {loc1}><Property id="B" type="String" {loc2}/><Property id="A" type="String" {loc}/></Image>"#,
                vec![payload.clone(), le_u16(&common::xisf::samples()), payload.clone()],
            )
            .build(),
    ));
    // **One block reached through many references, from several images**: the shape the total
    // cap exists for. Each image reports the root-level property once per `<Reference>`, and
    // each occurrence is a fetch the total charges. 24 references to 16 KiB on each of four
    // images cross the fuzz total of 512 KiB on the second image; the mutator can raise either
    // count.
    let refs = r#"<Reference ref="p"/>"#.repeat(24);
    seeds.push((
        "xisf/property-block-by-many-references".into(),
        Unit::new()
            .xml(&format!(
                r#"<Property uid="p" id="P" type="UI8Vector" length="16384" location="inline:base64">{}</Property>{}"#,
                base64(&[0u8; 16384]),
                format!(
                    r#"<Image geometry="1:1:1" sampleFormat="UInt16" location="embedded"><Data encoding="base64">AAA=</Data>{refs}</Image>"#
                )
                .repeat(4)
            ))
            .build(),
    ));
    // **A block split into subblocks**, compressed, each subblock restarting the codec: the
    // per-subblock cost of the fetch, which `Subblock count` bounds rather than the input.
    let (stored, list) = {
        let mut stored = Vec::new();
        let mut list = Vec::new();
        for chunk in payload.chunks(payload.len() / 4) {
            let c = zlib(chunk);
            list.push(format!("{},{}", c.len(), chunk.len()));
            stored.extend_from_slice(&c);
        }
        (stored, list.join(":"))
    };
    seeds.push((
        "xisf/property-block-subblocked-zlib".into(),
        Unit::new()
            .attached_blocks(
                &format!(
                    r#"<Image geometry="4:3:1" sampleFormat="UInt16" {{loc}}><Property id="S" type="String" compression="zlib:48" subblocks="{list}" {{loc1}}/></Image>"#
                ),
                vec![le_u16(&common::xisf::samples()), stored],
            )
            .build(),
    ));

    // **A small compressed block reached through 4096 references**, one for each codec. Each
    // occurrence is a fetch, and the charge of a one-byte block is one byte, so the total cap
    // admits every one of them: whatever a fetch builds beside its buffers, such as the codec
    // state, is built per occurrence unless the reader keeps it. Built fresh per fetch, the
    // zlib state took 180 323 562 bytes from this 82 271-byte input. The zstd frame declares
    // the largest window the fuzz limits admit, 2^20 bytes (`0x50` is exponent 10, mantissa
    // 0), and is not single-segment, so the window is the declared one. LZ4 has no state.
    let zstd_max_window = {
        let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x50];
        let block_header: u32 = (1 << 3) | 1; // last block, Raw_Block, one byte
        frame.extend_from_slice(&block_header.to_le_bytes()[..3]);
        frame.push(0);
        frame
    };
    for (codec, stored, length) in [
        ("zlib", zlib(&[0u8]), 1),
        ("zstd", zstd_max_window, 1),
        ("lz4", lz4(&[0u8; 32]), 32),
    ] {
        seeds.push((
            format!("xisf/property-block-{codec}-by-4096-references"),
            Unit::new()
                .xml(&format!(
                    r#"<Property uid="p" id="P" type="UI8Vector" length="{length}" compression="{codec}:{length}" location="inline:base64">{}</Property><Image geometry="1:1:1" sampleFormat="UInt16" location="embedded"><Data encoding="base64">AAA=</Data>{}</Image>"#,
                    base64(&stored),
                    r#"<Reference ref="p"/>"#.repeat(4096)
                ))
                .build(),
        ));
    }

    // **Two small blocks of different codecs, referenced alternately.** A reader that kept
    // one codec state and released it for the other codec's fetch would build a state at
    // every step of the alternation, which is the per-occurrence cost above by another door.
    let alternating = {
        let zstd = {
            let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x50];
            let block_header: u32 = (1 << 3) | 1;
            frame.extend_from_slice(&block_header.to_le_bytes()[..3]);
            frame.push(0);
            frame
        };
        Unit::new()
            .xml(&format!(
                r#"<Property uid="z" id="Z" type="UI8Vector" length="1" compression="zlib:1" location="inline:base64">{}</Property><Property uid="s" id="S" type="UI8Vector" length="1" compression="zstd:1" location="inline:base64">{}</Property><Image geometry="1:1:1" sampleFormat="UInt16" location="embedded"><Data encoding="base64">AAA=</Data>{}</Image>"#,
                base64(&zlib(&[0u8])),
                base64(&zstd),
                r#"<Reference ref="z"/><Reference ref="s"/>"#.repeat(2048)
            ))
            .build()
    };
    seeds.push((
        "xisf/property-block-codecs-alternating-by-4096-references".into(),
        alternating,
    ));

    // Degenerate inputs the sniffer must survive.
    seeds.push(("raw/empty".into(), Vec::new()));
    seeds.push(("raw/short".into(), b"XIS".to_vec()));
    seeds.push(("raw/zeros".into(), vec![0u8; 64]));
    seeds
}

/// Both seed sources, replayed in **one** `#[test]` — see the module header: the counting
/// allocator is process-wide, so a second test allocating on another thread lands in this
/// one's counter.
#[test]
fn every_seed_replays_within_the_fuzz_oracles_bound() {
    for (name, bytes) in synthetic_seeds() {
        replay(&bytes);
        // A property seed that no fetch accepts seeds the fetch's refusals only, which a
        // mutator reaches from any XISF seed; the bytes these were built for must come back.
        if name.starts_with("xisf/property-block") {
            let fetched = property_blocks_lane(&bytes, &options(&bytes));
            assert!(fetched > 0, "{name}: no property block fetched");
        }
        println!("replayed {name} ({} bytes)", bytes.len());
    }
    committed_corpus_and_crash_artifacts();
}

/// Write the synthetic seeds into `fuzz/corpus/<target>/`, which is what the committed corpus
/// is: **seeds, not the fuzzer's exploration output.**
///
/// It matters far more than it looks, and the difference was measured rather than assumed.
/// Two 20-second runs of `decode_any`, one from an empty corpus and one from these seeds:
///
/// ```text
/// bare:    #6050473  cov: 63    ft: 80     corp: 7/43b
/// seeded:  #1926518  cov: 2813  ft: 8144   corp: 1544/2074Kb
/// ```
///
/// **Forty-four times the coverage.** Bare, six million executions are almost all turned away
/// at format sniffing and never reach a decoder at all — the fuzzer is testing the signature
/// check. Starting from a file that parses is what puts the mutator inside the parser, which
/// is the only place the guards it exists to exercise actually live.
///
/// `#[ignore]`d because it writes to the repository; run it deliberately:
///
/// ```text
/// cargo test --all-features --test fuzz_replay -- --ignored seed_the_fuzz_corpus
/// ```
///
/// libFuzzer also writes its own discoveries into these directories during a run. Those are
/// **not** committed — only these seeds and, per the design, any crash artifact once its bug
/// is fixed.
#[test]
#[ignore = "writes fuzz/corpus; run deliberately"]
fn seed_the_fuzz_corpus() {
    const TARGETS: [&str; 8] = [
        "fits_header",
        "xisf_header",
        "xisf_block",
        "decode_any",
        "decode_sequential",
        "decode_alloc",
        "xisf_property_blocks",
        "copy_lenient",
    ];
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/corpus");
    let seeds = synthetic_seeds();
    for target in TARGETS {
        let dir = root.join(target);
        std::fs::create_dir_all(&dir).expect("create the corpus directory");
        for (name, bytes) in &seeds {
            // `copy_lenient` copies a file to its own format; it takes the FITS seeds, whose
            // decline-shaped ones it copies in part, and the XISF ones built for a copy.
            if target == "copy_lenient"
                && !(name.starts_with("fits/") || name.starts_with("xisf/copy-"))
            {
                continue;
            }
            let seed: &[u8] = match target {
                // `fits_header` and `xisf_header` prepend the format's signature themselves,
                // so their corpora hold the seed with that prefix taken off — written whole,
                // every seed here would be parsed doubled. See `wrap_as_fits_header`.
                "fits_header" => strip_fits_header(bytes),
                "xisf_header" => strip_xisf_header(bytes),
                // `xisf_block` takes a (header, body) tuple through `Arbitrary`, so a bare
                // unit is not a valid input for it; its seeds are the tuple encoding, which
                // libFuzzer derives from these bytes well enough to start from.
                _ => bytes,
            };
            let file = dir.join(name.replace('/', "-"));
            std::fs::write(&file, seed).expect("write a seed");
        }
    }
    println!(
        "seeded {} files per target across {} targets",
        seeds.len(),
        TARGETS.len()
    );
}

/// Every file under `fuzz/corpus/` and `fuzz/artifacts/`, which is the committed seeds plus
/// whatever a local fuzzing run has left beside them.
///
/// Each file is replayed as **its own target** would see it: a file under a directory named
/// for a target that wraps its input is wrapped the same way, so the shape the fuzzer
/// actually parses is the shape this lane asserts on.
///
/// **Deduplicated by content**, because the six corpora largely hold the same seeds and
/// replaying each of them once per target is six passes over one input. The alternative —
/// one shared directory the raw-bytes targets are pointed at with an extra command-line
/// argument — saves the duplicated bytes on disk as well, and is rejected for it: a corpus
/// reached only by remembering an argument is a corpus that silently stops feeding the
/// fuzzer, which is the same class of defect the wrapping above exists to rule out. The set
/// holds what is handed to [`replay`], after wrapping, so a `fits_header` seed collapses
/// onto the `decode_any` copy it is stripped from while a wrapped XISF header region stays
/// distinct from the full unit it comes from.
fn committed_corpus_and_crash_artifacts() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz");
    let mut replayed = 0usize;
    let mut duplicates = 0usize;
    let mut seen: std::collections::HashSet<Vec<u8>> = std::collections::HashSet::new();
    for dir in ["corpus", "artifacts"] {
        let base = root.join(dir);
        if !base.is_dir() {
            continue;
        }
        let mut stack = vec![base.clone()];
        while let Some(path) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&path) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let Ok(bytes) = std::fs::read(&p) else {
                    continue;
                };
                let input = match target_directory(&base, &p) {
                    "fits_header" => wrap_as_fits_header(&bytes),
                    "xisf_header" => wrap_as_xisf_header(&bytes),
                    _ => bytes,
                };
                if seen.contains(&input) {
                    duplicates += 1;
                    continue;
                }
                replay(&input);
                seen.insert(input);
                replayed += 1;
            }
        }
    }
    println!(
        "replayed {replayed} distinct corpus and artifact files, {duplicates} duplicates skipped"
    );
}

/// The target a corpus or artifact file belongs to: the first path component under
/// `fuzz/corpus/` or `fuzz/artifacts/`. A file sitting directly in either directory belongs
/// to no target and is replayed raw.
fn target_directory<'a>(base: &std::path::Path, file: &'a std::path::Path) -> &'a str {
    file.strip_prefix(base)
        .ok()
        .filter(|relative| relative.components().count() > 1)
        .and_then(|relative| relative.components().next())
        .and_then(|component| component.as_os_str().to_str())
        .unwrap_or("")
}
