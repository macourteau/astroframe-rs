//! What a property-block fetch allocates, measured on the process's allocator.
//!
//! Criterion *Both caps trip, in both directions*, its allocation half: a block declaring a
//! small stored size and a decoded size over the per-block cap is refused with no allocation.
//! Beside it, the bounds § Limits states for a fetch that is admitted: no block buffer before
//! the bytes are read, the text decoded into the stored buffer with no copy of the text, at
//! most three buffers each no larger than the charge, the result wrapped rather than copied,
//! and nothing of the bytes kept by the reader once the caller drops them. What the reader does
//! keep is one codec state per codec, built on its first compressed fetch and reused by every
//! later one, and that is measured too. An attachment is read into its stored buffer and
//! nothing else.
//!
//! Every measurement lives in one `#[test]` and every fixture is built before the first
//! `reset()`, for the reason `tests/bombs.rs` gives: the counter is the whole process's, and the
//! harness runs tests on parallel threads.

#![cfg(all(feature = "read", feature = "xisf"))]

// No crate-level `forbid(unsafe_code)`: `#[global_allocator]` needs the counting allocator's
// `unsafe impl`, which `tests/common/alloc.rs` carries with its safety argument.

#[path = "common/alloc.rs"]
mod alloc;
mod common;

use std::io::Cursor;

use astroframe::{BlockBytes, Header, Limits, PropertyBlock, Reader, Seekable, Source};
use common::kind;
use common::xisf::{Unit, base64, hex, le_u16, lz4, samples, shuffle, zlib};

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

/// The size of the measured blocks: large against every fixed cost a fetch has (a message, a
/// codec state), so a block buffer that should not exist shows as a multiple of the allowance.
const BLOCK: usize = 256 << 10;

/// What a fetch may allocate beyond its block buffers: an error message, and for a compressed
/// block the zlib state, about 43 KB. A block buffer more than this allows is a defect.
const SLACK: usize = 64 << 10;

type Fixture = Reader<Seekable<Cursor<Vec<u8>>>>;

/// A reader over a one-image unit whose image carries `children`, advanced to the image.
fn reader(children: &str, limits: Limits) -> (Fixture, Header) {
    let bytes = Unit::new()
        .attached(
            &format!(r#"<Image geometry="4:3:1" sampleFormat="UInt16" {{loc}}>{children}</Image>"#),
            le_u16(&samples()),
        )
        .build();
    let mut reader = astroframe::DecodeOptions::default()
        .with_limits(limits)
        .seekable(Cursor::new(bytes))
        .expect("the unit constructs");
    assert!(reader.next_image().expect("the walk advances"));
    let header = reader.current_header().expect("the image");
    (reader, header)
}

fn block<'a>(header: &'a Header, id: &str) -> &'a PropertyBlock {
    header
        .property(id)
        .and_then(|p| p.value().as_block())
        .unwrap_or_else(|| panic!("{id} is a block"))
}

/// `text` with a line break every 76 characters, as a wrapping writer leaves it, so that a
/// decoder making a copy without the white space would have something to strip.
fn wrapped(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 76 + 1);
    for (i, c) in text.chars().enumerate() {
        if i % 76 == 0 {
            out.push('\n');
        }
        out.push(c);
    }
    out
}

/// One fetch, measured: what it allocated in all, and what is still live once the result
/// is dropped.
fn measured<S: Source>(
    reader: &mut Reader<S>,
    block: &PropertyBlock,
) -> (astroframe::Result<BlockBytes>, usize, usize) {
    alloc::reset();
    let got = reader.read_property_block(block);
    let total = alloc::total();
    (got, total, alloc::peak())
}

/// Criterion *Both caps trip, in both directions*: a block declaring a small stored size and a
/// decoded size over the per-block cap is refused, and so is every fetch refused before its
/// bytes are read, with no block buffer allocated.
fn a_refused_fetch_allocates_no_block_buffer() {
    // Two stored bytes declaring a terabyte decoded, under the default cap.
    let (mut r, h) = reader(
        r#"<Property id="P" type="String" compression="zlib:1099511627776" location="inline:hex">0000</Property>"#,
        Limits::default(),
    );
    let (got, total, _) = measured(&mut r, block(&h, "P"));
    assert_eq!(kind(&got.expect_err("over the cap")), "LimitExceeded");
    println!("a small stored size and a terabyte decoded: {total} bytes allocated");
    assert!(total < 1024, "a refused fetch allocated {total} bytes");

    // A large block refused at each step before the bytes are read.
    let text = hex(&vec![0x5a; BLOCK]);
    let element = |attrs: &str| {
        format!(r#"<Property id="P" {attrs} location="inline:hex">{text}</Property>"#)
    };
    let typed = format!(r#"type="UI8Vector" length="{}""#, BLOCK + 1);
    let cases: Vec<(&str, String, Limits)> = vec![
        (
            "step 2, an unknown codec",
            element(r#"type="String" compression="brotli:9""#),
            Limits::default(),
        ),
        ("step 3, the dimensions", element(&typed), Limits::default()),
        (
            "step 4, the per-block cap",
            element(r#"type="String""#),
            Limits::default().with_property_block_bytes(BLOCK as u64 - 1),
        ),
        (
            "step 6, the total",
            element(r#"type="String""#),
            Limits::default().with_property_blocks_total_bytes(BLOCK as u64 - 1),
        ),
    ];
    for (what, children, limits) in &cases {
        let (mut r, h) = reader(children, *limits);
        let (got, total, _) = measured(&mut r, block(&h, "P"));
        got.expect_err(what);
        println!("{what}: {total} bytes allocated for a {BLOCK}-byte block");
        assert!(
            total < 1024,
            "{what}: a refused fetch allocated {total} bytes"
        );
    }
    // Step 1: another reader's description of the same large block.
    let (_one, header_one) = reader(&cases[2].1, Limits::default());
    let (mut two, _) = reader(&cases[2].1, Limits::default());
    let (got, total, _) = measured(&mut two, block(&header_one, "P"));
    assert_eq!(kind(&got.expect_err("step 1")), "InvalidRequest");
    assert!(
        total < 1024,
        "step 1: a refused fetch allocated {total} bytes"
    );
}

/// The text decode writes the stored buffer from the header's text and allocates nothing else,
/// and the result wraps that buffer: an uncompressed block costs one block's bytes, where a
/// copy of the wrapped text without its white space would add twice that for Base16 and four
/// thirds of it for Base64, and a copy of the result would add one more.
fn an_uncompressed_fetch_allocates_one_buffer() {
    let data: Vec<u8> = (0..BLOCK).map(|i| (i % 251) as u8).collect();
    for (what, encoding, text) in [
        ("Base16", "hex", wrapped(&hex(&data))),
        ("Base64", "base64", wrapped(&base64(&data))),
    ] {
        let (mut r, h) = reader(
            &format!(
                r#"<Property id="P" type="String" location="embedded"><Data encoding="{encoding}">{text}</Data></Property>"#
            ),
            Limits::default(),
        );
        let (got, total, _) = measured(&mut r, block(&h, "P"));
        let got = got.expect(what);
        assert_eq!(got.as_slice(), data.as_slice(), "{what}");
        println!("{what}, uncompressed: {total} bytes allocated for a {BLOCK}-byte block");
        assert!(
            total < BLOCK + 1024,
            "{what}: a {BLOCK}-byte block cost {total} bytes"
        );
    }
}

/// A compressed, shuffled fetch allocates at most three buffers, stored, decompressed and
/// unshuffled, each no larger than its charge; and the reader keeps none of them once the
/// caller drops the result, only its codec state.
fn a_shuffled_fetch_allocates_at_most_three_buffers_and_keeps_none() {
    let data: Vec<u8> = (0..BLOCK).map(|i| (i % 251) as u8).collect();
    let stored = zlib(&shuffle(&data, 8));
    let (mut r, h) = reader(
        &format!(
            r#"<Property id="P" type="UI8Vector" length="{BLOCK}" compression="zlib+sh:{BLOCK}:8" location="inline:base64">{}</Property>"#,
            base64(&stored)
        ),
        Limits::default(),
    );
    alloc::reset();
    let got = r.read_property_block(block(&h, "P")).expect("the fetch");
    let (total, peak) = (alloc::total(), alloc::peak());
    assert_eq!(got.as_slice(), data.as_slice());
    let charge = BLOCK.max(stored.len());
    println!(
        "zlib+sh: {total} bytes allocated, {peak} at the peak, for a charge of {charge} bytes"
    );
    assert!(
        total < 3 * charge + SLACK,
        "a shuffled fetch allocated {total} bytes against three buffers of {charge}"
    );
    drop(got);
    // What stays is the reader's zlib state, which every later fetch reuses (see
    // `a_compressed_fetch_reuses_the_codec_state`), and none of the block: one of its buffers
    // is four times this allowance.
    let kept = alloc::live();
    println!("zlib+sh: {kept} bytes still live after the result is dropped");
    assert!(
        kept < SLACK as isize,
        "the reader keeps {kept} bytes of a fetch the caller dropped"
    );
}

/// An attachment: admitted, it costs the one buffer its stored bytes are read into, which the
/// result wraps; refused before its read, by its placement (step 3), by the per-block cap (step
/// 4), as behind a sequential cursor (step 5) or by the total (step 6), it costs no block
/// buffer.
fn an_attached_fetch_allocates_its_stored_buffer_or_nothing() {
    let data: Vec<u8> = (0..BLOCK).map(|i| (i % 251) as u8).collect();
    let bytes = Unit::new()
        .attached_blocks(
            r#"<Image geometry="4:3:1" sampleFormat="UInt16" {loc}><Property id="P" type="String" {loc1}/></Image>"#,
            vec![le_u16(&samples()), data.clone()],
        )
        .build();
    let mut short = bytes.clone();
    short.pop();
    let open = |bytes: &[u8], limits: Limits| {
        let mut reader = astroframe::DecodeOptions::default()
            .with_limits(limits)
            .seekable(Cursor::new(bytes.to_vec()))
            .expect("the unit constructs");
        assert!(reader.next_image().expect("the walk advances"));
        let header = reader.current_header().expect("the image");
        (reader, header)
    };

    let (mut r, h) = open(&bytes, Limits::default());
    let (got, total, _) = measured(&mut r, block(&h, "P"));
    assert_eq!(got.expect("the fetch").as_slice(), data.as_slice());
    println!("attached, uncompressed: {total} bytes allocated for a {BLOCK}-byte block");
    assert!(
        total < BLOCK + 1024,
        "attached: a {BLOCK}-byte block cost {total} bytes"
    );

    for (what, bytes, limits) in [
        ("step 3, past the source's end", &short, Limits::default()),
        (
            "step 4, the per-block cap",
            &bytes,
            Limits::default().with_property_block_bytes(BLOCK as u64 - 1),
        ),
        (
            "step 6, the total",
            &bytes,
            Limits::default().with_property_blocks_total_bytes(BLOCK as u64 - 1),
        ),
    ] {
        let (mut r, h) = open(bytes, limits);
        let (got, total, _) = measured(&mut r, block(&h, "P"));
        got.expect_err(what);
        println!("attached, {what}: {total} bytes allocated");
        assert!(
            total < 1024,
            "attached, {what}: a refused fetch allocated {total} bytes"
        );
    }

    let mut r = Reader::sequential(Cursor::new(bytes)).expect("the unit constructs");
    assert!(r.next_image().expect("the walk advances"));
    let h = r.current_header().expect("the image");
    drop(
        r.read_property_block(block(&h, "P"))
            .expect("ahead of the cursor"),
    );
    let (got, total, _) = measured(&mut r, block(&h, "P"));
    assert_eq!(kind(&got.expect_err("behind the cursor")), "Unsupported");
    println!("attached, step 5, behind a sequential cursor: {total} bytes allocated");
    assert!(
        total < 1024,
        "attached, step 5: a refused fetch allocated {total} bytes"
    );
}

/// A zstd frame of `data` in `Raw_Block`s, declaring `2^(10 + exponent)` bytes of window and
/// no content size, so the window is the declared one rather than the data's length.
fn zstd_windowed(data: &[u8], exponent: u8) -> Vec<u8> {
    let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0x00, exponent << 3];
    let chunks: Vec<&[u8]> = data.chunks(128 << 10).collect();
    for (i, chunk) in chunks.iter().enumerate() {
        let last = u32::from(i + 1 == chunks.len());
        let header = ((chunk.len() as u32) << 3) | last; // Raw_Block
        frame.extend_from_slice(&header.to_le_bytes()[..3]);
        frame.extend_from_slice(chunk);
    }
    frame
}

/// The window the zstd fixtures declare, far below the block sizes measured, so that a decoder
/// buffer the block sizes shows as a multiple of it.
const ZSTD_WINDOW: usize = 128 << 10;

/// The largest block a zstd frame holds, `Block_Maximum_Size` (RFC 8878 §3.1.1.2.3): the
/// decoder holds one beside its window to decode it.
const ZSTD_BLOCK_MAX: usize = 128 << 10;

/// A compressed block fetched again reuses the reader's codec state: the state is built once
/// per reader, not once per fetch, since a block reached through many references is fetched
/// once per occurrence and the total cap charges a small block next to nothing.
///
/// What the reader keeps is the state and nothing of the bytes, and the codec bounds it, never
/// the block: the same for a 256 KiB block as for a 4 MiB one. A zlib state is about 43 KB.
/// A zstd decoder keeps the window the frame declares and the one zstd block it decodes beside
/// it. LZ4 has no state at all. Built on the first fetch, the state is reused by every later
/// one, which then allocates its buffers only.
fn a_compressed_fetch_reuses_the_codec_state() {
    let exponent = (ZSTD_WINDOW.trailing_zeros() - 10) as u8;
    let mut kept_by_size = Vec::new();
    for size in [BLOCK, 4 << 20] {
        let data: Vec<u8> = (0..size).map(|i| (i % 7) as u8).collect();
        let mut kept_by_codec = Vec::new();
        for (codec, stored, bound) in [
            ("zlib", zlib(&data), SLACK),
            (
                "zstd",
                zstd_windowed(&data, exponent),
                ZSTD_WINDOW + ZSTD_BLOCK_MAX + SLACK,
            ),
            ("lz4", lz4(&data), 1),
        ] {
            let (mut r, h) = reader(
                &format!(
                    r#"<Property id="P" type="UI8Vector" length="{size}" compression="{codec}:{size}" location="inline:base64">{}</Property>"#,
                    base64(&stored)
                ),
                Limits::default(),
            );
            let charge = size.max(stored.len());
            // Printed after the fetches rather than between them: captured output is a buffer
            // the harness grows on this thread, which the live count would charge to the
            // reader.
            let (mut totals, mut kept) = (Vec::with_capacity(4), Vec::with_capacity(4));
            alloc::reset();
            for fetch in 1..=4 {
                let before = alloc::total();
                let got = r.read_property_block(block(&h, "P")).expect("the fetch");
                totals.push(alloc::total() - before);
                assert_eq!(got.as_slice(), data.as_slice(), "{codec}, fetch {fetch}");
                drop(got);
                kept.push(alloc::live());
            }
            for (fetch, (&total, &live)) in (1..).zip(totals.iter().zip(&kept)) {
                println!(
                    "{codec}, {size}-byte block, fetch {fetch}: {total} bytes allocated for a \
                     charge of {charge}, {live} kept by the reader"
                );
                assert!(
                    total < 3 * charge + bound,
                    "{codec}, fetch {fetch}: {total} bytes against three buffers of {charge} and \
                     its codec state"
                );
                // Settled, a fetch allocates its two buffers, the stored bytes the text decodes
                // to and the decompressed block, and nothing else: no codec state.
                let buffers = stored.len() + size;
                if fetch > 1 {
                    assert!(
                        total < buffers + 1024,
                        "{codec}, fetch {fetch}: {total} bytes against its {buffers} bytes of \
                         buffers, so the codec state was built again"
                    );
                }
            }
            let retained = kept[0];
            assert!(
                kept.iter().all(|&k| k == retained),
                "{codec}: what the reader keeps grew after its first fetch: {kept:?}"
            );
            assert!(
                retained < bound as isize,
                "{codec}: the reader keeps {retained} bytes after fetching a {size}-byte block, \
                 above the {bound} its codec bounds"
            );
            kept_by_codec.push(retained);
        }
        kept_by_size.push(kept_by_codec);
    }
    assert_eq!(
        kept_by_size[0], kept_by_size[1],
        "what the reader keeps (zlib, zstd, LZ4) grew with the block"
    );
}

#[test]
fn a_property_block_fetch_allocates_what_limits_states() {
    a_refused_fetch_allocates_no_block_buffer();
    an_uncompressed_fetch_allocates_one_buffer();
    a_shuffled_fetch_allocates_at_most_three_buffers_and_keeps_none();
    an_attached_fetch_allocates_its_stored_buffer_or_nothing();
    a_compressed_fetch_reuses_the_codec_state();
}
