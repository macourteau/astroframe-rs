//! The property-blocks design's criterion *A copied block is lossless*, graded with the writer:
//! every fixture of *A block-valued property reports its description* and *The bytes are the
//! block, whatever the stored form* is described and fetched by the reader, written under each
//! location and each coding the write options offer, and reread with `read_property_blocks`,
//! and each block satisfies the lossless-copy definition (`assert_lossless`). The fixtures the
//! conformance setting governs, a scalar type and an `Other` type, are written under `Lenient`;
//! under `Strict` they are `NotWritten` with cause `Conformance` and absent on reread.
//!
//! The second criterion's compressed source forms fetch to its payload's bytes, which the
//! reader's own test grades; the payload stands for them here in each location form, since the
//! writer is handed the fetched bytes and never the form they were stored in.

#![cfg(all(feature = "read", feature = "write", feature = "xisf"))]

mod common;

use std::io::Cursor;

use astroframe::{Cause, Conformance, Document, Effect, Reader, SampleSlice, Subject};

use common::xisf::{
    DESCRIPTIONS, PropertyBlock as Fixture, Stored, Unit, alternate_spellings, big_endian_payload,
    le_u16, other_types, payload, samples,
};
use common::xisf_units::{CODINGS, LOCATIONS, assert_lossless, coded, reread_properties};

/// The pixel attributes every fixture's image carries; `samples()` is its data.
const IMAGE: &str = r#"geometry="4:3:1" sampleFormat="UInt16""#;

/// A one-image unit whose image carries `properties`.
fn unit(properties: &[Fixture]) -> Vec<u8> {
    Unit::new()
        .image_with_properties(IMAGE, le_u16(&samples()), properties)
        .build()
}

/// The document a reader describes from `bytes`, every block fetched.
fn described(bytes: Vec<u8>) -> Document {
    let mut reader = Reader::seekable(Cursor::new(bytes)).expect("reads");
    let mut document = Document::new();
    while reader.next_image().expect("walks") {
        let header = reader.current_header().expect("a header");
        document.push_header(&header).expect("describes");
    }
    for image in document.images_mut() {
        reader
            .read_property_blocks(image.properties_mut())
            .expect("fetches");
    }
    document
}

/// The copy of the unit `source`, under every coding, location and setting: each block-valued
/// property rereads as the lossless copy of the fetched one, except that under `Strict` those
/// named in `governed` are `NotWritten`, `Conformance`, and absent. The units written.
fn copied(source: Vec<u8>, governed: &[&str], what: &str) -> usize {
    let document = described(source);
    let blocks: Vec<_> = document.images()[0]
        .properties()
        .iter()
        .filter(|p| p.value().as_bytes().is_some())
        .collect();
    assert!(!blocks.is_empty(), "{what}: no block was fetched");
    let mut units = 0;
    for coding in CODINGS {
        for location in LOCATIONS {
            for conformance in [Conformance::Strict, Conformance::Lenient] {
                let what = format!("{what}, {coding:?}, {location:?}, {conformance:?}");
                let options = coded(coding)
                    .with_location(location)
                    .with_conformance(conformance);
                let plan = options.plan(&document);
                assert!(!plan.is_refused(), "{what}: {}", plan.report());
                let dropped: Vec<String> = plan
                    .report()
                    .findings()
                    .iter()
                    .filter_map(|f| match f.subject() {
                        Subject::Property(p) if f.effect() == Effect::NotWritten => {
                            assert_eq!(f.cause(), Some(Cause::Conformance), "{what}: {f}");
                            Some(p.id().to_owned())
                        }
                        _ => None,
                    })
                    .collect();
                let want: &[&str] = match conformance {
                    Conformance::Strict => governed,
                    _ => &[],
                };
                assert_eq!(dropped, want, "{what}: {}", plan.report());
                let mut writer = plan.sequential(Vec::new()).expect("opens");
                writer
                    .write_image(SampleSlice::U16(&samples()))
                    .expect("writes");
                let (bytes, _) = writer.finish().expect("finishes");
                let (_, images) = reread_properties(&bytes);
                for want in &blocks {
                    let what = format!("{what}: {}", want.id());
                    let got = images[0].iter().find(|p| p.id() == want.id());
                    match governed.contains(&want.id()) && conformance == Conformance::Strict {
                        true => assert!(got.is_none(), "{what}: written"),
                        false => assert_lossless(got.expect("reread"), want, &what),
                    }
                }
                units += 1;
            }
        }
    }
    units
}

/// Criterion *A block-valued property reports its description*: its fixtures in each location
/// form, its alternate spellings and its `Other` rows of the dimensions table. A stated
/// `length` that is not an unsigned integer reports no bytes, so it has no copy to grade; the
/// writer's handling of an unavailable value is graded in `tests/xisf_write_decisions.rs`.
#[test]
fn a_copy_of_each_described_block_is_lossless() {
    let mut units = 0;
    for stored in Stored::ALL {
        let fixtures: Vec<Fixture> = DESCRIPTIONS
            .iter()
            .map(|(attrs, bytes, _, _)| Fixture::new(attrs, bytes, stored))
            .collect();
        units += copied(unit(&fixtures), &["Scalar"], &format!("{stored:?}"));
    }
    units += copied(unit(&alternate_spellings()), &[], "alternate spellings");
    let others: Vec<Fixture> = other_types().into_iter().map(|(f, _)| f).collect();
    let ids: Vec<&str> = others
        .iter()
        .map(|f| f.attrs.split('"').nth(1).expect("an id"))
        .collect();
    units += copied(unit(&others), &ids, "Other types");
    assert_eq!(units, 7 * CODINGS.len() * LOCATIONS.len() * 2);
}

/// Criterion *The bytes are the block, whatever the stored form*: its payload in each location
/// form, and its `byteOrder="big"` payload, whose copy keeps its bytes unswapped.
#[test]
fn a_copy_of_each_stored_payload_is_lossless() {
    let mut units = 0;
    for stored in Stored::ALL {
        let fixtures = [
            Fixture::new(r#"id="P" type="F64Vector" length="6""#, &payload(), stored),
            Fixture::new(
                r#"id="B" type="F64Vector" length="2" byteOrder="big""#,
                &big_endian_payload(),
                stored,
            ),
        ];
        units += copied(unit(&fixtures), &[], &format!("{stored:?}"));
    }
    assert_eq!(units, 5 * CODINGS.len() * LOCATIONS.len() * 2);
}
