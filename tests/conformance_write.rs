//! The rules `WriteOptions::conformance` moves on a FITS target, each under both values: the
//! `Strict` finding (`NotWritten`, `Conformance`, worded with the section that forbids the item
//! and the setting that writes it) and the `Lenient` one (written as given, `NonConforming`,
//! worded with the reader behaviour that reads it back). One row per rule of § Conformance, in
//! the order of its table, and the rules no setting moves beside them, which give the same
//! finding under both values.
//!
//! The `xisf_written` module writes the XISF rows: each `Lenient` row is written as stated and
//! reported `NonConforming` once, each named `Strict` case of the scalar-text table is written or
//! left out as the table says, and each `Refused` image-attribute row makes every opener return
//! `Unsupported` before the sink sees a call. Where `read` is on, every unit written there also
//! passes the criterion 27 check, so it rereads as the plan says.

#![cfg(all(feature = "write", feature = "fits"))]

mod common;

use astroframe::{
    Cause, Conformance, Document, Effect, Format, ImageSpec, Keyword, SampleFormat, Subject,
    WriteOptions, WritePlan,
};

type Shape = (Effect, Option<Cause>);

const LOST_CONF: Shape = (Effect::NotWritten, Some(Cause::Conformance));
const NONCONF: Shape = (Effect::NonConforming, Some(Cause::Conformance));
const LOST_TF: Shape = (Effect::NotWritten, Some(Cause::TargetFormat));
const NOTE_TF: Shape = (Effect::Note, Some(Cause::TargetFormat));
const ALTERED_TF: Shape = (Effect::Altered, Some(Cause::TargetFormat));

fn lit(name: &str, text: &str) -> Keyword {
    Keyword::literal(name, text)
}

fn string(name: &str, value: &str) -> Keyword {
    Keyword::string(name, value)
}

fn commentary(name: &str, text: &str) -> Keyword {
    Keyword::commentary(name, text)
}

fn image(format: SampleFormat) -> ImageSpec {
    ImageSpec::new(4, 3, 1, format).expect("sizes")
}

/// The plan of one image holding `keywords`, behind a first image when `extension`.
fn plan(
    conformance: Conformance,
    format: SampleFormat,
    keywords: &[Keyword],
    extension: bool,
) -> WritePlan {
    let mut spec = image(format);
    spec.keywords_mut().extend_from_slice(keywords);
    let document = if extension {
        let mut document = Document::from(image(SampleFormat::U16));
        document.push(spec);
        document
    } else {
        Document::from(spec)
    };
    WriteOptions::new(Format::Fits)
        .with_conformance(conformance)
        .plan(&document)
}

/// The findings on the last keyword of the last image, with their details.
fn last(plan: &WritePlan) -> Vec<(Shape, String)> {
    let image = plan.document().images().len() - 1;
    let position = plan.document().images()[image].keywords().len() - 1;
    plan.report()
        .findings()
        .iter()
        .filter(|f| {
            matches!(f.subject(), Subject::Keyword(_))
                && f.image() == Some(image)
                && f.position() == Some(position)
        })
        .map(|f| ((f.effect(), f.cause()), f.detail().to_owned()))
        .collect()
}

/// A rule the setting moves: under `Strict` the item, or the part named, is `NotWritten`,
/// `Conformance`, with the `Strict` wording; under `Lenient` it is written as given with one
/// `NonConforming` finding, after the difference finding `lenient` names if any.
struct Moved {
    rule: &'static str,
    keywords: Vec<Keyword>,
    format: SampleFormat,
    extension: bool,
    /// The section the `Strict` detail cites.
    section: &'static str,
    /// The difference finding under `Lenient`, before the `NonConforming` one.
    lenient: Option<Shape>,
}

fn moved(rule: &'static str, keywords: Vec<Keyword>, section: &'static str) -> Moved {
    Moved {
        rule,
        keywords,
        format: SampleFormat::U16,
        extension: false,
        section,
        lenient: None,
    }
}

#[test]
fn each_rule_the_setting_moves_under_both_values() {
    let long = "x".repeat(100);
    let fffd = "\u{fffd}".repeat(30);
    let rules = [
        moved("zero-led NAXIS01", vec![lit("NAXIS01", "1")], "§4.1.2.1"),
        moved("zero-led NAXIS0", vec![lit("NAXIS0", "1")], "§4.1.2.1"),
        moved("zero-led PTYPE01", vec![lit("PTYPE01", "1")], "§4.1.2.1"),
        moved("zero-led PV1_01", vec![lit("PV1_01", "1")], "§8.2"),
        moved("zero-led PV01_1", vec![lit("PV01_1", "1")], "§8.2"),
        Moved {
            extension: true,
            ..moved(
                "BLOCKED in an extension",
                vec![lit("BLOCKED", "T")],
                "§7.1.2",
            )
        },
        moved("PTYPEn", vec![string("PTYPE1", "x")], "§6"),
        moved("PSCALn", vec![lit("PSCAL1", "1.0")], "§6"),
        moved("PZEROn", vec![lit("PZERO1", "0.0")], "§6"),
        moved("GROUPS not T", vec![lit("GROUPS", "F")], "§6"),
        moved("TFIELDS", vec![lit("TFIELDS", "1")], "§7.2"),
        moved("TFORMn", vec![string("TFORM1", "J")], "§7.2"),
        moved("THEAP", vec![lit("THEAP", "0")], "§7.2"),
        moved("TDMAXn", vec![lit("TDMAX1", "1")], "§7.2"),
        moved("ZIMAGE", vec![lit("ZIMAGE", "T")], "§10"),
        moved("ZTILEn", vec![lit("ZTILE1", "1")], "§10"),
        moved("ZBLANK", vec![lit("ZBLANK", "1")], "§10"),
        moved("TIMEDEL", vec![lit("TIMEDEL", "1.0")], "§9.4.1"),
        moved("TIMEOFFS", vec![lit("TIMEOFFS", "1.0")], "§9.4.1"),
        moved("TIMEPIXR", vec![lit("TIMEPIXR", "0.5")], "§9.4.1"),
        Moved {
            format: SampleFormat::F32,
            ..moved(
                "BLANK beside float samples",
                vec![lit("BLANK", "5")],
                "§4.4.2.5",
            )
        },
        moved("OBJECT = 42", vec![lit("OBJECT", "42")], "§4.4.2"),
        moved("EXTNAME = T", vec![lit("EXTNAME", "T")], "§4.4.2"),
        moved("DATAMAX = 'n/a'", vec![string("DATAMAX", "n/a")], "§4.4.2"),
        moved("a quoted BLANK", vec![string("BLANK", "5")], "§4.4.2"),
        moved(
            "commentary named EXTNAME",
            vec![commentary("EXTNAME", "x")],
            "§4.4.2",
        ),
        moved(
            "a table-form WCS real as text",
            vec![string("TCRVL1", "x")],
            "§4.4.2",
        ),
        moved(
            "OBJECT as a bare token",
            vec![lit("OBJECT", "M31")],
            "§4.4.2",
        ),
        moved(
            "a valued name in the name field",
            vec![lit("a  b", "1")],
            "§4.1.2.1",
        ),
        moved("a valued name with =", vec![lit("x=y", "1")], "§4.1.2.1"),
        moved(
            "commentary under a lower-case name",
            vec![commentary("note", "x")],
            "§4.1.2.1",
        ),
        moved("a lower-case exponent", vec![lit("FOO", "1.0e-5")], "§4.2"),
        moved("an unquoted date", vec![lit("FOO", "2026-01-01")], "§4.2"),
        Moved {
            lenient: Some(LOST_TF),
            ..moved(
                "a bare value whose comment the split breaks",
                vec![lit("FOO", "1'2").with_comment("c")],
                "§4.2",
            )
        },
        moved(
            "a comment outside 0x20 to 0x7E",
            vec![lit("FOO", "1").with_comment("é")],
            "§3.2",
        ),
        moved(
            "a control character in a comment",
            vec![lit("FOO", "1").with_comment("a\u{7}b")],
            "§3.2",
        ),
        moved(
            "commentary outside 0x20 to 0x7E",
            vec![commentary("HISTORY", "é")],
            "§3.2",
        ),
        moved(
            "commentary outside 0x20 to 0x7E under another name",
            vec![commentary("NOTE", "é")],
            "§3.2",
        ),
        Moved {
            lenient: Some(ALTERED_TF),
            ..moved(
                "U+FFFD commentary grown past 72 bytes",
                vec![commentary("HISTORY", &fffd)],
                "§3.2",
            )
        },
        Moved {
            lenient: Some(NOTE_TF),
            ..moved(
                "a standard string that needs a chain",
                vec![string("OBJECT", &long)],
                "§4.2.1.2",
            )
        },
        Moved {
            lenient: Some(NOTE_TF),
            ..moved(
                "a 69-character OBJECT",
                vec![string("OBJECT", &"x".repeat(69))],
                "§4.2.1.2",
            )
        },
        Moved {
            lenient: Some(NOTE_TF),
            ..moved(
                "a HIERARCH string too long for its record",
                vec![string("LONGER NAME", &long)],
                "§4.2.1.2",
            )
        },
        moved(
            "an orphan CONTINUE",
            vec![commentary("CONTINUE", "x")],
            "§4.2.1.2",
        ),
    ];
    for rule in &rules {
        let strict = plan(
            Conformance::Strict,
            rule.format,
            &rule.keywords,
            rule.extension,
        );
        let found = last(&strict);
        assert_eq!(found.len(), 1, "{}: {}", rule.rule, strict.report());
        let (shape, detail) = &found[0];
        assert_eq!(*shape, LOST_CONF, "{}: {}", rule.rule, strict.report());
        assert!(detail.contains(rule.section), "{}: {detail}", rule.rule);
        assert!(
            detail.ends_with(
                "; set `WriteOptions::conformance` to `Conformance::Lenient` to write it as given"
            ),
            "{}: {detail}",
            rule.rule
        );
        assert!(strict.report().is_conforming());

        let lenient = plan(
            Conformance::Lenient,
            rule.format,
            &rule.keywords,
            rule.extension,
        );
        let found = last(&lenient);
        let shapes: Vec<Shape> = found.iter().map(|(shape, _)| *shape).collect();
        let want: Vec<Shape> = rule.lenient.into_iter().chain([NONCONF]).collect();
        assert_eq!(shapes, want, "{}: {}", rule.rule, lenient.report());
        let (_, detail) = found.last().expect("the NonConforming finding");
        assert!(
            detail.contains(
                "written as given because `WriteOptions::conformance` is `Conformance::Lenient`"
            ),
            "{}: {detail}",
            rule.rule
        );
        assert!(!lenient.report().is_conforming(), "{}", rule.rule);
    }
}

/// A part of an item outside the specification under `Strict`: the keyword is written and the
/// part alone is `NotWritten`, `Conformance`. The comment of a string under a standard keyword
/// that only a chain carries, and a comment outside 0x20 to 0x7E, are such parts; never
/// transliterated.
#[test]
fn a_part_outside_the_specification_is_left_out_alone_under_strict() {
    let parts = [
        // One record holds the string and not its comment; a `CONTINUE  ''` record would.
        string("OBJECT", &"x".repeat(20)).with_comment(&"c".repeat(60)),
        lit("FOO", "1").with_comment("é"),
        string("OBJECT", "M31").with_comment("é"),
        lit("BITPIX", "16").with_comment("\u{fffd}"),
    ];
    for keyword in parts {
        let strict = plan(
            Conformance::Strict,
            SampleFormat::U16,
            std::slice::from_ref(&keyword),
            false,
        );
        let found = last(&strict);
        assert_eq!(found.len(), 1, "{keyword:?}");
        let (shape, detail) = &found[0];
        assert_eq!(*shape, LOST_CONF, "{keyword:?}");
        assert!(detail.contains("comment"), "{detail}");
        // The keyword stands: what it rereads as differs only by the comment.
        assert!(strict.samples_lossless());
    }
}

/// Under `Lenient` a comment that holds U+FFFD and fits no record as UTF-8 is not truncated:
/// the comment alone is `NotWritten`, `TargetFormat`, and since it is not written it is no
/// `NonConforming`.
#[test]
fn a_comment_grown_past_every_record_is_not_written_under_lenient() {
    let comment = "\u{fffd}".repeat(25);
    let keyword = lit("FOO", "1").with_comment(&comment);
    for conformance in [Conformance::Strict, Conformance::Lenient] {
        let plan = plan(
            conformance,
            SampleFormat::U16,
            std::slice::from_ref(&keyword),
            false,
        );
        let shapes: Vec<_> = last(&plan).into_iter().map(|(s, _)| s).collect();
        assert_eq!(shapes, [LOST_TF], "{conformance:?}");
    }
}

/// A rule no setting moves outranks one the setting moves: the item has the same finding under
/// both values, `TargetFormat`, and no `Conformance` finding.
#[test]
fn a_rule_no_setting_moves_outranks_one_it_moves() {
    for keyword in [
        // Outside the name alphabet and no form: the name-field fallback does not hold it.
        lit("lower case name=x", "1"),
        // A value of no form beside a type contradiction.
        lit("OBJECT", "a / b"),
        // Non-ASCII text in a value, under a typed name.
        string("OBJECT", "é"),
        // Commentary that would read as a value, under a name outside the alphabet.
        commentary("note", "= x"),
        // An orphan that would continue.
        commentary("BLANK", "'x'"),
    ] {
        for conformance in [Conformance::Strict, Conformance::Lenient] {
            let plan = plan(
                conformance,
                SampleFormat::U16,
                std::slice::from_ref(&keyword),
                false,
            );
            let shapes: Vec<_> = last(&plan).into_iter().map(|(s, _)| s).collect();
            assert_eq!(shapes, [LOST_TF], "{keyword:?} {conformance:?}");
        }
    }
}

/// Where a conforming form holds the item, both values write it: a `HIERARCH` record for a
/// lower-case name is a `Note` under both, and no `Conformance` finding under either.
#[test]
fn lenient_departs_only_where_strict_reports_a_loss() {
    for keyword in [
        lit("lower", "1"),
        string("Pixel size", "a"),
        string("FOO", &"x".repeat(200)),
    ] {
        let strict = plan(
            Conformance::Strict,
            SampleFormat::U16,
            std::slice::from_ref(&keyword),
            false,
        );
        let lenient = plan(
            Conformance::Lenient,
            SampleFormat::U16,
            std::slice::from_ref(&keyword),
            false,
        );
        let shapes =
            |plan: &WritePlan| -> Vec<Shape> { last(plan).into_iter().map(|(s, _)| s).collect() };
        assert_eq!(shapes(&strict), [NOTE_TF], "{keyword:?}");
        assert_eq!(shapes(&strict), shapes(&lenient), "{keyword:?}");
        assert!(lenient.report().is_conforming());
    }
}

/// The setting's two constants, as every `Strict` detail with cause `Conformance` spells them.
/// They are built from the field and the variant, which the code names: renaming either fails
/// to compile here, and a message left behind fails below.
fn constants() -> (String, String) {
    // Reading the field: a rename of `WriteOptions::conformance` does not compile.
    let options = WriteOptions::new(Format::Fits);
    assert_eq!(options.conformance, Conformance::Strict);
    let field = "conformance";
    // Naming the variant: a rename of `Conformance::Lenient` does not compile, and its `Debug`
    // spelling is what the detail must carry.
    let variant = format!("{:?}", Conformance::Lenient);
    (
        format!("`WriteOptions::{field}`"),
        format!("`Conformance::{variant}`"),
    )
}

/// The `detail()` of every `Strict` finding with cause `Conformance` names the setting and the
/// value that lifts it, over the rules of this file and over seeded documents and options on
/// each built target.
#[test]
fn every_strict_conformance_detail_names_the_setting_and_the_value() {
    let (setting, value) = constants();
    assert_eq!(setting, "`WriteOptions::conformance`");
    assert_eq!(value, "`Conformance::Lenient`");
    let mut checked = 0;
    let mut grade = |plan: &WritePlan, what: &str| {
        for f in plan.report().findings() {
            if f.cause() == Some(Cause::Conformance) {
                checked += 1;
                let detail = f.detail();
                assert!(
                    detail.contains(&setting) && detail.contains(&value),
                    "{what}: {f}"
                );
            }
        }
    };
    for seed in 0..2_000 {
        let case = common::generate::case(seed);
        let mut options = case.options;
        options.conformance = Conformance::Strict;
        grade(&options.plan(&case.document), &format!("seed {seed}"));
    }
    for keyword in [
        lit("FOO", "1.0e-5"),
        lit("NAXIS01", "1"),
        string("BLANK", "5"),
    ] {
        let plan = plan(Conformance::Strict, SampleFormat::U16, &[keyword], false);
        grade(&plan, "a rule of this file");
    }
    assert!(checked > 0);
}

/// Losslessness and conformance are independent: a document whose only non-conforming item is
/// a lower-case exponent is `metadata_lossless()` and not `is_conforming()` under `Lenient`, and
/// the reverse under `Strict`.
#[test]
fn losslessness_and_conformance_are_independent() {
    let keywords = [lit("FOO", "1.0e-5")];
    let lenient = plan(Conformance::Lenient, SampleFormat::U16, &keywords, false);
    assert!(lenient.metadata_lossless(), "{}", lenient.report());
    assert!(!lenient.report().is_conforming(), "{}", lenient.report());
    let strict = plan(Conformance::Strict, SampleFormat::U16, &keywords, false);
    assert!(strict.report().is_conforming(), "{}", strict.report());
    assert!(!strict.metadata_lossless(), "{}", strict.report());
}

/// The named `Strict` cases on an XISF target, and the same constants in each detail.
#[cfg(feature = "xisf")]
mod xisf_target {
    use super::*;
    use std::sync::Arc;

    fn with_uuid(uuid: &str) -> WritePlan {
        let mut spec = image(SampleFormat::U16);
        spec.uuid = Some(Arc::from(uuid));
        WriteOptions::new(Format::Xisf).plan(&Document::from(spec))
    }

    fn refusals(plan: &WritePlan) -> Vec<(Shape, String)> {
        plan.report()
            .findings()
            .iter()
            .filter(|f| f.effect() == Effect::Refused)
            .map(|f| ((f.effect(), f.cause()), format!("{:?}", f.subject())))
            .collect()
    }

    /// The control: a canonical lower-case version 4 `uuid` with variant 8 is written.
    #[test]
    fn a_canonical_version_4_uuid_is_written() {
        let plan = with_uuid("123e4567-e89b-42d3-a456-426614174000");
        assert!(refusals(&plan).is_empty(), "{}", plan.report());
    }

    /// When the first `Refused` finding is a `Strict` one with cause `Conformance`, the error
    /// every opener returns names the setting and the value that lifts it.
    #[test]
    fn an_openers_error_names_the_setting_that_lifts_the_refusal() {
        let (setting, value) = constants();
        let plan = || with_uuid("123e4567-e89b-12d3-a456-426614174000");
        let path = std::env::temp_dir().join(format!(
            "astroframe-conformance-opener-{}.xisf",
            std::process::id()
        ));
        let errors = [
            plan().sequential(Vec::new()).map(drop),
            plan().seekable(std::io::Cursor::new(Vec::new())).map(drop),
            plan().create(&path).map(drop),
        ];
        assert!(!path.exists());
        for error in errors {
            let text = error.expect_err("refused").to_string();
            assert!(text.contains(&setting) && text.contains(&value), "{text}");
        }
    }

    /// A `uuid` in canonical lower-case layout whose version digit is 1 is `Refused`,
    /// `Conformance`.
    #[test]
    fn a_version_1_uuid_is_refused() {
        let plan = with_uuid("123e4567-e89b-12d3-a456-426614174000");
        assert_eq!(
            refusals(&plan),
            [(
                (Effect::Refused, Some(Cause::Conformance)),
                format!("{:?}", Subject::Attribute("uuid"))
            )],
            "{}",
            plan.report()
        );
    }

    /// A `uuid` in canonical lower-case layout, version digit 4, whose variant digit is `c` is
    /// `Refused`, `Conformance`.
    #[test]
    fn a_variant_c_uuid_is_refused() {
        let plan = with_uuid("123e4567-e89b-42d3-c456-426614174000");
        assert_eq!(
            refusals(&plan),
            [(
                (Effect::Refused, Some(Cause::Conformance)),
                format!("{:?}", Subject::Attribute("uuid"))
            )],
            "{}",
            plan.report()
        );
        let (setting, value) = constants();
        let detail = plan
            .report()
            .findings()
            .iter()
            .find(|f| f.effect() == Effect::Refused);
        let detail = detail.expect("the refusal").detail();
        assert!(
            detail.contains(&setting) && detail.contains(&value),
            "{detail}"
        );
    }
}

#[cfg(feature = "xisf")]
mod xisf_written {
    use super::*;
    use astroframe::{
        Cfa, ColorSpace, DeclineClass, ImageType, Orientation, Property, PropertyType, Resolution,
        ResolutionUnit, SampleRange,
    };
    use std::sync::Arc;
    use std::time::{Duration, UNIX_EPOCH};

    use super::common::sinks::Recording;
    use super::common::xml::assert_xisf_header_parses;

    fn options(conformance: Conformance) -> WriteOptions {
        WriteOptions::new(Format::Xisf)
            .with_creation_time(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
            .with_conformance(conformance)
    }

    fn zeros(spec: &ImageSpec) -> astroframe::Samples {
        let n = (spec.width() * spec.height() * spec.channels()) as usize;
        match spec.sample_format() {
            SampleFormat::F32 => astroframe::Samples::F32(vec![0.0; n]),
            _ => astroframe::Samples::U8(vec![0; n]),
        }
    }

    /// The unit `document` writes under `conformance`, its header text, after the criterion 27
    /// check where the build reads.
    fn written(document: &Document, conformance: Conformance) -> String {
        let options = options(conformance);
        let plan = options.plan(document);
        assert!(!plan.is_refused(), "{}", plan.report());
        let planned = plan.document().clone();
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        for spec in planned.images() {
            writer.write_image(zeros(spec).as_slice()).expect("writes");
        }
        let bytes = writer.finish().expect("finishes").0;
        assert_xisf_header_parses(&bytes, &planned, "a conformance row");
        agree(&options, document, &planned);
        let length = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        String::from_utf8(bytes[16..16 + length].to_vec()).expect("UTF-8")
    }

    #[cfg(feature = "read")]
    fn agree(options: &WriteOptions, document: &Document, planned: &Document) {
        use super::common::roundtrip::Native;
        let samples: Vec<Native> = planned
            .images()
            .iter()
            .map(|s| Native::from(zeros(s)))
            .collect();
        super::common::agree::assert_query_and_write_agree(options, document, &samples, "a row");
    }

    #[cfg(not(feature = "read"))]
    fn agree(_: &WriteOptions, _: &Document, _: &Document) {}

    fn u8_image() -> ImageSpec {
        ImageSpec::new(2, 1, 1, SampleFormat::U8).expect("sizes")
    }

    fn with_keywords(keywords: Vec<Keyword>) -> Document {
        let mut spec = u8_image();
        spec.keywords_mut().extend(keywords);
        Document::from(spec)
    }

    fn with_properties(properties: Vec<Property>) -> Document {
        let mut spec = u8_image();
        spec.properties_mut().extend(properties);
        Document::from(spec)
    }

    fn with_image(set: impl FnOnce(&mut ImageSpec)) -> Document {
        let mut spec = u8_image();
        set(&mut spec);
        Document::from(spec)
    }

    fn effects(plan: &WritePlan) -> Vec<Shape> {
        plan.report()
            .findings()
            .iter()
            .filter(|f| f.subject() != Subject::Document)
            .map(|f| (f.effect(), f.cause()))
            .collect()
    }

    /// Each `Lenient` row of § Conformance on an XISF target: written as stated, the snippet
    /// the row names in the header, and one `NonConforming` finding; under `Strict` the item
    /// is not written or the plan is refused, by a `Conformance` finding.
    #[test]
    fn each_lenient_row_is_written_as_stated() {
        let p = Property::new;
        let mut repeated_id = Document::from(with_image(|s| s.id = Some(Arc::from("same"))));
        repeated_id.push(with_image(|s| s.id = Some(Arc::from("same"))).images()[0].clone());
        let mut metadata = Document::from(u8_image());
        metadata
            .properties_mut()
            .push(p("Observation:Object:Name", PropertyType::String, "M31"));
        let mut defined = Document::from(u8_image());
        defined
            .properties_mut()
            .push(p("XISF:Title", PropertyType::Int32, "5"));
        let rows: Vec<(&str, Document, &str)> = vec![
            (
                "B-1614",
                with_keywords(vec![lit("low.er", "1")]),
                r#"name="low.er" value="1""#,
            ),
            (
                "B-1617",
                with_keywords(vec![lit("CTYPE01", "1")]),
                r#"name="CTYPE01" value="1""#,
            ),
            (
                "B-1620",
                with_keywords(vec![commentary("", "text")]),
                r#"<FITSKeyword name="" value="" comment="text"/>"#,
            ),
            (
                "B-1623",
                with_keywords(vec![string("KEY", "caf\u{e9}").with_comment("\u{e9}")]),
                "name=\"KEY\" value=\"'caf\u{e9}'\" comment=\"\u{e9}\"",
            ),
            (
                "B-1627",
                with_keywords(vec![lit("KEY", "not a value")]),
                r#"value="not a value""#,
            ),
            (
                "B-1630",
                with_keywords(vec![lit("COMMENT", "5").with_comment("c")]),
                r#"<FITSKeyword name="COMMENT" value="5" comment="c"/>"#,
            ),
            (
                "B-1633",
                with_keywords(vec![commentary("CONTINUE", "text")]),
                r#"<FITSKeyword name="CONTINUE" value="" comment="text"/>"#,
            ),
            (
                "B-1636",
                metadata,
                r#"<Property id="Observation:Object:Name" type="String">M31</Property></Metadata>"#,
            ),
            (
                "B-1638",
                defined,
                r#"<Property id="XISF:Title" type="Int32" value="5"/></Metadata>"#,
            ),
            (
                "B-1640",
                with_properties(vec![p("Instrument:Camera:Gain", PropertyType::Int32, "3")]),
                r#"<Property id="Instrument:Camera:Gain" type="Int32" value="3"/>"#,
            ),
            (
                "B-1642",
                with_properties(vec![p("1 bad id", PropertyType::String, "x")]),
                r#"<Property id="1 bad id" type="String">x</Property>"#,
            ),
            (
                "B-1644",
                with_properties(vec![
                    p("P:X", PropertyType::String, "1"),
                    p("P:X", PropertyType::String, "2"),
                ]),
                r#"<Property id="P:X" type="String">1</Property><Property id="P:X" type="String">2</Property>"#,
            ),
            (
                "B-1646",
                with_properties(vec![p("P:I", PropertyType::Int8, "300")]),
                r#"<Property id="P:I" type="Int8" value="300"/>"#,
            ),
            (
                "B-1648",
                with_properties(vec![p("P:V", PropertyType::UI8Vector, "1 2 3")]),
                r#"<Property id="P:V" type="UI8Vector" value="1 2 3"/>"#,
            ),
            (
                "B-1653",
                with_properties(vec![p("P:O", PropertyType::classify("Custom"), "x")]),
                r#"<Property id="P:O" type="Custom" value="x"/>"#,
            ),
            (
                "B-1657",
                // The catalog's text holds a character no XML document holds, under both values.
                with_properties(vec![
                    p(
                        "AstrometricSolution:ProjectionSystem",
                        PropertyType::String,
                        "Gnomonic",
                    ),
                    p(
                        "AstrometricSolution:Catalog",
                        PropertyType::String,
                        "a\u{1}b",
                    ),
                ]),
                r#"<Property id="AstrometricSolution:ProjectionSystem" type="String">Gnomonic</Property>"#,
            ),
            (
                "B-1663",
                with_image(|s| s.color_space = Some(ColorSpace::Rgb)),
                r#"colorSpace="RGB""#,
            ),
            (
                "B-1667 imageType",
                with_image(|s| s.image_type = Some(ImageType::classify("Weird"))),
                r#"imageType="Weird""#,
            ),
            (
                "B-1667 orientation",
                with_image(|s| s.orientation = Some(Orientation::classify("45"))),
                r#"orientation="45""#,
            ),
            (
                "B-1671 id",
                with_image(|s| s.id = Some(Arc::from("1 bad"))),
                r#"id="1 bad""#,
            ),
            (
                "B-1671 uuid",
                with_image(|s| s.uuid = Some(Arc::from("NOT-A-UUID"))),
                r#"uuid="NOT-A-UUID""#,
            ),
            ("B-1673", repeated_id, r#"id="same""#),
            (
                "B-1675",
                with_image(|s| s.cfa = Some(Cfa::new("RGBX", 3, 0))),
                r#"<ColorFilterArray pattern="RGBX" width="3" height="0"/>"#,
            ),
            (
                "B-1677 +Inf",
                with_image(|s| s.offset = Some(f64::INFINITY)),
                r#"offset="+Inf""#,
            ),
            (
                "B-1677 DisplayFunction",
                with_image(|s| {
                    let odd = astroframe::DisplayChannels {
                        red_gray: f64::NAN,
                        green: -f64::NAN,
                        blue: f64::NEG_INFINITY,
                        lightness: f64::INFINITY,
                    };
                    s.display_function =
                        Some(astroframe::DisplayFunction::default().with_midtones(odd));
                }),
                r#"m="NaN:-nan:-Inf:+Inf""#,
            ),
        ];
        for (row, document, snippet) in &rows {
            let lenient = options(Conformance::Lenient).plan(document);
            let nonconforming = effects(&lenient).iter().filter(|e| **e == NONCONF).count();
            assert!(nonconforming >= 1, "{row}: {}", lenient.report());
            assert!(
                effects(&lenient)
                    .iter()
                    .all(|e| e.1 != Some(Cause::Conformance)
                        || !matches!(e.0, Effect::NotWritten | Effect::Refused | Effect::Altered)),
                "{row}: {}",
                lenient.report()
            );
            let text = written(document, Conformance::Lenient);
            assert!(text.contains(snippet), "{row}: {snippet} not in {text}");
            if *row == "B-1673" {
                assert_eq!(text.matches(snippet).count(), 2, "{row}");
            }
            let strict = options(Conformance::Strict).plan(document);
            assert!(
                effects(&strict)
                    .iter()
                    .any(|e| matches!(e.0, Effect::NotWritten | Effect::Refused)
                        && e.1 == Some(Cause::Conformance)),
                "{row}: {}",
                strict.report()
            );
        }
        // B-1660: a float image with no range, written without one.
        let float = Document::from(ImageSpec::new(2, 1, 1, SampleFormat::F32).expect("sizes"));
        let text = written(&float, Conformance::Lenient);
        assert!(!text.contains("bounds="), "{text}");
    }

    /// The named `Strict` cases of the scalar-text table.
    #[test]
    fn the_named_strict_cases_of_the_scalar_text_table() {
        let i128_min = i128::MIN.to_string();
        let u128_max = u128::MAX.to_string();
        let hex128 = format!("0x8{}", "0".repeat(31));
        let left_out: [(&str, PropertyType, &str); 4] = [
            ("B-2872", PropertyType::Int64, "-0x10"),
            ("B-2873", PropertyType::UInt32, "+0b1"),
            ("B-2874", PropertyType::Int16, "0x80E950AB"),
            ("B-2878", PropertyType::UInt8, "-1"),
        ];
        for (row, ty, text) in left_out {
            for ty in [ty, PropertyType::Int8, PropertyType::UInt64] {
                if row == "B-2874" && ty != PropertyType::Int16
                    || row == "B-2878" && ty != PropertyType::UInt8
                {
                    continue;
                }
                let document = with_properties(vec![Property::new("P:N", ty.clone(), text)]);
                let plan = options(Conformance::Strict).plan(&document);
                assert_eq!(
                    effects(&plan),
                    [LOST_CONF],
                    "{row} {ty:?}: {}",
                    plan.report()
                );
                assert!(
                    !written(&document, Conformance::Strict).contains("P:N"),
                    "{row}"
                );
            }
        }
        let kept: [(&str, PropertyType, &str); 5] = [
            ("B-2875", PropertyType::Int128, &i128_min),
            ("B-2876", PropertyType::Int128, &hex128),
            ("B-2877", PropertyType::UInt128, &u128_max),
            ("B-2879", PropertyType::Int32, "0x80E950AB"),
            ("B-2879", PropertyType::UInt8, "-0"),
        ];
        for (row, ty, text) in kept {
            let document = with_properties(vec![Property::new("P:N", ty.clone(), text)]);
            let plan = options(Conformance::Strict).plan(&document);
            assert!(effects(&plan).is_empty(), "{row}: {}", plan.report());
            let header = written(&document, Conformance::Strict);
            let snippet = format!(
                r#"<Property id="P:N" type="{}" value="{text}"/>"#,
                ty.as_str()
            );
            assert!(header.contains(&snippet), "{row}: {header}");
        }
        // B-2880: an identifier §11.5.3 defines, stated with its own type: no finding.
        let document = with_properties(vec![Property::new(
            "Instrument:Camera:Gain",
            PropertyType::Float32,
            "1.5",
        )]);
        let plan = options(Conformance::Strict).plan(&document);
        assert!(effects(&plan).is_empty(), "B-2880: {}", plan.report());
        assert!(written(&document, Conformance::Strict).contains("Instrument:Camera:Gain"));
    }

    /// B-2888: each `Refused` row of the image-attribute table, under `Strict`, makes every
    /// opener return `Unsupported`, whose `decline_class()` says so, before the sink sees a
    /// call.
    #[test]
    fn each_refused_attribute_row_refuses_every_opener() {
        let float = || ImageSpec::new(2, 1, 1, SampleFormat::F32).expect("sizes");
        let rows: Vec<(&str, Document)> = vec![
            ("float with no bounds", Document::from(float())),
            (
                "RGB on one channel",
                with_image(|s| s.color_space = Some(ColorSpace::Rgb)),
            ),
            (
                "imageType",
                with_image(|s| s.image_type = Some(ImageType::classify("Weird"))),
            ),
            (
                "orientation",
                with_image(|s| s.orientation = Some(Orientation::classify("45"))),
            ),
            ("id", with_image(|s| s.id = Some(Arc::from("1 bad")))),
            (
                "uuid",
                with_image(|s| s.uuid = Some(Arc::from("NOT-A-UUID"))),
            ),
            ("CFA", with_image(|s| s.cfa = Some(Cfa::new("RGBX", 3, 0)))),
            (
                "non-finite resolution",
                with_image(|s| {
                    s.resolution = Some(Resolution::new(f64::INFINITY, 72.0, ResolutionUnit::Inch));
                }),
            ),
            ("repeated id", {
                let mut d = with_image(|s| s.id = Some(Arc::from("same")));
                d.push(d.images()[0].clone());
                d
            }),
        ];
        let mut bounded = float();
        bounded.bounds = SampleRange::new(0.0, 1.0);
        assert!(
            !options(Conformance::Strict)
                .plan(&Document::from(bounded))
                .is_refused()
        );
        for (row, document) in rows {
            let plan = || options(Conformance::Strict).plan(&document);
            assert!(
                effects(&plan()).contains(&(Effect::Refused, Some(Cause::Conformance))),
                "{row}: {}",
                plan().report()
            );
            let (sink, log) = Recording::new();
            let errors = [
                plan().sequential(sink.clone()).map(drop),
                plan().seekable(sink).map(drop),
            ];
            for error in errors {
                let error = error.expect_err(row);
                assert_eq!(common::kind(&error), "Unsupported", "{row}: {error}");
                assert_eq!(
                    error.decline_class(),
                    Some(DeclineClass::Unsupported),
                    "{row}"
                );
            }
            assert!(log.borrow().calls.is_empty(), "{row}: the sink saw a call");
            assert!(log.borrow().bytes.is_empty(), "{row}");
        }
    }
}
