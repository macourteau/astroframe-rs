//! The codec set and the checksum set: every coding and every digest crossed with every
//! location, all nine sample formats, compressible and random samples, and each supply, each
//! unit a 5 × 3 image of three channels, written, reread and checked against its header by
//! `tests/common/xisf_units.rs`.
//!
//! They stand beside the sets of § Options → The test matrix in `tests/write_matrix.rs`, not
//! among them: they cross supply, a signed format's Table 11 pair and the codings beyond what
//! the matrix's rule crosses, and the matrix holds what its table lists. Every unit is reread,
//! so they need `read`.

#![cfg(all(feature = "read", feature = "write", feature = "xisf"))]

mod common;

use astroframe::{BlockLocation, Codec, Document, SampleFormat};

use common::agree::assert_query_and_write_agree_on;
use common::roundtrip::Native;
use common::xisf_units::*;
use common::xml::assert_xisf_header_parses;

const FORMATS: [SampleFormat; 9] = [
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

/// One unit of the codec set, asserted: it rereads equal; the report states each stored
/// size after `finish`, never above the samples; every block is laid out as the header
/// states, an attached one after the header and an embedded one in it; and a block stored
/// exactly as long as its samples holds its raw stored form, shuffled where its
/// `compression` says so.
fn unit(
    coding: Option<(Codec, bool)>,
    location: BlockLocation,
    document: &Document,
    images: &[Native],
    supply: Supply,
    what: &str,
) -> Vec<u8> {
    let options = coded(coding).with_location(location);
    let plan = options.plan(document);
    assert!(!plan.is_refused(), "{what}: {}", plan.report());
    if supply == Supply::Whole {
        assert_query_and_write_agree_on(&options, document, images, BOTH, what);
    }
    let planned = plan.document().clone();
    let (bytes, report) = write(plan, supply, images);
    assert_xisf_header_parses(&bytes, &planned, what);
    reread(&bytes, images, what);
    let text = header(&bytes);
    let mut end = 16 + text.len() as u64;
    let blocks = stated(&bytes);
    assert_eq!(blocks.len(), images.len(), "{what}");
    for (i, (block, image)) in blocks.iter().zip(images).enumerate() {
        let what = format!("{what}: image {i}");
        let raw = le(&reread_as(image));
        let samples = raw.len() as u64;
        let size = block.size;
        assert!(block.subblocks.is_none(), "{what}: split");
        assert_eq!(
            block.embedded,
            location != BlockLocation::Attachment,
            "{what}"
        );
        assert_eq!(report.images()[i].stored_bytes(), Some(size), "{what}");
        assert!(size <= samples, "{what}: {size} stored bytes of {samples}");
        if let Some(position) = block.position {
            assert!(position >= end, "{what}: overlaps");
            end = position + size;
        }
        let stored = &block.stored[..];
        match &block.compression {
            None => assert_eq!(stored, raw, "{what}: a plain block"),
            Some(c) if size == samples => {
                let item = c.split(':').nth(2);
                let want = match item {
                    Some(n) => common::xisf::shuffle(&raw, n.parse().expect("an item")),
                    None => raw.clone(),
                };
                assert_eq!(stored, want, "{what}: {c} of its own length is not raw");
            }
            Some(_) => {}
        }
    }
    assert_eq!(bytes.len() as u64, end, "{what}: the unit's end");
    bytes
}

/// The codec set: 5 codings (7 under `libzstd`) × 3 locations × 9 formats × 2 kinds of
/// samples × 2 supplies, 540 units (756), each a 5 × 3 image of three channels. Its named shapes are among them: a
/// block in which nothing shrank (random samples, unshuffled and shuffled), and shuffling
/// asked of one-byte samples. Every supply of one plan writes the same bytes.
#[test]
fn the_xisf_codecs() {
    let mut units = 0;
    let mut nothing_shrank = 0;
    let mut one_byte_shuffled = 0;
    for coding in CODINGS {
        for location in LOCATIONS {
            for format in FORMATS {
                for kind in SAMPLES {
                    let case = format!("{coding:?}, {location:?}, {format:?}, {kind:?}");
                    let document = Document::from(spec(format, 5, 3, 3));
                    let images = vec![samples(format, 45, kind, format.bytes().into())];
                    let mut first: Option<Vec<u8>> = None;
                    for supply in SUPPLIES {
                        let what = format!("{case}, {supply:?} supply");
                        let bytes = unit(coding, location, &document, &images, supply, &what);
                        match &first {
                            None => first = Some(bytes),
                            Some(f) => assert!(bytes == *f, "{what}: the supplies differ"),
                        }
                        units += 1;
                    }
                    if coding.is_some() && kind == Samples::Random && format.bytes() > 1 {
                        nothing_shrank += 1;
                    }
                    if coding.is_some_and(|(_, shuffle)| shuffle) && format == SampleFormat::U8 {
                        one_byte_shuffled += 1;
                    }
                }
            }
        }
    }
    assert_eq!(units, CODINGS.len() * 108);
    assert!(nothing_shrank > 0 && one_byte_shuffled > 0);
}

/// The checksum set: 5 codings (7 under `libzstd`) × 5 digests × 3 locations × 9 formats ×
/// 2 kinds of samples × 2 supplies, 2700 units (3780), each a 5 × 3 image of three channels on a sequential sink. Every
/// unit's blocks carry `name:digest` on `Image` over their stored bytes, compressed or raw,
/// an embedded block's decoded from its text, checked in `subblock_unit` against a digest
/// this test computes. Every supply of one plan writes the same bytes, and every digest and
/// location of one coding stores the same block.
#[cfg(feature = "checksum")]
#[test]
fn the_xisf_checksums() {
    let mut units = 0;
    for coding in CODINGS {
        for format in FORMATS {
            for kind in SAMPLES {
                let document = Document::from(spec(format, 5, 3, 3));
                let images = vec![samples(format, 45, kind, format.bytes().into())];
                let mut blocks: Option<Vec<u8>> = None;
                for (location, (digest, name)) in LOCATIONS
                    .into_iter()
                    .flat_map(|l| DIGESTS.into_iter().map(move |d| (l, d)))
                {
                    let case = format!("{coding:?}, {format:?}, {kind:?}, {location:?}, {name}");
                    let options = coded(coding).with_checksum(digest).with_location(location);
                    let mut first: Option<Vec<u8>> = None;
                    for supply in SUPPLIES {
                        let what = format!("{case}, {supply:?} supply");
                        let agree = supply == Supply::Whole;
                        let (bytes, stated) =
                            subblock_unit(&options, &document, &images, supply, agree, &what);
                        match &first {
                            None => first = Some(bytes.clone()),
                            Some(f) => assert!(bytes == *f, "{what}: the supplies differ"),
                        }
                        let stored = stated[0].stored.clone();
                        match &blocks {
                            None => blocks = Some(stored),
                            Some(b) => assert!(stored == *b, "{what}: the block moved"),
                        }
                        units += 1;
                    }
                }
            }
        }
    }
    assert_eq!(units, CODINGS.len() * 540);
}
