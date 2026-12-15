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
    Cause, Document, Effect, Format, Header, Keyword, KeywordOrigin, Reader, SampleFormat,
    SampleRange, Subject, WriteOptions, WritePlan,
};
use common::agree::assert_query_and_write_agree;
use common::roundtrip::{Native, Tuple, assert_crossed_samples, tuples, xisf_tuples};
use common::xisf::Unit;
use common::{Hdu, assert_same_bits, card, file};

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

/// [`read`], and the document the header constructors give its positions, every property
/// block fetched by the reader that described it, as a copy is made (§ Same-format copies).
fn described(bytes: &[u8]) -> (Vec<Position>, Document) {
    let positions = read(bytes);
    let mut reader = Reader::seekable(Cursor::new(bytes.to_vec())).expect("reads");
    let mut document = Document::new();
    while reader.next_image().expect("walks") {
        let header = reader.current_header().expect("a header");
        document.push_header(&header).expect("a decodable position");
    }
    reader
        .read_property_blocks(document.properties_mut())
        .expect("fetches");
    for image in document.images_mut() {
        reader
            .read_property_blocks(image.properties_mut())
            .expect("fetches");
    }
    (positions, document)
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
    cross_under(source, options(target), adjust, what)
}

/// [`cross`] under `options`.
fn cross_under(
    source: &[u8],
    options: WriteOptions,
    adjust: impl FnOnce(&mut Document),
    what: &str,
) -> (WritePlan, Vec<u8>) {
    let (positions, mut document) = described(source);
    adjust(&mut document);
    let plan = options.plan(&document);
    assert!(!plan.is_refused(), "{what}: {}", plan.report());
    let samples: Vec<Native> = positions.into_iter().map(|p| p.native).collect();
    let bytes = assert_query_and_write_agree(&options, &document, &samples, what);
    (plan, bytes)
}

/// The document the header constructors give every position.
fn describe(positions: &[Position]) -> Document {
    let mut document = Document::new();
    for position in positions {
        document
            .push_header(&position.header)
            .expect("a decodable position");
    }
    document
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

// ------------------------------------------------------------------ criterion 45

/// The findings of `plan` as (image, subject, effect, cause), a subject by its kind and name.
fn shapes(plan: &WritePlan) -> Vec<(Option<usize>, String, Effect, Option<Cause>)> {
    plan.report()
        .findings()
        .iter()
        .map(|f| {
            let subject = match f.subject() {
                Subject::Keyword(k) => format!("keyword {}", k.name()),
                Subject::Property(p) => format!("property {}", p.id()),
                Subject::Attribute(a) => format!("attribute {a}"),
                other => format!("{other:?}"),
            };
            (f.image(), subject, f.effect(), f.cause())
        })
        .collect()
}

/// The findings of `plan` with `effect` and `cause`.
fn with(plan: &WritePlan, effect: Effect, cause: Option<Cause>) -> Vec<(Option<usize>, String)> {
    shapes(plan)
        .into_iter()
        .filter(|(_, _, e, c)| *e == effect && *c == cause)
        .map(|(image, subject, _, _)| (image, subject))
        .collect()
}

/// No finding of `plan` is a loss.
#[track_caller]
fn assert_no_loss(plan: &WritePlan, what: &str) {
    let losses: Vec<_> = shapes(plan)
        .into_iter()
        .filter(|(_, _, e, _)| matches!(e, Effect::NotWritten | Effect::Altered))
        .collect();
    assert!(losses.is_empty(), "{what}: {losses:?}");
}

fn keyword(image: Option<usize>, name: &str) -> (Option<usize>, String) {
    (image, format!("keyword {name}"))
}

/// The tuples of the keywords not in `skip`, an absent comment read as an empty one: the
/// keyword rule across an XISF leg, which states a comment on every keyword.
fn kept<'a>(keywords: impl IntoIterator<Item = &'a Keyword>, skip: &[&str]) -> Vec<Tuple> {
    xisf_tuples(keywords.into_iter().filter(|k| !skip.contains(&k.name())))
}

/// The XML header of an XISF unit, as text.
fn xml_header(bytes: &[u8]) -> &str {
    let length = u32::from_le_bytes(bytes[8..12].try_into().expect("four bytes")) as usize;
    std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8")
}

/// The fixture of criterion 45: a data-less primary with two cards of its own over two `IMAGE`
/// extensions of `UInt16` samples under the Table 11 pair. Every card carries a comment, so
/// that no finding stands for a comment XISF would state.
fn dataless_over_two() -> Vec<u8> {
    let primary = Hdu::default()
        .raw(&card("SIMPLE", Some("T"), Some("conforms")))
        .raw(&card("BITPIX", Some("8"), Some("no data")))
        .raw(&card("NAXIS", Some("0"), Some("no data")))
        .raw(&card("EXTEND", Some("T"), Some("extensions")))
        .card_with_comment("OBSERVER", "'someone'", "who")
        .card_with_comment("TELESCOP", "'refractor'", "what");
    let extension = |filter: &str, levels: &[i16]| {
        Hdu::default()
            .raw(&card("XTENSION", Some("'IMAGE   '"), Some("an image")))
            .card_with_comment("BITPIX", "16", "stored")
            .card_with_comment("NAXIS", "2", "axes")
            .card_with_comment("NAXIS1", "2", "width")
            .card_with_comment("NAXIS2", "1", "height")
            .card_with_comment("PCOUNT", "0", "none")
            .card_with_comment("GCOUNT", "1", "one")
            .card_with_comment("BSCALE", "1", "unsigned")
            .card_with_comment("BZERO", "32768", "unsigned")
            .card_with_comment("FILTER", filter, "band")
            .data_i16(levels)
    };
    file(&[
        primary,
        extension("'Ha'", &[i16::MIN, 0]),
        extension("'OIII'", &[-1, i16::MAX]),
    ])
}

/// Leg FITS to XISF of the fixture: the primary's two own cards reread under each image, after
/// that image's own keywords, and its structural cards under none; each image keeps its own
/// structural cards as text, and its `BSCALE` and `BZERO` are absent beside `UInt16` samples.
/// The findings are one `Note`, `WriterOwned`, for each structural card of the primary and for
/// each image's `BSCALE` and `BZERO`, the one document-scope `Note` for keywords written under
/// each image, and no `NotWritten` or `Altered`.
#[test]
fn a_dataless_primary_over_two_extensions_goes_to_xisf() {
    let source = dataless_over_two();
    let from = read(&source);
    let (plan, bytes) = copy(&source, Format::Xisf, "the fixture to XISF");
    let to = read(&bytes);
    assert_eq!(to.len(), 2);
    let document = describe(&from);
    let primary: Vec<Tuple> = tuples(document.keywords());
    assert_eq!(
        primary.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(),
        [
            "SIMPLE", "BITPIX", "NAXIS", "EXTEND", "OBSERVER", "TELESCOP"
        ],
        "the source's document keywords"
    );
    for (i, (source, copy)) in from.iter().zip(&to).enumerate() {
        assert_eq!(copy.header.sample_format(), Some(SampleFormat::U16), "{i}");
        let mut want = kept(document.images()[i].keywords(), &["BSCALE", "BZERO"]);
        want.extend(primary[4..].iter().cloned());
        assert_eq!(tuples(copy.header.keywords()), want, "image {i}'s keywords");
        assert_crossed_samples(&copy.native, &source.native, "the fixture to XISF");
    }

    let mut notes = vec![
        keyword(None, "SIMPLE"),
        keyword(None, "BITPIX"),
        keyword(None, "NAXIS"),
        keyword(None, "EXTEND"),
    ];
    for i in [0, 1] {
        notes.extend([keyword(Some(i), "BSCALE"), keyword(Some(i), "BZERO")]);
    }
    let owned: Vec<_> = with(&plan, Effect::Note, Some(Cause::WriterOwned))
        .into_iter()
        .filter(|(_, s)| s.starts_with("keyword"))
        .collect();
    assert_eq!(owned, notes, "{}", plan.report());
    assert_eq!(
        with(&plan, Effect::Note, Some(Cause::TargetFormat)),
        [(None, "Document".to_owned())],
        "{}",
        plan.report()
    );
    assert_no_loss(&plan, "the fixture to XISF");
}

/// Leg XISF to FITS of the fixture, from the XISF output of the first leg: every keyword
/// rereads with `Image` origin, so the document has no document keywords; the first image is
/// written as the primary HDU and the second as an extension, and the source's layout is not
/// restored. The findings are, on the first image, one `Note`, `WriterOwned`, each for
/// `XTENSION`, `PCOUNT` and `GCOUNT`, one `Note` for each generated `Metadata` property that
/// came in with `push_header`, and no `NotWritten` or `Altered`. Document scope does not survive
/// the two crossings: the source's document keywords reread as image keywords.
#[test]
fn the_fixture_comes_back_to_fits_without_its_layout() {
    let (_, xisf) = copy(&dataless_over_two(), Format::Xisf, "the fixture to XISF");
    let middle = read(&xisf);
    assert!(
        middle
            .iter()
            .flat_map(|p| p.header.keywords().iter())
            .all(|k| k.origin() == KeywordOrigin::Image),
        "an XISF reread reports every keyword at image scope"
    );
    let described = describe(&middle);
    assert!(described.keywords().is_empty());
    let generated: Vec<String> = described
        .properties()
        .iter()
        .map(|p| p.id().to_owned())
        .collect();
    assert_eq!(
        generated,
        [
            "XISF:CreationTime",
            "XISF:CreatorApplication",
            "XISF:CreatorModule"
        ]
    );

    let (plan, fits) = copy(&xisf, Format::Fits, "the fixture back to FITS");
    let back = read(&fits);
    assert_eq!(back.len(), 2);
    let names = |p: &Position| -> Vec<String> {
        p.header
            .keywords()
            .iter()
            .filter(|k| k.origin() == KeywordOrigin::Image)
            .map(|k| k.name().to_owned())
            .collect()
    };
    // Not restored: the first image is the primary HDU, the second an extension.
    assert_eq!(names(&back[0])[..3], ["SIMPLE", "BITPIX", "NAXIS"]);
    assert_eq!(names(&back[1])[0], "XTENSION");
    assert!(
        describe(&back).keywords().is_empty(),
        "no data-less primary"
    );
    assert!(describe(&read(&dataless_over_two())).keywords().len() == 6);
    // The source's document keywords are each image's own.
    for (i, position) in back.iter().enumerate() {
        let own = names(position);
        assert!(
            own.iter().any(|n| n == "OBSERVER") && own.iter().any(|n| n == "TELESCOP"),
            "image {i}: {own:?}"
        );
    }

    let owned: Vec<_> = with(&plan, Effect::Note, Some(Cause::WriterOwned));
    let on_keywords: Vec<_> = owned
        .iter()
        .filter(|(_, s)| s.starts_with("keyword"))
        .cloned()
        .collect();
    assert_eq!(
        on_keywords,
        [
            keyword(Some(0), "XTENSION"),
            keyword(Some(0), "PCOUNT"),
            keyword(Some(0), "GCOUNT")
        ],
        "{}",
        plan.report()
    );
    let on_properties: Vec<_> = owned
        .iter()
        .filter(|(_, s)| s.starts_with("property"))
        .cloned()
        .collect();
    let want: Vec<_> = generated
        .iter()
        .map(|id| (None, format!("property {id}")))
        .collect();
    assert_eq!(on_properties, want, "{}", plan.report());
    assert_no_loss(&plan, "the fixture back to FITS");
}

/// A one-HDU FITS frame with keywords of every form a frame carries, and the XISF unit it
/// becomes, with the same keywords as `FITSKeyword` elements.
fn keyworded_fits() -> Vec<u8> {
    file(&[Hdu::primary()
        .image_2d(16, 2, 1)
        .unsigned_convention(16)
        .card("OBJECT", "'M31'")
        .card_with_comment("EXPTIME", "300.0", "[s]")
        .card("DATE-OBS", "'2026-01-01T00:00:00'")
        .commentary("COMMENT", "a note")
        .commentary("HISTORY", "calibrated")
        .card("OBJECT", "'M31 again'")
        .data_i16(&[i16::MIN, i16::MAX])])
}

fn keyworded_xisf() -> Vec<u8> {
    let template = concat!(
        r#"<Image geometry="2:1:1" sampleFormat="UInt16" {loc}>"#,
        r#"<FITSKeyword name="OBJECT" value="'M31'" comment=""/>"#,
        r#"<FITSKeyword name="EXPTIME" value="300.0" comment="[s]"/>"#,
        r#"<FITSKeyword name="DATE-OBS" value="'2026-01-01T00:00:00'" comment=""/>"#,
        r#"<FITSKeyword name="COMMENT" value="" comment="a note"/>"#,
        r#"<FITSKeyword name="HISTORY" value="" comment="calibrated"/>"#,
        r#"<FITSKeyword name="OBJECT" value="'M31 again'" comment=""/>"#,
        r#"</Image>"#
    );
    Unit::new()
        .attached(template, le(&[0u16, u16::MAX], u16::to_le_bytes))
        .build()
}

/// The names whose cards a reread restates on the way across: the writer's structure, which is
/// compared as a fact (`tests/common/roundtrip.rs`), not as a tuple.
const STRUCTURE: [&str; 12] = [
    "SIMPLE", "XTENSION", "BITPIX", "NAXIS", "NAXIS1", "NAXIS2", "NAXIS3", "PCOUNT", "GCOUNT",
    "EXTEND", "BSCALE", "BZERO",
];

/// Keyword tuples, in order with duplicates, are equal between source and reread for both
/// same-format copies and both double crossings, the keywords the writer owns aside and an
/// absent comment read as an empty one across an XISF leg.
#[test]
fn keyword_tuples_cross_both_copies_and_both_double_crossings() {
    let cases = [
        ("FITS to FITS", keyworded_fits(), vec![Format::Fits]),
        ("XISF to XISF", keyworded_xisf(), vec![Format::Xisf]),
        (
            "FITS to XISF to FITS",
            keyworded_fits(),
            vec![Format::Xisf, Format::Fits],
        ),
        (
            "XISF to FITS to XISF",
            keyworded_xisf(),
            vec![Format::Fits, Format::Xisf],
        ),
    ];
    for (what, source, legs) in cases {
        let mut bytes = source.clone();
        for (n, target) in legs.into_iter().enumerate() {
            bytes = copy(&bytes, target, &format!("{what}, leg {n}")).1;
        }
        let (from, to) = (read(&source), read(&bytes));
        assert_eq!(
            kept(to[0].header.keywords(), &STRUCTURE),
            kept(from[0].header.keywords(), &STRUCTURE),
            "{what}"
        );
        assert!(!kept(from[0].header.keywords(), &STRUCTURE).is_empty());
    }
}

/// An XISF unit stating every attribute this writer writes away from its default, keywords,
/// image properties, block-valued ones attached and inline among them, and `Metadata` holding a
/// property of its own beside the generated ones a source carries.
fn stating_xisf() -> Vec<u8> {
    let template = concat!(
        r#"<Image geometry="2:1:3" sampleFormat="UInt16" bounds="0:4095" colorSpace="RGB" "#,
        r#"offset="100" orientation="90;flip" imageType="Dark" id="frame1" "#,
        r#"uuid="0b2e4f6a-0000-4000-8000-000000000001" {loc}>"#,
        r#"<Property id="Instrument:Camera:Gain" type="Float32" value="1.5"/>"#,
        r#"<Property id="Instrument:Camera:Name" type="String">cam</Property>"#,
        r#"<Property id="Pipeline:Curve" type="UI16Vector" length="3" byteOrder="big" {loc1}/>"#,
        r#"<Property id="Pipeline:State" type="String" comment="opaque" location="inline:hex">6d3331</Property>"#,
        r#"<FITSKeyword name="EXPTIME" value="300" comment="s"/>"#,
        r#"<FITSKeyword name="OBJECT" value="'M31'" comment="target"/>"#,
        r#"<FITSKeyword name="HISTORY" value="" comment="calibrated"/>"#,
        r#"<ColorFilterArray pattern="RGGB" width="2" height="2" name="Bayer"/>"#,
        r#"<Resolution horizontal="300" vertical="150" unit="cm"/>"#,
        r#"<DisplayFunction m="0.25:0.25:0.25:0.25" s="0.1:0.1:0.1:0.1" h="1:1:1:1" l="0:0:0:0" r="1:1:1:1"/>"#,
        r#"</Image>"#
    );
    let metadata = concat!(
        r#"<Metadata>"#,
        r#"<Property id="XISF:CreationTime" type="TimePoint" value="2020-01-01T00:00:00Z"/>"#,
        r#"<Property id="XISF:CreatorApplication" type="String">another writer</Property>"#,
        r#"<Property id="XISF:Title" type="String">a title</Property>"#,
        r#"</Metadata>"#
    );
    let levels: Vec<u16> = (0..6).map(|v| v * 700).collect();
    Unit::new()
        .xml(metadata)
        .attached_blocks(
            template,
            vec![le(&levels, u16::to_le_bytes), vec![0, 1, 0, 2, 0, 3]],
        )
        .build()
}

/// The `Metadata` properties an XISF writer generates, by identifier.
fn generated(id: &str) -> bool {
    matches!(
        id,
        "XISF:CreationTime" | "XISF:CreatorApplication" | "XISF:CreatorModule"
    )
}

/// XISF to XISF: everything a `Header` reports crosses untouched, less the generated `Metadata`
/// properties, whose copies are each one `Note`, `WriterOwned`; the caller and no converter
/// supply anything. A block value crosses as its bytes, dimensions and byte order, fetched on
/// each side.
#[test]
fn an_xisf_copy_crosses_everything_a_header_reports() {
    let source = stating_xisf();
    let (plan, bytes) = copy(&source, Format::Xisf, "XISF to XISF");
    assert!(
        plan.is_lossless() && plan.is_verbatim(),
        "{}",
        plan.report()
    );
    let (from, to) = (&read(&source)[0], &read(&bytes)[0]);
    let (a, b) = (&from.header, &to.header);
    assert_eq!(b.geometry(), a.geometry());
    assert_eq!(b.sample_format(), a.sample_format());
    assert_eq!(format!("{:?}", b.bounds()), format!("{:?}", a.bounds()));
    assert_eq!(b.scaling(), a.scaling());
    assert_eq!(b.orientation(), a.orientation());
    assert_eq!(b.offset().map(f64::to_bits), a.offset().map(f64::to_bits));
    assert_eq!(b.color_space(), a.color_space());
    assert_eq!(b.pixel_storage(), a.pixel_storage());
    assert_eq!(b.image_id(), a.image_id());
    assert_eq!(b.image_uuid(), a.image_uuid());
    assert_eq!(b.image_type(), a.image_type());
    assert_eq!(b.cfa(), a.cfa());
    assert_eq!(b.resolution(), a.resolution());
    assert_eq!(b.display_function(), a.display_function());
    assert_eq!(tuples(b.keywords()), tuples(a.keywords()));
    let properties = |bytes: &[u8]| -> Vec<String> {
        let document = described(bytes).1;
        let images = document.images().iter().flat_map(|s| s.properties());
        document
            .properties()
            .iter()
            .chain(images)
            .filter(|p| !generated(p.id()))
            .map(|p| {
                format!(
                    "{} {:?} {:?} {:?} {:?} {:?}",
                    p.id(),
                    p.scope(),
                    p.property_type(),
                    p.value(),
                    p.format(),
                    p.comment()
                )
            })
            .collect()
    };
    let crossed = properties(&source);
    assert_eq!(properties(&bytes), crossed);
    assert_eq!(crossed.len(), 5);
    assert_eq!(crossed.iter().filter(|p| p.contains("Bytes(")).count(), 2);
    assert_crossed_samples(&to.native, &from.native, "XISF to XISF");
    let notes: Vec<_> = with(&plan, Effect::Note, Some(Cause::WriterOwned))
        .into_iter()
        .filter(|(_, s)| s.starts_with("property"))
        .collect();
    assert_eq!(
        notes,
        [
            (None, "property XISF:CreationTime".to_owned()),
            (None, "property XISF:CreatorApplication".to_owned())
        ],
        "{}",
        plan.report()
    );
}

/// XISF to XISF: an attribute stated at the specification's default is absent from the written
/// header, whatever the source spelled; graded on the header's bytes, not through the reader.
#[test]
fn an_xisf_copy_omits_what_the_specification_defaults() {
    let template = concat!(
        r#"<Image geometry="2:1:1" sampleFormat="UInt16" colorSpace="Gray" "#,
        r#"pixelStorage="Planar" byteOrder="little" offset="0" orientation="0" {loc}>"#,
        r#"<Resolution horizontal="72" vertical="72" unit="inch"/>"#,
        r#"<DisplayFunction m="0.5:0.5:0.5:0.5" s="0:0:0:0" h="1:1:1:1" l="0:0:0:0" r="1:1:1:1"/>"#,
        r#"</Image>"#
    );
    let source = Unit::new()
        .attached(template, le(&[1u16, 2], u16::to_le_bytes))
        .build();
    let stated = describe(&read(&source));
    let image = &stated.images()[0];
    assert!(
        image.color_space.is_some()
            && image.pixel_storage.is_some()
            && image.offset.is_some()
            && image.orientation.is_some()
            && image.resolution.is_some()
            && image.display_function.is_some(),
        "the description states each default"
    );
    let (plan, bytes) = copy(&source, Format::Xisf, "defaults");
    assert!(plan.is_lossless(), "{}", plan.report());
    let header = xml_header(&bytes);
    for absent in [
        "colorSpace=",
        "pixelStorage=",
        "byteOrder=",
        "offset=",
        "orientation=",
        "<Resolution",
        "<DisplayFunction",
    ] {
        assert!(!header.contains(absent), "{absent} in {header}");
    }
}

/// XISF to FITS: samples and keywords cross untouched; every property and every stated
/// attribute away from the default is one `NotWritten`, each once, and a copy of a generated
/// `Metadata` property one `Note`, `WriterOwned`. Properties cross only through a metadata
/// converter the caller supplies.
#[test]
fn xisf_to_fits_carries_samples_and_keywords_and_reports_the_rest() {
    let source = stating_xisf();
    let (plan, bytes) = copy(&source, Format::Fits, "XISF to FITS");
    let (from, to) = (&read(&source)[0], &read(&bytes)[0]);
    assert_crossed_samples(&to.native, &from.native, "XISF to FITS");
    assert_eq!(
        kept(to.header.keywords(), &STRUCTURE),
        kept(from.header.keywords(), &STRUCTURE),
    );
    let lost = with(&plan, Effect::NotWritten, Some(Cause::TargetFormat));
    let mut want: Vec<(Option<usize>, String)> = [
        "bounds",
        "color_space",
        "offset",
        "orientation",
        "image_type",
        "id",
        "uuid",
        "cfa",
        "resolution",
        "display_function",
    ]
    .iter()
    .map(|a| (Some(0), format!("attribute {a}")))
    .collect();
    want.extend([
        (Some(0), "property Instrument:Camera:Gain".to_owned()),
        (Some(0), "property Instrument:Camera:Name".to_owned()),
        (Some(0), "property Pipeline:Curve".to_owned()),
        (Some(0), "property Pipeline:State".to_owned()),
        (None, "property XISF:Title".to_owned()),
    ]);
    let mut got = lost.clone();
    got.sort();
    want.sort();
    assert_eq!(got, want, "{}", plan.report());
    let notes: Vec<_> = with(&plan, Effect::Note, Some(Cause::WriterOwned))
        .into_iter()
        .filter(|(_, s)| s.starts_with("property"))
        .collect();
    assert_eq!(
        notes,
        [
            (None, "property XISF:CreationTime".to_owned()),
            (None, "property XISF:CreatorApplication".to_owned())
        ]
    );
    assert!(plan.samples_lossless() && !plan.metadata_lossless());

    // A converter the caller attaches carries what matters, as a keyword.
    let gain = WriteOptions::new(Format::Fits)
        .with_creation_time(time())
        .with_metadata_converter("gain", |document, _| {
            let image = &mut document.images_mut()[0];
            let at = image
                .properties()
                .iter()
                .position(|p| p.id() == "Instrument:Camera:Gain");
            if let Some(at) = at {
                let property = image.properties_mut().remove(at);
                if let astroframe::PropertyValue::Text(text) = property.value() {
                    let text = text.to_string();
                    image.keywords_mut().push(Keyword::literal("GAIN", &text));
                }
            }
        });
    let (plan, bytes) = cross_under(&source, gain, |_| {}, "XISF to FITS, mapped");
    let lost = with(&plan, Effect::NotWritten, Some(Cause::TargetFormat));
    assert!(!lost.contains(&(Some(0), "property Instrument:Camera:Gain".to_owned())));
    let to = &read(&bytes)[0];
    let gain = to.header.keyword("GAIN").expect("the mapped keyword");
    assert_eq!(gain.value(), "1.5");
}

/// FITS to XISF with `BITPIX = 8`, or 16 under the Table 11 pair: samples and keywords cross
/// untouched and nothing is lost, with nothing supplied; a cube that is RGB needs only its
/// colour space stated, which an unstated one is a `Note` for.
#[test]
fn fits_to_xisf_needs_only_a_colour_space() {
    let cube = file(&[Hdu::primary()
        .image_3d(16, 2, 1, 3)
        .unsigned_convention(16)
        .card_with_comment("OBJECT", "'M31'", "target")
        .data_i16(&[i16::MIN, -1, 0, 1, 2, i16::MAX])]);
    let bytes8 = file(&[Hdu::primary()
        .image_2d(8, 2, 1)
        .card_with_comment("OBJECT", "'M31'", "target")
        .data_u8(&[0, 255])]);
    for (what, source) in [("BITPIX = 8", &bytes8), ("a Table 11 cube", &cube)] {
        let (plan, bytes) = copy(source, Format::Xisf, what);
        assert!(plan.is_lossless(), "{what}: {}", plan.report());
        let (from, to) = (&read(source)[0], &read(&bytes)[0]);
        assert_crossed_samples(&to.native, &from.native, what);
        assert_eq!(
            kept(to.header.keywords(), &["BSCALE", "BZERO"]),
            kept(from.header.keywords(), &["BSCALE", "BZERO"]),
            "{what}"
        );
    }
    let (plan, _) = copy(&cube, Format::Xisf, "a cube");
    assert_eq!(
        with(&plan, Effect::Note, Some(Cause::TargetFormat))
            .into_iter()
            .filter(|(_, s)| s == "attribute color_space")
            .count(),
        1
    );
    let rgb = |document: &mut Document| {
        document.images_mut()[0].color_space = Some(astroframe::ColorSpace::Rgb);
    };
    let (plan, bytes) = cross(&cube, Format::Xisf, rgb, "an RGB cube");
    assert!(plan.is_lossless(), "{}", plan.report());
    assert!(
        !shapes(&plan)
            .iter()
            .any(|(_, s, _, _)| s == "attribute color_space")
    );
    assert_eq!(
        read(&bytes)[0].header.color_space(),
        Some(astroframe::ColorSpace::Rgb)
    );
}

// ------------------------------------------------------------------ criterion 32

/// A one-image XISF unit of two `UInt16` samples (one sample per channel), its `<Image>`
/// carrying `attributes` and `children`.
fn xisf_stating(attributes: &str, children: &str, channels: u16) -> Vec<u8> {
    let template = format!(
        r#"<Image geometry="1:1:{channels}" sampleFormat="UInt16" {attributes} {{loc}}>{children}</Image>"#
    );
    let levels: Vec<u16> = (0..channels).collect();
    Unit::new()
        .attached(&template, le(&levels, u16::to_le_bytes))
        .build()
}

/// Every file criterion 32 names, by what its header reports.
fn files_a_reader_reports() -> Vec<(&'static str, Vec<u8>)> {
    let repeated = {
        let template = r#"<Image geometry="1:1:1" sampleFormat="UInt16" id="same" {loc}></Image>"#;
        Unit::new()
            .attached(template, le(&[1u16], u16::to_le_bytes))
            .attached(template, le(&[2u16], u16::to_le_bytes))
            .build()
    };
    vec![
        (
            "an imageType outside Table 12",
            xisf_stating(r#"imageType="Weird""#, "", 1),
        ),
        (
            "an orientation outside its eight spellings",
            xisf_stating(r#"orientation="45""#, "", 1),
        ),
        (
            "a Resolution unit neither inch nor cm",
            xisf_stating(
                "",
                r#"<Resolution horizontal="300" vertical="300" unit="furlong"/>"#,
                1,
            ),
        ),
        (
            "colorSpace RGB on one channel",
            xisf_stating(r#"colorSpace="RGB""#, "", 1),
        ),
        ("an image id repeated across two images", repeated),
        (
            "BITPIX 16 with BZERO 0",
            file(&[Hdu::primary()
                .image_2d(16, 2, 1)
                .card("BZERO", "0")
                .data_i16(&[-1, 1])]),
        ),
        (
            "a FITS float image, which states no bounds",
            file(&[Hdu::primary().image_2d(-32, 2, 1).data_f32(&[0.5, 2.0])]),
        ),
        ("an XISF float image with no bounds", {
            let template = r#"<Image geometry="2:1:1" sampleFormat="Float32" {loc}></Image>"#;
            Unit::new()
                .attached(template, le(&[0.5f32, 2.0], f32::to_le_bytes))
                .build()
        }),
    ]
}

/// Criterion 32: the document a file's headers give, planned for either target under either
/// conformance setting with each built-in sample converter or none, never makes an opener
/// return `InvalidRequest`: each returns `Ok` or an error whose `decline_class()` is `Some`.
#[test]
fn a_file_never_causes_invalid_request() {
    use astroframe::{Conformance, SampleConverter};
    type Attach = Option<fn() -> SampleConverter>;
    let converters: [(&str, Attach); 4] = [
        ("none", None),
        ("normalize", Some(SampleConverter::normalize)),
        ("physical_f32", Some(SampleConverter::physical_f32)),
        ("physical_f64", Some(SampleConverter::physical_f64)),
    ];
    let path = std::env::temp_dir().join(format!(
        "astroframe-criterion-32-{}.out",
        std::process::id()
    ));
    let mut failures = Vec::new();
    for (what, source) in files_a_reader_reports() {
        let document = describe(&read(&source));
        for target in [Format::Fits, Format::Xisf] {
            for conformance in [Conformance::Strict, Conformance::Lenient] {
                for (converter, attach) in converters {
                    let mut options = options(target).with_conformance(conformance);
                    if let Some(attach) = attach {
                        options = options.with_sample_converter(attach());
                    }
                    let plan = || options.plan(&document);
                    let opened = [
                        ("sequential", plan().sequential(Vec::new()).map(drop)),
                        (
                            "seekable",
                            plan().seekable(std::io::Cursor::new(Vec::new())).map(drop),
                        ),
                        ("create", plan().create(&path).map(drop)),
                    ];
                    let _ = std::fs::remove_file(&path);
                    for (opener, result) in opened {
                        if let Err(error) = result
                            && error.decline_class().is_none()
                        {
                            failures.push(format!(
                                "{what}, {target:?}, {conformance:?}, {converter}, {opener}: \
                                 {error}"
                            ));
                        }
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
