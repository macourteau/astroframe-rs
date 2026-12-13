//! Step 5.1 of the write validation order, criterion *Every row of the sample-encoding table
//! holds*: every written sample format against both targets, under every kind of scaling pair a
//! description can state, against the table written out here independently of the plan.
//!
//! The table judges the written format and its `scaling()` alone: no sample exists when the
//! plan is made. A refused image's `ImageReport` states what was described.

#![cfg(feature = "write")]

mod common;

use astroframe::{
    Cause, Codec, Compression, Document, Effect, Finding, Format, ImageSpec, SampleFormat, Subject,
    WriteOptions, WritePlan,
};
use common::kind;
use common::roundtrip::{fits_pair, pair_bits};

const FORMATS: [SampleFormat; 9] = [
    SampleFormat::U8,
    SampleFormat::U16,
    SampleFormat::U32,
    SampleFormat::U64,
    SampleFormat::I16,
    SampleFormat::I32,
    SampleFormat::I64,
    SampleFormat::F32,
    SampleFormat::F64,
];

const P15: f64 = 32_768.0;
const P31: f64 = 2_147_483_648.0;
const P63: f64 = 9_223_372_036_854_775_808.0;

/// Every kind of pair: none, the identity, each width's Table 11 pair, a Table 11 `BZERO` under
/// another `BSCALE`, and pairs that are none of these.
const PAIRS: [Option<(f64, f64)>; 11] = [
    None,
    Some((1.0, 0.0)),
    Some((1.0, P15)),
    Some((1.0, P31)),
    Some((1.0, P63)),
    Some((2.0, P15)),
    Some((-1.0, P15)),
    Some((2.0, 0.0)),
    Some((1.0, -5.0)),
    Some((0.0, 0.0)),
    Some((1.0, -P15)),
];

/// The width's Table 11 `BZERO`, 2^(n-1), for the three widths it governs.
fn table_11(format: SampleFormat) -> Option<f64> {
    use SampleFormat::*;
    match format {
        U16 | I16 => Some(P15),
        U32 | I32 => Some(P31),
        U64 | I64 => Some(P63),
        _ => None,
    }
}

fn flipped(format: SampleFormat) -> SampleFormat {
    use SampleFormat::*;
    match format {
        U16 => I16,
        U32 => I32,
        U64 => I64,
        I16 => U16,
        I32 => U32,
        I64 => U64,
        other => other,
    }
}

/// What the table says for one row: the refusal's cause, or the stored format with the flip and
/// the pair the output states.
#[derive(Debug, PartialEq)]
enum Row {
    Refused(Cause),
    Held {
        stored: SampleFormat,
        flip: bool,
        scaling: Option<(f64, f64)>,
    },
}

fn table(target: Format, format: SampleFormat, pair: Option<(f64, f64)>) -> Row {
    use SampleFormat::*;
    let identity = matches!(pair, None | Some((1.0, 0.0)));
    let unsigned_wide = matches!(format, U16 | U32 | U64);
    match target {
        Format::Fits if unsigned_wide && identity => Row::Held {
            stored: flipped(format),
            flip: true,
            scaling: Some((1.0, table_11(format).expect("a wide integer"))),
        },
        Format::Fits if unsigned_wide => Row::Refused(Cause::Invalid),
        Format::Fits => Row::Held {
            stored: format,
            flip: false,
            scaling: pair,
        },
        Format::Xisf if unsigned_wide && !identity => Row::Refused(Cause::Invalid),
        Format::Xisf if matches!(format, I16 | I32 | I64) => {
            if pair == Some((1.0, table_11(format).expect("a wide integer"))) {
                Row::Held {
                    stored: flipped(format),
                    flip: true,
                    scaling: None,
                }
            } else {
                Row::Refused(Cause::TargetFormat)
            }
        }
        Format::Xisf if identity => Row::Held {
            stored: format,
            flip: false,
            scaling: None,
        },
        Format::Xisf => Row::Refused(Cause::TargetFormat),
        other => panic!("no table for {other:?}"),
    }
}

fn spec(format: SampleFormat, pair: Option<(f64, f64)>) -> ImageSpec {
    let spec = ImageSpec::new(3, 2, 1, format).expect("sizes");
    match pair {
        None => spec,
        Some((bscale, bzero)) => spec.with_fits_scaling(bscale, bzero).expect("finite"),
    }
}

fn targets() -> Vec<Format> {
    let mut targets = Vec::new();
    if cfg!(feature = "fits") {
        targets.push(Format::Fits);
    }
    if cfg!(feature = "xisf") {
        targets.push(Format::Xisf);
    }
    targets
}

/// The findings whose subject is the samples.
fn samples(plan: &WritePlan) -> Vec<Finding> {
    plan.report()
        .findings()
        .iter()
        .filter(|f| f.subject() == Subject::Samples)
        .cloned()
        .collect()
}

#[test]
fn every_row_of_the_sample_encoding_table_holds() {
    let mut rows = 0;
    for target in targets() {
        for format in FORMATS {
            for pair in PAIRS {
                let case = format!("{target:?} {format:?} {pair:?}");
                let image = spec(format, pair);
                let plan = WriteOptions::new(target).plan(&Document::from(image.clone()));
                let report = &plan.report().images()[0];
                // No converter is attached: supplied and written are the description's format.
                assert_eq!(report.supplied_format(), format, "{case}");
                assert_eq!(report.written_format(), format, "{case}");
                // Written and stored differ exactly under the flip.
                assert_eq!(
                    report.written_format() != report.stored_format(),
                    report.unsigned_offset(),
                    "{case}"
                );
                match table(target, format, pair) {
                    Row::Refused(cause) => {
                        // On XISF the plan also notes the `Metadata` properties it generates,
                        // and refuses a float image with no range: what this table grades is
                        // the finding on the samples.
                        let findings = samples(&plan);
                        assert_eq!(findings.len(), 1, "{case}: {}", plan.report());
                        let f = &findings[0];
                        assert_eq!(
                            (f.image(), f.subject(), f.effect(), f.cause(), f.position()),
                            (
                                Some(0),
                                Subject::Samples,
                                Effect::Refused,
                                Some(cause),
                                None
                            ),
                            "{case}"
                        );
                        // A refused image's report states what was described.
                        assert_eq!(report.stored_format(), format, "{case}");
                        assert!(!report.unsigned_offset(), "{case}");
                        assert_eq!(
                            fits_pair(report.scaling()),
                            fits_pair(image.scaling()),
                            "{case}"
                        );
                        let error = plan.require_lossless().expect_err("refused");
                        let want = if cause == Cause::Invalid {
                            "InvalidRequest"
                        } else {
                            "Unsupported"
                        };
                        assert_eq!(kind(&error), want, "{case}");
                        // And the opener returns the same class.
                        let opened = WriteOptions::new(target)
                            .plan(&Document::from(image.clone()))
                            .sequential(Vec::new());
                        let error = opened.map(drop).expect_err("refused");
                        assert_eq!(kind(&error), want, "{case}: the opener");
                    }
                    Row::Held {
                        stored,
                        flip,
                        scaling,
                    } => {
                        assert!(samples(&plan).is_empty(), "{case}: {}", plan.report());
                        assert!(
                            plan.report()
                                .findings()
                                .iter()
                                .all(|f| f.effect() != Effect::Converted),
                            "{case}"
                        );
                        assert_eq!(report.stored_format(), stored, "{case}");
                        assert_eq!(report.unsigned_offset(), flip, "{case}");
                        assert_eq!(
                            fits_pair(report.scaling()),
                            scaling.and_then(pair_bits),
                            "{case}"
                        );
                    }
                }
                rows += 1;
            }
        }
    }
    assert_eq!(rows, targets().len() * FORMATS.len() * PAIRS.len());
}

/// The five scaling states of the verdict test, for one sample format: none; (1, 0); the
/// Table 11 pair of the type's width, the 16-bit pair for a type with none; another integral
/// pair; a fractional pair.
fn five_states(format: SampleFormat) -> [Option<(f64, f64)>; 5] {
    let table_pair = (1.0, table_11(format).unwrap_or(P15));
    [
        None,
        Some((1.0, 0.0)),
        Some(table_pair),
        Some((2.0, 7.0)),
        Some((0.5, 0.25)),
    ]
}

/// Nine sample formats × five scaling states × two targets, 90 cases, each graded on the plan
/// alone: `stored_format()`, `scaling()` and `unsigned_offset()`, or the `Refused` finding with
/// its cause. The images are some 137 GB of `F64` at their widest (a quarter of that where
/// `usize` has 32 bits), so no case can have built a pixel buffer.
#[test]
fn every_sample_format_under_five_scaling_states() {
    let (w, h) = if usize::BITS > 32 {
        (65_535, 65_535)
    } else {
        (16_384, 16_384)
    };
    let mut cases = 0;
    for target in targets() {
        for format in FORMATS {
            for (state, pair) in five_states(format).into_iter().enumerate() {
                let case = format!("{target:?} {format:?} state {state} {pair:?}");
                let spec = ImageSpec::new(w, h, 4, format).expect("sizes");
                let spec = match pair {
                    None => spec,
                    Some((bscale, bzero)) => spec.with_fits_scaling(bscale, bzero).expect("finite"),
                };
                let plan = WriteOptions::new(target).plan(&Document::from(spec));
                let report = &plan.report().images()[0];
                let unsigned_wide = matches!(
                    format,
                    SampleFormat::U16 | SampleFormat::U32 | SampleFormat::U64
                );
                if unsigned_wide && state >= 2 {
                    assert_eq!(
                        table(target, format, pair),
                        Row::Refused(Cause::Invalid),
                        "{case}"
                    );
                }
                match table(target, format, pair) {
                    Row::Refused(cause) => {
                        let found: Vec<_> = samples(&plan)
                            .iter()
                            .map(|f| (f.effect(), f.cause()))
                            .collect();
                        assert_eq!(found, [(Effect::Refused, Some(cause))], "{case}");
                    }
                    Row::Held {
                        stored,
                        flip,
                        scaling,
                    } => {
                        assert!(samples(&plan).is_empty(), "{case}: {}", plan.report());
                        assert_eq!(report.stored_format(), stored, "{case}");
                        assert_eq!(report.unsigned_offset(), flip, "{case}");
                        assert_eq!(
                            fits_pair(report.scaling()),
                            scaling.and_then(pair_bits),
                            "{case}"
                        );
                    }
                }
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 45 * targets().len());
}

/// The detail of a pair beside an unsigned type says the library writes the Table 11 pair, and
/// a signed image going to XISF without its pair names the pair XISF needs.
#[test]
fn the_sample_details_name_what_was_expected() {
    for target in targets() {
        let plan = WriteOptions::new(target)
            .plan(&Document::from(spec(SampleFormat::U16, Some((1.0, P15)))));
        let detail = samples(&plan)[0].detail().to_owned();
        assert!(
            detail.contains("the library states their Table 11 pair"),
            "{detail}"
        );
        assert!(detail.contains("BZERO = 32768"), "{detail}");
    }
    if cfg!(feature = "xisf") {
        let plan = WriteOptions::new(Format::Xisf)
            .plan(&Document::from(spec(SampleFormat::I16, Some((1.0, 0.0)))));
        let first = samples(&plan)[0].clone();
        assert!(
            first
                .detail()
                .starts_with("Int16 with BZERO = 0 has no XISF sample format"),
            "{}",
            first.detail()
        );
        let error = plan.require_lossless().expect_err("refused").to_string();
        assert_eq!(
            error,
            format!(
                "unsupported: cannot write XISF: image 0: samples: refused (target format): {}; \
                 0 more refusals and 0 losses are in the report",
                first.detail()
            )
        );
    }
}

/// The size of each image's data unit or block before the write: a FITS data unit with its
/// padding, an XISF block as stored, `None` for a compressed one. Compression is reported as
/// resolved.
#[test]
fn the_stored_size_and_the_compression_in_force() {
    let document = Document::from(ImageSpec::new(100, 20, 2, SampleFormat::U16).expect("sizes"));
    let s = 100 * 20 * 2 * 2;
    if cfg!(feature = "fits") {
        let plan = WriteOptions::new(Format::Fits).plan(&document);
        let report = &plan.report().images()[0];
        assert_eq!(report.stored_bytes(), Some(2880 * 3));
        assert_eq!(report.compression(), None);
    }
    if cfg!(feature = "xisf") {
        let plain = WriteOptions::new(Format::Xisf).plan(&document);
        assert_eq!(plain.report().images()[0].stored_bytes(), Some(s));
        let options = WriteOptions::new(Format::Xisf)
            .with_compression(Compression::new(Codec::Zlib).with_shuffle(true));
        let plan = options.plan(&document);
        let report = &plan.report().images()[0];
        assert_eq!(report.stored_bytes(), None);
        let resolved = report.compression().expect("a codec");
        assert_eq!((resolved.shuffle, resolved.level), (true, Some(1)));
        assert_eq!(resolved.subblocks, astroframe::Subblocks::Whole);
        // One-byte samples are never shuffled.
        let bytes = Document::from(ImageSpec::new(4, 4, 1, SampleFormat::U8).expect("sizes"));
        let plan = options.plan(&bytes);
        assert!(
            !plan.report().images()[0]
                .compression()
                .expect("a codec")
                .shuffle
        );
        assert_eq!(plan.report().bytes_written(), None);
        assert_eq!(plan.report().target(), Format::Xisf);
    }
}
