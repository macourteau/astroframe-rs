//! Station 2 of the write validation order as far as the frame of `plan` reaches: steps 1a, 1b,
//! 2a, 2b and 2c, the first note of 4a, the order of the findings, and the class of a refused
//! plan. One test per step, named for it, and the two-fault tests that pin which fault a
//! document with two reports first. Step 5.1 is in `tests/write_sample_encoding.rs`.
//!
//! Step 1b and the `checksum` half of step 2b are about a build that lacks a feature, so their
//! tests compile only where it is off. Run them in those builds:
//!
//! ```sh
//! cargo test --locked --no-default-features --features write --test write_validation
//! cargo test --locked --no-default-features --features read,write,fits --test write_validation
//! cargo test --locked --no-default-features --features write,fits,xisf --test write_validation
//! ```

#![cfg(feature = "write")]

mod common;

use astroframe::{
    Cause, Document, Effect, Format, ImageSpec, SampleFormat, Subject, WriteOptions, WritePlan,
};
use common::kind;

fn image() -> ImageSpec {
    ImageSpec::new(4, 3, 1, SampleFormat::U16).expect("sizes")
}

fn one_image() -> Document {
    Document::from(image())
}

/// The class a refused plan's error has.
fn class(plan: WritePlan) -> &'static str {
    assert!(plan.is_refused());
    let error = plan.require_lossless().expect_err("a refused plan");
    kind(&error)
}

/// The findings as `(effect, cause, subject)`, which is what each step's row names.
fn shape(plan: &WritePlan) -> Vec<(Effect, Option<Cause>, String)> {
    plan.report()
        .findings()
        .iter()
        .map(|f| (f.effect(), f.cause(), format!("{:?}", f.subject())))
        .collect()
}

fn setting(name: &str) -> String {
    format!("{:?}", Subject::Setting(name))
}

fn refused(cause: Cause, subject: String) -> (Effect, Option<Cause>, String) {
    (Effect::Refused, Some(cause), subject)
}

// ------------------------------------------------------------------ step 1a

/// Whether this build writes `format`: step 1b refuses every other target.
fn built(format: Format) -> bool {
    if format == Format::Fits {
        cfg!(feature = "fits")
    } else {
        cfg!(feature = "xisf")
    }
}

/// Step 1a: no image refuses the plan, `Invalid`, on the document. Step 1 stops the walk once
/// both of its checks have run, so a setting no target admits raises nothing more.
#[test]
fn step_1a_a_document_without_an_image_is_refused() {
    for format in [Format::Fits, Format::Xisf] {
        let plain = WriteOptions::new(format);
        let mut want = vec![refused(Cause::Invalid, format!("{:?}", Subject::Document))];
        if !built(format) {
            want.push(refused(Cause::Build, setting("format")));
        }
        let plan = plain.plan(&Document::new());
        assert_eq!(shape(&plan), want);
        assert_eq!(plan.report().findings()[0].image(), None);
        assert!(plan.report().images().is_empty());
        assert_eq!(class(plan), "InvalidRequest");

        let misplaced = plain
            .clone()
            .with_fits_checksum(true)
            .with_block_alignment(8)
            .with_compression(astroframe::Compression::new(astroframe::Codec::Zstd));
        let plan = misplaced.plan(&Document::new());
        assert_eq!(shape(&plan), want, "{}", plan.report());
    }
}

/// A refused plan satisfies neither half, whatever its refusal is about.
#[test]
fn a_refused_plan_is_lossless_in_neither_half() {
    let plans = [
        WriteOptions::new(Format::Xisf).plan(&Document::new()),
        WriteOptions::new(Format::Xisf)
            .with_fits_checksum(true)
            .plan(&one_image()),
    ];
    for plan in plans {
        assert!(plan.is_refused());
        assert!(!plan.samples_lossless() && !plan.metadata_lossless());
        assert!(!plan.is_lossless() && !plan.is_verbatim());
        assert!(!plan.report().samples_lossless() && !plan.report().metadata_lossless());
    }
}

// ------------------------------------------------------------------ step 1b

/// Step 1b in a build without `fits`: `Refused`, `Build`, `Setting("format")`, the walk stops,
/// and the error is the reader's own wording.
#[cfg(not(feature = "fits"))]
#[test]
fn step_1b_a_fits_target_without_the_fits_feature() {
    let options = WriteOptions::new(Format::Fits).with_checksum(astroframe::Checksum::Sha1);
    let plan = options.plan(&one_image());
    assert_eq!(shape(&plan), [refused(Cause::Build, setting("format"))]);
    let error = plan.require_lossless().expect_err("refused");
    assert_eq!(kind(&error), "Unsupported");
    assert_eq!(
        error.to_string(),
        "unsupported: this build has the `fits` feature disabled"
    );
}

/// Step 1b in a build without `xisf`, as for `fits`.
#[cfg(not(feature = "xisf"))]
#[test]
fn step_1b_an_xisf_target_without_the_xisf_feature() {
    let options = WriteOptions::new(Format::Xisf).with_fits_checksum(true);
    let plan = options.plan(&one_image());
    assert_eq!(shape(&plan), [refused(Cause::Build, setting("format"))]);
    assert_eq!(plan.report().images().len(), 1, "what was described");
    let error = plan.require_lossless().expect_err("refused");
    assert_eq!(kind(&error), "Unsupported");
    assert_eq!(
        error.to_string(),
        "unsupported: this build has the `xisf` feature disabled"
    );
}

/// The refusal's text is the reader's for a file of the format this build lacks, byte for byte.
#[cfg(all(feature = "read", not(feature = "xisf")))]
#[test]
fn step_1b_uses_the_readers_wording() {
    let mut file = b"XISF0100".to_vec();
    file.extend_from_slice(&[0; 8]);
    let Err(read) = astroframe::Reader::seekable(std::io::Cursor::new(file)) else {
        panic!("a build without xisf refuses the file");
    };
    let write = WriteOptions::new(Format::Xisf)
        .plan(&one_image())
        .require_lossless()
        .expect_err("refused");
    assert_eq!(read.to_string(), write.to_string());
    assert_eq!(read.decline_class(), write.decline_class());
}

/// Two faults: no image and no format. Step 1 runs both of its checks, then stops the walk;
/// step 1a is first, so the class is `InvalidRequest` and not the `Unsupported` of 1b.
#[cfg(not(all(feature = "fits", feature = "xisf")))]
#[test]
fn step_1a_comes_before_step_1b() {
    let missing = if cfg!(feature = "fits") {
        Format::Xisf
    } else {
        Format::Fits
    };
    let plan = WriteOptions::new(missing)
        .with_fits_checksum(true)
        .plan(&Document::new());
    assert_eq!(
        shape(&plan),
        [
            refused(Cause::Invalid, format!("{:?}", Subject::Document)),
            refused(Cause::Build, setting("format")),
        ]
    );
    assert_eq!(class(plan), "InvalidRequest");
}

// ------------------------------------------------------------------ steps 2a to 2c

#[cfg(feature = "fits")]
mod fits_target {
    use super::*;
    use astroframe::{
        BlockLocation, ByteOrder, Checksum, Codec, Compression, Conformance, FitsLayout,
        FitsStringPadding,
    };
    use std::time::{Duration, SystemTime};

    fn fits() -> WriteOptions {
        WriteOptions::new(Format::Fits)
    }

    /// Step 2a on a FITS target: each XISF setting at a value but its default refuses the plan,
    /// one finding per setting, `Invalid`, on the setting by its field name.
    #[test]
    fn step_2a_an_xisf_setting_refuses_a_fits_plan() {
        let cases: [(&str, WriteOptions); 6] = [
            (
                "compression",
                fits().with_compression(Compression::new(Codec::Zlib)),
            ),
            ("checksum", fits().with_checksum(Checksum::Sha256)),
            ("byte_order", fits().with_byte_order(ByteOrder::Big)),
            (
                "location",
                fits().with_location(BlockLocation::EmbeddedBase64),
            ),
            ("block_alignment", fits().with_block_alignment(1)),
            (
                "max_inline_block_bytes",
                fits().with_max_inline_block_bytes(1),
            ),
        ];
        for (name, options) in &cases {
            let plan = options.plan(&one_image());
            assert_eq!(
                shape(&plan),
                [refused(Cause::Invalid, setting(name))],
                "{name}"
            );
            assert!(
                plan.report().findings()[0].detail().contains(name),
                "{name}"
            );
            assert_eq!(class(plan), "InvalidRequest", "{name}");
        }
        // Every one at once: one finding each, in field order, even where a setting would also
        // be ill formed in itself (a zstd level of 40) or need a feature.
        let all = fits()
            .with_compression(Compression::new(Codec::Zstd).with_level(40))
            .with_checksum(Checksum::Sha1)
            .with_byte_order(ByteOrder::Big)
            .with_location(BlockLocation::EmbeddedBase16)
            .with_block_alignment(4096)
            .with_max_inline_block_bytes(65_535);
        let subjects: Vec<_> = shape(&all.plan(&one_image()))
            .into_iter()
            .map(|(_, _, s)| s)
            .collect();
        let names: Vec<_> = cases.iter().map(|(n, _)| setting(n)).collect();
        assert_eq!(subjects, names);
    }

    /// The FITS settings, the conformance setting and the three `creat*` statements are not
    /// misplaced on a FITS target, at any value, however ill formed for XISF. The two FITS
    /// settings that add to the output are noted at step 4a, and nothing refuses.
    #[test]
    fn a_fits_plan_admits_its_own_settings_and_ignores_the_statements() {
        let options = fits()
            .with_conformance(Conformance::Lenient)
            .with_fits_layout(FitsLayout::Extensions)
            .with_fits_string_padding(FitsStringPadding::Natural)
            .with_fits_checksum(true)
            .with_creator_application("")
            .with_creator_os("\u{1}")
            .with_creation_time(SystemTime::UNIX_EPOCH + Duration::from_secs(400_000_000_000));
        let plan = options.plan(&one_image());
        assert_eq!(
            shape(&plan),
            [
                (
                    Effect::Note,
                    Some(Cause::WriterOwned),
                    format!("{:?}", Subject::Document)
                ),
                (
                    Effect::Note,
                    Some(Cause::WriterOwned),
                    setting("fits_checksum")
                ),
            ],
            "{}",
            plan.report()
        );
        assert!(plan.is_verbatim());
        assert!(plan.require_lossless().is_ok());
    }

    /// Steps 4a to 6c on a FITS target, in station order: the once-per-document notes (the
    /// layout's, then `fits_checksum`'s), the document keywords, the document properties, then
    /// per image 5.1, 5.2, 5.3, its keywords and its properties, and step 6c's notes last. Under
    /// `PrimaryImage` the document keywords are laid out in the first image's header, and their
    /// findings stay at step 4a.
    #[test]
    fn steps_4_to_6_come_in_station_order() {
        use astroframe::{ColorSpace, Keyword, Limits, Property, PropertyType, SampleRange};
        let property = || Property::new("Own:Note", PropertyType::String, "x");
        let not_a_value = || Keyword::literal("FOO", "1.0e-5");
        let mut first = ImageSpec::new(4, 3, 1, SampleFormat::U16)
            .expect("sizes")
            .with_fits_scaling(2.0, 0.0)
            .expect("a pair");
        first.bounds = SampleRange::new(0.0, 1.0);
        first.color_space = Some(ColorSpace::Rgb);
        first.keywords_mut().push(not_a_value());
        first.properties_mut().push(property());
        let mut second = image();
        second.keywords_mut().push(not_a_value());
        second.properties_mut().push(property());
        let mut document = Document::from(first);
        document.push(second);
        document.keywords_mut().push(not_a_value());
        document.properties_mut().push(property());
        let mut limits = Limits::default();
        limits.images_per_source = 1;
        let plan = fits()
            .with_fits_layout(FitsLayout::PrimaryImage)
            .with_fits_checksum(true)
            .with_limits(limits)
            .plan(&document);
        let order: Vec<_> = plan
            .report()
            .findings()
            .iter()
            .map(|f| {
                (
                    f.image(),
                    f.effect(),
                    f.cause(),
                    format!("{:?}", f.subject()),
                )
            })
            .collect();
        let keyword = |image| {
            let subject = format!("{:?}", Subject::Keyword(&not_a_value()));
            (image, Effect::NotWritten, Some(Cause::Conformance), subject)
        };
        let lost = |image, subject: String| {
            (
                image,
                Effect::NotWritten,
                Some(Cause::TargetFormat),
                subject,
            )
        };
        let property = |image| lost(image, format!("{:?}", Subject::Property(&property())));
        let attribute = |name| lost(Some(0), format!("{:?}", Subject::Attribute(name)));
        assert_eq!(
            order,
            [
                (
                    None,
                    Effect::Note,
                    Some(Cause::TargetFormat),
                    format!("{:?}", Subject::Document)
                ),
                (
                    None,
                    Effect::Note,
                    Some(Cause::WriterOwned),
                    setting("fits_checksum")
                ),
                keyword(None),
                property(None),
                (
                    Some(0),
                    Effect::Refused,
                    Some(Cause::Invalid),
                    format!("{:?}", Subject::Samples)
                ),
                attribute("bounds"),
                attribute("color_space"),
                keyword(Some(0)),
                property(Some(0)),
                keyword(Some(1)),
                property(Some(1)),
                (
                    None,
                    Effect::Note,
                    Some(Cause::ReaderLimits),
                    format!("{:?}", Subject::Document)
                ),
            ],
            "{}",
            plan.report()
        );
        // No finding of steps 4 to 6 refuses: without the caller's contradiction, nothing does.
        document.images_mut()[0] = ImageSpec::new(4, 3, 1, SampleFormat::U16).expect("sizes");
        assert!(!fits().with_fits_checksum(true).plan(&document).is_refused());
    }

    /// Step 6a: a FITS size that does not compute in 64 bits refuses the plan, `TargetFormat`,
    /// on the document, with the class `Unsupported`.
    #[test]
    fn step_6a_refuses_a_size_past_64_bits() {
        // 2^64 - 1 one-byte samples: station 1 admits it, and its padding does not compute.
        let huge = ImageSpec::new(u32::MAX, 6_700_417, 641, SampleFormat::U8).expect("sizes");
        let plan = fits().plan(&Document::from(huge));
        let refusals: Vec<_> = shape(&plan)
            .into_iter()
            .filter(|(effect, _, _)| *effect == Effect::Refused)
            .collect();
        assert_eq!(
            refusals,
            [refused(
                Cause::TargetFormat,
                format!("{:?}", Subject::Document)
            )]
        );
        assert_eq!(class(plan), "Unsupported");
        // 2^63 - 2^31 bytes: the data unit, padded, the header and the total compute.
        let half = ImageSpec::new(u32::MAX, 1 << 31, 1, SampleFormat::U8).expect("sizes");
        assert!(!fits().plan(&Document::from(half)).is_refused());
    }

    /// `Setting("conformance")` is never a subject: the setting is read for both targets.
    #[test]
    fn no_finding_is_about_the_conformance_setting() {
        for format in [Format::Fits, Format::Xisf] {
            for conformance in [Conformance::Strict, Conformance::Lenient] {
                let options = WriteOptions::new(format)
                    .with_conformance(conformance)
                    .with_fits_checksum(true)
                    .with_byte_order(ByteOrder::Big);
                let plan = options.plan(&one_image());
                assert!(
                    plan.report()
                        .findings()
                        .iter()
                        .all(|f| f.subject() != Subject::Setting("conformance")
                            && f.subject() != Subject::Setting("limits"))
                );
            }
        }
    }
}

#[cfg(feature = "xisf")]
mod xisf_target {
    use super::*;
    use astroframe::{
        BlockLocation, ByteOrder, Checksum, Codec, Compression, Error, Finding, FitsLayout,
        FitsStringPadding, Subblocks,
    };
    use std::time::{Duration, SystemTime};

    fn xisf() -> WriteOptions {
        WriteOptions::new(Format::Xisf)
    }

    fn compressed(compression: Compression) -> WriteOptions {
        xisf().with_compression(compression)
    }

    /// A step-4a note of a `Metadata` property the writer generates, which every XISF plan
    /// carries and `tests/xisf_write_decisions.rs` grades.
    fn generated(finding: &Finding) -> bool {
        finding.subject() == Subject::Document
            && finding.effect() == Effect::Note
            && finding.cause() == Some(Cause::WriterOwned)
            && finding.detail().starts_with("the writer generates")
    }

    /// The findings as the outer `shape` lists them, less the generated-property notes.
    fn shape(plan: &WritePlan) -> Vec<(Effect, Option<Cause>, String)> {
        super::shape(plan)
            .into_iter()
            .zip(plan.report().findings())
            .filter(|(_, f)| !generated(f))
            .map(|(shape, _)| shape)
            .collect()
    }

    /// The first finding that is not a generated-property note.
    fn first(plan: &WritePlan) -> Finding {
        let findings = plan.report().findings();
        findings
            .iter()
            .find(|f| !generated(f))
            .cloned()
            .expect("a finding")
    }

    /// Step 2a on an XISF target: each FITS setting at a value but its default refuses the
    /// plan, in field order.
    #[test]
    fn step_2a_a_fits_setting_refuses_an_xisf_plan() {
        let cases = [
            (
                "fits_layout",
                xisf().with_fits_layout(FitsLayout::PrimaryImage),
            ),
            (
                "fits_layout",
                xisf().with_fits_layout(FitsLayout::Extensions),
            ),
            (
                "fits_string_padding",
                xisf().with_fits_string_padding(FitsStringPadding::Natural),
            ),
            ("fits_checksum", xisf().with_fits_checksum(true)),
        ];
        for (name, options) in &cases {
            let plan = options.plan(&one_image());
            assert_eq!(
                shape(&plan),
                [refused(Cause::Invalid, setting(name))],
                "{name}"
            );
            assert_eq!(class(plan), "InvalidRequest", "{name}");
        }
        let all = xisf()
            .with_fits_checksum(true)
            .with_fits_string_padding(FitsStringPadding::Natural)
            .with_fits_layout(FitsLayout::Extensions);
        assert_eq!(
            shape(&all.plan(&one_image())),
            ["fits_layout", "fits_string_padding", "fits_checksum"]
                .map(|n| refused(Cause::Invalid, setting(n)))
        );
        // Its own settings, at values other than their defaults, are not misplaced.
        let own = xisf()
            .with_byte_order(ByteOrder::Big)
            .with_location(BlockLocation::EmbeddedBase64)
            .with_block_alignment(4096)
            .with_max_inline_block_bytes(100)
            .with_compression(Compression::new(Codec::Lz4).with_shuffle(true));
        assert!(shape(&own.plan(&one_image())).is_empty());
    }

    /// Step 2b: `Codec::Zstd` is a `Build` refusal in every build, `Unsupported`.
    #[test]
    fn step_2b_zstd_is_refused_in_every_build() {
        let plan = compressed(Compression::new(Codec::Zstd)).plan(&one_image());
        assert_eq!(
            shape(&plan),
            [refused(Cause::Build, setting("compression"))]
        );
        assert_eq!(class(plan), "Unsupported");
    }

    /// A zstd level out of range is `Invalid`, raised after the `Build` finding, whose class
    /// the plan's error has.
    #[test]
    fn step_2b_comes_before_step_2c() {
        for level in [0, 20, 22] {
            let plan =
                compressed(Compression::new(Codec::Zstd).with_level(level)).plan(&one_image());
            assert_eq!(
                shape(&plan),
                [
                    refused(Cause::Build, setting("compression")),
                    refused(Cause::Invalid, setting("compression")),
                ],
                "{level}"
            );
            assert_eq!(class(plan), "Unsupported");
        }
    }

    /// Step 2b with the `checksum` feature: every algorithm is admitted.
    #[cfg(feature = "checksum")]
    #[test]
    fn step_2b_a_checksum_in_a_build_with_the_feature() {
        for checksum in [
            Checksum::Sha1,
            Checksum::Sha256,
            Checksum::Sha512,
            Checksum::Sha3_256,
            Checksum::Sha3_512,
        ] {
            assert!(
                xisf()
                    .with_checksum(checksum)
                    .plan(&one_image())
                    .is_lossless()
            );
        }
    }

    /// Step 2b without the `checksum` feature: `Refused`, `Build`, `Setting("checksum")`, before
    /// the zstd refusal.
    #[cfg(not(feature = "checksum"))]
    #[test]
    fn step_2b_a_checksum_in_a_build_without_the_feature() {
        let plan = xisf().with_checksum(Checksum::Sha256).plan(&one_image());
        assert_eq!(shape(&plan), [refused(Cause::Build, setting("checksum"))]);
        assert_eq!(class(plan), "Unsupported");
        let both = xisf()
            .with_compression(Compression::new(Codec::Zstd))
            .with_checksum(Checksum::Sha1)
            .plan(&one_image());
        assert_eq!(
            shape(&both),
            [
                refused(Cause::Build, setting("checksum")),
                refused(Cause::Build, setting("compression")),
            ]
        );
    }

    /// Step 2c, levels: zlib 1 to 9, zstd 1 to 19, no level for LZ4.
    #[test]
    fn step_2c_a_level_outside_the_codecs_range() {
        for level in [1, 5, 9] {
            assert!(
                compressed(Compression::new(Codec::Zlib).with_level(level))
                    .plan(&one_image())
                    .is_lossless()
            );
        }
        for (codec, level, detail) in [
            (
                Codec::Zlib,
                0,
                "`Compression::level` 0 is outside 1 to 9 for `Codec::Zlib`",
            ),
            (
                Codec::Zlib,
                10,
                "`Compression::level` 10 is outside 1 to 9 for `Codec::Zlib`",
            ),
            (
                Codec::Zlib,
                -1,
                "`Compression::level` -1 is outside 1 to 9 for `Codec::Zlib`",
            ),
            (
                Codec::Zstd,
                20,
                "`Compression::level` 20 is outside 1 to 19 for `Codec::Zstd`",
            ),
            (
                Codec::Lz4,
                1,
                "`Compression::level` 1 is stated for `Codec::Lz4`, which has no levels; expected None",
            ),
        ] {
            let plan = compressed(Compression::new(codec).with_level(level)).plan(&one_image());
            let findings = plan.report().findings();
            let last = findings
                .iter()
                .rev()
                .find(|f| !generated(f))
                .expect("a finding");
            assert_eq!(
                (last.effect(), last.cause(), last.subject()),
                (
                    Effect::Refused,
                    Some(Cause::Invalid),
                    Subject::Setting("compression")
                )
            );
            assert_eq!(last.detail(), detail);
            if codec != Codec::Zstd {
                assert_eq!(shape(&plan).len(), 1);
                assert_eq!(class(plan), "InvalidRequest");
            }
        }
        // Levels within zstd's range raise the `Build` finding alone.
        for level in [1, 19] {
            let plan =
                compressed(Compression::new(Codec::Zstd).with_level(level)).plan(&one_image());
            assert_eq!(shape(&plan).len(), 1);
        }
        assert!(
            compressed(Compression::new(Codec::Lz4))
                .plan(&one_image())
                .is_lossless()
        );
    }

    /// Step 2c, subblocks: `Bytes(n)` for `n` from 1 to 2^30.
    #[test]
    fn step_2c_a_subblock_size_outside_1_to_2_to_the_30() {
        for n in [1, 4096, 1 << 30] {
            let options =
                compressed(Compression::new(Codec::Zlib).with_subblocks(Subblocks::Bytes(n)));
            assert!(options.plan(&one_image()).is_lossless(), "{n}");
        }
        for n in [0, (1 << 30) + 1, u32::MAX] {
            let options =
                compressed(Compression::new(Codec::Lz4).with_subblocks(Subblocks::Bytes(n)));
            let plan = options.plan(&one_image());
            assert_eq!(
                shape(&plan),
                [refused(Cause::Invalid, setting("compression"))],
                "{n}"
            );
            assert_eq!(class(plan), "InvalidRequest");
        }
    }

    /// Step 2c, the two creator texts: non-empty, of XML `Char` alone.
    #[test]
    fn step_2c_a_creator_text_empty_or_outside_char() {
        for good in [
            "PixInsight 1.9",
            "Linux",
            "macOS",
            "\t\n\r",
            "\u{FFFD}",
            "\u{10FFFF}",
            "étoile ✨",
        ] {
            let options = xisf().with_creator_application(good).with_creator_os(good);
            assert!(options.plan(&one_image()).is_lossless(), "{good:?}");
        }
        for bad in ["", "\u{0}", "a\u{1}b", "\u{1F}", "\u{FFFE}", "\u{FFFF}"] {
            let application = xisf().with_creator_application(bad).plan(&one_image());
            assert_eq!(
                shape(&application),
                [refused(Cause::Invalid, setting("creator_application"))],
                "{bad:?}"
            );
            assert_eq!(class(application), "InvalidRequest");
            let os = xisf().with_creator_os(bad).plan(&one_image());
            assert_eq!(
                shape(&os),
                [refused(Cause::Invalid, setting("creator_os"))],
                "{bad:?}"
            );
        }
    }

    /// Step 2c, the creation time: the years 0000 to 9999, both ends to the second.
    #[test]
    fn step_2c_a_creation_time_outside_years_0000_to_9999() {
        let epoch = SystemTime::UNIX_EPOCH;
        let year_0000 = epoch - Duration::from_secs(62_167_219_200);
        let year_10000 = epoch + Duration::from_secs(253_402_300_800);
        let second = Duration::from_secs(1);
        for good in [year_0000, epoch, year_10000 - second] {
            assert!(
                xisf()
                    .with_creation_time(good)
                    .plan(&one_image())
                    .is_lossless()
            );
        }
        for bad in [year_0000 - second, year_10000, year_10000 + second] {
            let plan = xisf().with_creation_time(bad).plan(&one_image());
            assert_eq!(
                shape(&plan),
                [refused(Cause::Invalid, setting("creation_time"))]
            );
            assert_eq!(class(plan), "InvalidRequest");
        }
        // This target has a clock: no stated time is not a finding.
        assert!(shape(&xisf().plan(&one_image())).is_empty());
    }

    /// Step 2c runs to its end in field order: one finding per ill-formed setting.
    #[test]
    fn step_2c_reports_every_ill_formed_setting_in_field_order() {
        let options = xisf()
            .with_creation_time(SystemTime::UNIX_EPOCH + Duration::from_secs(300_000_000_000))
            .with_creator_os("")
            .with_creator_application("\u{0}")
            .with_compression(
                Compression::new(Codec::Zlib)
                    .with_level(0)
                    .with_subblocks(Subblocks::Bytes(0)),
            );
        assert_eq!(
            shape(&options.plan(&one_image())),
            [
                "compression",
                "compression",
                "creator_application",
                "creator_os",
                "creation_time"
            ]
            .map(|n| refused(Cause::Invalid, setting(n)))
        );
    }

    /// The steps in order: 2a, then 2b, then 2c, then 5.1, each to its end.
    #[test]
    fn the_findings_come_in_the_order_of_the_steps() {
        let mut document = one_image();
        document.push(
            ImageSpec::new(2, 2, 1, SampleFormat::I16)
                .expect("sizes")
                .with_fits_scaling(1.0, 0.0)
                .expect("finite"),
        );
        document.push(
            ImageSpec::new(2, 2, 1, SampleFormat::U8)
                .expect("sizes")
                .with_fits_scaling(2.0, 0.0)
                .expect("finite"),
        );
        let options = xisf()
            .with_creator_os("")
            .with_compression(Compression::new(Codec::Zstd).with_level(30))
            .with_fits_checksum(true);
        let plan = options.plan(&document);
        let order: Vec<_> = plan
            .report()
            .findings()
            .iter()
            .filter(|f| !generated(f))
            .map(|f| (f.image(), format!("{:?}", f.subject()), f.cause()))
            .collect();
        assert_eq!(
            order,
            [
                (None, setting("fits_checksum"), Some(Cause::Invalid)),
                (None, setting("compression"), Some(Cause::Build)),
                (None, setting("compression"), Some(Cause::Invalid)),
                (None, setting("creator_os"), Some(Cause::Invalid)),
                (Some(1), "Samples".to_owned(), Some(Cause::TargetFormat)),
                (Some(2), "Samples".to_owned(), Some(Cause::TargetFormat)),
            ]
        );
        // The class is the first refusal's: `Invalid`, not the `Build` refusal after it.
        assert_eq!(class(plan), "InvalidRequest");
    }

    /// Two faults: an ill-formed setting and a sample encoding the target cannot hold. Step 2c
    /// is first, so the class is `InvalidRequest` and not `Unsupported`.
    #[test]
    fn step_2c_comes_before_step_5_1() {
        let signed = Document::from(ImageSpec::new(2, 2, 1, SampleFormat::I16).expect("sizes"));
        let plan = compressed(Compression::new(Codec::Zlib).with_level(12)).plan(&signed);
        assert_eq!(
            shape(&plan),
            [
                refused(Cause::Invalid, setting("compression")),
                refused(Cause::TargetFormat, "Samples".to_owned()),
            ]
        );
        assert_eq!(class(plan), "InvalidRequest");
        let alone = xisf().plan(&signed);
        assert_eq!(class(alone), "Unsupported");
    }

    /// An image index is the index in `Document::images()` when `plan` is called.
    #[test]
    fn an_image_index_is_the_index_at_plan_time() {
        let signed = ImageSpec::new(2, 2, 1, SampleFormat::I32).expect("sizes");
        let mut document = Document::from(signed);
        document.push(image());
        document.images_mut().swap(0, 1);
        let plan = xisf().plan(&document);
        let finding: &Finding = &first(&plan);
        assert_eq!(finding.image(), Some(1));
        assert_eq!(
            plan.document().images()[1].sample_format(),
            SampleFormat::I32
        );
    }

    /// The plan fixes what it was given: editing the caller's document or options afterwards
    /// changes nothing in it.
    #[test]
    fn the_plan_holds_its_own_document() {
        let mut document = one_image();
        let mut options = xisf();
        let plan = options.plan(&document);
        document.push(ImageSpec::new(1, 1, 1, SampleFormat::I16).expect("sizes"));
        document.images_mut()[0].bounds = None;
        options = options.with_fits_checksum(true);
        assert_eq!(plan.document().images().len(), 1);
        assert!(shape(&plan).is_empty());
        assert!(options.plan(&document).is_refused());
        assert_eq!(plan.report().images().len(), 1);
    }

    /// The same document, options and build give the same plan.
    #[test]
    fn a_plan_is_deterministic() {
        let options = xisf().with_creator_os("").with_fits_checksum(true);
        let mut document = one_image();
        document.push(ImageSpec::new(3, 3, 1, SampleFormat::I64).expect("sizes"));
        let first = options.plan(&document);
        let second = options.plan(&document);
        assert_eq!(first.report(), second.report());
        assert_eq!(first.report().to_string(), second.report().to_string());
    }

    /// A refused plan's error is skipped as a declined read is, on its class: `Unsupported` and
    /// `LimitExceeded` are skips, `InvalidRequest` is the caller's to fix.
    #[test]
    fn a_refused_plans_error_has_the_read_sides_decline_class() {
        let skip = xisf()
            .plan(&Document::from(
                ImageSpec::new(2, 2, 1, SampleFormat::I16).expect("sizes"),
            ))
            .require_lossless()
            .expect_err("refused");
        assert_eq!(
            skip.decline_class(),
            Some(astroframe::DeclineClass::Unsupported)
        );
        let bug = xisf()
            .with_fits_checksum(true)
            .plan(&one_image())
            .require_lossless()
            .expect_err("refused");
        assert!(matches!(bug, Error::InvalidRequest(_)));
        assert_eq!(bug.decline_class(), None);
    }

    /// A refused plan's report displays one line per finding, and the error quotes the first
    /// refusal's detail.
    #[test]
    fn a_refused_plans_report_is_its_skip_message() {
        let options = xisf().with_creator_os("").with_fits_checksum(true);
        let plan = options.plan(&one_image());
        let report = plan.report().to_string();
        assert_eq!(
            report.lines().count(),
            plan.report().findings().len(),
            "{report}"
        );
        assert_eq!(shape(&plan).len(), 2, "{report}");
        let first = first(&plan);
        let error = plan.require_lossless().expect_err("refused").to_string();
        assert!(error.contains(first.detail()), "{error}");
        assert!(
            error.starts_with(
                "invalid request: cannot write XISF: setting fits_checksum: refused (invalid): "
            ),
            "{error}"
        );
        assert!(
            error.ends_with("; 1 more refusal and 0 losses are in the report"),
            "{error}"
        );
    }
}

// ------------------------------------------------------------------ step 4a, first note

/// Step 4a's first note: a pushed header's array-describing primary list was left out of the
/// document keywords. One `Note`, `WriterOwned`, on the document, whatever the target and
/// however many images; it costs no predicate.
#[cfg(all(feature = "read", feature = "fits"))]
mod left_out_primary {
    use super::*;
    use astroframe::{Finding, Header, Reader};
    use common::{Hdu, file};
    use std::io::Cursor;

    fn headers(bytes: Vec<u8>) -> Vec<Header> {
        let mut reader = Reader::seekable(Cursor::new(bytes)).expect("the source constructs");
        let mut out = Vec::new();
        while reader.next_image().expect("the walk advances") {
            out.push(reader.current_header().expect("the advanced position"));
        }
        out
    }

    fn extension(seed: u8) -> Hdu {
        Hdu::extension("IMAGE")
            .image_2d(8, 2, 2)
            .card("PCOUNT", "0")
            .card("GCOUNT", "1")
            .data(vec![seed; 4])
    }

    fn array_primary_over(extensions: usize) -> Vec<Header> {
        let mut hdus = vec![
            Hdu::primary()
                .image_2d(8, 2, 2)
                .card("BUNIT", "'ADU'")
                .data_u8(&[9; 4]),
        ];
        hdus.extend((0..extensions).map(|i| extension(i as u8)));
        headers(file(&hdus))
    }

    fn targets() -> Vec<Format> {
        let mut targets = vec![Format::Fits];
        if cfg!(feature = "xisf") {
            targets.push(Format::Xisf);
        }
        targets
    }

    /// The notes of this record's shape. A FITS plan has others on the document, whose cause
    /// is the target format, and on the keywords of the HDU an image pushed from an extension
    /// becomes.
    fn notes(plan: &WritePlan) -> Vec<&Finding> {
        plan.report()
            .findings()
            .iter()
            .filter(|f| {
                f.effect() == Effect::Note
                    && f.subject() == Subject::Document
                    && f.cause() == Some(Cause::WriterOwned)
                    // The notes of the `Metadata` properties an XISF writer generates.
                    && !f.detail().starts_with("the writer generates")
            })
            .collect()
    }

    #[test]
    fn step_4a_notes_a_left_out_primary_list_once() {
        let headers = array_primary_over(8);
        let mut document = Document::new();
        for header in &headers {
            document.push_header(header).expect("one source");
        }
        assert_eq!(document.images().len(), 9);
        for target in targets() {
            let plan = WriteOptions::new(target).plan(&document);
            let notes = notes(&plan);
            assert_eq!(notes.len(), 1, "{target:?}: {}", plan.report());
            let note = notes[0];
            assert_eq!(
                (note.image(), note.subject(), note.cause(), note.position()),
                (None, Subject::Document, Some(Cause::WriterOwned), None)
            );
            assert!(
                plan.is_lossless() && plan.is_verbatim(),
                "{}",
                plan.report()
            );
        }
    }

    /// An extension pushed without its primary leaves the list out too, and is noted the same.
    #[test]
    fn step_4a_notes_an_extension_pushed_alone() {
        let headers = array_primary_over(1);
        let mut document = Document::new();
        document.push_header(&headers[1]).expect("one source");
        for target in targets() {
            assert_eq!(notes(&WriteOptions::new(target).plan(&document)).len(), 1);
        }
        // A description built by hand, or a data-less primary's cards, raise no such note.
        for target in targets() {
            assert!(notes(&WriteOptions::new(target).plan(&one_image())).is_empty());
        }
    }

    /// On a FITS target the left-out note opens step 4a, ahead of the layout's note and the
    /// `fits_checksum` note.
    #[test]
    fn step_4a_on_fits_opens_with_the_left_out_note() {
        let headers = array_primary_over(1);
        let mut document = Document::new();
        for header in &headers {
            document.push_header(header).expect("one source");
        }
        let plan = WriteOptions::new(Format::Fits)
            .with_fits_checksum(true)
            .plan(&document);
        let opening: Vec<_> = shape(&plan).into_iter().take(3).collect();
        let document = format!("{:?}", Subject::Document);
        assert_eq!(
            opening,
            [
                (Effect::Note, Some(Cause::WriterOwned), document.clone()),
                (Effect::Note, Some(Cause::TargetFormat), document),
                (
                    Effect::Note,
                    Some(Cause::WriterOwned),
                    setting("fits_checksum")
                ),
            ],
            "{}",
            plan.report()
        );
    }

    /// The note comes after the settings steps and before the first image's samples.
    #[cfg(feature = "xisf")]
    #[test]
    fn step_4a_comes_after_step_2_and_before_step_5() {
        let headers = array_primary_over(1);
        let mut document = Document::new();
        for header in &headers {
            document.push_header(header).expect("one source");
        }
        document.images_mut()[0] = ImageSpec::new(2, 2, 1, SampleFormat::I16).expect("sizes");
        let plan = WriteOptions::new(Format::Xisf)
            .with_fits_checksum(true)
            .plan(&document);
        // The notes of the `Metadata` properties an XISF writer generates follow it, in the
        // same step, after the note on the extension's keywords that carry no comment.
        let effects: Vec<_> = plan
            .report()
            .findings()
            .iter()
            .filter(|f| !f.detail().starts_with("the writer generates"))
            .map(|f| (f.effect(), f.subject() == Subject::Samples))
            .collect();
        assert_eq!(
            effects,
            [
                (Effect::Refused, false),
                (Effect::Note, false),
                (Effect::Note, false),
                (Effect::Refused, true)
            ]
        );
    }
}
