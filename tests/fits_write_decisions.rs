//! The FITS half of the write plan, decision by decision: the HDU layout of each `FitsLayout`,
//! the keywords the writer owns, `INHERIT`, the rule tiers every other keyword passes through,
//! the attributes and properties FITS has no home for, and the sizes and reader limits of
//! steps 6a and 6c. Each test is about one decision and names it; the rules `Conformance`
//! moves are graded under both values here too, and their wording in `tests/conformance_write.rs`.
//!
//! Every input is built through the public constructors, or, where the decision is about what
//! a reader reported, read from a file built byte by byte below. Most tests grade what the plan
//! decides; the `bytes` module grades what the writer carries out, on the bytes it hands the
//! sink and with no reader.

#![cfg(all(feature = "write", feature = "fits"))]

mod common;

use Conformance::{Lenient, Strict};
use astroframe::{
    Cause, Cfa, ColorSpace, Conformance, DisplayFunction, Document, Effect, Finding, FitsLayout,
    FitsStringPadding, Format, ImageSpec, ImageType, Keyword, Limits, Orientation, PixelStorage,
    Property, PropertyType, Resolution, ResolutionUnit, SampleFormat, SampleRange, Scaling,
    Subject, WriteOptions, WritePlan,
};

const BOTH: [Conformance; 2] = [Strict, Lenient];

/// What the rows name of a finding.
type Shape = (Effect, Option<Cause>);

const NOTE_WO: Shape = (Effect::Note, Some(Cause::WriterOwned));
const NOTE_TF: Shape = (Effect::Note, Some(Cause::TargetFormat));
const ALTERED_WO: Shape = (Effect::Altered, Some(Cause::WriterOwned));
const LOST_WO: Shape = (Effect::NotWritten, Some(Cause::WriterOwned));
const LOST_TF: Shape = (Effect::NotWritten, Some(Cause::TargetFormat));
const LOST_CONF: Shape = (Effect::NotWritten, Some(Cause::Conformance));
const NONCONF: Shape = (Effect::NonConforming, Some(Cause::Conformance));
const ALTERED_TF: Shape = (Effect::Altered, Some(Cause::TargetFormat));

/// FITS options under `conformance`, with a stated creation time, as every test that compares
/// written bytes has.
fn fits(conformance: Conformance) -> WriteOptions {
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    WriteOptions::new(Format::Fits)
        .with_conformance(conformance)
        .with_creation_time(time)
}

/// A one-channel `UInt16` image: stored as `BITPIX = 16` under Table 11's `BZERO = 32768`.
fn u16_image() -> ImageSpec {
    ImageSpec::new(4, 3, 1, SampleFormat::U16).expect("sizes")
}

fn image(format: SampleFormat, channels: u32) -> ImageSpec {
    ImageSpec::new(4, 3, channels, format).expect("sizes")
}

fn with(mut spec: ImageSpec, keywords: &[Keyword]) -> ImageSpec {
    spec.keywords_mut().extend_from_slice(keywords);
    spec
}

/// The plan, after checking what every plan keeps: at most one difference finding per item,
/// and at most one `NonConforming` finding, directly after the difference finding when there is
/// one; none under `Strict`.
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
                && format!("{:?}", other.subject()) == format!("{:?}", finding.subject())
        };
        let count = findings.iter().filter(|f| same(f)).count();
        let next = findings.get(at + 1).filter(|f| same(f));
        let alone_or_last = count == 1 || (count == 2 && next.is_none());
        if finding.effect() == Effect::NonConforming {
            assert!(
                count == 1 || (at > 0 && same(&findings[at - 1]) && count == 2),
                "a NonConforming finding follows its item's difference finding: {}",
                plan.report()
            );
        } else {
            assert!(
                alone_or_last || next.is_some_and(|f| f.effect() == Effect::NonConforming),
                "one difference finding per item: {}",
                plan.report()
            );
        }
    }
    if plan.report().is_conforming() {
        assert!(findings.iter().all(|f| f.effect() != Effect::NonConforming));
    }
    plan
}

/// The findings on the keyword at `position` of the list `image` selects.
fn on(plan: &WritePlan, image: Option<usize>, position: usize) -> Vec<Shape> {
    plan.report()
        .findings()
        .iter()
        .filter(|f| {
            matches!(f.subject(), Subject::Keyword(_))
                && f.image() == image
                && f.position() == Some(position)
        })
        .map(|f| (f.effect(), f.cause()))
        .collect()
}

/// The findings on the keyword at `position` of a one-image document's image list.
fn judged(conformance: Conformance, keywords: &[Keyword], position: usize) -> Vec<Shape> {
    let document = Document::from(with(u16_image(), keywords));
    on(&plan(&fits(conformance), &document), Some(0), position)
}

fn alone(conformance: Conformance, keyword: Keyword) -> Vec<Shape> {
    judged(conformance, &[keyword], 0)
}

fn lit(name: &str, text: &str) -> Keyword {
    Keyword::literal(name, text)
}

fn string(name: &str, value: &str) -> Keyword {
    Keyword::string(name, value)
}

fn commentary(name: &str, text: &str) -> Keyword {
    Keyword::commentary(name, text)
}

/// The document-level findings, in order, as `(effect, cause, subject)`.
fn document_findings(plan: &WritePlan) -> Vec<(Effect, Option<Cause>, String)> {
    plan.report()
        .findings()
        .iter()
        .filter(|f| f.image().is_none() && f.position().is_none())
        .map(|f| (f.effect(), f.cause(), format!("{:?}", f.subject())))
        .collect()
}

fn subject(subject: Subject<'_>) -> String {
    format!("{subject:?}")
}

fn two(first: ImageSpec, second: ImageSpec) -> Document {
    let mut document = Document::from(first);
    document.push(second);
    document
}

/// `limits.fits_header_cards` set to `cards`: whether the plan notes a header past it. The
/// smallest `cards` with no note is the largest header's record count, `END` included.
fn records(options: &WriteOptions, document: &Document) -> u32 {
    (1..=10_000)
        .find(|&cards| {
            let mut limits = Limits::default();
            limits.fits_header_cards = cards;
            let plan = options.clone().with_limits(limits).plan(document);
            !plan.report().findings().iter().any(|f| {
                f.cause() == Some(Cause::ReaderLimits) && f.detail().contains("fits_header_cards")
            })
        })
        .expect("a header of under 10 000 records")
}

// ------------------------------------------------------------------ HDU layout

/// Under `Derived` with no document keywords the first image is the primary HDU and every
/// later image an `IMAGE` extension: `XTENSION` agrees with no card in the primary and is the
/// card in an extension.
#[test]
fn derived_without_document_keywords_puts_the_first_image_in_the_primary() {
    let xtension = [string("XTENSION", "IMAGE")];
    let document = two(with(u16_image(), &xtension), with(u16_image(), &xtension));
    let plan = plan(&fits(Strict), &document);
    assert_eq!(on(&plan, Some(0), 0), [NOTE_WO], "{}", plan.report());
    assert_eq!(on(&plan, Some(1), 0), [], "{}", plan.report());
    // `SIMPLE` is the converse.
    let simple = [lit("SIMPLE", "T")];
    let plan = self::plan(
        &fits(Strict),
        &two(with(u16_image(), &simple), with(u16_image(), &simple)),
    );
    assert_eq!(on(&plan, Some(0), 0), []);
    assert_eq!(on(&plan, Some(1), 0), [NOTE_WO]);
}

/// Under `Derived` with document keywords, the primary has no data and holds them: a document
/// `NAXIS = 0` agrees with it, and every image is an extension.
#[test]
fn derived_with_document_keywords_writes_a_data_less_primary() {
    let mut document = Document::from(with(u16_image(), &[string("XTENSION", "IMAGE")]));
    document
        .keywords_mut()
        .extend([lit("NAXIS", "0"), lit("SIMPLE", "T")]);
    let plan = plan(&fits(Strict), &document);
    assert_eq!(on(&plan, None, 0), []);
    assert_eq!(on(&plan, None, 1), []);
    assert_eq!(on(&plan, Some(0), 0), [], "{}", plan.report());
    // No layout note: the primary the document keywords need is one the document states.
    assert_eq!(document_findings(&plan), []);
}

/// Under `PrimaryImage` the first image is the primary, always, and later images extensions.
#[test]
fn primary_image_puts_the_first_image_in_the_primary_always() {
    let xtension = [string("XTENSION", "IMAGE")];
    let mut document = two(with(u16_image(), &xtension), with(u16_image(), &xtension));
    document.keywords_mut().push(string("OBSERVER", "A"));
    let options = fits(Strict).with_fits_layout(FitsLayout::PrimaryImage);
    let plan = plan(&options, &document);
    assert_eq!(on(&plan, Some(0), 0), [NOTE_WO]);
    assert_eq!(on(&plan, Some(1), 0), []);
    // The note of the reading XISF gives document keywords, once.
    assert_eq!(
        document_findings(&plan),
        [(
            Effect::Note,
            Some(Cause::TargetFormat),
            subject(Subject::Document)
        )]
    );
    assert!(plan.is_lossless());
}

/// Under `Extensions` the primary has no data even for one image and no document keywords,
/// and the plan notes the HDU the document does not state.
#[test]
fn extensions_writes_a_data_less_primary_always() {
    let document = Document::from(with(u16_image(), &[string("XTENSION", "IMAGE")]));
    let options = fits(Strict).with_fits_layout(FitsLayout::Extensions);
    let plan = plan(&options, &document);
    assert_eq!(on(&plan, Some(0), 0), []);
    assert_eq!(
        document_findings(&plan),
        [(
            Effect::Note,
            Some(Cause::WriterOwned),
            subject(Subject::Document)
        )]
    );
    assert!(plan.is_lossless());
    // With document keywords the primary is theirs and no note is needed.
    let mut stated = document.clone();
    stated.keywords_mut().push(string("OBSERVER", "A"));
    assert_eq!(document_findings(&self::plan(&options, &stated)), []);
}

/// A file of several images whose first image is the primary is noted once: the reader
/// reports the primary's cards again behind every extension.
#[test]
fn the_first_image_in_the_primary_of_several_is_noted() {
    let note = (
        Effect::Note,
        Some(Cause::TargetFormat),
        subject(Subject::Document),
    );
    for layout in [FitsLayout::Derived, FitsLayout::PrimaryImage] {
        let options = fits(Strict).with_fits_layout(layout);
        let document = two(u16_image(), u16_image());
        assert_eq!(
            document_findings(&plan(&options, &document)),
            std::slice::from_ref(&note)
        );
        // One image: one HDU, nothing to note, and the default layout adds no HDU.
        assert_eq!(
            document_findings(&plan(&options, &Document::from(u16_image()))),
            []
        );
    }
    assert_eq!(
        records(&fits(Strict), &Document::from(u16_image())),
        // SIMPLE, BITPIX, NAXIS, NAXIS1, NAXIS2, BSCALE, BZERO, END.
        8
    );
}

/// No layout loses anything: every layout note is a `Note`, under every layout and either
/// value, with and without document keywords.
#[test]
fn no_layout_loses_anything() {
    for layout in [
        FitsLayout::Derived,
        FitsLayout::PrimaryImage,
        FitsLayout::Extensions,
    ] {
        for keywords in [false, true] {
            let mut document = two(u16_image(), image(SampleFormat::F32, 3));
            if keywords {
                document.keywords_mut().push(string("OBSERVER", "A"));
            }
            for conformance in BOTH {
                let options = fits(conformance).with_fits_layout(layout);
                let plan = plan(&options, &document);
                assert!(plan.is_lossless(), "{layout:?}: {}", plan.report());
            }
        }
    }
}

/// `EXTEND = T` is the primary's whenever the file has more than one HDU; in a one-HDU file a
/// caller's `EXTEND` of either logical value is the card, as given.
#[test]
fn extend_is_t_with_several_hdus_and_the_callers_with_one() {
    for value in ["T", "F"] {
        assert_eq!(alone(Strict, lit("EXTEND", value)), [], "{value}");
    }
    let one = Document::from(u16_image());
    let stated = Document::from(with(u16_image(), &[lit("EXTEND", "F")]));
    assert_eq!(
        records(&fits(Strict), &stated),
        records(&fits(Strict), &one) + 1
    );
    let extend_f = with(u16_image(), &[lit("EXTEND", "F")]);
    let plan = plan(&fits(Strict), &two(extend_f.clone(), u16_image()));
    assert_eq!(on(&plan, Some(0), 0), [ALTERED_WO]);
    // Behind a data-less primary the image is an extension, where `EXTEND` may not appear.
    let extensions = fits(Strict).with_fits_layout(FitsLayout::Extensions);
    let plan = self::plan(&extensions, &Document::from(extend_f));
    assert_eq!(on(&plan, Some(0), 0), [LOST_WO]);
    // The writer's own `EXTEND = T` is one record more in a primary of several HDUs. The
    // primary here outgrows the extension's ten records, so its count is the one measured.
    let filler: Vec<_> = (0..5).map(|i| lit(&format!("K{i}"), "1")).collect();
    let alone = Document::from(with(u16_image(), &filler));
    let first = two(with(u16_image(), &filler), u16_image());
    assert_eq!(
        records(&fits(Strict), &first),
        records(&fits(Strict), &alone) + 1
    );
}

/// A data-less primary writes the caller's `BITPIX` when it is a value of Table 8, and `8`
/// otherwise, so a copy outside the table is `Altered`.
#[test]
fn a_data_less_primary_takes_bitpix_from_table_8() {
    for (value, want) in [
        ("16", vec![]),
        ("-64", vec![]),
        ("8", vec![]),
        ("7", vec![ALTERED_WO]),
        ("'16'", vec![ALTERED_WO]),
    ] {
        let mut document = Document::from(u16_image());
        let keyword = if value.starts_with('\'') {
            string("BITPIX", "16")
        } else {
            lit("BITPIX", value)
        };
        document.keywords_mut().push(keyword);
        assert_eq!(
            on(&plan(&fits(Strict), &document), None, 0),
            want,
            "{value}"
        );
    }
}

/// Under `PrimaryImage` a document keyword under an owned name is not written: it states a
/// fact about a data-less primary the output does not have. `Note` where it agreed with one,
/// `NotWritten` where it did not, both `WriterOwned`.
#[test]
fn primary_image_drops_owned_document_keywords() {
    let mut document = Document::from(u16_image());
    document.keywords_mut().extend([
        lit("SIMPLE", "T"),
        lit("BITPIX", "-32"),
        lit("NAXIS", "0"),
        lit("NAXIS", "2"),
        lit("BZERO", "32768"),
        lit("CHECKSUM", "'x'"),
        lit("END", ""),
    ]);
    let options = fits(Strict).with_fits_layout(FitsLayout::PrimaryImage);
    let plan = plan(&options, &document);
    let got: Vec<_> = (0..7).map(|at| on(&plan, None, at)).collect();
    assert_eq!(
        got,
        [
            vec![NOTE_WO],
            vec![NOTE_WO],
            vec![NOTE_WO],
            vec![LOST_WO],
            vec![LOST_WO],
            vec![NOTE_WO],
            vec![LOST_WO],
        ],
        "{}",
        plan.report()
    );
}

/// Under `PrimaryImage` a document keyword's layout follows the first image's keywords: an
/// orphan `CONTINUE` among the document keywords continues the image's last string, so it is
/// not written, and its finding is at step 4a, ahead of the image's.
#[test]
fn primary_image_lays_document_keywords_after_the_first_images() {
    let mut document = Document::from(with(u16_image(), &[string("FILTER", "R&")]));
    document.keywords_mut().push(commentary("CONTINUE", "'G'"));
    let options = fits(Lenient).with_fits_layout(FitsLayout::PrimaryImage);
    let plan = plan(&options, &document);
    assert_eq!(on(&plan, None, 0), [LOST_TF]);
    let first = plan
        .report()
        .findings()
        .iter()
        .position(|f| f.position().is_some())
        .expect("a keyword finding");
    assert_eq!(plan.report().findings()[first].image(), None);
    // Under `Derived` the document keywords are another header's: an orphan, as stated.
    let plan = self::plan(&fits(Lenient), &document);
    assert_eq!(on(&plan, None, 0), [NONCONF]);
}

// ------------------------------------------------------------------ owned keywords

/// Each owned keyword's copy against the fact it states, on the first image's primary: a
/// `UInt16` image of 4 x 3 x 1, `BITPIX = 16`, Table 11's pair (1, 32768). The first agreeing
/// copy is the card and has no finding; the value is read with the reader's lexers.
#[test]
fn an_owned_copy_is_compared_as_a_fact() {
    for (keyword, want) in [
        (lit("SIMPLE", "T"), vec![]),
        (lit("SIMPLE", "F"), vec![ALTERED_WO]),
        (string("SIMPLE", "T"), vec![ALTERED_WO]),
        (lit("BITPIX", "16"), vec![]),
        // A quoted `BITPIX` is a string, and agrees with nothing.
        (string("BITPIX", "16"), vec![ALTERED_WO]),
        (lit("BITPIX", "8"), vec![ALTERED_WO]),
        (lit("NAXIS", "2"), vec![]),
        (lit("NAXIS1", "4"), vec![]),
        (lit("NAXIS2", "3"), vec![]),
        (lit("NAXIS1", "5"), vec![ALTERED_WO]),
        (lit("BZERO", "32768"), vec![]),
        (lit("BZERO", "32768."), vec![]),
        (lit("BZERO", "3.2768E4"), vec![]),
        (lit("BZERO", "0032768"), vec![]),
        (lit("BZERO", "0"), vec![ALTERED_WO]),
        (lit("BSCALE", "1"), vec![]),
        (lit("BSCALE", "1.0"), vec![]),
        // Facts of an extension, in a primary: they agree and may not appear.
        (string("XTENSION", "IMAGE"), vec![NOTE_WO]),
        (lit("PCOUNT", "0"), vec![NOTE_WO]),
        (lit("GCOUNT", "1"), vec![NOTE_WO]),
        (lit("PCOUNT", "1"), vec![LOST_WO]),
        // `NAXISn` past `NAXIS`: the fact is 1, and the keyword may not appear.
        (lit("NAXIS3", "1"), vec![NOTE_WO]),
        (lit("NAXIS3", "3"), vec![LOST_WO]),
        // `INHERIT = F` beside no card states what an absent card means.
        (lit("INHERIT", "F"), vec![NOTE_WO]),
    ] {
        for conformance in BOTH {
            assert_eq!(alone(conformance, keyword.clone()), want, "{keyword:?}");
        }
    }
}

/// A name is owned by exact match only: `NAXIS01` and `NAXIS0` are no `NAXISn`, and fall under
/// the never-written rules.
#[test]
fn an_owned_name_matches_exactly() {
    for name in ["NAXIS01", "NAXIS0"] {
        assert_eq!(alone(Strict, lit(name, "1")), [LOST_CONF], "{name}");
        assert_eq!(alone(Lenient, lit(name, "1")), [NONCONF], "{name}");
    }
    // `naxis1` is a HIERARCH name, not an owned one.
    assert_eq!(alone(Strict, lit("naxis1", "1")), [NOTE_TF]);
}

/// The card is decided per name and the finding per copy: the first agreeing copy is the card
/// wherever it stands, a later agreeing copy is a `Note`, and a disagreeing one `Altered`
/// beside a card. Position never makes a copy disagree.
#[test]
fn the_card_is_the_first_agreeing_copy_wherever_it_stands() {
    let keywords = [
        lit("BZERO", "0"),
        string("OBJECT", "M31"),
        lit("BZERO", "32768"),
        lit("BZERO", "3.2768E4"),
        lit("NAXIS", "3"),
        lit("NAXIS", "2"),
    ];
    let got: Vec<_> = (0..keywords.len())
        .map(|at| judged(Strict, &keywords, at))
        .collect();
    assert_eq!(
        got,
        [
            vec![ALTERED_WO],
            vec![],
            vec![],
            vec![NOTE_WO],
            vec![ALTERED_WO],
            vec![],
        ]
    );
}

/// A source stored as `NAXIS = 3`, `NAXIS3 = 1` is written as `NAXIS = 2`: the `NAXIS` copy is
/// `Altered` and the `NAXIS3` copy agrees and is not written. Structure is never derived from
/// keyword text, and a one-channel image has no degenerate third axis.
#[test]
fn a_degenerate_third_axis_is_not_written() {
    let keywords = [lit("NAXIS", "3"), lit("NAXIS3", "1")];
    assert_eq!(judged(Strict, &keywords, 0), [ALTERED_WO]);
    assert_eq!(judged(Strict, &keywords, 1), [NOTE_WO]);
    let document = Document::from(with(u16_image(), &keywords));
    assert_eq!(
        records(&fits(Strict), &document),
        records(&fits(Strict), &Document::from(u16_image()))
    );
    let mut stale = with(image(SampleFormat::U16, 3), &[lit("NAXIS3", "4")]);
    let plan = plan(&fits(Strict), &Document::from(stale.clone()));
    assert_eq!(on(&plan, Some(0), 0), [ALTERED_WO]);
    assert!(plan.require_lossless().is_err());
    stale.keywords_mut()[0] = lit("NAXIS3", "3");
    assert!(plan_lossless(&Document::from(stale)));
}

fn plan_lossless(document: &Document) -> bool {
    plan(&fits(Strict), document).is_lossless()
}

/// A first agreeing copy spelled other than as the fixed-format value the card takes is the
/// card in the writer's spelling: `Note`, `WriterOwned`.
#[test]
fn an_agreeing_copy_spelled_otherwise_is_respelled() {
    for keyword in [
        // Over 20 characters under a mandatory keyword.
        lit("NAXIS1", "0000000000000000000004"),
        // Not a section 4.2 value as spelled: blanks, a lower-case exponent.
        lit("BITPIX", " 16"),
        lit("BZERO", "3.2768e4"),
    ] {
        assert_eq!(alone(Strict, keyword.clone()), [NOTE_WO], "{keyword:?}");
    }
    // An agreeing structural copy keeps its comment, and is neither rejected nor respelled.
    assert_eq!(
        alone(Strict, lit("NAXIS1", "4").with_comment("[px] width")),
        []
    );
}

/// The comment of the card a copy becomes is caller text, judged by the comment tiers: a
/// mandatory card's comment longer than fixed format leaves room for is not written, and one
/// outside 0x20 to 0x7E is the conformance rule's.
#[test]
fn an_owned_cards_comment_is_judged_like_any_comment() {
    // `NAXIS1 = ` fixed format ends at byte 30: 47 characters after ` / `, 49 after `/`.
    for (length, want) in [(47, vec![]), (49, vec![]), (50, vec![LOST_TF])] {
        let comment = "c".repeat(length);
        for conformance in BOTH {
            let keyword = lit("NAXIS1", "4").with_comment(&comment);
            assert_eq!(alone(conformance, keyword), want, "{length}");
        }
    }
    // A blank the reader trims, at either end.
    for comment in [" width", "width "] {
        for conformance in BOTH {
            let keyword = lit("NAXIS1", "4").with_comment(comment);
            assert_eq!(alone(conformance, keyword), [ALTERED_TF], "{comment:?}");
        }
    }
    let accented = lit("BITPIX", "16").with_comment("é");
    assert_eq!(alone(Strict, accented.clone()), [LOST_CONF]);
    assert_eq!(alone(Lenient, accented), [NONCONF]);
}

/// A source's `CHECKSUM` and `DATASUM` are never copied: `Note`, `WriterOwned`, under either
/// value of `fits_checksum` and of the conformance setting, and not a loss.
#[test]
fn a_sources_checksum_cards_are_notes() {
    for checksum in [false, true] {
        for conformance in BOTH {
            let options = fits(conformance).with_fits_checksum(checksum);
            let keywords = [
                string("CHECKSUM", "0123456789ABCDEF"),
                string("DATASUM", "1"),
            ];
            let document = Document::from(with(u16_image(), &keywords));
            let plan = plan(&options, &document);
            assert_eq!(on(&plan, Some(0), 0), [NOTE_WO]);
            assert_eq!(on(&plan, Some(0), 1), [NOTE_WO]);
            assert!(plan.is_lossless());
        }
    }
}

/// `END` ends the header, and a valued `CONTINUE` would append to the string before it:
/// neither is written, `NotWritten`, `WriterOwned`, under both values.
#[test]
fn end_and_a_valued_continue_are_never_written() {
    for keyword in [
        lit("END", ""),
        string("END", "x"),
        string("CONTINUE", "x"),
        lit("CONTINUE", "1"),
    ] {
        for conformance in BOTH {
            assert_eq!(
                alone(conformance, keyword.clone()),
                [LOST_WO],
                "{keyword:?}"
            );
        }
    }
}

/// The cards the writer originates carry no finding, and `BSCALE = 1` and `BZERO = 0` beside
/// a scaling of (1, 0) are the caller's cards when stated and absent when not.
#[test]
fn originated_cards_carry_no_finding() {
    let u8_image = image(SampleFormat::U8, 1);
    assert!(
        plan(&fits(Strict), &Document::from(u8_image.clone()))
            .report()
            .findings()
            .is_empty()
    );
    let stated = with(u8_image.clone(), &[lit("BSCALE", "1"), lit("BZERO", "0")]);
    let plan = plan(&fits(Strict), &Document::from(stated.clone()));
    assert!(plan.report().findings().is_empty(), "{}", plan.report());
    assert_eq!(
        records(&fits(Strict), &Document::from(stated)),
        records(&fits(Strict), &Document::from(u8_image)) + 2
    );
}

/// Keyword copies of `BITPIX`, `BSCALE` and `BZERO` left in a list after a change of sample
/// format are judged as any copy is: the format's own facts decide.
#[test]
fn copies_left_after_a_change_of_format_are_judged() {
    let spec = with(
        u16_image(),
        &[
            lit("BITPIX", "16"),
            lit("BSCALE", "1"),
            lit("BZERO", "32768"),
        ],
    )
    .with_sample_format(SampleFormat::F32)
    .expect("sizes");
    let plan = plan(&fits(Strict), &Document::from(spec));
    assert_eq!(on(&plan, Some(0), 0), [ALTERED_WO]);
    // (1, 0): the `BSCALE` copy agrees with no card, and the `BZERO` copy has none to stand by.
    assert_eq!(on(&plan, Some(0), 1), []);
    assert_eq!(on(&plan, Some(0), 2), [LOST_WO]);
}

/// The signed-byte row of Table 11 is the caller's to state, and scaling beside float samples
/// is written as stated: neither is a finding, and both pairs are the ones `scaling()` reports.
#[test]
fn a_stated_pair_is_written_as_stated() {
    let signed = image(SampleFormat::U8, 1)
        .with_fits_scaling(1.0, -128.0)
        .expect("a pair");
    let float = image(SampleFormat::F32, 1)
        .with_fits_scaling(2.0, 1.0)
        .expect("a pair");
    for (spec, pair) in [(signed, (1.0, -128.0)), (float, (2.0, 1.0))] {
        let plan = plan(&fits(Strict), &Document::from(spec));
        assert!(plan.report().findings().is_empty(), "{}", plan.report());
        let report = &plan.report().images()[0];
        assert_eq!(
            report.scaling(),
            Some(Scaling::Fits {
                bscale: pair.0,
                bzero: pair.1
            })
        );
    }
}

/// `ImageReport::stored_format()` is the type on disk and `scaling()` the pair written: `I16`
/// and (1, 32768) for a `UInt16` image going to FITS.
#[test]
fn the_report_states_the_stored_format_and_the_pair_written() {
    let plan = plan(&fits(Strict), &Document::from(u16_image()));
    let report = &plan.report().images()[0];
    assert_eq!(report.stored_format(), SampleFormat::I16);
    assert_eq!(
        report.scaling(),
        Some(Scaling::Fits {
            bscale: 1.0,
            bzero: 32768.0
        })
    );
}

/// FITS holds every sample format exactly: no samples finding for any of the nine, and the one
/// refusal sample encoding raises is a caller's own contradiction, an unsigned format beside a
/// pair other than (1, 0).
#[test]
fn every_sample_format_is_held() {
    use SampleFormat::{F32, F64, I16, I32, I64, U8, U16, U32, U64};
    for format in [U8, U16, U32, U64, I16, I32, I64, F32, F64] {
        let plan = plan(&fits(Strict), &Document::from(image(format, 1)));
        assert!(
            !plan
                .report()
                .findings()
                .iter()
                .any(|f| f.subject() == Subject::Samples),
            "{format:?}: {}",
            plan.report()
        );
    }
    for format in [U16, U32, U64] {
        let spec = image(format, 1)
            .with_fits_scaling(2.0, 0.0)
            .expect("a pair");
        let plan = plan(&fits(Strict), &Document::from(spec));
        assert!(plan.is_refused(), "{format:?}");
    }
}

// ------------------------------------------------------------------ INHERIT

fn inherit() -> Keyword {
    lit("INHERIT", "T")
}

/// The findings of the second image's `INHERIT = T`, behind the first image under `Derived`.
fn second_asks(conformance: Conformance, first: ImageSpec, second: ImageSpec) -> Vec<Shape> {
    let mut keywords = second.keywords().to_vec();
    keywords.insert(0, inherit());
    let mut second = second;
    *second.keywords_mut() = keywords;
    let plan = plan(&fits(conformance), &two(first, second));
    on(&plan, Some(1), 0)
}

/// Behind the first image, `Lenient` carries `INHERIT = T` when nothing of the primary reaches
/// the extension through it that the document does not state: here both headers write the same
/// Table 11 pair and neither a `ROWORDER`. The carried card has no finding, so the plan is
/// conforming; under `Strict` the same copy is `NotWritten`, `Conformance`.
#[test]
fn inherit_is_carried_under_lenient_alone() {
    assert_eq!(second_asks(Lenient, u16_image(), u16_image()), []);
    assert_eq!(second_asks(Strict, u16_image(), u16_image()), [LOST_CONF]);
    let mut second = u16_image();
    second.keywords_mut().push(inherit());
    let document = two(u16_image(), second);
    let plan = plan(&fits(Lenient), &document);
    assert!(plan.report().is_conforming(), "{}", plan.report());
    assert!(plan.is_lossless());
    // The carried card is one record more.
    assert_eq!(
        records(&fits(Lenient), &document),
        records(&fits(Strict), &document) + 1
    );
}

/// Behind a data-less primary (`Extensions`, and `Derived` with document keywords),
/// `INHERIT = T` is always carried under `Lenient`.
#[test]
fn inherit_is_carried_behind_a_data_less_primary() {
    let asking = with(u16_image(), &[inherit()]);
    let extensions = Document::from(asking.clone());
    let mut derived = Document::from(asking);
    derived.keywords_mut().push(string("ROWORDER", "TOP-DOWN"));
    for (layout, document) in [
        (FitsLayout::Extensions, &extensions),
        (FitsLayout::Derived, &derived),
    ] {
        let lenient = fits(Lenient).with_fits_layout(layout);
        assert_eq!(on(&plan(&lenient, document), Some(0), 0), [], "{layout:?}");
        let strict = fits(Strict).with_fits_layout(layout);
        assert_eq!(on(&plan(&strict, document), Some(0), 0), [LOST_CONF]);
    }
}

/// An image in the primary HDU never carries `INHERIT`: under any layout and both values its
/// `INHERIT = T` is `NotWritten`, `WriterOwned`, and no setting lifts it.
#[test]
fn inherit_in_the_primary_is_never_carried() {
    for layout in [FitsLayout::Derived, FitsLayout::PrimaryImage] {
        for conformance in BOTH {
            let options = fits(conformance).with_fits_layout(layout);
            let plan = plan(&options, &Document::from(with(u16_image(), &[inherit()])));
            assert_eq!(
                on(&plan, Some(0), 0),
                [LOST_WO],
                "{layout:?} {conformance:?}"
            );
            assert!(plan.require_lossless().is_err());
        }
    }
}

/// Behind the first image, a card of the primary that would reach the extension through
/// `INHERIT` and state what the image does not keeps it from being carried, under both values:
/// a `BSCALE` or `BZERO` the extension's header lacks and the primary's states otherwise, or a
/// `ROWORDER` of the primary the extension has none of.
#[test]
fn inherit_is_not_carried_where_a_primary_card_would_reach_through_it() {
    let scaled = image(SampleFormat::F32, 1)
        .with_fits_scaling(2.0, 0.0)
        .expect("a pair");
    let offset = image(SampleFormat::F32, 1)
        .with_fits_scaling(1.0, 5.0)
        .expect("a pair");
    let rows = with(u16_image(), &[string("ROWORDER", "TOP-DOWN")]);
    let float = image(SampleFormat::F32, 1);
    for (first, second, reason) in [
        (scaled, float.clone(), "BSCALE"),
        (offset, float.clone(), "BZERO"),
        (rows.clone(), u16_image(), "ROWORDER"),
    ] {
        for conformance in BOTH {
            let got = second_asks(conformance, first.clone(), second.clone());
            assert_eq!(got, [LOST_WO], "{reason} {conformance:?}");
        }
        let mut asking = second.clone();
        asking.keywords_mut().insert(0, inherit());
        let plan = plan(&fits(Lenient), &two(first.clone(), asking));
        let detail = plan
            .report()
            .findings()
            .iter()
            .find(|f| f.image() == Some(1));
        let detail = detail.expect("the INHERIT finding").detail().to_owned();
        assert!(detail.contains(reason), "{detail}");
        assert!(detail.contains("ROWORDER"), "{detail}");
        assert!(detail.contains("scaling()"), "{detail}");
    }
    // The extension's own `ROWORDER` stands between it and the primary's.
    let own_rows = with(u16_image(), &[string("ROWORDER", "BOTTOM-UP")]);
    assert_eq!(second_asks(Lenient, rows, own_rows), []);
    // The primary's pair stated equal to the extension's: nothing it states differs.
    let same = image(SampleFormat::F32, 1)
        .with_fits_scaling(2.0, 0.0)
        .expect("a pair");
    assert_eq!(second_asks(Lenient, same.clone(), same), []);
}

/// Under `PrimaryImage` the document keywords are in the primary's header, so a document
/// `ROWORDER` reaches an extension through `INHERIT` as the first image's own would.
#[test]
fn a_document_roworder_in_the_primary_reaches_through_inherit() {
    let mut document = two(u16_image(), with(u16_image(), &[inherit()]));
    document.keywords_mut().push(string("ROWORDER", "TOP-DOWN"));
    let options = fits(Lenient).with_fits_layout(FitsLayout::PrimaryImage);
    assert_eq!(on(&plan(&options, &document), Some(1), 0), [LOST_WO]);
}

/// An image asks for `INHERIT` when its first `INHERIT` keyword is the logical `T`; later
/// copies do not ask, and are judged against the card that stands.
#[test]
fn the_first_inherit_copy_asks() {
    let lenient = |keywords: &[Keyword], at: usize| {
        let document = two(u16_image(), with(u16_image(), keywords));
        on(&plan(&fits(Lenient), &document), Some(1), at)
    };
    // Carried: a later `T` agrees with the card, an `F` disagrees with it.
    let keywords = [
        inherit(),
        inherit(),
        lit("INHERIT", "F"),
        string("INHERIT", "T"),
    ];
    let got: Vec<_> = (0..4).map(|at| lenient(&keywords, at)).collect();
    assert_eq!(
        got,
        [vec![], vec![NOTE_WO], vec![ALTERED_WO], vec![ALTERED_WO]]
    );
    // A first `F` asks for nothing: it is what an absent card means, and a later `T` is lost.
    let keywords = [lit("INHERIT", "F"), inherit()];
    assert_eq!(lenient(&keywords, 0), [NOTE_WO]);
    assert_eq!(lenient(&keywords, 1), [LOST_WO]);
}

// ------------------------------------------------------------------ rules no setting moves

/// A byte outside 0x20 to 0x7E in a name or a value: the reader refuses the whole header, so
/// the keyword is `NotWritten`, `TargetFormat`, under both values. A trimmed character other
/// than the space is one of them.
#[test]
fn a_byte_outside_the_header_set_in_a_name_or_value_has_no_form() {
    for keyword in [
        lit("FO\u{1}O", "1"),
        string("FOO", "é"),
        string("FOO", "a\tb"),
        string("FOO", "abc\t"),
        lit("FOO", "1\u{7f}"),
        lit("CAFÉ", "1"),
    ] {
        for conformance in BOTH {
            assert_eq!(
                alone(conformance, keyword.clone()),
                [LOST_TF],
                "{keyword:?}"
            );
        }
    }
}

/// `GROUPS = T` makes the data unit random groups, and a `BLANK` that is not a string and
/// that the reader's integer lexer does not read declines the image: under no setting.
#[test]
fn groups_t_and_an_unreadable_blank_are_never_written() {
    for keyword in [
        lit("GROUPS", "T"),
        lit("BLANK", ""),
        commentary("BLANK", "5"),
        lit("BLANK", "99999999999999999999"),
        lit("BLANK", "5.0"),
    ] {
        for conformance in BOTH {
            assert_eq!(
                alone(conformance, keyword.clone()),
                [LOST_TF],
                "{keyword:?}"
            );
        }
    }
    // `BLANK` beside integer samples passes as text, Table 11's flipped storage included.
    assert_eq!(alone(Strict, lit("BLANK", "-32768")), []);
    assert_eq!(alone(Strict, lit("BLANK", "99999")), []);
}

/// The reader consults the first `BLANK` an image's header holds and no other, so only the
/// first written is held to `lex_integer`: a later one is an ordinary keyword, which the type
/// rule holds like any reserved keyword (`Strict` leaves it out, `Lenient` writes it
/// `NonConforming`). A `BLANK` the rule leaves out makes the next one the first.
#[test]
fn only_the_first_blank_is_the_one_the_reader_consults() {
    for conformance in BOTH {
        let typed = if conformance == Strict {
            LOST_CONF
        } else {
            NONCONF
        };
        let after_an_integer = [lit("BLANK", "5"), lit("BLANK", "5.0")];
        assert_eq!(judged(conformance, &after_an_integer, 0), []);
        assert_eq!(judged(conformance, &after_an_integer, 1), [typed]);
        // `structural_value` passes over a string `BLANK` and consults nothing. `Lenient`
        // writes the string, so the later one is ordinary; `Strict` leaves the string out by
        // its type, which makes the later one the first.
        let after_a_string = [string("BLANK", "x"), lit("BLANK", "5.0")];
        let later = if conformance == Strict {
            LOST_TF
        } else {
            typed
        };
        assert_eq!(judged(conformance, &after_a_string, 1), [later]);
        let after_one_left_out = [lit("BLANK", "5.0"), lit("BLANK", "x")];
        assert_eq!(judged(conformance, &after_one_left_out, 0), [LOST_TF]);
        assert_eq!(judged(conformance, &after_one_left_out, 1), [LOST_TF]);
    }
}

/// A name outside section 4.1.2.1 that no `HIERARCH` record gives back and that the name field
/// does not hold, valued or commentary, has no form under either value.
#[test]
fn a_name_with_no_form_is_never_written() {
    for name in [
        "a  b c d e",
        "x=y long name",
        " LEAD",
        "TRAIL ",
        "two  blanks",
    ] {
        for conformance in BOTH {
            assert_eq!(alone(conformance, lit(name, "1")), [LOST_TF], "{name:?}");
            assert_eq!(
                alone(conformance, commentary(name, "x")),
                [LOST_TF],
                "{name:?}"
            );
        }
    }
}

/// A non-string value the reader's split would cut at a slash, or read as a string, has no
/// bare form: `NotWritten`, `TargetFormat`, under both values, and it is never quoted.
#[test]
fn a_bare_value_the_split_does_not_give_back_is_never_written() {
    for value in ["a / b", "1/2", "'x'", " 'x", "1 2 / 3"] {
        for conformance in BOTH {
            assert_eq!(alone(conformance, lit("FOO", value)), [LOST_TF], "{value}");
        }
    }
    // Without a slash or a leading quote, the split gives the text back.
    assert_eq!(alone(Lenient, lit("FOO", "1'2")), [NONCONF]);
}

/// A non-string value over 70 characters fits no shape.
#[test]
fn a_value_past_seventy_characters_is_never_written() {
    let long = "1".repeat(71);
    for conformance in BOTH {
        assert_eq!(alone(conformance, lit("FOO", &long)), [LOST_TF]);
        assert_eq!(alone(conformance, lit("FOO", &long[1..])), []);
    }
}

// ------------------------------------------------------------------ commentary

/// Commentary under `COMMENT`, `HISTORY` and the blank name: text up to 72 characters is one
/// record, text opening with `= ` is written as given, and longer text is split across records
/// of the same name, `Altered`, `TargetFormat`.
#[test]
fn commentary_by_name_is_written_and_split() {
    for name in ["COMMENT", "HISTORY", ""] {
        for conformance in BOTH {
            assert_eq!(alone(conformance, commentary(name, "calibrated")), []);
            assert_eq!(alone(conformance, commentary(name, "= x")), []);
            let at_72 = "c".repeat(72);
            assert_eq!(alone(conformance, commentary(name, &at_72)), []);
            let at_73 = "c".repeat(73);
            assert_eq!(alone(conformance, commentary(name, &at_73)), [ALTERED_TF]);
            assert_eq!(
                alone(conformance, commentary(name, "trailing ")),
                [ALTERED_TF]
            );
        }
    }
    // A blank record rereads as nothing.
    assert_eq!(alone(Strict, commentary("", "")), [ALTERED_TF]);
    assert_eq!(alone(Strict, commentary("COMMENT", "")), []);
}

/// The split's detail says when concatenating the pieces does not give the text back.
#[test]
fn a_split_says_when_the_text_is_not_recoverable() {
    let detail = |text: &str| {
        let document = Document::from(with(u16_image(), &[commentary("COMMENT", text)]));
        let plan = plan(&fits(Strict), &document);
        plan.report().findings()[0].detail().to_owned()
    };
    let words = "word ".repeat(30);
    let recoverable = detail(words.trim_end());
    assert!(!recoverable.contains("does not give"), "{recoverable}");
    let blanks = format!("{}{}{}", "a".repeat(40), " ".repeat(80), "b");
    let lost = detail(&blanks);
    assert!(lost.contains("does not give"), "{lost}");
}

/// A value under a commentary name is written in the valued layout, `Altered`, `TargetFormat`,
/// under both values; a value or comment the one record does not hold is not written. An empty
/// value of another kind is written as a commentary record of the comment, `Altered`.
#[test]
fn a_valued_commentary_name_is_altered() {
    for conformance in BOTH {
        assert_eq!(alone(conformance, lit("COMMENT", "5")), [ALTERED_TF]);
        assert_eq!(alone(conformance, string("HISTORY", "x")), [ALTERED_TF]);
        assert_eq!(
            alone(conformance, lit("COMMENT", "").with_comment("c")),
            [ALTERED_TF]
        );
        let long = "x".repeat(69);
        assert_eq!(alone(conformance, string("COMMENT", &long)), [LOST_TF]);
        let comment = "c".repeat(70);
        assert_eq!(
            alone(conformance, lit("COMMENT", "5").with_comment(&comment)),
            [LOST_TF]
        );
    }
}

/// Commentary under any other name: text over 72 characters, or opening with `= `, is not
/// written under either value, since the record would be (or a later one become) a valued card.
#[test]
fn commentary_under_another_name_that_would_read_as_a_value() {
    for conformance in BOTH {
        assert_eq!(
            alone(conformance, commentary("NOTE", &"c".repeat(73))),
            [LOST_TF]
        );
        assert_eq!(alone(conformance, commentary("NOTE", &"c".repeat(72))), []);
        assert_eq!(alone(conformance, commentary("NOTE", "= x")), [LOST_TF]);
        assert_eq!(alone(conformance, commentary("NOTE", "=x")), []);
    }
}

/// Commentary named `HIERARCH` with `=` after a character other than the space would fold into
/// a keyword of another name: under no setting.
#[test]
fn hierarch_commentary_with_an_equals_sign_is_never_written() {
    for conformance in BOTH {
        assert_eq!(
            alone(conformance, commentary("HIERARCH", "A = 1")),
            [LOST_TF]
        );
        assert_eq!(alone(conformance, commentary("HIERARCH", "x=1")), [LOST_TF]);
    }
}

/// An orphan `CONTINUE` commentary record that would continue the string before it, as the
/// records are laid out, is not written under either value: after a single record ending in
/// `&`, after a chain whose last piece does, and after a value ending in `&` whose comment
/// rides `CONTINUE  ''`. Anything else in between, or text that is not a quoted string, keeps
/// it an orphan.
#[test]
fn an_orphan_continue_that_would_continue_is_never_written() {
    let orphan = commentary("CONTINUE", "'more'");
    let chained = format!("{}&", "x".repeat(100));
    let with_record = string("FOO", "abc&").with_comment(&"c".repeat(60));
    for conformance in BOTH {
        for before in [
            string("FOO", "abc&"),
            string("DATEFLAG", &chained),
            with_record.clone(),
            // A mandatory card's copy moves to the top: it stands between nothing.
            string("FOO", "abc&"),
        ] {
            let keywords = [before.clone(), orphan.clone()];
            assert_eq!(judged(conformance, &keywords, 1), [LOST_TF], "{before:?}");
        }
        let moved = [string("FOO", "abc&"), lit("NAXIS", "2"), orphan.clone()];
        assert_eq!(judged(conformance, &moved, 2), [LOST_TF]);
    }
    let orphan_shape = |keywords: &[Keyword], at| judged(Lenient, keywords, at);
    assert_eq!(
        orphan_shape(&[string("FOO", "abc"), orphan.clone()], 1),
        [NONCONF]
    );
    assert_eq!(
        orphan_shape(&[string("FOO", "abc&"), commentary("CONTINUE", "more")], 1),
        [NONCONF]
    );
    let between = [string("FOO", "abc&"), lit("BAR", "1"), orphan.clone()];
    assert_eq!(orphan_shape(&between, 2), [NONCONF]);
    // A trailing blank of the last piece is trimmed on reread: `'abc& '` still ends in `&`.
    assert_eq!(
        orphan_shape(&[string("FOO", "abc& "), orphan], 1),
        [LOST_TF]
    );
}

// ------------------------------------------------------------------ fit and form

/// A comment the record does not hold beside its value is not written, alone, `TargetFormat`,
/// under both values: a non-string value fits and its comment does not; a string's comment
/// past what the `CONTINUE  ''` record holds (65 characters with ` / `, 67 with `/`).
#[test]
fn a_comment_with_no_room_is_not_written_alone() {
    for conformance in BOTH {
        let value = lit("FOO", &"1".repeat(60)).with_comment("ten chars!");
        assert_eq!(alone(conformance, value), [LOST_TF]);
        for (length, want) in [
            (65, vec![NOTE_TF]),
            (67, vec![NOTE_TF]),
            (68, vec![LOST_TF]),
        ] {
            let keyword = string("FOO", &"s".repeat(66)).with_comment(&"c".repeat(length));
            assert_eq!(alone(conformance, keyword), want, "{length}");
        }
    }
}

/// `FitsStringPadding::Eight` gives way to the comment, and padding is no finding: both
/// paddings plan the same findings.
#[test]
fn padding_gives_way_and_is_no_finding() {
    // `OBJECT` under `Strict` has no chain to fall back on: one record holds it or nothing.
    for (name, comment_length) in [55, 58, 59, 60, 61, 62]
        .into_iter()
        .flat_map(|length| [("FOO", length), ("OBJECT", length)])
    {
        let keyword = string(name, "ab").with_comment(&"c".repeat(comment_length));
        let document = Document::from(with(u16_image(), &[keyword]));
        let eight = plan(&fits(Strict), &document);
        let natural = plan(
            &fits(Strict).with_fits_string_padding(FitsStringPadding::Natural),
            &document,
        );
        assert_eq!(
            on(&eight, Some(0), 0),
            on(&natural, Some(0), 0),
            "{comment_length}"
        );
        assert_eq!(on(&eight, Some(0), 0), [], "{comment_length}");
    }
}

/// A string written as a `CONTINUE` chain is a `Note`, `TargetFormat`; a keyword the standard
/// does not define is continued under both values, the `DATE` keywords the standard names
/// only under `Lenient`, and `DATEFLAG` is not one of them.
#[test]
fn a_continued_string_is_a_note() {
    let long = "x".repeat(100);
    for conformance in BOTH {
        assert_eq!(alone(conformance, string("FOO", &long)), [NOTE_TF]);
        assert_eq!(alone(conformance, string("DATEFLAG", &long)), [NOTE_TF]);
        assert_eq!(alone(conformance, lit("DATEFLAG", "T")), []);
    }
    assert_eq!(alone(Strict, string("DATE-OBS", &long)), [LOST_CONF]);
    assert_eq!(
        alone(Lenient, string("DATE-OBS", &long)),
        [NOTE_TF, NONCONF]
    );
}

/// A name outside section 4.1.2.1 that a `HIERARCH` record gives back is written in that form
/// under both values, a `Note`, `TargetFormat`, with no conformance finding.
#[test]
fn a_hierarch_name_is_a_note_under_both_values() {
    for name in ["lower", "LONGER THAN EIGHT", "Pixel size", "ESO DET CHIP"] {
        for conformance in BOTH {
            assert_eq!(alone(conformance, lit(name, "1")), [NOTE_TF], "{name}");
            assert_eq!(alone(conformance, string(name, "a")), [NOTE_TF], "{name}");
        }
    }
    // A `HIERARCH` comment no shape holds is not written, alone.
    let comment = "c".repeat(60);
    for conformance in BOTH {
        assert_eq!(
            alone(conformance, lit("LONGER NAME", "1").with_comment(&comment)),
            [LOST_TF]
        );
    }
}

/// The records `keyword` is written in, alone on a `UInt16` image, under `conformance`.
fn written(conformance: Conformance, keyword: Keyword) -> Vec<String> {
    let document = Document::from(with(u16_image(), &[keyword]));
    let mut writer = fits(conformance)
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens");
    writer
        .write_image(astroframe::SampleSlice::U16(&[0; 12]))
        .expect("writes");
    let (bytes, _) = writer.finish().expect("finishes");
    bytes
        .chunks(80)
        .map(|r| String::from_utf8_lossy(r).into_owned())
        .collect()
}

/// A name the `HIERARCH` record holds, beside a value or comment that only the name-field form
/// holds: `Lenient` writes the name-field form, `NonConforming` as every name-field name is, and
/// keeps all of it; `Strict` writes the `HIERARCH` form with its fit, the comment alone
/// `NotWritten` and a value by the value rules. A name the field does not hold keeps the
/// `HIERARCH` fit under both.
#[test]
fn lenient_takes_the_name_field_form_where_hierarch_cannot_hold_the_item() {
    // `ET CHIP = 1 / ` is 14 bytes and leaves 66 for the comment; `HIERARCH ET CHIP=1/`
    // leaves 61.
    let comment = "c".repeat(66);
    let commented = lit("ET CHIP", "1").with_comment(&comment);
    assert_eq!(alone(Lenient, commented.clone()), [NONCONF]);
    let records = written(Lenient, commented.clone());
    assert!(
        records.contains(&format!("ET CHIP = 1 / {comment}")),
        "{records:?}"
    );
    assert_eq!(alone(Strict, commented.clone()), [LOST_TF]);
    let records = written(Strict, commented);
    assert!(
        records
            .iter()
            .any(|r| r.starts_with("HIERARCH ET CHIP = 1")),
        "{records:?}"
    );
    // A 70-byte value fills the name-field record and no `HIERARCH` record.
    let long = lit("ET CHIP", &"1".repeat(70));
    assert_eq!(alone(Lenient, long.clone()), [NONCONF]);
    assert!(written(Lenient, long.clone()).contains(&format!("ET CHIP = {}", "1".repeat(70))));
    assert_eq!(alone(Strict, long), [LOST_TF]);
    // Where `HIERARCH` holds everything, it is the form under both values.
    for conformance in BOTH {
        assert_eq!(
            alone(
                conformance,
                lit("ET CHIP", "1").with_comment(&"c".repeat(61))
            ),
            [NOTE_TF]
        );
    }
}

/// Blanks the reader trims are `Altered`, `TargetFormat`, under both values: at the end of a
/// string, at either end of a non-string value, at either end of a comment. A string whose
/// comment rides `CONTINUE  ''` keeps its trailing blanks, and has only the chain's `Note`; a
/// chained string without one ends in the blank and is `Altered`.
#[test]
fn trimmed_blanks_are_altered() {
    for conformance in BOTH {
        for keyword in [
            string("FOO", "abc "),
            lit("FOO", " 5"),
            lit("FOO", "5 "),
            lit("FOO", "1").with_comment(" c"),
            lit("FOO", "1").with_comment("c "),
            string("FOO", &format!("{} ", "x".repeat(99))),
        ] {
            assert_eq!(
                alone(conformance, keyword.clone()),
                [ALTERED_TF],
                "{keyword:?}"
            );
        }
        let kept = string("FOO", &format!("{} ", "x".repeat(65))).with_comment(&"c".repeat(60));
        assert_eq!(alone(conformance, kept), [NOTE_TF]);
    }
}

/// An empty comment is not omitted, and is no finding.
#[test]
fn an_empty_comment_is_written() {
    for conformance in BOTH {
        assert_eq!(alone(conformance, lit("FOO", "1").with_comment("")), []);
        assert_eq!(alone(conformance, string("FOO", "a").with_comment("")), []);
    }
}

/// A keyword the writer does not own passes through as text: `DATE`, `ORIGIN`, `EXTNAME`,
/// `ROWORDER`, `LONGSTRN`, duplicates included, and what a reserved keyword's value says is
/// not judged.
#[test]
fn keywords_the_writer_does_not_own_pass_through() {
    let keywords = [
        string("DATE", "2026-01-01"),
        string("ORIGIN", "here"),
        string("EXTNAME", "SCI"),
        string("ROWORDER", "TOP-DOWN"),
        string("LONGSTRN", "OGIP 1.0"),
        string("DATE-OBS", "not a date"),
        string("BUNIT", "no unit"),
        lit("CD1_1", "1.0"),
        lit("PC1_1", "1.0"),
        lit("FOO", "1"),
        lit("FOO", "1"),
        lit("TEMP01", "1"),
        lit("PV1_0", "1.0"),
        lit("EXPTIME", "30"),
        // An integer spelling satisfies a real-typed keyword.
        lit("DATAMAX", "30"),
        lit("CRVAL1", "5"),
        // The table and pixel-list forms of Table 22 pass in an image HDU.
        string("TCTYP3", "RA---TAN"),
        lit("TCRVL3", "1.5"),
        lit("BLOCKED", "T"),
        lit("FOO", "(1, 2)"),
        lit("FOO", ""),
    ];
    for conformance in BOTH {
        let document = Document::from(with(u16_image(), &keywords));
        let plan = plan(&fits(conformance), &document);
        assert!(
            !plan
                .report()
                .findings()
                .iter()
                .any(|f| f.position().is_some()),
            "{}",
            plan.report()
        );
    }
}

/// A reserved logical keyword is typed by the reader's logical lexer: `T` and `F` both state a
/// logical, and no spelling the lexer refuses does.
#[test]
fn a_reserved_logical_keyword_is_typed_by_the_readers_lexer() {
    for conformance in BOTH {
        assert!(alone(conformance, lit("BLOCKED", "T")).is_empty());
        assert!(alone(conformance, lit("BLOCKED", "F")).is_empty());
        assert!(!alone(conformance, lit("BLOCKED", "t")).is_empty());
        assert!(!alone(conformance, lit("BLOCKED", "1")).is_empty());
    }
}

/// A keyword built by a constructor is judged as one a reader produced with the same name,
/// kind, text and comment. The origin is not part of that tuple: a data-less primary's cards,
/// reported `PrimaryHeader`, are judged as the same keywords built with `Image`.
#[cfg(feature = "read")]
#[test]
fn a_constructed_keyword_is_judged_as_a_read_one() {
    use astroframe::{KeywordOrigin, Reader, ValueKind};
    use common::{Hdu, empty_primary, file};
    use std::io::Cursor;

    fn rebuild(keywords: &[Keyword]) -> Vec<Keyword> {
        keywords
            .iter()
            .map(|k| {
                let base = match k.value_kind() {
                    ValueKind::CharacterString => string(k.name(), k.value()),
                    ValueKind::Other => lit(k.name(), k.value()),
                    _ => commentary(k.name(), ""),
                };
                match k.comment() {
                    Some(c) => base.with_comment(c),
                    None => base,
                }
            })
            .collect()
    }
    let extension = || {
        Hdu::extension("IMAGE")
            .image_2d(16, 4, 3)
            .card("PCOUNT", "0")
            .card("GCOUNT", "1")
            .card("BZERO", "32768")
            .card("INHERIT", "T")
            .data_i16(&[0; 12])
    };
    let array_primary = file(&[
        Hdu::primary()
            .image_2d(16, 4, 3)
            .card("BZERO", "32768")
            .card_with_comment("OBJECT", "42", "a number")
            .card("lower", "1")
            .commentary("HISTORY", "done ")
            .data_i16(&[0; 12]),
        extension(),
    ]);
    let data_less_primary = file(&[
        empty_primary()
            .card("EXTEND", "T")
            .card("OBSERVER", "'A '")
            .card("date obs", "1")
            .commentary("HISTORY", "done "),
        extension(),
    ]);
    for bytes in [array_primary, data_less_primary] {
        let mut reader = Reader::seekable(Cursor::new(bytes)).expect("constructs");
        let mut read = Document::new();
        while reader.next_image().expect("advances") {
            let header = reader.current_header().expect("advanced");
            read.push_header(&header).expect("one source");
        }
        let mut built = read.clone();
        *built.keywords_mut() = rebuild(read.keywords());
        for spec in built.images_mut() {
            let rebuilt = rebuild(spec.keywords());
            *spec.keywords_mut() = rebuilt;
        }
        let tagged = read
            .keywords()
            .iter()
            .all(|k| k.origin() == KeywordOrigin::PrimaryHeader);
        assert!(tagged);
        for conformance in BOTH {
            let shapes = |document: &Document| -> Vec<_> {
                plan(&fits(conformance), document)
                    .report()
                    .findings()
                    .iter()
                    .map(|f| (f.image(), f.position(), f.effect(), f.cause()))
                    .collect()
            };
            let read_shapes = shapes(&read);
            assert!(read_shapes.iter().any(|f| f.1.is_some()));
            assert_eq!(read_shapes, shapes(&built), "{conformance:?}");
        }
    }
}

// ------------------------------------------------------------------ attributes

/// Step 5.2 on FITS: a stated range is `NotWritten`, `TargetFormat`, or a `Note` when it is the
/// default a reread reports, compared bit for bit.
#[test]
fn a_stated_range_has_no_home() {
    let bounds = |spec: ImageSpec, range: Option<SampleRange>| {
        let mut spec = spec;
        spec.bounds = range;
        let plan = plan(&fits(Strict), &Document::from(spec));
        plan.report()
            .findings()
            .iter()
            .filter(|f| f.subject() == Subject::Attribute("bounds"))
            .map(|f| (f.effect(), f.cause()))
            .collect::<Vec<_>>()
    };
    let range = |lo, hi| SampleRange::new(lo, hi);
    assert_eq!(bounds(u16_image(), range(0.0, 65535.0)), [NOTE_TF]);
    assert_eq!(
        bounds(image(SampleFormat::U8, 1), range(0.0, 255.0)),
        [NOTE_TF]
    );
    assert_eq!(bounds(u16_image(), range(0.0, 65534.0)), [LOST_TF]);
    assert_eq!(bounds(u16_image(), range(-0.0, 65535.0)), [LOST_TF]);
    // A signed image rereads with no default, so any range it states is lost.
    assert_eq!(
        bounds(image(SampleFormat::I16, 1), range(0.0, 65535.0)),
        [LOST_TF]
    );
    assert_eq!(
        bounds(image(SampleFormat::F32, 1), range(0.0, 1.0)),
        [LOST_TF]
    );
    assert_eq!(bounds(u16_image(), None), []);
}

/// Step 5.3 on FITS: each attribute with no FITS home is `NotWritten`, `TargetFormat`, named by
/// its field, in declaration order; a value equal bit for bit to the XISF default is none.
#[test]
fn attributes_with_no_fits_home_are_not_written() {
    let mut spec = image(SampleFormat::U16, 3);
    spec.color_space = Some(ColorSpace::Rgb);
    spec.pixel_storage = Some(PixelStorage::Normal);
    spec.offset = Some(1.0);
    spec.orientation = Some(Orientation::Flip);
    spec.image_type = Some(ImageType::Light);
    spec.id = Some("frame".into());
    spec.uuid = Some("a".into());
    spec.cfa = Some(Cfa::new("RGGB", 2, 2));
    spec.resolution = Some(Resolution::new(72.0, 72.0, ResolutionUnit::Centimetre));
    let mut midtones = DisplayFunction::default().midtones();
    midtones.red_gray = 0.25;
    spec.display_function = Some(DisplayFunction::default().with_midtones(midtones));
    let plan = plan(&fits(Strict), &Document::from(spec));
    let names: Vec<_> = plan
        .report()
        .findings()
        .iter()
        .map(|f| {
            assert_eq!((f.effect(), f.cause()), LOST_TF);
            match f.subject() {
                Subject::Attribute(name) => name,
                other => panic!("{other:?}"),
            }
        })
        .collect();
    assert_eq!(
        names,
        [
            "color_space",
            "pixel_storage",
            "offset",
            "orientation",
            "image_type",
            "id",
            "uuid",
            "cfa",
            "resolution",
            "display_function",
        ]
    );
    // The defaults, bit for bit.
    let mut defaults = u16_image();
    defaults.color_space = Some(ColorSpace::Gray);
    defaults.pixel_storage = Some(PixelStorage::Planar);
    defaults.offset = Some(0.0);
    defaults.orientation = Some(Orientation::Identity);
    defaults.resolution = Some(Resolution::new(72.0, 72.0, ResolutionUnit::Inch));
    defaults.display_function = Some(DisplayFunction::default());
    let plan = self::plan(&fits(Strict), &Document::from(defaults.clone()));
    assert!(plan.report().findings().is_empty(), "{}", plan.report());
    defaults.offset = Some(-0.0);
    let plan = self::plan(&fits(Strict), &Document::from(defaults));
    assert_eq!(
        plan.report().findings()[0].subject(),
        Subject::Attribute("offset")
    );
}

/// The colour space: `Rgb` and `CieLab` have no FITS statement, `Gray` on one channel is none,
/// and `Gray` on several designates alpha channels FITS cannot state. No card is invented for
/// it, and no `ROWORDER` from an orientation.
#[test]
fn the_colour_space_on_fits() {
    let color = |space: ColorSpace, channels: u32| {
        let mut spec = image(SampleFormat::U16, channels);
        spec.color_space = Some(space);
        let plan = plan(&fits(Strict), &Document::from(spec));
        plan.report()
            .findings()
            .iter()
            .map(|f| (f.effect(), f.cause()))
            .collect::<Vec<_>>()
    };
    assert_eq!(color(ColorSpace::Rgb, 3), [LOST_TF]);
    assert_eq!(color(ColorSpace::CieLab, 3), [LOST_TF]);
    assert_eq!(color(ColorSpace::Gray, 1), []);
    assert_eq!(color(ColorSpace::Gray, 2), [LOST_TF]);
    let mut rgb = image(SampleFormat::U16, 3);
    rgb.color_space = Some(ColorSpace::Rgb);
    rgb.orientation = Some(Orientation::Rotate90);
    // SIMPLE, BITPIX, NAXIS, NAXIS1 to NAXIS3, BSCALE, BZERO, END: nothing more.
    assert_eq!(records(&fits(Strict), &Document::from(rgb)), 9);
}

/// A source range the reader could not use, with none stated since, is `NotWritten`,
/// `ValueUnavailable`, once, for an integer or a float image; stating `bounds` is the statement
/// and the record then raises nothing more than a stated range does.
#[cfg(all(feature = "read", feature = "xisf"))]
#[test]
fn an_unusable_source_range_is_value_unavailable() {
    use astroframe::Reader;
    use common::xisf::{Unit, le_f32};
    use std::io::Cursor;

    for (template, data) in [
        (
            r#"<Image geometry="2:2:1" sampleFormat="Float32" {loc}/>"#,
            le_f32(&[0.5; 4]),
        ),
        (
            r#"<Image geometry="2:2:1" sampleFormat="UInt16" bounds="5:5" {loc}/>"#,
            vec![0; 8],
        ),
    ] {
        let bytes = Unit::new().attached(template, data).build();
        let mut reader = Reader::seekable(Cursor::new(bytes)).expect("constructs");
        assert!(reader.next_image().expect("advances"));
        let header = reader.current_header().expect("advanced");
        let spec = ImageSpec::from_header(&header).expect("decodable");
        let unavailable: Shape = (Effect::NotWritten, Some(Cause::ValueUnavailable));
        let bounds = |spec: ImageSpec| {
            plan(&fits(Strict), &Document::from(spec))
                .report()
                .findings()
                .iter()
                .filter(|f| f.subject() == Subject::Attribute("bounds"))
                .map(|f| (f.effect(), f.cause()))
                .collect::<Vec<_>>()
        };
        assert_eq!(bounds(spec.clone()), [unavailable], "{template}");
        let mut stated = spec;
        stated.bounds = SampleRange::new(0.0, 1.0);
        assert_eq!(bounds(stated), [LOST_TF], "{template}");
    }
}

/// An XISF image with no properties and no attribute off its default converts to FITS
/// losslessly.
#[cfg(all(feature = "read", feature = "xisf"))]
#[test]
fn xisf_to_fits_is_lossless_for_a_plain_image() {
    use astroframe::Reader;
    use common::xisf::Unit;
    use std::io::Cursor;

    let bytes = Unit::new().image_u16(2, 2, 1, &[1, 2, 3, 4]).build();
    let mut reader = Reader::seekable(Cursor::new(bytes)).expect("constructs");
    assert!(reader.next_image().expect("advances"));
    let header = reader.current_header().expect("advanced");
    let document = Document::from_header(&header).expect("decodable");
    for conformance in BOTH {
        let plan = plan(&fits(conformance), &document);
        assert!(plan.is_lossless(), "{}", plan.report());
    }
}

// ------------------------------------------------------------------ properties

/// FITS has no home for a property: every one is `NotWritten`, `TargetFormat`, once, document
/// and image alike, whatever its value; a document copy of a property an XISF writer generates
/// is a `Note`, `WriterOwned`.
#[test]
fn properties_have_no_fits_home() {
    let object = Property::new("Observation:Object:Name", PropertyType::String, "M31");
    let generated = [
        "XISF:CreationTime",
        "XISF:CreatorApplication",
        "XISF:CreatorModule",
        "XISF:CreatorOS",
        "XISF:CompressionCodecs",
        "XISF:CompressionLevel",
        "XISF:ChecksumAlgorithms",
        "XISF:BlockAlignmentSize",
        "XISF:MaxInlineBlockSize",
        "XISF:OutputHints",
    ];
    let mut spec = u16_image();
    spec.properties_mut().push(object.clone());
    spec.properties_mut().push(Property::new(
        "XISF:CreatorApplication",
        PropertyType::String,
        "x",
    ));
    let mut document = two(spec, u16_image());
    document.properties_mut().push(object);
    for id in generated {
        document
            .properties_mut()
            .push(Property::new(id, PropertyType::String, "x"));
    }
    let plan = plan(&fits(Strict), &document);
    let on_properties: Vec<_> = plan
        .report()
        .findings()
        .iter()
        .filter(|f| matches!(f.subject(), Subject::Property(_)))
        .map(|f| (f.image(), f.position(), f.effect(), f.cause()))
        .collect();
    let mut want = vec![(None, Some(0), LOST_TF.0, LOST_TF.1)];
    want.extend((1..=10).map(|at| (None, Some(at), NOTE_WO.0, NOTE_WO.1)));
    // An image's own copy of a generated identifier is a property like any other.
    want.push((Some(0), Some(0), LOST_TF.0, LOST_TF.1));
    want.push((Some(0), Some(1), LOST_TF.0, LOST_TF.1));
    assert_eq!(on_properties, want, "{}", plan.report());
}

// ------------------------------------------------------------------ sizes and limits

fn notes(options: &WriteOptions, document: &Document) -> Vec<String> {
    plan(options, document)
        .report()
        .findings()
        .iter()
        .filter(|f| f.cause() == Some(Cause::ReaderLimits))
        .map(|f| {
            assert_eq!(f.effect(), Effect::Note);
            assert_eq!(f.subject(), Subject::Document);
            let detail = f.detail();
            let cap = detail
                .strip_prefix("`Limits::")
                .and_then(|d| d.split('`').next())
                .expect("names the cap");
            cap.to_owned()
        })
        .collect()
}

fn limits(set: impl FnOnce(&mut Limits)) -> WriteOptions {
    let mut limits = Limits::default();
    set(&mut limits);
    fits(Strict).with_limits(limits)
}

/// Each cap the reader would refuse the output at is one `Note`, `ReaderLimits`, measured as
/// the reader measures it, and none refuses.
#[test]
fn each_cap_the_output_exceeds_is_a_note() {
    let document = Document::from(u16_image());
    let cases: [(&str, WriteOptions, Document); 9] = [
        (
            "images_per_source",
            limits(|l| l.images_per_source = 1),
            two(u16_image(), u16_image()),
        ),
        // 12 samples.
        (
            "total_samples",
            limits(|l| l.total_samples = 11),
            document.clone(),
        ),
        // 24 bytes at the written width.
        (
            "decoded_output_bytes",
            limits(|l| l.decoded_output_bytes = 23),
            document.clone(),
        ),
        // A row of 4 two-byte samples.
        (
            "materialized_bytes",
            limits(|l| l.materialized_bytes = 7),
            document.clone(),
        ),
        // The data unit, padded.
        (
            "skipped_block_bytes",
            limits(|l| l.skipped_block_bytes = 2879),
            document.clone(),
        ),
        (
            "fits_header_cards",
            limits(|l| l.fits_header_cards = 7),
            document.clone(),
        ),
        (
            "fits_header_bytes",
            limits(|l| l.fits_header_bytes = 2880),
            Document::from(with(
                u16_image(),
                &(0..40)
                    .map(|i| lit(&format!("K{i}"), "1"))
                    .collect::<Vec<_>>(),
            )),
        ),
        (
            "hdus_per_advance",
            limits(|l| l.hdus_per_advance = 0).with_fits_layout(FitsLayout::Extensions),
            document.clone(),
        ),
        (
            "keyword_value_bytes",
            limits(|l| l.keyword_value_bytes = 99),
            Document::from(with(u16_image(), &[string("FOO", &"x".repeat(100))])),
        ),
    ];
    for (cap, options, document) in &cases {
        assert_eq!(notes(options, document), [*cap], "{cap}");
        assert!(!options.plan(document).is_refused());
        // One more and it fits.
        let mut raised = options.limits;
        match *cap {
            "images_per_source" => raised.images_per_source += 1,
            "total_samples" => raised.total_samples += 1,
            "decoded_output_bytes" => raised.decoded_output_bytes += 1,
            "materialized_bytes" => raised.materialized_bytes += 1,
            "skipped_block_bytes" => raised.skipped_block_bytes += 1,
            "fits_header_cards" => raised.fits_header_cards += 1,
            "fits_header_bytes" => raised.fits_header_bytes += 2880,
            "hdus_per_advance" => raised.hdus_per_advance += 1,
            _ => raised.keyword_value_bytes += 1,
        }
        let raised = options.clone().with_limits(raised);
        assert_eq!(notes(&raised, document), Vec::<String>::new(), "{cap}");
    }
    // The reader reads a header's first block whatever its cap.
    assert_eq!(
        notes(&limits(|l| l.fits_header_bytes = 80), &document),
        Vec::<String>::new()
    );
    // A primary that holds the image advances over nothing.
    assert_eq!(
        notes(&limits(|l| l.hdus_per_advance = 0), &document),
        Vec::<String>::new()
    );
}

/// The excesses the defaults meet: more than 256 images, a 549-megapixel image, a string of
/// more than 4096 cards. Each is a note and the write proceeds; a caller that reads with raised
/// limits passes them and gets none.
#[test]
fn the_defaults_meet_the_callers_data() {
    let many = {
        let mut document = Document::from(image(SampleFormat::U8, 1));
        for _ in 0..256 {
            document.push(image(SampleFormat::U8, 1));
        }
        document
    };
    assert_eq!(notes(&fits(Strict), &many), ["images_per_source"]);
    let big = Document::from(ImageSpec::new(27_000, 20_334, 3, SampleFormat::U16).expect("sizes"));
    let got = notes(&fits(Strict), &big);
    assert!(got.contains(&"total_samples".to_owned()), "{got:?}");
    assert!(got.contains(&"decoded_output_bytes".to_owned()), "{got:?}");
    let long = Document::from(with(u16_image(), &[string("FOO", &"x".repeat(67 * 4200))]));
    let got = notes(&fits(Strict), &long);
    assert!(got.contains(&"fits_header_cards".to_owned()), "{got:?}");
    let mut raised = Limits::default();
    raised.images_per_source = 1 << 20;
    raised.total_samples = u64::MAX;
    raised.decoded_output_bytes = u64::MAX;
    raised.materialized_bytes = u64::MAX;
    raised.skipped_block_bytes = u64::MAX;
    raised.fits_header_cards = u32::MAX;
    raised.fits_header_bytes = u64::MAX;
    raised.keyword_value_bytes = u64::MAX;
    for document in [&many, &big, &long] {
        let options = fits(Strict).with_limits(raised);
        assert_eq!(notes(&options, document), Vec::<String>::new());
    }
}

/// A header's length depends on its record count only, so every header size is known at plan
/// time: a `CONTINUE` chain is counted record by record.
#[test]
fn a_header_is_counted_record_by_record() {
    let base = records(&fits(Strict), &Document::from(u16_image()));
    for (length, chain) in [(68, 1), (69, 2), (134, 2), (135, 3)] {
        let document = Document::from(with(u16_image(), &[string("FOO", &"x".repeat(length))]));
        assert_eq!(records(&fits(Strict), &document), base + chain, "{length}");
    }
    let checksum = fits(Strict).with_fits_checksum(true);
    assert_eq!(records(&checksum, &Document::from(u16_image())), base + 2);
}

// ------------------------------------------------------------------ the bytes

/// What the writer carries out, asserted on the bytes it hands the sink and with no reader,
/// which forgives what these tests exist to catch: a data unit padded with spaces, a padding
/// rule broken. Expected records are typed here, never built by the reader's fixture helpers.
mod bytes {
    use super::*;
    use astroframe::{FitsStringPadding::Natural, SampleSlice};
    use common::appendix_a::assert_conforming_fits_parses;

    const BLOCK: usize = 2880;

    /// The file `options` writes for `document`, each image's samples given whole.
    pub(super) fn written(
        options: &WriteOptions,
        document: &Document,
        samples: &[SampleSlice<'_>],
    ) -> Vec<u8> {
        let plan = options.plan(document);
        assert!(!plan.is_refused(), "{}", plan.report());
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        for run in samples {
            writer.write_image(*run).expect("writes");
        }
        let (bytes, report) = writer.finish().expect("finishes");
        assert_conforming_fits_parses(&bytes, &report, "the written file");
        bytes
    }

    /// One HDU as the bytes lay it out: its records up to and including `END`, the header
    /// unit, and the data unit with its fill.
    pub(super) struct Unit<'a> {
        pub records: Vec<&'a str>,
        pub header: &'a [u8],
        pub data: &'a [u8],
    }

    impl Unit<'_> {
        /// The value field of the first record named `name`: bytes 11 to 30, trimmed.
        fn value(&self, name: &str) -> Option<&str> {
            let key = format!("{name:<8}= ");
            self.records
                .iter()
                .find(|r| r.starts_with(&key))
                .map(|r| r[10..30].trim())
        }

        /// The names in bytes 1 to 8 of each record, `END` included.
        pub fn names(&self) -> Vec<&str> {
            self.records.iter().map(|r| r[..8].trim_end()).collect()
        }
    }

    /// Splits a file into its HDUs: records to `END`, the header to its block boundary, then a
    /// data unit of `|BITPIX| / 8` times the product of the axes, to its block boundary.
    pub(super) fn units(bytes: &[u8]) -> Vec<Unit<'_>> {
        assert_eq!(bytes.len() % BLOCK, 0, "the file is not whole blocks");
        let mut units = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            let mut records = Vec::new();
            let mut end = at;
            loop {
                let record = std::str::from_utf8(&bytes[end..end + 80]).expect("ASCII");
                end += 80;
                records.push(record);
                if record.starts_with("END     ") {
                    break;
                }
            }
            let header_end = end.div_ceil(BLOCK) * BLOCK;
            let mut unit = Unit {
                records,
                header: &bytes[at..header_end],
                data: &[],
            };
            let bitpix: i64 = unit
                .value("BITPIX")
                .expect("BITPIX")
                .parse()
                .expect("integer");
            let naxis: usize = unit
                .value("NAXIS")
                .expect("NAXIS")
                .parse()
                .expect("integer");
            let mut length = (bitpix.unsigned_abs() / 8) as usize;
            for n in 1..=naxis {
                let axis: usize = unit
                    .value(&format!("NAXIS{n}"))
                    .expect("an axis")
                    .parse()
                    .expect("integer");
                length *= axis;
            }
            if naxis == 0 {
                length = 0;
            }
            let data_end = header_end + length.div_ceil(BLOCK) * BLOCK;
            unit.data = &bytes[header_end..data_end];
            units.push(unit);
            at = data_end;
        }
        units
    }

    /// The header records of a 1 × 1 `U8` image carrying `keywords`, after the mandatory
    /// cards and before `END`.
    fn cards(options: &WriteOptions, keywords: &[Keyword]) -> Vec<String> {
        let document = Document::from(with(image(SampleFormat::U8, 1), keywords));
        let bytes = written(options, &document, &[SampleSlice::U8(&[0; 12])]);
        let unit = units(&bytes).remove(0);
        let records = &unit.records[5..unit.records.len() - 1];
        records.iter().map(|r| r.trim_end().to_owned()).collect()
    }

    /// One typed record, its blanks to byte 80 left implicit.
    fn line(text: &str) -> String {
        assert!(text.len() <= 80, "{text}");
        format!("{text:<80}")
    }

    /// Criterion 15: one whole file, as typed lines and data bytes. Layout is pinned here and
    /// nowhere else.
    #[test]
    fn one_whole_file_is_the_literal() {
        let mut spec = ImageSpec::new(2, 2, 1, SampleFormat::U16).expect("sizes");
        spec.keywords_mut().push(Keyword::string("OBJECT", "M31"));
        spec.keywords_mut()
            .push(Keyword::commentary("HISTORY", "calibrated"));
        let bytes = written(
            &fits(Strict),
            &Document::from(spec),
            &[SampleSlice::U16(&[0, 1, 32768, 65535])],
        );
        let mut want = [
            "SIMPLE  =                    T",
            "BITPIX  =                   16",
            "NAXIS   =                    2",
            "NAXIS1  =                    2",
            "NAXIS2  =                    2",
            "BSCALE  =                    1",
            "BZERO   =                32768",
            "OBJECT  = 'M31     '",
            "HISTORY calibrated",
            "END",
        ]
        .map(line)
        .concat()
        .into_bytes();
        want.extend(std::iter::repeat_n(b' ', 26 * 80));
        assert_eq!(want.len(), BLOCK);
        want.extend([0x80, 0x00, 0x80, 0x01, 0x00, 0x00, 0x7F, 0xFF]);
        want.extend(std::iter::repeat_n(0u8, BLOCK - 8));
        assert_eq!(bytes.len(), want.len());
        for (n, (got, want)) in bytes.chunks(80).zip(want.chunks(80)).enumerate() {
            assert_eq!(
                String::from_utf8_lossy(got),
                String::from_utf8_lossy(want),
                "record {n}"
            );
        }
        assert!(bytes == want);
    }

    /// The Table 11 flip on the emitted bytes: the sign bit inverted, big-endian, for all
    /// 65 536 `U16` values and for the named values at 32 and 64 bits, under `BSCALE = 1` and
    /// the exact `BZERO` of each width.
    /// A pair is told from (1, 0) by its bits: `BZERO = -0` is written, and a reread reports the
    /// zero's sign as stated, where an absent card would reread as a positive zero.
    #[test]
    fn a_negative_zero_bzero_is_written() {
        let spec = image(SampleFormat::F32, 1)
            .with_fits_scaling(1.0, -0.0)
            .expect("a pair");
        let plan = plan(&fits(Strict), &Document::from(spec.clone()));
        assert!(plan.report().findings().is_empty(), "{}", plan.report());
        let bytes = written(
            &fits(Strict),
            &Document::from(spec),
            &[SampleSlice::F32(&[1.5; 12])],
        );
        let unit = units(&bytes).remove(0);
        assert_eq!(unit.value("BSCALE"), Some("1"));
        assert_eq!(unit.value("BZERO"), Some("-0"));
        let mut reader = astroframe::Reader::seekable(std::io::Cursor::new(bytes)).expect("opens");
        assert!(reader.next_image().expect("an image"));
        match reader.current_header().expect("a header").scaling() {
            Some(Scaling::Fits { bscale, bzero }) => {
                assert_eq!(
                    (bscale.to_bits(), bzero.to_bits()),
                    (1f64.to_bits(), (-0f64).to_bits())
                );
            }
            other => panic!("no FITS pair: {other:?}"),
        }
    }

    #[test]
    fn the_table_11_flip_is_on_the_emitted_bytes() {
        let all: Vec<u16> = (0..=u16::MAX).collect();
        let document =
            Document::from(ImageSpec::new(256, 256, 1, SampleFormat::U16).expect("sizes"));
        let bytes = written(&fits(Strict), &document, &[SampleSlice::U16(&all)]);
        let unit = units(&bytes).remove(0);
        for (i, v) in all.iter().enumerate() {
            assert_eq!(
                unit.data[2 * i..2 * i + 2],
                (v ^ 0x8000).to_be_bytes(),
                "{v}"
            );
        }
        assert_eq!(unit.value("BITPIX"), Some("16"));
        assert_eq!(unit.value("BSCALE"), Some("1"));
        assert_eq!(unit.value("BZERO"), Some("32768"));

        let u32s = [
            0,
            1,
            (1 << 31) - 1,
            1 << 31,
            (1 << 31) + 1,
            u32::MAX - 1,
            u32::MAX,
        ];
        let document = Document::from(ImageSpec::new(7, 1, 1, SampleFormat::U32).expect("sizes"));
        let bytes = written(&fits(Strict), &document, &[SampleSlice::U32(&u32s)]);
        let unit = units(&bytes).remove(0);
        for (i, v) in u32s.iter().enumerate() {
            assert_eq!(
                unit.data[4 * i..4 * i + 4],
                (v ^ (1 << 31)).to_be_bytes(),
                "{v}"
            );
        }
        assert_eq!(unit.value("BITPIX"), Some("32"));
        assert_eq!(unit.value("BZERO"), Some("2147483648"));

        let u64s = [
            0,
            1,
            (1 << 63) - 1,
            1 << 63,
            (1 << 63) + 1,
            u64::MAX - 1,
            u64::MAX,
        ];
        let document = Document::from(ImageSpec::new(7, 1, 1, SampleFormat::U64).expect("sizes"));
        let bytes = written(&fits(Strict), &document, &[SampleSlice::U64(&u64s)]);
        let unit = units(&bytes).remove(0);
        for (i, v) in u64s.iter().enumerate() {
            assert_eq!(
                unit.data[8 * i..8 * i + 8],
                (v ^ (1 << 63)).to_be_bytes(),
                "{v}"
            );
        }
        assert_eq!(unit.value("BITPIX"), Some("64"));
        assert_eq!(unit.value("BSCALE"), Some("1"));
        assert_eq!(unit.value("BZERO"), Some("9223372036854775808"));
    }

    /// Every other format is stored big-endian as its bits, with no flip; floats keep every
    /// bit, NaN payloads, signalling NaNs and `-0.0` included; and a stated pair is written as
    /// stated beside samples it is not applied to.
    #[test]
    fn every_format_is_stored_big_endian_as_supplied() {
        fn check(spec: ImageSpec, samples: SampleSlice<'_>, bitpix: &str, want: Vec<u8>) {
            let format = spec.sample_format();
            for pair in [None, Some((0.5, -3.0))] {
                let spec = match pair {
                    Some((s, z)) => spec.clone().with_fits_scaling(s, z).expect("pair"),
                    None => spec.clone(),
                };
                let bytes = written(&fits(Strict), &Document::from(spec), &[samples]);
                let unit = units(&bytes).remove(0);
                assert_eq!(unit.value("BITPIX"), Some(bitpix), "{format:?}");
                assert_eq!(unit.data[..want.len()], want[..], "{format:?}, {pair:?}");
                assert!(
                    unit.data[want.len()..].iter().all(|&b| b == 0),
                    "{format:?}"
                );
                let scaling = (unit.value("BSCALE"), unit.value("BZERO"));
                match pair {
                    None => assert_eq!(scaling, (None, None), "{format:?}"),
                    Some(_) => assert_eq!(scaling, (Some("0.5"), Some("-3")), "{format:?}"),
                }
            }
        }
        let spec = |format| ImageSpec::new(4, 1, 1, format).expect("sizes");
        let u8s = [0u8, 1, 128, 255];
        check(
            spec(SampleFormat::U8),
            SampleSlice::U8(&u8s),
            "8",
            u8s.to_vec(),
        );
        let i16s = [i16::MIN, -1, 257, i16::MAX];
        let want = i16s.iter().flat_map(|v| v.to_be_bytes()).collect();
        check(spec(SampleFormat::I16), SampleSlice::I16(&i16s), "16", want);
        let i32s = [i32::MIN, -1, 257, i32::MAX];
        let want = i32s.iter().flat_map(|v| v.to_be_bytes()).collect();
        check(spec(SampleFormat::I32), SampleSlice::I32(&i32s), "32", want);
        let i64s = [i64::MIN, -1, 257, i64::MAX];
        let want = i64s.iter().flat_map(|v| v.to_be_bytes()).collect();
        check(spec(SampleFormat::I64), SampleSlice::I64(&i64s), "64", want);
        let f32s = [
            -0.0f32,
            f32::from_bits(1),
            f32::NEG_INFINITY,
            f32::from_bits(0x7FC0_1234),
            f32::from_bits(0x7F80_0001),
            f32::from_bits(0xFFC0_0000),
            0.1,
            f32::INFINITY,
        ];
        let spec8 = |format| ImageSpec::new(8, 1, 1, format).expect("sizes");
        let want = f32s
            .iter()
            .flat_map(|v| v.to_bits().to_be_bytes())
            .collect();
        check(
            spec8(SampleFormat::F32),
            SampleSlice::F32(&f32s),
            "-32",
            want,
        );
        let f64s = [
            -0.0f64,
            f64::from_bits(1),
            f64::NEG_INFINITY,
            f64::from_bits(0x7FF8_0000_0000_1234),
            f64::from_bits(0x7FF0_0000_0000_0001),
            f64::from_bits(0xFFF8_0000_0000_0000),
            0.1,
            f64::INFINITY,
        ];
        let want = f64s
            .iter()
            .flat_map(|v| v.to_bits().to_be_bytes())
            .collect();
        check(
            spec8(SampleFormat::F64),
            SampleSlice::F64(&f64s),
            "-64",
            want,
        );
    }

    /// FITS structure over each layout, channel count and `BITPIX`: whole blocks with nothing
    /// after the last; header bytes printable; the mandatory cards first, once each and in
    /// fixed format; `NAXIS` 2 or 3; `END` blank to byte 80 and spaces after it; data zero
    /// filled; a data-less primary with no data unit.
    #[test]
    fn fits_structure_is_asserted_on_the_bytes() {
        use SampleFormat::{F32, F64, I16, I32, I64, U8, U16, U32, U64};
        let layouts = [
            FitsLayout::Derived,
            FitsLayout::PrimaryImage,
            FitsLayout::Extensions,
        ];
        for layout in layouts {
            for channels in [1, 3] {
                for format in [U8, U16, I16, U32, I32, U64, I64, F32, F64] {
                    let spec = || ImageSpec::new(5, 3, channels, format).expect("sizes");
                    let mut document = Document::from(spec());
                    document.push(spec());
                    let options = fits(Strict).with_fits_layout(layout);
                    let count = (15 * channels) as usize;
                    let samples = common_samples(format, count);
                    let bytes = written(&options, &document, &[samples.slice(), samples.slice()]);
                    let what = format!("{layout:?}, {channels} channels, {format:?}");
                    structure(&bytes, &document, &what);
                }
            }
        }
    }

    /// One buffer of each format, of `count` samples.
    struct Buffer(astroframe::Samples);

    impl Buffer {
        fn slice(&self) -> SampleSlice<'_> {
            self.0.as_slice()
        }
    }

    fn common_samples(format: SampleFormat, count: usize) -> Buffer {
        Buffer(astroframe::Samples::zeroed(format, count))
    }

    fn structure(bytes: &[u8], document: &Document, what: &str) {
        let units = units(bytes);
        let dataless = units.len() > document.images().len();
        let mut images = document.images().iter();
        for (h, unit) in units.iter().enumerate() {
            let what = format!("{what}, HDU {h}");
            assert!(
                unit.header.iter().all(|b| (0x20..=0x7E).contains(b)),
                "{what}"
            );
            let names = unit.names();
            let extension = h > 0;
            let empty = h == 0 && dataless;
            let naxis = if empty {
                0
            } else {
                images
                    .clone()
                    .next()
                    .map_or(0, |i| if i.channels() > 1 { 3 } else { 2 })
            };
            let mut mandatory = vec![
                if extension { "XTENSION" } else { "SIMPLE" },
                "BITPIX",
                "NAXIS",
            ];
            let axes = ["NAXIS1", "NAXIS2", "NAXIS3"];
            mandatory.extend(&axes[..naxis]);
            if extension {
                mandatory.extend(["PCOUNT", "GCOUNT"]);
            }
            assert_eq!(names[..mandatory.len()], mandatory[..], "{what}");
            for name in &mandatory {
                assert_eq!(
                    names.iter().filter(|n| *n == name).count(),
                    1,
                    "{what}: {name}"
                );
            }
            if extension {
                assert!(
                    !names.contains(&"SIMPLE") && !names.contains(&"EXTEND"),
                    "{what}"
                );
                assert_eq!(&unit.records[0][..20], "XTENSION= 'IMAGE   '", "{what}");
                assert_eq!(unit.value("PCOUNT"), Some("0"));
                assert_eq!(unit.value("GCOUNT"), Some("1"));
            } else {
                assert!(!names.contains(&"XTENSION"), "{what}");
            }
            // Fixed format: every mandatory value but XTENSION's ends in byte 30.
            for record in &unit.records[1..mandatory.len()] {
                assert_eq!(&record[8..10], "= ", "{what}: {record}");
                assert_ne!(record.as_bytes()[29], b' ', "{what}: {record}");
                assert!(record[30..].trim().is_empty(), "{what}: {record}");
            }
            let end = unit.records.len() * 80;
            assert_eq!(
                &unit.header[end - 80..end],
                line("END").as_bytes(),
                "{what}"
            );
            assert!(unit.header[end..].iter().all(|&b| b == b' '), "{what}");
            assert!(
                end > unit.header.len() - BLOCK,
                "{what}: a blank block before END"
            );
            if empty {
                assert!(unit.data.is_empty(), "{what}: a data-less primary has data");
                continue;
            }
            let image = images.next().expect("an image");
            let length = image.sample_count() * image.sample_format().bytes() as usize;
            assert_eq!(unit.data.len(), length.div_ceil(BLOCK) * BLOCK, "{what}");
            assert!(
                unit.data[length..].iter().all(|&b| b == 0),
                "{what}: the fill"
            );
        }
        assert!(images.next().is_none(), "{what}: an image was not written");
    }

    /// The records of every header of a file, each trimmed at its end.
    fn headers(bytes: &[u8]) -> Vec<Vec<String>> {
        units(bytes)
            .iter()
            .map(|u| u.records.iter().map(|r| r.trim_end().to_owned()).collect())
            .collect()
    }

    fn write_zeros(options: &WriteOptions, document: &Document) -> Vec<u8> {
        let samples: Vec<_> = document
            .images()
            .iter()
            .map(|i| astroframe::Samples::zeroed(i.sample_format(), i.sample_count()))
            .collect();
        let slices: Vec<_> = samples.iter().map(|s| s.as_slice()).collect();
        written(options, document, &slices)
    }

    const PRIMARY_U16: [&str; 5] = [
        "SIMPLE  =                    T",
        "BITPIX  =                   16",
        "NAXIS   =                    2",
        "NAXIS1  =                    2",
        "NAXIS2  =                    2",
    ];

    const EXTENSION_U16: [&str; 7] = [
        "XTENSION= 'IMAGE   '",
        "BITPIX  =                   16",
        "NAXIS   =                    2",
        "NAXIS1  =                    2",
        "NAXIS2  =                    2",
        "PCOUNT  =                    0",
        "GCOUNT  =                    1",
    ];

    const PAIR_U16: [&str; 2] = [
        "BSCALE  =                    1",
        "BZERO   =                32768",
    ];

    const DATALESS: [&str; 4] = [
        "SIMPLE  =                    T",
        "BITPIX  =                    8",
        "NAXIS   =                    0",
        "EXTEND  =                    T",
    ];

    fn join(parts: &[&[&str]]) -> Vec<String> {
        parts
            .iter()
            .flat_map(|p| p.iter())
            .map(|r| (*r).to_owned())
            .collect()
    }

    fn spec_2x2(keywords: &[Keyword]) -> ImageSpec {
        with(
            ImageSpec::new(2, 2, 1, SampleFormat::U16).expect("sizes"),
            keywords,
        )
    }

    /// Each layout writes the HDU sequence it names, each HDU with its own mandatory and
    /// scaling cards, `EXTEND` after the axes of a primary in a file of several HDUs, and the
    /// caller's keywords in list order: under `PrimaryImage` the document's after the first
    /// image's, in a data-less primary the document's alone.
    #[test]
    fn each_layout_is_the_hdu_sequence_it_names() {
        let mut document = Document::from(spec_2x2(&[string("IMG0", "a")]));
        document.push(spec_2x2(&[string("IMG1", "b")]));
        document.keywords_mut().push(string("DOCKW", "c"));
        let img0 = ["IMG0    = 'a       '"];
        let img1 = ["IMG1    = 'b       '"];
        let dockw = ["DOCKW   = 'c       '"];
        let end = ["END"];
        let extend = ["EXTEND  =                    T"];
        let behind_dataless = vec![
            join(&[&DATALESS, &dockw, &end]),
            join(&[&EXTENSION_U16, &PAIR_U16, &img0, &end]),
            join(&[&EXTENSION_U16, &PAIR_U16, &img1, &end]),
        ];
        let primary_image = vec![
            join(&[&PRIMARY_U16, &extend, &PAIR_U16, &img0, &dockw, &end]),
            join(&[&EXTENSION_U16, &PAIR_U16, &img1, &end]),
        ];
        let cases = [
            (FitsLayout::Derived, behind_dataless.clone()),
            (FitsLayout::PrimaryImage, primary_image),
            (FitsLayout::Extensions, behind_dataless),
        ];
        for (layout, want) in cases {
            let bytes = write_zeros(&fits(Strict).with_fits_layout(layout), &document);
            assert_eq!(headers(&bytes), want, "{layout:?}");
        }
        // One image and no document keyword: one HDU, and no EXTEND; under `Extensions` a
        // data-less primary, with EXTEND, all the same.
        let one = Document::from(spec_2x2(&[]));
        let bytes = write_zeros(&fits(Strict), &one);
        assert_eq!(headers(&bytes), [join(&[&PRIMARY_U16, &PAIR_U16, &end])]);
        let options = fits(Strict).with_fits_layout(FitsLayout::Extensions);
        let bytes = write_zeros(&options, &one);
        assert_eq!(
            headers(&bytes),
            [
                join(&[&DATALESS, &end]),
                join(&[&EXTENSION_U16, &PAIR_U16, &end])
            ]
        );
    }

    /// An agreeing copy of an owned keyword is the card: a mandatory one at its mandated place
    /// with its comment, `BSCALE` and `BZERO` where the caller's list has them, a copy spelled
    /// otherwise in the writer's spelling with its comment, and `XTENSION` always
    /// `'IMAGE   '`. A caller's `DATE` passes through.
    #[test]
    fn agreeing_copies_are_the_cards() {
        let document = Document::from(spec_2x2(&[
            lit("BZERO", "32768").with_comment("kept"),
            string("DATE", "2026-01-01"),
            lit("BITPIX", "16").with_comment("bp"),
            lit("BSCALE", "1.0E0").with_comment("as given"),
        ]));
        let bytes = write_zeros(&fits(Strict), &document);
        assert_eq!(
            headers(&bytes),
            [[
                "SIMPLE  =                    T",
                "BITPIX  =                   16 / bp",
                "NAXIS   =                    2",
                "NAXIS1  =                    2",
                "NAXIS2  =                    2",
                "BZERO   =                32768 / kept",
                "DATE    = '2026-01-01'",
                "BSCALE  =                1.0E0 / as given",
                "END",
            ]]
        );
        let document = Document::from(spec_2x2(&[
            lit("BZERO", "3.2768e4").with_comment("lower"),
            lit("BITPIX", "0000000000000000000016").with_comment("long"),
        ]));
        let bytes = write_zeros(&fits(Lenient), &document);
        assert_eq!(
            headers(&bytes),
            [[
                "SIMPLE  =                    T",
                "BITPIX  =                   16 / long",
                "NAXIS   =                    2",
                "NAXIS1  =                    2",
                "NAXIS2  =                    2",
                "BSCALE  =                    1",
                "BZERO   =                32768 / lower",
                "END",
            ]]
        );
        let mut document = Document::from(spec_2x2(&[]));
        document.push(spec_2x2(&[string("XTENSION", "IMAGE").with_comment("x")]));
        let bytes = write_zeros(&fits(Strict), &document);
        assert_eq!(headers(&bytes)[1][0], "XTENSION= 'IMAGE   ' / x");
    }

    /// The only cards the writer originates are the mandatory ones, `EXTEND` and the scaling
    /// pair: no `DATE`, `ORIGIN`, `EXTNAME`, `ROWORDER`, `LONGSTRN`, no comment of its own and
    /// no blank record before `END`.
    #[test]
    fn the_writer_originates_nothing_else() {
        let mut document = Document::from(spec_2x2(&[string("LONG", &"x".repeat(100))]));
        document.push(ImageSpec::new(2, 2, 3, SampleFormat::F32).expect("sizes"));
        let bytes = write_zeros(&fits(Strict), &document);
        let owned = [
            "SIMPLE", "XTENSION", "BITPIX", "NAXIS", "NAXIS1", "NAXIS2", "NAXIS3", "PCOUNT",
            "GCOUNT", "EXTEND", "BSCALE", "BZERO", "END",
        ];
        for (h, records) in headers(&bytes).iter().enumerate() {
            for record in records {
                let name = record.get(..8).unwrap_or(record).trim_end();
                if matches!(name, "LONG" | "CONTINUE") {
                    continue;
                }
                assert!(owned.contains(&name), "HDU {h}: {record}");
                assert!(!record.contains('/'), "HDU {h}: {record}");
            }
            assert!(
                records.iter().all(|r| !r.is_empty()),
                "HDU {h}: a blank record"
            );
        }
    }

    /// Card rendering, record by record: the value forms, the comment states, the padding,
    /// the fit steps, `CONTINUE` chains, commentary splits, `HIERARCH`, and what `Lenient`
    /// writes that `Strict` leaves out.
    #[test]
    fn cards_are_rendered_as_laid_out() {
        type Case = (
            Conformance,
            FitsStringPadding,
            Vec<Keyword>,
            Vec<&'static str>,
        );
        let eight = FitsStringPadding::Eight;
        let cases: Vec<Case> = vec![
            (
                Strict,
                eight,
                vec![
                    lit("EXPTIME", "300.0").with_comment("[s] exposure"),
                    lit("RATIO", "3.0E2"),
                    lit("LONGV", "1.0000000000000000001"),
                    lit("UNDEF", ""),
                    lit("UNDEFC", "").with_comment("c"),
                ],
                vec![
                    "EXPTIME =                300.0 / [s] exposure",
                    "RATIO   =                3.0E2",
                    "LONGV   = 1.0000000000000000001",
                    "UNDEF   =",
                    "UNDEFC  =                      / c",
                ],
            ),
            (
                Strict,
                eight,
                vec![
                    string("OBJECT", "M31"),
                    string("EMPTY", ""),
                    string("QUOTE", "O'Brien"),
                    string("NOCOM", "a"),
                    string("EMPTYC", "a").with_comment(""),
                    string("SOME", "a").with_comment("text"),
                    string("AMP", "hello&"),
                    string("EIGHT", "12345678"),
                ],
                vec![
                    "OBJECT  = 'M31     '",
                    "EMPTY   = ''",
                    "QUOTE   = 'O''Brien'",
                    "NOCOM   = 'a       '",
                    "EMPTYC  = 'a       ' /",
                    "SOME    = 'a       ' / text",
                    "AMP     = 'hello&  '",
                    "EIGHT   = '12345678'",
                ],
            ),
            (
                Strict,
                Natural,
                vec![string("OBJECT", "M31"), string("EMPTY", "")],
                vec!["OBJECT  = 'M31'", "EMPTY   = ''"],
            ),
            (
                Strict,
                eight,
                vec![
                    commentary("COMMENT", "hello"),
                    commentary("COMMENT", "= not a value"),
                    string("COMMENT", "x"),
                    commentary("HISTORY", &"0123456789".repeat(10)),
                    commentary("HISTORY", &format!("a{}b", " ".repeat(100))),
                ],
                vec![
                    "COMMENT hello",
                    "COMMENT = not a value",
                    "COMMENT = 'x       '",
                    "HISTORY 012345678901234567890123456789012345678901234567890123456789012345678901",
                    "HISTORY 2345678901234567890123456789",
                    "HISTORY a",
                    "HISTORY",
                    "HISTORY                             b",
                ],
            ),
            (
                Strict,
                eight,
                vec![
                    string("LONG", &"x".repeat(69)),
                    string("LONGC", &"y".repeat(60)).with_comment(&"c".repeat(30)),
                    string("LONGQ", &format!("{}'{}", "q".repeat(66), "r".repeat(5))),
                    string("LAST", &"z".repeat(70)).with_comment("on the last"),
                ],
                vec![
                    "LONG    = 'xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx&'",
                    "CONTINUE  'xx'",
                    "LONGC   = 'yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy&'",
                    "CONTINUE  '' / cccccccccccccccccccccccccccccc",
                    "LONGQ   = 'qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq&'",
                    "CONTINUE  '''rrrrr'",
                    "LAST    = 'zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz&'",
                    "CONTINUE  'zzz' / on the last",
                ],
            ),
            (
                Strict,
                eight,
                vec![
                    string("ESO DET CHIP", "x").with_comment("c"),
                    lit("ESO TEL ALT", "45.5"),
                    lit("PLAIN", "12").with_comment(&"m".repeat(48)),
                    lit("PLAIN3", "1234567890123456789012").with_comment(&"n".repeat(47)),
                ],
                vec![
                    "HIERARCH ESO DET CHIP = 'x' / c",
                    "HIERARCH ESO TEL ALT = 45.5",
                    "PLAIN   = 12 / mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm",
                    "PLAIN3  = 1234567890123456789012/nnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnnn",
                ],
            ),
            (
                Lenient,
                eight,
                vec![
                    lit("NAXIS01", "5"),
                    lit("PTYPE01", "1"),
                    string("EQUINOX", "J2000"),
                    lit("a  b", "1"),
                    commentary("lowc", "text"),
                    lit("ODD", "1'2"),
                    string("UTF", "x").with_comment("caf\u{e9}"),
                    commentary(
                        "COMMENT",
                        &format!("{}\u{e9}{}", "e".repeat(71), "f".repeat(5)),
                    ),
                    string("OBJECT", &"o".repeat(100)),
                    string("ESO VERY LONG NAME", &"h".repeat(100)),
                    commentary("CONTINUE", "orphan"),
                ],
                vec![
                    "NAXIS01 =                    5",
                    "PTYPE01 =                    1",
                    "EQUINOX = 'J2000   '",
                    "a  b    =                    1",
                    "lowc    text",
                    "ODD     =                  1'2",
                    "UTF     = 'x       ' / caf\u{e9}",
                    "COMMENT eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                    "COMMENT \u{e9}fffff",
                    "OBJECT  = 'ooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooooo&'",
                    "CONTINUE  'ooooooooooooooooooooooooooooooooo'",
                    "HIERARCH ESO VERY LONG NAME = 'hhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhh&'",
                    "CONTINUE  'hhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhhh'",
                    "CONTINUEorphan",
                ],
            ),
            (
                Strict,
                eight,
                vec![
                    lit("NAXIS01", "5"),
                    string("EQUINOX", "J2000"),
                    string("UTF", "x").with_comment("caf\u{e9}"),
                    string("OBJECT", &"o".repeat(100)),
                    string("ESO VERY LONG NAME", &"h".repeat(100)),
                ],
                vec!["UTF     = 'x       '"],
            ),
        ];
        for (conformance, padding, keywords, want) in cases {
            let options = fits(conformance).with_fits_string_padding(padding);
            let got = cards(&options, &keywords);
            assert_eq!(got, want, "{conformance:?}, {padding:?}");
        }
    }

    /// A mandatory keyword gives up the space before its slash and never its fixed format.
    #[test]
    fn a_mandatory_card_gives_up_the_space_before_its_slash_only() {
        let document = Document::from(with(
            image(SampleFormat::U8, 1),
            &[
                lit("BITPIX", "8").with_comment(&"b".repeat(48)),
                lit("NAXIS", "2").with_comment(&"b".repeat(49)),
            ],
        ));
        let bytes = write_zeros(&fits(Strict), &document);
        assert_eq!(
            headers(&bytes)[0][1..3],
            [
                format!("BITPIX  =                    8/{}", "b".repeat(48)),
                format!("NAXIS   =                    2/{}", "b".repeat(49)),
            ]
        );
    }

    /// `INHERIT = T` carried under `Lenient` directly follows the extension's mandatory cards;
    /// under `Strict` it is not written.
    #[test]
    fn a_carried_inherit_follows_the_mandatory_cards() {
        let mut document = Document::from(spec_2x2(&[]));
        document.push(spec_2x2(&[lit("BLOCKED", "T"), lit("INHERIT", "T")]));
        let bytes = write_zeros(&fits(Lenient), &document);
        assert_eq!(
            headers(&bytes)[1],
            join(&[
                &EXTENSION_U16,
                &["INHERIT =                    T"],
                &PAIR_U16,
                &["BLOCKED =                    T", "END"],
            ])
        );
        let bytes = write_zeros(&fits(Strict), &document);
        assert!(headers(&bytes)[1].iter().all(|r| !r.starts_with("INHERIT")));
    }

    /// The writer's spelling of a stated pair: an integral value up to 2^64 as its exact
    /// decimal, the sign of a zero kept; any other the shorter of `Display` and the upper-case
    /// exponent form; at most 20 characters right-justified to byte 30, a longer one from
    /// byte 11.
    #[test]
    fn a_stated_pair_is_spelled_by_the_writer() {
        let cases = [
            (
                (1e-7, 1e300),
                [
                    "BSCALE  =                 1E-7",
                    "BZERO   =                1E300",
                ],
            ),
            (
                (1.2345678901234567e-5, -0.0),
                [
                    "BSCALE  = 1.2345678901234568E-5",
                    "BZERO   =                   -0",
                ],
            ),
            (
                (2.0, 18_446_744_073_709_551_616.0),
                [
                    "BSCALE  =                    2",
                    "BZERO   = 18446744073709551616",
                ],
            ),
            (
                (-1.0, -9_223_372_036_854_775_808.0),
                [
                    "BSCALE  =                   -1",
                    "BZERO   = -9223372036854775808",
                ],
            ),
            (
                (0.5, -3.0),
                [
                    "BSCALE  =                  0.5",
                    "BZERO   =                   -3",
                ],
            ),
        ];
        for ((bscale, bzero), want) in cases {
            let spec = ImageSpec::new(1, 1, 1, SampleFormat::I16)
                .expect("sizes")
                .with_fits_scaling(bscale, bzero)
                .expect("a finite pair");
            let bytes = written(
                &fits(Strict),
                &Document::from(spec),
                &[SampleSlice::I16(&[0])],
            );
            let records = &headers(&bytes)[0];
            assert_eq!(records[5..7], want, "({bscale}, {bzero})");
        }
    }

    /// The `HIERARCH` record tries its three shapes in order; both scaling cards are written
    /// for a pair other than (1, 0), `BZERO = 0` included; a caller's `BSCALE = 1` and
    /// `BZERO = 0` are written as its cards; and a caller's `NAXIS3 = 1` beside one channel
    /// makes no third axis.
    #[test]
    fn hierarch_shapes_scaling_cards_and_a_degenerate_axis() {
        let mut keywords: Vec<Keyword> = [50, 51, 52, 53, 54]
            .iter()
            .map(|&n| string("ESO DET CHIP", "x").with_comment(&"c".repeat(n)))
            .collect();
        keywords.push(lit("NAXIS3", "1"));
        let spec = with(
            ImageSpec::new(1, 1, 1, SampleFormat::I16).expect("sizes"),
            &keywords,
        )
        .with_fits_scaling(2.0, 0.0)
        .expect("pair");
        let bytes = written(
            &fits(Strict),
            &Document::from(spec),
            &[SampleSlice::I16(&[0])],
        );
        let c = |n: usize| "c".repeat(n);
        assert_eq!(
            headers(&bytes)[0],
            [
                "SIMPLE  =                    T".to_owned(),
                "BITPIX  =                   16".to_owned(),
                "NAXIS   =                    2".to_owned(),
                "NAXIS1  =                    1".to_owned(),
                "NAXIS2  =                    1".to_owned(),
                "BSCALE  =                    2".to_owned(),
                "BZERO   =                    0".to_owned(),
                format!("HIERARCH ESO DET CHIP = 'x' / {}", c(50)),
                format!("HIERARCH ESO DET CHIP = 'x'/{}", c(51)),
                format!("HIERARCH ESO DET CHIP = 'x'/{}", c(52)),
                format!("HIERARCH ESO DET CHIP='x'/{}", c(53)),
                format!("HIERARCH ESO DET CHIP='x'/{}", c(54)),
                "END".to_owned(),
            ]
        );
        let spec = with(
            ImageSpec::new(1, 1, 1, SampleFormat::I16).expect("sizes"),
            &[lit("BSCALE", "1"), lit("BZERO", "0")],
        );
        let bytes = written(
            &fits(Strict),
            &Document::from(spec),
            &[SampleSlice::I16(&[0])],
        );
        assert_eq!(
            headers(&bytes)[0][5..],
            [
                "BSCALE  =                    1",
                "BZERO   =                    0",
                "END"
            ]
        );
    }

    /// The row on the checksum cards: they are the last cards before `END`, `DATASUM` first;
    /// they carry no comment; they stay blank until the HDU is complete, blanks between their
    /// quotes and never the null string; FITS seeks under `fits_checksum` and at no other time;
    /// and one `Note` on the setting reports them.
    #[test]
    fn the_checksum_cards_are_last_blank_until_complete_and_the_only_seek() {
        use super::common::sinks::{Call, Recording};
        use std::io::SeekFrom;
        let document = Document::from(spec_2x2(&[string("OBJECT", "M31")]));
        for checksum in [false, true] {
            let options = fits(Strict).with_fits_checksum(checksum);
            let plan = plan(&options, &document);
            let notes: Vec<_> = plan
                .report()
                .findings()
                .iter()
                .filter(|f| f.subject() == Subject::Setting("fits_checksum"))
                .map(|f| (f.effect(), f.cause()))
                .collect();
            let want = if checksum { vec![NOTE_WO] } else { vec![] };
            assert_eq!(notes, want);
            let (sink, log) = Recording::new();
            let mut writer = plan.seekable(sink).expect("opens");
            let header = String::from_utf8(log.borrow().bytes.clone()).expect("ASCII");
            let records: Vec<&str> = (0..header.len() / 80)
                .map(|r| &header[80 * r..80 * r + 80])
                .collect();
            let end = records
                .iter()
                .position(|r| r.starts_with("END "))
                .expect("END");
            if checksum {
                assert_eq!(records[end - 2], line("DATASUM = '        '"));
                assert_eq!(records[end - 1], line("CHECKSUM= '                '"));
                assert!(records[end - 3].starts_with("OBJECT  ="));
            } else {
                assert!(!header.contains("DATASUM") && !header.contains("CHECKSUM"));
            }
            writer
                .write_image(SampleSlice::U16(&[1, 2, 3, 4]))
                .expect("writes");
            writer.finish().expect("finishes");
            let bytes = log.borrow().bytes.clone();
            let unit = units(&bytes).remove(0);
            let names = unit.names();
            let n = names.len();
            if checksum {
                assert_eq!(names[n - 3..], ["DATASUM", "CHECKSUM", "END"]);
                for record in &unit.records[n - 3..n - 1] {
                    let close = record[11..].find('\'').expect("a closing quote") + 12;
                    assert!(record[close..].trim().is_empty(), "a comment: {record}");
                    assert!(!record[11..close - 1].trim().is_empty(), "blank: {record}");
                }
            }
            let seeks: Vec<Call> = log
                .borrow()
                .calls
                .iter()
                .filter(|c| matches!(c, Call::Seek(_)))
                .cloned()
                .collect();
            let mut want = vec![Call::Seek(SeekFrom::Current(0))];
            if checksum {
                let at = 80 * (n as u64 - 3);
                want.push(Call::Seek(SeekFrom::Start(at)));
                want.push(Call::Seek(SeekFrom::Current(
                    2 * BLOCK as i64 - at as i64 - 160,
                )));
            }
            assert_eq!(seeks, want, "fits_checksum = {checksum}");
        }
    }

    /// One test per row of § Detailed Implementation → FITS writing decisions, each named for
    /// the row it pins and asserting on the bytes. The checksum row is
    /// [`the_checksum_cards_are_last_blank_until_complete_and_the_only_seek`](super), above.
    /// Where a row speaks of what a file rereads as, its reread half is gated on `read`.
    mod decisions {
        use super::*;

        /// The records of HDU `h`, trimmed.
        fn hdu(bytes: &[u8], h: usize) -> Vec<String> {
            headers(bytes).remove(h)
        }

        fn has(records: &[String], prefix: &str) -> bool {
            records.iter().any(|r| r.starts_with(prefix))
        }

        /// `FitsLayout::Derived` writes a data-less primary exactly when the document has
        /// document keywords; `EXTEND = T` whenever the file has more than one HDU; the writer
        /// never originates `INHERIT` and no `Strict` output holds it; under `Lenient` it is
        /// carried by the `INHERIT` table alone, and a card `Strict` refuses that `Lenient`
        /// carries is `Conformance` where every other is `WriterOwned`.
        #[test]
        fn the_derived_layout_extend_and_inherit_row() {
            let one = Document::from(spec_2x2(&[]));
            let bytes = write_zeros(&fits(Strict), &one);
            assert_eq!(units(&bytes).len(), 1);
            assert!(!has(&hdu(&bytes, 0), "EXTEND"));
            let mut documented = one.clone();
            documented.keywords_mut().push(string("ORIGIN", "here"));
            let bytes = write_zeros(&fits(Strict), &documented);
            assert_eq!(units(&bytes).len(), 2);
            assert_eq!(hdu(&bytes, 0)[..4], DATALESS.map(String::from));
            let mut two_images = one.clone();
            two_images.push(spec_2x2(&[]));
            let bytes = write_zeros(&fits(Strict), &two_images);
            assert_eq!(units(&bytes).len(), 2);
            assert_eq!(hdu(&bytes, 0)[5], "EXTEND  =                    T");

            // Image 0 is in the primary, which never carries `INHERIT`; image 1 follows it
            // with nothing of the primary's reaching through, which `Lenient` carries.
            let mut asking = Document::from(spec_2x2(&[lit("INHERIT", "T")]));
            asking.push(spec_2x2(&[lit("INHERIT", "T")]));
            for (conformance, second, carried) in
                [(Strict, LOST_CONF, false), (Lenient, NOTE_WO, true)]
            {
                let plan = plan(&fits(conformance), &asking);
                assert_eq!(on(&plan, Some(0), 0), [LOST_WO], "{conformance:?}");
                let second_findings = on(&plan, Some(1), 0);
                if carried {
                    assert_eq!(second_findings, [], "{conformance:?}");
                } else {
                    assert_eq!(second_findings, [second], "{conformance:?}");
                }
                let bytes = write_zeros(&fits(conformance), &asking);
                assert!(!has(&hdu(&bytes, 0), "INHERIT"), "{conformance:?}");
                let extension = hdu(&bytes, 1);
                assert_eq!(extension[7] == "INHERIT =                    T", carried);
                assert_eq!(has(&extension, "INHERIT"), carried, "{conformance:?}");
            }
            // With no `INHERIT` asked for, none is written under either value.
            for conformance in BOTH {
                let bytes = write_zeros(&fits(conformance), &two_images);
                assert!(headers(&bytes).iter().all(|h| !has(h, "INHERIT")));
            }
        }

        /// An owned keyword is recognised by its exact name; the first agreeing copy is the
        /// card wherever it stands, and the card is decided per name before any copy's
        /// finding, so a disagreeing copy before it is `Altered` beside it.
        #[test]
        fn the_owned_keyword_by_its_exact_name_row() {
            let keywords = [
                lit("NAXIS1", "5"),
                lit("NAXIS1", "2").with_comment("the card"),
                lit("NAXIS01", "2"),
                lit("naxis1", "2"),
            ];
            let document = Document::from(spec_2x2(&keywords));
            let plan = plan(&fits(Strict), &document);
            let findings: Vec<_> = (0..4).map(|p| on(&plan, Some(0), p)).collect();
            assert_eq!(
                findings,
                [vec![ALTERED_WO], vec![], vec![LOST_CONF], vec![NOTE_TF]]
            );
            let records = hdu(&write_zeros(&fits(Strict), &document), 0);
            assert_eq!(records[3], "NAXIS1  =                    2 / the card");
            let naxis1 = records.iter().filter(|r| r.starts_with("NAXIS1 ")).count();
            assert_eq!(naxis1, 1);
            assert!(!has(&records, "NAXIS01"));
            assert!(records.contains(&"HIERARCH naxis1 = 2".to_owned()));
        }

        /// Geometry comes from the description: one channel is `NAXIS = 2` and three are
        /// `NAXIS = 3`, whatever a keyword says.
        #[test]
        fn the_geometry_from_the_description_row() {
            let keywords = [lit("NAXIS", "3"), lit("NAXIS3", "3"), lit("NAXIS2", "9")];
            let one = Document::from(with(image(SampleFormat::U8, 1), &keywords));
            let records = hdu(&write_zeros(&fits(Strict), &one), 0);
            assert_eq!(records[2], "NAXIS   =                    2");
            assert_eq!(records[4], "NAXIS2  =                    3");
            assert!(!has(&records, "NAXIS3"));
            let plan = plan(&fits(Strict), &one);
            assert_eq!(on(&plan, Some(0), 0), [ALTERED_WO]);
            let keywords = [lit("NAXIS", "2")];
            let three = Document::from(with(image(SampleFormat::U8, 3), &keywords));
            let records = hdu(&write_zeros(&fits(Strict), &three), 0);
            assert_eq!(records[2], "NAXIS   =                    3");
            assert_eq!(records[5], "NAXIS3  =                    3");
        }

        /// Unsigned 16-, 32- and 64-bit samples are stored by the Table 11 offset, which the
        /// writer states; a pair other than (1, 0) stated beside them refuses the plan, the
        /// Table 11 pair included.
        #[test]
        fn the_unsigned_samples_by_the_table_11_offset_row() {
            use SampleFormat::{U16, U32, U64};
            for (format, bitpix, bzero, pair) in [
                (U16, "16", "32768", 32_768.0),
                (U32, "32", "2147483648", 2_147_483_648.0),
                (
                    U64,
                    "64",
                    "9223372036854775808",
                    9_223_372_036_854_775_808.0,
                ),
            ] {
                let document = Document::from(image(format, 1));
                let bytes = write_zeros(&fits(Strict), &document);
                let unit = &units(&bytes)[0];
                assert_eq!(unit.value("BITPIX"), Some(bitpix), "{format:?}");
                assert_eq!(unit.value("BSCALE"), Some("1"), "{format:?}");
                assert_eq!(unit.value("BZERO"), Some(bzero), "{format:?}");
                // Zero is stored as the most negative value of the width.
                assert_eq!(unit.data[0], 0x80, "{format:?}");
                assert!(
                    unit.data[1..format.bytes() as usize]
                        .iter()
                        .all(|&b| b == 0)
                );
                for (bscale, bzero) in [(1.0, pair), (2.0, 0.0)] {
                    let stated = image(format, 1)
                        .with_fits_scaling(bscale, bzero)
                        .expect("a finite pair");
                    let plan = plan(&fits(Strict), &Document::from(stated));
                    assert!(plan.is_refused(), "{format:?} ({bscale}, {bzero})");
                }
            }
        }

        /// `BSCALE` and `BZERO` are both written when either differs from its default, and an
        /// integral `BZERO` as its exact integer, never through `Display`: the shortest
        /// rendering of 2^63 as an `f64` is another integer.
        #[test]
        fn the_bscale_and_bzero_both_and_an_integral_bzero_exact_row() {
            for ((bscale, bzero), want) in [
                ((2.0, 0.0), ("2", "0")),
                ((1.0, 5.0), ("1", "5")),
                ((0.5, -3.0), ("0.5", "-3")),
            ] {
                let spec = image(SampleFormat::F32, 1)
                    .with_fits_scaling(bscale, bzero)
                    .expect("a pair");
                let bytes = write_zeros(&fits(Strict), &Document::from(spec));
                let unit = &units(&bytes)[0];
                assert_eq!(unit.value("BSCALE"), Some(want.0));
                assert_eq!(unit.value("BZERO"), Some(want.1));
            }
            let plain = write_zeros(&fits(Strict), &Document::from(image(SampleFormat::F32, 1)));
            assert!(!has(&hdu(&plain, 0), "BSCALE") && !has(&hdu(&plain, 0), "BZERO"));
            let bytes = write_zeros(&fits(Strict), &Document::from(image(SampleFormat::U64, 1)));
            let two_63 = 9_223_372_036_854_775_808.0f64;
            assert_eq!(units(&bytes)[0].value("BZERO"), Some("9223372036854775808"));
            assert_ne!(two_63.to_string(), "9223372036854775808");
        }

        /// Pixel data is big-endian two's complement or IEEE with every float bit preserved;
        /// header fill is spaces and data fill is zeros, asserted on bytes.
        #[test]
        fn the_pixel_data_and_fills_on_bytes_row() {
            let nan = f32::from_bits(0x7FA0_0001);
            let wide_nan = f64::from_bits(0xFFF0_0000_0000_0007);
            let floats = [-0.0, nan];
            let doubles = [f64::from_bits(1), wide_nan];
            let cases: [(SampleFormat, SampleSlice<'_>, Vec<u8>); 5] = [
                (
                    SampleFormat::I16,
                    SampleSlice::I16(&[-2, 0x1234]),
                    vec![0xFF, 0xFE, 0x12, 0x34],
                ),
                (
                    SampleFormat::I32,
                    SampleSlice::I32(&[-2, 0x0102_0304]),
                    vec![0xFF, 0xFF, 0xFF, 0xFE, 1, 2, 3, 4],
                ),
                (
                    SampleFormat::I64,
                    SampleSlice::I64(&[i64::MIN, 1]),
                    [i64::MIN.to_be_bytes(), 1i64.to_be_bytes()].concat(),
                ),
                (
                    SampleFormat::F32,
                    SampleSlice::F32(&floats),
                    vec![0x80, 0, 0, 0, 0x7F, 0xA0, 0x00, 0x01],
                ),
                (
                    SampleFormat::F64,
                    SampleSlice::F64(&doubles),
                    [1u64.to_be_bytes(), 0xFFF0_0000_0000_0007u64.to_be_bytes()].concat(),
                ),
            ];
            for (format, samples, want) in cases {
                let spec = ImageSpec::new(2, 1, 1, format).expect("sizes");
                let bytes = written(&fits(Strict), &Document::from(spec), &[samples]);
                let unit = &units(&bytes)[0];
                assert_eq!(unit.data[..want.len()], want, "{format:?}");
                assert!(
                    unit.data[want.len()..].iter().all(|&b| b == 0),
                    "{format:?}: the data fill"
                );
                let end = 80 * unit.records.len();
                assert!(
                    unit.header[end..].iter().all(|&b| b == b' '),
                    "{format:?}: the header fill"
                );
                assert_eq!(unit.data.len(), BLOCK, "{format:?}");
            }
        }

        /// Nothing is generated: no `BLANK`, `DATE` or reserved record and no substituted
        /// sample; a caller's `BLANK` beside integer samples is written as stated, where the
        /// samples are stored through the Table 11 flip too.
        #[test]
        fn the_nothing_generated_row() {
            use SampleFormat::{I16, U16, U32, U64};
            for (format, blank) in [(U16, "-32768"), (U32, "0"), (U64, "-1"), (I16, "7")] {
                let document = Document::from(with(image(format, 1), &[lit("BLANK", blank)]));
                let plan = plan(&fits(Strict), &document);
                assert_eq!(on(&plan, Some(0), 0), [], "{format:?}");
                let records = hdu(&write_zeros(&fits(Strict), &document), 0);
                let want = format!("BLANK   = {blank:>20}");
                assert_eq!(records.iter().filter(|r| r.starts_with("BLANK")).count(), 1);
                assert!(records.contains(&want), "{format:?}: {records:?}");
            }
            // A plain image, and a sample equal to a stated `BLANK`: nothing originated, and
            // the sample stored as supplied.
            let document = Document::from(with(
                ImageSpec::new(2, 1, 1, U16).expect("sizes"),
                &[lit("BLANK", "-32768")],
            ));
            let bytes = written(&fits(Strict), &document, &[SampleSlice::U16(&[0, 1])]);
            let unit = &units(&bytes)[0];
            assert_eq!(unit.data[..4], [0x80, 0x00, 0x80, 0x01]);
            let plain = write_zeros(&fits(Strict), &Document::from(image(U16, 1)));
            let names = units(&plain)[0]
                .names()
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            assert_eq!(
                names,
                [
                    "SIMPLE", "BITPIX", "NAXIS", "NAXIS1", "NAXIS2", "BSCALE", "BZERO", "END"
                ]
            );
        }

        /// Value text of at most 20 characters is right-justified to byte 30; a short string
        /// is padded inside its quotes under `FitsStringPadding::Eight`, and not under
        /// `Natural`.
        #[test]
        fn the_value_text_to_byte_30_and_eight_padding_row() {
            let keywords = [
                lit("N", "12"),
                lit("WIDE", &"1".repeat(20)),
                string("S", "M31"),
            ];
            assert_eq!(
                cards(&fits(Strict), &keywords),
                [
                    "N       =                   12",
                    "WIDE    = 11111111111111111111",
                    "S       = 'M31     '",
                ]
            );
            let natural = fits(Strict).with_fits_string_padding(FitsStringPadding::Natural);
            assert_eq!(cards(&natural, &keywords)[2], "S       = 'M31'");
        }

        /// An empty comment is a bare slash, so `Some("")` stays distinct from `None`, on the
        /// bytes and in the reread.
        #[test]
        fn the_empty_comment_is_a_bare_slash_row() {
            let keywords = [
                lit("N", "1"),
                lit("N", "1").with_comment(""),
                string("S", "a"),
                string("S", "a").with_comment(""),
            ];
            assert_eq!(
                cards(&fits(Strict), &keywords),
                [
                    "N       =                    1",
                    "N       =                    1 /",
                    "S       = 'a       '",
                    "S       = 'a       ' /",
                ]
            );
            reread_comments(&keywords);
        }

        #[cfg(feature = "read")]
        fn reread_comments(keywords: &[Keyword]) {
            use astroframe::Reader;
            let document = Document::from(with(image(SampleFormat::U8, 1), keywords));
            let bytes = write_zeros(&fits(Strict), &document);
            let mut reader = Reader::sequential(std::io::Cursor::new(bytes)).expect("reads");
            assert!(reader.next_image().expect("an image"));
            let header = reader.current_header().expect("a header");
            let comments: Vec<_> = header
                .keywords()
                .iter()
                .skip(5)
                .map(|k| k.comment().map(str::to_owned))
                .collect();
            assert_eq!(
                comments,
                [None, Some(String::new()), None, Some(String::new())]
            );
        }

        #[cfg(not(feature = "read"))]
        fn reread_comments(_: &[Keyword]) {}

        /// The fit sequence gives up the standard's recommendations (the padding, then the
        /// space before the slash) before it leaves out any of the caller's text, and for a
        /// `HIERARCH` record ends at the tightest shape the reader folds.
        #[test]
        fn the_fit_sequence_row() {
            let c = |n: usize| "c".repeat(n);
            let cases = [
                (
                    string("K", "abc").with_comment(&c(57)),
                    format!("K       = 'abc     ' / {}", c(57)),
                ),
                (
                    string("K", "abc").with_comment(&c(59)),
                    format!("K       = 'abc     '/{}", c(59)),
                ),
                (
                    string("K", "abc").with_comment(&c(62)),
                    format!("K       = 'abc' / {}", c(62)),
                ),
                (
                    string("K", "abc").with_comment(&c(64)),
                    format!("K       = 'abc'/{}", c(64)),
                ),
                (
                    lit("N", "1").with_comment(&c(47)),
                    format!("N       =                    1 / {}", c(47)),
                ),
                (
                    lit("N", "1").with_comment(&c(66)),
                    format!("N       = 1 / {}", c(66)),
                ),
                (
                    lit("N", "1").with_comment(&c(68)),
                    format!("N       = 1/{}", c(68)),
                ),
                (
                    string("ESO DET CHIP", &"x".repeat(53)),
                    format!("HIERARCH ESO DET CHIP = '{}'", "x".repeat(53)),
                ),
                (
                    string("ESO DET CHIP", &"x".repeat(56)),
                    format!("HIERARCH ESO DET CHIP='{}'", "x".repeat(56)),
                ),
            ];
            for (keyword, want) in cases {
                assert_eq!(
                    cards(&fits(Strict), std::slice::from_ref(&keyword)),
                    [want],
                    "{keyword:?}"
                );
            }
        }

        /// Long strings use `CONTINUE` with 67-character substrings, the comment on the last
        /// record.
        #[test]
        fn the_continue_with_67_character_substrings_row() {
            let x = |n: usize| "x".repeat(n);
            let keyword = string("K", &x(140)).with_comment("c");
            assert_eq!(
                cards(&fits(Strict), &[keyword]),
                [
                    format!("K       = '{}&'", x(67)),
                    format!("CONTINUE  '{}&'", x(67)),
                    format!("CONTINUE  '{}' / c", x(6)),
                ]
            );
        }

        /// Commentary is split only under `COMMENT`, `HISTORY` and the blank name, with cuts
        /// moved off the characters the reader trims; under another name it is one record.
        #[test]
        fn the_commentary_splitting_row() {
            let e = |n: usize| "e".repeat(n);
            for name in ["COMMENT", "HISTORY", ""] {
                let keyword = commentary(name, &e(73));
                let head = format!("{name:<8}");
                assert_eq!(
                    cards(&fits(Strict), &[keyword]),
                    [format!("{head}{}", e(72)), format!("{head}e")],
                    "{name:?}"
                );
            }
            // The 72-character window after `a` holds blanks alone, so the cut is at 72 and
            // the blanks that end each piece stay inside the next.
            let text = format!("a{}b", " ".repeat(100));
            assert_eq!(
                cards(&fits(Strict), &[commentary("HISTORY", &text)]),
                [
                    "HISTORY a".to_owned(),
                    "HISTORY".to_owned(),
                    format!("HISTORY {}b", " ".repeat(28)),
                ]
            );
            let short = commentary("NOTES", &e(70));
            assert_eq!(
                cards(&fits(Strict), &[short]),
                [format!("NOTES   {}", e(70))]
            );
            let long = commentary("NOTES", &e(73));
            assert_eq!(alone(Strict, long.clone()), [LOST_TF]);
            assert_eq!(cards(&fits(Strict), &[long]), Vec::<String>::new());
        }
    }
}

/// What the bytes read back as through this crate's reader: the keyword tuples under both
/// paddings, the walk of a file with a data-less primary, and a file cut short by a failing
/// sink. The same-format round trip is `tests/write_roundtrip_memory.rs`.
#[cfg(feature = "read")]
mod reread {
    use super::bytes::written;
    use super::*;
    use astroframe::{Error, KeywordOrigin, Reader, SampleSlice};
    use common::roundtrip::{self, Native, Tuple, assert_same_samples, fits_pair, pair_bits};
    use std::io::Cursor;

    /// The tuples of the keywords a header reports with `Image` origin.
    fn tuples(header: &astroframe::Header) -> Vec<Tuple> {
        roundtrip::tuples(
            header
                .keywords()
                .iter()
                .filter(|k| k.origin() == KeywordOrigin::Image),
        )
    }

    /// The header of the first image of a FITS file built byte by byte.
    fn read_fixture(bytes: Vec<u8>) -> astroframe::Header {
        let mut reader = Reader::seekable(Cursor::new(bytes)).expect("reads");
        assert!(reader.next_image().expect("an image"));
        reader.current_header().expect("a header")
    }

    /// Named fixture `hdus_per_advance`: the plan's `ReaderLimits` note at a cap, and what a
    /// reader at that cap makes of the written file. A data-less primary is one HDU the walk
    /// steps over to reach the first image, so a cap of 0 refuses it and a cap of 1 admits
    /// it; a primary holding the image needs no step.
    fn hdus_per_advance(layout: FitsLayout, cap: u32) -> (bool, Result<bool, Error>) {
        let mut limits = Limits::default();
        limits.hdus_per_advance = cap;
        let options = fits(Strict).with_limits(limits).with_fits_layout(layout);
        let document = Document::from(u16_image());
        let noted = notes(&options, &document) == ["hdus_per_advance"];
        let samples = astroframe::Samples::zeroed(SampleFormat::U16, 12);
        let bytes = written(&options, &document, &[samples.as_slice()]);
        let mut reader = astroframe::DecodeOptions::new()
            .with_limits(limits)
            .sequential(Cursor::new(bytes))
            .expect("the primary header parses");
        (noted, reader.next_image())
    }

    #[test]
    fn hdus_per_advance_0_behind_a_data_less_primary_is_noted_and_refused() {
        let (noted, advance) = hdus_per_advance(FitsLayout::Extensions, 0);
        assert!(noted, "the ReaderLimits note");
        let err = advance.expect_err("the cap trips");
        assert_eq!(common::kind(&err), "LimitExceeded", "{err}");
    }

    #[test]
    fn hdus_per_advance_1_behind_a_data_less_primary_is_not_noted_and_reads() {
        let (noted, advance) = hdus_per_advance(FitsLayout::Extensions, 1);
        assert!(!noted, "a ReaderLimits note");
        assert!(advance.expect("the walk reaches the image"));
    }

    #[test]
    fn hdus_per_advance_0_with_the_image_in_the_primary_is_not_noted_and_reads() {
        let (noted, advance) = hdus_per_advance(FitsLayout::Derived, 0);
        assert!(!noted, "a ReaderLimits note");
        assert!(advance.expect("the primary is the image"));
    }

    /// A carried `INHERIT` card, `Lenient`: no finding, the plan conforming, and the extension
    /// rereads with the scaling pair and the `row_order()` its own header states.
    #[test]
    fn a_carried_inherit_rereads_with_the_stated_pair_and_row_order() {
        let rows = || string("ROWORDER", "TOP-DOWN");
        let document = two(
            with(u16_image(), &[rows()]),
            with(u16_image(), &[lit("INHERIT", "T"), rows()]),
        );
        let plan = plan(&fits(Lenient), &document);
        assert_eq!(on(&plan, Some(1), 0), []);
        assert!(plan.report().is_conforming(), "{}", plan.report());
        let samples = astroframe::Samples::zeroed(SampleFormat::U16, 12);
        let bytes = written(
            &fits(Lenient),
            &document,
            &[samples.as_slice(), samples.as_slice()],
        );
        let mut reader = Reader::sequential(Cursor::new(bytes)).expect("reads");
        assert!(reader.next_image().expect("image 0"));
        assert!(reader.next_image().expect("image 1"));
        let header = reader.current_header().expect("a header");
        assert!(
            header.keywords().iter().any(|k| k.name() == "INHERIT"),
            "the card is carried"
        );
        assert_eq!(fits_pair(header.scaling()), pair_bits((1.0, 32_768.0)));
        assert_eq!(
            header.row_order().and_then(|r| r.as_str()),
            Some("TOP-DOWN")
        );
    }

    /// Whether a writer-owned copy agrees is the reader's lexers' verdict: each spelling of a
    /// caller's `BZERO` copy beside a `U16` image agrees with the Table 11 `bzero` of 2^15
    /// exactly when this crate's reader, given the same text in a file, reports that `bzero`.
    /// The first five are the spellings the reader reads as 2^15; the last two it reads as
    /// another value and as no value.
    #[test]
    fn whether_a_bzero_copy_agrees_is_the_readers_lexers_verdict() {
        use common::{Hdu, file};
        let table_11 = pair_bits((1.0, 32_768.0));
        for (text, agrees) in [
            ("32768.", true),
            ("3.2768E4", true),
            ("3.2768D4", true),
            ("+32768", true),
            ("0032768", true),
            ("32768.5", false),
            ("3.2768F4", false),
        ] {
            let fixture = Hdu::primary()
                .image_2d(16, 2, 1)
                .card("BSCALE", "1")
                .card("BZERO", text)
                .data_i16(&[1, 2]);
            let header = read_fixture(file(&[fixture]));
            let read_as = fits_pair(header.scaling());
            assert_eq!(read_as == table_11, agrees, "{text}: the reader's verdict");
            let want: &[Shape] = if agrees { &[] } else { &[ALTERED_WO] };
            assert_eq!(alone(Strict, lit("BZERO", text)), want, "{text}");
        }
    }

    /// A record `COMMENT = 'x' / y` is commentary to the reader, with the text `= 'x' / y`;
    /// described with the header constructors and written back to FITS, it rereads as the
    /// same tuple.
    #[test]
    fn a_comment_record_with_a_value_indicator_is_written_back_as_read() {
        use common::{Hdu, file};
        let fixture = Hdu::primary()
            .image_2d(16, 2, 1)
            .raw(b"COMMENT = 'x' / y")
            .data_i16(&[1, 2]);
        let header = read_fixture(file(&[fixture]));
        let comment = |header: &astroframe::Header| {
            let found: Vec<_> = tuples(header)
                .into_iter()
                .filter(|t| t.0 == "COMMENT")
                .collect();
            assert_eq!(found.len(), 1, "{found:?}");
            found[0].clone()
        };
        let read = comment(&header);
        assert_eq!(
            read,
            (
                "COMMENT".to_owned(),
                String::new(),
                astroframe::ValueKind::Commentary,
                Some("= 'x' / y".to_owned())
            )
        );
        let document = Document::from_header(&header).expect("a description");
        let bytes = written(&fits(Strict), &document, &[SampleSlice::I16(&[1, 2])]);
        let back = read_fixture(bytes);
        assert_eq!(comment(&back), read);
    }

    /// The keywords the writer does not own reread as the same tuples, in order with
    /// duplicates, under both paddings: a padded string, the null string, an absent and an
    /// empty comment kept apart, a literal as given, a `CONTINUE` chain and commentary.
    #[test]
    fn keywords_reread_as_the_same_tuples() {
        let keywords = vec![
            string("OBJECT", "M31"),
            string("OBJECT", "M31"),
            string("EMPTY", ""),
            string("NOCOM", "a"),
            string("EMPTYC", "a").with_comment(""),
            lit("EXPTIME", "300.0").with_comment("[s] exposure"),
            lit("RATIO", "3.0E2"),
            string("LONG", &"x'y".repeat(40)).with_comment("long"),
            commentary("HISTORY", "calibrated"),
        ];
        for padding in [FitsStringPadding::Eight, FitsStringPadding::Natural] {
            let document = Document::from(with(image(SampleFormat::U8, 1), &keywords));
            let options = fits(Strict).with_fits_string_padding(padding);
            let bytes = written(&options, &document, &[SampleSlice::U8(&[0; 12])]);
            let mut reader = Reader::sequential(Cursor::new(&bytes)).expect("reads");
            assert!(reader.next_image().expect("an image"));
            let header = reader.current_header().expect("a header");
            let got: Vec<_> = tuples(&header)
                .into_iter()
                .filter(|(name, ..)| {
                    !matches!(
                        name.as_str(),
                        "SIMPLE" | "BITPIX" | "NAXIS" | "NAXIS1" | "NAXIS2"
                    )
                })
                .collect();
            assert_eq!(got, roundtrip::tuples(&keywords), "{padding:?}");
        }
    }

    /// The reader steps over a written data-less primary, reports its cards behind each
    /// extension's, and walks as many images as the document holds, in order; each HDU has its
    /// own scaling, so nothing leaks from one image to the next.
    #[test]
    fn a_data_less_primary_rereads_behind_each_extension() {
        let mut document = Document::from(with(
            ImageSpec::new(2, 2, 1, SampleFormat::U16).expect("sizes"),
            &[string("IMG0", "a")],
        ));
        document.push(ImageSpec::new(3, 1, 1, SampleFormat::F32).expect("sizes"));
        document.push(
            ImageSpec::new(1, 1, 1, SampleFormat::I16)
                .expect("sizes")
                .with_fits_scaling(2.0, 0.0)
                .expect("pair"),
        );
        document.keywords_mut().push(string("ORIGIN", "test"));
        let bytes = written(
            &fits(Strict),
            &document,
            &[
                SampleSlice::U16(&[1, 2, 3, 4]),
                SampleSlice::F32(&[0.5, -0.0, 2.0]),
                SampleSlice::I16(&[-7]),
            ],
        );
        let mut reader = Reader::sequential(Cursor::new(&bytes)).expect("reads");
        let mut walked = Vec::new();
        while reader.next_image().expect("walks") {
            let header = reader.current_header().expect("a header");
            let inherited: Vec<_> = header
                .keywords()
                .iter()
                .filter(|k| k.origin() == KeywordOrigin::PrimaryHeader && k.name() == "ORIGIN")
                .map(|k| k.value().to_owned())
                .collect();
            assert_eq!(inherited, ["test"]);
            walked.push((header.sample_format(), fits_pair(header.scaling())));
        }
        assert_eq!(
            walked,
            [
                (Some(SampleFormat::I16), pair_bits((1.0, 32768.0))),
                (Some(SampleFormat::F32), pair_bits((1.0, 0.0))),
                (Some(SampleFormat::I16), pair_bits((2.0, 0.0))),
            ]
        );
    }

    /// A file cut by a failing sink is whole HDUs then possibly one cut short: cut on an HDU
    /// boundary it is a valid file of fewer images, and cut inside a data unit the complete
    /// images decode and the cut one is `Malformed` at the pixel call.
    #[test]
    fn a_cut_file_is_whole_hdus_and_one_cut_short() {
        use common::sinks::Failing;
        let spec = || ImageSpec::new(5, 3, 1, SampleFormat::U16).expect("sizes");
        let mut document = Document::from(spec());
        document.push(spec());
        let samples: Vec<u16> = (0..15).collect();
        for (cut, images, malformed) in [(2 * 2880, 1, false), (3 * 2880 + 10, 1, true)] {
            // A sink passed by reference stays the caller's after the failure.
            let mut sink = Failing::after(cut);
            let plan = fits(Strict).plan(&document);
            let mut writer = plan.sequential(&mut sink).expect("opens");
            writer
                .write_image(SampleSlice::U16(&samples))
                .expect("image 0");
            let error = writer
                .write_image(SampleSlice::U16(&samples))
                .expect_err("the sink fails");
            assert!(matches!(error, Error::Io(_)), "{error}");
            drop(writer);
            let mut reader = Reader::sequential(Cursor::new(&sink.bytes)).expect("reads");
            let mut complete = 0;
            loop {
                match reader.next_image() {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => panic!("cut at {cut}: {e}"),
                }
                match reader.read_samples() {
                    Ok(back) => {
                        let want = Native::U16(samples.clone()).flipped();
                        assert_same_samples(&back, want, &format!("cut at {cut}"));
                        complete += 1;
                    }
                    Err(e) => {
                        assert!(malformed, "cut at {cut}: {e}");
                        assert!(matches!(e, Error::Malformed(_)), "cut at {cut}: {e}");
                        break;
                    }
                }
            }
            assert_eq!(complete, images, "cut at {cut}");
        }
    }
}
