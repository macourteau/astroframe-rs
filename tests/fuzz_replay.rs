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

// The fuzz crate's limits, bounds and structured-input decoder, compiled here from the same
// file, so a corpus file replays as the target that grew it read it.
#[path = "../fuzz/src/input.rs"]
mod input;

// The oracles of the seven write targets, from the same files the fuzz crate compiles.
#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
#[path = "../fuzz/src/carried.rs"]
mod carried;
#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
#[path = "../fuzz/src/copy_lenient.rs"]
mod copy_lenient;
#[cfg(feature = "write")]
#[path = "../fuzz/src/write.rs"]
mod write;

use astroframe::{DecodeOptions, EqualLengthSubblocks, Reader, Samples, Source};
use common::Hdu;
use common::xisf::{
    PropertyBlock, Stored, Unit, base64, le_u16, lz4, raw_unit, repeating_u16, shuffle, zlib,
    zstd_raw,
};
use input::{accumulate_implied, bound, options, property_blocks_bound};
use std::io::Cursor;
use std::ops::ControlFlow;

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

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
    // The two cards no copy carries, where the reader still accepts the positions: `GROUPS = T`
    // and a first `BLANK` that is no integer in a primary without data, and in the extension a
    // `GROUPS = T` behind the one the reader consults.
    seeds.push((
        "fits/copy-groups-and-blank".into(),
        common::file(&[
            Hdu::primary()
                .card("BITPIX", "8")
                .card("NAXIS", "0")
                .card("GROUPS", "T")
                .card("BLANK", "1.5")
                .commentary("HISTORY", "kept"),
            Hdu::extension("IMAGE")
                .image_2d(8, 2, 1)
                .card("PCOUNT", "0")
                .card("GCOUNT", "1")
                .card("GROUPS", "F")
                .card("GROUPS", "T")
                .data_u8(&[1, 2]),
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
    // A data-less primary holding document keywords, then an image whose data fills its block,
    // so that the copy's option bytes, read backwards from the byte before the last, are the
    // sample bytes: the eleventh draws `FitsLayout::PrimaryImage`, under which the document
    // keywords are written after the image's own and reread as its. Found by the fuzzer.
    let mut pixels = vec![0u8; 2880];
    pixels[2880 - 12] = 1;
    seeds.push((
        "fits/copy-primary-image-layout".into(),
        common::file(&[
            Hdu::primary()
                .card("BITPIX", "8")
                .card("NAXIS", "0")
                .card("EXTEND", "T")
                .commentary("HISTORY", "card 0")
                .commentary("HISTORY", "card 1"),
            Hdu::extension("IMAGE")
                .image_2d(8, 2880, 1)
                .card("PCOUNT", "0")
                .card("GCOUNT", "1")
                .card("OBJECT", "'M31'")
                .data_u8(&pixels),
        ]),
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
    // Two losses on one keyword: a comment holding U+0001, and a string whose chain kept its
    // trailing blanks. The plan has one difference finding, the comment's.
    seeds.push((
        "xisf/copy-non-char-comment-blank-tail".into(),
        Unit::new()
            .attached(
                concat!(
                    r#"<Image geometry="2:1:1" sampleFormat="UInt8" {loc}>"#,
                    r#"<FITSKeyword name="LONG" value="'tail  &amp;'" comment=""/>"#,
                    "<FITSKeyword name=\"CONTINUE\" value=\"''\" comment=\"c\u{1}\"/>",
                    r#"</Image>"#
                ),
                vec![1, 2],
            )
            .build(),
    ));
    // The trailing blank a chain kept is a tab, which the reader trims as it does a space.
    seeds.push((
        "xisf/copy-tab-tail".into(),
        Unit::new()
            .attached(
                concat!(
                    r#"<Image geometry="2:1:1" sampleFormat="UInt8" {loc}>"#,
                    r#"<FITSKeyword name="LONG" value="'tail&#9;&amp;'" comment=""/>"#,
                    r#"<FITSKeyword name="CONTINUE" value="''" comment=""/>"#,
                    r#"</Image>"#
                ),
                vec![1, 2],
            )
            .build(),
    ));
    // The sums describe a FITS HDU's bytes, and an XISF copy leaves both out with a `Note`.
    seeds.push((
        "xisf/copy-fits-sums".into(),
        Unit::new()
            .attached(
                concat!(
                    r#"<Image geometry="2:1:1" sampleFormat="UInt8" {loc}>"#,
                    r#"<FITSKeyword name="CHECKSUM" value="''" comment=""/>"#,
                    r#"<FITSKeyword name="DATASUM" value="'0'" comment=""/>"#,
                    r#"<FITSKeyword name="EXPTIME" value="300" comment="s"/>"#,
                    r#"</Image>"#
                ),
                vec![1, 2],
            )
            .build(),
    ));
    // White space other than the space alone is no empty value, so these are kind `Other` with an
    // empty text once trimmed. A copy writes `value=""`, which rereads as commentary.
    seeds.push((
        "xisf/copy-blank-commentary-value".into(),
        Unit::new()
            .attached(
                concat!(
                    r#"<Image geometry="2:1:1" sampleFormat="UInt8" {loc}>"#,
                    r#"<FITSKeyword name="" value="&#9;" comment="blank name"/>"#,
                    r#"<FITSKeyword name="COMMENT" value="&#9;" comment="c"/>"#,
                    r#"<FITSKeyword name="HISTORY" value="&#10;" comment="h"/>"#,
                    r#"<FITSKeyword name="EXPTIME" value="300" comment="s"/>"#,
                    r#"</Image>"#
                ),
                vec![1, 2],
            )
            .build(),
    ));
    // A copy whose option bytes, its last before the final one read backwards, draw a zstd
    // block: creation time 0, no other-format settings, compression on, codec 2. The fuzz build
    // has no zstd encoder, and the copy is written with no codec rather than refused at 2b.
    seeds.push((
        "xisf/copy-zstd-draw".into(),
        Unit::new()
            .attached(
                r#"<Image geometry="5:1:1" sampleFormat="UInt8" {loc}></Image>"#,
                vec![2, 1, 0, 0, 7],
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

/// The structured seeds of the write targets, built here as the choices they make, so each
/// reads as what it asks for. `transcode` and `copy_lenient` take files, which
/// [`synthetic_seeds`] builds.
#[cfg(feature = "write")]
fn write_seeds() -> Vec<(&'static str, String, Vec<u8>)> {
    use input::{DEFAULT_OPTIONS, Seed};
    // Every option at its default and no converter, then the document.
    let defaults = || Seed::new().bytes(&[0; DEFAULT_OPTIONS]);
    // The options with byte `at` of the draw set to `value`.
    let option = |at: usize, value: u8| {
        let mut bytes = [0u8; DEFAULT_OPTIONS];
        bytes[at] = value;
        Seed::new().bytes(&bytes)
    };
    // A keyword tuple, as `input::keyword` takes it: its serialization (string, literal,
    // commentary), name, value, and a comment on a bit.
    let keyword = |seed: Seed, kind: u8, name: &str, value: &str, comment: Option<&str>| {
        let seed = seed.byte(kind).text(name).text(value);
        match comment {
            Some(c) => seed.byte(1).text(c),
            None => seed.byte(0),
        }
    };
    // `write_lenient` and `write_xisf_text`: a one-sample `UInt8` image stating no attribute,
    // then tuples.
    let one_sample = |seed: Seed| seed.byte(0).bytes(&[0; 11]);
    // A document keyword tuple of `write_lenient` or `write_xisf_text`: document scope, no
    // property.
    let lenient_keyword = |kind: u8, name: &str, value: &str| {
        keyword(
            one_sample(defaults()).byte(0).byte(0),
            kind,
            name,
            value,
            None,
        )
        .0
    };
    let mut seeds: Vec<(&'static str, String, Vec<u8>)> = vec![
        // Criterion 57's four seeds.
        (
            "write_lenient",
            "xisf-hierarch-string".into(),
            lenient_keyword(0, "HIERARCH", "x=y"),
        ),
        (
            "write_lenient",
            "xisf-hierarch-literal".into(),
            lenient_keyword(1, "HIERARCH", "=1"),
        ),
        (
            "write_lenient",
            "xisf-quoted-literal".into(),
            lenient_keyword(1, "K", "'abc'xyz"),
        ),
        (
            "write_lenient",
            "fits-hierarch-commentary-tab".into(),
            lenient_keyword(2, "HIERARCH", "A\t=1"),
        ),
    ];

    // `write_fits_cards`: one image, then keyword tuples, each followed by its scope bit.
    let cards = |seed: Seed| {
        let seed = seed.byte(0).byte(0);
        let seed = keyword(
            seed,
            0,
            "OBJECT",
            &"long string ".repeat(20),
            Some("a comment"),
        );
        let seed = keyword(seed.byte(1), 1, "HIERARCH ESO DET DIT", "1.5", None);
        let seed = keyword(
            seed.byte(0),
            0,
            "QUOTE",
            "it's '' here",
            Some(&"c".repeat(90)),
        );
        let seed = keyword(seed.byte(1), 2, "HISTORY", &"h".repeat(150), None);
        let seed = keyword(
            seed.byte(0),
            1,
            "EXPTIME",
            "1.5",
            Some("seconds / and a slash"),
        );
        keyword(seed.byte(1), 2, "COMMENT", "", None).byte(0).0
    };
    seeds.push(("write_fits_cards", "every-form".into(), cards(defaults())));
    seeds.push((
        "write_fits_cards",
        "every-form-lenient".into(),
        cards(option(0, 1)),
    ));
    seeds.push((
        "write_fits_cards",
        "every-form-natural-padding".into(),
        cards(option(12, 1)),
    ));
    seeds.push((
        "write_fits_cards",
        "every-form-checksum".into(),
        cards(option(13, 1)),
    ));
    // Names a trim would make the writer's own. A FITS target knows its keywords by exact name,
    // so these are the caller's, under names no record holds.
    let seed = keyword(defaults().byte(0).byte(0), 1, "\n\n\nDATASUM", "", None);
    let seed = keyword(seed.byte(0), 1, " BITPIX", "8", None);
    let seed = keyword(seed.byte(1), 0, "END ", "x", None).byte(1);
    seeds.push(("write_fits_cards", "owned-names-with-blanks".into(), seed.0));

    // `write_xisf_text`: attributes stating text of every awkward shape, then tuples: each a
    // scope bit, a property bit, and the tuple.
    let text = |seed: Seed| {
        let awkward = "<&>\"' \t\n\r]]>";
        // Bounds, colour space and pixel storage unstated; offset unstated; orientation,
        // image type, id and uuid stated with awkward text; then the CFA, resolution and
        // display function unstated.
        let seed = seed
            .byte(0)
            .bytes(&[0, 0, 0, 0])
            .byte(1)
            .text(awkward)
            .byte(1)
            .text(awkward)
            .byte(1)
            .text(awkward)
            .byte(1)
            .text(awkward)
            .bytes(&[0, 0, 0]);
        let seed = keyword(seed.byte(1).byte(0), 0, "OBJECT", awkward, Some(awkward));
        // A String property: its id, a canonical type by index, a text value, a format and a
        // comment.
        let seed = seed
            .byte(1)
            .byte(1)
            .text("Fuzz:Text")
            .byte(0)
            .byte(0)
            .byte(0)
            .text(awkward)
            .byte(1)
            .text(awkward)
            .byte(1)
            .text(awkward);
        keyword(seed.byte(0).byte(0), 2, "HISTORY", "x\u{1}y", None).0
    };
    seeds.push(("write_xisf_text", "awkward-text".into(), text(defaults())));
    // A keyword whose name and value the reader trims to nothing, before one named nothing
    // that rereads as commentary: the second is altered, and its tuple is the first one's
    // reread. Found by the fuzzer, and what the oracle grades by order as well as by tuple.
    let blank = |seed: Seed| keyword(seed.byte(0).byte(0), 1, "\n\n", "\n", None);
    seeds.push((
        "write_xisf_text",
        "trimmed-names-before-an-empty-one".into(),
        keyword(
            blank(one_sample(option(0, 1))).byte(0).byte(0),
            1,
            "",
            "",
            None,
        )
        .0,
    ));
    // An empty-named `Other` keyword before an empty-named string and a trimmed name: the first
    // rereads as commentary and the third as the first's tuple, so matched by content the third
    // takes the first's record and the string none. Found by the fuzzer.
    let document_keyword = |seed: Seed, kind: u8, name: &str, value: &str| {
        keyword(seed.byte(0).byte(0), kind, name, value, None)
    };
    // Under `Strict`, a comment outside 0x20 to 0x7E is left out alone: the keyword is written
    // with an empty one, a `NotWritten` finding names it, and the keyword after it rereads as
    // stated. Found by the fuzzer through `transcode`.
    seeds.push((
        "write_xisf_text",
        "a-comment-left-out-alone".into(),
        document_keyword(
            keyword(
                one_sample(defaults()).byte(0).byte(0),
                1,
                "BARE",
                "1",
                Some("caf\u{e9}"),
            ),
            0,
            "OBJECT",
            "M31",
        )
        .0,
    ));
    seeds.push((
        "write_xisf_text",
        "empty-names-matched-by-order".into(),
        document_keyword(
            document_keyword(
                document_keyword(one_sample(option(0, 1)), 1, "", ""),
                0,
                "",
                "",
            ),
            1,
            "\n\n",
            "\n",
        )
        .0,
    ));
    seeds.push((
        "write_xisf_text",
        "awkward-text-lenient".into(),
        text(option(0, 1)),
    ));
    seeds.push((
        "write_xisf_text",
        "awkward-text-embedded".into(),
        text(option(6, 1)),
    ));

    // `write_xisf_block`: sample bytes, then the settings as the last bytes: the options with
    // compression on (codec, shuffle, a level or none, a subblock setting), then the sample
    // format, channels, width, feed order, pixel storage and the Table 11 bit.
    let random: Vec<u8> = {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        (0..3000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect()
    };
    let smooth: Vec<u8> = (0..3000u32).map(|i| (i / 7) as u8).collect();
    for (codec, name) in [(0u8, "zlib"), (1, "lz4"), (2, "zstd")] {
        for shuffle in [0u8, 1] {
            for (samples, kind) in [(&random, "random"), (&smooth, "smooth")] {
                let settings = Seed::new()
                    .bytes(&[0, 0, 0, 1, codec, shuffle, 0, 2])
                    .u32(7)
                    .bytes(&[1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
                    .byte(1)
                    .byte(2)
                    .u16(10)
                    .bytes(&[1, 1, 1]);
                let mut settings = settings.0;
                settings.resize(write::BLOCK_SETTINGS, 0);
                let mut seed = samples.clone();
                seed.extend_from_slice(&settings);
                seeds.push((
                    "write_xisf_block",
                    format!("{name}-shuffle{shuffle}-{kind}-bytes7"),
                    seed,
                ));
            }
        }
    }

    // One-byte subblocks of LZ4: an encoder that made a hash table per subblock allocated it
    // four thousand times over, above the write bound.
    let mut seed: Vec<u8> = (0..4096u32).map(|i| (i / 3) as u8).collect();
    let mut settings = Seed::new()
        .bytes(&[0, 0, 0, 1, 1, 0, 0, 2])
        .u32(1)
        .bytes(&[1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
        .byte(1)
        .byte(2)
        .u16(10)
        .bytes(&[1, 1, 1])
        .0;
    settings.resize(write::BLOCK_SETTINGS, 0);
    seed.extend_from_slice(&settings);
    seeds.push(("write_xisf_block", "lz4-one-byte-subblocks".into(), seed));

    // `write_structured`: a target, the options, a bit for small limits, the document and
    // the sample bytes, then the runs: the sink kind, a bit and a byte for the failing sink,
    // and the run lengths and misuse.
    let image = |seed: Seed, format: u8, w: u8, h: u8, c: u8| {
        let seed = seed.bytes(&[format, w, h, c, 0, 0]).bytes(&[0; 11]).byte(1);
        keyword(seed, 0, "OBJECT", "M31", Some("a comment")).byte(0)
    };
    // `limits`: the small-limits bit and, when it is set, the draw of each cap.
    let structured = |target: u8, options: Seed, limits: &[u8], fail: Option<u16>| {
        let seed = options.bytes(limits).byte(2);
        let seed = image(
            image(Seed(vec![target]).bytes(&seed.0), 1, 3, 2, 0),
            7,
            2,
            2,
            1,
        );
        let seed = keyword(seed.byte(1), 1, "EXPTIME", "1.5", None).byte(0);
        let seed = seed.raw(&random[..200]).byte(0);
        let seed = match fail {
            Some(at) => seed.byte(1).u16(at),
            None => seed.byte(0),
        };
        seed.bytes(&[3, 0, 2, 3, 1, 1, 3, 2, 5, 0, 0, 0]).0
    };
    seeds.push((
        "write_structured",
        "fits-two-images".into(),
        structured(0, defaults(), &[0], None),
    ));
    seeds.push((
        "write_structured",
        "xisf-two-images".into(),
        structured(1, defaults(), &[0], None),
    ));
    seeds.push((
        "write_structured",
        "fits-failing-sink".into(),
        structured(0, defaults(), &[0], Some(3000)),
    ));
    seeds.push((
        "write_structured",
        "xisf-failing-sink".into(),
        structured(1, defaults(), &[0], Some(500)),
    ));
    // A header cap of 100 bytes, which the header passes, under `Lenient`, which writes the
    // float image with no bounds: the plan reports the cap, `ReaderLimits`, and the reread under
    // the plan's limits is skipped. Without the finding the oracle rereads under that cap and
    // the reader refuses the file.
    let mut header_cap = vec![1, 1];
    header_cap.extend_from_slice(&100u16.to_le_bytes());
    header_cap.extend_from_slice(&[0; 19]);
    seeds.push((
        "write_structured",
        "xisf-header-past-a-small-cap".into(),
        structured(1, option(0, 1), &header_cap, None),
    ));
    // An attribute cap of 69 bytes, below the root's schema location, 70: the plan reports it,
    // and the reread under the plan's limits is skipped. Found by the fuzzer.
    let mut attribute_cap = vec![1, 0, 0, 1];
    attribute_cap.extend_from_slice(&69u16.to_le_bytes());
    attribute_cap.extend_from_slice(&[0; 17]);
    seeds.push((
        "write_structured",
        "xisf-attribute-cap-below-the-schema-location".into(),
        structured(1, option(0, 1), &attribute_cap, None),
    ));
    // A pair whose BZERO is negative zero: unscaled by `==`, and a reread that reports a
    // positive zero has lost the sign the caller stated. The fuzzer's first finding.
    seeds.push((
        "write_structured",
        "fits-bzero-negative-zero".into(),
        Seed(vec![0])
            .bytes(&defaults().0)
            .byte(0)
            .byte(1)
            .bytes(&[0, 0, 0, 0, 1, 1, 2, 0])
            .bytes(&[0; 11])
            .bytes(&[0, 0, 0, 0, 0, 0, 0])
            .0,
    ));
    // BZERO = 1e300, which the writer states in exponent form: the one owned card whose value
    // field holds an exponent, which Appendix A reads with an upper-case `E` or `D` alone.
    seeds.push((
        "write_structured",
        "fits-bzero-exponent".into(),
        Seed(vec![0])
            .bytes(&defaults().0)
            .byte(0)
            .byte(1)
            .bytes(&[0, 0, 0, 0, 1, 1, 10, 0])
            .bytes(&[0; 11])
            .bytes(&[0, 0, 0, 0, 0, 0, 0])
            .0,
    ));
    seeds.push((
        "write_structured",
        "xisf-lenient-big-endian".into(),
        structured(1, option(0, 1).bytes(&[]), &[0], None),
    ));
    seeds
}

/// The `transcode` and `copy_lenient` seeds: files, the FITS ones and the XISF ones built for
/// a copy, which every position of describes.
fn copies(name: &str) -> bool {
    name.starts_with("fits/") || name.starts_with("xisf/copy-")
}

/// The write lanes' tallies, for the assertions that a seed reached what it was built for.
#[derive(Default)]
struct Tally {
    copied: usize,
    copied_xisf: usize,
    copy_seeds: usize,
    with_blocks: usize,
    non_char: usize,
    zstd_draw: usize,
    transcoded: usize,
    past_limits: usize,
    lenient: std::collections::BTreeSet<String>,
    written: usize,
}

/// The oracle of write target `target` on `data`, from the file the fuzz crate compiles it
/// from; and for a seed with an expected outcome, that outcome.
#[cfg(feature = "write")]
fn write_lane(target: &str, name: &str, data: &[u8], tally: &mut Tally) {
    use astroframe::{Effect, Subject, WriteReport};
    // The finding effects on the document keyword at position 0 of `report`.
    let effects = |report: &WriteReport| -> Vec<Effect> {
        report
            .findings()
            .iter()
            .filter(|f| {
                matches!(f.subject(), Subject::Keyword(_))
                    && f.image().is_none()
                    && f.position() == Some(0)
            })
            .map(|f| f.effect())
            .collect()
    };
    let written = |report: &WriteReport| -> bool { !report.is_refused() };
    match target {
        "transcode" => {
            let written = write::transcode(data);
            tally.transcoded += written;
            tally.written += written;
        }
        "write_structured" => {
            let report = write::write_structured(data);
            if cfg!(feature = "xisf")
                && (name.ends_with("xisf-header-past-a-small-cap")
                    || name.ends_with("xisf-attribute-cap-below-the-schema-location"))
            {
                assert!(
                    report
                        .findings()
                        .iter()
                        .any(|f| f.cause() == Some(astroframe::Cause::ReaderLimits)),
                    "{name}: no ReaderLimits finding\n{report}"
                );
                tally.past_limits += 1;
            }
            tally.written += usize::from(written(&report));
        }
        "write_fits_cards" => tally.written += usize::from(written(&write::write_fits_cards(data))),
        "write_xisf_text" => tally.written += usize::from(written(&write::write_xisf_text(data))),
        "write_xisf_block" => tally.written += usize::from(written(&write::write_xisf_block(data))),
        "write_lenient" => {
            let reports = write::write_lenient(data);
            let (fits, xisf) = (&reports[0], &reports[1]);
            tally.written += reports.iter().filter(|r| written(r)).count();
            // Criterion 57's seeds: written and equal on reread, the oracle's Complete row,
            // when no finding says otherwise; `NotWritten` where the design says so.
            let lost = |e: &[Effect]| {
                e.iter()
                    .any(|e| matches!(e, Effect::NotWritten | Effect::Altered))
            };
            let seed = name.rsplit('/').next().unwrap_or(name);
            // Each outcome names both targets' reports, and a build without one refuses it.
            let both = cfg!(all(feature = "fits", feature = "xisf"));
            let expected = match seed {
                _ if !both => None,
                "xisf-hierarch-string" | "xisf-hierarch-literal" => {
                    Some(written(xisf) && !lost(&effects(xisf)))
                }
                "xisf-quoted-literal" => {
                    Some(written(xisf) && effects(xisf).contains(&Effect::NotWritten))
                }
                "fits-hierarch-commentary-tab" => {
                    Some(written(fits) && effects(fits).contains(&Effect::NotWritten))
                }
                _ => None,
            };
            if let Some(holds) = expected {
                assert!(
                    holds,
                    "{name}: the expected outcome does not hold\nthe FITS report:\n{fits}\nthe XISF report:\n{xisf}"
                );
                tally.lenient.insert(seed.to_owned());
            }
        }
        #[cfg(any(feature = "fits", feature = "xisf"))]
        "copy_lenient" => copy_lenient_lane(name, data, tally),
        _ => {}
    }
}

/// `copy_lenient`'s oracle on one file, and the outcomes its named seeds were built for.
#[cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]
fn copy_lenient_lane(name: &str, data: &[u8], tally: &mut Tally) {
    use copy_lenient::{Copied, check};
    let outcome = check(data, &options(data));
    tally.copy_seeds += 1;
    if cfg!(feature = "fits") && name.ends_with("fits-copy-primary-image-layout") {
        let tail: Vec<u8> = data[..data.len() - 1].iter().rev().copied().collect();
        let drawn = input::copy_options(&mut input::Input::new(&tail), astroframe::Format::Fits);
        assert_eq!(
            drawn.fits_layout,
            astroframe::FitsLayout::PrimaryImage,
            "{name}: the seed no longer draws PrimaryImage"
        );
        assert!(
            matches!(outcome, Copied::Positions { .. }),
            "{name}: {outcome:?}"
        );
    }
    if cfg!(feature = "xisf") && name.ends_with("xisf-copy-zstd-draw") {
        let tail: Vec<u8> = data[..data.len() - 1].iter().rev().copied().collect();
        let mut drawn = input::Input::new(&tail);
        let (_, _, compressed, codec) = (drawn.byte(), drawn.byte(), drawn.flag(), drawn.byte());
        assert!(
            compressed && codec == 2,
            "{name}: the seed no longer draws zstd"
        );
        assert!(
            matches!(outcome, Copied::Positions { .. }),
            "{name}: {outcome:?}"
        );
        tally.zstd_draw += 1;
    }
    // An image attribute holding U+0001 refuses the copy, and that is its one refusal.
    if cfg!(feature = "xisf") && name.ends_with("xisf-copy-non-char-attribute") {
        assert_eq!(outcome, Copied::Refused(1), "{name}");
        tally.non_char += 1;
    }
    if let Copied::Positions {
        blocks, left_out, ..
    } = outcome
    {
        tally.copied += 1;
        tally.copied_xisf += usize::from(data.starts_with(b"XISF0100"));
        // The fixture of criterion 58 holding the block rows: every block fetched.
        if name.ends_with("xisf-copy-lenient-rules") {
            assert_eq!(blocks, 10, "{name}");
            tally.with_blocks += 1;
        }
        // Only the identifier and the keyword value holding U+0001 are left out: the two
        // comments holding it are dropped alone, which the oracle grades.
        if name.ends_with("xisf-copy-non-char-identifier") {
            assert_eq!(left_out, 2, "{name}");
            tally.non_char += 1;
        }
        // The keyword is written without its comment, so it is graded and not left out.
        if name.ends_with("xisf-copy-non-char-comment-blank-tail") {
            assert_eq!(left_out, 0, "{name}");
            tally.non_char += 1;
        }
    }
}

/// The write targets, each with its own oracle, in the order `heavy.yml` lists them.
const WRITE_TARGETS: [&str; 7] = [
    "transcode",
    "write_structured",
    "write_fits_cards",
    "write_xisf_text",
    "write_xisf_block",
    "write_lenient",
    "copy_lenient",
];

/// The read targets, whose corpora the read lanes of [`replay`] take.
const READ_TARGETS: [&str; 7] = [
    "fits_header",
    "xisf_header",
    "xisf_block",
    "decode_any",
    "decode_sequential",
    "decode_alloc",
    "xisf_property_blocks",
];

/// Both seed sources, replayed in **one** `#[test]` — see the module header: the counting
/// allocator is process-wide, so a second test allocating on another thread lands in this
/// one's counter.
#[test]
fn every_seed_replays_within_the_fuzz_oracles_bound() {
    plumbing();
    let mut tally = Tally::default();
    for (name, bytes) in synthetic_seeds() {
        replay(&bytes);
        // A property seed that no fetch accepts seeds the fetch's refusals only, which a
        // mutator reaches from any XISF seed; the bytes these were built for must come back.
        // Without the `xisf` feature every reader refuses them, so nothing can come back.
        if cfg!(feature = "xisf") && name.starts_with("xisf/property-block") {
            let fetched = property_blocks_lane(&bytes, &options(&bytes));
            assert!(fetched > 0, "{name}: no property block fetched");
        }
        #[cfg(feature = "write")]
        if copies(&name) {
            write_lane("transcode", &name, &bytes, &mut tally);
        }
        println!("replayed {name} ({} bytes)", bytes.len());
    }
    #[cfg(feature = "write")]
    for (target, name, bytes) in write_seeds() {
        write_lane(target, &name, &bytes, &mut tally);
        println!("replayed {target}/{name} ({} bytes)", bytes.len());
    }
    committed_corpus_and_crash_artifacts(&mut tally);
    if cfg!(feature = "write") {
        assert!(tally.written > 0, "no write seed was written");
    }
    if cfg!(all(feature = "write", feature = "fits", feature = "xisf")) {
        assert_eq!(
            tally.lenient.len(),
            4,
            "criterion 57's four seeds were not all graded: {:?}",
            tally.lenient
        );
        // Each copy seed is a whole file from its first byte, written to both targets.
        assert!(
            tally.transcoded >= tally.copy_seeds,
            "transcode wrote {} plans from {} copy seeds",
            tally.transcoded,
            tally.copy_seeds
        );
    }
    if cfg!(all(
        feature = "write",
        any(feature = "fits", feature = "xisf")
    )) {
        assert!(
            tally.copy_seeds > 0,
            "no seed under fuzz/corpus/copy_lenient"
        );
        assert!(tally.copied > 0, "no seed reached a copy");
    }
    if cfg!(all(feature = "write", feature = "xisf")) {
        assert!(tally.copied_xisf > 0, "no XISF seed reached a copy");
        assert_eq!(
            tally.with_blocks, 1,
            "the block rows' fixture did not reach a copy"
        );
        assert_eq!(
            tally.non_char, 3,
            "the fixtures of text outside Char were not all graded"
        );
        assert_eq!(tally.zstd_draw, 1, "the zstd-draw copy seed was not graded");
        assert!(tally.past_limits > 0, "the small-cap seed was not graded");
    }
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
/// cargo test --test fuzz_replay -- --ignored seed_the_fuzz_corpus
/// ```
///
/// libFuzzer also writes its own discoveries into these directories during a run. Those are
/// **not** committed — only these seeds and, per the design, any crash artifact once its bug
/// is fixed.
#[test]
#[ignore = "writes fuzz/corpus; run deliberately"]
fn seed_the_fuzz_corpus() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/corpus");
    let seeds = committed_seeds();
    for (target, file, bytes) in &seeds {
        let dir = root.join(target);
        std::fs::create_dir_all(&dir).expect("create the corpus directory");
        std::fs::write(dir.join(file), bytes).expect("write a seed");
    }
    println!(
        "seeded {} files across {} targets",
        seeds.len(),
        READ_TARGETS.len() + WRITE_TARGETS.len()
    );
}

/// Every seed [`seed_the_fuzz_corpus`] writes, as (target, file name, bytes).
fn committed_seeds() -> Vec<(String, String, Vec<u8>)> {
    let seeds = synthetic_seeds();
    let mut out = Vec::new();
    for target in READ_TARGETS.iter().chain(&["transcode", "copy_lenient"]) {
        for (name, bytes) in &seeds {
            // `transcode` and `copy_lenient` take the FITS seeds, whose decline-shaped ones
            // they describe in part, and the XISF ones built for a copy.
            if matches!(*target, "transcode" | "copy_lenient") && !copies(name) {
                continue;
            }
            let seed: &[u8] = match *target {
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
            out.push(((*target).to_owned(), name.replace('/', "-"), seed.to_vec()));
        }
    }
    #[cfg(feature = "write")]
    for (target, name, bytes) in write_seeds() {
        out.push((target.to_owned(), name, bytes));
    }
    out
}

/// The plumbing, each piece a place a target is silently not run if it is forgotten: a target
/// file and a `[[bin]]` table for each of the fourteen, the fuzz crate naming `read` and
/// `write`, and the `heavy.yml` matrix listing each. The structured input is decoded by the
/// one hand-written file this test includes, which names nothing beyond the crate and `std`,
/// and `arbitrary` is no dev-dependency. And the seeds are synthetic: every committed corpus
/// file a person named, rather than libFuzzer by its content's hash, is a seed this file builds.
fn plumbing() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |path: &str| std::fs::read_to_string(root.join(path)).expect("reads the file");
    let targets: Vec<&str> = READ_TARGETS.iter().chain(&WRITE_TARGETS).copied().collect();
    assert_eq!(targets.len(), 14, "the fuzz crate has fourteen targets");
    let manifest = read("fuzz/Cargo.toml");
    let bins: Vec<&str> = manifest
        .split("[[bin]]")
        .skip(1)
        .filter_map(|table| table.lines().find_map(|l| l.strip_prefix("name = ")))
        .map(|name| name.trim_matches('"'))
        .collect();
    let heavy = read(".github/workflows/heavy.yml");
    let matrix: Vec<&str> = heavy
        .split("target:\n")
        .nth(1)
        .expect("heavy.yml has a target matrix")
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .map_while(|l| l.strip_prefix("- "))
        .collect();
    for target in &targets {
        assert!(
            bins.contains(target),
            "fuzz/Cargo.toml has no [[bin]] for {target}"
        );
        assert!(
            matrix.contains(target),
            "heavy.yml's matrix does not list {target}"
        );
        assert!(
            root.join(format!("fuzz/fuzz_targets/{target}.rs"))
                .is_file(),
            "fuzz/fuzz_targets/{target}.rs is missing"
        );
    }
    assert_eq!(bins.len(), targets.len(), "fuzz/Cargo.toml: {bins:?}");
    assert_eq!(matrix.len(), targets.len(), "heavy.yml: {matrix:?}");
    let files = std::fs::read_dir(root.join("fuzz/fuzz_targets"))
        .expect("reads fuzz/fuzz_targets")
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
        .count();
    assert_eq!(
        files,
        targets.len(),
        "fuzz/fuzz_targets holds {files} targets"
    );
    let features = manifest
        .split("[dependencies.astroframe]")
        .nth(1)
        .and_then(|t| t.lines().find(|l| l.starts_with("features = ")))
        .expect("the fuzz crate states astroframe's features");
    for feature in ["\"read\"", "\"write\""] {
        assert!(
            features.contains(feature),
            "the fuzz crate does not name {feature}"
        );
    }
    let decoder = read("fuzz/src/input.rs");
    for line in decoder.lines().filter(|l| l.starts_with("use ")) {
        assert!(
            line.starts_with("use astroframe") || line.starts_with("use std"),
            "the input decoder names more than the crate and std: {line}"
        );
    }
    // One file, compiled by both crates: the fuzz crate as its `input` module, this file by
    // path; and it holds the allocation bounds and the fuzz `Limits`.
    assert!(
        read("fuzz/src/lib.rs")
            .lines()
            .any(|l| l == "pub mod input;"),
        "the fuzz crate does not compile fuzz/src/input.rs"
    );
    assert!(
        read("tests/fuzz_replay.rs").contains("#[path = \"../fuzz/src/input.rs\"]"),
        "the replay does not include fuzz/src/input.rs"
    );
    for item in [
        "pub const ALLOC_MULTIPLE",
        "pub const WRITE_MULTIPLE",
        "pub fn limits()",
    ] {
        assert!(
            decoder.contains(item),
            "fuzz/src/input.rs does not hold `{item}`"
        );
    }
    let cargo = read("Cargo.toml");
    let dev = cargo
        .split("[dev-dependencies]")
        .nth(1)
        .and_then(|t| t.split("\n[").next())
        .expect("a dev-dependencies table");
    assert!(
        !dev.lines().any(|l| l.starts_with("arbitrary")),
        "arbitrary is a dev-dependency"
    );
    let seeds: std::collections::HashMap<(String, String), Vec<u8>> = committed_seeds()
        .into_iter()
        .map(|(t, f, b)| ((t, f), b))
        .collect();
    let corpus = root.join("fuzz/corpus");
    for target in &targets {
        // A build without `write` builds no writer seed to compare a write target's corpus to.
        let builds = !(cfg!(not(feature = "write"))
            && WRITE_TARGETS.contains(target)
            && !matches!(*target, "transcode" | "copy_lenient"));
        let Ok(entries) = std::fs::read_dir(corpus.join(target)) else {
            continue;
        };
        if !builds {
            continue;
        }
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            let hashed = file.len() == 40 && file.bytes().all(|b| b.is_ascii_hexdigit());
            if hashed {
                continue;
            }
            let built = seeds.get(&((*target).to_owned(), file.clone()));
            assert!(
                built.is_some_and(|b| *b == std::fs::read(entry.path()).expect("reads a seed")),
                "fuzz/corpus/{target}/{file} is not a seed this file builds"
            );
        }
    }
}

/// Every file under `fuzz/corpus/` and `fuzz/artifacts/`, which is the committed seeds plus
/// whatever a local fuzzing run has left beside them.
///
/// Each file is replayed as **its own target** would see it: a file under a directory named
/// for a target that wraps its input is wrapped the same way, so the shape the fuzzer
/// actually parses is the shape this lane asserts on. A write target's file goes to that
/// target's oracle, and a file of `transcode` or `copy_lenient`, which are files, to the read
/// lanes as well. **A directory named for no target fails the lane**: a corpus nobody
/// dispatches is a target silently not run.
///
/// **Deduplicated by content within each oracle**, because the read corpora largely hold the
/// same seeds and replaying each of them once per target is six passes over one input. The
/// alternative — one shared directory the raw-bytes targets are pointed at with an extra
/// command-line argument — saves the duplicated bytes on disk as well, and is rejected for it:
/// a corpus reached only by remembering an argument is a corpus that silently stops feeding the
/// fuzzer, which is the same class of defect the wrapping above exists to rule out. The set
/// holds what is handed to [`replay`], after wrapping, so a `fits_header` seed collapses onto
/// the `decode_any` copy it is stripped from while a wrapped XISF header region stays distinct
/// from the full unit it comes from.
fn committed_corpus_and_crash_artifacts(tally: &mut Tally) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz");
    let mut replayed = 0usize;
    let mut duplicates = 0usize;
    let mut seen: std::collections::HashSet<(String, Vec<u8>)> = std::collections::HashSet::new();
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
                let target = target_directory(&base, &p);
                let name = p.display().to_string();
                let (read, write) = match target {
                    "fits_header" => (Some(wrap_as_fits_header(&bytes)), None),
                    "xisf_header" => (Some(wrap_as_xisf_header(&bytes)), None),
                    "transcode" | "copy_lenient" => (Some(bytes.clone()), Some(target)),
                    t if READ_TARGETS.contains(&t) || t.is_empty() => (Some(bytes.clone()), None),
                    t if WRITE_TARGETS.contains(&t) => (None, Some(target)),
                    t => panic!(
                        "{name}: fuzz/{dir}/{t} is named for no target; a corpus nobody \
                         dispatches is a target silently not run"
                    ),
                };
                if let Some(input) = read {
                    if seen.insert(("read".to_owned(), input.clone())) {
                        replay(&input);
                        replayed += 1;
                    } else {
                        duplicates += 1;
                    }
                }
                if let Some(target) = write
                    && seen.insert((target.to_owned(), bytes.clone()))
                {
                    #[cfg(feature = "write")]
                    write_lane(target, &name, &bytes, tally);
                    replayed += 1;
                }
            }
        }
    }
    let _ = &tally;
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
