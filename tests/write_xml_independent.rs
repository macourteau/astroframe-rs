//! Criterion *Every written header parses under an independent XML parser*: `roxmltree` parses
//! the header of every XISF unit written here, under both conformance settings, and each
//! attribute and text value it reports equals the planned document's
//! (`tests/common/xml.rs`). It grades well-formedness, the namespace declaration and the text
//! a strict parser sees after the attribute-value normalization of XML 1.0 §3.3.3, not XISF.
//!
//! The units cover every element shape the emitter writes, every attribute of an image, every
//! kind of keyword and the property types, with the text XML treats specially in each field.
//! The other suites that write XISF grade their units the same way through the same helper.

#![cfg(all(feature = "write", feature = "xisf"))]

mod common;

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    Cfa, ColorSpace, Conformance, DisplayChannels, DisplayFunction, Document, Format, ImageSpec,
    ImageType, Keyword, Orientation, Property, PropertyType, Resolution, ResolutionUnit,
    SampleFormat, SampleRange, SampleSlice, Samples, WriteOptions,
};
use common::xml::assert_xisf_header_parses;

/// The text XML treats specially: the five markup characters, `]]>`, the three white space
/// characters attribute-value normalization folds, and characters outside ASCII.
const TRICKY: [&str; 6] = [
    "<a & 'b' \"c\">",
    "]]>",
    "tab\there",
    "line\nfeed",
    "carriage\rreturn\r\n",
    "M\u{e9}ridien \u{2605}",
];

/// An image stating every attribute, child element and kind of keyword and property, with
/// `text` in each text field.
fn everything(text: &str, channels: u32) -> ImageSpec {
    let mut spec = ImageSpec::new(3, 2, channels, SampleFormat::F32).expect("sizes");
    spec.bounds = SampleRange::new(-0.0, 0.1);
    if channels == 3 {
        spec.color_space = Some(ColorSpace::Rgb);
    }
    spec.offset = Some(-0.0);
    spec.orientation = Some(Orientation::classify("90;flip"));
    spec.image_type = Some(ImageType::classify("Light"));
    spec.id = Some(Arc::from("image_0"));
    spec.uuid = Some(Arc::from("9f1c7b8e-3d4a-4f2b-8c6d-1e2f3a4b5c6d"));
    spec.cfa = Some(Cfa::new("RGGB", 2, 2).with_name(text));
    spec.resolution = Some(Resolution::new(
        300.5,
        1.0 / 3.0,
        ResolutionUnit::Centimetre,
    ));
    let channel = DisplayChannels {
        red_gray: 0.25,
        green: 0.5,
        blue: 0.125,
        lightness: 1.0,
    };
    spec.display_function = Some(DisplayFunction::default().with_midtones(channel));
    let keywords = spec.keywords_mut();
    keywords.push(Keyword::string("OBJECT", text).with_comment(text));
    keywords.push(Keyword::string("QUOTE", "O'Brien").with_comment("a / b"));
    keywords.push(Keyword::literal("EXPTIME", "300.0").with_comment(text));
    keywords.push(Keyword::literal("FLAG", "T"));
    keywords.push(Keyword::commentary("HISTORY", text));
    keywords.push(Keyword::commentary("COMMENT", ""));
    keywords.push(Keyword::string("COMMENT", ""));
    keywords.push(Keyword::string("LONG", &"x".repeat(200)));
    let properties = spec.properties_mut();
    properties.push(
        Property::new("Observation:Object:Name", PropertyType::String, text).with_comment(text),
    );
    properties.push(Property::new(
        "Instrument:Camera:Name",
        PropertyType::String,
        "",
    ));
    properties.push(Property::new(
        "Instrument:ExposureTime",
        PropertyType::Float32,
        "300",
    ));
    properties.push(Property::new(
        "Instrument:Camera:Gain",
        PropertyType::Int32,
        "-0x10a",
    ));
    properties.push(
        Property::new(
            "Observation:Time:Start",
            PropertyType::TimePoint,
            "2023-11-14T22:13:20Z",
        )
        .with_format(text),
    );
    properties.push(Property::new("P:Flag", PropertyType::Boolean, "true"));
    properties.push(Property::new(
        "P:Complex",
        PropertyType::Complex64,
        "(1,-2.5)",
    ));
    spec
}

fn document(text: &str) -> Document {
    let mut document = Document::from(everything(text, 1));
    let mut second = everything(text, 3);
    second.id = Some(Arc::from("image_1"));
    document.push(second);
    document
        .keywords_mut()
        .push(Keyword::string("ORIGIN", text).with_comment(text));
    document
        .keywords_mut()
        .push(Keyword::commentary("HISTORY", "shared"));
    document
        .properties_mut()
        .push(Property::new("Processing:History", PropertyType::String, text).with_comment(text));
    document
        .properties_mut()
        .push(Property::new("XISF:Title", PropertyType::String, "title"));
    document
}

fn samples(channels: usize) -> Samples {
    Samples::F32((0..6 * channels).map(|i| i as f32 / 64.0).collect())
}

/// Under both settings, each tricky text in every field, and the creator texts: the header
/// parses, and every value `roxmltree` reports is the planned document's.
#[test]
fn every_written_header_parses_under_an_independent_xml_parser() {
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let mut parsed = 0;
    for conformance in [Conformance::Strict, Conformance::Lenient] {
        for &text in TRICKY.iter().chain(&["plain"]) {
            let what = format!("{conformance:?}, {text:?}");
            let options = WriteOptions::new(Format::Xisf)
                .with_conformance(conformance)
                .with_creation_time(time)
                .with_creator_application(text)
                .with_creator_os(text);
            let document = document(text);
            let plan = options.plan(&document);
            assert!(!plan.is_refused(), "{what}: {}", plan.report());
            let planned = plan.document().clone();
            let mut writer = plan.sequential(Vec::new()).expect("opens");
            writer.write_image(samples(1).as_slice()).expect("image 0");
            writer.write_image(samples(3).as_slice()).expect("image 1");
            let bytes = writer.finish().expect("finishes").0;
            assert_xisf_header_parses(&bytes, &planned, &what);
            // The creator texts, which the document does not hold, as stated.
            let length = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
            let header = std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8");
            let tree = roxmltree::Document::parse(header).expect("parses");
            let generated = |id: &str| {
                tree.descendants()
                    .find(|n| n.attribute("id") == Some(id))
                    .map(|n| n.text().unwrap_or("").to_owned())
            };
            if !text.contains('\u{0}') {
                assert_eq!(generated("XISF:CreatorApplication").as_deref(), Some(text));
                assert_eq!(generated("XISF:CreatorOS").as_deref(), Some(text));
            }
            parsed += 1;
        }
    }
    assert_eq!(parsed, 2 * (TRICKY.len() + 1));
}

/// A header that would not parse fails the check: the helper is not vacuous.
#[test]
#[should_panic(expected = "roxmltree refuses the header")]
fn a_header_that_does_not_parse_fails() {
    let text =
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xisf version=\"1.0\"><Metadata></xisf>";
    let mut bytes = b"XISF0100".to_vec();
    bytes.extend_from_slice(&(text.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(text.as_bytes());
    assert_xisf_header_parses(&bytes, &Document::new(), "a broken header");
}

/// One sample per image: the shapes of a minimal unit parse too.
#[test]
fn a_minimal_unit_parses() {
    for conformance in [Conformance::Strict, Conformance::Lenient] {
        let document = Document::from(ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes"));
        let options = WriteOptions::new(Format::Xisf)
            .with_conformance(conformance)
            .with_creation_time(UNIX_EPOCH);
        let (bytes, _) = options
            .write(Vec::new(), &document, SampleSlice::U8(&[1]))
            .expect("writes");
        assert_xisf_header_parses(&bytes, &document, &format!("{conformance:?}"));
    }
}

/// *Text survives XML, or is reported*: under both settings, tab, line feed and carriage return
/// in attribute text are written as character references, and `<`, `&`, both quotes and `]]>`
/// as text, in attributes and in character data; each rereads as the same characters.
/// Non-ASCII text in a `FITSKeyword` is left out under `Strict` and written under `Lenient`.
#[cfg(feature = "read")]
#[test]
fn text_survives_xml_or_is_reported() {
    use astroframe::{Effect, PropertyValue, Reader};
    let white = "tab\there line\nfeed cr\rend";
    let markup = "<a & 'b' \"c\"> ]]>";
    for conformance in [Conformance::Strict, Conformance::Lenient] {
        let mut spec = ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes");
        spec.properties_mut().push(
            Property::new("P:W", PropertyType::Int32, "1")
                .with_format(white)
                .with_comment(markup),
        );
        spec.properties_mut()
            .push(Property::new("P:S", PropertyType::String, markup).with_comment(white));
        spec.keywords_mut()
            .push(Keyword::string("OBJECT", markup).with_comment(markup));
        spec.keywords_mut()
            .push(Keyword::string("CITY", "Montr\u{e9}al").with_comment("caf\u{e9}"));
        let document = Document::from(spec);
        let options = WriteOptions::new(Format::Xisf)
            .with_conformance(conformance)
            .with_creation_time(UNIX_EPOCH);
        let plan = options.plan(&document);
        let city = plan
            .report()
            .findings()
            .iter()
            .filter(|f| f.image() == Some(0) && f.position() == Some(1))
            .filter(|f| matches!(f.subject(), astroframe::Subject::Keyword(_)))
            .map(|f| f.effect())
            .collect::<Vec<_>>();
        let (bytes, _) = options
            .write(Vec::new(), &document, SampleSlice::U8(&[1]))
            .expect("writes");
        assert_xisf_header_parses(&bytes, &document, &format!("{conformance:?}"));
        let length = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let header = std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8");
        assert!(
            header.contains(r#"format="tab&#9;here line&#10;feed cr&#13;end""#),
            "{header}"
        );
        assert!(header.contains(r#"comment="&lt;a &amp; 'b' &quot;c&quot;&gt; ]]&gt;""#));
        assert!(header.contains(r#">&lt;a &amp; 'b' "c"&gt; ]]&gt;</Property>"#));
        assert!(!header.contains("]]>") && !header.contains("CDATA"));
        let mut reader = Reader::seekable(std::io::Cursor::new(&bytes)).expect("reads");
        assert!(reader.next_image().expect("an image"));
        let read = reader.current_header().expect("a header");
        let w = read.property("P:W").expect("P:W");
        assert_eq!((w.format(), w.comment()), (Some(white), Some(markup)));
        let s = read.property("P:S").expect("P:S");
        assert_eq!(s.comment(), Some(white));
        assert!(matches!(s.value(), PropertyValue::Text(t) if &**t == markup));
        let object = read.keyword("OBJECT").expect("OBJECT");
        assert_eq!((object.value(), object.comment()), (markup, Some(markup)));
        let city_read = read.keyword("CITY");
        if conformance == Conformance::Strict {
            assert_eq!(city, [Effect::NotWritten], "{}", plan.report());
            assert!(city_read.is_none(), "{header}");
        } else {
            {
                assert_eq!(city, [Effect::NonConforming], "{}", plan.report());
                let city = city_read.expect("CITY");
                assert_eq!(
                    (city.value(), city.comment()),
                    ("Montr\u{e9}al", Some("caf\u{e9}"))
                );
            }
        }
    }
}
