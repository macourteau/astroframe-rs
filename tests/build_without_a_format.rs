//! Criterion: *Each feature combination does what the features table says* — what a reader
//! does in a build that lacks the format of the file it is handed.
//!
//! A format gates no public item and is a run-time answer: every reader constructor returns
//! `Unsupported`, the class whose documented move is skip-and-log, and never `Malformed`. The
//! file is a conforming one, so the answer is about the build and not about the bytes.
//!
//! Each test compiles in the configurations it is about: with a format off, the refusal; with
//! it on, that the same fixture is a file the build reads. The powerset lane compiles the file
//! everywhere and runs it nowhere, so run it with a format off:
//!
//! ```sh
//! cargo test --locked --no-default-features --features read --test build_without_a_format
//! ```

// The reading API exists under `read`; without it this file compiles to nothing.
#![cfg(feature = "read")]
#![forbid(unsafe_code)]

use std::io::Cursor;

use astroframe::{DecodeOptions, Error, Reader};

/// A conforming one-block FITS file: a primary header with no data unit.
fn fits_file() -> Vec<u8> {
    let mut out = Vec::new();
    for card in [
        "SIMPLE  =                    T",
        "BITPIX  =                    8",
        "NAXIS   =                    0",
        "END",
    ] {
        let mut bytes = card.as_bytes().to_vec();
        bytes.resize(80, b' ');
        out.extend_from_slice(&bytes);
    }
    out.resize(2880, b' ');
    out
}

/// A conforming monolithic XISF unit: the signature, the header length, four reserved bytes
/// and a header that declares no image.
fn xisf_file() -> Vec<u8> {
    let header = br#"<?xml version="1.0" encoding="UTF-8"?><xisf version="1.0" xmlns="http://www.pixinsight.com/xisf"></xisf>"#;
    let mut out = b"XISF0100".to_vec();
    out.extend_from_slice(&(header.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(header);
    out
}

/// Every constructor over an in-memory source, and both spellings of each.
fn every_constructor(bytes: &[u8]) -> Vec<(&'static str, Option<Error>)> {
    vec![
        (
            "Reader::seekable",
            Reader::seekable(Cursor::new(bytes)).err(),
        ),
        ("Reader::sequential", Reader::sequential(bytes).err()),
        (
            "DecodeOptions::seekable",
            DecodeOptions::new().seekable(Cursor::new(bytes)).err(),
        ),
        (
            "DecodeOptions::sequential",
            DecodeOptions::new().sequential(bytes).err(),
        ),
    ]
}

// Unused in a build with both formats, where there is nothing to refuse.
#[cfg_attr(all(feature = "fits", feature = "xisf"), allow(dead_code))]
fn assert_unsupported(bytes: &[u8], feature: &str) {
    for (constructor, outcome) in every_constructor(bytes) {
        match outcome {
            Some(Error::Unsupported(reason)) => assert!(
                reason.contains(feature),
                "{constructor}: the reason names the feature, got {reason:?}"
            ),
            other => panic!("{constructor}: expected Unsupported, got {other:?}"),
        }
    }
}

#[cfg(not(feature = "fits"))]
#[test]
fn a_fits_file_is_unsupported_in_a_build_without_the_fits_feature() {
    assert_unsupported(&fits_file(), "`fits`");
}

#[cfg(not(feature = "xisf"))]
#[test]
fn an_xisf_file_is_unsupported_in_a_build_without_the_xisf_feature() {
    assert_unsupported(&xisf_file(), "`xisf`");
}

/// The fixtures are conforming files: a build that has the format reads each, so the refusal
/// above is the build's and not the bytes'.
#[cfg(feature = "fits")]
#[test]
fn the_fits_fixture_is_a_file_this_build_reads() {
    for (constructor, outcome) in every_constructor(&fits_file()) {
        assert!(outcome.is_none(), "{constructor}: {outcome:?}");
    }
}

#[cfg(feature = "xisf")]
#[test]
fn the_xisf_fixture_is_a_file_this_build_reads() {
    for (constructor, outcome) in every_constructor(&xisf_file()) {
        assert!(outcome.is_none(), "{constructor}: {outcome:?}");
    }
}

/// `Reader::read_property_block` is gated exactly as `Reader` is, on `read` and nothing else: it
/// exists with that signature in every build that has the reader, a build with no format
/// included, where no description can exist for it to fetch.
#[test]
fn read_property_block_exists_wherever_the_reader_does() {
    use astroframe::{BlockBytes, PropertyBlock, Seekable, Sequential};
    type Fetch<S> = fn(&mut Reader<S>, &PropertyBlock) -> astroframe::Result<BlockBytes>;
    let _seekable: Fetch<Seekable<Cursor<Vec<u8>>>> = Reader::read_property_block;
    let _sequential: Fetch<Sequential<std::io::Empty>> = Reader::read_property_block;
}

/// `Reader::read_property_blocks` is gated as `read_property_block` is: on `read` alone, with
/// that signature, in every build that has the reader.
#[test]
fn read_property_blocks_exists_wherever_the_reader_does() {
    use astroframe::{Property, Seekable, Sequential};
    type FetchAll<S> = fn(&mut Reader<S>, &mut [Property]) -> astroframe::Result<()>;
    let _seekable: FetchAll<Seekable<Cursor<Vec<u8>>>> = Reader::read_property_blocks;
    let _sequential: FetchAll<Sequential<std::io::Empty>> = Reader::read_property_blocks;
}
