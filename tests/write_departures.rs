//! § Deliberate departures from the specifications, its FITS rows: one test per row, named for
//! it, each writing the departure under both values of `WriteOptions::conformance`. Every row
//! but the orphaned `CONTINUE` (read strictly) and `INHERIT` is written as the same bytes under
//! both and is never reported `NonConforming`; those two are graded for what each value does.
//! Every write also runs the criterion 27 check, so what a test asserts of the reread is what
//! the findings say of it.
//!
//! The XISF rows bind the XISF writer and join it there.

#![cfg(all(feature = "read", feature = "write", feature = "fits"))]

mod common;

use std::io::Cursor;
use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    Cause, Conformance, Document, Effect, FitsLayout, Format, ImageSpec, Keyword, KeywordOrigin,
    Reader, SampleFormat, Scaling, Subject, WriteOptions, WriteReport,
};
use common::agree::assert_query_and_write_agree;
use common::roundtrip::{Native, Tuple, tuple};

fn options(conformance: Conformance) -> WriteOptions {
    WriteOptions::new(Format::Fits)
        .with_creation_time(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        .with_conformance(conformance)
}

/// A one-sample 8-bit image holding `keywords`.
fn image(keywords: Vec<Keyword>) -> ImageSpec {
    let mut spec = ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes");
    spec.keywords_mut().extend(keywords);
    spec
}

/// One write of a departure: its bytes, its report and its reread.
struct Written {
    bytes: Vec<u8>,
    report: WriteReport,
    /// Each position's own keywords, without those an extension reports from the primary.
    keywords: Vec<Vec<Tuple>>,
}

impl Written {
    /// The findings on keywords named `name`.
    fn on(&self, name: &str) -> Vec<(Effect, Option<Cause>)> {
        self.report
            .findings()
            .iter()
            .filter(|f| matches!(f.subject(), Subject::Keyword(k) if k.name() == name))
            .map(|f| (f.effect(), f.cause()))
            .collect()
    }

    /// The reread keywords named `name` in position `i`.
    fn named(&self, i: usize, name: &str) -> Vec<Tuple> {
        self.keywords[i]
            .iter()
            .filter(|t| t.0 == name)
            .cloned()
            .collect()
    }
}

/// `document` written under `conformance` by an `options` this test varies, with the criterion
/// 27 check, and reread.
fn write_with(options: WriteOptions, document: &Document, what: &str) -> Written {
    let samples: Vec<Native> = document
        .images()
        .iter()
        .map(|spec| match spec.sample_format() {
            SampleFormat::F32 => Native::f32s([0.5]),
            SampleFormat::U16 => Native::U16(vec![40000]),
            _ => Native::U8(vec![7]),
        })
        .collect();
    let what = format!("{what}, {:?}", options.conformance);
    let report = options.plan(document).report().clone();
    let bytes = assert_query_and_write_agree(&options, document, &samples, &what);
    let mut reader = Reader::seekable(Cursor::new(&bytes)).expect("rereads");
    let mut keywords = Vec::new();
    while reader.next_image().expect("a position") {
        let header = reader.current_header().expect("a header");
        keywords.push(
            header
                .keywords()
                .iter()
                .filter(|k| k.origin() == KeywordOrigin::Image)
                .map(tuple)
                .collect(),
        );
    }
    Written {
        bytes,
        report,
        keywords,
    }
}

/// The departure under both values: written as the same bytes, and reported `NonConforming`
/// under neither.
fn under_both(document: &Document, layout: FitsLayout, what: &str) -> [Written; 2] {
    let [strict, lenient] = [Conformance::Strict, Conformance::Lenient]
        .map(|c| write_with(options(c).with_fits_layout(layout), document, what));
    assert!(
        strict.bytes == lenient.bytes,
        "{what}: the two values write different bytes"
    );
    for written in [&strict, &lenient] {
        assert!(
            written
                .report
                .findings()
                .iter()
                .all(|f| f.effect() != Effect::NonConforming),
            "{what}: a departure reported NonConforming\n{}",
            written.report
        );
    }
    [strict, lenient]
}

/// A reserved keyword's value is the caller's to get right, save its type: a date that is not
/// one, a negative epoch, a unit of no standard, `CDi_j` beside `PCi_j`, `BLOCKED` in a primary
/// header and a `DATE`-prefixed name the standard does not name are written as given; a string
/// where the definition gives a real is the type rule's, which `Strict` holds.
#[test]
fn reserved_keywords_are_left_to_the_caller_except_their_type() {
    let caller = vec![
        Keyword::string("DATE-OBS", "the night before"),
        Keyword::literal("EPOCH", "-1.0"),
        Keyword::string("BUNIT", "furlong"),
        Keyword::literal("PC1_1", "1.0"),
        Keyword::literal("CD1_1", "0.5"),
        Keyword::literal("BLOCKED", "T"),
        Keyword::string("DATEFLAG", "not a date"),
    ];
    let document = Document::from(image(caller.clone()));
    for written in under_both(&document, FitsLayout::Derived, "reserved values") {
        assert!(written.report.findings().is_empty(), "{}", written.report);
        for keyword in &caller {
            assert_eq!(written.named(0, keyword.name()), vec![tuple(keyword)]);
        }
    }
    let typed = Document::from(image(vec![Keyword::string("EPOCH", "J2000")]));
    let strict = write_with(
        options(Conformance::Strict),
        &typed,
        "a typed reserved keyword",
    );
    assert_eq!(
        strict.on("EPOCH"),
        vec![(Effect::NotWritten, Some(Cause::Conformance))]
    );
    assert!(strict.named(0, "EPOCH").is_empty());
    let lenient = write_with(
        options(Conformance::Lenient),
        &typed,
        "a typed reserved keyword",
    );
    assert_eq!(
        lenient.on("EPOCH"),
        vec![(Effect::NonConforming, Some(Cause::Conformance))]
    );
    assert_eq!(lenient.named(0, "EPOCH").len(), 1);
}

/// A commentary-form `CONTINUE` continues nothing: read strictly, it is not written under
/// `Strict` and is written as given, reported `NonConforming`, under `Lenient`.
#[test]
fn an_orphaned_continue_is_read_strictly() {
    let orphan = Keyword::commentary("CONTINUE", "continues nothing");
    let document = Document::from(image(vec![orphan.clone()]));
    let strict = write_with(options(Conformance::Strict), &document, "an orphan");
    assert_eq!(
        strict.on("CONTINUE"),
        vec![(Effect::NotWritten, Some(Cause::Conformance))]
    );
    assert!(strict.named(0, "CONTINUE").is_empty());
    let lenient = write_with(options(Conformance::Lenient), &document, "an orphan");
    assert_eq!(
        lenient.on("CONTINUE"),
        vec![(Effect::NonConforming, Some(Cause::Conformance))]
    );
    assert_eq!(lenient.named(0, "CONTINUE"), vec![tuple(&orphan)]);
}

/// The record shapes are tried in a fixed order, each giving up a recommendation before the
/// comment is dropped: a comment that fits only without fixed format and without the space
/// before its slash rereads whole and unreported; one no shape holds is left off, reported, and the value still written.
#[test]
fn the_fit_sequence_gives_up_recommendations_before_dropping() {
    // `GAIN    = 1.5` is 13 bytes: fixed format leaves 47 for ` / ` and its comment, free
    // format 64 with the space before the slash and 66 without it.
    let tight = Keyword::literal("GAIN", "1.5").with_comment(&"c".repeat(66));
    let document = Document::from(image(vec![tight.clone()]));
    for written in under_both(&document, FitsLayout::Derived, "a tight comment") {
        assert!(written.report.findings().is_empty(), "{}", written.report);
        assert_eq!(written.named(0, "GAIN"), vec![tuple(&tight)]);
    }
    let long = Keyword::literal("GAIN", "1.5").with_comment(&"c".repeat(67));
    let document = Document::from(image(vec![long]));
    for written in under_both(&document, FitsLayout::Derived, "a comment no record holds") {
        assert_eq!(
            written.on("GAIN"),
            vec![(Effect::NotWritten, Some(Cause::TargetFormat))]
        );
        assert_eq!(
            written.named(0, "GAIN"),
            vec![tuple(&Keyword::literal("GAIN", "1.5"))]
        );
    }
}

/// Commentary under `COMMENT`, `HISTORY` or a blank name is commentary by name whatever it
/// opens with, so text opening with `= ` is written as given; a value stated under one of those
/// names is written in the valued layout and reported `Altered`.
#[test]
fn commentary_opening_with_an_indicator_is_written_as_given() {
    let commentary = vec![
        Keyword::commentary("COMMENT", "= not a value"),
        Keyword::commentary("HISTORY", "= nor this"),
        Keyword::commentary("", "= nor this one"),
    ];
    let document = Document::from(image(commentary.clone()));
    for written in under_both(&document, FitsLayout::Derived, "commentary with `= `") {
        assert!(written.report.findings().is_empty(), "{}", written.report);
        for keyword in &commentary {
            assert_eq!(written.named(0, keyword.name()), vec![tuple(keyword)]);
        }
    }
    let valued = Document::from(image(vec![Keyword::literal("COMMENT", "5")]));
    for written in under_both(&valued, FitsLayout::Derived, "a valued COMMENT") {
        assert_eq!(
            written.on("COMMENT"),
            vec![(Effect::Altered, Some(Cause::TargetFormat))]
        );
    }
}

/// Duplicate keywords are each written, in order, and a scaling pair beside floating-point
/// samples is written as stated: neither is the writer's to resolve.
#[test]
fn duplicates_and_scaling_beside_floats_are_carried() {
    let duplicates = vec![
        Keyword::string("OBSERVER", "first"),
        Keyword::string("OBSERVER", "second"),
        Keyword::literal("XPOS", "1"),
        Keyword::literal("XPOS", "1"),
    ];
    let mut float = ImageSpec::new(1, 1, 1, SampleFormat::F32)
        .expect("sizes")
        .with_fits_scaling(2.0, 1.0)
        .expect("a pair");
    float.keywords_mut().extend(duplicates.clone());
    let document = Document::from(float);
    for written in under_both(&document, FitsLayout::Derived, "duplicates beside floats") {
        assert!(written.report.findings().is_empty(), "{}", written.report);
        assert_eq!(
            written.named(0, "OBSERVER"),
            vec![tuple(&duplicates[0]), tuple(&duplicates[1])]
        );
        assert_eq!(written.named(0, "XPOS").len(), 2);
        let mut reader = Reader::seekable(Cursor::new(&written.bytes)).expect("rereads");
        assert!(reader.next_image().expect("a position"));
        let scaling = reader.current_header().expect("a header").scaling();
        assert_eq!(
            scaling,
            Some(Scaling::Fits {
                bscale: 2.0,
                bzero: 1.0
            })
        );
    }
}

/// `INHERIT = T` is a convention outside the standard. `Strict` writes it nowhere; `Lenient`
/// writes it in an extension where no card of the first image reaches through it, behind an
/// image-holding primary with no scaling or `ROWORDER` card and behind a data-less one, and
/// neither writes it where it would bring the first image's `BZERO` to a second.
#[test]
fn inherit_is_carried_under_lenient_only_where_nothing_reaches_through_it() {
    let inherit = Keyword::literal("INHERIT", "T");
    let mut behind_an_image = Document::from(image(Vec::new()));
    behind_an_image.push(image(vec![inherit.clone()]));
    let what = "behind an image-holding primary";
    let strict = write_with(options(Conformance::Strict), &behind_an_image, what);
    assert_eq!(
        strict.on("INHERIT"),
        vec![(Effect::NotWritten, Some(Cause::Conformance))]
    );
    assert!(strict.named(1, "INHERIT").is_empty());
    let lenient = write_with(options(Conformance::Lenient), &behind_an_image, what);
    assert!(lenient.on("INHERIT").is_empty(), "{}", lenient.report);
    assert_eq!(lenient.named(1, "INHERIT"), vec![tuple(&inherit)]);

    let mut document = Document::from(image(vec![inherit.clone()]));
    document
        .keywords_mut()
        .push(Keyword::string("ORIGIN", "here"));
    let strict = write_with(
        options(Conformance::Strict),
        &document,
        "behind a data-less primary",
    );
    assert_eq!(
        strict.on("INHERIT"),
        vec![(Effect::NotWritten, Some(Cause::Conformance))]
    );
    // The data-less primary is no image position: the extension is the first.
    assert!(strict.named(0, "INHERIT").is_empty());
    let lenient = write_with(
        options(Conformance::Lenient),
        &document,
        "behind a data-less primary",
    );
    assert!(lenient.on("INHERIT").is_empty(), "{}", lenient.report);
    assert_eq!(lenient.named(0, "INHERIT"), vec![tuple(&inherit)]);

    let mut reaching = Document::from(ImageSpec::new(1, 1, 1, SampleFormat::U16).expect("sizes"));
    reaching.push(image(vec![inherit]));
    for written in under_both(&reaching, FitsLayout::Derived, "behind an image with BZERO") {
        assert_eq!(
            written.on("INHERIT"),
            vec![(Effect::NotWritten, Some(Cause::WriterOwned))]
        );
        assert!(written.named(1, "INHERIT").is_empty());
    }
}

/// The writer never writes `DATE`: a document without one rereads without one, and a caller's
/// passes through as given, under either value.
#[test]
fn date_is_never_written_and_a_callers_passes_through() {
    let plain = Document::from(image(Vec::new()));
    for written in under_both(&plain, FitsLayout::Derived, "no DATE") {
        assert!(written.named(0, "DATE").is_empty());
    }
    let date = Keyword::string("DATE", "1999-12-31");
    let dated = Document::from(image(vec![date.clone()]));
    for written in under_both(&dated, FitsLayout::Derived, "a caller's DATE") {
        assert!(written.report.findings().is_empty(), "{}", written.report);
        assert_eq!(written.named(0, "DATE"), vec![tuple(&date)]);
    }
}
