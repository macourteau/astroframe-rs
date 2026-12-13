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
//! The XISF target joins with the XISF writer.

#![cfg(all(feature = "read", feature = "write", feature = "fits"))]

mod common;

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    BlockBytes, BlockDimensions, ByteOrder, Cfa, ColorSpace, Conformance, DisplayChannels,
    DisplayFunction, Document, FitsLayout, Format, ImageSpec, ImageType, Keyword, Orientation,
    PixelStorage, Property, PropertyType, Resolution, ResolutionUnit, SampleFormat, SampleRange,
    WriteOptions,
};
use common::agree::assert_query_and_write_agree;
use common::roundtrip::{HEADER_ACCESSORS, Native};

/// An image that states every attribute, each away from its default, and a keyword of every
/// form: string, literal, the three commentary names, a `HIERARCH` name, a duplicate, a long
/// string, copies of owned cards that agree and that do not, a `CHECKSUM` copy, an `INHERIT`,
/// and a comment holding a character outside 0x20 to 0x7E.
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
