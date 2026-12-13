//! The fetch of an attached property block: what only an attachment reaches. Its placement in
//! the file, the source it is read from, and the cursor that source shares with the pixel
//! blocks. Graded through the public API.
//!
//! The criteria here, by name: *The forward-only rule*, *Header-only decode reads no property
//! block* (its truncated half, for an attached block), and *Every fetch error has its class, in
//! the stated order* for the cells of the fetch error table and the pairs of validation steps
//! that only an attachment reaches. What an attachment shares with a block held in the header
//! (its bytes under every stored form, the empty block, the checksum) is graded beside the held
//! forms in `tests/property_block_fetch.rs`.
//!
//! Every fixture is built byte by byte here, through `common::xisf`'s builder, and byte buffers
//! are compared exactly.

// The reading API exists under `read`, and only an XISF reader reports a property.
#![cfg(all(feature = "read", feature = "xisf"))]
#![forbid(unsafe_code)]

mod common;

use std::io::Cursor;

use astroframe::{DecodeOptions, Header, Limits, PropertyBlock, Reader, Source};
use common::xisf::{
    PREAMBLE, PropertyBlock as Property, Stored, Unit, expected_u16, le_u16, samples,
};
use common::{FailingRead, RecordingRead, assert_same_bits, kind};

/// The pixel attributes every fixture's image carries; `samples()` is its data, 24 bytes.
const IMAGE: &str = r#"geometry="4:3:1" sampleFormat="UInt16""#;

/// The bytes of the pixel block, which every fixture attaches first.
const PIXEL_BYTES: u64 = 24;

// ------------------------------------------------------------------ fixtures

/// `len` bytes that say which block they are.
fn bytes_of(tag: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| tag ^ i as u8).collect()
}

/// An attached `UI8Vector` property `id` holding `bytes`.
fn attached(id: &str, bytes: &[u8]) -> Property {
    Property::new(
        &format!(r#"id="{id}" type="UI8Vector" length="{}""#, bytes.len()),
        bytes,
        Stored::Attachment,
    )
}

/// The unit most tests read: the pixel block, then attachments `A`, `B` and `C` of 16 bytes
/// each in that order, and `H`, held inline in the header.
fn three_attachments() -> Unit {
    Unit::new().image_with_properties(
        IMAGE,
        le_u16(&samples()),
        &[
            attached("A", &bytes_of(0xa0, 16)),
            attached("B", &bytes_of(0xb0, 16)),
            attached("C", &bytes_of(0xc0, 16)),
            Property::new(r#"id="H" type="String""#, b"held", Stored::InlineBase64),
        ],
    )
}

/// The end of the header region of `unit`: the preamble and the declared XML header, which is
/// also where its first attachment, the pixel block, starts.
fn header_end(unit: &Unit) -> u64 {
    PREAMBLE as u64 + u64::from(unit.header_length())
}

/// `limits` with `skipped_block_bytes` at `bytes`: the field has no `with_*` setter, and
/// `Limits` is `#[non_exhaustive]`, so a test outside the crate writes the field.
fn skipping(mut limits: Limits, bytes: u64) -> Limits {
    limits.skipped_block_bytes = bytes;
    limits
}

fn first_image<S: Source>(reader: &mut Reader<S>) -> Header {
    assert!(reader.next_image().expect("the walk advances"), "one image");
    reader.current_header().expect("the advanced position")
}

fn sequential(bytes: Vec<u8>, limits: Limits) -> (Reader<impl Source>, Header) {
    let mut reader = DecodeOptions::default()
        .with_limits(limits)
        .sequential(Cursor::new(bytes))
        .expect("the unit constructs");
    let header = first_image(&mut reader);
    (reader, header)
}

fn seekable(bytes: Vec<u8>, limits: Limits) -> (Reader<impl Source>, Header) {
    let mut reader = DecodeOptions::default()
        .with_limits(limits)
        .seekable(Cursor::new(bytes))
        .expect("the unit constructs");
    let header = first_image(&mut reader);
    (reader, header)
}

fn block<'a>(header: &'a Header, id: &str) -> &'a PropertyBlock {
    header
        .property(id)
        .and_then(|p| p.value().as_block())
        .unwrap_or_else(|| panic!("{id} is a block"))
}

/// Fetch `id` and require its bytes.
#[track_caller]
fn fetches<S: Source>(reader: &mut Reader<S>, header: &Header, id: &str, want: &[u8]) {
    let got = reader
        .read_property_block(block(header, id))
        .unwrap_or_else(|e| panic!("{id}: {e}"));
    assert_eq!(got.as_slice(), want, "{id}");
}

/// Fetch `id` and require the error class `want`, returning the message.
#[track_caller]
fn refused<S: Source>(reader: &mut Reader<S>, header: &Header, id: &str, want: &str) -> String {
    match reader.read_property_block(block(header, id)) {
        Ok(bytes) => panic!(
            "{id}: fetched {} bytes, wanted {want}",
            bytes.as_slice().len()
        ),
        Err(e) => {
            assert_eq!(kind(&e), want, "{id}: {e}");
            e.to_string()
        }
    }
}

/// The image decodes to the samples every fixture stores.
#[track_caller]
fn pixels_decode<S: Source>(reader: &mut Reader<S>, what: &str) {
    let image = reader
        .read_image()
        .unwrap_or_else(|e| panic!("{what}: the image decodes: {e}"));
    assert_same_bits(&image.into_samples(), &expected_u16(&samples()), what);
}

// ------------------------------------------------------------------ sources

/// A seekable source supplies an attached block at any cursor position, in any order, and
/// repeatedly: before the pixels and after them, behind the cursor and ahead of it, and after
/// the walk has ended.
#[test]
fn a_seekable_source_fetches_an_attachment_at_any_cursor_in_any_order() {
    let (mut reader, header) = seekable(three_attachments().build(), Limits::default());
    let (a, b, c) = (bytes_of(0xa0, 16), bytes_of(0xb0, 16), bytes_of(0xc0, 16));
    fetches(&mut reader, &header, "C", &c);
    fetches(&mut reader, &header, "A", &a);
    fetches(&mut reader, &header, "C", &c);
    pixels_decode(&mut reader, "after fetches behind and ahead of the cursor");
    fetches(&mut reader, &header, "B", &b);
    fetches(&mut reader, &header, "A", &a);
    pixels_decode(&mut reader, "re-read after more fetches");
    assert!(!reader.next_image().expect("the walk ends"));
    fetches(&mut reader, &header, "B", &b);
}

/// Criterion *The forward-only rule*: on a sequential source an attachment ahead of the cursor
/// fetches, reached by read-and-discard. One behind it is `Unsupported`, with a reason naming
/// the block's offset and the cursor and pointing at a seekable source; the refusal reads
/// nothing and leaves the cursor where it was, which the next block, starting exactly there,
/// still reading shows. A block held in the header fetches after everything else has been read,
/// and the header taken before any fetch is the header taken after: each value is still the
/// `Block` it was, reachable or not.
#[test]
fn the_forward_only_rule() {
    let unit = three_attachments();
    let end = header_end(&unit);
    let (source, reads) = RecordingRead::new(Cursor::new(unit.build()));
    let mut reader = Reader::sequential(source).expect("the unit constructs");
    let before = first_image(&mut reader);
    let (a_at, c_at) = (end + PIXEL_BYTES, end + PIXEL_BYTES + 32);
    assert_eq!(block(&before, "A").position(), Some(a_at));
    assert_eq!(block(&before, "C").position(), Some(c_at));

    // B lies ahead, past the pixels and A.
    fetches(&mut reader, &before, "B", &bytes_of(0xb0, 16));

    // A lies behind. Nothing is read, and the reason says where each is.
    let recorded = reads.borrow().len();
    let reason = refused(&mut reader, &before, "A", "Unsupported");
    assert_eq!(reads.borrow().len(), recorded, "the refusal read nothing");
    assert!(
        reason.contains(&a_at.to_string()) && reason.contains(&c_at.to_string()),
        "the reason names the block's offset {a_at} and the cursor {c_at}: {reason}"
    );
    assert!(reason.contains("seekable"), "{reason}");
    // B again lies behind too: a fetch is repeatable only where the source can go back.
    refused(&mut reader, &before, "B", "Unsupported");

    // C starts exactly at the cursor, so a refusal that had read a byte would leave it behind.
    fetches(&mut reader, &before, "C", &bytes_of(0xc0, 16));

    // Everything after the header has been read or passed; the held block still fetches, and
    // does so again once the walk has ended.
    fetches(&mut reader, &before, "H", b"held");
    let after = reader.current_header().expect("the same position");
    assert_eq!(format!("{before:?}"), format!("{after:?}"));
    assert!(before.properties().iter().eq(after.properties().iter()));
    for id in ["A", "B", "C", "H"] {
        assert!(
            after.property(id).unwrap().value().as_block().is_some(),
            "{id}"
        );
    }
    assert!(!reader.next_image().expect("the walk ends"));
    fetches(&mut reader, &before, "H", b"held");
}

/// Criterion *The forward-only rule*: for a unit whose property attachments follow the pixel
/// block, on a sequential source, pixels then property blocks reads both, and property blocks
/// then pixels fails the pixel read as `Unsupported`, the pixel block lying behind the cursor.
/// A seekable source reads both in either order.
#[test]
fn pixels_then_property_blocks_read_both_and_the_reverse_fails_the_pixels() {
    let bytes = three_attachments().build();
    let (a, c) = (bytes_of(0xa0, 16), bytes_of(0xc0, 16));

    let (mut reader, header) = sequential(bytes.clone(), Limits::default());
    pixels_decode(&mut reader, "sequential, pixels first");
    fetches(&mut reader, &header, "A", &a);
    fetches(&mut reader, &header, "C", &c);

    let (mut reader, header) = sequential(bytes.clone(), Limits::default());
    fetches(&mut reader, &header, "A", &a);
    let err = reader
        .read_image()
        .expect_err("the pixel block lies behind the cursor");
    assert_eq!(kind(&err), "Unsupported", "{err}");

    let (mut reader, header) = seekable(bytes, Limits::default());
    fetches(&mut reader, &header, "C", &c);
    pixels_decode(&mut reader, "seekable, property blocks first");
}

/// A fetch the file or the source refuses before its read leaves the pixels readable on a
/// sequential source, where a moved cursor or a pixel read marked as begun would show: each
/// refusal below is followed by a decode of the image.
#[test]
fn a_refused_fetch_leaves_the_pixels_readable_on_a_sequential_source() {
    let unit = three_attachments();
    let bytes = unit.build();
    let other = {
        let (_, header) = sequential(bytes.clone(), Limits::default());
        block(&header, "A").clone()
    };
    // Another reader's description, refused at step 1.
    let (mut reader, _) = sequential(bytes.clone(), Limits::default());
    let err = reader
        .read_property_block(&other)
        .expect_err("another reader's");
    assert_eq!(kind(&err), "InvalidRequest", "{err}");
    pixels_decode(&mut reader, "after another reader's description");

    // Over the per-block cap at step 4, over the skipped-block cap at step 5 and over the
    // total at step 6.
    for (what, limits, want) in [
        (
            "the per-block cap",
            Limits::default().with_property_block_bytes(15),
            "LimitExceeded",
        ),
        (
            "the skipped-block cap",
            skipping(Limits::default(), PIXEL_BYTES - 1),
            "LimitExceeded",
        ),
        (
            "the total",
            Limits::default().with_property_blocks_total_bytes(15),
            "LimitExceeded",
        ),
    ] {
        let (mut reader, header) = sequential(bytes.clone(), limits);
        refused(&mut reader, &header, "A", want);
        pixels_decode(&mut reader, &format!("after a refusal by {what}"));
    }

    // A fetch of a block held in the header reads nothing from the source.
    let (mut reader, header) = sequential(bytes, Limits::default());
    fetches(&mut reader, &header, "H", b"held");
    pixels_decode(&mut reader, "after a held block's fetch");
}

// ------------------------------------------------------------------ the error table

/// A unit whose image carries `P`, a `String` of `size` bytes attached at the offset `place`
/// computes from the end of the header region, and nothing else attached but the pixel block.
///
/// The offset is in the header, so the header's length depends on its digit count: each count
/// is tried until the offset written has it.
fn placed(place: impl Fn(u64) -> u64, size: u64) -> Vec<u8> {
    let unit = |at: &str| {
        Unit::new().attached(
            &format!(
                r#"<Image {IMAGE} {{loc}}><Property id="P" type="String" location="attachment:{at}:{size}"/></Image>"#
            ),
            le_u16(&samples()),
        )
    };
    for digits in 1..=20 {
        let at = place(header_end(&unit(&"1".repeat(digits)))).to_string();
        if at.len() == digits {
            return unit(&at).build();
        }
    }
    panic!("no digit count holds the offset")
}

/// Criterion *Every fetch error has its class, in the stated order*: an attachment that starts
/// before the end of the header region (16 plus the declared header length) is `Malformed`,
/// through either source, and one that starts exactly there reads. The pixel block starts there
/// too, so the 4 bytes read are its first.
#[test]
fn an_attachment_inside_the_header_region_is_malformed() {
    for (what, place) in [
        ("at offset 0", (|_| 0) as fn(u64) -> u64),
        ("at the end of the preamble", |_| PREAMBLE as u64),
        ("one byte before the header region ends", |end| end - 1),
    ] {
        let bytes = placed(place, 4);
        let (mut reader, header) = seekable(bytes.clone(), Limits::default());
        refused(&mut reader, &header, "P", "Malformed");
        let (mut reader, header) = sequential(bytes, Limits::default());
        let reason = refused(&mut reader, &header, "P", "Malformed");
        assert!(reason.contains("header region"), "{what}: {reason}");
        pixels_decode(&mut reader, what);
    }
    let bytes = placed(|end| end, 4);
    let first = le_u16(&samples())[..4].to_vec();
    let (mut reader, header) = seekable(bytes.clone(), Limits::default());
    fetches(&mut reader, &header, "P", &first);
    let (mut reader, header) = sequential(bytes, Limits::default());
    fetches(&mut reader, &header, "P", &first);
}

/// Criterion *Every fetch error has its class, in the stated order*: an attachment that runs
/// past a known source length is `Malformed` before anything is read; through a sequential
/// source, which knows no length, the source ends inside the block, also `Malformed`. An
/// attachment whose end overflows the address space is `Malformed` through either.
#[test]
fn an_attachment_past_the_end_of_the_source_is_malformed() {
    let mut bytes = three_attachments().build();
    bytes.pop();

    let (source, reads) = RecordingRead::new(Cursor::new(bytes.clone()));
    let mut reader = Reader::seekable(source).expect("the unit constructs");
    let header = first_image(&mut reader);
    let recorded = reads.borrow().len();
    let reason = refused(&mut reader, &header, "C", "Malformed");
    assert_eq!(
        reads.borrow().len(),
        recorded,
        "refused before the read: {reason}"
    );
    fetches(&mut reader, &header, "B", &bytes_of(0xb0, 16));

    let (mut reader, header) = sequential(bytes, Limits::default());
    refused(&mut reader, &header, "C", "Malformed");

    let bytes = placed(|end| end, u64::MAX);
    let (mut reader, header) = seekable(bytes.clone(), Limits::default());
    refused(&mut reader, &header, "P", "Malformed");
    let (mut reader, header) = sequential(bytes, Limits::default());
    refused(&mut reader, &header, "P", "Malformed");
}

/// Criterion *Header-only decode reads no property block*: on the unit truncated after its
/// header, a fetch of an attached block is `Malformed` through either source, and one held in
/// the header still reads.
#[test]
fn an_attached_block_of_a_unit_truncated_after_its_header_is_malformed() {
    let prefix = three_attachments().build_header_only();
    let (mut reader, header) = seekable(prefix.clone(), Limits::default());
    refused(&mut reader, &header, "A", "Malformed");
    fetches(&mut reader, &header, "H", b"held");
    let (mut reader, header) = sequential(prefix, Limits::default());
    refused(&mut reader, &header, "A", "Malformed");
    fetches(&mut reader, &header, "H", b"held");
}

/// Criterion *Every fetch error has its class, in the stated order*: on a sequential source,
/// reaching an attachment that would discard more than the skipped-block cap is
/// `LimitExceeded`, the refusal leaving the cursor where it was, as the pixel block starting
/// there still decoding shows; at exactly the cap the attachment reads. A seekable source
/// moves its cursor without discarding, and the cap is not consulted.
#[test]
fn reaching_an_attachment_past_the_skipped_block_cap_is_limit_exceeded() {
    let bytes = three_attachments().build();
    let a = bytes_of(0xa0, 16);

    let (mut reader, header) =
        sequential(bytes.clone(), skipping(Limits::default(), PIXEL_BYTES - 1));
    refused(&mut reader, &header, "A", "LimitExceeded");
    pixels_decode(&mut reader, "after the refusal");
    fetches(&mut reader, &header, "A", &a);

    let (mut reader, header) = sequential(bytes.clone(), skipping(Limits::default(), PIXEL_BYTES));
    fetches(&mut reader, &header, "A", &a);

    let (mut reader, header) = seekable(bytes, skipping(Limits::default(), 0));
    fetches(&mut reader, &header, "C", &bytes_of(0xc0, 16));
}

/// Criterion *Every fetch error has its class, in the stated order*: a source that fails is
/// `Io`, with the caller's own error kind, whether it fails while the cursor is moved to the
/// block or inside the block.
#[test]
fn a_failing_source_is_io() {
    let unit = three_attachments();
    let end = header_end(&unit) as usize;
    let a_at = end + PIXEL_BYTES as usize;
    for (what, ok_bytes) in [
        ("while reaching the block", end + 10),
        ("inside the block", a_at + 4),
    ] {
        let source = FailingRead {
            data: unit.build(),
            pos: 0,
            ok_bytes,
        };
        let mut reader = Reader::sequential(source).expect("the header reads");
        let header = first_image(&mut reader);
        match reader.read_property_block(block(&header, "A")) {
            Err(astroframe::Error::Io(e)) => {
                assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{what}");
            }
            other => panic!("{what}: wanted Io, got {other:?}"),
        }
    }
}

/// Criterion *Every fetch error has its class, in the stated order*: the adjacent pairs of
/// validation steps an attachment reaches, each fixture carrying both faults and failing with
/// the earlier step's class. The sizes (step 3) before the per-block cap (step 4); the per-block
/// cap before the source (step 5, an attachment behind a sequential cursor); the source before
/// the total (step 6); and the total before the read (step 7, a source that ends inside the
/// block).
#[test]
fn adjacent_validation_steps_fail_with_the_earlier_steps_class() {
    // Pixels, then `Big` of 32 bytes and `Small` of 8.
    let unit = Unit::new().image_with_properties(
        IMAGE,
        le_u16(&samples()),
        &[
            attached("Big", &bytes_of(0x10, 32)),
            attached("Small", &bytes_of(0x20, 8)),
        ],
    );
    let bytes = unit.build();

    // 3-4: past the end of a known source length and over the per-block cap.
    let mut short = bytes.clone();
    short.truncate(short.len() - 9);
    let (mut reader, header) = seekable(
        short.clone(),
        Limits::default().with_property_block_bytes(16),
    );
    refused(&mut reader, &header, "Big", "Malformed");

    // 4-5: over the per-block cap and behind the cursor.
    let (mut reader, header) = sequential(
        bytes.clone(),
        Limits::default().with_property_block_bytes(16),
    );
    fetches(&mut reader, &header, "Small", &bytes_of(0x20, 8));
    refused(&mut reader, &header, "Big", "LimitExceeded");

    // 5-6: behind the cursor and over the total, which `Small` filled.
    let (mut reader, header) = sequential(
        bytes.clone(),
        Limits::default().with_property_blocks_total_bytes(8),
    );
    fetches(&mut reader, &header, "Small", &bytes_of(0x20, 8));
    refused(&mut reader, &header, "Big", "Unsupported");

    // 6-7: over the total and inside a source that ends inside the block.
    let (mut reader, header) = sequential(
        short,
        Limits::default().with_property_blocks_total_bytes(31),
    );
    refused(&mut reader, &header, "Big", "LimitExceeded");
}

/// The source check comes after everything the file alone decides: one file fails the same way
/// through a seekable source and through a sequential one whose cursor has passed the block,
/// for a fault at each of steps 1 to 4.
#[test]
fn the_file_decides_every_step_before_the_source() {
    let z = bytes_of(0x5a, 8);
    let fixture = |p: Property| {
        Unit::new()
            .image_with_properties(IMAGE, le_u16(&samples()), &[p, attached("Z", &z)])
            .build()
    };
    let data = bytes_of(0x33, 16);
    let cases: Vec<(&str, Vec<u8>, Limits, &str)> = vec![
        (
            "step 2, an unknown codec",
            fixture(Property::new(
                r#"id="P" type="String" compression="brotli:16""#,
                &data,
                Stored::Attachment,
            )),
            Limits::default(),
            "Unsupported",
        ),
        (
            "step 2, a compression that does not parse",
            fixture(Property::new(
                r#"id="P" type="String" compression="zlib:many""#,
                &data,
                Stored::Attachment,
            )),
            Limits::default(),
            "Malformed",
        ),
        (
            "step 3, the dimensions",
            fixture(Property::new(
                r#"id="P" type="UI8Vector" length="17""#,
                &data,
                Stored::Attachment,
            )),
            Limits::default(),
            "Malformed",
        ),
        (
            "step 4, the per-block cap",
            fixture(Property::new(
                r#"id="P" type="String""#,
                &data,
                Stored::Attachment,
            )),
            Limits::default().with_property_block_bytes(15),
            "LimitExceeded",
        ),
    ];
    for (what, bytes, limits, want) in cases {
        let (mut reader, header) = seekable(bytes.clone(), limits);
        refused(&mut reader, &header, "P", want);
        let (mut reader, header) = sequential(bytes.clone(), limits);
        fetches(&mut reader, &header, "Z", &z);
        let reason = refused(&mut reader, &header, "P", want);
        assert!(!reason.is_empty(), "{what}");
    }

    // Step 1: another reader's description, behind this reader's cursor.
    let bytes = fixture(Property::new(
        r#"id="P" type="String""#,
        &data,
        Stored::Attachment,
    ));
    let (_, theirs) = seekable(bytes.clone(), Limits::default());
    let (mut reader, header) = sequential(bytes, Limits::default());
    fetches(&mut reader, &header, "Z", &z);
    let err = reader
        .read_property_block(block(&theirs, "P"))
        .expect_err("another reader's");
    assert_eq!(kind(&err), "InvalidRequest", "{err}");
}

/// A fetch the source refuses is not admitted and charges nothing. Under a total of two blocks,
/// after one block is fetched and another refused as behind the cursor, and a third refused
/// over the skipped-block cap, the fourth still fits.
#[test]
fn a_refusal_by_the_source_charges_nothing() {
    let unit = Unit::new().image_with_properties(
        IMAGE,
        le_u16(&samples()),
        &[
            attached("A", &bytes_of(0xa0, 8)),
            attached("B", &bytes_of(0xb0, 8)),
            attached("Far", &bytes_of(0xf0, 64)),
            attached("D", &bytes_of(0xd0, 8)),
            attached("E", &bytes_of(0xe0, 8)),
        ],
    );
    let limits = skipping(Limits::default().with_property_blocks_total_bytes(16), 64);
    let (mut reader, header) = sequential(unit.build(), limits);
    fetches(&mut reader, &header, "B", &bytes_of(0xb0, 8));
    refused(&mut reader, &header, "A", "Unsupported");
    // `E` lies past `Far` and `D`, 72 bytes ahead.
    refused(&mut reader, &header, "E", "LimitExceeded");
    // `Far` is over the total; `D` is reached by discarding it, and still fits.
    refused(&mut reader, &header, "Far", "LimitExceeded");
    fetches(&mut reader, &header, "D", &bytes_of(0xd0, 8));
}
