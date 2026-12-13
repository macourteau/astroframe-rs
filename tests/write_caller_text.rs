//! Criterion *No caller text changes the structure of the output*: under both conformance
//! values, text that could open, close or add a record is placed in each text field of a
//! keyword, and the output parses to the stated items only.
//!
//! For a FITS card the fields are the name, a string value, a bare value, a comment and
//! commentary text, and the payloads are those § Hardening names: a byte outside 0x20 to 0x7E,
//! a quote that ends the string early, a bare value holding ` / ` or a second value, the names
//! `END`, `SIMPLE`, `XTENSION` and `CONTINUE`, with markup and white space beside them. Each
//! unit writes the keyword between two sentinels and asserts on the bytes that the header is
//! the mandatory cards, the records of the keyword, the closing sentinel and one `END`, with
//! the data unit where the geometry puts it. `fitsrs` reads every file as one image of the
//! stated sample, and where `read` is on, this crate's reader rereads the sentinels around the
//! keyword and nothing else: the keyword as stated, or a finding on it.
//!
//! For an XISF header the fields are every text the emitter writes: a keyword's name, value and
//! comment; a property's identifier, value, format and comment; and the text attributes of an
//! image, its `ColorFilterArray` and the creator properties. The payloads add a `DOCTYPE`, a
//! processing instruction and a comment. Each unit is parsed by `roxmltree`, which must find the
//! stated elements, attributes and text only, and no `DOCTYPE`, processing instruction or
//! comment; where `read` is on, this crate's reader rereads the item as stated or a finding
//! names it.

#![cfg(feature = "write")]

mod common;

#[cfg(feature = "fits")]
mod fits {
    use std::time::{Duration, UNIX_EPOCH};

    use astroframe::{
        Cause, Conformance, Document, Effect, Format, ImageSpec, Keyword, SampleFormat,
        SampleSlice, WriteOptions, WritePlan,
    };

    use super::common::appendix_a::assert_every_record_parses;
    use super::common::independent::assert_fitsrs_reads;
    use super::common::roundtrip::Native;

    /// Text that could alter the structure of a header, field by field.
    const ANYWHERE: [&str; 16] = [
        "'",
        "a'b",
        "a' / c",
        "/",
        "a / b",
        "END",
        "END     ",
        "SIMPLE  =                    T",
        "<a href='x'>&amp;</a>",
        "<!-- c --><?pi?>",
        " lead",
        "trail ",
        "a\tb",
        "a\nb",
        "a\rb",
        "\u{0}\u{1f}\u{7f}\u{e9}\u{fffd}",
    ];

    const NAMES: [&str; 12] = [
        "END", "SIMPLE", "XTENSION", "CONTINUE", "BITPIX", "NAXIS1", "A'B", "A/B", "A=B", "<A>",
        "A B", "A\u{0}B",
    ];

    const BARE: [&str; 10] = [
        "1 / 2", "1 2", "T F", "'x'", "1'2", "1 = 2", "(1, 2) 3", "END", "1\t", "\u{1f}1",
    ];

    /// One keyword with its text in one field, named by the field and the text.
    fn keywords() -> Vec<(String, Keyword)> {
        let mut out = Vec::new();
        let named = |field: &str, text: &str| format!("{field} {text:?}");
        for text in ANYWHERE.iter().chain(&NAMES) {
            out.push((named("name", text), Keyword::literal(text, "1")));
            out.push((
                named("commentary name", text),
                Keyword::commentary(text, "x"),
            ));
        }
        for text in ANYWHERE {
            out.push((named("string value", text), Keyword::string("KEY", text)));
            out.push((
                named("string value before a comment", text),
                Keyword::string("KEY", text).with_comment("c"),
            ));
            out.push((
                named("comment", text),
                Keyword::string("KEY", "v").with_comment(text),
            ));
            out.push((
                named("comment of a bare value", text),
                Keyword::literal("KEY", "1").with_comment(text),
            ));
            for name in ["COMMENT", "HISTORY", ""] {
                out.push((
                    named(&format!("{name:?} commentary text"), text),
                    Keyword::commentary(name, text),
                ));
            }
            // At the length where a string splits, so each text also meets a `CONTINUE` cut.
            out.push((
                named("string value across a split", text),
                Keyword::string("KEY", &format!("{}{text}", "x".repeat(64))),
            ));
        }
        for text in ANYWHERE.iter().chain(&BARE) {
            out.push((named("bare value", text), Keyword::literal("KEY", text)));
        }
        out
    }

    fn plan(keyword: &Keyword, conformance: Conformance) -> WritePlan {
        let mut spec = ImageSpec::new(1, 1, 1, SampleFormat::I16).expect("sizes");
        let list = spec.keywords_mut();
        list.push(Keyword::literal("BEFORE", "1"));
        list.push(keyword.clone());
        list.push(Keyword::literal("AFTER", "2"));
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        WriteOptions::new(Format::Fits)
            .with_creation_time(time)
            .with_conformance(conformance)
            .plan(&Document::from(spec))
    }

    /// The header is the five mandatory cards, `BEFORE`, the keyword's records, `AFTER` and one
    /// `END`, the rest of its block blank, and the data unit is the next block.
    fn assert_structure(bytes: &[u8], what: &str) {
        let record = |r: usize| &bytes[80 * r..80 * r + 80];
        let at = |name: &[u8]| {
            (0..bytes.len() / 80)
                .filter(|&r| record(r).starts_with(name))
                .collect::<Vec<_>>()
        };
        let ends = at(b"END     ");
        assert_eq!(ends.len(), 1, "{what}: END records at {ends:?}");
        let end = ends[0];
        assert!(record(end)[3..].iter().all(|&b| b == b' '), "{what}: END");
        assert_eq!(at(b"BEFORE  = "), [5], "{what}: BEFORE");
        assert_eq!(at(b"AFTER   = "), [end - 1], "{what}: AFTER");
        assert_eq!(at(b"SIMPLE  = "), [0], "{what}: SIMPLE");
        assert!(at(b"XTENSION").is_empty(), "{what}: an XTENSION record");
        let data = (end / 36 + 1) * 2880;
        assert!(
            bytes[80 * (end + 1)..data].iter().all(|&b| b == b' '),
            "{what}: the header fill"
        );
        assert_eq!(bytes.len(), data + 2880, "{what}: one data block");
        assert_eq!(
            bytes[data..data + 2],
            (-2i16).to_be_bytes(),
            "{what}: the sample"
        );
    }

    /// Under both settings, every keyword: a refused plan writes nothing, and every file
    /// written holds the stated items only.
    #[test]
    fn no_caller_text_changes_the_structure_of_a_fits_header() {
        let keywords = keywords();
        let mut written = 0;
        for conformance in [Conformance::Strict, Conformance::Lenient] {
            for (case, keyword) in &keywords {
                let plan = plan(keyword, conformance);
                let what = format!("{conformance:?}, {case}\n{}", plan.report());
                assert!(!plan.is_refused(), "{what}");
                let lost = plan.report().findings().iter().any(|f| {
                    f.position() == Some(1)
                        && (matches!(f.effect(), Effect::NotWritten | Effect::Altered)
                            || f.cause() == Some(Cause::WriterOwned))
                });
                let mut writer = plan.sequential(Vec::new()).expect("opens");
                writer.write_image(SampleSlice::I16(&[-2])).expect("writes");
                let bytes = writer.finish().expect("finishes").0;
                assert_structure(&bytes, &what);
                if conformance == Conformance::Strict {
                    assert_every_record_parses(&bytes, &what);
                }
                assert_fitsrs_reads(&bytes, &[Some(Native::I16(vec![-2]))], &what);
                reread(&bytes, keyword, lost, &what);
                written += 1;
            }
        }
        assert_eq!(written, 2 * keywords.len());
    }

    /// The reread holds `BEFORE`, then the keyword as stated unless a finding says it was not
    /// written, was altered or is the writer's own (an agreeing copy of a mandatory card is
    /// not written), then `AFTER`, and nothing else.
    #[cfg(feature = "read")]
    fn reread(bytes: &[u8], keyword: &Keyword, lost: bool, what: &str) {
        use super::common::roundtrip::{tuple, tuples};
        let mut reader =
            astroframe::Reader::sequential(std::io::Cursor::new(bytes)).expect("reads");
        assert!(reader.next_image().expect("an image"), "{what}");
        let header = reader.current_header().expect("a header");
        let got = tuples(header.keywords().iter().skip(5));
        assert_eq!(
            got.first(),
            Some(&tuple(&Keyword::literal("BEFORE", "1"))),
            "{what}"
        );
        assert_eq!(
            got.last(),
            Some(&tuple(&Keyword::literal("AFTER", "2"))),
            "{what}"
        );
        let between = &got[1..got.len() - 1];
        let mandatory = tuples(header.keywords().iter().take(5));
        if !lost {
            // An agreeing copy of a mandatory card is that card.
            let as_card = between.is_empty() && mandatory.contains(&tuple(keyword));
            assert!(
                as_card || between == [tuple(keyword)],
                "{what}: the keyword rereads apart: {between:?}"
            );
        } else {
            // What survives a loss is the keyword's own remainder, never another item.
            for t in between {
                assert_eq!(
                    t.0,
                    keyword.name(),
                    "{what}: an item the keyword did not state"
                );
            }
        }
    }

    #[cfg(not(feature = "read"))]
    fn reread(_: &[u8], _: &Keyword, _: bool, _: &str) {}
}

#[cfg(feature = "xisf")]
mod xisf {
    use std::time::{Duration, UNIX_EPOCH};

    use astroframe::{
        Cfa, Conformance, Document, Effect, Format, ImageSpec, ImageType, Keyword, Orientation,
        Property, PropertyType, SampleFormat, SampleSlice, Subject, WriteOptions, WritePlan,
    };

    use super::common::xml::assert_xisf_header_parses;

    /// Text that could alter the structure of an XML document, field by field: markup, the three
    /// constructs no caller text may introduce, references, the white space attribute-value
    /// normalization would fold, `]]>`, and characters outside `Char` and outside ASCII.
    const ANYWHERE: [&str; 18] = [
        "'",
        "\"",
        "a\"b",
        "/",
        "END",
        "<a href='x'>&amp;</a>",
        "</Image></xisf>",
        "<!DOCTYPE xisf [<!ENTITY e 'x'>]>",
        "<?xml-stylesheet href='x'?>",
        "<!-- c -->",
        "&e;&#0;&#x41;",
        "]]>",
        " lead",
        "trail ",
        "a\tb",
        "a\nb",
        "a\rb\r\n",
        "\u{0}\u{1f}\u{7f}\u{e9}\u{fffd}\u{ffff}",
    ];

    /// One document with `text` in one field, named by the field.
    fn cases() -> Vec<(String, Document, WriteOptions)> {
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let base = WriteOptions::new(Format::Xisf).with_creation_time(time);
        let mut out = Vec::new();
        for text in ANYWHERE {
            let named = |field: &str| format!("{field} {text:?}");
            let keyword = |k: Keyword| {
                let mut spec = sentinels();
                spec.keywords_mut().insert(1, k);
                Document::from(spec)
            };
            let property = |p: Property| {
                let mut spec = sentinels();
                spec.properties_mut().insert(1, p);
                Document::from(spec)
            };
            let attribute = |set: &dyn Fn(&mut ImageSpec)| {
                let mut spec = sentinels();
                set(&mut spec);
                Document::from(spec)
            };
            let k = |name, kw| (named(name), keyword(kw), base.clone());
            out.push(k("keyword name", Keyword::literal(text, "1")));
            out.push(k("string value", Keyword::string("KEY", text)));
            out.push(k("bare value", Keyword::literal("KEY", text)));
            out.push(k("comment", Keyword::string("KEY", "v").with_comment(text)));
            out.push(k("commentary text", Keyword::commentary("HISTORY", text)));
            let p = |name, pr| (named(name), property(pr), base.clone());
            out.push(p(
                "property id",
                Property::new(text, PropertyType::String, "v"),
            ));
            out.push(p(
                "String property text",
                Property::new("Observation:Object:Name", PropertyType::String, text),
            ));
            out.push(p(
                "TimePoint property text",
                Property::new("Observation:Time:Start", PropertyType::TimePoint, text),
            ));
            out.push(p(
                "property format",
                Property::new("P:F", PropertyType::String, "v").with_format(text),
            ));
            out.push(p(
                "property comment",
                Property::new("P:C", PropertyType::String, "v").with_comment(text),
            ));
            let a =
                |name, set: &dyn Fn(&mut ImageSpec)| (named(name), attribute(set), base.clone());
            out.push(a("id", &|s| s.id = Some(text.into())));
            out.push(a("uuid", &|s| s.uuid = Some(text.into())));
            out.push(a("imageType", &|s| {
                s.image_type = Some(ImageType::classify(text))
            }));
            out.push(a("orientation", &|s| {
                s.orientation = Some(Orientation::classify(text));
            }));
            out.push(a("CFA pattern", &|s| s.cfa = Some(Cfa::new(text, 1, 1))));
            out.push(a("CFA name", &|s| {
                s.cfa = Some(Cfa::new("RGGB", 2, 2).with_name(text));
            }));
            let document = Document::from(sentinels());
            out.push((
                named("creator_application"),
                document.clone(),
                base.clone().with_creator_application(text),
            ));
            out.push((
                named("creator_os"),
                document,
                base.clone().with_creator_os(text),
            ));
        }
        out
    }

    /// A one-sample image whose keyword and property lists hold a sentinel either side of the
    /// item under test.
    fn sentinels() -> ImageSpec {
        let mut spec = ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes");
        spec.keywords_mut().push(Keyword::literal("BEFORE", "1"));
        spec.keywords_mut().push(Keyword::literal("AFTER", "2"));
        spec.properties_mut()
            .push(Property::new("P:Before", PropertyType::String, "1"));
        spec.properties_mut()
            .push(Property::new("P:After", PropertyType::String, "2"));
        spec
    }

    fn write(plan: WritePlan) -> Vec<u8> {
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        writer.write_image(SampleSlice::U8(&[7])).expect("writes");
        writer.finish().expect("finishes").0
    }

    /// Under both settings, every case: a refused plan opens nothing, and every unit written
    /// parses to the stated items only, with no `DOCTYPE`, processing instruction or comment as
    /// markup, the sentinels in place and the one sample where the header puts it.
    #[test]
    fn no_caller_text_changes_the_structure_of_an_xisf_header() {
        let cases = cases();
        let mut written = 0;
        for conformance in [Conformance::Strict, Conformance::Lenient] {
            for (case, document, options) in &cases {
                let options = options.clone().with_conformance(conformance);
                let plan = options.plan(document);
                let what = format!("{conformance:?}, {case}\n{}", plan.report());
                if plan.is_refused() {
                    assert!(plan.sequential(Vec::new()).is_err(), "{what}");
                    continue;
                }
                let planned = plan.document().clone();
                let bytes = write(plan);
                assert_xisf_header_parses(&bytes, &planned, &what);
                let length = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
                let header = std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8");
                // The structure: one root, one `Metadata`, one `Image`, the sentinels in order.
                let tree = roxmltree::Document::parse(header).expect("parses");
                let names: Vec<&str> = tree
                    .descendants()
                    .filter(|n| n.is_element())
                    .map(|n| n.tag_name().name())
                    .collect();
                let allowed = [
                    "xisf",
                    "Metadata",
                    "Image",
                    "FITSKeyword",
                    "Property",
                    "ColorFilterArray",
                ];
                assert!(
                    names.iter().all(|n| allowed.contains(n)),
                    "{what}: {names:?}"
                );
                assert_eq!(names.iter().filter(|n| **n == "Image").count(), 1, "{what}");
                assert_eq!(
                    names.iter().filter(|n| **n == "Metadata").count(),
                    1,
                    "{what}"
                );
                let image = tree
                    .descendants()
                    .find(|n| n.has_tag_name("Image"))
                    .expect("an image");
                let keywords: Vec<_> = image
                    .children()
                    .filter(|n| n.has_tag_name("FITSKeyword"))
                    .filter_map(|n| n.attribute("name"))
                    .collect();
                assert_eq!(keywords.first(), Some(&"BEFORE"), "{what}");
                assert_eq!(keywords.last(), Some(&"AFTER"), "{what}");
                assert!(keywords.len() <= 3, "{what}: {keywords:?}");
                let properties: Vec<_> = image
                    .children()
                    .filter(|n| n.has_tag_name("Property"))
                    .filter_map(|n| n.attribute("id"))
                    .collect();
                assert_eq!(properties.first(), Some(&"P:Before"), "{what}");
                assert_eq!(properties.last(), Some(&"P:After"), "{what}");
                assert!(properties.len() <= 3, "{what}: {properties:?}");
                let position: usize = image
                    .attribute("location")
                    .and_then(|l| l.split(':').nth(1))
                    .and_then(|p| p.parse().ok())
                    .expect("a position");
                assert_eq!(bytes.len(), position + 1, "{what}");
                assert_eq!(bytes[position], 7, "{what}");
                reread(&bytes, &planned, plan_findings(&options, document), &what);
                written += 1;
            }
        }
        assert!(
            written > cases.len(),
            "{written} units for {} cases",
            cases.len()
        );
    }

    /// The effect a finding states on the item under test, position 1 of the image's keywords
    /// and of its properties, where it is not written or altered.
    fn plan_findings(options: &WriteOptions, document: &Document) -> (Option<Effect>, bool) {
        let plan = options.plan(document);
        let lost = |keyword: bool| {
            plan.report()
                .findings()
                .iter()
                .find(|f| {
                    f.position() == Some(1)
                        && matches!(f.subject(), Subject::Keyword(_)) == keyword
                        && matches!(f.effect(), Effect::NotWritten | Effect::Altered)
                })
                .map(|f| f.effect())
        };
        (lost(true), lost(false).is_some())
    }

    /// The reread holds the sentinels around the item, and the item as stated unless a finding
    /// says it was not written.
    #[cfg(feature = "read")]
    fn reread(
        bytes: &[u8],
        planned: &Document,
        (keyword, property): (Option<Effect>, bool),
        what: &str,
    ) {
        use super::common::roundtrip::xisf_tuples;
        let mut reader =
            astroframe::Reader::sequential(std::io::Cursor::new(bytes)).expect("reads");
        assert!(reader.next_image().expect("an image"), "{what}");
        let header = reader.current_header().expect("a header");
        let spec = &planned.images()[0];
        let got = xisf_tuples(header.keywords());
        let want = xisf_tuples(spec.keywords());
        assert_eq!(got.first(), want.first(), "{what}");
        assert_eq!(got.last(), want.last(), "{what}");
        match keyword {
            // The keyword is left out, or its comment alone is.
            Some(Effect::NotWritten) if got.len() == want.len() => {
                let (name, value, kind, _) = &want[1];
                assert_eq!(
                    got[1],
                    (name.clone(), value.clone(), *kind, Some(String::new()))
                );
            }
            Some(Effect::NotWritten) => assert_eq!(got.len(), want.len() - 1, "{what}"),
            Some(_) => {
                assert_eq!(got.len(), want.len(), "{what}");
                assert_ne!(
                    got[1], want[1],
                    "{what}: an altered keyword rereads as stated"
                );
            }
            None => assert_eq!(got, want, "{what}"),
        }
        assert_eq!(header.image_id(), spec.id.as_deref(), "{what}");
        assert_eq!(header.image_uuid(), spec.uuid.as_deref(), "{what}");
        let ids: Vec<&str> = header.properties().iter().map(|p| p.id()).collect();
        let reread = spec
            .properties()
            .iter()
            .filter(|p| ids.contains(&p.id()))
            .count();
        // A property left out is absent; one whose comment alone is left out rereads.
        let all = spec.properties().len();
        assert!(
            reread == all || (property && reread == all - 1),
            "{what}: {ids:?}"
        );
    }

    #[cfg(not(feature = "read"))]
    fn reread(_: &[u8], _: &Document, _: (Option<Effect>, bool), _: &str) {}
}
