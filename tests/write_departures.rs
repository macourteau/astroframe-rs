//! § Deliberate departures from the specifications, its FITS rows: one test per row, named for
//! it, each writing the departure under both values of `WriteOptions::conformance`. Every row
//! but the orphaned `CONTINUE` (read strictly) and `INHERIT` is written as the same bytes under
//! both and is never reported `NonConforming`; those two are graded for what each value does.
//! Every write also runs the criterion 27 check, so what a test asserts of the reread is what
//! the findings say of it.
//!
//! The XISF rows are the `xisf` module below: one test per row, each written under both values
//! as the same bytes, never `NonConforming`, and through the same criterion 27 check. The file
//! is gated on `fits` as a whole; the XISF module adds its own format to that gate.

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

#[cfg(feature = "xisf")]
mod xisf {
    use std::io::Cursor;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use astroframe::{
        Bounds, Cfa, Conformance, Document, Effect, Format, ImageSpec, ImageType, Keyword,
        Property, PropertyType, Reader, Resolution, ResolutionUnit, SampleFormat, SampleRange,
        SampleSlice, WriteOptions,
    };

    use super::common::agree::assert_query_and_write_agree;
    use super::common::roundtrip::Native;

    const TIME: u64 = 1_700_000_000;

    fn options(conformance: Conformance) -> WriteOptions {
        WriteOptions::new(Format::Xisf)
            .with_creation_time(UNIX_EPOCH + Duration::from_secs(TIME))
            .with_conformance(conformance)
    }

    fn image() -> ImageSpec {
        ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes")
    }

    /// The departure under both values, `set` applied to each: the criterion 27 check, the same
    /// bytes, no `NonConforming` finding. The unit's bytes and its header text.
    fn under_both(
        document: &Document,
        set: impl Fn(WriteOptions) -> WriteOptions,
        what: &str,
    ) -> (Vec<u8>, String) {
        let samples: Vec<Native> = document
            .images()
            .iter()
            .map(|_| Native::U8(vec![7]))
            .collect();
        let [strict, lenient] = [Conformance::Strict, Conformance::Lenient].map(|c| {
            let options = set(options(c));
            let plan = options.plan(document);
            assert!(
                plan.report()
                    .findings()
                    .iter()
                    .all(|f| f.effect() != Effect::NonConforming),
                "{what}, {c:?}: {}",
                plan.report()
            );
            assert_query_and_write_agree(&options, document, &samples, &format!("{what}, {c:?}"))
        });
        assert!(
            strict == lenient,
            "{what}: the two values write different bytes"
        );
        let header = header(&strict).to_owned();
        (strict, header)
    }

    fn header(bytes: &[u8]) -> &str {
        let length = u32::from_le_bytes(bytes[8..12].try_into().expect("a length")) as usize;
        std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8")
    }

    /// The reread value of `id` among the document properties, which hold `Metadata`.
    fn metadata(bytes: &[u8], id: &str) -> Option<String> {
        let mut reader = Reader::seekable(Cursor::new(bytes)).expect("reads");
        assert!(reader.next_image().expect("an image"));
        let document =
            Document::from_header(&reader.current_header().expect("a header")).expect("describes");
        document
            .properties()
            .iter()
            .find(|p| p.id() == id)
            .map(|p| match p.value() {
                astroframe::PropertyValue::Text(t) => t.to_string(),
                other => panic!("{id}: {other:?}"),
            })
    }

    /// §11.4.2: `XISF:CreatorOS` only when stated, never detected.
    #[test]
    fn creator_os_is_written_only_when_stated() {
        let document = Document::from(image());
        let (bytes, text) = under_both(&document, |o| o, "unstated");
        assert!(!text.contains("XISF:CreatorOS"), "{text}");
        assert_eq!(metadata(&bytes, "XISF:CreatorOS"), None);
        let (bytes, _) = under_both(&document, |o| o.with_creator_os("Plan 9"), "stated");
        assert_eq!(
            metadata(&bytes, "XISF:CreatorOS").as_deref(),
            Some("Plan 9")
        );
    }

    /// §11.5.1: a stated integer range at the format default is written, and rereads
    /// `Declared`; an unstated one is not written.
    #[test]
    fn a_stated_integer_range_at_the_default_is_written() {
        let mut spec = image();
        spec.bounds = SampleRange::new(0.0, 255.0);
        let (bytes, text) = under_both(&Document::from(spec), |o| o, "the default range");
        assert!(text.contains(r#"bounds="0:255""#), "{text}");
        let mut reader = Reader::seekable(Cursor::new(bytes)).expect("reads");
        assert!(reader.next_image().expect("an image"));
        let header = reader.current_header().expect("a header");
        assert!(
            matches!(header.bounds(), Bounds::Declared(_)),
            "{:?}",
            header.bounds()
        );
        let (_, text) = under_both(&Document::from(image()), |o| o, "no range");
        assert!(!text.contains("bounds="), "{text}");
    }

    /// §11.13: no `Reference` and no `uid`; what two images share is written under each.
    #[test]
    fn a_shared_element_is_written_under_each_image() {
        let mut document = Document::from(image());
        document.push(image());
        document
            .keywords_mut()
            .push(Keyword::string("OBSERVER", "O"));
        let (_, text) = under_both(&document, |o| o, "shared");
        assert!(
            !text.contains("<Reference") && !text.contains("uid="),
            "{text}"
        );
        assert_eq!(
            text.matches(r#"<FITSKeyword name="OBSERVER""#).count(),
            2,
            "{text}"
        );
    }

    /// §11.5.1 and §11.10: `imageType` and `ColorFilterArray` when stated, never derived from
    /// the FITS keywords that name them.
    #[test]
    fn image_type_and_cfa_are_written_when_stated_and_never_derived() {
        let mut spec = image();
        spec.keywords_mut()
            .push(Keyword::string("IMAGETYP", "Flat Field"));
        spec.keywords_mut()
            .push(Keyword::string("BAYERPAT", "RGGB"));
        let (_, text) = under_both(&Document::from(spec.clone()), |o| o, "keywords only");
        assert!(
            !text.contains("imageType=") && !text.contains("<ColorFilterArray"),
            "{text}"
        );
        spec.image_type = Some(ImageType::Dark);
        spec.cfa = Some(Cfa::new("GRBG", 2, 2));
        let (_, text) = under_both(&Document::from(spec), |o| o, "stated");
        assert!(text.contains(r#"imageType="Dark""#), "{text}");
        assert!(
            text.contains(r#"<ColorFilterArray pattern="GRBG" width="2" height="2"/>"#),
            "{text}"
        );
    }

    /// §11.4.1, left to the caller: a stated application and time as stated; unstated, the
    /// crate's name and version, and the clock read once.
    #[test]
    fn creator_application_and_creation_time_are_the_callers() {
        let document = Document::from(image());
        let (bytes, _) = under_both(&document, |o| o.with_creator_application("app 1"), "stated");
        assert_eq!(
            metadata(&bytes, "XISF:CreatorApplication").as_deref(),
            Some("app 1")
        );
        assert_eq!(
            metadata(&bytes, "XISF:CreationTime").as_deref(),
            Some("2023-11-14T22:13:20Z")
        );
        let (bytes, _) = under_both(&document, |o| o, "unstated application");
        let version = concat!("astroframe ", env!("CARGO_PKG_VERSION"));
        assert_eq!(
            metadata(&bytes, "XISF:CreatorApplication").as_deref(),
            Some(version)
        );
        // The clock: an unstated time is a second between the readings either side of the
        // opener, in the writer's own form, which a stated time of that second gives.
        let unstated = WriteOptions::new(Format::Xisf);
        let before = SystemTime::now();
        let (bytes, _) = unstated
            .write(Vec::new(), &document, SampleSlice::U8(&[7]))
            .expect("writes");
        let after = SystemTime::now();
        let got = metadata(&bytes, "XISF:CreationTime").expect("a creation time");
        let second = |t: SystemTime| t.duration_since(UNIX_EPOCH).expect("after 1970").as_secs();
        let candidates: Vec<String> = (second(before)..=second(after))
            .map(|s| {
                let (bytes, _) = unstated
                    .clone()
                    .with_creation_time(UNIX_EPOCH + Duration::from_secs(s))
                    .write(Vec::new(), &document, SampleSlice::U8(&[7]))
                    .expect("writes");
                metadata(&bytes, "XISF:CreationTime").expect("a creation time")
            })
            .collect();
        assert!(candidates.contains(&got), "{got} is not in {candidates:?}");
    }

    /// §8.3: every number the writer formats is a form both the prose and the schema accept:
    /// plain decimal integers, floats with no hexadecimal, binary or octal form and no white
    /// space.
    #[test]
    fn every_number_is_a_form_prose_and_schema_accept() {
        let mut spec = ImageSpec::new(3, 2, 1, SampleFormat::F64).expect("sizes");
        spec.bounds = SampleRange::new(-1e-300, 1e20);
        spec.offset = Some(1e-300);
        spec.resolution = Some(Resolution::new(1e17, 1e-5, ResolutionUnit::Inch));
        let samples = vec![Native::f64s([0.0; 6])];
        let mut bytes = Vec::new();
        for c in [Conformance::Strict, Conformance::Lenient] {
            let what = format!("{c:?}");
            bytes.push(assert_query_and_write_agree(
                &options(c),
                &Document::from(spec.clone()),
                &samples,
                &what,
            ));
        }
        assert!(bytes[0] == bytes[1]);
        let text = header(&bytes[0]);
        for (name, want) in [
            ("bounds", "-1e-300:1e20"),
            ("offset", "1e-300"),
            ("horizontal", "1e17"),
            ("vertical", "0.00001"),
            ("geometry", "3:2:1"),
        ] {
            let at = text.find(&format!(" {name}=\"")).expect(name) + name.len() + 3;
            let got = &text[at..at + text[at..].find('"').expect("a quote")];
            assert_eq!(got, want, "{name}");
        }
        let location = text
            .split("location=\"attachment:")
            .nth(1)
            .expect("a location");
        let location = &location[..location.find('"').expect("a quote")];
        for part in location.split(':') {
            assert!(
                part.bytes().all(|b| b.is_ascii_digit()) && (part == "0" || !part.starts_with('0')),
                "{location}"
            );
        }
    }

    /// §8.4.4.4, §8.4.3 and §8.4.3.1, left to the caller: a `TimePoint` value and its `format`
    /// as stated, neither parsed.
    #[test]
    fn a_time_point_and_its_format_are_written_as_stated() {
        let mut spec = image();
        spec.properties_mut().push(
            Property::new(
                "Observation:Time:Start",
                PropertyType::TimePoint,
                "2026-13-45",
            )
            .with_format("%Y-%m-%d"),
        );
        let (_, text) = under_both(&Document::from(spec), |o| o, "a time point");
        assert!(
            text.contains(
                r#"<Property id="Observation:Time:Start" type="TimePoint" value="2026-13-45" format="%Y-%m-%d"/>"#
            ),
            "{text}"
        );
    }

    /// §11.1.6: a `String` property is character data, never a `value` attribute, with no
    /// finding, including for a source that put its value in the attribute.
    #[test]
    fn a_string_property_is_character_data() {
        let mut spec = image();
        spec.properties_mut().push(Property::new(
            "Instrument:Camera:Name",
            PropertyType::String,
            "cam",
        ));
        let document = Document::from(spec);
        let (_, text) = under_both(&document, |o| o, "a String property");
        assert!(
            text.contains(r#"<Property id="Instrument:Camera:Name" type="String">cam</Property>"#),
            "{text}"
        );
        for c in [Conformance::Strict, Conformance::Lenient] {
            let plan = options(c).plan(&document);
            assert!(
                plan.report()
                    .findings()
                    .iter()
                    .all(|f| f.position().is_none()),
                "{}",
                plan.report()
            );
        }
    }

    /// §11.6: one `FITSKeyword` per keyword whatever its length, no `CONTINUE` element.
    #[test]
    fn a_keyword_of_any_length_is_one_element() {
        let long = "x".repeat(20_000);
        let mut spec = image();
        spec.keywords_mut()
            .push(Keyword::string("LONG", &long).with_comment(&long));
        let (_, text) = under_both(&Document::from(spec), |o| o, "a long keyword");
        assert_eq!(text.matches("<FITSKeyword").count(), 1, "{text}");
        assert!(!text.contains("CONTINUE"));
        assert!(text.contains(&format!(
            r#"name="LONG" value="'{long}'" comment="{long}"/>"#
        )));
    }

    /// §11.4, read narrowly: an `XISF:` property on an `Image` stays there, as stated.
    #[test]
    fn an_xisf_property_on_an_image_stays_there() {
        let mut spec = image();
        spec.properties_mut().push(Property::new(
            "XISF:Title",
            PropertyType::String,
            "on the image",
        ));
        let (_, text) = under_both(&Document::from(spec), |o| o, "an image XISF: property");
        let image = &text[text.find("<Image").expect("an image")..];
        assert!(
            image.contains(r#"<Property id="XISF:Title" type="String">on the image</Property>"#),
            "{text}"
        );
        assert_eq!(text.matches("XISF:Title").count(), 1, "{text}");
    }

    /// §11.5.3.6: `Processing:History` is carried and nothing is appended to it.
    #[test]
    fn processing_history_is_carried_and_never_appended_to() {
        let mut spec = image();
        spec.properties_mut().push(Property::new(
            "Processing:History",
            PropertyType::String,
            "step 1",
        ));
        let mut document = Document::from(spec);
        document.images_mut()[0].id = Some(Arc::from("i"));
        let (_, text) = under_both(&document, |o| o, "a history");
        assert!(
            text.contains(r#"<Property id="Processing:History" type="String">step 1</Property>"#),
            "{text}"
        );
        assert_eq!(text.matches("Processing:History").count(), 1, "{text}");
    }
}
