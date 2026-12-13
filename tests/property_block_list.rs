//! `Reader::read_property_blocks`: a list of properties fetched in one call. Graded through the
//! public API.
//!
//! The criterion here, by name: *A list is fetched in one call*. The call is the per-block fetch
//! repeated, so every rule it is graded against here is one `read_property_block` already keeps:
//! what this file asserts is which fetches the call makes, in what order, and what it leaves in
//! the caller's list.
//!
//! The file names nothing of the `write` feature, and runs under `read` and `xisf` alone, which
//! is how the criterion's last clause is graded:
//!
//! ```sh
//! cargo test --locked --no-default-features --features read,xisf --test property_block_list
//! ```
//!
//! Every fixture is built byte by byte here, through `common::xisf`'s builder, and byte buffers
//! are compared exactly.

#![cfg(all(feature = "read", feature = "xisf"))]
#![forbid(unsafe_code)]

mod common;

use std::io::Cursor;

use astroframe::{DecodeOptions, Header, Limits, Property, PropertyValue, Reader, Source};
use common::xisf::{PropertyBlock as Fixture, Stored, Unit, le_u16, samples};
use common::{RecordingRead, kind};

/// The pixel attributes every fixture's image carries; `samples()` is its data.
const IMAGE: &str = r#"geometry="4:3:1" sampleFormat="UInt16""#;

/// `len` bytes that say which block they are.
fn bytes_of(tag: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| tag ^ i as u8).collect()
}

fn first_image<S: Source>(reader: &mut Reader<S>) -> Header {
    assert!(reader.next_image().expect("the walk advances"), "one image");
    reader.current_header().expect("the advanced position")
}

fn seekable(bytes: Vec<u8>, limits: Limits) -> (Reader<impl Source>, Header) {
    let mut reader = DecodeOptions::default()
        .with_limits(limits)
        .seekable(Cursor::new(bytes))
        .expect("the unit constructs");
    let header = first_image(&mut reader);
    (reader, header)
}

fn sequential(bytes: Vec<u8>, limits: Limits) -> (Reader<impl Source>, Header) {
    let mut reader = DecodeOptions::default()
        .with_limits(limits)
        .sequential(Cursor::new(bytes))
        .expect("the unit constructs");
    let header = first_image(&mut reader);
    (reader, header)
}

/// A copy of `header`'s properties, the list a caller owns.
fn list(header: &Header) -> Vec<Property> {
    header.properties().iter().cloned().collect()
}

fn find<'a>(properties: &'a [Property], id: &str) -> &'a Property {
    properties
        .iter()
        .find(|p| p.id() == id)
        .unwrap_or_else(|| panic!("{id} is in the list"))
}

/// Whether the value of `id` is still the header's `Block`, or has been replaced by `Bytes`.
fn state(properties: &[Property], id: &str) -> &'static str {
    match find(properties, id).value() {
        PropertyValue::Block(_) => "Block",
        PropertyValue::Bytes(_) => "Bytes",
        other => panic!("{id}: {other:?}"),
    }
}

/// Every read a recording source logged that overlaps `range`.
fn reads_of(reads: &[std::ops::Range<u64>], range: std::ops::Range<u64>) -> usize {
    reads
        .iter()
        .filter(|r| r.start < range.end && range.start < r.end)
        .count()
}

// ------------------------------------------------------------------ the list

/// One image carrying a property of every kind of value: a `Text` value, attached blocks,
/// blocks held in the header (inline and embedded) and an `Unavailable` value, with `format` and
/// `comment` on one block.
fn every_kind_of_value() -> Vec<u8> {
    Unit::new()
        .attached_blocks(
            &format!(
                concat!(
                    r#"<Image {} {{loc}}>"#,
                    r#"<Property id="T" type="Float64" value="1.5" comment="text"/>"#,
                    r#"<Property id="A" type="UI16Vector" length="4" format="%d" comment="attached" {{loc1}}/>"#,
                    r#"<Property id="U" type="String" location="url(https://example.invalid/u)"/>"#,
                    r#"<Property id="H" type="String" location="inline:hex">696e6c696e65</Property>"#,
                    r#"<Property id="E" type="I8Matrix" rows="2" columns="2" location="embedded"><Data encoding="base64">AQIDBA==</Data></Property>"#,
                    r#"<Property id="B" type="String" {{loc2}}/>"#,
                    r#"</Image>"#,
                ),
                IMAGE
            ),
            vec![le_u16(&samples()), bytes_of(0xa0, 8), bytes_of(0xb0, 5)],
        )
        .build()
}

/// Criterion *A list is fetched in one call*: `read_property_blocks` over a copy of a header's
/// properties leaves every `Block` value as `Bytes` equal to what `read_property_block` returns
/// for it, and every other value, and every identifier, type, format, comment and scope, as it
/// was. A second call over the same list fetches nothing: no value is a `Block` any more, and a
/// `Text`, `Bytes` or `Unavailable` value is left as it is, which a sequential source, on which a
/// second fetch of an attachment is refused, shows.
#[test]
fn a_list_is_fetched_in_one_call() {
    let bytes = every_kind_of_value();

    let (mut reader, header) = sequential(bytes.clone(), Limits::default());
    let original = list(&header);
    assert_eq!(original.len(), 6);
    let mut properties = original.clone();
    reader
        .read_property_blocks(&mut properties)
        .expect("every block fetches");

    // What `read_property_block` returns for each, from a reader of its own.
    let (mut single, single_header) = seekable(bytes, Limits::default());
    assert_eq!(
        list(&single_header),
        original,
        "the two readers report alike"
    );
    for (before, after) in original.iter().zip(&properties) {
        let id = before.id();
        assert_eq!(after.id(), id);
        assert_eq!(after.property_type(), before.property_type(), "{id}");
        assert_eq!(after.format(), before.format(), "{id}");
        assert_eq!(after.comment(), before.comment(), "{id}");
        assert_eq!(after.scope(), before.scope(), "{id}");
        match before.value() {
            PropertyValue::Block(_) => {
                let theirs = single_header
                    .property(id)
                    .unwrap()
                    .value()
                    .as_block()
                    .unwrap();
                let want = single
                    .read_property_block(theirs)
                    .expect("the single fetch");
                assert_eq!(after.value().as_bytes(), Some(&want), "{id}");
            }
            other => assert_eq!(after.value(), other, "{id}"),
        }
    }
    assert_eq!(find(&properties, "T").value().as_str(), Some("1.5"));
    assert!(matches!(
        find(&properties, "U").value(),
        PropertyValue::Unavailable(_)
    ));
    assert_eq!(
        find(&properties, "A")
            .value()
            .as_bytes()
            .unwrap()
            .as_slice(),
        bytes_of(0xa0, 8)
    );
    assert_eq!(
        find(&properties, "E")
            .value()
            .as_bytes()
            .unwrap()
            .as_slice(),
        [1, 2, 3, 4]
    );

    // Again over the filled list: the attachments lie behind this sequential source's cursor,
    // so a fetch of either would be refused.
    let filled = properties.clone();
    reader
        .read_property_blocks(&mut properties)
        .expect("nothing left to fetch");
    assert_eq!(properties, filled);
    // The header is a snapshot the call does not touch.
    assert_eq!(list(&reader.current_header().unwrap()), original);
}

/// A list without a block, the other values of a header or an empty list, fetches nothing and
/// succeeds.
#[test]
fn a_list_without_a_block_fetches_nothing() {
    let (mut reader, header) = seekable(every_kind_of_value(), Limits::default());
    let mut none: Vec<Property> = list(&header)
        .into_iter()
        .filter(|p| p.value().as_block().is_none())
        .collect();
    assert_eq!(none.len(), 2, "the Text and the Unavailable value");
    let before = none.clone();
    reader
        .read_property_blocks(&mut none)
        .expect("nothing to fetch");
    assert_eq!(none, before);
    reader.read_property_blocks(&mut []).expect("an empty list");
}

// ------------------------------------------------------------------ the order

/// One image whose properties name their attachments in descending position: `Z` is attached
/// last and listed first. `H` is held in the header, listed after them.
fn descending() -> Vec<u8> {
    Unit::new()
        .attached_blocks(
            &format!(
                concat!(
                    r#"<Image {} {{loc}}>"#,
                    r#"<Property id="Z" type="String" {{loc3}}/>"#,
                    r#"<Property id="Y" type="String" {{loc2}}/>"#,
                    r#"<Property id="X" type="String" {{loc1}}/>"#,
                    r#"<Property id="H" type="String" location="inline:hex">68</Property>"#,
                    r#"</Image>"#,
                ),
                IMAGE
            ),
            vec![
                le_u16(&samples()),
                bytes_of(0x10, 4),
                bytes_of(0x20, 4),
                bytes_of(0x30, 4),
            ],
        )
        .build()
}

/// Criterion *A list is fetched in one call*: on a sequential source, a list that names its
/// attachments in descending position reads them all, the call taking them in ascending
/// `position()` whatever the list order. The skipped-block cap at the pixel block's size shows
/// nothing is discarded past it: each attachment starts where the one before it ends.
#[test]
fn a_list_naming_its_attachments_in_descending_position_reads_them_all() {
    let mut limits = Limits::default();
    limits.skipped_block_bytes = 24;
    let (mut reader, header) = sequential(descending(), limits);
    let mut properties = list(&header);
    let positions: Vec<Option<u64>> = properties
        .iter()
        .map(|p| p.value().as_block().unwrap().position())
        .collect();
    assert!(positions[0] > positions[1] && positions[1] > positions[2]);
    reader
        .read_property_blocks(&mut properties)
        .expect("ascending order reaches every attachment");
    for (id, tag) in [("X", 0x10), ("Y", 0x20), ("Z", 0x30)] {
        assert_eq!(
            find(&properties, id).value().as_bytes().unwrap().as_slice(),
            bytes_of(tag, 4),
            "{id}"
        );
    }
    assert_eq!(
        find(&properties, "H")
            .value()
            .as_bytes()
            .unwrap()
            .as_slice(),
        b"h"
    );
}

/// Criterion *A list is fetched in one call*: the blocks held in the header are fetched first,
/// in list order, then the attachments in ascending position, which the first failure shows:
/// the values fetched before it are `Bytes` and the rest are still `Block`. A held block that
/// fails stops the call before any attachment listed ahead of it; an attachment that fails
/// stops it before one listed ahead of it at a later position.
#[test]
fn the_held_blocks_come_first_then_the_attachments_in_ascending_position() {
    let bad_held = r#"<Property id="Bad" type="String" location="inline:hex">6</Property>"#;
    let fixture = |held: &str, x: &str| {
        Unit::new()
            .attached_blocks(
                &format!(
                    concat!(
                        r#"<Image {} {{loc}}>"#,
                        r#"<Property id="Z" type="String" {{loc2}}/>"#,
                        r#"<Property id="X" {} {{loc1}}/>"#,
                        r#"<Property id="G" type="String" location="inline:hex">67</Property>"#,
                        "{}",
                        r#"</Image>"#,
                    ),
                    IMAGE, x, held
                ),
                vec![le_u16(&samples()), bytes_of(0x10, 4), bytes_of(0x30, 4)],
            )
            .build()
    };

    // A failing held block, listed after both attachments, is fetched before either.
    let (mut reader, header) = seekable(fixture(bad_held, r#"type="String""#), Limits::default());
    let mut properties = list(&header);
    let err = reader
        .read_property_blocks(&mut properties)
        .expect_err("the held block is malformed");
    assert_eq!(kind(&err), "Malformed", "{err}");
    assert_eq!(state(&properties, "G"), "Bytes", "held, listed before it");
    assert_eq!(state(&properties, "Bad"), "Block");
    assert_eq!(state(&properties, "Z"), "Block");
    assert_eq!(state(&properties, "X"), "Block");

    // A failing attachment at the lower position, listed after one at a higher position, is
    // fetched first.
    let (mut reader, header) = seekable(
        fixture("", r#"type="UI8Vector" length="5""#),
        Limits::default(),
    );
    let mut properties = list(&header);
    let err = reader
        .read_property_blocks(&mut properties)
        .expect_err("X contradicts its dimensions");
    assert_eq!(kind(&err), "Malformed", "{err}");
    assert_eq!(state(&properties, "G"), "Bytes");
    assert_eq!(state(&properties, "X"), "Block");
    assert_eq!(
        state(&properties, "Z"),
        "Block",
        "listed first, at a later position"
    );
}

// ------------------------------------------------------------------ sharing

/// A unit whose root-level property `R`, attached, is reached by `refs` `<Reference>` elements
/// in each of `images` images.
fn referenced(images: usize, refs: usize, r: &[u8]) -> Vec<u8> {
    let mut unit = Unit::new().attached(
        r#"<Property uid="r" id="R" type="String" {loc}/>"#,
        r.to_vec(),
    );
    for _ in 0..images {
        unit = unit.attached(
            &format!(
                "<Image {IMAGE} {{loc}}>{}</Image>",
                r#"<Reference ref="r"/>"#.repeat(refs)
            ),
            le_u16(&samples()),
        );
    }
    unit.build()
}

/// Criterion *A list is fetched in one call*: values that share one description, occurrences
/// of one referenced element, are fetched once and share the result. One read, shown by a
/// read-recording source; one charge, shown under a total cap equal to the block's size; and
/// on a sequential source, where a second fetch would lie behind the cursor, every occurrence
/// filled.
#[test]
fn values_sharing_one_description_cost_one_read_and_one_charge() {
    let r = bytes_of(0x77, 16);
    let bytes = referenced(1, 3, &r);
    let limits = Limits::default().with_property_blocks_total_bytes(16);

    let (source, reads) = RecordingRead::new(Cursor::new(bytes.clone()));
    let mut reader = DecodeOptions::default()
        .with_limits(limits)
        .seekable(source)
        .expect("the unit constructs");
    let header = first_image(&mut reader);
    let mut properties = list(&header);
    assert_eq!(properties.len(), 3, "one property per reference");
    let at = properties[0]
        .value()
        .as_block()
        .unwrap()
        .position()
        .unwrap();
    let before = reads_of(&reads.borrow(), at..at + 16);
    reader
        .read_property_blocks(&mut properties)
        .expect("one charge within the total");
    assert_eq!(
        reads_of(&reads.borrow(), at..at + 16) - before,
        1,
        "one read"
    );
    let first = properties[0].value().as_bytes().unwrap();
    assert_eq!(first.as_slice(), r.as_slice());
    for p in &properties[1..] {
        let bytes = p.value().as_bytes().unwrap();
        assert_eq!(bytes, first);
        assert_eq!(
            bytes.as_slice().as_ptr(),
            first.as_slice().as_ptr(),
            "the result is shared, not fetched again"
        );
    }
    // The total is spent: a fetch of the same block now trips it.
    let err = reader
        .read_property_block(
            header
                .properties()
                .get(0)
                .unwrap()
                .value()
                .as_block()
                .unwrap(),
        )
        .expect_err("a second charge");
    assert_eq!(kind(&err), "LimitExceeded", "{err}");

    let (mut reader, header) = sequential(bytes, limits);
    let mut properties = list(&header);
    reader
        .read_property_blocks(&mut properties)
        .expect("one fetch on a forward-only source");
    assert!(properties.iter().all(|p| p.value().as_bytes().is_some()));
}

/// Criterion *A list is fetched in one call*: an attached block two lists share, the
/// occurrences of one root-level element in two images, fetched by one call for each list,
/// costs two reads and two charges on a seekable source; on a sequential source the second
/// call returns `Unsupported`, the block lying behind the cursor, and leaves its list as it was.
#[test]
fn a_block_two_lists_share_is_fetched_by_each_call() {
    let r = bytes_of(0x55, 16);
    let bytes = referenced(2, 1, &r);
    // Two reads.
    let (source, reads) = RecordingRead::new(Cursor::new(bytes.clone()));
    let mut reader = Reader::seekable(source).expect("the unit constructs");
    let mut one = list(&first_image(&mut reader));
    let mut two = list(&first_image(&mut reader));
    let at = one[0].value().as_block().unwrap().position().unwrap();
    let before = reads_of(&reads.borrow(), at..at + 16);
    reader
        .read_property_blocks(&mut one)
        .expect("the first list");
    reader
        .read_property_blocks(&mut two)
        .expect("the second list");
    assert_eq!(
        reads_of(&reads.borrow(), at..at + 16) - before,
        2,
        "two reads"
    );
    assert_eq!(one, two);

    // Two charges: under a total of one block the second call trips it, and under two both
    // read.
    for (total, second) in [(16, Some("LimitExceeded")), (32, None)] {
        let mut reader = DecodeOptions::default()
            .with_limits(Limits::default().with_property_blocks_total_bytes(total))
            .seekable(Cursor::new(bytes.clone()))
            .expect("the unit constructs");
        let mut one = list(&first_image(&mut reader));
        let mut two = list(&first_image(&mut reader));
        reader
            .read_property_blocks(&mut one)
            .expect("the first list");
        match (reader.read_property_blocks(&mut two), second) {
            (Ok(()), None) => {}
            (Err(e), Some(want)) => assert_eq!(kind(&e), want, "total {total}: {e}"),
            (got, want) => panic!("total {total}: got {got:?}, wanted {want:?}"),
        }
    }

    // On a sequential source, the second call finds the block behind the cursor.
    let mut reader = Reader::sequential(Cursor::new(bytes)).expect("the unit constructs");
    let mut one = list(&first_image(&mut reader));
    reader
        .read_property_blocks(&mut one)
        .expect("the first list");
    let header = first_image(&mut reader);
    let mut two = list(&header);
    let err = reader
        .read_property_blocks(&mut two)
        .expect_err("behind the cursor");
    assert_eq!(kind(&err), "Unsupported", "{err}");
    assert_eq!(two, list(&header), "the list is as it was");
}

// ------------------------------------------------------------------ failures

/// Criterion *A list is fetched in one call*: a failing block makes the call return the error
/// `read_property_block` returns for that block, with the values fetched before it replaced and
/// the rest still `Block`. Each fetch is validated, capped and charged as the single fetch is.
/// A description from another reader is `InvalidRequest`, on an XISF reader over the same bytes
/// and on a FITS reader alike.
#[test]
fn a_failing_block_ends_the_call_with_its_error() {
    // `A`, `B` and `C` attached in that order, `B` over a per-block cap of 8.
    let bytes = Unit::new()
        .image_with_properties(
            IMAGE,
            le_u16(&samples()),
            &[
                Fixture::new(
                    r#"id="A" type="String""#,
                    &bytes_of(0xa0, 8),
                    Stored::Attachment,
                ),
                Fixture::new(
                    r#"id="B" type="String""#,
                    &bytes_of(0xb0, 9),
                    Stored::Attachment,
                ),
                Fixture::new(
                    r#"id="C" type="String""#,
                    &bytes_of(0xc0, 8),
                    Stored::Attachment,
                ),
            ],
        )
        .build();
    let limits = Limits::default().with_property_block_bytes(8);
    let (mut reader, header) = seekable(bytes.clone(), limits);
    let mut properties = list(&header);
    let err = reader
        .read_property_blocks(&mut properties)
        .expect_err("B is over the cap");
    let (mut single, single_header) = seekable(bytes.clone(), limits);
    let want = single
        .read_property_block(
            single_header
                .property("B")
                .unwrap()
                .value()
                .as_block()
                .unwrap(),
        )
        .expect_err("B alone");
    assert_eq!(kind(&err), kind(&want));
    assert_eq!(
        err.to_string(),
        want.to_string(),
        "the single fetch's error"
    );
    assert_eq!(state(&properties, "A"), "Bytes");
    assert_eq!(state(&properties, "B"), "Block");
    assert_eq!(state(&properties, "C"), "Block");
    // A caller who goes on past the failed block fetches each of the rest itself.
    let c = properties[2].value().as_block().unwrap().clone();
    assert_eq!(
        reader.read_property_block(&c).expect("C").as_slice(),
        bytes_of(0xc0, 8)
    );

    // Another reader's list.
    let (mut other, _) = seekable(bytes, Limits::default());
    let mut properties = list(&header);
    let err = other
        .read_property_blocks(&mut properties)
        .expect_err("another reader's descriptions");
    assert_eq!(kind(&err), "InvalidRequest", "{err}");
    assert_eq!(properties, list(&header), "nothing replaced");

    #[cfg(feature = "fits")]
    {
        let fits = common::file(&[common::unsigned_2x2()]);
        let mut reader = Reader::seekable(Cursor::new(fits)).expect("the FITS file opens");
        let err = reader
            .read_property_blocks(&mut properties)
            .expect_err("a FITS reader reports no property block");
        assert_eq!(kind(&err), "InvalidRequest", "{err}");
    }
}
