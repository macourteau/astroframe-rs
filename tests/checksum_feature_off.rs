//! What a build without the `checksum` feature does with a block that declares one.
//!
//! §10.5 requires a decoder to verify every data block checksum it reads, and this build
//! cannot: the three hash dependencies are not compiled in. §7 says what that means. An
//! unsupported feature makes the **affected object** unavailable and leaves the rest of the
//! XISF unit accessible — so the position declines and the walk continues, rather than the
//! source failing to open.
//!
//! The distinction this file grades is the one that is easy to lose: an embedded block's
//! contents are read during the header parse, so its checksum is reached at construction,
//! where a propagated error takes the whole unit with it including images the caller never
//! asked for. An attachment's is reached at the pixel call, where it was already contained.
//! Both must decline, and neither may fail `open`.
//!
//! This file runs only in the configuration it describes. `cargo test --all-features` skips
//! it entirely, which is why the CI lane that builds without the feature also runs the tests.

#![cfg(all(feature = "read", feature = "xisf", not(feature = "checksum")))]
#![forbid(unsafe_code)]

mod common;

use std::io::Cursor;

use astroframe::{DeclineClass, Header, Limits, PropertyBlock, Reader};
use common::xisf::{
    PropertyBlock as Fixture, Stored, Unit, base64, checksum_attr, expected_u16, le_u16, samples,
};
use common::{RecordingRead, assert_same_bits, kind};

/// A unit whose first image carries a checksum this build cannot verify and whose second
/// carries none, so "the rest of the unit remains accessible" is asserted rather than assumed.
fn two_images(checksummed: &str) -> Vec<u8> {
    let levels = samples();
    let stored = le_u16(&levels);
    Unit::new()
        .xml(&format!(
            concat!(
                r#"<Image geometry="4:3:1" sampleFormat="UInt16" location="embedded" {}>"#,
                r#"<Data encoding="base64">{}</Data></Image>"#,
            ),
            checksummed,
            base64(&stored),
        ))
        .image_u16(4, 3, 1, &levels)
        .build()
}

#[test]
fn an_embedded_checksummed_block_declines_its_position_and_the_unit_still_opens() {
    let levels = samples();
    let stored = le_u16(&levels);
    let bytes = two_images(&checksum_attr("sha-1", &stored));

    // The whole point: construction succeeds. Before §7 was read this way, the error from the
    // embedded block propagated out of `open` and the second image was unreachable.
    let mut reader = Reader::seekable(Cursor::new(bytes)).expect("the unit opens");

    assert!(reader.next_image().expect("the walk advances"));
    let header = reader
        .current_header()
        .expect("a declined position reports");
    let decline = header
        .decline_reason()
        .expect("a block this build cannot verify declines its position");
    assert_eq!(
        decline.class(),
        DeclineClass::Unsupported,
        "the feature is absent, not the file wrong: {}",
        decline.reason()
    );
    // Reported as undecodable and actually undecodable — a position that claims one and does
    // the other is unusable for the batch consumer the accessor exists for.
    reader
        .read_image_into(&mut [])
        .expect_err("a declined position decodes nothing");

    // The rest of the unit is accessible, which is the §7 obligation the decline exists to
    // honour rather than merely to report.
    assert!(reader.next_image().expect("the walk continues"));
    let mut got = vec![0.0f32; levels.len()];
    reader
        .read_image_into(&mut got)
        .expect("the unchecksummed image still decodes");
    assert_same_bits(
        &got,
        &expected_u16(&levels),
        "the image after a declined one decodes normally",
    );
}

/// Every algorithm §10.5 names behaves alike here: the build lacks all of them, so the class
/// is a property of the build rather than of which algorithm the file chose.
#[test]
fn every_checksum_algorithm_declines_alike_when_the_feature_is_absent() {
    let stored = le_u16(&samples());
    for algorithm in ["sha-1", "sha-256", "sha-512", "sha3-256", "sha3-512"] {
        let bytes = two_images(&checksum_attr(algorithm, &stored));
        let mut reader = Reader::seekable(Cursor::new(bytes))
            .unwrap_or_else(|e| panic!("{algorithm}: the unit opens: {e}"));
        assert!(reader.next_image().expect("the walk advances"));
        let header = reader.current_header().expect("reports");
        assert_eq!(
            header.decline_reason().map(|r| r.class()),
            Some(DeclineClass::Unsupported),
            "{algorithm}"
        );
    }
}

// ------------------------------------------------------------------ property blocks

/// The bytes every property fixture below stores.
const STORED: &[u8] = b"sixteen bytes!!!";

/// A one-image unit whose image carries property `P` in `stored` form, declaring `checksum`
/// (an attribute or nothing), and an unchecksummed property `Q` beside it.
fn unit_with_property(stored: Stored, checksum: &str) -> Vec<u8> {
    Unit::new()
        .image_with_properties(
            r#"geometry="4:3:1" sampleFormat="UInt16""#,
            le_u16(&samples()),
            &[
                Fixture::new(
                    &format!(r#"id="P" type="String" {checksum}"#),
                    STORED,
                    stored,
                ),
                Fixture::new(
                    r#"id="Q" type="UI8Vector" length="2""#,
                    &[7, 9],
                    Stored::InlineHex,
                ),
            ],
        )
        .build()
}

fn block<'a>(header: &'a Header, id: &str) -> &'a PropertyBlock {
    header
        .property(id)
        .and_then(|p| p.value().as_block())
        .unwrap_or_else(|| panic!("{id} is a block"))
}

/// Criterion *Checksums gate the bytes*: a property block that declares a checksum is refused
/// as `Unsupported` in all three location forms, before any byte of it is read and with no read
/// recorded at all, and the same block without the attribute reads. The rest of the unit stays
/// readable: the other property block fetches and the image decodes.
#[test]
fn a_checksummed_property_block_is_unsupported_in_every_location_form() {
    for stored in Stored::ALL {
        let bytes = unit_with_property(stored, &checksum_attr("sha-1", STORED));
        let (source, reads) = RecordingRead::new(Cursor::new(bytes));
        let mut reader = Reader::seekable(source).expect("the unit opens");
        assert!(reader.next_image().expect("the walk advances"));
        let header = reader.current_header().expect("the image");
        assert!(
            header.decline_reason().is_none(),
            "{stored:?}: a property declines nothing"
        );
        let before = reads.borrow().len();
        let err = reader
            .read_property_block(block(&header, "P"))
            .expect_err("a checksum this build cannot verify");
        assert_eq!(kind(&err), "Unsupported", "{stored:?}: {err}");
        assert_eq!(
            reads.borrow().len(),
            before,
            "{stored:?}: the refusal read nothing"
        );

        assert_eq!(
            reader
                .read_property_block(block(&header, "Q"))
                .expect("the other property block")
                .as_slice(),
            [7, 9],
            "{stored:?}"
        );
        let image = reader.read_image().expect("the image decodes");
        assert_same_bits(
            &image.into_samples(),
            &expected_u16(&samples()),
            "the image",
        );
    }
    // Without the attribute, a block held in the header reads as it does in any build.
    for stored in [
        Stored::InlineBase64,
        Stored::InlineHex,
        Stored::EmbeddedBase64,
        Stored::EmbeddedHex,
    ] {
        let mut reader =
            Reader::seekable(Cursor::new(unit_with_property(stored, ""))).expect("opens");
        assert!(reader.next_image().expect("the walk advances"));
        let header = reader.current_header().expect("the image");
        assert_eq!(
            reader
                .read_property_block(block(&header, "P"))
                .unwrap_or_else(|e| panic!("{stored:?}: {e}"))
                .as_slice(),
            STORED,
            "{stored:?}"
        );
    }
}

/// Criterion *Checksums gate the bytes*: the refusal is made on the parsed attribute at step 2,
/// so a block that declares a checksum and is over a lowered per-block cap is `Unsupported`,
/// not `LimitExceeded`.
#[test]
fn an_over_cap_checksummed_property_block_is_unsupported() {
    for stored in Stored::ALL {
        let bytes = unit_with_property(stored, &checksum_attr("sha-256", STORED));
        let limits = Limits::default().with_property_block_bytes(STORED.len() as u64 - 1);
        let mut reader = astroframe::DecodeOptions::default()
            .with_limits(limits)
            .seekable(Cursor::new(bytes))
            .expect("opens");
        assert!(reader.next_image().expect("the walk advances"));
        let header = reader.current_header().expect("the image");
        let err = reader
            .read_property_block(block(&header, "P"))
            .expect_err("refused");
        assert_eq!(kind(&err), "Unsupported", "{stored:?}: {err}");
    }
}

/// Criterion *Checksums gate the bytes*: a refused fetch charges nothing. Under a total equal to
/// one block's size, the block without the checksum attribute reads after a checksummed block
/// of that size was refused.
#[test]
fn a_refused_checksummed_property_block_charges_nothing() {
    for stored in [
        Stored::InlineBase64,
        Stored::InlineHex,
        Stored::EmbeddedBase64,
        Stored::EmbeddedHex,
    ] {
        let bytes = Unit::new()
            .image_with_properties(
                r#"geometry="4:3:1" sampleFormat="UInt16""#,
                le_u16(&samples()),
                &[
                    Fixture::new(
                        &format!(
                            r#"id="Checked" type="String" {}"#,
                            checksum_attr("sha-512", STORED)
                        ),
                        STORED,
                        stored,
                    ),
                    Fixture::new(r#"id="Plain" type="String""#, STORED, stored),
                ],
            )
            .build();
        let limits = Limits::default().with_property_blocks_total_bytes(STORED.len() as u64);
        let mut reader = astroframe::DecodeOptions::default()
            .with_limits(limits)
            .seekable(Cursor::new(bytes))
            .expect("opens");
        assert!(reader.next_image().expect("the walk advances"));
        let header = reader.current_header().expect("the image");
        for _ in 0..2 {
            let err = reader
                .read_property_block(block(&header, "Checked"))
                .expect_err("refused");
            assert_eq!(kind(&err), "Unsupported", "{stored:?}: {err}");
        }
        assert_eq!(
            reader
                .read_property_block(block(&header, "Plain"))
                .unwrap_or_else(|e| panic!("{stored:?}: {e}"))
                .as_slice(),
            STORED
        );
    }
}

/// Criterion *Every fetch error has its class, in the stated order*, within step 2: a
/// `compression` that does not parse is judged ahead of a checksum this build cannot verify,
/// so the block is `Malformed` and not `Unsupported`, in every location form. An embedded
/// block's `compression` is the `Data` element's, so that form is written out here.
#[test]
fn a_malformed_compression_is_judged_ahead_of_an_unverifiable_checksum() {
    let checksum = checksum_attr("sha-1", STORED);
    for stored in Stored::ALL {
        let bytes = match stored {
            Stored::EmbeddedBase64 | Stored::EmbeddedHex => {
                let (encoding, text) = if stored == Stored::EmbeddedHex {
                    ("hex", STORED.iter().map(|b| format!("{b:02x}")).collect())
                } else {
                    ("base64", base64(STORED))
                };
                Unit::new()
                    .xml(&format!(
                        concat!(
                            r#"<Image geometry="4:3:1" sampleFormat="UInt16" location="embedded">"#,
                            r#"<Data encoding="base64">{}</Data>"#,
                            r#"<Property id="P" type="String" {} location="embedded">"#,
                            r#"<Data encoding="{}" compression="zlib:many">{}</Data>"#,
                            r#"</Property></Image>"#,
                        ),
                        base64(&le_u16(&samples())),
                        checksum,
                        encoding,
                        text,
                    ))
                    .build()
            }
            _ => unit_with_property(stored, &format!(r#"compression="zlib:many" {checksum}"#)),
        };
        let mut reader = Reader::seekable(Cursor::new(bytes)).expect("the unit opens");
        assert!(reader.next_image().expect("the walk advances"));
        let header = reader.current_header().expect("the image");
        let err = reader
            .read_property_block(block(&header, "P"))
            .expect_err("refused");
        assert_eq!(kind(&err), "Malformed", "{stored:?}: {err}");
    }
}
