//! The XISF half of the write plan, decision by decision: the notes of step 4a and the generated
//! `Metadata` properties, the rule tiers every keyword and property passes through, the image
//! attributes, the block settings as they fall on each image, and the sizes and reader limits
//! of step 6. Each test is about one decision and names it; the rules `Conformance` moves are
//! graded under both values.
//!
//! Every input is built through the public constructors, or, where the decision is about what
//! a reader reported, read from a unit built byte by byte with `tests/common/xisf.rs`. Most
//! tests grade what the plan decides, which reads no sample; the `written` module and the
//! copies of `same_format` write the unit and grade the decision on its header, each header
//! also parsed by `roxmltree` (`tests/common/xml.rs`).

#![cfg(all(feature = "write", feature = "xisf"))]

mod common;

use std::sync::Arc;

use Conformance::{Lenient, Strict};
use astroframe::{
    BlockBytes, BlockDimensions, BlockLocation, ByteOrder, Cause, Cfa, Checksum, Codec, ColorSpace,
    Compression, Conformance, DisplayChannels, DisplayFunction, Document, Effect, Finding, Format,
    ImageSpec, ImageType, Keyword, Limits, Orientation, PixelStorage, Property, PropertyType,
    Resolution, ResolutionUnit, SampleFormat, SampleRange, Subblocks, Subject, WriteOptions,
    WritePlan,
};

const BOTH: [Conformance; 2] = [Strict, Lenient];

/// What the rows name of a finding.
type Shape = (Effect, Option<Cause>);

const NOTE_WO: Shape = (Effect::Note, Some(Cause::WriterOwned));
const NOTE_TF: Shape = (Effect::Note, Some(Cause::TargetFormat));
const NOTE_RL: Shape = (Effect::Note, Some(Cause::ReaderLimits));
const LOST_WO: Shape = (Effect::NotWritten, Some(Cause::WriterOwned));
const LOST_TF: Shape = (Effect::NotWritten, Some(Cause::TargetFormat));
const LOST_CONF: Shape = (Effect::NotWritten, Some(Cause::Conformance));
const LOST_INVALID: Shape = (Effect::NotWritten, Some(Cause::Invalid));
#[cfg_attr(not(feature = "read"), allow(dead_code))]
const LOST_VU: Shape = (Effect::NotWritten, Some(Cause::ValueUnavailable));
const NONCONF: Shape = (Effect::NonConforming, Some(Cause::Conformance));
const ALTERED_TF: Shape = (Effect::Altered, Some(Cause::TargetFormat));
const REFUSED_CONF: Shape = (Effect::Refused, Some(Cause::Conformance));
const REFUSED_TF: Shape = (Effect::Refused, Some(Cause::TargetFormat));
const REFUSED_RL: Shape = (Effect::Refused, Some(Cause::ReaderLimits));

fn xisf(conformance: Conformance) -> WriteOptions {
    WriteOptions::new(Format::Xisf).with_conformance(conformance)
}

/// A one-channel `UInt8` image: nothing about its samples raises a finding.
fn u8_image() -> ImageSpec {
    ImageSpec::new(4, 3, 1, SampleFormat::U8).expect("sizes")
}

fn image(format: SampleFormat, width: u32, height: u32, channels: u32) -> ImageSpec {
    ImageSpec::new(width, height, channels, format).expect("sizes")
}

/// The plan, after checking what every plan keeps: at most one difference finding per item,
/// and at most one `NonConforming` finding, directly after it; none under `Strict`.
fn plan(options: &WriteOptions, document: &Document) -> WritePlan {
    let plan = options.plan(document);
    let findings = plan.report().findings();
    for (at, finding) in findings.iter().enumerate() {
        if finding.position().is_none() {
            continue;
        }
        let same = |other: &Finding| {
            other.image() == finding.image()
                && other.position() == finding.position()
                && other.effect() != Effect::Note
                && format!("{:?}", other.subject()) == format!("{:?}", finding.subject())
        };
        if finding.effect() == Effect::Note {
            continue;
        }
        let count = findings.iter().filter(|f| same(f)).count();
        if finding.effect() == Effect::NonConforming {
            assert!(
                count == 1 || (at > 0 && same(&findings[at - 1]) && count == 2),
                "a NonConforming finding follows its item's difference finding: {}",
                plan.report()
            );
        } else {
            assert!(
                count <= 2,
                "one difference finding per item: {}",
                plan.report()
            );
        }
    }
    if options.conformance == Strict {
        assert!(findings.iter().all(|f| f.effect() != Effect::NonConforming));
    }
    plan
}

/// A digest where the build can compute one: without the `checksum` feature a stated one is
/// refused at step 2b, which is not what these tests are about.
const DIGEST: Option<Checksum> = if cfg!(feature = "checksum") {
    Some(Checksum::Sha256)
} else {
    None
};

fn digest(options: WriteOptions) -> WriteOptions {
    match DIGEST {
        Some(checksum) => options.with_checksum(checksum),
        None => options,
    }
}

/// The findings whose subject passes `test`, as shapes.
fn about(plan: &WritePlan, test: impl Fn(&Finding) -> bool) -> Vec<Shape> {
    plan.report()
        .findings()
        .iter()
        .filter(|f| test(f))
        .map(|f| (f.effect(), f.cause()))
        .collect()
}

/// The findings on the keyword or property at `position` of the list `image` selects.
fn on(plan: &WritePlan, image: Option<usize>, position: usize) -> Vec<Shape> {
    about(plan, |f| {
        matches!(f.subject(), Subject::Keyword(_) | Subject::Property(_))
            && f.image() == image
            && f.position() == Some(position)
    })
}

fn attribute(plan: &WritePlan, name: &str) -> Vec<Shape> {
    about(plan, |f| f.subject() == Subject::Attribute(name))
}

fn setting(plan: &WritePlan, name: &str) -> Vec<Shape> {
    about(plan, |f| f.subject() == Subject::Setting(name))
}

/// The document notes, less the generated-property ones.
fn document_findings(plan: &WritePlan) -> Vec<(Shape, String)> {
    plan.report()
        .findings()
        .iter()
        .filter(|f| f.subject() == Subject::Document)
        .filter(|f| !f.detail().starts_with("the writer generates"))
        .map(|f| ((f.effect(), f.cause()), f.detail().to_owned()))
        .collect()
}

fn generated_notes(plan: &WritePlan) -> Vec<String> {
    plan.report()
        .findings()
        .iter()
        .filter(|f| {
            f.subject() == Subject::Document && f.detail().starts_with("the writer generates")
        })
        .inspect(|f| assert_eq!((f.effect(), f.cause()), NOTE_WO))
        .map(|f| f.detail().split('`').nth(1).expect("an id").to_owned())
        .collect()
}

/// The findings on one image keyword of a one-image `UInt8` document.
fn keyword(conformance: Conformance, keyword: Keyword) -> Vec<Shape> {
    let mut spec = u8_image();
    spec.keywords_mut().push(keyword);
    on(&plan(&xisf(conformance), &Document::from(spec)), Some(0), 0)
}

/// The findings on one image property of a one-image `UInt8` document.
fn property(conformance: Conformance, property: Property) -> Vec<Shape> {
    let mut spec = u8_image();
    spec.properties_mut().push(property);
    on(&plan(&xisf(conformance), &Document::from(spec)), Some(0), 0)
}

/// The default limits, with what `set` changes.
fn limits(set: impl FnOnce(&mut Limits)) -> Limits {
    let mut limits = Limits::default();
    set(&mut limits);
    limits
}

fn class(plan: WritePlan) -> &'static str {
    assert!(plan.is_refused());
    common::kind(&plan.require_lossless().expect_err("refused"))
}

fn lit(name: &str, text: &str) -> Keyword {
    Keyword::literal(name, text)
}

fn text(id: &str, ty: PropertyType, value: &str) -> Property {
    Property::new(id, ty, value)
}

fn bytes(id: &str, ty: PropertyType, data: &[u8], dimensions: BlockDimensions) -> Property {
    Property::block(
        id,
        ty,
        BlockBytes::new(data.to_vec(), dimensions, ByteOrder::Little),
    )
}

fn vector(length: u64) -> BlockDimensions {
    BlockDimensions::Vector { length }
}

/// The figure a `ReaderLimits` note or refusal quotes: the number after `reaches`.
fn reached(detail: &str) -> u64 {
    let rest = detail.split("reaches ").nth(1).expect("a figure");
    rest.split(|c: char| !c.is_ascii_digit())
        .next()
        .and_then(|n| n.parse().ok())
        .expect("a number")
}

// ------------------------------------------------------------------ step 4a and Metadata

/// Step 4a on an XISF target: after the left-out note, in order, the document keywords written
/// under every image, a keyword with no comment, properties at both scopes, then each
/// generated property with no counterpart, in the order of the `Metadata` table. Each is one
/// `Note`, on the document, however many items make it.
#[test]
fn step_4a_notes_come_once_each_in_order() {
    let mut spec = u8_image();
    spec.keywords_mut().push(lit("EXPTIME", "1.0"));
    spec.keywords_mut().push(lit("GAIN", "2"));
    spec.properties_mut()
        .push(text("Instrument:Camera:Name", PropertyType::String, "C"));
    let mut document = Document::from(spec);
    document
        .keywords_mut()
        .push(Keyword::string("OBSERVER", "O").with_comment("who"));
    document
        .properties_mut()
        .push(text("XISF:Title", PropertyType::String, "T"));
    for conformance in BOTH {
        let plan = plan(
            &digest(xisf(conformance))
                .with_creator_os("Linux")
                .with_compression(Compression::new(Codec::Zlib).with_shuffle(true))
                .with_block_alignment(4096)
                .with_max_inline_block_bytes(16),
            &document,
        );
        let notes = document_findings(&plan);
        assert_eq!(notes.len(), 3, "{}", plan.report());
        assert!(notes.iter().all(|(shape, _)| *shape == NOTE_TF));
        assert!(notes[0].1.contains("under every image"), "{}", notes[0].1);
        assert!(notes[1].1.contains("comment"), "{}", notes[1].1);
        assert!(notes[2].1.contains("merged"), "{}", notes[2].1);
        let mut generated = vec![
            "XISF:CreationTime",
            "XISF:CreatorApplication",
            "XISF:CreatorModule",
            "XISF:CreatorOS",
            "XISF:CompressionCodecs",
            "XISF:CompressionLevel",
            "XISF:ChecksumAlgorithms",
            "XISF:BlockAlignmentSize",
            "XISF:MaxInlineBlockSize",
        ];
        generated.retain(|id| DIGEST.is_some() || *id != "XISF:ChecksumAlgorithms");
        assert_eq!(generated_notes(&plan), generated);
        // The notes follow step 2 and precede the document keywords' own findings.
        let findings = plan.report().findings();
        let last_note = findings
            .iter()
            .rposition(|f| f.subject() == Subject::Document && f.effect() == Effect::Note)
            .expect("notes");
        assert!(findings[..last_note].iter().all(|f| f.position().is_none()));
        assert!(plan.is_lossless(), "{}", plan.report());
    }
    // None of the three where nothing makes it; and no creator setting is needed.
    let bare = plan(&xisf(Strict), &Document::from(u8_image()));
    assert!(bare.is_lossless(), "{}", bare.report());
    assert!(document_findings(&bare).is_empty(), "{}", bare.report());
    assert_eq!(
        generated_notes(&bare),
        [
            "XISF:CreationTime",
            "XISF:CreatorApplication",
            "XISF:CreatorModule"
        ]
    );
}

/// `XISF:CompressionLevel` is written only for a codec with levels, `XISF:BlockAlignmentSize`
/// and `XISF:MaxInlineBlockSize` only when the unit attaches blocks.
#[test]
fn generated_properties_are_written_when_their_table_says() {
    let document = Document::from(u8_image());
    let lz4 = plan(
        &xisf(Strict)
            .with_compression(Compression::new(Codec::Lz4))
            .with_location(BlockLocation::EmbeddedBase64)
            .with_block_alignment(16)
            .with_max_inline_block_bytes(16),
        &document,
    );
    assert_eq!(
        generated_notes(&lz4),
        [
            "XISF:CreationTime",
            "XISF:CreatorApplication",
            "XISF:CreatorModule",
            "XISF:CompressionCodecs"
        ]
    );
    let aligned_by_one = plan(&xisf(Strict).with_block_alignment(1), &document);
    assert_eq!(generated_notes(&aligned_by_one).len(), 3);
}

/// A copy of any of the ten generated identifiers in `Document::properties` is a `Note`,
/// `WriterOwned`, and is not a loss; the generated property it stands for then has no note of
/// its own. On an image it is any other property, written as stated.
#[test]
fn a_copy_of_a_generated_property_is_a_note() {
    let ids = [
        (
            "XISF:CreationTime",
            PropertyType::TimePoint,
            "2020-01-01T00:00:00Z",
        ),
        (
            "XISF:CreatorApplication",
            PropertyType::String,
            "PixInsight 1.8",
        ),
        ("XISF:CreatorModule", PropertyType::String, "X"),
        ("XISF:CreatorOS", PropertyType::String, "Linux"),
        ("XISF:CompressionCodecs", PropertyType::String, "zlib"),
        ("XISF:CompressionLevel", PropertyType::Int32, "12"),
        ("XISF:ChecksumAlgorithms", PropertyType::String, "sha-1"),
        ("XISF:BlockAlignmentSize", PropertyType::UInt16, "4096"),
        ("XISF:MaxInlineBlockSize", PropertyType::UInt16, "3072"),
        ("XISF:OutputHints", PropertyType::String, "x"),
    ];
    let mut document = Document::from(u8_image());
    for (id, ty, value) in ids.clone() {
        document.properties_mut().push(text(id, ty, value));
    }
    for conformance in BOTH {
        let plan = plan(&xisf(conformance), &document);
        for (at, (id, _, _)) in ids.iter().enumerate() {
            assert_eq!(on(&plan, None, at), [NOTE_WO], "{id}");
        }
        assert!(generated_notes(&plan).is_empty(), "{}", plan.report());
        assert!(plan.is_lossless(), "{}", plan.report());
    }
    let mut spec = u8_image();
    spec.properties_mut().push(text(
        "XISF:CreationTime",
        PropertyType::TimePoint,
        "2020-01-01T00:00:00Z",
    ));
    let plan = plan(&xisf(Strict), &Document::from(spec));
    assert!(on(&plan, Some(0), 0).is_empty(), "{}", plan.report());
    // The source's time is not moved to `XISF:OriginalCreationTime`: nothing names it.
    assert!(
        !plan.report().to_string().contains("OriginalCreationTime"),
        "{}",
        plan.report()
    );
}

// ------------------------------------------------------------------ keywords

/// Every row of the XISF keyword table of § Conformance: `Strict` leaves the item out,
/// `Conformance`; `Lenient` writes it, `NonConforming`.
#[test]
fn keyword_rules_the_setting_moves() {
    let cases = [
        ("a lower-case name", lit("exptime", "1")),
        ("a long name", lit("EXPOSURETIME", "1")),
        ("a name with a blank", lit("EXP TIME", "1")),
        ("a zero-led counter", lit("NAXIS01", "2")),
        ("a zero counter", lit("NAXIS0", "2")),
        ("a zero-led PTYPE", lit("PTYPE01", "2")),
        ("a zero-led PV index", lit("PV1_01", "2")),
        ("blank-named commentary", Keyword::commentary("", "text")),
        ("é in a value", Keyword::string("OBJECT", "é")),
        ("a tab in a value", Keyword::string("OBJECT", "a\tb")),
        ("é in a name", lit("ÉTÉ", "1")),
        ("é in commentary", Keyword::commentary("HISTORY", "é")),
        ("a lower-case exponent", lit("EXPTIME", "1.0e-5")),
        ("an unquoted date", lit("DATE-OBS", "2026-01-01")),
        ("a valued COMMENT", lit("COMMENT", "5")),
        (
            "a null string under HISTORY",
            Keyword::string("HISTORY", ""),
        ),
        ("a valued HISTORY string", Keyword::string("HISTORY", "x")),
        (
            "commentary named CONTINUE",
            Keyword::commentary("CONTINUE", "x"),
        ),
    ];
    for (case, k) in cases {
        assert_eq!(keyword(Strict, k.clone()), [LOST_CONF], "{case}");
        assert_eq!(keyword(Lenient, k), [NONCONF], "{case}");
    }
    // `PV1_0` is not zero-led: the parameter index of `PVi_m` runs from 0.
    assert!(keyword(Strict, lit("PV1_0", "1")).is_empty());
}

/// A character outside 0x20 to 0x7E in the comment of a valued keyword leaves out the comment
/// alone under `Strict`, and the keyword is written; `Lenient` writes it, `NonConforming`.
#[test]
fn a_comment_outside_the_fits_set_is_a_part() {
    let k = Keyword::string("OBJECT", "M31").with_comment("Andromède");
    let mut spec = u8_image();
    spec.keywords_mut().push(k.clone());
    let strict = plan(&xisf(Strict), &Document::from(spec));
    assert_eq!(on(&strict, Some(0), 0), [LOST_CONF]);
    let finding = strict
        .report()
        .findings()
        .iter()
        .find(|f| f.position() == Some(0))
        .expect("a finding");
    assert!(finding.detail().contains("comment"), "{}", finding.detail());
    assert_eq!(keyword(Lenient, k), [NONCONF]);
}

/// The rules no setting moves: a character outside XML `Char`, a name the reader folds into
/// another, a value the reader reads as a string. `NotWritten`, `TargetFormat`, both values.
#[test]
fn keyword_rules_the_setting_does_not_move() {
    let cases = [
        (
            "a control character in a value",
            Keyword::string("OBJECT", "a\u{1}b"),
        ),
        ("U+FFFE in a value", Keyword::string("OBJECT", "a\u{FFFE}")),
        ("a control character in a name", lit("OB\u{1}", "1")),
        (
            "a control character in commentary",
            Keyword::commentary("HISTORY", "\u{1}"),
        ),
        ("a HIERARCH name with words", lit("HIERARCH ESO DET", "1")),
        ("a HIERARCH name with a tab", lit("HIERARCH\tA", "1")),
        (
            "HIERARCH with a value that names a keyword",
            lit("HIERARCH", "A B = 1"),
        ),
        (
            "a non-string value read as a string",
            lit("OBJECT", "'M31' junk"),
        ),
        (
            "a non-string value of a quoted string",
            lit("OBJECT", "  'M31'"),
        ),
    ];
    for conformance in BOTH {
        for (case, k) in cases.clone() {
            assert_eq!(keyword(conformance, k), [LOST_TF], "{case}");
        }
        // A quote before the `=` makes it a value: `HIERARCH = 'x=y'` names nothing.
        assert!(keyword(conformance, Keyword::string("HIERARCH", "x=y")).is_empty());
        // A comment outside Char is the comment alone.
        let comment = Keyword::string("OBJECT", "M31").with_comment("a\u{1}");
        assert_eq!(keyword(conformance, comment), [LOST_TF]);
    }
}

/// Written, and a reread differs: commentary under another name, a blank `Other` value under a
/// commentary name, blanks the reader trims. `Altered`, `TargetFormat`, both values.
#[test]
fn keywords_a_reread_reports_otherwise() {
    let cases = [
        (
            "commentary under another name",
            Keyword::commentary("NOTE", "x"),
        ),
        ("COMMENT of kind Other, empty", lit("COMMENT", "")),
        ("HISTORY of kind Other, blank", lit("HISTORY", "   ")),
        ("blanks around a name", lit(" EXPTIME ", "1")),
        ("a tab after a name", lit("EXPTIME\t", "1")),
        ("blanks around a value", lit("EXPTIME", " 1 ")),
        (
            "a trailing blank in a string",
            Keyword::string("OBJECT", "M31 "),
        ),
    ];
    for conformance in BOTH {
        for (case, k) in cases.clone() {
            let found = keyword(conformance, k);
            // A tab is also outside 0x20 to 0x7E.
            if case == "a tab after a name" {
                let want: &[Shape] = match conformance {
                    Strict => &[LOST_CONF],
                    _ => &[ALTERED_TF, NONCONF],
                };
                assert_eq!(found, want, "{case}");
            } else {
                assert_eq!(found, [ALTERED_TF], "{case} {conformance:?}");
            }
        }
        // Leading blanks in a string and outer blanks in a comment are what the reader keeps.
        assert!(keyword(conformance, Keyword::string("OBJECT", " M31")).is_empty());
        let comment = Keyword::string("OBJECT", "M31").with_comment("  spaced  ");
        assert!(keyword(conformance, comment).is_empty());
    }
    // The empty name with a blank value: the name is a row of § Conformance as well.
    assert_eq!(keyword(Strict, lit("", "")), [LOST_CONF]);
    assert_eq!(keyword(Lenient, lit("", "")), [ALTERED_TF, NONCONF]);
    // A trailing blank and a character outside the FITS set: the difference, then the rule.
    assert_eq!(
        keyword(Lenient, Keyword::string("OBJECT", "é ")),
        [ALTERED_TF, NONCONF]
    );
}

/// A valued `CONTINUE` would append to the string before it: `NotWritten`, `WriterOwned`, at
/// either scope and under both values.
#[test]
fn a_valued_continue_is_writer_owned() {
    for conformance in BOTH {
        assert_eq!(
            keyword(conformance, Keyword::string("CONTINUE", "x")),
            [LOST_WO]
        );
        let mut document = Document::from(u8_image());
        document
            .keywords_mut()
            .push(Keyword::string("CONTINUE", "x"));
        assert_eq!(on(&plan(&xisf(conformance), &document), None, 0), [LOST_WO]);
    }
}

/// What XISF §11.6 does not hold a `FITSKeyword` to: the type a reserved keyword's definition
/// gives, an HDU kind, a position, the length of a record. A structural copy at image scope,
/// `END`, and a long `HISTORY` line are text, with no finding.
#[test]
fn keywords_xisf_holds_to_fits_only_for_name_charset_and_grammar() {
    let long_history = "x".repeat(200);
    let long_string = "y".repeat(100);
    let cases = [
        lit("OBJECT", "42"),
        Keyword::string("DATAMAX", "n/a"),
        lit("BITPIX", "16"),
        lit("NAXIS", "2"),
        lit("NAXIS1", "4"),
        Keyword::string("XTENSION", "IMAGE"),
        lit("END", ""),
        lit("BSCALE", "2"),
        Keyword::commentary("HISTORY", &long_history),
        Keyword::string("OBJECT", &long_string).with_comment(&long_string),
    ];
    for conformance in BOTH {
        for k in cases.clone() {
            assert!(keyword(conformance, k.clone()).is_empty(), "{k:?}");
        }
    }
    // A document `END` is text too: it does not land in tier 1.
    let mut document = Document::from(u8_image());
    document.keywords_mut().push(lit("END", ""));
    assert!(on(&plan(&xisf(Strict), &document), None, 0).is_empty());
}

/// Blank-named commentary is written as an empty name and an empty value, which rereads as
/// commentary: never `NotWritten`, `TargetFormat`.
#[test]
fn blank_named_commentary_is_a_conformance_rule_only() {
    let k = Keyword::commentary("", "a note");
    assert_eq!(keyword(Strict, k.clone()), [LOST_CONF]);
    assert_eq!(keyword(Lenient, k), [NONCONF]);
}

/// Beside flipped samples, `BSCALE` and `BZERO` that agree with the image's scaling are
/// `Note`, `WriterOwned`; one that disagrees, and any `BLANK`, is `NotWritten`, `WriterOwned`.
/// Beside unflipped samples the three are text.
#[test]
fn scaling_cards_beside_flipped_samples_are_writer_owned() {
    let cards = [
        (lit("BSCALE", "1.0"), NOTE_WO),
        (lit("BZERO", "32768"), NOTE_WO),
        (lit("BSCALE", "2"), LOST_WO),
        (lit("BZERO", "0"), LOST_WO),
        (lit("BLANK", "-32768"), LOST_WO),
    ];
    let signed = image(SampleFormat::I16, 2, 2, 1)
        .with_fits_scaling(1.0, 32_768.0)
        .expect("finite");
    for conformance in BOTH {
        let mut spec = signed.clone();
        spec.keywords_mut()
            .extend(cards.iter().map(|(k, _)| k.clone()));
        let plan = plan(&xisf(conformance), &Document::from(spec));
        assert!(plan.report().images()[0].unsigned_offset());
        for (at, (k, want)) in cards.iter().enumerate() {
            assert_eq!(on(&plan, Some(0), at), [*want], "{k:?}");
        }
        assert!(!plan.is_refused());
        let mut plain = image(SampleFormat::U16, 2, 2, 1);
        plain
            .keywords_mut()
            .extend(cards.iter().map(|(k, _)| k.clone()));
        let plan = self::plan(&xisf(conformance), &Document::from(plain));
        for at in 0..cards.len() {
            assert!(on(&plan, Some(0), at).is_empty());
        }
    }
}

/// A document keyword under a name the FITS writer owns is not written under any image: a
/// `Note` where a data-less primary would accept it, `NotWritten` where it would not, both
/// `WriterOwned`. The rule reads the name and the scope alone: an image's own copies are text.
/// `CHECKSUM` and `DATASUM` describe the source's bytes: a `Note`, at either scope.
#[test]
fn document_keywords_under_fits_owned_names() {
    let cases = [
        (lit("SIMPLE", "T"), NOTE_WO),
        (lit("BITPIX", "8"), NOTE_WO),
        (lit("BITPIX", "-32"), NOTE_WO),
        (lit("NAXIS", "0"), NOTE_WO),
        (lit("EXTEND", "T"), NOTE_WO),
        (lit("BSCALE", "1"), NOTE_WO),
        (lit("NAXIS", "2"), LOST_WO),
        (lit("BITPIX", "7"), LOST_WO),
        (lit("EXTEND", "F"), LOST_WO),
        (lit("NAXIS1", "4"), LOST_WO),
        (lit(" BITPIX", "8"), NOTE_WO),
        (Keyword::string("CHECKSUM", "abc"), NOTE_WO),
        (Keyword::string("DATASUM", "0"), NOTE_WO),
    ];
    let mut document = Document::from(u8_image());
    document
        .keywords_mut()
        .extend(cases.iter().map(|(k, _)| k.clone()));
    for conformance in BOTH {
        let plan = plan(&xisf(conformance), &document);
        for (at, (k, want)) in cases.iter().enumerate() {
            assert_eq!(on(&plan, None, at), [*want], "{k:?}");
        }
        // The commonest multi-extension source: a data-less primary's cards, adopted by
        // `push_header`, are all notes, and the copy is lossless.
        let mut dataless = Document::from(u8_image());
        dataless.keywords_mut().extend([
            lit("SIMPLE", "T"),
            lit("BITPIX", "8"),
            lit("NAXIS", "0"),
            lit("EXTEND", "T"),
            Keyword::string("TELESCOP", "T"),
        ]);
        let plan = self::plan(&xisf(conformance), &dataless);
        assert!(plan.is_lossless(), "{}", plan.report());
        assert!(on(&plan, None, 4).is_empty());
    }
    assert_eq!(
        keyword(Strict, Keyword::string("CHECKSUM", "abc")),
        [NOTE_WO]
    );
}

// ------------------------------------------------------------------ properties

/// Every row of the XISF property table of § Conformance, by value text and type.
#[test]
fn property_rules_the_setting_moves() {
    use PropertyType as P;
    let rows = [
        ("an identifier outside §8.4.1", text("1bad", P::String, "x")),
        ("an empty segment", text("A::B", P::String, "x")),
        (
            "a §11.5.3 identifier of another type",
            text("Observation:Object:RA", P::String, "10"),
        ),
        (
            "a solution member of another type",
            text("AstrometricSolution:Catalog", P::Int32, "1"),
        ),
        (
            "a distortion member of another type",
            text(
                "AstrometricSolution:DistortionModel:ImageToProjection:Order",
                P::String,
                "3",
            ),
        ),
        (
            "a §11.4.2 identifier of another type",
            text("XISF:Title", P::Int32, "1"),
        ),
        ("Int32 text that is no integer", text("A", P::Int32, "abc")),
        ("Int8 past its range", text("A", P::Int8, "128")),
        ("UInt8 under a minus", text("A", P::UInt8, "-1")),
        ("a sign before a radix prefix", text("A", P::Int32, "-0x1")),
        ("Boolean 1", text("A", P::Boolean, "1")),
        ("a float the grammar rejects", text("A", P::Float64, "1.")),
        ("INF in upper case", text("A", P::Float32, "INF")),
        (
            "a complex pair with a semicolon",
            text("A", P::Complex64, "(1;2)"),
        ),
        ("a vector with text", text("A", P::F64Vector, "1 2")),
        ("a matrix with text", text("A", P::I8Matrix, "1")),
        (
            "a type the specification does not define",
            text("A", P::Other(Arc::from("Weird")), "x"),
        ),
        (
            "bytes under a scalar",
            bytes("A", P::Int32, &[1, 2, 3, 4], BlockDimensions::Unspecified),
        ),
        (
            "bytes under a complex type",
            bytes("A", P::Complex64, &[0; 16], BlockDimensions::Unspecified),
        ),
        (
            "bytes under TimePoint",
            bytes("A", P::TimePoint, b"2020", BlockDimensions::Unspecified),
        ),
        (
            "a String block not UTF-8",
            bytes("A", P::String, &[0xff, 0xfe], BlockDimensions::Unspecified),
        ),
        (
            "a String block with 0x00",
            bytes("A", P::String, b"a\0", BlockDimensions::Unspecified),
        ),
        (
            "a zero-length String block",
            bytes("A", P::String, &[], BlockDimensions::Unspecified),
        ),
        (
            "bytes under an undefined type",
            bytes("A", P::Other(Arc::from("Weird")), &[1, 2, 3], vector(3)),
        ),
    ];
    for (case, p) in rows {
        assert_eq!(property(Strict, p.clone()), [LOST_CONF], "{case}");
        assert_eq!(property(Lenient, p), [NONCONF], "{case}");
    }
}

/// A §11.5.3 identifier under another type is lost under `Strict` with a finding that names
/// the setting that writes it.
#[test]
fn a_property_lost_to_strict_names_lenient() {
    let mut spec = u8_image();
    spec.properties_mut()
        .push(text("Observation:Object:RA", PropertyType::String, "10"));
    let plan = plan(&xisf(Strict), &Document::from(spec));
    let finding = &plan.report().findings()[plan
        .report()
        .findings()
        .iter()
        .position(|f| f.position() == Some(0))
        .expect("a finding")];
    assert_eq!((finding.effect(), finding.cause()), LOST_CONF);
    assert!(finding.detail().contains("§11.5.3"), "{}", finding.detail());
    assert!(
        finding.detail().contains("`Conformance::Lenient`"),
        "{}",
        finding.detail()
    );
}

/// What `Strict` accepts as scalar and complex text, by the table of § Writing XISF →
/// Properties; `TimePoint` and `format` are never checked.
#[test]
fn property_text_strict_accepts() {
    use PropertyType as P;
    let rows = [
        (P::Boolean, "true"),
        (P::Boolean, "false"),
        (P::Int8, "-128"),
        (P::Int8, "127"),
        (P::UInt8, "255"),
        (P::UInt8, "-0"),
        (P::Int32, "0x80E950AB"),
        (P::UInt16, "0b1111111111111111"),
        (P::Int128, "-170141183460469231731687303715884105728"),
        (P::UInt128, "0xffffffffffffffffffffffffffffffff"),
        (P::Float32, "1e300"),
        (P::Float64, "NaN"),
        (P::Float64, "-Inf"),
        (P::Float128, ".5"),
        (P::Complex32, "(1,-2.5)"),
        (P::Complex128, "(NaN,+Inf)"),
        (P::TimePoint, "not a time"),
        (P::String, "anything at all"),
    ];
    for (ty, value) in rows {
        let p = text("A", ty.clone(), value).with_format("%%garbage");
        assert!(property(Strict, p).is_empty(), "{ty:?} {value}");
    }
    // A defined name carried as `Other` is judged as the type it names.
    let alternate = text("A", P::Other(Arc::from("Byte")), "5");
    assert!(property(Strict, alternate).is_empty());
    let canonical = text("A", P::Other(Arc::from("Int32")), "abc");
    assert_eq!(property(Strict, canonical), [LOST_CONF]);
    // A String text value in either carrier, and its §11.5.3 type.
    assert!(property(Strict, text("Observation:Object:RA", P::Float64, "10.68")).is_empty());
    assert!(property(Strict, text("Instrument:Camera:ISOSpeed", P::Int32, "800")).is_empty());
}

/// A repeated identifier on one object: the first is kept, each later one is the finding.
#[test]
fn a_repeated_property_identifier() {
    let mut spec = u8_image();
    for value in ["a", "b", "c"] {
        spec.properties_mut()
            .push(text("Observation:Object:Name", PropertyType::String, value));
    }
    let document = Document::from(spec);
    let strict = plan(&xisf(Strict), &document);
    assert!(on(&strict, Some(0), 0).is_empty());
    assert_eq!(on(&strict, Some(0), 1), [LOST_CONF]);
    assert_eq!(on(&strict, Some(0), 2), [LOST_CONF]);
    let lenient = plan(&xisf(Lenient), &document);
    assert_eq!(on(&lenient, Some(0), 1), [NONCONF]);
    // The same identifier on two objects is no repeat.
    let mut two = Document::from(u8_image());
    two.push(u8_image());
    for i in 0..2 {
        two.images_mut()[i].properties_mut().push(text(
            "Observation:Object:Name",
            PropertyType::String,
            "x",
        ));
    }
    let plan = plan(&xisf(Strict), &two);
    assert!(on(&plan, Some(1), 0).is_empty());
}

/// `Metadata` properties: outside `XISF:` and a §11.4.2 identifier of another type by
/// § Conformance; an `XISF:` identifier the specification does not define, and any `XISF:`
/// identifier on an image, written as stated.
#[test]
fn document_properties_and_the_xisf_namespace() {
    let mut document = Document::from(u8_image());
    document.properties_mut().extend([
        text("Observation:Object:Name", PropertyType::String, "M31"),
        text("XISF:Title", PropertyType::Int32, "1"),
        text("XISF:FutureThing", PropertyType::Float64, "1"),
        text("XISF:Title", PropertyType::String, "T"),
    ]);
    document.images_mut()[0].properties_mut().push(text(
        "XISF:Description",
        PropertyType::String,
        "d",
    ));
    let strict = plan(&xisf(Strict), &document);
    assert_eq!(on(&strict, None, 0), [LOST_CONF]);
    assert_eq!(on(&strict, None, 1), [LOST_CONF]);
    assert!(on(&strict, None, 2).is_empty());
    // A repeat of the identifier the second one was stated under.
    assert_eq!(on(&strict, None, 3), [LOST_CONF]);
    assert!(on(&strict, Some(0), 0).is_empty());
    let lenient = plan(&xisf(Lenient), &document);
    assert_eq!(on(&lenient, None, 0), [NONCONF]);
    assert_eq!(on(&lenient, None, 1), [NONCONF]);
}

/// Raw bytes that contradict their type and dimensions are `NotWritten`, `Invalid`, under both
/// values, and the plan is not refused for them.
#[test]
fn raw_bytes_that_contradict_their_dimensions_are_invalid() {
    use PropertyType as P;
    let rows = [
        (
            "a length that is not dimensions × item size",
            bytes("A", P::F64Vector, &[0; 12], vector(2)),
        ),
        (
            "a matrix kind under a vector type",
            bytes(
                "A",
                P::F64Vector,
                &[0; 16],
                BlockDimensions::Matrix {
                    rows: 1,
                    columns: 2,
                },
            ),
        ),
        (
            "no dimensions under a vector type",
            bytes("A", P::UI8Vector, &[0; 2], BlockDimensions::Unspecified),
        ),
        (
            "a matrix that is not rows × columns × item",
            bytes(
                "A",
                P::I16Matrix,
                &[0; 6],
                BlockDimensions::Matrix {
                    rows: 2,
                    columns: 2,
                },
            ),
        ),
        (
            "a vector kind under String",
            bytes("A", P::String, b"ab", vector(2)),
        ),
        (
            "a vector kind under a scalar",
            bytes("A", P::Int32, &[0; 4], vector(1)),
        ),
    ];
    for conformance in BOTH {
        for (case, p) in rows.clone() {
            let mut spec = u8_image();
            spec.properties_mut().push(p);
            let plan = plan(&xisf(conformance), &Document::from(spec));
            assert_eq!(on(&plan, Some(0), 0), [LOST_INVALID], "{case}");
            assert!(!plan.is_refused(), "{case}");
        }
        // What the table writes as a block, with no finding.
        let fine = [
            bytes("A", P::F64Vector, &[0; 16], vector(2)),
            bytes(
                "A",
                P::C64Matrix,
                &[0; 64],
                BlockDimensions::Matrix {
                    rows: 2,
                    columns: 2,
                },
            ),
            bytes(
                "A",
                P::String,
                "Andromède".as_bytes(),
                BlockDimensions::Unspecified,
            ),
            bytes("A", P::F64Vector, &[], vector(0)),
        ];
        for p in fine {
            assert!(property(conformance, p.clone()).is_empty(), "{p:?}");
        }
    }
}

/// A zero-length block under a type that is not a vector or matrix is the empty inline block
/// under `Lenient`, wherever `location` would put a block: it is never header text the
/// threshold has to admit, and never an attachment.
#[test]
fn a_zero_length_scalar_block_is_never_attached() {
    let mut spec = u8_image();
    spec.properties_mut().push(bytes(
        "A",
        PropertyType::String,
        &[],
        BlockDimensions::Unspecified,
    ));
    let plan = plan(&xisf(Lenient), &Document::from(spec));
    assert_eq!(on(&plan, Some(0), 0), [NONCONF]);
    assert!(!plan.is_refused());
}

/// The members of an `AstrometricSolution:` namespace on an object where another member is not
/// written: one finding per object, `Subject::Properties`, covering every member with no
/// finding of its own; `NotWritten` under `Strict`, `NonConforming` under `Lenient`.
#[test]
fn an_astrometric_solution_is_written_whole_or_not_at_all() {
    let members = [
        text(
            "AstrometricSolution:ProjectionSystem",
            PropertyType::String,
            "TAN",
        ),
        text(
            "AstrometricSolution:Catalog",
            PropertyType::String,
            "a\u{1}",
        ),
        text("AstrometricSolution:Version", PropertyType::String, "1"),
        text("Observation:Object:Name", PropertyType::String, "M31"),
    ];
    for (conformance, want) in [(Strict, LOST_CONF), (Lenient, NONCONF)] {
        let mut spec = u8_image();
        spec.properties_mut().extend(members.clone());
        let plan = plan(&xisf(conformance), &Document::from(spec));
        assert_eq!(on(&plan, Some(0), 1), [LOST_TF]);
        assert!(on(&plan, Some(0), 0).is_empty());
        assert_eq!(
            about(&plan, |f| f.subject() == Subject::Properties),
            [want],
            "{}",
            plan.report()
        );
    }
    // A whole solution has no such finding, and a member written `NonConforming` is written.
    let mut whole = u8_image();
    whole.properties_mut().extend([
        members[0].clone(),
        text("AstrometricSolution:Catalog", PropertyType::Int32, "1"),
    ]);
    let lenient = plan(&xisf(Lenient), &Document::from(whole.clone()));
    assert!(about(&lenient, |f| f.subject() == Subject::Properties).is_empty());
    // Under `Strict` the mistyped member is left out, and the solution with it.
    let strict = plan(&xisf(Strict), &Document::from(whole));
    assert_eq!(
        about(&strict, |f| f.subject() == Subject::Properties),
        [LOST_CONF]
    );
}

/// Text outside XML `Char` in a property's identifier, type name, value or format leaves it
/// out; in its comment, the comment alone. `TargetFormat`, both values.
#[test]
fn property_text_outside_char() {
    use PropertyType as P;
    let rows = [
        text("A", P::String, "a\u{1}"),
        text("A\u{1}", P::String, "a"),
        text("A", P::Other(Arc::from("T\u{1}")), "a"),
        text("A", P::TimePoint, "a").with_format("\u{FFFF}"),
        text("A", P::String, "a").with_comment("\u{1}"),
    ];
    for conformance in BOTH {
        for p in rows.clone() {
            assert_eq!(property(conformance, p.clone()), [LOST_TF], "{p:?}");
        }
    }
}

// ------------------------------------------------------------------ attributes, 5.2 and 5.3

/// A float image with no `bounds` going to XISF: `Refused`, `Conformance`, on
/// `Attribute("bounds")`, class `Unsupported`, under `Strict`; `NonConforming` under
/// `Lenient`. Never `Samples`, and never a range the writer picks.
#[test]
fn a_float_image_with_no_bounds() {
    for format in [SampleFormat::F32, SampleFormat::F64] {
        let spec = image(format, 2, 2, 1);
        let strict = plan(&xisf(Strict), &Document::from(spec.clone()));
        assert_eq!(attribute(&strict, "bounds"), [REFUSED_CONF]);
        assert!(about(&strict, |f| f.subject() == Subject::Samples).is_empty());
        let refusal = strict
            .report()
            .findings()
            .iter()
            .find(|f| f.effect() == Effect::Refused)
            .expect("refused")
            .detail()
            .to_owned();
        assert!(refusal.contains("state a range"), "{refusal}");
        assert!(refusal.contains("`Conformance::Lenient`"), "{refusal}");
        assert_eq!(class(strict), "Unsupported");
        let lenient = plan(&xisf(Lenient), &Document::from(spec.clone()));
        assert_eq!(attribute(&lenient, "bounds"), [NONCONF]);
        assert!(!lenient.is_refused());
        assert!(lenient.is_lossless());
        assert_eq!(lenient.document().images()[0].bounds, None);
        let mut stated = spec;
        stated.bounds = SampleRange::new(0.0, 1.0);
        assert!(attribute(&plan(&xisf(Strict), &Document::from(stated)), "bounds").is_empty());
    }
    // An integer image needs none.
    let integer = plan(
        &xisf(Strict),
        &Document::from(image(SampleFormat::U16, 2, 2, 1)),
    );
    assert!(attribute(&integer, "bounds").is_empty());
}

/// Colour space: `CIELab` is `Refused`, `TargetFormat`; `RGB` on fewer than three channels is
/// by § Conformance, class `Unsupported`; none on several channels is one `Note`,
/// `TargetFormat`, and no colour space is inferred.
#[test]
fn colour_space() {
    let with = |space: Option<ColorSpace>, channels| {
        let mut spec = image(SampleFormat::U8, 2, 2, channels);
        spec.color_space = space;
        Document::from(spec)
    };
    for conformance in BOTH {
        let cielab = plan(&xisf(conformance), &with(Some(ColorSpace::CieLab), 3));
        assert_eq!(attribute(&cielab, "color_space"), [REFUSED_TF]);
        assert_eq!(class(cielab), "Unsupported");
        for channels in [2, 3, 4] {
            let none = plan(&xisf(conformance), &with(None, channels));
            assert_eq!(attribute(&none, "color_space"), [NOTE_TF], "{channels}");
            assert!(none.is_lossless());
        }
        assert!(attribute(&plan(&xisf(conformance), &with(None, 1)), "color_space").is_empty());
        let gray = plan(&xisf(conformance), &with(Some(ColorSpace::Gray), 3));
        assert!(attribute(&gray, "color_space").is_empty());
        assert!(
            attribute(
                &plan(&xisf(conformance), &with(Some(ColorSpace::Rgb), 3)),
                "color_space"
            )
            .is_empty()
        );
    }
    for channels in [1, 2] {
        let strict = plan(&xisf(Strict), &with(Some(ColorSpace::Rgb), channels));
        assert_eq!(attribute(&strict, "color_space"), [REFUSED_CONF]);
        assert_eq!(class(strict), "Unsupported");
        let lenient = plan(&xisf(Lenient), &with(Some(ColorSpace::Rgb), channels));
        assert_eq!(attribute(&lenient, "color_space"), [NONCONF]);
    }
}

/// The attributes `Conformance` moves, each judged by its text: `Refused`, `Conformance` under
/// `Strict` with both corrections named; `NonConforming` under `Lenient`.
#[test]
fn image_attributes_the_setting_moves() {
    let base = image(SampleFormat::U8, 2, 2, 1);
    let cases: Vec<(&str, Edit)> = vec![
        (
            "image_type",
            Box::new(|s| s.image_type = Some(ImageType::Other(Arc::from("Science")))),
        ),
        (
            "orientation",
            Box::new(|s| s.orientation = Some(Orientation::Other(Arc::from("45")))),
        ),
        ("id", Box::new(|s| s.id = Some(Arc::from("1abc")))),
        ("id", Box::new(|s| s.id = Some(Arc::from("a b")))),
        (
            "uuid",
            Box::new(|s| s.uuid = Some(Arc::from("123E4567-E89B-42D3-A456-426614174000"))),
        ),
        // Upper case where the variant digit is lower case: only the case refuses it.
        (
            "uuid",
            Box::new(|s| s.uuid = Some(Arc::from("123E4567-E89B-42D3-a456-426614174000"))),
        ),
        (
            "uuid",
            Box::new(|s| s.uuid = Some(Arc::from("123e4567-e89b-12d3-a456-426614174000"))),
        ),
        (
            "uuid",
            Box::new(|s| s.uuid = Some(Arc::from("123e4567-e89b-42d3-c456-426614174000"))),
        ),
        (
            "uuid",
            Box::new(|s| s.uuid = Some(Arc::from("123e4567e89b42d3a456426614174000"))),
        ),
        ("cfa", Box::new(|s| s.cfa = Some(Cfa::new("RGB", 2, 2)))),
        ("cfa", Box::new(|s| s.cfa = Some(Cfa::new("RGGX", 2, 2)))),
        ("cfa", Box::new(|s| s.cfa = Some(Cfa::new("", 0, 0)))),
        (
            "resolution",
            Box::new(|s| {
                s.resolution = Some(Resolution::new(
                    72.0,
                    72.0,
                    ResolutionUnit::Other(Arc::from("mm")),
                ))
            }),
        ),
        (
            "resolution",
            Box::new(|s| {
                s.resolution = Some(Resolution::new(f64::INFINITY, 72.0, ResolutionUnit::Inch))
            }),
        ),
        ("offset", Box::new(|s| s.offset = Some(f64::INFINITY))),
        (
            "display_function",
            Box::new(|s| s.display_function = Some(display(f64::NAN))),
        ),
        (
            "display_function",
            Box::new(|s| s.display_function = Some(display(-f64::NAN))),
        ),
        (
            "display_function",
            Box::new(|s| s.display_function = Some(display(f64::NEG_INFINITY))),
        ),
    ];
    for (name, set) in &cases {
        let mut spec = base.clone();
        set(&mut spec);
        let strict = plan(&xisf(Strict), &Document::from(spec.clone()));
        assert_eq!(
            attribute(&strict, name),
            [REFUSED_CONF],
            "{name}: {}",
            strict.report()
        );
        let detail = strict
            .report()
            .findings()
            .iter()
            .find(|f| f.effect() == Effect::Refused)
            .expect("refused")
            .detail()
            .to_owned();
        assert!(
            detail.contains(", or set `WriteOptions::conformance`"),
            "{detail}"
        );
        assert_eq!(class(strict), "Unsupported");
        let lenient = plan(&xisf(Lenient), &Document::from(spec));
        assert_eq!(attribute(&lenient, name), [NONCONF], "{name}");
        assert!(lenient.is_lossless());
    }
}

/// What no setting writes: `Refused`, `TargetFormat`, under both values, class `Unsupported`.
#[test]
fn image_attributes_the_setting_does_not_move() {
    let base = image(SampleFormat::U8, 2, 2, 1);
    let weird_nan = f64::from_bits(0x7ff8_0000_0000_0001);
    let cases: Vec<(&str, Edit)> = vec![
        ("offset", Box::new(|s| s.offset = Some(-1.0))),
        ("offset", Box::new(|s| s.offset = Some(f64::NEG_INFINITY))),
        ("offset", Box::new(|s| s.offset = Some(f64::NAN))),
        (
            "resolution",
            Box::new(|s| s.resolution = Some(Resolution::new(0.0, 72.0, ResolutionUnit::Inch))),
        ),
        (
            "resolution",
            Box::new(|s| s.resolution = Some(Resolution::new(72.0, -1.0, ResolutionUnit::Inch))),
        ),
        (
            "resolution",
            Box::new(|s| {
                s.resolution = Some(Resolution::new(f64::NAN, 72.0, ResolutionUnit::Inch))
            }),
        ),
        (
            "display_function",
            Box::new(move |s| s.display_function = Some(display(weird_nan))),
        ),
        ("id", Box::new(|s| s.id = Some(Arc::from("a\u{1}")))),
        ("uuid", Box::new(|s| s.uuid = Some(Arc::from("\u{FFFE}")))),
        (
            "image_type",
            Box::new(|s| s.image_type = Some(ImageType::Other(Arc::from("\u{1}")))),
        ),
        (
            "orientation",
            Box::new(|s| s.orientation = Some(Orientation::Other(Arc::from("\u{1}")))),
        ),
        (
            "cfa",
            Box::new(|s| s.cfa = Some(Cfa::new("RG\u{1}B", 2, 2))),
        ),
        (
            "cfa",
            Box::new(|s| s.cfa = Some(Cfa::new("RGGB", 2, 2).with_name("a\u{1}"))),
        ),
        (
            "resolution",
            Box::new(|s| {
                s.resolution = Some(Resolution::new(
                    72.0,
                    72.0,
                    ResolutionUnit::Other(Arc::from("\u{1}")),
                ))
            }),
        ),
    ];
    for conformance in BOTH {
        for (name, set) in &cases {
            let mut spec = base.clone();
            set(&mut spec);
            let plan = plan(&xisf(conformance), &Document::from(spec));
            assert_eq!(
                attribute(&plan, name),
                [REFUSED_TF],
                "{name}: {}",
                plan.report()
            );
            assert_eq!(class(plan), "Unsupported");
        }
    }
}

/// A value is judged by its spelling, never by its variant; `-0.0` is written as `-0`; what
/// conforms has no finding, and the constraints of §8.5.6 are not checked.
#[test]
fn image_attributes_that_conform() {
    let mut spec = image(SampleFormat::U8, 2, 2, 1);
    // Table 12's spelling, carried as `Other`, conforms.
    spec.image_type = Some(ImageType::Other(Arc::from("Light")));
    spec.orientation = Some(Orientation::Other(Arc::from("90;flip")));
    spec.id = Some(Arc::from("_frame1"));
    spec.uuid = Some(Arc::from("123e4567-e89b-42d3-a456-426614174000"));
    spec.cfa = Some(Cfa::new("RGGB", 2, 2).with_name("Bayer"));
    spec.resolution = Some(Resolution::new(118.0, 118.0, ResolutionUnit::Centimetre));
    spec.offset = Some(-0.0);
    spec.pixel_storage = Some(PixelStorage::Normal);
    // A display function §8.5.6 would reject: midtones above one.
    spec.display_function = Some(display(2.0));
    for conformance in BOTH {
        let plan = plan(&xisf(conformance), &Document::from(spec.clone()));
        assert!(
            plan.report()
                .findings()
                .iter()
                .all(|f| !matches!(f.subject(), Subject::Attribute(_))),
            "{}",
            plan.report()
        );
        assert!(plan.is_lossless());
    }
}

/// The writer reads no keyword into an attribute: `BAYERPAT` gives no `ColorFilterArray` and
/// `IMAGETYP` no `imageType`; a metadata converter is where such a mapping belongs.
#[test]
fn attributes_are_never_derived_from_keywords() {
    let mut spec = image(SampleFormat::U8, 2, 2, 1);
    spec.keywords_mut().extend([
        Keyword::string("BAYERPAT", "RGGB"),
        Keyword::string("IMAGETYP", "Light Frame"),
        Keyword::string("COLORTYP", "RGB"),
    ]);
    for conformance in BOTH {
        let plan = plan(&xisf(conformance), &Document::from(spec.clone()));
        assert!(plan.is_lossless(), "{}", plan.report());
        let written = &plan.document().images()[0];
        assert_eq!(written.cfa, None);
        assert_eq!(written.image_type, None);
        assert_eq!(written.color_space, None);
    }
}

/// One change to an image's attributes.
type Edit = Box<dyn Fn(&mut ImageSpec)>;

fn display(midtone: f64) -> DisplayFunction {
    DisplayFunction::default().with_midtones(DisplayChannels {
        red_gray: midtone,
        green: 0.5,
        blue: 0.5,
        lightness: 0.5,
    })
}

/// Step 4c: an `id` repeated within the unit is `Refused`, `Conformance` on each later image
/// under `Strict` and `NonConforming` under `Lenient`; a repeated `uuid` is no finding.
#[test]
fn image_ids_are_unique_and_uuids_need_not_be() {
    let mut document = Document::new();
    for _ in 0..3 {
        let mut spec = u8_image();
        spec.id = Some(Arc::from("frame"));
        spec.uuid = Some(Arc::from("123e4567-e89b-42d3-a456-426614174000"));
        document.push(spec);
    }
    let strict = plan(&xisf(Strict), &document);
    let ids = |plan: &WritePlan| {
        plan.report()
            .findings()
            .iter()
            .filter(|f| f.subject() == Subject::Attribute("id"))
            .map(|f| (f.image(), f.effect()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&strict),
        [(Some(1), Effect::Refused), (Some(2), Effect::Refused)]
    );
    assert!(attribute(&strict, "uuid").is_empty());
    assert_eq!(class(strict), "Unsupported");
    let lenient = plan(&xisf(Lenient), &document);
    assert_eq!(
        ids(&lenient),
        [
            (Some(1), Effect::NonConforming),
            (Some(2), Effect::NonConforming)
        ]
    );
    // Step 4c comes before the first image's step 5.
    let mut ordered = document.clone();
    ordered.images_mut()[0] = image(SampleFormat::I16, 2, 2, 1);
    ordered.images_mut()[0].id = Some(Arc::from("frame"));
    let plan = plan(&xisf(Strict), &ordered);
    let refusals: Vec<_> = plan
        .report()
        .findings()
        .iter()
        .filter(|f| f.effect() == Effect::Refused)
        .map(|f| f.subject() == Subject::Samples)
        .collect();
    assert_eq!(refusals, [false, false, true]);
}

// ------------------------------------------------------------------ the sample encoding

/// FITS to XISF is lossless for a `U8` image, a Table 11 integer image with its scaling cards,
/// and a float image with a stated range; a signed image without Table 11's pair is refused.
#[test]
fn fits_to_xisf() {
    let signed = image(SampleFormat::I16, 2, 2, 1)
        .with_fits_scaling(1.0, 32_768.0)
        .expect("finite");
    let mut cards = signed.clone();
    cards
        .keywords_mut()
        .extend([lit("BSCALE", "1"), lit("BZERO", "32768")]);
    let mut float = image(SampleFormat::F32, 2, 2, 1);
    float.bounds = SampleRange::new(0.0, 1.0);
    float.keywords_mut().push(lit("BITPIX", "-32"));
    for spec in [u8_image(), cards, float] {
        let plan = plan(&xisf(Strict), &Document::from(spec.clone()));
        assert!(plan.is_lossless(), "{}", plan.report());
    }
    let signed_plan = plan(&xisf(Strict), &Document::from(signed));
    let report = &signed_plan.report().images()[0];
    assert_eq!(report.stored_format(), SampleFormat::U16);
    assert_eq!(report.scaling(), None);
    let unscaled = plan(
        &xisf(Lenient),
        &Document::from(image(SampleFormat::I16, 2, 2, 1)),
    );
    assert!(unscaled.is_refused());
}

// ------------------------------------------------------------------ step 5.4

/// Block settings as they fall on each image: shuffling dropped on one-byte samples with a
/// `Note`, `WriterOwned`, `Setting("compression")`; the resolved compression reported per
/// image, the level in force and never `Auto`.
#[test]
fn block_settings_are_decided_per_image() {
    let mut document = Document::from(u8_image());
    document.push(image(SampleFormat::U16, 4, 3, 1));
    let options = xisf(Strict).with_compression(Compression::new(Codec::Zlib).with_shuffle(true));
    let plan = plan(&options, &document);
    let notes: Vec<_> = plan
        .report()
        .findings()
        .iter()
        .filter(|f| f.subject() == Subject::Setting("compression"))
        .map(|f| (f.image(), f.effect(), f.cause()))
        .collect();
    assert_eq!(notes, [(Some(0), Effect::Note, Some(Cause::WriterOwned))]);
    let [first, second] = plan.report().images() else {
        panic!("two images")
    };
    let first = first.compression().expect("compressed");
    let second = second.compression().expect("compressed");
    assert!(!first.shuffle && second.shuffle);
    assert_eq!((first.level, second.level), (Some(1), Some(1)));
    assert_eq!(first.subblocks, Subblocks::Bytes(4 << 20));
    assert_eq!(second.subblocks, Subblocks::Whole);
    let lz4 = plan_of(Compression::new(Codec::Lz4));
    assert_eq!(
        lz4.report().images()[0].compression().expect("lz4").level,
        None
    );
    let zstd = plan_of(Compression::new(Codec::Zstd));
    assert_eq!(
        zstd.report().images()[0].compression().expect("zstd").level,
        Some(1)
    );
}

fn plan_of(compression: Compression) -> WritePlan {
    plan(
        &xisf(Strict).with_compression(compression),
        &Document::from(image(SampleFormat::U16, 4, 3, 1)),
    )
}

/// A shuffled block past 2^30 bytes that `Auto` must cut: a `Note`, `WriterOwned`; at 2^30 it
/// is left whole.
#[test]
fn a_shuffled_block_past_two_to_the_thirty_is_cut() {
    let options = xisf(Strict).with_compression(Compression::new(Codec::Zlib).with_shuffle(true));
    let past = plan(
        &options,
        &Document::from(image(SampleFormat::U16, 1 << 15, (1 << 14) + 1, 1)),
    );
    assert_eq!(setting(&past, "compression"), [NOTE_WO]);
    assert_eq!(
        past.report().images()[0]
            .compression()
            .expect("zlib")
            .subblocks,
        Subblocks::Bytes(1 << 30)
    );
    let at = plan(
        &options,
        &Document::from(image(SampleFormat::U16, 1 << 15, 1 << 14, 1)),
    );
    assert!(setting(&at, "compression").is_empty());
}

/// The header bound against `limits.xml_header_bytes`, where a setting the caller named
/// causes the excess: an embedded location, `Setting("location")`; inline property blocks,
/// `Setting("max_inline_block_bytes")`; `Refused`, `ReaderLimits`, class `LimitExceeded`. A
/// pixel block is never inline.
#[test]
fn block_text_past_the_header_cap_is_the_settings_doing() {
    // 2000 × 2000 UInt16: 8 MB of samples, 10.7 MB of Base64.
    let big = Document::from(image(SampleFormat::U16, 2000, 2000, 1));
    for location in [BlockLocation::EmbeddedBase64, BlockLocation::EmbeddedBase16] {
        let plan = plan(&xisf(Strict).with_location(location), &big);
        assert_eq!(setting(&plan, "location"), [REFUSED_RL]);
        assert_eq!(class(plan), "LimitExceeded");
    }
    // The bound is the text of the uncompressed block, whatever the codec would make of it:
    // 8 MB of zeros compress to almost nothing, and the plan compresses nothing.
    for codec in [Codec::Zlib, Codec::Lz4] {
        let plan = plan(
            &xisf(Strict)
                .with_location(BlockLocation::EmbeddedBase64)
                .with_compression(Compression::new(codec)),
            &big,
        );
        assert_eq!(setting(&plan, "location"), [REFUSED_RL], "{codec:?}");
    }
    let attached = plan(&xisf(Strict).with_max_inline_block_bytes(u16::MAX), &big);
    assert!(!attached.is_refused(), "{}", attached.report());
    assert!(
        about(&attached, |f| f.cause() == Some(Cause::ReaderLimits)).is_empty(),
        "{}",
        attached.report()
    );
    // Two hundred 60 000-byte blocks inline: 16 MB of Base64.
    let mut spec = u8_image();
    for i in 0..200 {
        spec.properties_mut().push(bytes(
            &format!("P{i}"),
            PropertyType::UI8Vector,
            &[0; 60_000],
            vector(60_000),
        ));
    }
    let blocks = Document::from(spec);
    let inline = plan(&xisf(Strict).with_max_inline_block_bytes(60_000), &blocks);
    assert_eq!(setting(&inline, "max_inline_block_bytes"), [REFUSED_RL]);
    assert!(
        about(&inline, |f| f.cause() == Some(Cause::ReaderLimits)).len() == 1,
        "{}",
        inline.report()
    );
    assert_eq!(class(inline), "LimitExceeded");
    // Zeros a codec stores in a few bytes each: the bound is their uncompressed text.
    for codec in [Codec::Zlib, Codec::Lz4] {
        let options = xisf(Strict)
            .with_max_inline_block_bytes(60_000)
            .with_compression(Compression::new(codec));
        let inline = plan(&options, &blocks);
        assert_eq!(
            setting(&inline, "max_inline_block_bytes"),
            [REFUSED_RL],
            "{codec:?}: {}",
            inline.report()
        );
    }
    // Embedded property blocks count as well, under `Setting("location")`.
    let embedded = plan(
        &xisf(Strict).with_location(BlockLocation::EmbeddedBase64),
        &blocks,
    );
    assert_eq!(
        setting(&embedded, "location"),
        [REFUSED_RL],
        "{}",
        embedded.report()
    );
    // Under the default threshold of 0 they are attached, and nothing is refused.
    assert!(!plan(&xisf(Strict), &blocks).is_refused());
    // Raised limits admit the embedded unit: the plan is computed against them.
    let raised = limits(|l| {
        l.xml_header_bytes = 64 << 20;
    });
    let plan = plan(
        &xisf(Strict)
            .with_location(BlockLocation::EmbeddedBase64)
            .with_limits(raised),
        &big,
    );
    assert!(!plan.is_refused(), "{}", plan.report());
}

/// Keywords that carry the header past the cap are the data's doing: a `Note`, and the write
/// proceeds. The plan has no fixed header budget: a header of many megabytes plans.
#[test]
fn keywords_past_the_header_cap_are_a_note() {
    let mut document = Document::new();
    for _ in 0..256 {
        document.push(u8_image());
    }
    for i in 0..4096 {
        document.keywords_mut().push(
            Keyword::string(&format!("K{i}"), "a value of some length")
                .with_comment("and a comment of some length too"),
        );
    }
    let plan = plan(&xisf(Strict), &document);
    assert!(!plan.is_refused(), "{}", plan.report());
    let header = plan
        .report()
        .findings()
        .iter()
        .find(|f| f.detail().contains("`Limits::xml_header_bytes`"))
        .expect("the note");
    assert_eq!((header.effect(), header.cause()), NOTE_RL);
    // 256 images × 4096 keywords of about 80 bytes each.
    assert!(reached(header.detail()) > 80 << 20, "{}", header.detail());
}

/// A stated subblock size that gives an image more subblocks than `limits.subblock_count` is
/// `Refused`, `ReaderLimits`, `Setting("compression")`; under `Auto` the data's doing is a
/// `Note`, past 32 GiB of block under the default cap.
#[test]
fn subblock_counts_against_the_cap() {
    let small = Document::from(image(SampleFormat::U8, 4097, 1, 1));
    let stated = plan(
        &xisf(Strict)
            .with_compression(Compression::new(Codec::Lz4).with_subblocks(Subblocks::Bytes(1))),
        &small,
    );
    assert_eq!(setting(&stated, "compression"), [REFUSED_RL]);
    assert_eq!(class(stated), "LimitExceeded");
    let fits = plan(
        &xisf(Strict)
            .with_compression(Compression::new(Codec::Lz4).with_subblocks(Subblocks::Bytes(2))),
        &small,
    );
    assert!(!fits.is_refused());
    // 36 GiB of UInt8 in 8 MiB subblocks: 4608.
    let huge = Document::from(image(SampleFormat::U8, 1 << 16, 1 << 16, 9));
    let auto = plan(
        &xisf(Strict).with_compression(Compression::new(Codec::Lz4)),
        &huge,
    );
    assert!(!auto.is_refused(), "{}", auto.report());
    let note = auto
        .report()
        .findings()
        .iter()
        .find(|f| f.detail().contains("`Limits::subblock_count`"))
        .expect("the note");
    assert_eq!((note.effect(), note.cause()), NOTE_RL);
    assert_eq!(reached(note.detail()), 4608);
}

// ------------------------------------------------------------------ step 6

/// Step 6a: a size that does not compute in 64 bits is `Refused`, `TargetFormat`, on the
/// document; step 6b: a header bound above 2^32 - 1 bytes is the same, whatever the limits.
#[test]
fn sizes_and_the_header_length_refuse_whatever_the_limits() {
    let unlimited = limits(|l| {
        l.xml_header_bytes = u64::MAX;
    });
    let document_refusals = |plan: &WritePlan| {
        about(plan, |f| {
            f.subject() == Subject::Document && f.effect() == Effect::Refused
        })
    };
    // 2^64 - 1 one-byte samples: attached, the unit's total does not compute; embedded, nor
    // does the block's text.
    let huge = Document::from(image(SampleFormat::U8, u32::MAX, 6_700_417, 641));
    for location in [BlockLocation::Attachment, BlockLocation::EmbeddedBase64] {
        let plan = plan(
            &xisf(Strict).with_location(location).with_limits(unlimited),
            &huge,
        );
        assert!(!document_refusals(&plan).is_empty(), "{}", plan.report());
        assert_eq!(class(plan), "Unsupported");
    }
    // 4 GiB of embedded UInt8: the header's bound passes what the preamble states.
    let four = Document::from(image(SampleFormat::U8, 1 << 16, 1 << 15, 2));
    let embedded = plan(
        &xisf(Strict)
            .with_location(BlockLocation::EmbeddedBase16)
            .with_limits(unlimited),
        &four,
    );
    assert_eq!(
        document_refusals(&embedded),
        [REFUSED_TF],
        "{}",
        embedded.report()
    );
    assert_eq!(class(embedded), "Unsupported");
    let attached = plan(&xisf(Strict).with_limits(unlimited), &four);
    assert!(document_refusals(&attached).is_empty());
}

/// Each cap of § Hardening's XISF row, exceeded by output the plan can measure: one `Note`,
/// `ReaderLimits`, on the document, each, and none of them refuses. Raised limits clear them.
#[test]
fn reader_limit_notes() {
    let tight = limits(|l| {
        l.images_per_source = 1;
        l.total_samples = 10;
        l.decoded_output_bytes = 10;
        l.materialized_bytes = 10;
        l.skipped_block_bytes = 10;
        l.xml_header_bytes = 100;
        l.xml_elements = 3;
        l.xml_depth = 3;
        l.attributes_per_element = 14;
        l.attribute_value_bytes = 8;
    });
    let mut document = Document::from(image(SampleFormat::U16, 4, 3, 1));
    document.push(image(SampleFormat::U16, 4, 3, 1));
    // Shuffled, so that the own reader holds each block whole.
    let options = xisf(Strict)
        .with_limits(tight)
        .with_compression(Compression::new(Codec::Zlib).with_shuffle(true));
    let plan = plan(&options, &document);
    assert!(!plan.is_refused(), "{}", plan.report());
    let caps: Vec<String> = plan
        .report()
        .findings()
        .iter()
        .filter(|f| f.cause() == Some(Cause::ReaderLimits))
        .inspect(|f| assert_eq!((f.effect(), f.subject()), (Effect::Note, Subject::Document)))
        .map(|f| f.detail().split('`').nth(1).expect("a cap").to_owned())
        .collect();
    assert_eq!(
        caps,
        [
            "Limits::images_per_source",
            "Limits::total_samples",
            "Limits::decoded_output_bytes",
            "Limits::materialized_bytes",
            "Limits::skipped_block_bytes",
            "Limits::xml_header_bytes",
            "Limits::xml_elements",
            "Limits::xml_depth",
            "Limits::attributes_per_element",
            "Limits::attribute_value_bytes",
        ]
    );
    let raised = self::plan(&options.clone().with_limits(Limits::default()), &document);
    assert!(about(&raised, |f| f.cause() == Some(Cause::ReaderLimits)).is_empty());
}

/// `materialized_bytes`: one staging row, unless the own reader holds the block whole
/// (embedded, checksummed, shuffled, or LZ4 in one subblock), and one subblock under LZ4.
#[test]
fn materialized_bytes_follows_what_the_reader_holds() {
    let limits = limits(|l| {
        l.materialized_bytes = 10;
    });
    // 4 × 3 UInt16: a row is 8 bytes, the block 24.
    let document = Document::from(image(SampleFormat::U16, 4, 3, 1));
    let base = xisf(Strict).with_limits(limits);
    let noted = |options: WriteOptions| {
        plan(&options, &document)
            .report()
            .findings()
            .iter()
            .filter(|f| f.detail().contains("`Limits::materialized_bytes`"))
            .map(|f| reached(f.detail()))
            .collect::<Vec<_>>()
    };
    assert!(noted(base.clone()).is_empty());
    assert!(noted(base.clone().with_compression(Compression::new(Codec::Zlib))).is_empty());
    if cfg!(feature = "checksum") {
        assert_eq!(noted(digest(base.clone())), [24]);
    }
    assert_eq!(
        noted(base.clone().with_location(BlockLocation::EmbeddedBase64)),
        [24]
    );
    assert_eq!(
        noted(
            base.clone()
                .with_compression(Compression::new(Codec::Zlib).with_shuffle(true))
        ),
        [24]
    );
    assert_eq!(
        noted(
            base.clone()
                .with_compression(Compression::new(Codec::Lz4).with_subblocks(Subblocks::Whole))
        ),
        [24]
    );
    assert_eq!(
        noted(
            base.clone().with_compression(
                Compression::new(Codec::Lz4).with_subblocks(Subblocks::Bytes(16))
            )
        ),
        [16]
    );
    assert!(
        noted(
            base.with_compression(Compression::new(Codec::Lz4).with_subblocks(Subblocks::Bytes(8)))
        )
        .is_empty()
    );
    // `Normal` storage stages a row of every channel.
    let mut rgb = image(SampleFormat::U8, 4, 1, 3);
    rgb.pixel_storage = Some(PixelStorage::Normal);
    let normal = plan(&xisf(Strict).with_limits(limits), &Document::from(rgb));
    assert!(
        normal.report().to_string().contains("reaches 12"),
        "{}",
        normal.report()
    );
}

/// `skipped_block_bytes`: the distance from the end of the header to the start of the last
/// attached block, across every block ahead and every alignment gap, not each block alone.
#[test]
fn skipped_block_bytes_is_the_skip_to_the_last_block() {
    let skip = |options: WriteOptions, document: &Document| {
        plan(
            &options.with_limits(limits(|l| {
                l.skipped_block_bytes = 0;
            })),
            document,
        )
        .report()
        .findings()
        .iter()
        .find(|f| f.detail().contains("`Limits::skipped_block_bytes`"))
        .map(|f| reached(f.detail()))
    };
    let mut two = Document::from(image(SampleFormat::U16, 5, 3, 1));
    two.push(image(SampleFormat::U16, 4, 4, 3));
    // Contiguous: the first block's 30 bytes.
    assert_eq!(skip(xisf(Strict), &two), Some(30));
    // Aligned to 64: the unused space after the header, then the first block rounded up to
    // 64, lie ahead of the second.
    let aligned = skip(xisf(Strict).with_block_alignment(64), &two).expect("a skip");
    assert!((64..128).contains(&aligned), "{aligned}");
    // Attached property blocks come first.
    let mut with_block = two.clone();
    with_block.images_mut()[1].properties_mut().push(bytes(
        "P",
        PropertyType::UI8Vector,
        &[0; 7],
        vector(7),
    ));
    assert_eq!(skip(xisf(Strict), &with_block), Some(37));
    // One image, one block: no skip.
    assert_eq!(skip(xisf(Strict), &Document::from(u8_image())), None);
    // Under the default limits, more than 1 GiB ahead of the last block carries the note.
    let mut far = Document::from(image(SampleFormat::U8, 1 << 15, (1 << 15) + 1, 1));
    far.push(u8_image());
    let plan = plan(&xisf(Strict), &far);
    assert!(
        plan.report()
            .findings()
            .iter()
            .any(|f| f.detail().contains("`Limits::skipped_block_bytes`")),
        "{}",
        plan.report()
    );
}

/// The named fixture of criterion 47 for `skipped_block_bytes`: a forward-only reader that reads
/// only the last image of a written unit crosses every block ahead of it. At the figure the
/// plan quotes it reads; one byte under it, the walk is `LimitExceeded`, and the plan under that
/// cap carried the note.
#[cfg(feature = "read")]
#[test]
fn skipped_block_bytes_is_true_of_a_forward_only_reader() {
    use astroframe::{DecodeOptions, Samples};
    let note = |plan: &WritePlan| {
        plan.report()
            .findings()
            .iter()
            .find(|f| f.detail().contains("`Limits::skipped_block_bytes`"))
            .map(|f| reached(f.detail()))
    };
    let mut document = Document::from(image(SampleFormat::U16, 5, 3, 1));
    document.push(image(SampleFormat::U8, 7, 2, 3));
    document.push(image(SampleFormat::U16, 4, 4, 1));
    let options = written::stated(Strict);
    let skip = |cap: u64| {
        options
            .clone()
            .with_limits(limits(|l| l.skipped_block_bytes = cap))
    };
    let figure = note(&plan(&skip(0), &document)).expect("a skip");
    assert_eq!(figure, 30 + 42, "the two blocks ahead of the last");
    assert_eq!(note(&plan(&skip(figure - 1), &document)), Some(figure));
    assert_eq!(note(&plan(&skip(figure), &document)), None);

    let bytes = written::unit(&options, &document);
    let last = |cap: u64| -> astroframe::Result<Samples> {
        let decode = DecodeOptions::from(limits(|l| l.skipped_block_bytes = cap));
        let mut reader = decode.sequential(std::io::Cursor::new(&bytes))?;
        for _ in 0..3 {
            assert!(reader.next_image()?);
        }
        reader.read_samples()
    };
    let read = last(figure).expect("under the cap");
    assert_eq!(read.len(), 16);
    let error = last(figure - 1).expect_err("just over the cap");
    assert_eq!(common::kind(&error), "LimitExceeded", "{error}");
}

/// The caps measured per block and per setting: the stored-block pair, the zstd window of the
/// level in force, each property block on its property, and their sum on the document.
#[test]
fn block_and_property_caps() {
    let document = Document::from(image(SampleFormat::U16, 4, 3, 1));
    let stored = plan(
        &xisf(Strict).with_limits(limits(|l| {
            l.stored_block_multiple = 0;
            l.stored_block_floor_bytes = 10;
        })),
        &document,
    );
    assert!(
        stored
            .report()
            .to_string()
            .contains("`Limits::stored_block_multiple`"),
        "{}",
        stored.report()
    );
    for (level, window) in [
        (1, 1u64 << 19),
        (2, 1 << 20),
        (3, 1 << 21),
        (9, 1 << 22),
        (19, 1 << 23),
    ] {
        let plan = plan(
            &xisf(Strict)
                .with_compression(Compression::new(Codec::Zstd).with_level(level))
                .with_limits(limits(|l| {
                    l.zstd_window_bytes = window - 1;
                })),
            &document,
        );
        let note = plan
            .report()
            .findings()
            .iter()
            .find(|f| f.detail().contains("`Limits::zstd_window_bytes`"))
            .expect("a window note");
        assert_eq!(reached(note.detail()), window, "{level}");
        let at = plan_with_window(level, window);
        assert!(!at.report().to_string().contains("zstd_window_bytes"));
    }
    let mut spec = u8_image();
    spec.properties_mut().extend([
        bytes("A", PropertyType::UI8Vector, &[0; 8], vector(8)),
        bytes("B", PropertyType::UI8Vector, &[0; 4], vector(4)),
    ]);
    let plan = plan(
        &xisf(Strict).with_limits(limits(|l| {
            l.property_block_bytes = 4;
            l.property_blocks_total_bytes = 10;
        })),
        &Document::from(spec),
    );
    assert_eq!(on(&plan, Some(0), 0), [NOTE_RL]);
    assert!(on(&plan, Some(0), 1).is_empty());
    let total = plan
        .report()
        .findings()
        .iter()
        .find(|f| f.detail().contains("`Limits::property_blocks_total_bytes`"))
        .expect("the sum");
    assert_eq!(
        (total.subject(), reached(total.detail())),
        (Subject::Document, 12)
    );
    assert!(!plan.is_refused());
}

fn plan_with_window(level: i32, window: u64) -> WritePlan {
    plan(
        &xisf(Strict)
            .with_compression(Compression::new(Codec::Zstd).with_level(level))
            .with_limits(limits(|l| {
                l.zstd_window_bytes = window;
            })),
        &Document::from(image(SampleFormat::U16, 4, 3, 1)),
    )
}

/// `attribute_value_bytes` measures each value after escaping: one `"` is six bytes there. The
/// cap stands above the root's schema location, 70 bytes, the widest value the writer states.
#[test]
fn attribute_values_are_measured_escaped() {
    let limits = limits(|l| {
        l.attribute_value_bytes = 80;
    });
    let with = |value: &str| {
        let mut spec = u8_image();
        spec.keywords_mut().push(Keyword::string("OBJECT", value));
        plan(&xisf(Strict).with_limits(limits), &Document::from(spec))
            .report()
            .findings()
            .iter()
            .find(|f| f.detail().contains("`Limits::attribute_value_bytes`"))
            .map(|f| reached(f.detail()))
    };
    // Six bytes raw, `'abcd'`; and fourteen `"` quoted, sixteen raw and 86 escaped.
    assert_eq!(with("abcd"), None);
    assert_eq!(with(&"\"".repeat(14)), Some(86));
}

/// The widest value is the writer's own when no caller text is wider: the root's
/// `xsi:schemaLocation`, 70 bytes, which a cap of 69 refuses on reread.
#[test]
fn the_widest_value_counts_the_root_attributes() {
    let reached_at = |cap: u64| {
        let limits = limits(|l| l.attribute_value_bytes = cap);
        plan(
            &xisf(Strict).with_limits(limits),
            &Document::from(u8_image()),
        )
        .report()
        .findings()
        .iter()
        .find(|f| f.detail().contains("`Limits::attribute_value_bytes`"))
        .map(|f| reached(f.detail()))
    };
    assert_eq!(reached_at(69), Some(70));
    assert_eq!(reached_at(70), None);
}

// ------------------------------------------------------------------ same-format copies

#[cfg(feature = "read")]
mod same_format {
    use super::*;
    use astroframe::Reader;
    use common::xisf::Unit;
    use std::io::Cursor;

    fn document(bytes: Vec<u8>) -> Document {
        let mut reader = Reader::seekable(Cursor::new(bytes)).expect("constructs");
        assert!(reader.next_image().expect("advances"));
        let header = reader.current_header().expect("advanced");
        Document::from_header(&header).expect("decodable")
    }

    /// The source's generated `Metadata` properties are notes and not losses, so an XISF to
    /// XISF copy of a conforming source is lossless.
    #[test]
    fn the_sources_generated_properties_are_notes() {
        let bytes = Unit::new()
            .xml(
                r#"<Metadata><Property id="XISF:CreationTime" type="TimePoint" value="2026-01-01T00:00:00Z"/><Property id="XISF:CreatorApplication" type="String">PixInsight 1.8</Property></Metadata>"#,
            )
            .image_u16(2, 2, 1, &[1, 2, 3, 4])
            .build();
        let document = document(bytes);
        assert_eq!(document.properties().len(), 2);
        let plan = plan(&xisf(Lenient), &document);
        assert_eq!(on(&plan, None, 0), [NOTE_WO]);
        assert_eq!(on(&plan, None, 1), [NOTE_WO]);
        assert!(plan.is_lossless(), "{}", plan.report());
    }

    /// A property whose value the reader could not hand over is `NotWritten`,
    /// `ValueUnavailable`; an unfetched block is the same, and its detail names the calls that
    /// fetch it. The plan fetches nothing.
    #[test]
    fn values_the_reader_did_not_hand_over() {
        let bytes = Unit::new()
            .attached_blocks(
                r#"<Image geometry="2:2:1" sampleFormat="UInt16" {loc}><Property id="U" type="String" location="url(https://example.invalid/x)"/><Property id="B" type="UI8Vector" length="2" {loc1}/></Image>"#,
                vec![vec![0; 8], vec![7, 7]],
            )
            .build();
        let document = document(bytes);
        for conformance in BOTH {
            let plan = plan(&xisf(conformance), &document);
            assert_eq!(on(&plan, Some(0), 0), [LOST_VU]);
            assert_eq!(on(&plan, Some(0), 1), [LOST_VU]);
            let detail = plan
                .report()
                .findings()
                .iter()
                .find(|f| f.position() == Some(1))
                .expect("a finding")
                .detail()
                .to_owned();
            for name in [
                "Reader::read_property_blocks",
                "Reader::read_property_block",
                "Property::with_bytes",
            ] {
                assert!(detail.contains(name), "{detail}");
            }
            assert!(!plan.is_refused());
            assert!(matches!(
                plan.document().images()[0].properties()[1].value(),
                astroframe::PropertyValue::Block(_)
            ));
        }
    }

    /// A declared `bounds` the reader could not use, on an integer image, with none stated
    /// since: `NotWritten`, `ValueUnavailable`, once, under both values; not refused. Stating
    /// a range is the statement. On a float image the conformance finding is the only one.
    #[test]
    fn an_unusable_declared_range() {
        let integer = document(
            Unit::new()
                .attached(
                    r#"<Image geometry="2:2:1" sampleFormat="UInt16" bounds="5:5" {loc}/>"#,
                    vec![0; 8],
                )
                .build(),
        );
        for conformance in BOTH {
            let plan = plan(&xisf(conformance), &integer);
            assert_eq!(attribute(&plan, "bounds"), [LOST_VU]);
            assert!(!plan.is_refused());
        }
        let mut stated = integer.clone();
        stated.images_mut()[0].bounds = SampleRange::new(0.0, 100.0);
        assert!(attribute(&plan(&xisf(Strict), &stated), "bounds").is_empty());
        let float = document(
            Unit::new()
                .attached(
                    r#"<Image geometry="2:2:1" sampleFormat="Float32" bounds="1:0" {loc}/>"#,
                    vec![0; 16],
                )
                .build(),
        );
        assert_eq!(
            attribute(&plan(&xisf(Strict), &float), "bounds"),
            [REFUSED_CONF]
        );
        assert_eq!(
            attribute(&plan(&xisf(Lenient), &float), "bounds"),
            [NONCONF]
        );
    }

    /// A `String` in a `value` attribute and an alternate type spelling are corrected on the
    /// way out with no finding; how the source stored its blocks is not carried, and is no
    /// finding either.
    #[test]
    fn what_a_copy_corrects_and_does_not_carry() {
        let bytes = Unit::new()
            .attached(
                r#"<Image geometry="2:2:1" sampleFormat="UInt16" byteOrder="big" {loc}><Property id="S" type="String" value="abc"/><Property id="V" type="Byte" value="5"/><Property id="W" type="Vector" length="1" location="inline:base64">AAAAAAAAAAA=</Property></Image>"#,
                vec![0; 8],
            )
            .build();
        let mut document = document(bytes);
        assert_eq!(
            document.images()[0].properties()[1].property_type(),
            &PropertyType::UInt8
        );
        let headless = document.images_mut()[0].properties_mut();
        let fetched = BlockBytes::new(vec![0; 8], vector(1), ByteOrder::Little);
        headless[2] = headless[2].clone().with_bytes(fetched);
        for conformance in BOTH {
            let plan = plan(&xisf(conformance), &document);
            for at in 0..3 {
                assert!(on(&plan, Some(0), at).is_empty(), "{}", plan.report());
            }
            assert!(plan.is_lossless(), "{}", plan.report());
        }
    }

    /// Every position of `bytes`, described and read: the document and its samples.
    fn copy_of(bytes: Vec<u8>) -> (Document, Vec<astroframe::Samples>) {
        let mut reader = Reader::seekable(Cursor::new(bytes)).expect("constructs");
        let mut document = Document::new();
        let mut samples = Vec::new();
        while reader.next_image().expect("advances") {
            document
                .push_header(&reader.current_header().expect("advanced"))
                .expect("describes");
            samples.push(reader.read_samples().expect("samples"));
        }
        (document, samples)
    }

    /// The copy of `bytes` under `conformance`: its header text.
    fn copied(bytes: Vec<u8>, conformance: Conformance) -> String {
        let (document, samples) = copy_of(bytes);
        let plan = plan(&super::written::stated(conformance), &document);
        assert!(!plan.is_refused(), "{}", plan.report());
        let planned = plan.document().clone();
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        for image in &samples {
            writer.write_image(image.as_slice()).expect("writes");
        }
        let bytes = writer.finish().expect("finishes").0;
        common::xml::assert_xisf_header_parses(&bytes, &planned, "a copy");
        super::written::header(&bytes)
    }

    /// A copy writes what was parsed in the writer's spelling: a `String` from a `value`
    /// attribute as character data, a type's alternate name as the canonical one, a `bounds`
    /// text as the writer formats the two numbers; and an attribute the source omitted at its
    /// default is omitted again.
    #[test]
    fn a_copy_writes_the_parsed_value_in_the_writers_spelling() {
        let bytes = Unit::new()
            .attached(
                r#"<Image geometry="2:2:1" sampleFormat="UInt16" bounds="0.0:1.000E3" {loc}><Property id="S" type="String" value="abc"/><Property id="V" type="Byte" value="5"/></Image>"#,
                vec![0; 8],
            )
            .build();
        for conformance in BOTH {
            let text = copied(bytes.clone(), conformance);
            let image = super::written::images(&text)[0];
            assert!(image.contains(r#"bounds="0:1000""#), "{image}");
            for absent in [
                "colorSpace",
                "pixelStorage",
                "offset",
                "orientation",
                "byteOrder",
            ] {
                assert!(!image.contains(absent), "{absent}: {image}");
            }
            assert!(
                image.ends_with(concat!(
                    r#"<Property id="S" type="String">abc</Property>"#,
                    r#"<Property id="V" type="UInt8" value="5"/></Image>"#
                )),
                "{image}"
            );
        }
    }

    /// A source whose images share a keyword through `Reference`, and one whose second image
    /// is a root-level `Reference` to the first: written as independent images, each with its
    /// own pixel block and every shared element under each, with no `Reference` or `uid`.
    #[test]
    fn a_shared_element_is_written_once_per_image_and_references_are_flattened() {
        let shared = Unit::new()
            .xml(r#"<FITSKeyword uid="k" name="SHARED" value="1" comment="c"/>"#)
            .attached_blocks(
                concat!(
                    r#"<Image geometry="2:1:1" sampleFormat="UInt16" {loc}><Reference ref="k"/></Image>"#,
                    r#"<Image geometry="2:1:1" sampleFormat="UInt16" {loc1}><Reference ref="k"/></Image>"#
                ),
                vec![vec![1, 0, 2, 0], vec![3, 0, 4, 0]],
            )
            .build();
        let referenced = Unit::new()
            .attached(
                r#"<Image uid="im" geometry="2:1:1" sampleFormat="UInt16" {loc}><FITSKeyword name="OWN" value="2" comment=""/></Image>"#,
                vec![5, 0, 6, 0],
            )
            .xml(r#"<Reference ref="im"/>"#)
            .build();
        for (bytes, keyword) in [(shared, "SHARED"), (referenced, "OWN")] {
            for conformance in BOTH {
                let text = copied(bytes.clone(), conformance);
                assert!(
                    !text.contains("Reference") && !text.contains("uid="),
                    "{text}"
                );
                let images = super::written::images(&text);
                assert_eq!(images.len(), 2, "{text}");
                for image in &images {
                    let named = format!(r#"<FITSKeyword name="{keyword}""#);
                    assert_eq!(image.matches(&named).count(), 1, "{text}");
                }
                let locations: Vec<&str> = images
                    .iter()
                    .map(|i| i.split("location=\"").nth(1).expect("a location"))
                    .map(|l| &l[..l.find('"').expect("a quote")])
                    .collect();
                assert_ne!(locations[0], locations[1], "{text}");
            }
        }
    }

    /// A source with `Metadata` after an `Image`: the copy writes `Metadata` first, and each
    /// property scope rereads equal and in order.
    #[test]
    fn metadata_after_an_image_is_written_first() {
        let bytes = Unit::new()
            .attached(
                r#"<Image geometry="2:1:1" sampleFormat="UInt16" {loc}><Property id="I:P" type="String">image</Property></Image><Metadata><Property id="XISF:Title" type="String">doc</Property></Metadata>"#,
                vec![1, 0, 2, 0],
            )
            .build();
        let (source, _) = copy_of(bytes.clone());
        for conformance in BOTH {
            let text = copied(bytes.clone(), conformance);
            let metadata = text.find("<Metadata>").expect("Metadata");
            assert!(metadata < text.find("<Image ").expect("an image"), "{text}");
            assert!(text[metadata..].starts_with("<Metadata><Property id=\"XISF:CreationTime\""));
            assert!(
                text.contains(
                    r#"<Property id="XISF:Title" type="String">doc</Property></Metadata>"#
                )
            );
            let mut reader =
                Reader::seekable(Cursor::new(unit_of(&source, conformance))).expect("rereads");
            assert!(reader.next_image().expect("an image"));
            let reread =
                Document::from_header(&reader.current_header().expect("a header")).expect("ok");
            let ids = |d: &Document| -> Vec<String> {
                d.properties()
                    .iter()
                    .map(|p| p.id().to_owned())
                    .filter(|id| id == "XISF:Title")
                    .collect()
            };
            assert_eq!(ids(&reread), ids(&source));
            let image = |d: &Document| -> Vec<String> {
                d.images()[0]
                    .properties()
                    .iter()
                    .map(|p| p.id().to_owned())
                    .collect()
            };
            assert_eq!(image(&reread), image(&source));
        }
    }

    /// The creator statements and the creation time reread as stated, as `Metadata`
    /// properties; an unstated `creator_os` writes no `XISF:CreatorOS`; two writes with a
    /// stated time are byte-identical.
    #[test]
    fn the_creator_statements_reread_as_stated() {
        let document = Document::from(u8_image());
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let reread = |options: &WriteOptions| {
            let bytes = super::written::unit(options, &document);
            let mut reader = Reader::seekable(Cursor::new(bytes)).expect("reads");
            assert!(reader.next_image().expect("an image"));
            let header = reader.current_header().expect("a header");
            let value = |id: &str| {
                header.property(id).map(|p| match p.value() {
                    astroframe::PropertyValue::Text(t) => t.to_string(),
                    other => panic!("{id}: {other:?}"),
                })
            };
            (
                value("XISF:CreatorApplication"),
                value("XISF:CreationTime"),
                value("XISF:CreatorOS"),
            )
        };
        for conformance in BOTH {
            let stated = xisf(conformance)
                .with_creator_application("stacker 2.1")
                .with_creation_time(time)
                .with_creator_os("Haiku R1");
            assert_eq!(
                reread(&stated),
                (
                    Some("stacker 2.1".to_owned()),
                    Some("2001-09-09T01:46:40Z".to_owned()),
                    Some("Haiku R1".to_owned())
                )
            );
            let unstated = xisf(conformance).with_creation_time(time);
            assert_eq!(reread(&unstated).2, None);
            assert_eq!(
                super::written::unit(&stated, &document),
                super::written::unit(&stated, &document)
            );
        }
    }

    fn unit_of(document: &Document, conformance: Conformance) -> Vec<u8> {
        super::written::unit(&super::written::stated(conformance), document)
    }

    /// A unit ill formed for the target refuses as a skip class, `Unsupported`.
    #[test]
    fn an_ill_formed_source_refuses_as_a_skip() {
        let document = document(
            Unit::new()
                .attached(
                    r#"<Image geometry="2:2:1" sampleFormat="UInt16" colorSpace="RGB" {loc}/>"#,
                    vec![0; 8],
                )
                .build(),
        );
        let plan = plan(&xisf(Strict), &document);
        assert_eq!(attribute(&plan, "color_space"), [REFUSED_CONF]);
        assert_eq!(class(plan), "Unsupported");
    }
}

// ------------------------------------------------------------------ written units

mod written {
    use super::*;
    use astroframe::{SampleSlice, Samples};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    pub(super) const TIME: u64 = 1_700_000_000;

    pub(super) fn stated(conformance: Conformance) -> WriteOptions {
        xisf(conformance).with_creation_time(UNIX_EPOCH + Duration::from_secs(TIME))
    }

    /// Zero samples for `spec`, in its format.
    pub(super) fn zeros(spec: &ImageSpec) -> Samples {
        let n = (spec.width() * spec.height() * spec.channels()) as usize;
        match spec.sample_format() {
            SampleFormat::U8 => Samples::U8(vec![0; n]),
            SampleFormat::U16 => Samples::U16(vec![0; n]),
            SampleFormat::U32 => Samples::U32(vec![0; n]),
            SampleFormat::U64 => Samples::U64(vec![0; n]),
            SampleFormat::I16 => Samples::I16(vec![0; n]),
            SampleFormat::I32 => Samples::I32(vec![0; n]),
            SampleFormat::I64 => Samples::I64(vec![0; n]),
            SampleFormat::F32 => Samples::F32(vec![0.0; n]),
            SampleFormat::F64 => Samples::F64(vec![0.0; n]),
            other => panic!("no XISF image of {other:?}"),
        }
    }

    /// The unit `document` writes under `options`, zero samples supplied, its header parsed by
    /// `roxmltree` against the planned document.
    pub(super) fn unit(options: &WriteOptions, document: &Document) -> Vec<u8> {
        let plan = options.plan(document);
        assert!(!plan.is_refused(), "{}", plan.report());
        let planned = plan.document().clone();
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        for spec in planned.images() {
            writer.write_image(zeros(spec).as_slice()).expect("writes");
        }
        let bytes = writer.finish().expect("finishes").0;
        common::xml::assert_xisf_header_parses(&bytes, &planned, "a written decision");
        bytes
    }

    pub(super) fn header(bytes: &[u8]) -> String {
        let length = u32::from_le_bytes(bytes[8..12].try_into().expect("a length")) as usize;
        String::from_utf8(bytes[16..16 + length].to_vec()).expect("UTF-8")
    }

    /// The `Metadata` element, whole.
    fn metadata(text: &str) -> &str {
        let start = text.find("<Metadata>").expect("a Metadata element");
        let end = text.find("</Metadata>").expect("its end") + "</Metadata>".len();
        &text[start..end]
    }

    /// The `Image` elements, each whole, in order.
    pub(super) fn images(text: &str) -> Vec<&str> {
        text.match_indices("<Image ")
            .map(|(at, _)| {
                let rest = &text[at..];
                let open = &rest[..rest.find('>').expect("a start tag") + 1];
                if open.ends_with("/>") {
                    open
                } else {
                    &rest[..rest.find("</Image>").expect("an end tag") + "</Image>".len()]
                }
            })
            .collect()
    }

    /// The start tag of an `Image` element, with its `location` read off.
    fn start_tag(image: &str) -> (&str, (u64, u64)) {
        let tag = &image[..image.find('>').expect("a start tag") + 1];
        let location = tag
            .split("location=\"attachment:")
            .nth(1)
            .expect("a location");
        let mut parts = location[..location.find('"').expect("a quote")].split(':');
        let mut next = || {
            parts
                .next()
                .expect("a part")
                .parse::<u64>()
                .expect("decimal")
        };
        (tag, (next(), next()))
    }

    const VERSION: &str = concat!("astroframe ", env!("CARGO_PKG_VERSION"));

    /// § The Metadata element: one, first, the generated properties in the table's order,
    /// then the document's; `XISF:CreatorOS` only when stated; no `XISF:OutputHints`, and no
    /// `FITSKeyword` under it or at the root.
    #[test]
    fn metadata_comes_first_with_the_generated_properties_in_order() {
        let mut document = Document::from(u8_image());
        document
            .properties_mut()
            .push(text("XISF:Title", PropertyType::String, "T"));
        document.keywords_mut().push(lit("SHARED", "1"));
        for conformance in BOTH {
            let text = header(&unit(
                &stated(conformance).with_creator_os("os 1"),
                &document,
            ));
            assert_eq!(
                metadata(&text),
                format!(
                    concat!(
                        r#"<Metadata><Property id="XISF:CreationTime" type="TimePoint" value="2023-11-14T22:13:20Z"/>"#,
                        r#"<Property id="XISF:CreatorApplication" type="String">{v}</Property>"#,
                        r#"<Property id="XISF:CreatorModule" type="String">{v}</Property>"#,
                        r#"<Property id="XISF:CreatorOS" type="String">os 1</Property>"#,
                        r#"<Property id="XISF:Title" type="String">T</Property></Metadata>"#,
                    ),
                    v = VERSION
                )
            );
            assert_eq!(text.matches("<Metadata>").count(), 1);
            let first_image = text.find("<Image ").expect("an image");
            assert!(text.find("<Metadata>").expect("Metadata") < first_image);
            assert!(!text[..first_image].contains("<FITSKeyword"), "{text}");
            assert!(!text.contains("OutputHints"), "{text}");
            let unstated = header(&unit(&stated(conformance), &document));
            assert!(!unstated.contains("XISF:CreatorOS"), "{unstated}");
        }
    }

    /// The creation time: stated, it is written as given, truncated to the second, and two
    /// writes are byte-identical; unstated, it is the clock, read once by the opener, and never
    /// a fixed epoch. (A clock reading outside years 0000 to 9999 is clamped by the formatter,
    /// graded in `src/xisf/encode.rs`; a stated one outside them is refused by the plan.)
    #[test]
    fn the_creation_time_is_the_stated_one_or_the_clock() {
        let document = Document::from(u8_image());
        let at = |t: SystemTime| {
            let text = header(&unit(&xisf(Strict).with_creation_time(t), &document));
            let value = text
                .split(r#"type="TimePoint" value=""#)
                .nth(1)
                .expect("a time");
            value[..value.find('"').expect("a quote")].to_owned()
        };
        let time = UNIX_EPOCH + Duration::from_millis(TIME * 1000 + 999);
        assert_eq!(at(time), "2023-11-14T22:13:20Z");
        assert_eq!(at(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(
            unit(&stated(Strict), &document),
            unit(&stated(Strict), &document)
        );
        let before = SystemTime::now();
        let text = header(&unit(&xisf(Strict), &document));
        let after = SystemTime::now();
        let second = |t: SystemTime| t.duration_since(UNIX_EPOCH).expect("1970").as_secs();
        let candidates: Vec<String> = (second(before)..=second(after))
            .map(|s| at(UNIX_EPOCH + Duration::from_secs(s)))
            .collect();
        let value = text
            .split(r#"type="TimePoint" value=""#)
            .nth(1)
            .expect("a time");
        let value = &value[..value.find('"').expect("a quote")];
        assert!(
            candidates.iter().any(|c| c == value),
            "{value} not in {candidates:?}"
        );
    }

    /// Every attribute an image states off its default, in the fixed order, and its children in
    /// theirs; an image at every default writes `geometry`, `sampleFormat` and `location` only.
    #[test]
    fn image_attributes_and_children_in_their_order_and_only_off_default() {
        let mut every = image(SampleFormat::F32, 3, 2, 3);
        every.bounds = SampleRange::new(-0.0, 0.5);
        every.color_space = Some(ColorSpace::Rgb);
        every.image_type = Some(ImageType::Flat);
        every.offset = Some(-0.0);
        every.orientation = Some(Orientation::Rotate90Flip);
        every.id = Some(Arc::from("frame_1"));
        every.uuid = Some(Arc::from("0f8fad5b-d9cb-469f-a165-70867728950e"));
        every.cfa = Some(Cfa::new("RGGB", 2, 2).with_name("Bayer"));
        every.resolution = Some(Resolution::new(
            300.5,
            1.0 / 3.0,
            ResolutionUnit::Centimetre,
        ));
        let channels = DisplayChannels {
            red_gray: 0.25,
            green: 0.5,
            blue: 0.125,
            lightness: 1.0,
        };
        every.display_function = Some(DisplayFunction::default().with_midtones(channels));
        every.keywords_mut().push(lit("EXPTIME", "3.000E2"));
        every
            .properties_mut()
            .push(text("Instrument:Camera:Name", PropertyType::String, "cam"));
        let mut defaults = u8_image();
        defaults.color_space = Some(ColorSpace::Gray);
        defaults.pixel_storage = Some(PixelStorage::Planar);
        defaults.offset = Some(0.0);
        defaults.orientation = Some(Orientation::Identity);
        defaults.resolution = Some(Resolution::new(72.0, 72.0, ResolutionUnit::Inch));
        defaults.display_function = Some(DisplayFunction::default());
        let mut inch = u8_image();
        inch.resolution = Some(Resolution::new(96.0, 72.0, ResolutionUnit::Inch));
        let mut document = Document::from(every);
        document.push(defaults);
        document.push(inch);
        for conformance in BOTH {
            let text = header(&unit(&stated(conformance), &document));
            let images = images(&text);
            assert_eq!(images.len(), 3, "{text}");
            let (tag, (position, size)) = start_tag(images[0]);
            assert_eq!(size, 3 * 2 * 3 * 4);
            assert_eq!(
                tag,
                format!(
                    concat!(
                        r#"<Image geometry="3:2:3" sampleFormat="Float32" bounds="-0:0.5" colorSpace="RGB" "#,
                        r#"imageType="Flat" offset="-0" orientation="90;flip" id="frame_1" "#,
                        r#"uuid="0f8fad5b-d9cb-469f-a165-70867728950e" location="attachment:{}:72">"#
                    ),
                    position
                )
            );
            let children = &images[0][tag.len()..];
            assert_eq!(
                children,
                concat!(
                    r#"<FITSKeyword name="EXPTIME" value="3.000E2" comment=""/>"#,
                    r#"<Property id="Instrument:Camera:Name" type="String">cam</Property>"#,
                    r#"<ColorFilterArray pattern="RGGB" width="2" height="2" name="Bayer"/>"#,
                    r#"<Resolution horizontal="300.5" vertical="0.3333333333333333" unit="cm"/>"#,
                    r#"<DisplayFunction m="0.25:0.5:0.125:1" s="0:0:0:0" h="1:1:1:1" l="0:0:0:0" r="1:1:1:1"/>"#,
                    "</Image>"
                )
            );
            let (tag, (position, _)) = start_tag(images[1]);
            assert_eq!(
                images[1],
                format!(
                    r#"<Image geometry="4:3:1" sampleFormat="UInt8" location="attachment:{position}:12">"#
                ) + "</Image>",
                "{tag}"
            );
            assert!(
                images[2].contains(r#"<Resolution horizontal="96" vertical="72"/>"#),
                "{}",
                images[2]
            );
        }
    }

    /// The emitted layout: one line feed after the declaration and between root children,
    /// nothing else between tags, no comment, no processing instruction past the declaration,
    /// no `DOCTYPE`, and every attribute double-quoted.
    #[test]
    fn the_header_is_not_indented_and_holds_no_comment_or_doctype() {
        let mut spec = u8_image();
        spec.keywords_mut().push(lit("A", "1"));
        spec.properties_mut()
            .push(text("P:S", PropertyType::String, " spaced  text "));
        let mut document = Document::from(spec);
        document.push(u8_image());
        let text = header(&unit(&stated(Strict), &document));
        // A line feed after the declaration and between the root's children, and nowhere else.
        let lines: Vec<&str> = text.split('\n').collect();
        assert_eq!(lines.len(), 4, "{text}");
        assert!(lines[0].starts_with("<?xml ") && lines[0].ends_with("?>"));
        assert!(lines[1].starts_with("<xisf ") && lines[1].contains("><Metadata>"));
        assert!(lines[1].ends_with("</Metadata>"));
        assert!(lines[2].starts_with("<Image ") && lines[2].ends_with("</Image>"));
        assert!(lines[3].starts_with("<Image ") && lines[3].ends_with("</Image></xisf>"));
        assert!(!text.contains("<!--") && !text.contains("<!DOCTYPE"));
        assert_eq!(text.matches("<?").count(), 1);
        assert!(!text.contains("> <") && !text.contains(">\t<") && !text.contains("\r"));
        assert!(!text.contains("='"), "{text}");
        assert!(text.contains(r#"<Property id="P:S" type="String"> spaced  text </Property>"#));
    }

    /// § Keywords: every keyword one `FITSKeyword` of its image, the image's then the
    /// document's, under every image; `name`, `value`, `comment` always, in that order, the
    /// name unpadded, a string value in FITS form through the quoting routine the FITS writer
    /// uses, never padded, any other value as stated, commentary with an empty value, an
    /// absent comment empty. Structural copies and `END` are carried, at both scopes.
    #[test]
    fn keywords_are_fitskeyword_elements_in_fits_form() {
        let long = "abcdefghij".repeat(30);
        let mut spec = u8_image();
        let list = spec.keywords_mut();
        list.push(Keyword::string("OBJECT", "O'Brien").with_comment("who"));
        list.push(Keyword::string("SHORT", "ab"));
        list.push(lit("EXPTIME", "3.000E2"));
        list.push(Keyword::commentary("HISTORY", "calibrated"));
        list.push(Keyword::string("COMMENT", ""));
        list.push(Keyword::string("LONG", &long));
        list.push(lit("GAIN", "2").with_comment(&long));
        list.push(Keyword::commentary("COMMENT", &long));
        list.push(lit("BITPIX", "16"));
        list.push(lit("NAXIS1", "4"));
        list.push(Keyword::string("XTENSION", "IMAGE"));
        list.push(lit("END", ""));
        let mut document = Document::from(spec);
        document.push(u8_image());
        document
            .keywords_mut()
            .push(Keyword::string("ORIGIN", "doc").with_comment("c"));
        document.keywords_mut().push(lit("END", ""));
        for conformance in BOTH {
            let text = header(&unit(&stated(conformance), &document));
            let images = images(&text);
            let shared = concat!(
                r#"<FITSKeyword name="ORIGIN" value="'doc'" comment="c"/>"#,
                r#"<FITSKeyword name="END" value="" comment=""/>"#
            );
            let own = format!(
                concat!(
                    r#"<FITSKeyword name="OBJECT" value="'O''Brien'" comment="who"/>"#,
                    r#"<FITSKeyword name="SHORT" value="'ab'" comment=""/>"#,
                    r#"<FITSKeyword name="EXPTIME" value="3.000E2" comment=""/>"#,
                    r#"<FITSKeyword name="HISTORY" value="" comment="calibrated"/>"#,
                    "{null}",
                    r#"<FITSKeyword name="LONG" value="'{l}'" comment=""/>"#,
                    r#"<FITSKeyword name="GAIN" value="2" comment="{l}"/>"#,
                    r#"<FITSKeyword name="COMMENT" value="" comment="{l}"/>"#,
                    r#"<FITSKeyword name="BITPIX" value="16" comment=""/>"#,
                    r#"<FITSKeyword name="NAXIS1" value="4" comment=""/>"#,
                    r#"<FITSKeyword name="XTENSION" value="'IMAGE'" comment=""/>"#,
                    r#"<FITSKeyword name="END" value="" comment=""/>"#,
                ),
                l = long,
                // `COMMENT` with a value is a `Strict` rule; the null string is a value.
                null = if conformance == Lenient {
                    r#"<FITSKeyword name="COMMENT" value="''" comment=""/>"#
                } else {
                    ""
                }
            );
            let (tag, _) = start_tag(images[0]);
            assert!(
                images[0][tag.len()..].starts_with(&(own + shared)),
                "{conformance:?}: {}",
                images[0]
            );
            let (tag, _) = start_tag(images[1]);
            assert_eq!(&images[1][tag.len()..], format!("{shared}</Image>"));
            assert!(!text.contains("CONTINUE"));
        }
    }

    /// The string value of a `FITSKeyword` is the text the FITS writer puts between the quotes
    /// of a card, for a string the card does not pad.
    #[cfg(feature = "fits")]
    #[test]
    fn a_string_value_is_quoted_by_the_fits_writers_routine() {
        let quotes = "'".repeat(9);
        for value in ["O'Brien & co", &quotes, "a ' b '' c", "trailing    "] {
            let mut spec = u8_image();
            spec.keywords_mut().push(Keyword::string("KEY", value));
            let document = Document::from(spec);
            let text = header(&unit(&stated(Lenient), &document));
            let got = text
                .split(r#"name="KEY" value=""#)
                .nth(1)
                .expect("the keyword");
            let got = got[..got.find('"').expect("a quote")].replace("&amp;", "&");
            let fits = WriteOptions::new(Format::Fits)
                .with_creation_time(UNIX_EPOCH)
                .write(Vec::new(), &document, SampleSlice::U8(&[0; 12]))
                .expect("writes")
                .0;
            let card = fits
                .chunks(80)
                .find(|c| c.starts_with(b"KEY     = "))
                .expect("the card");
            let card = std::str::from_utf8(&card[10..]).expect("ASCII");
            assert!(card.starts_with(&got), "{value:?}: {got} against {card}");
        }
    }

    /// `BSCALE`, `BZERO` and `BLANK` beside flipped samples are not written; beside samples
    /// stored as given, they are text like any keyword.
    #[test]
    fn scaling_cards_beside_flipped_samples_are_not_written() {
        let cards = [lit("BSCALE", "1"), lit("BZERO", "32768"), lit("BLANK", "0")];
        let mut flipped = image(SampleFormat::I16, 2, 2, 1)
            .with_fits_scaling(1.0, 32768.0)
            .expect("a pair");
        flipped.keywords_mut().extend(cards.clone());
        let mut plain = image(SampleFormat::U16, 2, 2, 1);
        plain.keywords_mut().extend(cards);
        for conformance in BOTH {
            let text = header(&unit(
                &stated(conformance),
                &Document::from(flipped.clone()),
            ));
            for name in ["BSCALE", "BZERO", "BLANK"] {
                assert!(!text.contains(&format!(r#"name="{name}""#)), "{text}");
            }
            assert!(text.contains(r#"sampleFormat="UInt16""#), "{text}");
            let text = header(&unit(&stated(conformance), &Document::from(plain.clone())));
            for name in ["BSCALE", "BZERO", "BLANK"] {
                assert!(text.contains(&format!(r#"name="{name}""#)), "{text}");
            }
        }
    }

    /// § Properties: at the scope of its list; a `String` as character data in a start and an
    /// end tag, empty included; any other type's text in `value` as stated, never re-rendered;
    /// the canonical type name; `format` and `comment` when stated; `Processing:History` as
    /// stated.
    #[test]
    fn properties_are_written_at_their_scope_as_stated() {
        let mut spec = u8_image();
        let list = spec.properties_mut();
        list.push(text("P:Empty", PropertyType::String, ""));
        list.push(text("P:Float", PropertyType::Float64, "1.50"));
        list.push(text("P:Hex", PropertyType::Int32, "0x1A"));
        list.push(text("P:Alias", PropertyType::classify("Byte"), "7"));
        list.push(text("P:Complex", PropertyType::Complex64, "( 1 , -2.50 )"));
        list.push(
            text(
                "P:Time",
                PropertyType::TimePoint,
                "2026-01-01T00:00:00.5+01:00",
            )
            .with_format("ISO")
            .with_comment("start"),
        );
        list.push(text("Processing:History", PropertyType::String, "step 1"));
        let mut document = Document::from(spec);
        document
            .properties_mut()
            .push(text("XISF:Title", PropertyType::String, "doc").with_comment("c"));
        for conformance in BOTH {
            let text = header(&unit(&stated(conformance), &document));
            assert!(
                metadata(&text).ends_with(
                    r#"<Property id="XISF:Title" type="String" comment="c">doc</Property></Metadata>"#
                ),
                "{text}"
            );
            let image = images(&text)[0];
            let (tag, _) = start_tag(image);
            assert_eq!(
                &image[tag.len()..],
                concat!(
                    r#"<Property id="P:Empty" type="String"></Property>"#,
                    r#"<Property id="P:Float" type="Float64" value="1.50"/>"#,
                    r#"<Property id="P:Hex" type="Int32" value="0x1A"/>"#,
                    r#"<Property id="P:Alias" type="UInt8" value="7"/>"#,
                    r#"<Property id="P:Complex" type="Complex64" value="( 1 , -2.50 )"/>"#,
                    r#"<Property id="P:Time" type="TimePoint" value="2026-01-01T00:00:00.5+01:00" format="ISO" comment="start"/>"#,
                    r#"<Property id="Processing:History" type="String">step 1</Property>"#,
                    "</Image>"
                ),
                "{conformance:?}"
            );
        }
    }

    /// One `Image` per image in document order, and the pixel blocks after the header in the
    /// same order, contiguous, none shared.
    #[test]
    fn one_image_per_image_and_the_blocks_in_order() {
        let mut document = Document::from(image(SampleFormat::U8, 3, 1, 1));
        document.push(image(SampleFormat::U16, 2, 2, 1));
        document.push(image(SampleFormat::F64, 1, 1, 2));
        document.images_mut()[2].bounds = SampleRange::new(0.0, 1.0);
        let bytes = unit(&stated(Strict), &document);
        let text = header(&bytes);
        let blocks: Vec<(u64, u64)> = images(&text).iter().map(|i| start_tag(i).1).collect();
        assert_eq!(blocks.iter().map(|b| b.1).collect::<Vec<_>>(), [3, 8, 16]);
        assert!(blocks[0].0 >= 16 + text.len() as u64);
        assert_eq!(blocks[1].0, blocks[0].0 + 3);
        assert_eq!(blocks[2].0, blocks[1].0 + 8);
        assert_eq!(bytes.len() as u64, blocks[2].0 + 16);
        let formats: Vec<&str> = images(&text)
            .iter()
            .map(|i| {
                i.split(r#"sampleFormat=""#)
                    .nth(1)
                    .expect("a format")
                    .split('"')
                    .next()
                    .unwrap()
            })
            .collect();
        assert_eq!(formats, ["UInt8", "UInt16", "Float64"]);
    }

    /// A float image with no range under `Lenient` is written with no `bounds`: the writer
    /// never picks one, whatever the samples.
    #[test]
    fn a_float_image_with_no_range_has_no_bounds_under_lenient() {
        let document = Document::from(image(SampleFormat::F32, 2, 1, 1));
        let plan = stated(Lenient).plan(&document);
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        writer
            .write_image(SampleSlice::F32(&[-3.0, 7.5]))
            .expect("writes");
        let text = header(&writer.finish().expect("finishes").0);
        assert!(!text.contains("bounds="), "{text}");
    }

    /// An integer image: a stated range at the format default is written; none stated, none.
    #[test]
    fn a_stated_integer_range_at_the_default_is_written() {
        let mut spec = u8_image();
        spec.bounds = SampleRange::new(0.0, 255.0);
        for conformance in BOTH {
            let text = header(&unit(&stated(conformance), &Document::from(spec.clone())));
            assert!(text.contains(r#"bounds="0:255""#), "{text}");
            let text = header(&unit(&stated(conformance), &Document::from(u8_image())));
            assert!(!text.contains("bounds="), "{text}");
        }
    }

    /// No `uuid`, `imageType` or `id` is generated: an image that states none writes none.
    #[test]
    fn nothing_is_generated_for_an_image() {
        let mut spec = u8_image();
        spec.keywords_mut()
            .push(Keyword::string("IMAGETYP", "Light Frame"));
        let text = header(&unit(&stated(Strict), &Document::from(spec)));
        for name in [
            "uuid=",
            "imageType=",
            " id=",
            "ColorFilterArray",
            "Reference",
            "uid=",
        ] {
            assert!(!images(&text)[0].contains(name), "{name}: {text}");
        }
    }
}

/// A keyword named `COMMENT`, `HISTORY` or blank, of kind `Other`, whose value is empty or ASCII
/// blanks: written with its `value` as stated, and `Altered`, since the reader reports it as
/// commentary.
#[test]
fn a_commentary_name_of_kind_other_writes_its_value_as_stated() {
    for (name, value) in [("COMMENT", "  "), ("HISTORY", ""), ("", " ")] {
        let mut spec = u8_image();
        spec.keywords_mut().push(lit(name, value).with_comment("c"));
        let document = Document::from(spec);
        let plan = plan(&written::stated(Lenient), &document);
        // The reader reports it as commentary: the plan says so.
        assert!(
            on(&plan, Some(0), 0).contains(&ALTERED_TF),
            "{}",
            plan.report()
        );
        let text = written::header(&written::unit(&written::stated(Lenient), &document));
        let want = format!(r#"<FITSKeyword name="{name}" value="{value}" comment="c"/>"#);
        assert!(text.contains(&want), "{want} not in {text}");
    }
}

/// Commentary under a valid name other than `COMMENT`, `HISTORY` or `CONTINUE`: `value` empty,
/// the text in `comment`.
#[test]
fn commentary_under_another_valid_name_has_an_empty_value() {
    let mut spec = u8_image();
    spec.keywords_mut()
        .push(Keyword::commentary("NOTE", "text"));
    let document = Document::from(spec);
    let text = written::header(&written::unit(&written::stated(Lenient), &document));
    assert!(
        text.contains(r#"<FITSKeyword name="NOTE" value="" comment="text"/>"#),
        "{text}"
    );
}

/// The block settings as a written unit stores them: the codec spellings, the shuffle dropped
/// for one-byte samples, the level property, and the raw fallback of a block that did not
/// shrink. Random samples are the fallback's fixture: no encoder shrinks them.
mod compressed {
    use super::written::{header, images, stated};
    use super::*;
    use astroframe::{SampleSlice, WriteReport};

    fn zlib() -> Compression {
        Compression::new(Codec::Zlib)
    }

    /// Bytes no encoder shrinks, from a xorshift stream.
    fn random(n: usize, seed: u64) -> Vec<u16> {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u16
            })
            .collect()
    }

    /// Samples every encoder shrinks.
    fn ramp(n: usize) -> Vec<u16> {
        (0..n).map(|i| (i / 4) as u16).collect()
    }

    fn le(samples: &[u16]) -> Vec<u8> {
        samples.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// `document` written under `compression` with `samples`, its header parsed by `roxmltree`:
    /// the bytes, the plan's findings and the final report.
    fn write(
        compression: Option<Compression>,
        document: &Document,
        samples: &[SampleSlice<'_>],
    ) -> (Vec<u8>, Vec<Finding>, WriteReport) {
        let mut options = stated(Strict);
        if let Some(compression) = compression {
            options = options.with_compression(compression);
        }
        let plan = options.plan(document);
        assert!(!plan.is_refused(), "{}", plan.report());
        let planned = plan.document().clone();
        let findings = plan.report().findings().to_vec();
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        for image in samples {
            writer.write_image(*image).expect("writes");
        }
        let (bytes, report) = writer.finish().expect("finishes");
        common::xml::assert_xisf_header_parses(&bytes, &planned, "a compressed decision");
        (bytes, findings, report)
    }

    /// The `compression` attribute of each `Image`, in order.
    fn codings(text: &str) -> Vec<Option<String>> {
        images(text)
            .iter()
            .map(|image| {
                let tag = &image[..image.find('>').expect("a start tag")];
                assert!(!tag.contains("subblocks="), "{tag}");
                tag.split(" compression=\"")
                    .nth(1)
                    .map(|rest| rest[..rest.find('"').expect("a quote")].to_owned())
            })
            .collect()
    }

    /// The stored bytes of attachment `i`.
    fn block(bytes: &[u8], text: &str, i: usize) -> Vec<u8> {
        let image = images(text)[i];
        let location = image
            .split("location=\"attachment:")
            .nth(1)
            .expect("attached");
        let location = &location[..location.find('"').expect("a quote")];
        let (position, size) = location.split_once(':').expect("position:size");
        let (position, size): (usize, usize) = (
            position.parse().expect("decimal"),
            size.parse().expect("decimal"),
        );
        bytes[position..position + size].to_vec()
    }

    fn property<'a>(text: &'a str, id: &str) -> Option<&'a str> {
        let at = text.find(&format!("<Property id=\"{id}\""))?;
        let rest = &text[at..];
        Some(
            &rest[..rest
                .find("/>")
                .into_iter()
                .chain(rest.find("</Property>"))
                .min()?],
        )
    }

    /// What `finish` added to the plan's findings.
    fn added<'a>(plan: &[Finding], report: &'a WriteReport) -> &'a [Finding] {
        let all = report.findings();
        assert!(
            all[..plan.len()] == *plan,
            "finish moved the plan's findings"
        );
        &all[plan.len()..]
    }

    /// The `Note`, `WriterOwned`, on image `i`'s `compression` setting.
    fn fallback_note(f: &Finding, i: usize) -> bool {
        f.effect() == Effect::Note
            && f.cause() == Some(Cause::WriterOwned)
            && f.subject() == Subject::Setting("compression")
            && f.image() == Some(i)
    }

    /// Each codec is written under its own name, `+sh` when shuffled: fast LZ4 is `lz4`, and
    /// never `lz4hc`, which the writer has no encoder for.
    #[test]
    fn each_codec_is_written_under_its_own_spelling() {
        let document = Document::from(image(SampleFormat::U16, 5, 3, 1));
        let samples = ramp(15);
        for (codec, name) in [(Codec::Zlib, "zlib"), (Codec::Lz4, "lz4")] {
            for shuffle in [false, true] {
                let compression = Compression::new(codec).with_shuffle(shuffle);
                let (bytes, _, _) =
                    write(Some(compression), &document, &[SampleSlice::U16(&samples)]);
                let text = &header(&bytes);
                let want = match shuffle {
                    true => format!("{name}+sh:30:2"),
                    false => format!("{name}:30"),
                };
                assert_eq!(codings(text), [Some(want)], "{text}");
                assert!(!text.contains("lz4hc"), "{text}");
            }
        }
    }

    /// A one-byte image drops the shuffle and is stored under the plain name, the other images
    /// of the unit keeping theirs; `XISF:CompressionCodecs` lists the spellings stored, in order
    /// of first use, and one `XISF:CompressionLevel` stands for both.
    #[test]
    fn one_byte_samples_drop_the_shuffle_image_by_image() {
        let bytes8: Vec<u8> = (0..1024).map(|i| (i / 32) as u8).collect();
        let samples16 = ramp(512);
        let shuffled = zlib().with_shuffle(true);
        let mut first_u8 = Document::from(image(SampleFormat::U8, 64, 16, 1));
        first_u8.push(image(SampleFormat::U16, 32, 16, 1));
        let (bytes, _, report) = write(
            Some(shuffled),
            &first_u8,
            &[SampleSlice::U8(&bytes8), SampleSlice::U16(&samples16)],
        );
        let text = &header(&bytes);
        assert_eq!(
            codings(text),
            [
                Some("zlib:1024".to_owned()),
                Some("zlib+sh:1024:2".to_owned())
            ]
        );
        assert!(
            property(text, "XISF:CompressionCodecs").is_some_and(|p| p.ends_with(">zlib,zlib+sh")),
            "{text}"
        );
        assert_eq!(text.matches("XISF:CompressionLevel").count(), 1, "{text}");
        assert!(
            !report.images()[0]
                .compression()
                .expect("compressed")
                .shuffle
        );
        assert!(
            report.images()[1]
                .compression()
                .expect("compressed")
                .shuffle
        );
        let mut first_u16 = Document::from(image(SampleFormat::U16, 32, 16, 1));
        first_u16.push(image(SampleFormat::U8, 64, 16, 1));
        let (bytes, _, _) = write(
            Some(shuffled),
            &first_u16,
            &[SampleSlice::U16(&samples16), SampleSlice::U8(&bytes8)],
        );
        assert!(
            property(&header(&bytes), "XISF:CompressionCodecs")
                .is_some_and(|p| p.ends_with(">zlib+sh,zlib")),
            "{}",
            header(&bytes)
        );
    }

    /// An unshuffled block in which nothing shrank, on every codec: no `compression`, no
    /// `subblocks`, its plain bytes, a `Note` on its image appended at `finish` and its
    /// `compression()` then `None`; and no write error, whatever the encoder made of it. Its
    /// neighbour, which shrank, is compressed: nothing decided for one image is reused for the
    /// next. A unit whose blocks are all stored plain has neither generated property.
    #[test]
    fn an_unshuffled_block_that_does_not_shrink_is_stored_plain() {
        let noise = random(15, 1);
        let samples = ramp(15);
        for codec in [Codec::Zlib, Codec::Lz4] {
            let mut document = Document::from(image(SampleFormat::U16, 5, 3, 1));
            document.push(image(SampleFormat::U16, 5, 3, 1));
            let (bytes, plan, report) = write(
                Some(Compression::new(codec)),
                &document,
                &[SampleSlice::U16(&noise), SampleSlice::U16(&samples)],
            );
            let text = &header(&bytes);
            let stated = codings(text);
            assert_eq!(stated[0], None, "{codec:?}: {text}");
            assert!(stated[1].is_some(), "{codec:?}: {text}");
            assert_eq!(block(&bytes, text, 0), le(&noise), "{codec:?}");
            let notes = added(&plan, &report);
            assert_eq!(notes.len(), 1, "{codec:?}: {report}");
            assert!(fallback_note(&notes[0], 0), "{codec:?}: {report}");
            assert_eq!(report.images()[0].compression(), None, "{codec:?}");
            assert_eq!(report.images()[0].stored_bytes(), Some(30), "{codec:?}");
            assert!(report.images()[1].compression().is_some(), "{codec:?}");
            assert!(report.images()[1].stored_bytes().is_some_and(|n| n < 30));

            let (bytes, plan, report) = write(
                Some(Compression::new(codec)),
                &Document::from(image(SampleFormat::U16, 5, 3, 1)),
                &[SampleSlice::U16(&noise)],
            );
            let text = &header(&bytes);
            assert_eq!(codings(text), [None], "{codec:?}: {text}");
            assert!(!text.contains("XISF:Compression"), "{codec:?}: {text}");
            assert!(fallback_note(&added(&plan, &report)[0], 0));
        }
    }

    /// A property block takes an unshuffled pixel block's stored form: one that does not shrink
    /// is stored as given with neither `compression` nor `subblocks`, and a split one stores
    /// each subblock that did not shrink raw, with an equal pair, beside one that did.
    #[test]
    fn a_property_block_takes_the_raw_fallback_of_an_unshuffled_block() {
        let noise = le(&random(100, 3));
        let mut split = noise.clone();
        split.extend(le(&ramp(50)));
        let mut spec = image(SampleFormat::U16, 5, 3, 1);
        spec.properties_mut().extend([
            bytes("P:Noise", PropertyType::UI8Vector, &noise, vector(200)),
            bytes("P:Split", PropertyType::UI8Vector, &split, vector(300)),
        ]);
        let document = Document::from(spec);
        let samples = ramp(15);
        for codec in [Codec::Zlib, Codec::Lz4] {
            let compression = Compression::new(codec).with_subblocks(Subblocks::Bytes(100));
            let (bytes, _, _) = write(Some(compression), &document, &[SampleSlice::U16(&samples)]);
            let text = &header(&bytes);
            let plain = property(text, "P:Noise").expect("written");
            assert!(!plain.contains("compression="), "{codec:?}: {plain}");
            assert!(!plain.contains("subblocks="), "{codec:?}: {plain}");
            let (position, size) = attachment(plain);
            assert_eq!(bytes[position..position + size], noise[..], "{codec:?}");
            let cut = property(text, "P:Split").expect("written");
            let name = codec.as_str();
            assert!(
                cut.contains(&format!("compression=\"{name}:300\"")),
                "{cut}"
            );
            let pairs = cut.split("subblocks=\"").nth(1).expect("subblocks");
            let pairs = &pairs[..pairs.find('"').expect("a quote")];
            let pairs: Vec<&str> = pairs.split(':').collect();
            assert_eq!(pairs[..2], ["100,100", "100,100"], "{codec:?}: {cut}");
            let (c, u) = pairs[2].split_once(',').expect("c,u");
            assert_eq!(u, "100");
            assert!(c.parse::<u64>().expect("decimal") < 100, "{codec:?}: {cut}");
        }
    }

    /// The `position:size` of an attached element.
    fn attachment(element: &str) -> (usize, usize) {
        let location = element
            .split("location=\"attachment:")
            .nth(1)
            .expect("attached");
        let location = &location[..location.find('"').expect("a quote")];
        let (position, size) = location.split_once(':').expect("position:size");
        (
            position.parse().expect("decimal"),
            size.parse().expect("decimal"),
        )
    }

    /// A shuffled block in which nothing shrank keeps its `compression`, is stored at its own
    /// length in shuffled order, the order the attribute says, and is never rewritten in
    /// natural order; a `Note` on its image is appended at `finish`, and `compression()` stays
    /// `Some`.
    #[test]
    fn a_shuffled_block_that_does_not_shrink_keeps_its_compression() {
        let noise = random(15, 2);
        for codec in [Codec::Zlib, Codec::Lz4] {
            let (bytes, plan, report) = write(
                Some(Compression::new(codec).with_shuffle(true)),
                &Document::from(image(SampleFormat::U16, 5, 3, 1)),
                &[SampleSlice::U16(&noise)],
            );
            let text = &header(&bytes);
            let name = codec.as_str();
            assert_eq!(codings(text), [Some(format!("{name}+sh:30:2"))]);
            let natural = le(&noise);
            let shuffled: Vec<u8> = (0..2)
                .flat_map(|k| natural.iter().skip(k).step_by(2).copied())
                .collect();
            assert_eq!(block(&bytes, text, 0), shuffled, "{codec:?}");
            let notes = added(&plan, &report);
            assert_eq!(notes.len(), 1, "{codec:?}: {report}");
            assert!(fallback_note(&notes[0], 0), "{codec:?}: {report}");
            assert!(report.images()[0].compression().is_some());
            assert_eq!(report.images()[0].stored_bytes(), Some(30));
        }
    }

    /// `XISF:CompressionLevel` is written with the level in force, the default one included,
    /// on §11.4.2's scale: `12` for zlib's default of 1, the same bytes as a level of 1 stated.
    /// LZ4 has no levels and no property.
    #[test]
    fn the_level_in_force_is_written_whether_or_not_stated() {
        let document = Document::from(image(SampleFormat::U16, 5, 3, 1));
        let samples = ramp(15);
        let one = |c: Compression| write(Some(c), &document, &[SampleSlice::U16(&samples)]).0;
        let default = one(zlib());
        assert!(
            property(&header(&default), "XISF:CompressionLevel")
                .is_some_and(|p| p.contains("type=\"Int32\" value=\"12\"")),
            "{}",
            header(&default)
        );
        assert!(
            default == one(zlib().with_level(1)),
            "the default is level 1"
        );
        let nine = one(zlib().with_level(9));
        assert!(
            property(&header(&nine), "XISF:CompressionLevel")
                .is_some_and(|p| p.contains("value=\"100\""))
        );
        let lz4 = one(Compression::new(Codec::Lz4));
        assert!(!header(&lz4).contains("XISF:CompressionLevel"));
        assert!(property(&header(&lz4), "XISF:CompressionCodecs").is_some());
    }

    /// A level of `None` is resolved once, by the plan, and every use of the level takes the
    /// plan's resolution: the plan of a codec's default level and the plan stating the level its
    /// report resolved find the same notes, the zstd window note included, state the same
    /// residency on every sink and supply, and write the same bytes, `XISF:CompressionLevel`
    /// included. A default resolved a second time, by the header, the window or the encoder
    /// state, parts them the day it differs from the plan's.
    #[test]
    fn a_default_level_is_used_as_the_plan_resolved_it() {
        use astroframe::{SinkKind, Supply};
        let document = Document::from(image(SampleFormat::U16, 5, 3, 1));
        let samples = ramp(15);
        // A cap under every window, so that the window note states the window in force.
        let options = |c: Compression| {
            stated(Strict)
                .with_compression(c)
                .with_limits(limits(|l| l.zstd_window_bytes = 1))
        };
        for codec in [Codec::Zstd, Codec::Zlib] {
            let default = options(Compression::new(codec)).plan(&document);
            let resolved = default.report().images()[0]
                .compression()
                .and_then(|c| c.level)
                .expect("a level resolved");
            let stated = options(Compression::new(codec).with_level(resolved)).plan(&document);
            let notes = |plan: &WritePlan| {
                let findings = plan.report().findings().iter();
                findings.map(|f| f.detail().to_owned()).collect::<Vec<_>>()
            };
            assert_eq!(notes(&default), notes(&stated), "{codec:?}");
            if codec == Codec::Zstd {
                assert!(
                    notes(&default)
                        .iter()
                        .any(|n| n.contains("zstd_window_bytes")),
                    "{}",
                    default.report()
                );
            }
            for sink in [SinkKind::Seekable, SinkKind::Sequential] {
                for supply in [Supply::Whole, Supply::Runs] {
                    assert_eq!(
                        default.residency(sink, supply),
                        stated.residency(sink, supply),
                        "{codec:?} {sink:?} {supply:?}"
                    );
                }
            }
            // A zstd plan is refused in a build without `libzstd`.
            if default.is_refused() {
                continue;
            }
            let one = |c: Compression| write(Some(c), &document, &[SampleSlice::U16(&samples)]).0;
            let bytes = one(Compression::new(codec));
            assert!(
                bytes == one(Compression::new(codec).with_level(resolved)),
                "{codec:?}: {}",
                header(&bytes)
            );
        }
    }

    /// Without compression a block has no `compression` attribute, and nothing is reported on
    /// the setting.
    #[test]
    fn no_compression_asked_is_no_attribute_and_no_finding() {
        let samples = ramp(15);
        let (bytes, plan, report) = write(
            None,
            &Document::from(image(SampleFormat::U16, 5, 3, 1)),
            &[SampleSlice::U16(&samples)],
        );
        let text = &header(&bytes);
        assert_eq!(codings(text), [None]);
        assert!(!text.contains("XISF:Compression"));
        assert!(added(&plan, &report).is_empty());
        assert!(
            report
                .findings()
                .iter()
                .all(|f| f.subject() != Subject::Setting("compression"))
        );
        assert_eq!(report.images()[0].compression(), None);
    }
}

/// The digests as a written unit states them: over the block as stored, on `Image`, under the
/// primary names of Table 9 in lowercase Base16, and on every block or on none. Each digest is
/// recomputed here by `tests/common/xisf.rs`, which calls the hash crates directly.
#[cfg(feature = "checksum")]
mod checksummed {
    use super::written::{header, images, stated};
    use super::*;
    use astroframe::SampleSlice;

    /// Each algorithm, its primary name, and the length of its Base16 digest.
    const ALGORITHMS: [(Checksum, &str, usize); 5] = [
        (Checksum::Sha1, "sha-1", 40),
        (Checksum::Sha256, "sha-256", 64),
        (Checksum::Sha512, "sha-512", 128),
        (Checksum::Sha3_256, "sha3-256", 64),
        (Checksum::Sha3_512, "sha3-512", 128),
    ];

    /// Bytes no encoder shrinks, from a xorshift stream.
    fn random(n: usize) -> Vec<u16> {
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        (0..n)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u16
            })
            .collect()
    }

    /// `document` written under `options` with `samples` for each image, its header parsed by
    /// `roxmltree`.
    fn write(options: &WriteOptions, document: &Document, samples: &[Vec<u16>]) -> Vec<u8> {
        let plan = options.plan(document);
        assert!(!plan.is_refused(), "{}", plan.report());
        let planned = plan.document().clone();
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        for image in samples {
            writer.write_image(SampleSlice::U16(image)).expect("writes");
        }
        let bytes = writer.finish().expect("finishes").0;
        common::xml::assert_xisf_header_parses(&bytes, &planned, "a checksum decision");
        bytes
    }

    /// The start tag of each `Image`, and the bytes its `location` stores.
    fn blocks<'a>(bytes: &'a [u8], text: &'a str) -> Vec<(&'a str, &'a [u8])> {
        images(text)
            .into_iter()
            .map(|image| {
                let tag = &image[..image.find('>').expect("a start tag")];
                let location = tag
                    .split("location=\"attachment:")
                    .nth(1)
                    .expect("attached");
                let location = &location[..location.find('"').expect("a quote")];
                let (position, size) = location.split_once(':').expect("position:size");
                let (position, size): (usize, usize) = (
                    position.parse().expect("decimal"),
                    size.parse().expect("decimal"),
                );
                (tag, &bytes[position..position + size])
            })
            .collect()
    }

    fn two_images() -> (Document, Vec<Vec<u16>>) {
        let mut document = Document::from(image(SampleFormat::U16, 40, 30, 1));
        document.push(image(SampleFormat::U16, 20, 10, 3));
        (document, vec![random(1200), vec![7; 600]])
    }

    /// The names are Table 9's primary spellings, the digest lowercase Base16 of the right
    /// length, and `XISF:ChecksumAlgorithms` is the name, whatever the algorithm.
    #[test]
    fn the_names_are_the_primary_spellings_and_the_digest_is_lowercase_base16() {
        let (document, samples) = two_images();
        for (checksum, name, length) in ALGORITHMS {
            let bytes = write(&stated(Strict).with_checksum(checksum), &document, &samples);
            let text = header(&bytes);
            for (i, (tag, _)) in blocks(&bytes, &text).iter().enumerate() {
                let value = tag.split(" checksum=\"").nth(1).expect("a checksum");
                let value = &value[..value.find('"').expect("a quote")];
                let (algorithm, digest) = value.split_once(':').expect("name:digest");
                assert_eq!(algorithm, name, "image {i}");
                assert_eq!(digest.len(), length, "{name}: image {i}");
                assert!(
                    digest
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                    "{name}: {digest}"
                );
            }
            assert!(
                text.contains(&format!(
                    "<Property id=\"XISF:ChecksumAlgorithms\" type=\"String\">{name}</Property>"
                )),
                "{text}"
            );
        }
    }

    /// The digest covers the block exactly as stored: plain bytes, a compressed block, and a
    /// split one whose subblocks are partly compressed and partly raw, concatenated in order,
    /// never the samples before compression.
    #[test]
    fn the_checksum_covers_the_block_as_stored() {
        let document = Document::from(image(SampleFormat::U16, 24, 16, 1));
        // Two incompressible subblocks of 256 bytes stored raw, then one that compresses.
        let mut samples = random(256);
        samples.extend((0..128u16).map(|i| i / 4));
        let split = Compression::new(Codec::Zlib).with_subblocks(Subblocks::Bytes(256));
        let cases = [
            ("plain", None),
            ("zlib", Some(Compression::new(Codec::Zlib))),
            (
                "lz4, shuffled",
                Some(Compression::new(Codec::Lz4).with_shuffle(true)),
            ),
            ("zlib, split", Some(split)),
        ];
        for (what, compression) in cases {
            let mut options = stated(Strict).with_checksum(Checksum::Sha256);
            if let Some(compression) = compression {
                options = options.with_compression(compression);
            }
            let bytes = write(&options, &document, std::slice::from_ref(&samples));
            let text = header(&bytes);
            let block = &blocks(&bytes, &text)[0];
            let want = common::digest::checksum_attr("sha-256", block.1);
            assert!(block.0.contains(&format!(" {want}")), "{what}: {}", block.0);
            if let Some(compression) = compression {
                assert!(block.1.len() < 768, "{what}: the block shrank");
                let raw: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
                let over_samples = common::digest::checksum_attr("sha-256", &raw);
                assert!(
                    !block.0.contains(&format!(" {over_samples}")),
                    "{what}: a digest of the samples, not the stored block ({compression:?})"
                );
            }
        }
        // The split case stores pairs of its raw and compressed subblocks.
        let options = stated(Strict)
            .with_checksum(Checksum::Sha256)
            .with_compression(split);
        let bytes = write(&options, &document, std::slice::from_ref(&samples));
        let text = header(&bytes);
        let pairs = stated_pairs(&text);
        assert_eq!(pairs[..2], [(256, 256), (256, 256)], "{pairs:?}");
        assert!(pairs.len() == 3 && pairs[2].0 < 256, "{pairs:?}");
    }

    /// The `subblocks` pairs of the first `Image`.
    fn stated_pairs(text: &str) -> Vec<(u64, u64)> {
        let tag = &images(text)[0];
        let list = tag.split(" subblocks=\"").nth(1).expect("subblocks");
        list[..list.find('"').expect("a quote")]
            .split(':')
            .map(|pair| {
                let (c, u) = pair.split_once(',').expect("c,u");
                (c.parse().expect("decimal"), u.parse().expect("decimal"))
            })
            .collect()
    }

    /// Every block carries one, on its `Image` element, in a unit of several images, plain or
    /// compressed; no `Data` child holds a digest, and an unchecksummed unit has neither
    /// attribute nor property.
    #[test]
    fn every_block_carries_a_digest_on_its_image_and_none_is_asked_for_by_default() {
        let (document, samples) = two_images();
        let zlib = Compression::new(Codec::Zlib).with_shuffle(true);
        for compression in [None, Some(zlib)] {
            let mut options = stated(Strict).with_checksum(Checksum::Sha1);
            let mut plain = stated(Strict);
            if let Some(compression) = compression {
                options = options.with_compression(compression);
                plain = plain.with_compression(compression);
            }
            let bytes = write(&options, &document, &samples);
            let text = header(&bytes);
            let held = blocks(&bytes, &text);
            assert_eq!(held.len(), 2);
            for (i, (tag, stored)) in held.iter().enumerate() {
                let want = common::digest::checksum_attr("sha-1", stored);
                assert!(
                    tag.contains(&format!(" {want}")),
                    "{compression:?}: image {i}: {tag}"
                );
            }
            assert!(!text.contains("<Data"), "{text}");
            let bytes = write(&plain, &document, &samples);
            let text = header(&bytes);
            assert!(!text.contains("checksum"), "{text}");
            assert!(!text.contains("ChecksumAlgorithms"), "{text}");
        }
    }

    /// The start tag of the property `id`.
    fn property_tag<'a>(text: &'a str, id: &str) -> &'a str {
        let at = text
            .find(&format!("<Property id=\"{id}\""))
            .unwrap_or_else(|| panic!("{id} is not written: {text}"));
        &text[at..at + text[at..].find('>').expect("a start tag")]
    }

    /// The element of the property `id`, start tag to end; an embedded block's `compression`
    /// is on its `Data` child, as a pixel block's is.
    fn property_element<'a>(text: &'a str, id: &str) -> &'a str {
        let tag = property_tag(text, id);
        let at = text.find(tag).expect("the tag");
        match tag.ends_with('/') {
            true => tag,
            false => &text[at..at + text[at..].find("</Property>").expect("an end tag")],
        }
    }

    /// Every block-valued property of image 0 of `bytes`, fetched, as (identifier, bytes).
    #[cfg(feature = "read")]
    fn fetched(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut reader = astroframe::Reader::seekable(std::io::Cursor::new(bytes)).expect("reads");
        assert!(reader.next_image().expect("walks"));
        let header = reader.current_header().expect("a header");
        let mut list: Vec<_> = header.properties().iter().cloned().collect();
        reader
            .read_property_blocks(&mut list)
            .expect("every digest verifies");
        list.iter()
            .filter_map(|p| {
                let bytes = p.value().as_bytes()?;
                Some((p.id().to_owned(), bytes.as_slice().to_vec()))
            })
            .collect()
    }

    /// The checksum row with property blocks: in each location, plain and compressed, every
    /// block the writer stores carries a digest over its stored bytes on its own `Image` or
    /// `Property` element and never on a `Data` child. An attached, an embedded and an inline
    /// property block, and the empty vector, whose digest is over zero bytes and which carries
    /// no `compression` under a codec.
    #[test]
    fn the_checksum_is_on_image_or_property_in_every_location() {
        let large: Vec<u8> = (0..200u32).map(|i| (i / 8) as u8).collect();
        let small: Vec<u8> = (1..=8).collect();
        let mut spec = image(SampleFormat::U16, 4, 3, 1);
        spec.properties_mut().extend([
            bytes("P:Large", PropertyType::UI8Vector, &large, vector(200)),
            bytes("P:Small", PropertyType::UI8Vector, &small, vector(8)),
            bytes("P:Empty", PropertyType::UI8Vector, &[], vector(0)),
        ]);
        let document = Document::from(spec);
        let samples = vec![random(12)];
        let locations = [
            BlockLocation::Attachment,
            BlockLocation::EmbeddedBase64,
            BlockLocation::EmbeddedBase16,
        ];
        for location in locations {
            for compression in [None, Some(Compression::new(Codec::Zlib))] {
                let what = format!("{location:?}, {compression:?}");
                let mut options = stated(Strict)
                    .with_checksum(Checksum::Sha256)
                    .with_location(location)
                    .with_max_inline_block_bytes(16);
                if let Some(compression) = compression {
                    options = options.with_compression(compression);
                }
                let bytes = write(&options, &document, &samples);
                let text = header(&bytes);
                let image = images(&text)[0];
                let tag = &image[..image.find('>').expect("a start tag")];
                assert!(tag.contains(" checksum=\"sha-256:"), "{what}: {tag}");
                for data in text.split("<Data").skip(1) {
                    let tag = &data[..data.find('>').expect("a start tag")];
                    assert!(!tag.contains("checksum"), "{what}: <Data{tag}>");
                }
                for (id, stored) in [("P:Large", &large), ("P:Small", &small)] {
                    let tag = property_tag(&text, id);
                    assert!(tag.contains(" checksum=\"sha-256:"), "{what}: {tag}");
                    if !property_element(&text, id).contains(" compression=") {
                        let want = common::digest::checksum_attr("sha-256", stored);
                        assert!(tag.contains(&want), "{what}: {tag}");
                    }
                }
                let large_tag = property_tag(&text, "P:Large");
                let large_element = property_element(&text, "P:Large");
                assert_eq!(
                    large_element.contains(" compression=\"zlib:200\""),
                    compression.is_some(),
                    "{what}: {large_element}"
                );
                if location == BlockLocation::Attachment {
                    let at = large_tag
                        .split("location=\"attachment:")
                        .nth(1)
                        .expect("attached");
                    let at = &at[..at.find('"').expect("a quote")];
                    let (position, size) = at.split_once(':').expect("position:size");
                    let (position, size): (usize, usize) = (
                        position.parse().expect("decimal"),
                        size.parse().expect("decimal"),
                    );
                    let want = common::digest::checksum_attr("sha-256", &bytes[position..][..size]);
                    assert!(large_tag.contains(&want), "{what}: {large_tag}");
                }
                let empty = property_tag(&text, "P:Empty");
                let over_nothing = common::digest::checksum_attr("sha-256", &[]);
                assert!(empty.contains(&over_nothing), "{what}: {empty}");
                assert!(!empty.contains("compression"), "{what}: {empty}");
                #[cfg(feature = "read")]
                assert_eq!(
                    fetched(&bytes),
                    [
                        ("P:Large".to_owned(), large.clone()),
                        ("P:Small".to_owned(), small.clone()),
                        ("P:Empty".to_owned(), vec![]),
                    ],
                    "{what}"
                );
            }
        }
    }

    /// An inline property block is encoded as an embedded one is, Base64 or Base16 by
    /// `location`, and keeps `compression`, `subblocks` and `checksum` on its own element.
    #[test]
    fn an_inline_block_keeps_its_coding_and_digest_on_its_element() {
        let block: Vec<u8> = (0..64u32).map(|i| (i / 16) as u8).collect();
        let mut spec = image(SampleFormat::U16, 4, 3, 1);
        spec.properties_mut().push(bytes(
            "P:Inline",
            PropertyType::UI8Vector,
            &block,
            vector(64),
        ));
        let document = Document::from(spec);
        let compression = Compression::new(Codec::Zlib).with_subblocks(Subblocks::Bytes(32));
        for (location, form) in [
            (BlockLocation::Attachment, "inline:base64"),
            (BlockLocation::EmbeddedBase64, "inline:base64"),
            (BlockLocation::EmbeddedBase16, "inline:hex"),
        ] {
            let options = stated(Strict)
                .with_checksum(Checksum::Sha1)
                .with_compression(compression)
                .with_location(location)
                .with_max_inline_block_bytes(64);
            let bytes = write(&options, &document, &[random(12)]);
            let text = header(&bytes);
            let tag = property_tag(&text, "P:Inline");
            assert!(tag.contains(&format!("location=\"{form}\"")), "{tag}");
            assert!(tag.contains(" compression=\"zlib:64\""), "{tag}");
            assert!(tag.contains(" subblocks=\""), "{tag}");
            assert!(tag.contains(" checksum=\"sha-1:"), "{tag}");
            let element = property_element(&text, "P:Inline");
            assert!(!element.contains("<Data"), "{location:?}: {element}");
            #[cfg(feature = "read")]
            assert_eq!(fetched(&bytes), [("P:Inline".to_owned(), block.clone())]);
        }
    }

    /// A digest on a plain unit moves no other attribute of its images.
    #[test]
    fn a_digest_alone_adds_one_attribute_and_one_property() {
        let (document, samples) = two_images();
        let plain = header(&write(&stated(Strict), &document, &samples));
        let digested = header(&write(
            &stated(Strict).with_checksum(Checksum::Sha1),
            &document,
            &samples,
        ));
        assert_eq!(
            digested.matches(" checksum=\"sha-1:").count(),
            2,
            "one attribute on each image"
        );
        assert_eq!(plain.matches("checksum").count(), 0);
        assert!(
            !digested.contains("subblocks"),
            "a digest does not split a block"
        );
        assert_eq!(
            digested.matches("<Property").count(),
            plain.matches("<Property").count() + 1
        );
    }
}

// ------------------------------------------------------------------ the header reservation

/// A header written last, on a seekable sink, into the reservation its opener writes. The
/// reservation is exact arithmetic over the plan: every value the stored bytes decide is reserved
/// at its widest, and nothing else, so the slack after the header is exactly what the stored
/// bytes did not use.
mod reserved {
    use super::written::{header, stated};
    use super::*;
    use astroframe::SampleSlice;
    use common::sinks::Recording;
    use std::io::Cursor;

    /// Bytes no encoder shrinks, from a xorshift stream.
    fn random(n: usize) -> Vec<u16> {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        (0..n)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u16
            })
            .collect()
    }

    /// The unit `document` writes under `options`, `samples` for each image, on a sequential
    /// and on a seekable sink, each header parsed by `roxmltree`.
    fn both(options: &WriteOptions, document: &Document, samples: &[Vec<u16>]) -> [Vec<u8>; 2] {
        let feed = |mut writer: astroframe::Writer<Cursor<Vec<u8>>>| {
            for image in samples {
                writer.write_image(SampleSlice::U16(image)).expect("writes");
            }
            writer.finish().expect("finishes").0.into_inner()
        };
        let sink = || Cursor::new(Vec::new());
        let units = [
            feed(options.plan(document).sequential(sink()).expect("opens")),
            feed(options.plan(document).seekable(sink()).expect("opens")),
        ];
        for bytes in &units {
            common::xml::assert_xisf_header_parses(bytes, document, "a reserved decision");
        }
        units
    }

    /// Each `attachment:position:size` the header states.
    fn locations(text: &str) -> Vec<(u64, u64)> {
        text.split("location=\"attachment:")
            .skip(1)
            .map(|rest| {
                let value = &rest[..rest.find('"').expect("a quote")];
                let (position, size) = value.split_once(':').expect("position:size");
                (plain(position), plain(size))
            })
            .collect()
    }

    /// A number as §8.3.1 writes it: digits only, no sign, no blank and no leading zero, so no
    /// padded number stands in for slack.
    fn plain(text: &str) -> u64 {
        let n: u64 = text
            .parse()
            .unwrap_or_else(|_| panic!("{text:?} is not a number"));
        assert_eq!(text, n.to_string(), "{text:?} is padded");
        n
    }

    /// The slack of a unit: the bytes between the header's end and its first block.
    fn slack(bytes: &[u8]) -> &[u8] {
        let text = header(bytes);
        let first = locations(&text)[0].0 as usize;
        &bytes[16 + text.len()..first]
    }

    /// The first sixteen bytes of a seekable writer whose header is written last are zero until
    /// `finish`, the signature and the header length among them, after the opener and after each
    /// image. Afterwards the preamble states the header's true length, the bytes from its end to
    /// the first block are zero-filled unused space, and every position, length and subblock
    /// size in the header is a plain decimal number, none padded to fill the reservation.
    #[test]
    fn a_reserving_writer_leaves_sixteen_zero_bytes_until_finish_and_zero_slack() {
        let mut document = Document::from(image(SampleFormat::U16, 10, 10, 1));
        document.push(image(SampleFormat::U16, 30, 20, 1));
        let samples = [vec![3u16; 100], (0..600).map(|i| (i / 7) as u16).collect()];
        let options = stated(Strict).with_compression(
            Compression::new(Codec::Zlib)
                .with_shuffle(true)
                .with_subblocks(Subblocks::Bytes(256)),
        );
        let (sink, log) = Recording::new();
        let mut writer = options.plan(&document).seekable(sink).expect("opens");
        assert_eq!(log.borrow().bytes[..16], [0; 16], "after the opener");
        for (i, image) in samples.iter().enumerate() {
            writer.write_image(SampleSlice::U16(image)).expect("writes");
            assert_eq!(log.borrow().bytes[..16], [0; 16], "after image {i}");
        }
        writer.finish().expect("finishes");
        let bytes = log.borrow().bytes.clone();
        assert_eq!(&bytes[..8], b"XISF0100");
        assert_eq!(bytes[12..16], [0; 4]);
        let text = header(&bytes);
        assert!(
            text.ends_with("</xisf>"),
            "the stated length is the header's"
        );
        let unused = slack(&bytes);
        assert!(!unused.is_empty(), "the shrunk blocks leave slack");
        assert!(unused.iter().all(|&b| b == 0), "unused space is zero");
        let mut end = 16 + text.len() as u64;
        for (position, size) in locations(&text) {
            assert!(position >= end);
            end = position + size;
        }
        assert_eq!(bytes.len() as u64, end);
        let mut split = 0;
        for tag in text.split("<Image ").skip(1) {
            let tag = &tag[..tag.find('>').expect("a start tag")];
            let compression = tag.split(" compression=\"").nth(1).expect("compression");
            let compression = &compression[..compression.find('"').expect("a quote")];
            for number in compression.split(':').skip(1) {
                plain(number);
            }
            let Some(pairs) = tag.split(" subblocks=\"").nth(1) else {
                continue;
            };
            split += 1;
            for pair in pairs[..pairs.find('"').expect("a quote")].split(':') {
                let (c, u) = pair.split_once(',').expect("c,u");
                assert!(plain(c) <= plain(u));
            }
        }
        assert_eq!(split, 1, "the larger block is split");
    }

    /// Each unknown value is reserved at its widest, and the reservation holds nothing more. A
    /// unit whose stored bytes take every value at its widest fills its reservation exactly, and
    /// one that uses less leaves exactly the difference as slack:
    ///
    /// - A digest alone: the `checksum` is exact and the stored size is the uncompressed one, so
    ///   the header written last is the header a sequential sink writes, and the two units are
    ///   the same bytes, with no slack.
    /// - Shuffled, in subblocks no encoder shrinks: each stored size is its input's, so each
    ///   `subblocks` pair is `u,u` and the block's size the uncompressed one, at their widest;
    ///   `compression` is written, a shuffled block keeping it. Only `XISF:CompressionCodecs`
    ///   is narrower than reserved, which holds every spelling the unit can use, `zlib` beside
    ///   `zlib+sh`: the slack is `,zlib`.
    /// - Unshuffled, in subblocks no encoder shrinks: nothing shrank, so the block is stored
    ///   plain and the header states neither `compression` nor `subblocks`, nor the two
    ///   properties a compressed block decides, each reserved in full: the slack is their text.
    #[test]
    fn the_reservation_holds_each_unknown_value_at_its_widest() {
        let document = Document::from(image(SampleFormat::U16, 10, 10, 1));
        let samples = [random(100)];
        if cfg!(feature = "checksum") {
            let digest = stated(Strict).with_checksum(Checksum::Sha512);
            let [sequential, seekable] = both(&digest, &document, &samples);
            assert!(header(&seekable).contains(" checksum=\"sha-512:"));
            assert_eq!(seekable, sequential, "a digest alone is reserved exactly");
        }
        let split = Compression::new(Codec::Zlib).with_subblocks(Subblocks::Bytes(64));
        let mut shuffled = stated(Strict).with_compression(split.with_shuffle(true));
        if cfg!(feature = "checksum") {
            shuffled = shuffled.with_checksum(Checksum::Sha1);
        }
        let [_, seekable] = both(&shuffled, &document, &samples);
        let text = header(&seekable);
        assert!(
            text.contains(" compression=\"zlib+sh:200:2\" subblocks=\"64,64:64,64:64,64:8,8\""),
            "{text}"
        );
        assert_eq!(locations(&text)[0].1, 200);
        assert!(text.contains(
            "<Property id=\"XISF:CompressionCodecs\" type=\"String\">zlib+sh</Property>"
        ));
        assert_eq!(slack(&seekable), b"\0\0\0\0\0", "the slack of `,zlib`");

        let plain = stated(Strict).with_compression(split);
        let [_, seekable] = both(&plain, &document, &samples);
        let text = header(&seekable);
        let absent = [
            " compression=\"zlib:200\"",
            " subblocks=\"64,64:64,64:64,64:8,8\"",
            "<Property id=\"XISF:CompressionCodecs\" type=\"String\">zlib</Property>",
            "<Property id=\"XISF:CompressionLevel\" type=\"Int32\" value=\"12\"/>",
        ];
        for text_absent in absent {
            assert!(!text.contains(text_absent), "{text}");
        }
        assert!(
            !text.contains("compression") && !text.contains("subblocks"),
            "{text}"
        );
        let reserved: usize = absent.iter().map(|t| t.len()).sum();
        assert_eq!(slack(&seekable).len(), reserved, "{text}");
    }
}
