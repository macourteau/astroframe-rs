//! Converted output reread through the crate's reader: criterion 12, *Normalized output is the
//! reader's normalization*, and criterion 13, *Physical values are exact where the table says
//! so, and defined elsewhere*, on a FITS target. The sources are built byte by byte here; the
//! writer's side of the conversion stage, graded without a reader, is in
//! `tests/write_conversion.rs`.

#![cfg(all(feature = "read", feature = "write", feature = "fits"))]

mod common;

use std::io::Cursor;

use astroframe::{
    Bounds, Cause, Document, Effect, Format, ImageSpec, Reader, SampleConverter, SampleFormat,
    SampleObserver, SampleRange, SampleRun, SampleSlice, Samples, Subject, WriteOptions,
};
use common::Hdu;
use common::roundtrip::{Native, assert_same_samples, pair_bits};

fn time() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)
}

fn fits() -> WriteOptions {
    WriteOptions::new(Format::Fits).with_creation_time(time())
}

/// The one image of a written FITS file, reread natively.
fn reread(bytes: &[u8]) -> Samples {
    let mut reader = Reader::sequential(Cursor::new(bytes)).expect("reads");
    assert!(reader.next_image().expect("an image"));
    let samples = reader.read_samples().expect("samples");
    assert!(!reader.next_image().expect("the end"));
    samples
}

// ------------------------------------------------------------------ the sources

/// Big-endian bytes of each sample.
macro_rules! be {
    ($values:expr) => {
        $values
            .iter()
            .flat_map(|v| v.to_be_bytes())
            .collect::<Vec<u8>>()
    };
}

/// A FITS primary image of `count` samples laid out as one row, with `cards` after the
/// geometry and `data` as its data unit.
fn fits_source(bitpix: i32, count: usize, cards: &[(&str, &str)], data: Vec<u8>) -> Vec<u8> {
    let (width, height) = if count == 65_536 {
        (256, 256)
    } else {
        (count as u32, 1)
    };
    let mut hdu = Hdu::primary().image_2d(bitpix, width, height);
    for (name, value) in cards {
        hdu = hdu.card(name, value);
    }
    common::file(&[hdu.data(data)])
}

/// One source and the range a caller states for it, if any.
struct Source {
    what: String,
    bytes: Vec<u8>,
    stated: Option<(f64, f64)>,
}

fn source(what: &str, bytes: Vec<u8>, stated: Option<(f64, f64)>) -> Source {
    Source {
        what: what.to_owned(),
        bytes,
        stated,
    }
}

/// FITS sources in the six formats a FITS header reports, the unsigned conventions among them,
/// each unscaled or scaled, with and without a stated range: every 8- and 16-bit value, and a
/// spread at 32 and 64 bits and in the floats.
fn fits_sources() -> Vec<Source> {
    let u8s: Vec<u8> = (0..=u8::MAX).collect();
    let i16s: Vec<i16> = (i16::MIN..=i16::MAX).collect();
    let i32s = [
        i32::MIN,
        -(1 << 24) - 1,
        -1,
        0,
        1,
        257,
        (1 << 24) + 1,
        i32::MAX,
    ];
    let i64s = [
        i64::MIN,
        -(1 << 53) - 1,
        -1,
        0,
        1,
        257,
        (1 << 53) + 1,
        i64::MAX,
    ];
    let f32s = [
        -2.0f32,
        -0.0,
        0.0,
        f32::from_bits(1),
        0.25,
        1.0,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NAN,
        f32::from_bits(0x7fa0_0001),
    ];
    let f64s = [-0.0f64, 0.5, 1e300, -1e-300, f64::INFINITY, f64::NAN, 3.0];
    let unsigned_16 = [("BSCALE", "1"), ("BZERO", "32768")];
    let unsigned_32 = [("BSCALE", "1"), ("BZERO", "2147483648")];
    let unsigned_64 = [("BSCALE", "1"), ("BZERO", "9223372036854775808")];
    let scaled = [("BSCALE", "2"), ("BZERO", "-3")];
    vec![
        source("U8", fits_source(8, 256, &[], u8s.clone()), None),
        source(
            "U8 under (2, -3)",
            fits_source(8, 256, &scaled, u8s.clone()),
            None,
        ),
        source(
            "U8 under (2, -3), a range stated",
            fits_source(8, 256, &scaled, u8s.clone()),
            Some((-3.0, 507.0)),
        ),
        source(
            "U8, a range stated",
            fits_source(8, 256, &[], u8s),
            Some((10.0, 200.0)),
        ),
        source(
            "I16 under (1, 32768)",
            fits_source(16, 65_536, &unsigned_16, be!(i16s)),
            None,
        ),
        source(
            "I16 under (1, 32768), a range stated",
            fits_source(16, 65_536, &unsigned_16, be!(i16s)),
            Some((100.0, 60_000.0)),
        ),
        source("I16", fits_source(16, 65_536, &[], be!(i16s)), None),
        source(
            "I16, a range stated",
            fits_source(16, 65_536, &[], be!(i16s)),
            Some((-32_768.0, 32_767.0)),
        ),
        source(
            "I16 under (0.5, 7), a range stated",
            fits_source(16, 65_536, &[("BSCALE", "0.5"), ("BZERO", "7")], be!(i16s)),
            Some((-100.0, 100.0)),
        ),
        source(
            "I32 under (1, 2^31)",
            fits_source(32, 8, &unsigned_32, be!(i32s)),
            None,
        ),
        source("I32", fits_source(32, 8, &[], be!(i32s)), None),
        source(
            "I32, a range stated",
            fits_source(32, 8, &[], be!(i32s)),
            Some((-1e9, 1e9)),
        ),
        source(
            "I64 under (1, 2^63)",
            fits_source(64, 8, &unsigned_64, be!(i64s)),
            None,
        ),
        source(
            "I64, a range stated",
            fits_source(64, 8, &[], be!(i64s)),
            Some((-1e18, 1e18)),
        ),
        source("F32", fits_source(-32, 10, &[], be!(f32s)), None),
        source(
            "F32, a range stated",
            fits_source(-32, 10, &[], be!(f32s)),
            Some((-1.0, 2.0)),
        ),
        source(
            "F32 under (2, -3), a range stated",
            fits_source(-32, 10, &scaled, be!(f32s)),
            Some((-1.0, 2.0)),
        ),
        source("F64", fits_source(-64, 7, &[], be!(f64s)), None),
        source(
            "F64, a range stated",
            fits_source(-64, 7, &[], be!(f64s)),
            Some((-1.0, 4.0)),
        ),
    ]
}

/// XISF sources for the three unsigned formats a FITS header never reports, and floats with a
/// declared range, a range the reader cannot use, and that range overridden.
#[cfg(feature = "xisf")]
fn xisf_sources() -> Vec<Source> {
    use common::xisf::Unit;
    fn le<T: Copy, const N: usize>(values: &[T], f: fn(T) -> [u8; N]) -> Vec<u8> {
        values.iter().flat_map(|&v| f(v)).collect()
    }
    let image = |format: &str, count: usize, extra: &str, data: Vec<u8>| {
        let template =
            format!(r#"<Image geometry="{count}:1:1" sampleFormat="{format}" {extra} {{loc}}/>"#);
        Unit::new().attached(&template, data).build()
    };
    let u16s: Vec<u16> = (0..=u16::MAX).collect();
    let u32s = [0u32, 1, 257, (1 << 24) + 1, u32::MAX - 1, u32::MAX];
    let u64s = [0u64, 1, 257, (1 << 53) + 1, u64::MAX - 1, u64::MAX];
    let f32s = [0.0f32, -0.0, 0.5, 1.0, 2.0, f32::NAN];
    vec![
        source(
            "UInt16",
            image("UInt16", 65_536, "", le(&u16s, u16::to_le_bytes)),
            None,
        ),
        source(
            "UInt16, a range stated",
            image("UInt16", 65_536, "", le(&u16s, u16::to_le_bytes)),
            Some((0.0, 4095.0)),
        ),
        source(
            "UInt32",
            image("UInt32", 6, "", le(&u32s, u32::to_le_bytes)),
            None,
        ),
        source(
            "UInt64",
            image("UInt64", 6, "", le(&u64s, u64::to_le_bytes)),
            None,
        ),
        source(
            "Float32, declared 0:1",
            image("Float32", 6, r#"bounds="0:1""#, le(&f32s, f32::to_le_bytes)),
            None,
        ),
        source(
            "Float32, declared 1:1",
            image("Float32", 6, r#"bounds="1:1""#, le(&f32s, f32::to_le_bytes)),
            None,
        ),
        source(
            "Float32, declared 1:1, a range stated",
            image("Float32", 6, r#"bounds="1:1""#, le(&f32s, f32::to_le_bytes)),
            Some((-1.0, 1.0)),
        ),
    ]
}

#[cfg(not(feature = "xisf"))]
fn xisf_sources() -> Vec<Source> {
    Vec::new()
}

// ------------------------------------------------------------------ criterion 12

/// Criterion 12, *Normalized output is the reader's normalization*: for every source, the
/// description built from its header and written through `SampleConverter::normalize()` with
/// the source's own samples rereads as the bits `read_image_into` gives the source, under
/// `set_bounds` where the description states a range the header did not, exhaustively at 8 and
/// 16 bits. The converter declines exactly where the header's `bounds()` is `Unavailable` and
/// no range has been stated since.
#[test]
fn normalized_output_is_the_readers_normalization() {
    let options = fits().with_sample_converter(SampleConverter::normalize());
    let mut formats = std::collections::BTreeSet::new();
    let mut declined = 0;
    for source in fits_sources().into_iter().chain(xisf_sources()) {
        let what = &source.what;
        let mut reader = Reader::seekable(Cursor::new(&source.bytes)).expect("reads");
        assert!(reader.next_image().expect("an image"), "{what}");
        let header = reader.current_header().expect("a header");
        let mut document = Document::from_header(&header).expect("describable");
        if let Some((lo, hi)) = source.stated {
            document.images_mut()[0].bounds = SampleRange::new(lo, hi);
            reader.set_bounds(lo, hi).expect("a range");
        }
        let native = reader.read_samples().expect("samples");
        formats.insert(format!("{:?}", native.format()));
        let plan = options.plan(&document);
        let unavailable =
            matches!(header.bounds(), Bounds::Unavailable(_)) && source.stated.is_none();
        let declines = plan.report().findings().iter().any(|f| {
            f.effect() == Effect::Refused
                && f.cause() == Some(Cause::Declined)
                && f.subject() == Subject::Samples
        });
        assert_eq!(declines, unavailable, "{what}: {}", plan.report());
        if declines {
            declined += 1;
            assert!(plan.is_refused(), "{what}");
            continue;
        }
        let mut normalized = vec![0f32; document.images()[0].sample_count()];
        let mut normalizer = Reader::seekable(Cursor::new(&source.bytes)).expect("reads");
        assert!(normalizer.next_image().expect("an image"));
        if let Some((lo, hi)) = source.stated {
            normalizer.set_bounds(lo, hi).expect("a range");
        }
        normalizer
            .read_image_into(&mut normalized)
            .expect("normalizes");
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        writer.write_image(native.as_slice()).expect("writes");
        let (bytes, report) = writer.finish().expect("finishes");
        common::appendix_a::assert_conforming_fits_parses(&bytes, &report, "the converted file");
        assert_eq!(
            report.images()[0].written_format(),
            SampleFormat::F32,
            "{what}"
        );
        let back = reread(&bytes);
        assert_eq!(back.format(), SampleFormat::F32, "{what}");
        assert_same_samples(&back, Native::f32s(normalized), what);
    }
    assert!(declined >= 4, "the declining sources were not reached");
    let expected: &[&str] = if cfg!(feature = "xisf") {
        &["F32", "F64", "I16", "I32", "I64", "U16", "U32", "U64", "U8"]
    } else {
        &["F32", "F64", "I16", "I32", "I64", "U8"]
    };
    assert_eq!(formats.into_iter().collect::<Vec<_>>(), expected);
}

// ------------------------------------------------------------------ criterion 13

/// What a physical-value converter writes for `samples` of `image`, reread.
fn physical(converter: SampleConverter, image: ImageSpec, samples: SampleSlice<'_>) -> Samples {
    let document = Document::from(image);
    let (bytes, report) = fits()
        .with_sample_converter(converter)
        .write(Vec::new(), &document, samples)
        .expect("writes");
    assert!(
        report
            .findings()
            .iter()
            .any(|f| f.effect() == Effect::Converted && f.subject() == Subject::Samples),
        "{report}"
    );
    reread(&bytes)
}

fn image(count: usize, format: SampleFormat, pair: Option<(f64, f64)>) -> ImageSpec {
    let image = ImageSpec::new(count as u32, 1, 1, format).expect("sizes");
    match pair {
        Some((bscale, bzero)) => image.with_fits_scaling(bscale, bzero).expect("a pair"),
        None => image,
    }
}

/// Criterion 13 at 8 and 16 bits, exhaustively: `U8`, `U16` and `I16` with no scaling, (1, 0)
/// or `I16`'s Table 11 pair are exact through both converters, and under any other scaling each
/// sample is step 1's two roundings, then for `physical_f32` the cast. No clamp follows.
#[test]
fn physical_values_are_exact_at_8_and_16_bits() {
    let u8s: Vec<u8> = (0..=u8::MAX).collect();
    let u16s: Vec<u16> = (0..=u16::MAX).collect();
    let i16s: Vec<i16> = (i16::MIN..=i16::MAX).collect();
    let f32 = SampleConverter::physical_f32;
    let f64 = SampleConverter::physical_f64;
    for pair in [None, Some((1.0, 0.0))] {
        let got = physical(
            f32(),
            image(256, SampleFormat::U8, pair),
            SampleSlice::U8(&u8s),
        );
        assert!(
            Native::from(&got) == Native::f32s(u8s.iter().map(|&v| f32::from(v))),
            "{pair:?}"
        );
        let got = physical(
            f64(),
            image(256, SampleFormat::U8, pair),
            SampleSlice::U8(&u8s),
        );
        assert!(
            Native::from(&got) == Native::f64s(u8s.iter().map(|&v| f64::from(v))),
            "{pair:?}"
        );
        let got = physical(
            f32(),
            image(65_536, SampleFormat::U16, pair),
            SampleSlice::U16(&u16s),
        );
        assert!(Native::from(&got) == Native::f32s(u16s.iter().map(|&v| f32::from(v))));
        let got = physical(
            f64(),
            image(65_536, SampleFormat::U16, pair),
            SampleSlice::U16(&u16s),
        );
        assert!(Native::from(&got) == Native::f64s(u16s.iter().map(|&v| f64::from(v))));
        let got = physical(
            f32(),
            image(65_536, SampleFormat::I16, pair),
            SampleSlice::I16(&i16s),
        );
        assert!(Native::from(&got) == Native::f32s(i16s.iter().map(|&v| f32::from(v))));
        let got = physical(
            f64(),
            image(65_536, SampleFormat::I16, pair),
            SampleSlice::I16(&i16s),
        );
        assert!(Native::from(&got) == Native::f64s(i16s.iter().map(|&v| f64::from(v))));
    }
    // `I16` under its Table 11 pair denotes the unsigned integers, exactly.
    let table_11 = Some((1.0, 32_768.0));
    let unsigned = || i16s.iter().map(|&v| i32::from(v) + 32_768);
    let got = physical(
        f32(),
        image(65_536, SampleFormat::I16, table_11),
        SampleSlice::I16(&i16s),
    );
    assert!(Native::from(&got) == Native::f32s(unsigned().map(|v| v as f32)));
    let got = physical(
        f64(),
        image(65_536, SampleFormat::I16, table_11),
        SampleSlice::I16(&i16s),
    );
    assert!(Native::from(&got) == Native::f64s(unsigned().map(f64::from)));
    // Any other scaling: `bscale * raw + bzero` in `f64`, two roundings, then the cast.
    for (bscale, bzero) in [(0.1, 0.3), (2.0, -3.0), (0.0, 5.0), (-1.5e-7, 1e10)] {
        let pair = Some((bscale, bzero));
        let step_1 = |v: f64| bscale * v + bzero;
        let got = physical(
            f64(),
            image(256, SampleFormat::U8, pair),
            SampleSlice::U8(&u8s),
        );
        assert!(Native::from(&got) == Native::f64s(u8s.iter().map(|&v| step_1(f64::from(v)))));
        let got = physical(
            f32(),
            image(65_536, SampleFormat::I16, pair),
            SampleSlice::I16(&i16s),
        );
        let want = Native::f32s(i16s.iter().map(|&v| step_1(f64::from(v)) as f32));
        assert!(Native::from(&got) == want, "({bscale}, {bzero})");
        let got = physical(
            f64(),
            image(65_536, SampleFormat::I16, pair),
            SampleSlice::I16(&i16s),
        );
        let want = Native::f64s(i16s.iter().map(|&v| step_1(f64::from(v))));
        assert!(Native::from(&got) == want, "({bscale}, {bzero})");
    }
}

/// Criterion 13 at 32 and 64 bits and in the floats, against literals: either side of 2^24 and
/// 2^53, the extremes, and the `I64` value that reaches `0.0` under its Table 11 pair.
#[test]
fn physical_values_at_32_and_64_bits_and_in_the_floats() {
    let f32 = SampleConverter::physical_f32;
    let f64 = SampleConverter::physical_f64;
    let u32s = [0u32, (1 << 24) - 1, 1 << 24, (1 << 24) + 1, u32::MAX];
    let got = physical(
        f64(),
        image(5, SampleFormat::U32, None),
        SampleSlice::U32(&u32s),
    );
    assert_eq!(
        Native::from(&got),
        Native::f64s([
            0.0,
            16_777_215.0,
            16_777_216.0,
            16_777_217.0,
            4_294_967_295.0
        ])
    );
    let got = physical(
        f32(),
        image(5, SampleFormat::U32, None),
        SampleSlice::U32(&u32s),
    );
    assert_eq!(
        Native::from(&got),
        Native::f32s([
            0.0,
            16_777_215.0,
            16_777_216.0,
            16_777_216.0,
            4_294_967_296.0
        ])
    );
    let i32s = [i32::MIN, -(1 << 24) - 1, -1, (1 << 24) + 1, i32::MAX];
    let got = physical(
        f64(),
        image(5, SampleFormat::I32, None),
        SampleSlice::I32(&i32s),
    );
    assert_eq!(
        Native::from(&got),
        Native::f64s([
            -2_147_483_648.0,
            -16_777_217.0,
            -1.0,
            16_777_217.0,
            2_147_483_647.0
        ])
    );
    let got = physical(
        f32(),
        image(5, SampleFormat::I32, None),
        SampleSlice::I32(&i32s),
    );
    assert_eq!(
        Native::from(&got),
        Native::f32s([
            -2_147_483_648.0,
            -16_777_216.0,
            -1.0,
            16_777_216.0,
            2_147_483_648.0
        ])
    );
    // `I32` under its Table 11 pair: the unsigned integers, exact in `f64`.
    let got = physical(
        f64(),
        image(5, SampleFormat::I32, Some((1.0, 2_147_483_648.0))),
        SampleSlice::I32(&i32s),
    );
    assert_eq!(
        Native::from(&got),
        Native::f64s([
            0.0,
            2_130_706_431.0,
            2_147_483_647.0,
            2_164_260_865.0,
            4_294_967_295.0
        ])
    );
    let u64s = [(1 << 53) - 1, 1 << 53, (1 << 53) + 1, u64::MAX];
    let got = physical(
        f64(),
        image(4, SampleFormat::U64, None),
        SampleSlice::U64(&u64s),
    );
    assert_eq!(
        Native::from(&got),
        Native::f64s([
            9_007_199_254_740_991.0,
            9_007_199_254_740_992.0,
            9_007_199_254_740_992.0,
            18_446_744_073_709_551_616.0,
        ])
    );
    let got = physical(
        f32(),
        image(4, SampleFormat::U64, None),
        SampleSlice::U64(&u64s),
    );
    assert_eq!(
        Native::from(&got),
        Native::f32s([
            9_007_199_254_740_992.0,
            9_007_199_254_740_992.0,
            9_007_199_254_740_992.0,
            18_446_744_073_709_551_616.0,
        ])
    );
    // `I64` under its Table 11 pair: `i64::MIN` reaches exactly 0.0, and the addition rounds
    // where the widening did not.
    let i64s = [i64::MIN, i64::MIN + 1, -1, 0, i64::MAX];
    let got = physical(
        f64(),
        image(
            5,
            SampleFormat::I64,
            Some((1.0, 9_223_372_036_854_775_808.0)),
        ),
        SampleSlice::I64(&i64s),
    );
    assert_eq!(
        Native::from(&got),
        Native::f64s([
            0.0,
            0.0,
            9_223_372_036_854_775_808.0,
            9_223_372_036_854_775_808.0,
            18_446_744_073_709_551_616.0,
        ])
    );
    let got = physical(
        f64(),
        image(5, SampleFormat::I64, None),
        SampleSlice::I64(&i64s),
    );
    assert_eq!(
        Native::from(&got),
        Native::f64s([
            -9_223_372_036_854_775_808.0,
            -9_223_372_036_854_775_808.0,
            -1.0,
            0.0,
            9_223_372_036_854_775_808.0,
        ])
    );
    // `F32` widens exactly, every bit of a NaN's payload aside from what the widening defines,
    // and nothing is clamped.
    let f32s = [
        -0.0f32,
        f32::from_bits(1),
        f32::MAX,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.1,
    ];
    let got = physical(
        f64(),
        image(6, SampleFormat::F32, None),
        SampleSlice::F32(&f32s),
    );
    assert_eq!(Native::from(&got), Native::f64s(f32s.map(f64::from)));
    let nan = physical(
        f64(),
        image(1, SampleFormat::F32, None),
        SampleSlice::F32(&[f32::NAN]),
    );
    assert!(matches!(nan, Samples::F64(ref v) if v[0].is_nan()));
    // `F64` narrows to 24 bits, and past `f32::MAX` to an infinity.
    let f64s = [
        f64::from_bits(0x3FF0_0000_0040_0000), // 1 + 2^-30
        -0.0,
        1e300,
        -1e300,
        0.1,
        f64::INFINITY,
    ];
    let got = physical(
        f32(),
        image(6, SampleFormat::F64, None),
        SampleSlice::F64(&f64s),
    );
    assert_eq!(
        Native::from(&got),
        Native::f32s([
            1.0,
            -0.0,
            f32::INFINITY,
            f32::NEG_INFINITY,
            0.1,
            f32::INFINITY
        ])
    );
    let nan = physical(
        f32(),
        image(1, SampleFormat::F64, None),
        SampleSlice::F64(&[f64::NAN]),
    );
    assert!(matches!(nan, Samples::F32(ref v) if v[0].is_nan()));
    // Neither converter applies to an image already of the type it writes.
    for (converter, format) in [(f32(), SampleFormat::F32), (f64(), SampleFormat::F64)] {
        let plan = fits()
            .with_sample_converter(converter)
            .plan(&Document::from(image(1, format, None)));
        assert!(
            plan.report()
                .findings()
                .iter()
                .all(|f| f.effect() != Effect::Converted)
        );
    }
}

// ------------------------------------------------------------------ the observer sketch

/// The least and greatest value written, NaN aside.
struct Extent {
    min: f64,
    max: f64,
}

impl SampleObserver for Extent {
    fn after_conversion(&mut self, run: SampleRun<'_>) {
        // what the file holds
        for value in run.samples().iter_f64().filter(|v| !v.is_nan()) {
            (self.min, self.max) = (self.min.min(value), self.max.max(value));
        }
    }
}

/// The observer sketch of the design, as written: normalized frames to XISF, measured as they
/// are written from a reader's chunks, with the results read after `finish`. It runs below
/// where the build writes XISF, and its FITS form beside it.
#[cfg_attr(not(feature = "xisf"), allow(dead_code))]
fn the_observer_sketch<S: astroframe::Source>(
    chunks: &mut astroframe::Chunks<'_, S>,
    document: &Document,
    dst: &std::path::Path,
) -> astroframe::Result<()> {
    let options =
        WriteOptions::new(Format::Xisf).with_sample_converter(SampleConverter::normalize());
    let mut extent = Extent {
        min: f64::INFINITY,
        max: f64::NEG_INFINITY,
    };
    let mut writer = options
        .plan(document)
        .create(dst)?
        .with_observer(&mut extent);
    while let Some(chunk) = chunks.next_chunk()? {
        writer.write_at(chunk.range().start, chunk.samples())?; // the source's own samples
    }
    let (_file, _report) = writer.finish()?; // `extent` was lent, and is
    println!("{} to {}", extent.min, extent.max); // the caller's again
    Ok(())
}

/// The sketch as written, over a reader's chunks of a FITS frame, into a file: the extent is
/// that of the normalized samples the XISF unit holds.
#[cfg(feature = "xisf")]
#[test]
fn the_observer_sketch_runs() -> astroframe::Result<()> {
    let i16s: Vec<i16> = (-500..500).collect();
    let bytes = fits_source(16, 1000, &[("BSCALE", "1"), ("BZERO", "32768")], be!(i16s));
    let mut reader = Reader::seekable(Cursor::new(&bytes))?;
    assert!(reader.next_image()?);
    let document = Document::from_header(&reader.current_header()?)?;
    let dst = std::env::temp_dir().join(format!("astroframe-sketch-{}.xisf", std::process::id()));
    let mut chunks = reader.chunks();
    let result = the_observer_sketch(&mut chunks, &document, &dst);
    let written = std::fs::read(&dst);
    let _ = std::fs::remove_file(&dst);
    result?;
    let mut reader = Reader::seekable(Cursor::new(written.expect("the file")))?;
    assert!(reader.next_image()?);
    assert_eq!(
        reader.current_header()?.sample_format(),
        Some(astroframe::SampleFormat::F32)
    );
    let got = Native::from(reader.read_samples()?);
    // The same conversion into FITS holds the same bits.
    let (fits_bytes, _) = fits()
        .with_sample_converter(SampleConverter::normalize())
        .write(Vec::new(), &document, reread(&bytes).as_slice())?;
    assert_same_samples(got, reread(&fits_bytes), "the sketch's samples");
    Ok(())
}

/// The sketch's shape on a FITS target, run over a reader's chunks: the extent is that of the
/// normalized samples the file holds.
#[test]
fn the_observer_sketch_runs_on_fits() -> astroframe::Result<()> {
    let i16s: Vec<i16> = (-500..500).collect();
    let bytes = fits_source(16, 1000, &[("BSCALE", "1"), ("BZERO", "32768")], be!(i16s));
    let mut reader = Reader::seekable(Cursor::new(&bytes))?;
    assert!(reader.next_image()?);
    let document = Document::from_header(&reader.current_header()?)?;
    let options = fits().with_sample_converter(SampleConverter::normalize());
    let mut extent = Extent {
        min: f64::INFINITY,
        max: f64::NEG_INFINITY,
    };
    let mut writer = options
        .plan(&document)
        .sequential(Vec::new())?
        .with_observer(&mut extent);
    let mut chunks = reader.chunks();
    while let Some(chunk) = chunks.next_chunk()? {
        writer.write_at(chunk.range().start, chunk.samples())?;
    }
    let (bytes, _report) = writer.finish()?;
    let written = reread(&bytes);
    let values: Vec<f64> = written.as_slice().iter_f64().collect();
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert_eq!(pair_bits((extent.min, extent.max)), pair_bits((min, max)));
    Ok(())
}

// ------------------------------------------------------------------ the reader's chunks

/// The ranges this crate's reader yields chunk by chunk for the first image of `bytes`.
fn chunk_ranges(bytes: Vec<u8>) -> Vec<std::ops::Range<usize>> {
    let mut reader = Reader::sequential(Cursor::new(bytes)).expect("reads");
    assert!(reader.next_image().expect("an image"));
    let mut chunks = reader.chunks();
    let mut ranges = Vec::new();
    while let Some(chunk) = chunks.next_chunk().expect("a chunk") {
        ranges.push(chunk.range());
    }
    ranges
}

/// The geometry of the chunked supply: more than one scratch's worth of `F32` in each channel.
const CHUNKED: (u32, u32, u32) = (300, 250, 2);

/// Criterion 14, *A conversion does not depend on how samples arrive*, for the supply the
/// writer side cannot build without a reader, in `order`: each built-in and one
/// `Conversion::map` closure, supplied in the ranges `ranges` names on both sinks, give the
/// file written whole, and the closure is called once per supplied sample.
fn a_conversion_in_ranges_is_the_whole_write(
    order: astroframe::FeedOrder,
    ranges: &[std::ops::Range<usize>],
) {
    use astroframe::Conversion;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (width, height, channels) = CHUNKED;
    let count = (width * height * channels) as usize;
    assert!(
        ranges.len() > channels as usize,
        "{order:?}: {} chunks",
        ranges.len()
    );
    let samples: Vec<u16> = (0..count).map(|i| (i * 7919 + 3) as u16).collect();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let closure = SampleConverter::new("counts", move |_, _| {
        let counted = Arc::clone(&counted);
        Conversion::map(move |v: u16| {
            counted.fetch_add(1, Ordering::SeqCst);
            (v >> 8) as u8
        })
    });
    for (name, converter) in [
        ("normalize", SampleConverter::normalize()),
        ("physical-f32", SampleConverter::physical_f32()),
        ("physical-f64", SampleConverter::physical_f64()),
        ("closure", closure),
    ] {
        let options = fits().with_sample_converter(converter);
        let document = Document::from(
            ImageSpec::new(width, height, channels, SampleFormat::U16)
                .expect("sizes")
                .with_feed_order(order),
        );
        let reference = options
            .write(Vec::new(), &document, SampleSlice::U16(&samples))
            .expect("writes")
            .0;
        calls.store(0, Ordering::SeqCst);
        for seekable in [false, true] {
            let plan = options.plan(&document);
            let mut writer = if seekable {
                plan.seekable(Cursor::new(Vec::new())).expect("opens")
            } else {
                plan.sequential(Cursor::new(Vec::new())).expect("opens")
            };
            for range in ranges {
                writer
                    .write_at(range.start, SampleSlice::U16(&samples[range.clone()]))
                    .expect("the next chunk");
            }
            let bytes = writer.finish().expect("finishes").0.into_inner();
            assert!(
                bytes == reference,
                "{name}, {order:?}, the reader's chunks, seekable = {seekable}: the bytes differ"
            );
        }
        if name == "closure" {
            assert_eq!(calls.load(Ordering::SeqCst), 2 * count, "once per sample");
        }
    }
}

/// In `Planar` order, the chunks the reader yields for a FITS image of the geometry.
#[test]
fn a_conversion_does_not_depend_on_the_readers_fits_chunks() {
    let (width, height, channels) = CHUNKED;
    let document =
        Document::from(ImageSpec::new(width, height, channels, SampleFormat::U16).expect("sizes"));
    let zeros = Samples::zeroed(SampleFormat::U16, document.images()[0].sample_count());
    let bytes = fits()
        .write(Vec::new(), &document, zeros.as_slice())
        .expect("writes")
        .0;
    a_conversion_in_ranges_is_the_whole_write(astroframe::FeedOrder::Planar, &chunk_ranges(bytes));
}

/// In `RowInterleaved` order, the chunks the reader yields for an XISF image of the geometry
/// in `Normal` pixel storage.
#[cfg(feature = "xisf")]
#[test]
fn a_conversion_does_not_depend_on_the_readers_row_interleaved_chunks() {
    let (width, height, channels) = CHUNKED;
    let stored = vec![0u8; (width * height * channels * 2) as usize];
    let attrs = format!(
        r#"geometry="{width}:{height}:{channels}" sampleFormat="UInt16" pixelStorage="Normal""#
    );
    let xisf = common::xisf::attached_image(&attrs, stored);
    a_conversion_in_ranges_is_the_whole_write(
        astroframe::FeedOrder::RowInterleaved,
        &chunk_ranges(xisf),
    );
}

// ------------------------------------------------------------------ the observer, reread

/// Each tap's runs, placed at their ranges.
struct Taps {
    before: Vec<Option<Native>>,
    after: Vec<Option<Native>>,
}

impl Taps {
    fn new(count: usize) -> Taps {
        Taps {
            before: vec![None; count],
            after: vec![None; count],
        }
    }

    fn place(slots: &mut [Option<Native>], run: &SampleRun<'_>) {
        let samples = Native::from(run.samples());
        for (k, at) in run.range().enumerate() {
            assert!(slots[at].is_none(), "sample {at} shown twice");
            slots[at] = Some(samples.range(k, k + 1));
        }
    }

    /// The samples a tap was shown, every one exactly once.
    fn concatenated(slots: &[Option<Native>], format: SampleFormat) -> Native {
        let mut all = Native::empty(format);
        for (at, sample) in slots.iter().enumerate() {
            all.extend(
                sample
                    .as_ref()
                    .unwrap_or_else(|| panic!("sample {at} never shown")),
            );
        }
        all
    }
}

impl SampleObserver for Taps {
    fn before_conversion(&mut self, run: SampleRun<'_>) {
        Taps::place(&mut self.before, &run);
    }

    fn after_conversion(&mut self, run: SampleRun<'_>) {
        Taps::place(&mut self.after, &run);
    }
}

/// Criterion 38 against a reread: the runs shown at `before_conversion` form the supplied
/// image, every sample once by its bits, and those shown at `after_conversion` are the
/// samples this crate's reader returns from the written file, with no converter (`U16`, which
/// the reader returns as stored, so through the Table 11 flip) and through `physical_f32()`,
/// in runs of 7.
#[test]
fn the_observers_taps_are_the_supplied_and_the_reread_samples() {
    let supplied: Vec<u16> = (0..60).map(|i| (i * 1093 + 7) as u16).collect();
    for (name, options, written) in [
        ("no converter", fits(), SampleFormat::U16),
        (
            "physical-f32",
            fits().with_sample_converter(SampleConverter::physical_f32()),
            SampleFormat::F32,
        ),
    ] {
        let document = Document::from(ImageSpec::new(5, 4, 3, SampleFormat::U16).expect("sizes"));
        let mut taps = Taps::new(supplied.len());
        let mut writer = options
            .plan(&document)
            .sequential(Vec::new())
            .expect("opens")
            .with_observer(&mut taps);
        for from in (0..supplied.len()).step_by(7) {
            let to = supplied.len().min(from + 7);
            writer
                .write_at(from, SampleSlice::U16(&supplied[from..to]))
                .expect("writes");
        }
        let (bytes, _) = writer.finish().expect("finishes");
        assert_same_samples(
            Taps::concatenated(&taps.before, SampleFormat::U16),
            Native::U16(supplied.clone()),
            &format!("{name}: before_conversion"),
        );
        // The reader returns unsigned samples as stored, through the flip.
        let after = Taps::concatenated(&taps.after, written);
        let after = match written {
            SampleFormat::U16 => after.flipped(),
            _ => after,
        };
        assert_same_samples(after, reread(&bytes), &format!("{name}: after_conversion"));
    }
}

// ------------------------------------------------------------------ criteria 36 and 37

/// Every native image of `bytes`, reread.
fn natives(bytes: &[u8]) -> Vec<Native> {
    let mut reader = Reader::sequential(Cursor::new(bytes)).expect("reads");
    let mut out = Vec::new();
    while reader.next_image().expect("walks") {
        out.push(Native::from(reader.read_samples().expect("samples")));
    }
    out
}

/// Criterion 37 on both targets: beside a converted image the copies of `BITPIX`, `BSCALE`,
/// `BZERO` and `BLANK` the plan keeps are what the written file rereads, and the reread equals
/// `WritePlan::document()` under the comparison rules, a difference only where one of the four
/// equivalences restates it. The samples are compared by criteria 12 and 13 above, so the diff
/// is given the reread's own.
#[test]
fn the_conversion_keywords_reread_as_the_plans_document() {
    use astroframe::{Conversion, Keyword};
    use common::roundtrip::{Category, Loss, diff_fits};
    let card = |name: &str, value: &str| Keyword::literal(name, value).with_comment("c");
    let mut cases = Vec::new();
    let mut i = image(2, SampleFormat::U16, None);
    *i.keywords_mut() = vec![
        card("BITPIX", "16"),
        card("BZERO", "32768"),
        card("BSCALE", "1"),
        card("BLANK", "0"),
        card("BITPIX", "8"),
        card("DATAMIN", "0"),
    ];
    let float = SampleConverter::new("float", |_, _| {
        Conversion::map(|v: u16| f32::from(v))
            .with_bounds(SampleRange::new(0.0, 65_535.0).expect("a range"))
    });
    cases.push((
        "U16 to F32",
        Document::from(i),
        float,
        Native::U16(vec![0, u16::MAX]),
    ));
    let mut i = image(2, SampleFormat::I16, Some((1.0, 32768.0)));
    *i.keywords_mut() = vec![
        card("BITPIX", "16"),
        card("BSCALE", "1"),
        card("BZERO", "32768"),
        card("BLANK", "-32768"),
        Keyword::string("BUNIT", "ADU").with_comment("c"),
    ];
    cases.push((
        "physical-f32 on I16 under the pair",
        Document::from(i),
        SampleConverter::physical_f32(),
        Native::I16(vec![i16::MIN, i16::MAX]),
    ));
    let targets: &[Format] = if cfg!(feature = "xisf") {
        &[Format::Fits, Format::Xisf]
    } else {
        &[Format::Fits]
    };
    for (what, document, converter, samples) in cases {
        for &target in targets {
            let options = WriteOptions::new(target)
                .with_creation_time(time())
                .with_sample_converter(converter.clone());
            let plan = options.plan(&document);
            assert!(!plan.is_refused(), "{what}, {target:?}: {}", plan.report());
            let mut writer = options
                .plan(&document)
                .sequential(Vec::new())
                .expect("opens");
            writer
                .write_image(samples.to_samples().as_slice())
                .expect("writes");
            let (bytes, _) = writer.finish().expect("finishes");
            let back = natives(&bytes);
            let diff = match target {
                Format::Fits => diff_fits(plan.document(), plan.report().images(), &bytes, &back),
                _ => xisf_diff(plan.document(), plan.report().images(), &bytes, &back),
            };
            // The stated range FITS has no home for is a `NotWritten` of its own, criterion 27's.
            let lost: Vec<_> = diff
                .iter()
                .filter(|d| d.loss == Loss::Lost)
                .filter(|d| matches!(d.category, Category::Keywords | Category::Scaling))
                .collect();
            assert!(lost.is_empty(), "{what}, {target:?}: {lost:?}");
        }
    }
}

#[cfg(feature = "xisf")]
use common::roundtrip::diff_xisf as xisf_diff;

#[cfg(not(feature = "xisf"))]
fn xisf_diff(
    _: &Document,
    _: &[astroframe::ImageReport],
    _: &[u8],
    _: &[Native],
) -> Vec<common::roundtrip::Difference> {
    unreachable!("no XISF target in this build")
}

/// XISF to XISF and FITS to XISF: the reread of a converted image, under the conversions a
/// caller and the built-ins state.
#[cfg(feature = "xisf")]
mod xisf {
    use super::*;
    use astroframe::Conversion;
    use common::xisf::Unit;

    fn options() -> WriteOptions {
        WriteOptions::new(Format::Xisf).with_creation_time(time())
    }

    /// The one image of `bytes`: its header, native samples, and normalized samples.
    fn read(bytes: &[u8]) -> (astroframe::Header, Samples, Vec<f32>) {
        let mut reader = Reader::seekable(Cursor::new(bytes)).expect("reads");
        assert!(reader.next_image().expect("an image"));
        let header = reader.current_header().expect("a header");
        let samples = reader.read_samples().expect("samples");
        let mut images = Reader::seekable(Cursor::new(bytes)).expect("reads");
        assert!(images.next_image().expect("an image"));
        let mut normalized = vec![0f32; samples.len()];
        images.read_image_into(&mut normalized).expect("normalizes");
        (header, samples, normalized)
    }

    fn write(options: &WriteOptions, document: &Document, samples: SampleSlice<'_>) -> Vec<u8> {
        let plan = options.plan(document);
        assert!(!plan.is_refused(), "{}", plan.report());
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        writer.write_image(samples).expect("writes");
        writer.finish().expect("finishes").0
    }

    /// Every 8- and 16-bit image that denotes unsigned integers, FITS and XISF.
    fn unsigned_sources() -> Vec<(&'static str, Vec<u8>)> {
        let u8s: Vec<u8> = (0..=u8::MAX).collect();
        let i16s: Vec<i16> = (i16::MIN..=i16::MAX).collect();
        let u16s: Vec<u16> = (0..=u16::MAX).collect();
        let xisf = |format: &str, count: usize, data: Vec<u8>| {
            let template =
                format!(r#"<Image geometry="{count}:1:1" sampleFormat="{format}" {{loc}}/>"#);
            Unit::new().attached(&template, data).build()
        };
        vec![
            ("FITS BITPIX 8", fits_source(8, 256, &[], u8s.clone())),
            (
                "FITS BITPIX 16 under BZERO 32768",
                fits_source(16, 65_536, &[("BZERO", "32768")], be!(i16s)),
            ),
            ("XISF UInt8", xisf("UInt8", 256, u8s)),
            (
                "XISF UInt16",
                xisf(
                    "UInt16",
                    65_536,
                    u16s.iter().flat_map(|v| v.to_le_bytes()).collect(),
                ),
            ),
        ]
    }

    /// An 8- or 16-bit image that denotes unsigned integers, converted to physical values on an
    /// XISF target, normalizes to the bits the source normalizes to, at every value.
    #[test]
    fn physical_values_normalize_as_the_source_does() {
        for (what, source) in unsigned_sources() {
            let (header, samples, normalized) = read(&source);
            let document = Document::from_header(&header).expect("describable");
            for converter in [
                SampleConverter::physical_f32(),
                SampleConverter::physical_f64(),
            ] {
                let name = format!("{what}, {converter:?}");
                let options = options().with_sample_converter(converter);
                let bytes = write(&options, &document, samples.as_slice());
                let (_, written, again) = read(&bytes);
                assert!(
                    matches!(written.format(), SampleFormat::F32 | SampleFormat::F64),
                    "{name}"
                );
                assert_same_samples(Samples::F32(again), Native::f32s(normalized.clone()), &name);
            }
        }
    }

    /// A `Conversion::map(..).with_bounds(range)` on an XISF target writes the range it states.
    #[test]
    fn a_stated_converted_range_is_written() {
        let mut image = image(3, SampleFormat::U16, None);
        image.bounds = SampleRange::new(0.0, 65_535.0);
        let document = Document::from(image);
        for (lo, hi) in [(0.0, 1.0), (-2.5, 7.0)] {
            let converter = SampleConverter::new("stating", move |_, _| {
                Conversion::map(|v: u16| f32::from(v) / 65_535.0)
                    .with_bounds(SampleRange::new(lo, hi).expect("a range"))
            });
            let options = options().with_sample_converter(converter);
            let bytes = write(&options, &document, SampleSlice::U16(&[0, 1, u16::MAX]));
            let (header, _, _) = read(&bytes);
            match header.bounds() {
                Bounds::Declared(range) => assert_eq!(
                    (range.lo().to_bits(), range.hi().to_bits()),
                    (lo.to_bits(), hi.to_bits())
                ),
                other => panic!("({lo}, {hi}): {other:?}"),
            }
        }
    }
}
