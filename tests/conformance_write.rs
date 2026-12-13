//! The rules `WriteOptions::conformance` moves on a FITS target, each under both values: the
//! `Strict` finding (`NotWritten`, `Conformance`, worded with the section that forbids the item
//! and the setting that writes it) and the `Lenient` one (written as given, `NonConforming`,
//! worded with the reader behaviour that reads it back). One row per rule of § Conformance, in
//! the order of its table, and the rules no setting moves beside them, which give the same
//! finding under both values.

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
