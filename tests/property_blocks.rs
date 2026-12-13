//! Block-valued XISF properties as the header reports them: the description, the two reasons a
//! block is unavailable, and what the header phase costs. Graded through the public API.
//!
//! The criteria here, by name: *A block-valued property reports its description*,
//! *Header-only decode reads no property block* and *What is unavailable says why*. The fourth
//! criterion this step grades, *Header allocation keeps its bound*, measures the process's
//! allocator and so lives in `tests/header_alloc.rs`.
//!
//! Every fixture is built byte by byte here, through `common::xisf`'s builder, and byte buffers
//! are compared exactly.

// The reading API exists under `read`, and only an XISF reader reports a property.
#![cfg(all(feature = "read", feature = "xisf"))]
#![forbid(unsafe_code)]

mod common;

use std::io::Cursor;

use astroframe::{
    BlockDimensions, ByteOrder, Header, Property, PropertyBlock, PropertyType, PropertyUnavailable,
    PropertyValue, Reader,
};
use common::RecordingRead;
use common::xisf::{PREAMBLE, PropertyBlock as Fixture, Stored, Unit, decodes_to, le_u16, samples};

/// The pixel attributes every fixture's image carries; `samples()` is its data.
const IMAGE: &str = r#"geometry="4:3:1" sampleFormat="UInt16""#;

/// A one-image unit whose image carries `properties`.
fn unit(properties: &[Fixture]) -> Unit {
    Unit::new().image_with_properties(IMAGE, le_u16(&samples()), properties)
}

/// A one-image unit whose image carries `children` verbatim after its pixel block's element.
fn unit_with_children(children: &str) -> Unit {
    Unit::new().attached(
        &format!("<Image {IMAGE} {{loc}}>{children}</Image>"),
        le_u16(&samples()),
    )
}

/// Decode the one image and return its header, after checking the samples.
fn decoded(bytes: Vec<u8>, what: &str) -> Header {
    decodes_to(bytes, &samples(), what)
}

fn property<'a>(header: &'a Header, id: &str) -> &'a Property {
    header
        .property(id)
        .unwrap_or_else(|| panic!("property {id} is reported"))
}

fn block<'a>(header: &'a Header, id: &str) -> &'a PropertyBlock {
    property(header, id)
        .value()
        .as_block()
        .unwrap_or_else(|| panic!("{id} is a block: {:?}", property(header, id).value()))
}

/// Criterion *A block-valued property reports its description*: a vector, a matrix, a
/// `String` and a scalar type, in every location form, report a `Block` with the stated
/// dimensions and byte order, and an absent `byteOrder` reports `Little`. A `byteOrder` on a
/// single-byte type is reported as declared.
#[test]
fn a_block_valued_property_reports_its_description() {
    let cases: [(&str, &[u8], BlockDimensions, ByteOrder); 5] = [
        (
            r#"id="Vector" type="UI16Vector" length="2" byteOrder="big""#,
            &[0, 1, 0, 2],
            BlockDimensions::Vector { length: 2 },
            ByteOrder::Big,
        ),
        (
            r#"id="Matrix" type="F32Matrix" rows="1" columns="2""#,
            &[0, 0, 128, 63, 0, 0, 0, 64],
            BlockDimensions::Matrix {
                rows: 1,
                columns: 2,
            },
            ByteOrder::Little,
        ),
        (
            r#"id="String" type="String" byteOrder="little""#,
            b"hello",
            BlockDimensions::Unspecified,
            ByteOrder::Little,
        ),
        // Non-conforming (§11.1.5 requires a `value`), and reported as written.
        (
            r#"id="Scalar" type="Float64""#,
            &[0, 0, 0, 0, 0, 0, 240, 63],
            BlockDimensions::Unspecified,
            ByteOrder::Little,
        ),
        // §10.4 calls the order immaterial for a single-byte type; it is what the file says.
        (
            r#"id="Bytes" type="UI8Vector" length="3" byteOrder="big""#,
            &[7, 8, 9],
            BlockDimensions::Vector { length: 3 },
            ByteOrder::Big,
        ),
    ];
    for stored in Stored::ALL {
        let fixtures: Vec<Fixture> = cases
            .iter()
            .map(|(attrs, bytes, _, _)| Fixture::new(attrs, bytes, stored))
            .collect();
        let bytes = unit(&fixtures).build();
        let header = decoded(bytes.clone(), &format!("{stored:?}"));
        for (attrs, stored_bytes, dimensions, byte_order) in &cases {
            let id = attrs.split('"').nth(1).expect("each case names its id");
            let what = format!("{id}, {stored:?}");
            let block = block(&header, id);
            assert_eq!(block.dimensions(), *dimensions, "{what}");
            assert_eq!(block.byte_order(), *byte_order, "{what}");
            match (stored, block.position()) {
                // The position is the attachment's: the stored bytes are there.
                (Stored::Attachment, Some(position)) => {
                    let at = usize::try_from(position).expect("a small fixture");
                    assert_eq!(&bytes[at..at + stored_bytes.len()], *stored_bytes, "{what}");
                }
                (Stored::Attachment, None) => panic!("{what}: an attachment has a position"),
                (_, position) => assert_eq!(position, None, "{what}: held in the header"),
            }
        }
        // The declared type stays on the property.
        assert_eq!(
            property(&header, "Matrix").property_type(),
            &PropertyType::F32Matrix
        );
    }
}

/// Criterion *A block-valued property reports its description*: an alternate type spelling
/// reports as its primary type, with that type's dimensions.
#[test]
fn an_alternate_type_spelling_reports_as_its_primary() {
    let bytes = unit(&[
        Fixture::new(
            r#"id="A" type="ByteArray" length="3""#,
            &[1, 2, 3],
            Stored::Attachment,
        ),
        Fixture::new(
            r#"id="M" type="Matrix" rows="1" columns="1""#,
            &[0; 8],
            Stored::InlineHex,
        ),
    ])
    .build();
    let header = decoded(bytes, "alternate spellings");
    assert_eq!(
        property(&header, "A").property_type(),
        &PropertyType::UI8Vector
    );
    assert_eq!(
        block(&header, "A").dimensions(),
        BlockDimensions::Vector { length: 3 }
    );
    assert_eq!(
        property(&header, "M").property_type(),
        &PropertyType::F64Matrix
    );
    assert_eq!(
        block(&header, "M").dimensions(),
        BlockDimensions::Matrix {
            rows: 1,
            columns: 1
        }
    );
}

/// Criterion *A block-valued property reports its description*: each `Other` row of the
/// dimensions table. A stated `length` makes a vector, otherwise both of `rows` and `columns` a
/// matrix, and anything else, one of the two alone included, is `Unspecified`.
#[test]
fn a_type_this_crate_does_not_define_reads_the_dimensions_the_element_states() {
    let bytes = unit(&[
        Fixture::new(
            r#"id="Length" type="Quaternion" length="4""#,
            &[0; 4],
            Stored::Attachment,
        ),
        Fixture::new(
            r#"id="Both" type="Quaternion" rows="2" columns="3""#,
            &[0; 6],
            Stored::InlineBase64,
        ),
        Fixture::new(
            r#"id="LengthWins" type="Quaternion" length="6" rows="2" columns="3""#,
            &[0; 6],
            Stored::EmbeddedHex,
        ),
        Fixture::new(
            r#"id="RowsAlone" type="Quaternion" rows="2""#,
            &[0; 2],
            Stored::Attachment,
        ),
        Fixture::new(
            r#"id="ColumnsAlone" type="Quaternion" columns="x""#,
            &[0; 2],
            Stored::Attachment,
        ),
        Fixture::new(r#"id="None" type="Quaternion""#, &[0; 2], Stored::InlineHex),
    ])
    .build();
    let header = decoded(bytes, "Other types");
    assert_eq!(
        property(&header, "Length").property_type(),
        &PropertyType::Other("Quaternion".into())
    );
    for (id, want) in [
        ("Length", BlockDimensions::Vector { length: 4 }),
        (
            "Both",
            BlockDimensions::Matrix {
                rows: 2,
                columns: 3,
            },
        ),
        ("LengthWins", BlockDimensions::Vector { length: 6 }),
        ("RowsAlone", BlockDimensions::Unspecified),
        ("ColumnsAlone", BlockDimensions::Unspecified),
        ("None", BlockDimensions::Unspecified),
    ] {
        assert_eq!(block(&header, id).dimensions(), want, "{id}");
    }
}

/// A `value` attribute wins over a `location` on the same element: the value is text.
#[test]
fn a_value_attribute_wins_over_a_location() {
    let header = decoded(
        unit_with_children(
            r#"<Property id="P" type="F64Vector" length="1" value="1.5" location="attachment:4096:8"/>"#,
        )
        .build(),
        "value and location",
    );
    assert_eq!(
        property(&header, "P").value(),
        &PropertyValue::Text("1.5".into())
    );
}

/// The headers of two readers over the same bytes compare equal, property by property: which
/// reader reported a block is not part of its equality.
#[test]
fn two_readers_over_the_same_bytes_report_equal_properties() {
    let bytes = every_location_form().build();
    let header = |bytes: Vec<u8>| {
        let mut reader = Reader::seekable(Cursor::new(bytes)).expect("the unit constructs");
        assert!(reader.next_image().expect("the walk advances"));
        reader.current_header().expect("the advanced position")
    };
    let (one, two) = (header(bytes.clone()), header(bytes));
    assert_eq!(one.properties().len(), 3);
    assert!(one.properties().iter().eq(two.properties().iter()));
}

/// A block described differently is a different value: the stored-form attributes the header
/// keeps as text are part of the description, read or not.
#[test]
fn a_block_described_differently_is_a_different_value() {
    let with = |compression: &str| {
        let header = decoded(
            unit(&[Fixture::new(
                &format!(r#"id="P" type="String" compression="{compression}""#),
                b"abc",
                Stored::Attachment,
            )])
            .build(),
            compression,
        );
        block(&header, "P").clone()
    };
    assert_eq!(with("zlib:3"), with("zlib:3"));
    assert_ne!(with("zlib:3"), with("lz4:3"));
}

/// A header never holds `Bytes`: no property a header reports, the root `Metadata` ones
/// included, carries a block's bytes.
#[test]
fn a_header_never_holds_bytes() {
    let attached = Fixture::new(r#"id="A" type="String""#, b"x", Stored::Attachment);
    let bytes = Unit::new()
        .xml(r#"<Metadata><Property id="M" type="UI8Vector" length="1" location="inline:hex">01</Property></Metadata>"#)
        .image_with_properties(
            IMAGE,
            le_u16(&samples()),
            &[
                attached.clone(),
                Fixture::new(r#"id="B" type="String""#, b"y", Stored::EmbeddedBase64),
            ],
        )
        .image_with_properties(IMAGE, le_u16(&samples()), &[attached])
        .build();
    let mut reader = Reader::seekable(Cursor::new(bytes)).expect("the unit constructs");
    let mut seen = 0;
    while reader.next_image().expect("the walk advances") {
        let header = reader.current_header().expect("the advanced position");
        reader.read_image().expect("the image decodes");
        for property in header.properties() {
            assert!(
                property.value().as_bytes().is_none(),
                "{} holds bytes in a header",
                property.id()
            );
            assert!(property.value().as_block().is_some(), "{}", property.id());
            seen += 1;
        }
    }
    assert_eq!(
        seen, 5,
        "two images, the root property reported against each"
    );
}

/// `Table` core elements (§11.3) are not `Property` elements and are not read, even one that
/// carries the two attributes a property must.
#[test]
fn a_table_element_is_not_a_property() {
    let header = decoded(
        unit_with_children(
            r#"<Table id="T" type="String" caption="c"><Structure><Field id="F" type="String"/></Structure></Table><Property id="P" type="String">p</Property>"#,
        )
        .build(),
        "a Table child",
    );
    let ids: Vec<&str> = header.properties().iter().map(Property::id).collect();
    assert_eq!(ids, ["P"]);
}

// ------------------------------------------------------------------ header cost

/// A unit carrying a property block in each location form beside its pixel block.
fn every_location_form() -> Unit {
    unit(&[
        Fixture::new(
            r#"id="Attached" type="UI8Vector" length="64""#,
            &[0xa5; 64],
            Stored::Attachment,
        ),
        Fixture::new(
            r#"id="Inline" type="String""#,
            b"inline text",
            Stored::InlineBase64,
        ),
        Fixture::new(
            r#"id="Embedded" type="I16Vector" length="2""#,
            &[1, 0, 2, 0],
            Stored::EmbeddedHex,
        ),
    ])
}

/// The end of the header region: the preamble and the declared XML header.
fn header_end(unit: &Unit) -> u64 {
    PREAMBLE as u64 + u64::from(unit.header_length())
}

/// Every read recorded so far lies inside the header region.
fn only_the_header_was_read(reads: &[std::ops::Range<u64>], end: u64, what: &str) {
    assert!(!reads.is_empty(), "{what}: the header itself is read");
    for read in reads {
        assert!(
            read.end <= end,
            "{what}: read {read:?} reaches past the header region, which ends at {end}"
        );
    }
}

/// Criterion *Header-only decode reads no property block*: on a read-recording source,
/// construction, `next_image()` and `current_header()` touch only the header region of a unit
/// carrying attached, inline and embedded property blocks, whether the source seeks or not.
#[test]
fn header_only_decode_reads_no_property_block() {
    let unit = every_location_form();
    let end = header_end(&unit);
    let bytes = unit.build();

    let (source, reads) = RecordingRead::new(Cursor::new(bytes.clone()));
    let mut reader = Reader::sequential(source).expect("the unit constructs");
    only_the_header_was_read(&reads.borrow(), end, "sequential, construction");
    assert!(reader.next_image().expect("the walk advances"));
    let header = reader.current_header().expect("the advanced position");
    only_the_header_was_read(&reads.borrow(), end, "sequential, the header");
    assert_eq!(header.properties().len(), 3);

    let (source, reads) = RecordingRead::new(Cursor::new(bytes));
    let mut reader = Reader::seekable(source).expect("the unit constructs");
    assert!(reader.next_image().expect("the walk advances"));
    let header = reader.current_header().expect("the advanced position");
    only_the_header_was_read(&reads.borrow(), end, "seekable, the header");
    assert!(
        header
            .properties()
            .iter()
            .all(|p| p.value().as_block().is_some())
    );
}

/// Criterion *Header-only decode reads no property block*: the same unit truncated after its
/// header yields a complete header, every property a `Block` as in the whole file.
#[test]
fn a_prefix_cut_off_before_its_property_blocks_reports_a_complete_header() {
    let unit = every_location_form();
    let whole = {
        let mut reader = Reader::seekable(Cursor::new(unit.build())).expect("constructs");
        assert!(reader.next_image().expect("the walk advances"));
        reader.current_header().expect("the advanced position")
    };
    let prefix = unit.build_header_only();
    for (what, header) in [
        ("seekable", {
            let mut reader = Reader::seekable(Cursor::new(prefix.clone())).expect("constructs");
            assert!(reader.next_image().expect("the walk advances"));
            reader.current_header().expect("the advanced position")
        }),
        ("sequential", {
            let mut reader = Reader::sequential(Cursor::new(prefix.clone())).expect("constructs");
            assert!(reader.next_image().expect("the walk advances"));
            reader.current_header().expect("the advanced position")
        }),
    ] {
        assert!(
            header.properties().iter().eq(whole.properties().iter()),
            "{what}: the prefix reports what the whole file reports"
        );
        assert!(
            block(&header, "Attached").position().is_some(),
            "{what}: the attachment lies past the end of the prefix and is still a block"
        );
    }
}

/// The header phase does not compare an attachment with the source: one whose position and
/// size lie past the end of the file still constructs, the image decodes, and the property is
/// a `Block` at the stated position.
#[test]
fn an_attachment_past_the_end_of_the_source_is_still_a_block() {
    let header = decoded(
        unit_with_children(
            r#"<Property id="Far" type="String" location="attachment:18446744073709551000:615"/>"#,
        )
        .build(),
        "an attachment past the end",
    );
    assert_eq!(
        block(&header, "Far").position(),
        Some(18_446_744_073_709_551_000)
    );
}

/// A property never declines an image and never fails construction: an unknown codec, a
/// malformed `subblocks` list and a malformed checksum are kept for the fetch to parse, and
/// the header phase reports the block in every location form.
#[test]
fn a_fault_in_a_stored_form_attribute_never_declines_the_image() {
    let faults = r#"compression="no-such-codec:3" subblocks="1;2" checksum="md5:not-hex""#;
    for stored in Stored::ALL {
        let bytes = unit(&[Fixture::new(
            &format!(r#"id="P" type="String" {faults}"#),
            b"abc",
            stored,
        )])
        .build();
        let header = decoded(bytes, &format!("{stored:?}"));
        assert!(header.decline_reason().is_none(), "{stored:?}");
        assert_eq!(
            block(&header, "P").dimensions(),
            BlockDimensions::Unspecified
        );
    }
}

// ------------------------------------------------------------------ what stays unavailable

/// One fixture per row of the unavailable table: the element, and the reason it reports.
fn unavailable_rows() -> Vec<(&'static str, String, PropertyUnavailable)> {
    use PropertyUnavailable::{External, InvalidDeclared};
    let string =
        |location: &str| format!(r#"<Property id="X" type="String" location="{location}"/>"#);
    vec![
        ("url", string("url(https://example.invalid/x)"), External),
        ("path", string("path(@header_dir/x.bin)"), External),
        ("not a §10.3 form", string("nowhere"), InvalidDeclared),
        (
            "an attachment with one field",
            string("attachment:4096"),
            InvalidDeclared,
        ),
        ("an inline encoding §10.3 lacks", string("inline:base32"), InvalidDeclared),
        ("upper-case inline hex", string("inline:HEX"), InvalidDeclared),
        ("embedded with no Data child", string("embedded"), InvalidDeclared),
        (
            "embedded with no encoding",
            r#"<Property id="X" type="String" location="embedded"><Data>00</Data></Property>"#
                .to_owned(),
            InvalidDeclared,
        ),
        (
            "embedded with an unreadable encoding",
            r#"<Property id="X" type="String" location="embedded"><Data encoding="base32">00</Data></Property>"#
                .to_owned(),
            InvalidDeclared,
        ),
        (
            "a byteOrder §10.4 does not define",
            r#"<Property id="X" type="String" byteOrder="middle" location="attachment:4096:1"/>"#
                .to_owned(),
            InvalidDeclared,
        ),
        (
            "a vector with no length",
            r#"<Property id="X" type="F64Vector" location="attachment:4096:8"/>"#.to_owned(),
            InvalidDeclared,
        ),
        (
            "a vector with a negative length",
            r#"<Property id="X" type="F64Vector" length="-1" location="attachment:4096:8"/>"#
                .to_owned(),
            InvalidDeclared,
        ),
        (
            "a matrix with rows alone",
            r#"<Property id="X" type="F64Matrix" rows="1" location="attachment:4096:8"/>"#
                .to_owned(),
            InvalidDeclared,
        ),
        (
            "a matrix with an unreadable column count",
            r#"<Property id="X" type="F64Matrix" rows="1" columns="one" location="attachment:4096:8"/>"#
                .to_owned(),
            InvalidDeclared,
        ),
        (
            "an Other type with an unreadable length",
            r#"<Property id="X" type="Quaternion" length="4.0" location="attachment:4096:8"/>"#
                .to_owned(),
            InvalidDeclared,
        ),
        (
            "an Other type with both rows and columns, one unreadable",
            r#"<Property id="X" type="Quaternion" rows="x" columns="2" location="attachment:4096:8"/>"#
                .to_owned(),
            InvalidDeclared,
        ),
    ]
}

/// Criterion *What is unavailable says why*: `url(…)` and `path(…)` report `External`, each
/// `InvalidDeclared` row reports that reason, and in every case the image decodes and the other
/// properties are reported. No read lands beyond the header before the pixels are asked for, so
/// nothing the file names was fetched, and the address an external location names is reported
/// nowhere.
#[test]
fn what_is_unavailable_says_why() {
    for (what, element, reason) in unavailable_rows() {
        let unit = unit_with_children(&format!(
            r#"<Property id="Before" type="Float32" value="1"/>{element}<Property id="After" type="String">after</Property>"#
        ));
        let end = header_end(&unit);
        let (source, reads) = RecordingRead::new(Cursor::new(unit.build()));
        let mut reader = Reader::seekable(source).expect("the unit constructs");
        assert!(reader.next_image().expect("the walk advances"), "{what}");
        let header = reader.current_header().expect("the advanced position");
        only_the_header_was_read(&reads.borrow(), end, what);

        assert_eq!(
            property(&header, "X").value(),
            &PropertyValue::Unavailable(reason),
            "{what}"
        );
        assert_eq!(
            property(&header, "Before").value(),
            &PropertyValue::Text("1".into()),
            "{what}"
        );
        assert_eq!(
            property(&header, "After").value(),
            &PropertyValue::Text("after".into()),
            "{what}"
        );
        assert!(header.decline_reason().is_none(), "{what}");
        // The address an external location names is reported nowhere.
        let printed = format!("{header:?}");
        for address in ["example.invalid", "x.bin"] {
            assert!(
                !printed.contains(address),
                "{what}: the header reports {address}"
            );
        }
        let image = reader.read_image().expect("the image decodes");
        common::assert_same_bits(
            &image.into_samples(),
            &common::xisf::expected_u16(&samples()),
            what,
        );
    }
}
