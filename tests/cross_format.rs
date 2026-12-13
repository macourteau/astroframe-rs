//! Conversion between the formats, FITS to XISF and XISF to FITS: a file built byte by byte
//! below is read, described with the header constructors, planned for the other format and
//! written, and the reread is graded by the comparison rules of `tests/common/roundtrip.rs`.
//! Every leg also runs the criterion 27 check (`common::agree`), so what a test asserts of a
//! reread is what the findings say of it.
//!
//! Criterion 4, *Cross-format round trip returns the same samples, and two crossings return
//! the same bits*: `U8`, `F32` and `F64` cross bit for bit; a Table 11 image at 16, 32 and 64
//! bits crosses each way as the counterpart type, with equal unsigned integers and normalized
//! bits; a double crossing returns the starting file's type, bits and scaling cards.
//!
//! Every leg is written under `Conformance::Strict`, the setting the criteria grade.

#![cfg(all(
    feature = "read",
    feature = "write",
    feature = "fits",
    feature = "xisf"
))]

mod common;

use std::io::Cursor;
use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    Cause, Document, Effect, Format, Header, Reader, SampleFormat, SampleRange, Subject,
    WriteOptions, WritePlan,
};
use common::agree::assert_query_and_write_agree;
use common::roundtrip::{Native, assert_crossed_samples, tuples};
use common::xisf::Unit;
use common::{Hdu, assert_same_bits, file};

/// One position of a file as the reader reports it: its header, its native samples, and its
/// normalized samples where the reader normalizes it.
struct Position {
    header: Header,
    native: Native,
    normalized: Option<Vec<f32>>,
}

/// Every position of `bytes`, read at `Limits::default()`. The normalized samples come from a
/// second reader, so that the native read leaves the first untouched.
fn read(bytes: &[u8]) -> Vec<Position> {
    let mut reader = Reader::seekable(Cursor::new(bytes.to_vec())).expect("reads");
    let mut images = Reader::seekable(Cursor::new(bytes.to_vec())).expect("reads");
    let mut out = Vec::new();
    while reader.next_image().expect("walks") {
        assert!(images.next_image().expect("walks"));
        let header = reader.current_header().expect("a header");
        let native = Native::from(reader.read_samples().expect("samples"));
        let normalized = images.read_image().ok().map(|image| image.into_samples());
        out.push(Position {
            header,
            native,
            normalized,
        });
    }
    out
}

fn time() -> std::time::SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

fn options(format: Format) -> WriteOptions {
    WriteOptions::new(format).with_creation_time(time())
}

/// A copy of every position of `source` to `target`, the document as the header constructors
/// give it and then as `adjust` leaves it: the plan, and the bytes it writes from the source's
/// own samples, each leg graded by the criterion 27 check.
fn cross(
    source: &[u8],
    target: Format,
    adjust: impl FnOnce(&mut Document),
    what: &str,
) -> (WritePlan, Vec<u8>) {
    let positions = read(source);
    let mut document = Document::new();
    for position in &positions {
        document
            .push_header(&position.header)
            .expect("a decodable position");
    }
    adjust(&mut document);
    let options = options(target);
    let plan = options.plan(&document);
    assert!(!plan.is_refused(), "{what}: {}", plan.report());
    let samples: Vec<Native> = positions.into_iter().map(|p| p.native).collect();
    let bytes = assert_query_and_write_agree(&options, &document, &samples, what);
    (plan, bytes)
}

/// The same copy, with nothing supplied by the caller or a converter.
fn copy(source: &[u8], target: Format, what: &str) -> (WritePlan, Vec<u8>) {
    cross(source, target, |_| {}, what)
}

/// The caller's statement a float image needs on an XISF target under `Strict`: its range.
fn state_bounds(document: &mut Document) {
    for image in document.images_mut() {
        if matches!(image.sample_format(), SampleFormat::F32 | SampleFormat::F64) {
            image.bounds = SampleRange::new(0.0, 1.0);
        }
    }
}

// ------------------------------------------------------------------ sources

fn be<T: Copy, const N: usize>(values: &[T], bytes: fn(T) -> [u8; N]) -> Vec<u8> {
    values.iter().flat_map(|&v| bytes(v)).collect()
}

fn le<T: Copy, const N: usize>(values: &[T], bytes: fn(T) -> [u8; N]) -> Vec<u8> {
    values.iter().flat_map(|&v| bytes(v)).collect()
}

/// A one-HDU FITS file of a 4 × 1 image at `bitpix`, under `pair` where one is given.
fn fits_frame(bitpix: i32, pair: Option<(&str, &str)>, data: Vec<u8>) -> Vec<u8> {
    let mut hdu = Hdu::primary().image_2d(bitpix, 4, 1);
    if let Some((bscale, bzero)) = pair {
        hdu = hdu.card("BSCALE", bscale).card("BZERO", bzero);
    }
    file(&[hdu.card("OBJECT", "'M31'").data(data)])
}

/// A one-image XISF unit of a 4 × 1 image of `sample_format`, with `extra` attributes.
fn xisf_frame(sample_format: &str, extra: &str, data: Vec<u8>) -> Vec<u8> {
    let template = format!(
        r#"<Image geometry="4:1:1" sampleFormat="{sample_format}" {extra} {{loc}}><FITSKeyword name="OBJECT" value="'M31'" comment=""/></Image>"#
    );
    Unit::new().attached(&template, data).build()
}

const F32S: [f32; 4] = [-0.0, f32::MIN_POSITIVE, 0.5, f32::NAN];
const F64S: [f64; 4] = [-0.0, f64::MIN_POSITIVE, 0.5, f64::NAN];

/// The unflipped sources: a FITS `BITPIX` of 8, -32 and -64, and the XISF formats `UInt8`,
/// `Float32` and `Float64`, each over its extremes and both zeros.
fn same_type_sources() -> Vec<(&'static str, Vec<u8>, Format)> {
    let bytes = [0u8, 1, 254, 255];
    vec![
        (
            "FITS BITPIX = 8",
            fits_frame(8, None, bytes.to_vec()),
            Format::Xisf,
        ),
        (
            "FITS BITPIX = -32",
            fits_frame(-32, None, be(&F32S, f32::to_be_bytes)),
            Format::Xisf,
        ),
        (
            "FITS BITPIX = -64",
            fits_frame(-64, None, be(&F64S, f64::to_be_bytes)),
            Format::Xisf,
        ),
        (
            "XISF UInt8",
            xisf_frame("UInt8", "", bytes.to_vec()),
            Format::Fits,
        ),
        (
            "XISF Float32",
            xisf_frame("Float32", r#"bounds="0:1""#, le(&F32S, f32::to_le_bytes)),
            Format::Fits,
        ),
        (
            "XISF Float64",
            xisf_frame("Float64", r#"bounds="0:1""#, le(&F64S, f64::to_le_bytes)),
            Format::Fits,
        ),
    ]
}

/// The Table 11 sources: FITS `BITPIX` 16, 32 and 64 under the pair of their width, and the
/// XISF formats `UInt16`, `UInt32` and `UInt64`, each over the values either side of the sign
/// bit and the two extremes.
fn table_11_sources() -> Vec<(&'static str, Vec<u8>, Format)> {
    let i16s = [i16::MIN, -1, 0, i16::MAX];
    let i32s = [i32::MIN, -1, 0, i32::MAX];
    let i64s = [i64::MIN, -1, 0, i64::MAX];
    let u16s = [0, 0x7FFF, 0x8000, u16::MAX];
    let u32s = [0, 0x7FFF_FFFF, 0x8000_0000, u32::MAX];
    let u64s = [0, (1 << 63) - 1, 1 << 63, u64::MAX];
    vec![
        (
            "FITS BITPIX = 16 under (1, 32768)",
            fits_frame(16, Some(("1", "32768")), be(&i16s, i16::to_be_bytes)),
            Format::Xisf,
        ),
        (
            "FITS BITPIX = 32 under (1, 2^31)",
            fits_frame(32, Some(("1", "2147483648")), be(&i32s, i32::to_be_bytes)),
            Format::Xisf,
        ),
        (
            "FITS BITPIX = 64 under (1, 2^63)",
            fits_frame(
                64,
                Some(("1", "9223372036854775808")),
                be(&i64s, i64::to_be_bytes),
            ),
            Format::Xisf,
        ),
        (
            "XISF UInt16",
            xisf_frame("UInt16", "", le(&u16s, u16::to_le_bytes)),
            Format::Fits,
        ),
        (
            "XISF UInt32",
            xisf_frame("UInt32", "", le(&u32s, u32::to_le_bytes)),
            Format::Fits,
        ),
        (
            "XISF UInt64",
            xisf_frame("UInt64", "", le(&u64s, u64::to_le_bytes)),
            Format::Fits,
        ),
    ]
}

fn other(format: Format) -> Format {
    match format {
        Format::Fits => Format::Xisf,
        _ => Format::Fits,
    }
}

// ------------------------------------------------------------------ criterion 4

/// `U8`, `F32` and `F64` across formats: the reread reports the same type and every sample is
/// `to_bits()` equal, FITS to XISF and XISF to FITS.
#[test]
fn u8_and_the_floats_cross_bit_for_bit() {
    for (what, source, target) in same_type_sources() {
        let (_, bytes) = cross(&source, target, state_bounds, what);
        let (from, to) = (read(&source), read(&bytes));
        assert_eq!(to.len(), 1, "{what}");
        assert_eq!(to[0].header.format(), target, "{what}");
        assert_eq!(
            to[0].header.sample_format(),
            from[0].header.sample_format(),
            "{what}: the reread type"
        );
        assert_crossed_samples(&to[0].native, &from[0].native, what);
    }
}

/// A Table 11 image at 16, 32 and 64 bits, FITS to XISF and XISF to FITS: the reread is the
/// counterpart type, each sample differs in exactly its most significant bit, so the integer
/// it denotes is equal, and its normalized `f32` has the same bits.
#[test]
fn a_table_11_image_crosses_each_way_as_its_counterpart() {
    for (what, source, target) in table_11_sources() {
        let (_, bytes) = copy(&source, target, what);
        let (from, to) = (read(&source), read(&bytes));
        assert_eq!(to.len(), 1, "{what}");
        assert_eq!(to[0].header.format(), target, "{what}");
        assert_eq!(
            to[0].native.format(),
            from[0].native.flipped().format(),
            "{what}: the reread is the counterpart type"
        );
        assert_crossed_samples(&to[0].native, &from[0].native, what);
        let normalized = |p: &Position| p.normalized.clone().expect("normalizes");
        assert_same_bits(
            &normalized(&to[0]),
            &normalized(&from[0]),
            &format!("{what}: the normalized samples"),
        );
    }
}

/// Two crossings, FITS to XISF to FITS and XISF to FITS to XISF: the second reread returns the
/// written type and bits. From FITS, it returns the starting file's `BSCALE` and `BZERO` cards,
/// and on the XISF leg each of those cards is a `Note`, `WriterOwned`.
#[test]
fn two_crossings_return_the_starting_type_and_bits() {
    for (what, source, first) in table_11_sources().into_iter().chain(same_type_sources()) {
        let (plan, there) = cross(&source, first, state_bounds, &format!("{what}, there"));
        let (_, back) = cross(
            &there,
            other(first),
            state_bounds,
            &format!("{what}, and back"),
        );
        let (from, to) = (read(&source), read(&back));
        assert_eq!(to[0].header.format(), from[0].header.format(), "{what}");
        assert_eq!(
            to[0].native.format(),
            from[0].native.format(),
            "{what}: the written type"
        );
        assert_crossed_samples(&to[0].native, &from[0].native, what);
        if from[0].header.format() != Format::Fits {
            continue;
        }
        let cards = |p: &Position| {
            tuples(
                p.header
                    .keywords()
                    .iter()
                    .filter(|k| matches!(k.name(), "BSCALE" | "BZERO")),
            )
        };
        assert_eq!(cards(&to[0]), cards(&from[0]), "{what}: the scaling cards");
        if from[0]
            .header
            .scaling()
            .is_some_and(|_| !cards(&from[0]).is_empty())
            && from[0].native.format() != SampleFormat::U8
        {
            let notes: Vec<&str> = plan
                .report()
                .findings()
                .iter()
                .filter(|f| f.effect() == Effect::Note && f.cause() == Some(Cause::WriterOwned))
                .filter_map(|f| match f.subject() {
                    Subject::Keyword(k) => Some(k.name()),
                    _ => None,
                })
                .collect();
            assert_eq!(notes, ["BSCALE", "BZERO"], "{what}: the XISF leg");
        }
    }
}
