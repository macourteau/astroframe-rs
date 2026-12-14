//! Criterion 27, *The query and the write agree*, and criterion 28, *No silent loss*, on a
//! fixture that states every attribute, keyword form and property scope a FITS target meets,
//! under both conformance values, every FITS layout and both checksum settings: every `Header`
//! accessor, keyword and property reappears on reread or is named in the report, and nothing a
//! finding says of an item is false of the reread. `tests/write_matrix.rs` runs the same check
//! on every FITS unit of its sets.
//!
//! A second test pins the public accessors of `Header` against the comparator's list, so an
//! accessor added to the reader fails here until the comparator says what it does with it.
//!
//! The XISF target runs the same check on a fixture of what its writer writes: every attribute
//! away from its default and at it, a signed image under its Table 11 pair, the keyword forms
//! with the copies of FITS cards an XISF header carries as text, an `END` at both scopes, and
//! properties at both scopes.

#![cfg(all(
    feature = "read",
    feature = "write",
    any(feature = "fits", feature = "xisf")
))]

mod common;

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

#[cfg(feature = "fits")]
use astroframe::{BlockBytes, BlockDimensions, ByteOrder, FitsLayout};
use astroframe::{
    Cfa, ColorSpace, Conformance, DisplayChannels, DisplayFunction, Document, Format, ImageSpec,
    ImageType, Keyword, Orientation, PixelStorage, Property, PropertyType, Resolution,
    ResolutionUnit, SampleFormat, SampleRange, WriteOptions,
};
use common::agree::assert_query_and_write_agree;
use common::roundtrip::{HEADER_ACCESSORS, Native};

/// An image that states every attribute, each away from its default, and a keyword of every
/// form: string, literal, the three commentary names, a `HIERARCH` name, a duplicate, a long
/// string, copies of owned cards that agree and that do not, a `CHECKSUM` copy, an `INHERIT`,
/// and a comment holding a character outside 0x20 to 0x7E.
#[cfg(feature = "fits")]
fn stating_everything() -> ImageSpec {
    let mut spec = ImageSpec::new(2, 2, 1, SampleFormat::U16).expect("sizes");
    spec.bounds = SampleRange::new(0.0, 1000.0);
    spec.color_space = Some(ColorSpace::Rgb);
    spec.pixel_storage = Some(PixelStorage::Normal);
    spec.offset = Some(5.0);
    spec.orientation = Some(Orientation::Flip);
    spec.image_type = Some(ImageType::Light);
    spec.id = Some(Arc::from("frame"));
    spec.uuid = Some(Arc::from("0f8fad5b-d9cb-469f-a165-70867728950e"));
    spec.cfa = Some(Cfa::new("RGGB", 2, 2).with_name("Bayer"));
    spec.resolution = Some(Resolution::new(300.0, 300.0, ResolutionUnit::Centimetre));
    let half = DisplayChannels {
        red_gray: 0.25,
        green: 0.25,
        blue: 0.25,
        lightness: 0.25,
    };
    spec.display_function = Some(DisplayFunction::default().with_midtones(half));
    let keywords = spec.keywords_mut();
    keywords.push(Keyword::string("OBJECT", "M31").with_comment("the target"));
    keywords.push(Keyword::literal("EXPTIME", "300.0").with_comment("[s]"));
    keywords.push(Keyword::commentary("COMMENT", "a note"));
    keywords.push(Keyword::commentary("HISTORY", "calibrated"));
    keywords.push(Keyword::commentary("", "blank-name commentary"));
    keywords.push(Keyword::string("ESO DET CHIP", "CCD-1"));
    keywords.push(Keyword::string("OBJECT", "M31 again"));
    keywords.push(Keyword::string("LONG", &"abcdefghij".repeat(12)));
    keywords.push(Keyword::literal("BITPIX", "16"));
    keywords.push(Keyword::literal("NAXIS", "3"));
    keywords.push(Keyword::string("CHECKSUM", "ZZZZZZZZZZZZZZZZ"));
    keywords.push(Keyword::literal("INHERIT", "T"));
    keywords.push(Keyword::literal("GAIN", "1.5").with_comment("e-/ADU, café"));
    spec.properties_mut().push(Property::new(
        "Instrument:Camera:Name",
        PropertyType::String,
        "cam",
    ));
    spec.properties_mut().push(
        Property::new("Instrument:Sensor:Map", PropertyType::UI8Vector, "").with_bytes(
            BlockBytes::new(
                vec![1, 2, 3],
                BlockDimensions::Vector { length: 3 },
                ByteOrder::Little,
            ),
        ),
    );
    spec
}

/// The fixture: the image above; a signed image of three channels under a stated scaling, with
/// every attribute at its default; a float image with a scaling pair, a stated range and `Gray`
/// on its one channel; and an 8-bit image whose stated range is the default a reread reports.
/// The document states keywords, among them an agreeing copy of an owned card, and a property.
#[cfg(feature = "fits")]
fn fixture() -> (Document, Vec<Native>) {
    let mut document = Document::from(stating_everything());
    let mut defaults = ImageSpec::new(2, 2, 3, SampleFormat::I16)
        .expect("sizes")
        .with_fits_scaling(2.0, 10.0)
        .expect("a pair");
    defaults.offset = Some(0.0);
    defaults.orientation = Some(Orientation::Identity);
    defaults.pixel_storage = Some(PixelStorage::Planar);
    defaults.resolution = Some(Resolution::default());
    defaults.display_function = Some(DisplayFunction::default());
    defaults
        .keywords_mut()
        .push(Keyword::string("FILTER", "Ha"));
    document.push(defaults);
    let mut float = ImageSpec::new(2, 2, 1, SampleFormat::F32)
        .expect("sizes")
        .with_fits_scaling(2.0, 0.0)
        .expect("a pair");
    float.bounds = SampleRange::new(0.0, 1.0);
    float.color_space = Some(ColorSpace::Gray);
    document.push(float);
    let mut bytes = ImageSpec::new(2, 2, 1, SampleFormat::U8).expect("sizes");
    bytes.bounds = SampleRange::new(0.0, 255.0);
    document.push(bytes);
    let keywords = document.keywords_mut();
    keywords.push(Keyword::string("ORIGIN", "the fixture"));
    keywords.push(Keyword::string("DATE", "2026-01-01"));
    keywords.push(Keyword::literal("EXTEND", "T"));
    document.properties_mut().push(Property::new(
        "Observation:Object:Name",
        PropertyType::String,
        "M31",
    ));
    let samples = vec![
        Native::U16(vec![0, 1, 0x8000, u16::MAX]),
        Native::I16((0..12).map(|v| v * 1000 - 6000).collect()),
        Native::f32s([0.0, -0.0, 0.5, f32::from_bits(0x7fc0_0001)]),
        Native::U8(vec![0, 1, 254, 255]),
    ];
    (document, samples)
}

/// Criterion 28 for a FITS target, and criterion 27 on its fixture: every case reread, diffed
/// against the plan's document, and its findings graded against the diff.
#[cfg(feature = "fits")]
#[test]
fn no_silent_loss_for_a_fits_target() {
    let (document, samples) = fixture();
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut cases = 0;
    for conformance in [Conformance::Strict, Conformance::Lenient] {
        for layout in [
            FitsLayout::Derived,
            FitsLayout::PrimaryImage,
            FitsLayout::Extensions,
        ] {
            for checksum in [false, true] {
                let what = format!("{conformance:?}, {layout:?}, fits_checksum = {checksum}");
                let options = WriteOptions::new(Format::Fits)
                    .with_creation_time(time)
                    .with_conformance(conformance)
                    .with_fits_layout(layout)
                    .with_fits_checksum(checksum);
                let plan = options.plan(&document);
                assert!(!plan.is_refused(), "{what}: {}", plan.report());
                assert!(
                    !plan.metadata_lossless(),
                    "{what}: the fixture loses metadata"
                );
                assert!(plan.samples_lossless(), "{what}");
                assert_query_and_write_agree(&options, &document, &samples, &what);
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 12);
}

/// The XISF fixture: an image stating every attribute this writer writes, away from its
/// default, with a keyword of every form; a signed image under its Table 11 pair, every
/// attribute at its default, beside copies of `BSCALE` and `BZERO`; a float image with a range
/// and `Gray`; an 8-bit image whose range is the format default. The document states keywords,
/// an agreeing `EXTEND` and an `END` among them, and two properties.
#[cfg(feature = "xisf")]
fn xisf_fixture() -> (Document, Vec<Native>) {
    let mut first = ImageSpec::new(2, 2, 3, SampleFormat::U16).expect("sizes");
    first.bounds = SampleRange::new(0.0, 1000.0);
    first.color_space = Some(ColorSpace::Rgb);
    first.offset = Some(-0.0);
    first.orientation = Some(Orientation::classify("90;flip"));
    first.image_type = Some(ImageType::Light);
    first.id = Some(Arc::from("frame"));
    first.uuid = Some(Arc::from("0f8fad5b-d9cb-469f-a165-70867728950e"));
    first.cfa = Some(Cfa::new("RGGB", 2, 2).with_name("Bayer"));
    first.resolution = Some(Resolution::new(
        300.0,
        1.0 / 3.0,
        ResolutionUnit::Centimetre,
    ));
    let half = DisplayChannels {
        red_gray: 0.25,
        green: 0.5,
        blue: 0.125,
        lightness: 1.0,
    };
    first.display_function = Some(DisplayFunction::default().with_midtones(half));
    let keywords = first.keywords_mut();
    keywords.push(Keyword::string("OBJECT", "O'Brien & <M31>").with_comment("the target"));
    keywords.push(Keyword::literal("EXPTIME", "300.0").with_comment("[s]"));
    keywords.push(Keyword::commentary("COMMENT", "a note"));
    keywords.push(Keyword::commentary("HISTORY", "calibrated\ttwice"));
    keywords.push(Keyword::commentary("", "blank-name commentary"));
    keywords.push(Keyword::string("COMMENT", ""));
    keywords.push(Keyword::string("OBJECT", "M31 again"));
    keywords.push(Keyword::string("LONG", &"abcdefghij".repeat(12)));
    keywords.push(Keyword::literal("BITPIX", "16"));
    keywords.push(Keyword::literal("NAXIS", "3"));
    keywords.push(Keyword::string("CHECKSUM", "ZZZZZZZZZZZZZZZZ"));
    keywords.push(Keyword::literal("END", ""));
    keywords.push(Keyword::literal("GAIN", "1.5").with_comment("e-/ADU, café"));
    first.properties_mut().push(Property::new(
        "Instrument:Camera:Name",
        PropertyType::String,
        " cam\t& <x>\r\n",
    ));
    first.properties_mut().push(
        Property::new(
            "Observation:Time:Start",
            PropertyType::TimePoint,
            "2026-01-01",
        )
        .with_format("date"),
    );
    first
        .properties_mut()
        .push(Property::new("XISF:Title", PropertyType::String, "on the image").with_comment("c"));
    let mut document = Document::from(first);
    let mut defaults = ImageSpec::new(2, 2, 3, SampleFormat::I16)
        .expect("sizes")
        .with_fits_scaling(1.0, 32768.0)
        .expect("a pair");
    defaults.color_space = Some(ColorSpace::Gray);
    defaults.offset = Some(0.0);
    defaults.orientation = Some(Orientation::Identity);
    defaults.pixel_storage = Some(PixelStorage::Planar);
    defaults.resolution = Some(Resolution::default());
    defaults.display_function = Some(DisplayFunction::default());
    let keywords = defaults.keywords_mut();
    keywords.push(Keyword::string("FILTER", "Ha"));
    keywords.push(Keyword::literal("BSCALE", "1"));
    keywords.push(Keyword::literal("BZERO", "32768"));
    document.push(defaults);
    let mut float = ImageSpec::new(2, 2, 1, SampleFormat::F32).expect("sizes");
    float.bounds = SampleRange::new(-0.0, 1.0);
    float.color_space = Some(ColorSpace::Gray);
    document.push(float);
    let mut bytes = ImageSpec::new(2, 2, 1, SampleFormat::U8).expect("sizes");
    bytes.bounds = SampleRange::new(0.0, 255.0);
    document.push(bytes);
    let keywords = document.keywords_mut();
    keywords.push(Keyword::string("ORIGIN", "the fixture"));
    keywords.push(Keyword::literal("EXTEND", "T"));
    keywords.push(Keyword::string("DATE", "2026-01-01").with_comment("UTC"));
    keywords.push(Keyword::literal("END", ""));
    document.properties_mut().push(Property::new(
        "Observation:Object:Name",
        PropertyType::String,
        "M31",
    ));
    document
        .properties_mut()
        .push(Property::new("XISF:Title", PropertyType::String, "the title").with_comment("doc"));
    let samples = vec![
        Native::U16((0..12).map(|v| v * 5000).collect()),
        Native::I16((0..12).map(|v| v * 1000 - 6000).collect()),
        Native::f32s([0.0, -0.0, 0.5, f32::from_bits(0x7fc0_0001)]),
        Native::U8(vec![0, 1, 254, 255]),
    ];
    (document, samples)
}

/// Criterion 28 for an XISF target, and criterion 27 on its fixture, under both conformance
/// values: the unit reread, diffed against the plan's document, and its findings graded
/// against the diff. The fixture loses metadata under `Strict`, and a reread restates the document
/// keywords, the generated properties and the empty comments, each named by a `Note`.
#[cfg(feature = "xisf")]
#[test]
fn no_silent_loss_for_an_xisf_target() {
    let (document, samples) = xisf_fixture();
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for conformance in [Conformance::Strict, Conformance::Lenient] {
        let what = format!("XISF, {conformance:?}");
        let options = WriteOptions::new(Format::Xisf)
            .with_creation_time(time)
            .with_conformance(conformance);
        let plan = options.plan(&document);
        assert!(!plan.is_refused(), "{what}: {}", plan.report());
        // Under `Strict` the keywords outside the rules are left out; under `Lenient` every
        // one is written, and nothing is lost.
        assert_eq!(
            plan.metadata_lossless(),
            conformance == Conformance::Lenient,
            "{what}\n{}",
            plan.report()
        );
        assert!(plan.samples_lossless(), "{what}");
        assert_query_and_write_agree(&options, &document, &samples, &what);
    }
}

/// A pair whose `BZERO` is negative zero is a stated pair, told from (1, 0) by its bits as a
/// reread reports it: a FITS target writes its cards and an XISF target, which has no scaling,
/// names it; on every sample format and under both conformance values, nothing is silent.
#[test]
fn a_negative_zero_bzero_is_never_silently_dropped() {
    use SampleFormat::{F32, I16, U8, U16};
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let targets = [
        #[cfg(feature = "fits")]
        Format::Fits,
        #[cfg(feature = "xisf")]
        Format::Xisf,
    ];
    for target in targets {
        for format in [U8, I16, U16, F32] {
            for conformance in [Conformance::Strict, Conformance::Lenient] {
                let what = format!("{target:?}, {format:?}, {conformance:?}");
                let spec = ImageSpec::new(1, 1, 1, format)
                    .expect("sizes")
                    .with_fits_scaling(1.0, -0.0)
                    .expect("a pair");
                let options = WriteOptions::new(target)
                    .with_creation_time(time)
                    .with_conformance(conformance);
                let samples = [Native::from(astroframe::Samples::zeroed(format, 1))];
                assert_query_and_write_agree(&options, &Document::from(spec), &samples, &what);
            }
        }
    }
}

/// The comparator's list of `Header` accessors is every public accessor `src/header.rs`
/// defines on `Header`, in its order: an accessor added there fails here until the comparator
/// grades it.
#[test]
fn the_comparator_names_every_header_accessor() {
    let source = include_str!("../src/header.rs");
    let start = source.find("\nimpl Header {\n").expect("impl Header");
    let body = &source[start..];
    let end = body.find("\n}\n").expect("the end of impl Header");
    let defined: Vec<&str> = body[..end]
        .lines()
        .filter_map(|line| line.strip_prefix("    pub fn "))
        .map(|rest| rest.split(['(', '<']).next().expect("a name"))
        .collect();
    let compared: Vec<&str> = HEADER_ACCESSORS.iter().map(|(name, _)| *name).collect();
    assert_eq!(defined, compared);
    assert_eq!(
        source.matches("\nimpl Header {\n").count(),
        1,
        "a second impl Header block"
    );
}

/// The comparison rules of § Acceptance Criteria, held once in `tests/common/roundtrip.rs`, each
/// shown to tell the planned document from a reread that breaks it: a file is written from one
/// document and diffed against another that differs from it in one item, and the diff must name
/// that item as lost, or as restated where the rule adopts an equivalence. Every equivalence the
/// comparator applies is one of the four the losslessness table adopts, and the plan reports
/// each with a finding.
mod the_comparison_rules {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::time::{Duration, UNIX_EPOCH};

    #[cfg(feature = "xisf")]
    use astroframe::{Cause, Effect, Property, PropertyType, Subject};
    use astroframe::{Document, Format, ImageSpec, Keyword, SampleFormat, WriteOptions, WritePlan};

    #[cfg(feature = "xisf")]
    use super::common::roundtrip::Category;
    use super::common::roundtrip::{Address, Difference, Loss, Native, assert_crossed_samples};

    fn options(format: Format) -> WriteOptions {
        WriteOptions::new(format).with_creation_time(UNIX_EPOCH + Duration::from_secs(1 << 30))
    }

    fn u16_image() -> ImageSpec {
        ImageSpec::new(2, 1, 1, SampleFormat::U16).expect("sizes")
    }

    fn samples(document: &Document) -> Vec<Native> {
        document
            .images()
            .iter()
            .map(|s| Native::U16((0..s.sample_count() as u16).collect()))
            .collect()
    }

    /// `written` planned and written to `format`, and the file diffed against `planned`, which
    /// stands in for the document the plan states.
    fn differences(
        format: Format,
        written: &Document,
        planned: &Document,
    ) -> (WritePlan, Vec<Difference>) {
        let options = options(format);
        let plan = options.plan(written);
        assert!(!plan.is_refused(), "{}", plan.report());
        let samples = samples(written);
        let mut writer = options.plan(written).sequential(Vec::new()).expect("opens");
        for image in &samples {
            writer
                .write_image(image.to_samples().as_slice())
                .expect("writes");
        }
        let bytes = writer.finish().expect("finishes").0;
        let reports = plan.report().images();
        let diff = match format {
            Format::Fits => super::common::roundtrip::diff_fits(planned, reports, &bytes, &samples),
            _ => super::common::roundtrip::diff_xisf(planned, reports, &bytes, &samples),
        };
        (plan, diff)
    }

    /// What the diff says at `address`: lost, restated, or nothing.
    fn at(diff: &[Difference], address: &Address) -> Vec<Loss> {
        diff.iter()
            .filter(|d| d.address == *address)
            .map(|d| d.loss)
            .collect()
    }

    fn lost(diff: &[Difference]) -> Vec<Address> {
        diff.iter()
            .filter(|d| d.loss == Loss::Lost)
            .map(|d| d.address.clone())
            .collect()
    }

    fn with_keywords(keywords: Vec<Keyword>) -> Document {
        let mut spec = u16_image();
        *spec.keywords_mut() = keywords;
        Document::from(spec)
    }

    /// Native samples across formats: the same type by `to_bits()`, a Table 11 pair by the
    /// integer each sample denotes, flipped in the test; a sample flipped in a bit other than
    /// the most significant, or not flipped at all, is a mismatch.
    #[test]
    fn samples_across_formats() {
        let rejects = |got: Native, want: Native| {
            catch_unwind(AssertUnwindSafe(|| assert_crossed_samples(&got, &want, ""))).is_err()
        };
        assert_crossed_samples(
            &Native::U16(vec![0, 0xFFFF]),
            &Native::I16(vec![-32768, 32767]),
            "",
        );
        assert_crossed_samples(&Native::I64(vec![i64::MIN]), &Native::U64(vec![0]), "");
        assert_crossed_samples(&Native::f32s([-0.0]), &Native::f32s([-0.0]), "");
        assert!(rejects(Native::U16(vec![1]), Native::I16(vec![-32768])));
        assert!(rejects(Native::U16(vec![0]), Native::I16(vec![0])));
        assert!(rejects(Native::f32s([0.0]), Native::f32s([-0.0])));
        assert!(rejects(
            Native::f32s([f32::from_bits(0x7FC0_0001)]),
            Native::f32s([f32::from_bits(0x7FC0_0002)])
        ));
    }

    /// Keywords: the ordered tuples, duplicates included, at the scope stated. A changed value
    /// text, kind or comment, a dropped duplicate, a reordering and a change of scope are each
    /// a loss at the item.
    #[cfg(feature = "fits")]
    #[test]
    fn keyword_tuples_in_order_with_duplicates_at_their_scope() {
        let object = Keyword::string("OBJECT", "M31").with_comment("c");
        let gain = Keyword::literal("GAIN", "1");
        let written = with_keywords(vec![object.clone(), object.clone(), gain.clone()]);
        let (_, same) = differences(Format::Fits, &written, &written);
        assert!(lost(&same).is_empty(), "{same:?}");
        let cases: [(&str, Vec<Keyword>, usize); 6] = [
            (
                "a value",
                vec![
                    object.clone(),
                    object.clone(),
                    Keyword::literal("GAIN", "1.0"),
                ],
                2,
            ),
            (
                "a kind",
                vec![object.clone(), object.clone(), Keyword::string("GAIN", "1")],
                2,
            ),
            (
                "a comment",
                vec![
                    object.clone(),
                    object.clone().with_comment("d"),
                    gain.clone(),
                ],
                1,
            ),
            (
                "an absent comment",
                vec![
                    object.clone(),
                    Keyword::string("OBJECT", "M31"),
                    gain.clone(),
                ],
                1,
            ),
            (
                "a third duplicate",
                vec![object.clone(), object.clone(), object.clone(), gain.clone()],
                2,
            ),
            (
                "the order",
                vec![gain.clone(), object.clone(), object.clone()],
                1,
            ),
        ];
        for (what, keywords, position) in cases {
            let (_, diff) = differences(Format::Fits, &written, &with_keywords(keywords));
            assert_eq!(
                at(&diff, &Address::Keyword(Some(0), position)),
                [Loss::Lost],
                "{what}: {diff:?}"
            );
        }
        // The same tuple at another scope is another statement: in a data-less primary, which
        // holds the document keywords, it is not the image's.
        let mut primary = with_keywords(vec![object.clone(), object.clone()]);
        primary.keywords_mut().push(gain);
        let (_, diff) = differences(Format::Fits, &primary, &written);
        assert_eq!(
            at(&diff, &Address::Keyword(Some(0), 2)),
            [Loss::Lost],
            "{diff:?}"
        );
        assert_eq!(at(&diff, &Address::Extra(None)), [Loss::Lost], "{diff:?}");
    }

    /// A copy of a card the FITS writer owns is a fact, held against the reread image: one that
    /// states another fact is lost; the first agreeing copy is the card, so its text and
    /// comment are compared; an agreeing copy that is not the card is restated by it.
    #[cfg(feature = "fits")]
    #[test]
    fn an_owned_card_is_compared_as_a_fact() {
        let bitpix = Keyword::literal("BITPIX", "16").with_comment("stored");
        let written = with_keywords(vec![bitpix.clone()]);
        let (_, same) = differences(Format::Fits, &written, &written);
        assert!(lost(&same).is_empty(), "{same:?}");
        let first = Address::Keyword(Some(0), 0);
        let cases = [
            ("another fact", Keyword::literal("BITPIX", "32"), Loss::Lost),
            (
                "a real for an integer",
                Keyword::literal("BITPIX", "16."),
                Loss::Lost,
            ),
            (
                "a quoted number",
                Keyword::string("BITPIX", "16"),
                Loss::Lost,
            ),
            (
                "another comment",
                bitpix.clone().with_comment("other"),
                Loss::Lost,
            ),
            (
                "the same fact respelled",
                Keyword::literal("BITPIX", "+16").with_comment("stored"),
                Loss::Restated,
            ),
            (
                "an axis past NAXIS",
                Keyword::literal("NAXIS3", "1"),
                Loss::Restated,
            ),
            ("a stale axis", Keyword::literal("NAXIS3", "3"), Loss::Lost),
            (
                "the pair of the flip",
                Keyword::literal("BZERO", "3.2768D4"),
                Loss::Restated,
            ),
            ("another pair", Keyword::literal("BZERO", "0"), Loss::Lost),
            (
                "a source's checksum",
                Keyword::string("CHECKSUM", "x"),
                Loss::Restated,
            ),
            ("END", Keyword::literal("END", ""), Loss::Lost),
        ];
        for (what, copy, loss) in cases {
            let (_, diff) = differences(Format::Fits, &written, &with_keywords(vec![copy]));
            assert_eq!(at(&diff, &first), [loss], "{what}: {diff:?}");
        }
        let (_, second) = differences(
            Format::Fits,
            &written,
            &with_keywords(vec![bitpix.clone(), bitpix]),
        );
        assert_eq!(at(&second, &first), [], "{second:?}");
        assert_eq!(
            at(&second, &Address::Keyword(Some(0), 1)),
            [Loss::Restated],
            "{second:?}"
        );
    }

    /// Properties: the ordered (id, type, value, format, comment) at each scope, the two scopes
    /// compared apart. A change of any part, or of scope, is a loss at the item.
    #[cfg(feature = "xisf")]
    #[test]
    fn property_tuples_at_each_scope_apart() {
        let property = |id: &str, ty: PropertyType, value: &str, format: &str, comment: &str| {
            Property::new(id, ty, value)
                .with_format(format)
                .with_comment(comment)
        };
        let stated = property(
            "Instrument:Camera:Name",
            PropertyType::String,
            "cam",
            "f",
            "c",
        );
        let document = |image: Vec<Property>, metadata: Vec<Property>| {
            let mut spec = u16_image();
            *spec.properties_mut() = image;
            let mut document = Document::from(spec);
            *document.properties_mut() = metadata;
            document
        };
        let written = document(vec![stated.clone()], Vec::new());
        let (_, same) = differences(Format::Xisf, &written, &written);
        assert!(lost(&same).is_empty(), "{same:?}");
        let id = "Instrument:Camera:Name";
        let cases = [
            (
                "the id",
                property(
                    "Instrument:Camera:Model",
                    PropertyType::String,
                    "cam",
                    "f",
                    "c",
                ),
            ),
            (
                "the type",
                property(id, PropertyType::Int32, "cam", "f", "c"),
            ),
            (
                "the value",
                property(id, PropertyType::String, "cap", "f", "c"),
            ),
            (
                "the format",
                property(id, PropertyType::String, "cam", "g", "c"),
            ),
            (
                "the comment",
                property(id, PropertyType::String, "cam", "f", "d"),
            ),
        ];
        for (what, changed) in cases {
            let (_, diff) =
                differences(Format::Xisf, &written, &document(vec![changed], Vec::new()));
            assert_eq!(
                at(&diff, &Address::Property(Some(0), 0)),
                [Loss::Lost],
                "{what}: {diff:?}"
            );
        }
        let (_, moved) = differences(Format::Xisf, &written, &document(Vec::new(), vec![stated]));
        assert_eq!(
            at(&moved, &Address::Property(None, 0)),
            [Loss::Lost],
            "{moved:?}"
        );
        assert_eq!(
            at(&moved, &Address::ExtraProperties(Some(0))),
            [Loss::Lost],
            "{moved:?}"
        );
    }

    /// Attributes: every `Header` accessor of the reread equals that of the planned image, each
    /// of the eleven fields graded on its own.
    #[cfg(feature = "xisf")]
    #[test]
    fn every_attribute_is_compared() {
        use astroframe::{
            Cfa, ColorSpace, DisplayChannels, DisplayFunction, ImageType, Orientation,
            PixelStorage, Resolution, ResolutionUnit, SampleRange,
        };
        use std::sync::Arc;
        let written = Document::from(u16_image());
        type Change = (&'static str, fn(&mut ImageSpec));
        let changes: [Change; 11] = [
            ("bounds", |s| s.bounds = SampleRange::new(1.0, 2.0)),
            ("color_space", |s| s.color_space = Some(ColorSpace::Rgb)),
            ("pixel_storage", |s| {
                s.pixel_storage = Some(PixelStorage::Normal)
            }),
            ("offset", |s| s.offset = Some(-0.0)),
            ("orientation", |s| s.orientation = Some(Orientation::Flip)),
            ("image_type", |s| s.image_type = Some(ImageType::Dark)),
            ("id", |s| s.id = Some(Arc::from("x"))),
            ("uuid", |s| {
                s.uuid = Some(Arc::from("0f8fad5b-d9cb-469f-a165-70867728950e"))
            }),
            ("cfa", |s| s.cfa = Some(Cfa::new("RGGB", 2, 2))),
            ("resolution", |s| {
                s.resolution = Some(Resolution::new(1.0, 1.0, ResolutionUnit::Inch))
            }),
            ("display_function", |s| {
                let c = DisplayChannels {
                    red_gray: 0.25,
                    green: 0.25,
                    blue: 0.25,
                    lightness: 0.25,
                };
                s.display_function = Some(DisplayFunction::default().with_midtones(c));
            }),
        ];
        for (name, change) in changes {
            let mut planned = written.clone();
            change(&mut planned.images_mut()[0]);
            let (_, diff) = differences(Format::Xisf, &written, &planned);
            assert_eq!(
                at(&diff, &Address::Attribute(0, name)),
                [Loss::Lost],
                "{name}: {diff:?}"
            );
        }
    }

    /// The four equivalences the losslessness table adopts are the only ones the comparator
    /// applies, and the plan reports each: an absent comment and an empty one, and document
    /// keywords under every image, each by a document `Note`; the cards of a data-less primary
    /// by a `Note`, `WriterOwned`, on each, one that states another fact being a loss; the
    /// interleaving of the two property scopes by a document `Note`.
    #[cfg(feature = "xisf")]
    #[test]
    fn the_four_equivalences_and_their_findings() {
        let note = |plan: &WritePlan, cause: Cause, subject: fn(&Subject<'_>) -> bool| {
            plan.report().findings().iter().any(|f| {
                f.effect() == Effect::Note && f.cause() == Some(cause) && subject(&f.subject())
            })
        };
        let document = |f: &Subject<'_>| *f == Subject::Document;
        let keyword = |f: &Subject<'_>| matches!(f, Subject::Keyword(_));

        // An absent comment rereads empty.
        let bare = with_keywords(vec![Keyword::string("OBJECT", "M31")]);
        let (plan, diff) = differences(Format::Xisf, &bare, &bare);
        assert!(lost(&diff).is_empty(), "{diff:?}");
        assert!(
            at(&diff, &Address::Document).contains(&Loss::Restated),
            "{diff:?}"
        );
        assert!(
            note(&plan, Cause::TargetFormat, document),
            "{}",
            plan.report()
        );
        let other = with_keywords(vec![Keyword::string("OBJECT", "M31").with_comment("x")]);
        let (_, diff) = differences(Format::Xisf, &bare, &other);
        assert_eq!(
            at(&diff, &Address::Keyword(Some(0), 0)),
            [Loss::Lost],
            "{diff:?}"
        );

        // Document keywords reread under every image.
        let mut scoped = Document::from(u16_image());
        scoped.push(u16_image());
        scoped
            .keywords_mut()
            .push(Keyword::string("ORIGIN", "x").with_comment(""));
        let (plan, diff) = differences(Format::Xisf, &scoped, &scoped);
        assert!(lost(&diff).is_empty(), "{diff:?}");
        assert!(
            at(&diff, &Address::Document).contains(&Loss::Restated),
            "{diff:?}"
        );
        assert!(
            note(&plan, Cause::TargetFormat, document),
            "{}",
            plan.report()
        );

        // The cards of a data-less primary: restated when they agree with one, lost otherwise.
        let mut primary = Document::from(u16_image());
        primary.keywords_mut().extend([
            Keyword::literal("SIMPLE", "T").with_comment(""),
            Keyword::literal("NAXIS", "2").with_comment(""),
        ]);
        let (plan, diff) = differences(Format::Xisf, &primary, &primary);
        assert_eq!(
            at(&diff, &Address::Keyword(None, 0)),
            [Loss::Restated],
            "{diff:?}"
        );
        assert_eq!(
            at(&diff, &Address::Keyword(None, 1)),
            [Loss::Lost],
            "{diff:?}"
        );
        assert!(
            note(&plan, Cause::WriterOwned, keyword),
            "{}",
            plan.report()
        );

        // The two property scopes, merged with the document's first: one restatement and one
        // document `Note` more than the image's property alone gives.
        let mut one = Document::from(u16_image());
        one.images_mut()[0].properties_mut().push(Property::new(
            "Instrument:Camera:Name",
            PropertyType::String,
            "cam",
        ));
        let mut both = one.clone();
        both.properties_mut()
            .push(Property::new("XISF:Title", PropertyType::String, "M31"));
        let restated = |diff: &[Difference]| {
            at(diff, &Address::Document)
                .iter()
                .filter(|l| **l == Loss::Restated)
                .count()
        };
        let notes = |plan: &WritePlan| {
            plan.report()
                .findings()
                .iter()
                .filter(|f| f.effect() == Effect::Note && f.subject() == Subject::Document)
                .filter(|f| f.cause() == Some(Cause::TargetFormat))
                .count()
        };
        let (alone, alone_diff) = differences(Format::Xisf, &one, &one);
        let (plan, diff) = differences(Format::Xisf, &both, &both);
        assert!(lost(&diff).is_empty(), "{diff:?}");
        assert_eq!(restated(&diff), restated(&alone_diff) + 1, "{diff:?}");
        assert_eq!(notes(&plan), notes(&alone) + 1, "{}", plan.report());
    }

    /// Every `XISF:` property the writer generates and the document does not state is a
    /// difference of its own, restated at the document, and only a `Note` that names that
    /// identifier names it: a `Note` about another generated property does not.
    #[cfg(feature = "xisf")]
    #[test]
    fn every_generated_property_is_a_difference_its_own_note_names() {
        let written = Document::from(u16_image());
        let (plan, diff) = differences(Format::Xisf, &written, &written);
        assert!(lost(&diff).is_empty(), "{diff:?}");
        for id in [
            "XISF:CreationTime",
            "XISF:CreatorApplication",
            "XISF:CreatorModule",
        ] {
            assert_eq!(
                at(&diff, &Address::Generated(id)),
                [Loss::Restated],
                "{id}: {diff:?}"
            );
        }
        assert!(super::common::agree::unnamed(&plan, &diff).is_empty());
        // `XISF:CreatorOS` is generated only when stated, so this plan has no `Note` about it,
        // and its document `Note`s about the other three do not name it.
        let originated = Difference {
            loss: Loss::Restated,
            category: Category::Properties,
            address: Address::Generated("XISF:CreatorOS"),
            what: "the reread holds XISF:CreatorOS".to_owned(),
        };
        let originated = [originated];
        assert_eq!(
            super::common::agree::unnamed(&plan, &originated).len(),
            1,
            "{}",
            plan.report()
        );
        // A property the document states under a generated identifier is compared as stated,
        // and is no generated difference.
        let mut stated = written.clone();
        stated.properties_mut().push(Property::new(
            "XISF:CreatorModule",
            PropertyType::String,
            concat!("astroframe ", env!("CARGO_PKG_VERSION")),
        ));
        let (_, diff) = differences(Format::Xisf, &stated, &stated);
        assert!(
            at(&diff, &Address::Generated("XISF:CreatorModule")).is_empty(),
            "{diff:?}"
        );
    }
}
