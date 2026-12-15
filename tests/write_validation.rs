//! The three stations of the write validation order: one test per step, named for it, that trips
//! it alone; the two-fault tests that pin which fault a document with two reports first, by the
//! opener's class and both findings; a plan per target with a fault at every step, listed in
//! step order; the findings an item and the document carry once; the predicates over the
//! table; and the rows a plan can raise, ticked off over seeded documents.
//!
//! Step 1b, the `checksum` half of step 2b and `Setting("format")` are about a build that lacks
//! a feature, so their tests compile only where it is off. They run in the lanes whose build
//! raises them:
//!
//! ```sh
//! cargo test --locked --no-default-features --features read,write --test write_validation
//! cargo test --locked --no-default-features --features read,write,fits,xisf --test write_validation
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
    (format == Format::Fits && cfg!(feature = "fits"))
        || (format == Format::Xisf && cfg!(feature = "xisf"))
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

/// In a build without the target's format every opener, `write` and `write_file` return
/// `Unsupported`, with no call on a recording sink and no file at the path.
#[cfg(not(all(feature = "fits", feature = "xisf")))]
fn every_opener_refuses(target: Format) {
    use astroframe::SampleSlice;
    use common::sinks::Recording;
    let options = WriteOptions::new(target);
    let samples = [0u16; 12];
    let (sink, log) = Recording::new();
    let error = options
        .plan(&one_image())
        .sequential(sink)
        .expect_err("refused");
    assert_eq!(kind(&error), "Unsupported", "{error}");
    let (sink, log_seekable) = Recording::new();
    let error = options
        .plan(&one_image())
        .seekable(sink)
        .expect_err("refused");
    assert_eq!(kind(&error), "Unsupported", "{error}");
    let (sink, log_write) = Recording::new();
    let error = options
        .write(sink, &one_image(), SampleSlice::U16(&samples))
        .expect_err("refused");
    assert_eq!(kind(&error), "Unsupported", "{error}");
    for log in [log, log_seekable, log_write] {
        assert!(
            log.borrow().calls.is_empty(),
            "{target:?}: the sink was called"
        );
    }
    let path = std::env::temp_dir().join(format!(
        "astroframe-step-1b-{}-{target:?}.out",
        std::process::id()
    ));
    let error = options
        .plan(&one_image())
        .create(&path)
        .expect_err("refused");
    assert_eq!(kind(&error), "Unsupported", "{error}");
    let error = options
        .write_file(&path, &one_image(), SampleSlice::U16(&samples))
        .expect_err("refused");
    assert_eq!(kind(&error), "Unsupported", "{error}");
    assert!(!path.exists(), "{target:?}: a file was created");
}

#[cfg(not(feature = "fits"))]
#[test]
fn step_1b_every_opener_refuses_a_fits_target() {
    every_opener_refuses(Format::Fits);
}

#[cfg(not(feature = "xisf"))]
#[test]
fn step_1b_every_opener_refuses_an_xisf_target() {
    every_opener_refuses(Format::Xisf);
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

    /// Step 2b without the `libzstd` feature: `Codec::Zstd` is a `Build` refusal,
    /// `Unsupported`.
    #[cfg(not(feature = "libzstd"))]
    #[test]
    fn step_2b_zstd_in_a_build_without_libzstd() {
        let plan = compressed(Compression::new(Codec::Zstd)).plan(&one_image());
        assert_eq!(
            shape(&plan),
            [refused(Cause::Build, setting("compression"))]
        );
        assert_eq!(class(plan), "Unsupported");
    }

    /// Step 2b with the `libzstd` feature: `Codec::Zstd` is admitted at its default and at
    /// every level from 1 to 19, shuffled or not.
    #[cfg(feature = "libzstd")]
    #[test]
    fn step_2b_zstd_in_a_build_with_libzstd() {
        let levels = std::iter::once(None).chain((1..=19).map(Some));
        for level in levels {
            for shuffle in [false, true] {
                let mut compression = Compression::new(Codec::Zstd).with_shuffle(shuffle);
                compression.level = level;
                let plan = compressed(compression).plan(&one_image());
                assert!(shape(&plan).is_empty(), "{level:?}: {}", plan.report());
                assert!(plan.is_lossless(), "{level:?}");
            }
        }
    }

    /// Step 2c with the `libzstd` feature: a zstd level outside 1 to 19 is `Refused`,
    /// `Invalid`, `Setting("compression")`, the plan's one refusal, and `InvalidRequest`.
    #[cfg(feature = "libzstd")]
    #[test]
    fn step_2c_a_zstd_level_outside_1_to_19_with_libzstd() {
        for level in [0, 20, 22, -1] {
            let plan =
                compressed(Compression::new(Codec::Zstd).with_level(level)).plan(&one_image());
            assert_eq!(
                shape(&plan),
                [refused(Cause::Invalid, setting("compression"))],
                "{level}"
            );
            assert_eq!(class(plan), "InvalidRequest", "{level}");
        }
    }

    /// Without `libzstd`, a zstd level out of range is `Invalid`, raised after the `Build`
    /// finding, whose class the plan's error has.
    #[cfg(not(feature = "libzstd"))]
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
        let mut want = vec![refused(Cause::Build, setting("checksum"))];
        if !cfg!(feature = "libzstd") {
            want.push(refused(Cause::Build, setting("compression")));
        }
        assert_eq!(shape(&both), want);
    }

    /// A digest in a build without the `checksum` feature: every opener, and both one-call
    /// forms, return `Unsupported` with a recording sink untouched and no file created, and the
    /// same document without the digest writes.
    #[cfg(not(feature = "checksum"))]
    #[test]
    fn step_2b_every_opener_refuses_a_digest_and_the_same_document_writes() {
        use astroframe::SampleSlice;
        use common::sinks::Recording;
        let options = xisf().with_checksum(Checksum::Sha256);
        let samples = [0u16; 12];
        let (sink, log) = Recording::new();
        let error = options
            .plan(&one_image())
            .sequential(sink)
            .expect_err("refused");
        assert_eq!(kind(&error), "Unsupported", "{error}");
        let (sink, log_seekable) = Recording::new();
        let error = options
            .plan(&one_image())
            .seekable(sink)
            .expect_err("refused");
        assert_eq!(kind(&error), "Unsupported", "{error}");
        let (sink, log_write) = Recording::new();
        let error = options
            .write(sink, &one_image(), SampleSlice::U16(&samples))
            .expect_err("refused");
        assert_eq!(kind(&error), "Unsupported", "{error}");
        for log in [log, log_seekable, log_write] {
            assert!(log.borrow().calls.is_empty(), "the sink was called");
        }
        let path = std::env::temp_dir().join(format!(
            "astroframe-step-2b-digest-{}.xisf",
            std::process::id()
        ));
        let error = options
            .plan(&one_image())
            .create(&path)
            .expect_err("refused");
        assert_eq!(kind(&error), "Unsupported", "{error}");
        let error = options
            .write_file(&path, &one_image(), SampleSlice::U16(&samples))
            .expect_err("refused");
        assert_eq!(kind(&error), "Unsupported", "{error}");
        assert!(!path.exists(), "a file was created");
        let plain = xisf();
        let (sink, _) = plain
            .write(Vec::new(), &one_image(), SampleSlice::U16(&samples))
            .expect("the same document writes without the digest");
        assert!(sink.starts_with(b"XISF0100"));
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
            // Without `libzstd` a zstd plan also carries the `Build` finding, ahead.
            if codec != Codec::Zstd || cfg!(feature = "libzstd") {
                assert_eq!(shape(&plan).len(), 1);
                assert_eq!(class(plan), "InvalidRequest");
            }
        }
        // Levels within zstd's range raise the `Build` finding alone, and only without
        // `libzstd`.
        let build = usize::from(!cfg!(feature = "libzstd"));
        for level in [1, 19] {
            let plan =
                compressed(Compression::new(Codec::Zstd).with_level(level)).plan(&one_image());
            assert_eq!(shape(&plan).len(), build);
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
        let mut want = vec![(None, setting("fits_checksum"), Some(Cause::Invalid))];
        // Step 2b's zstd case, in a build without `libzstd`.
        if !cfg!(feature = "libzstd") {
            want.push((None, setting("compression"), Some(Cause::Build)));
        }
        want.extend([
            (None, setting("compression"), Some(Cause::Invalid)),
            (None, setting("creator_os"), Some(Cause::Invalid)),
            (Some(1), "Samples".to_owned(), Some(Cause::TargetFormat)),
            (Some(2), "Samples".to_owned(), Some(Cause::TargetFormat)),
        ]);
        assert_eq!(order, want);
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

// ------------------------------------------------------------------ the subject names

/// The eleven `ImageSpec` field names and the thirteen `WriteOptions` field names a `Subject`
/// carries, as § The losslessness query → Findings documents them. They are API: a caller
/// matches on them and still compiles when one is respelled.
const ATTRIBUTES: [&str; 11] = [
    "bounds",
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
];
const SETTINGS: [&str; 13] = [
    "format",
    "compression",
    "checksum",
    "byte_order",
    "location",
    "block_alignment",
    "max_inline_block_bytes",
    "creator_application",
    "creator_os",
    "creation_time",
    "fits_layout",
    "fits_string_padding",
    "fits_checksum",
];

/// Whether some plan of this build raises a finding on the setting: step 1b's `format` needs a
/// format compiled out; the XISF block settings are refused on a FITS target (2a); the FITS
/// settings on an XISF target (2a), `fits_checksum` also noted on a FITS one (4a); the three
/// `Metadata` statements are judged on an XISF target alone (2c).
fn setting_raised_here(name: &str) -> bool {
    let fits = cfg!(feature = "fits");
    let xisf = cfg!(feature = "xisf");
    match name {
        "format" => !(fits && xisf),
        "compression" | "location" | "max_inline_block_bytes" => fits || xisf,
        "checksum" => fits || (xisf && !cfg!(feature = "checksum")),
        "byte_order" | "block_alignment" => fits,
        "fits_checksum" => fits || xisf,
        _ => xisf,
    }
}

/// Trips each of the twenty-four names and compares the name on the finding with the
/// documented string. A name no plan of this build can raise is named on standard error, with
/// the lane that grades it, rather than passing unseen: `format` is raised only where a format
/// is compiled out, in the no-format run of § Operations → Lanes.
#[test]
fn every_subject_name_is_the_documented_one() {
    use astroframe::{
        BlockLocation, ByteOrder, Cfa, Checksum, Codec, ColorSpace, Compression, DisplayFunction,
        FitsLayout, FitsStringPadding, ImageType, Orientation, PixelStorage, Resolution,
        ResolutionUnit, SampleRange,
    };
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    // One metadata converter that states each of the eleven fields: one `Converted` finding on
    // each attribute, on either target.
    let every_field = |options: WriteOptions| {
        options.with_metadata_converter("fields", |d, _| {
            let i = &mut d.images_mut()[0];
            i.bounds = SampleRange::new(0.0, 1.0);
            i.color_space = Some(ColorSpace::Gray);
            i.pixel_storage = Some(PixelStorage::Planar);
            i.offset = Some(1.0);
            i.orientation = Some(Orientation::Flip);
            i.image_type = Some(ImageType::Light);
            i.id = Some(Arc::from("frame"));
            i.uuid = Some(Arc::from("123e4567-e89b-42d3-a456-426614174000"));
            i.cfa = Some(Cfa::new("RGGB", 2, 2));
            i.resolution = Some(Resolution::new(2.0, 2.0, ResolutionUnit::Centimetre));
            i.display_function = Some(DisplayFunction::default());
        })
    };
    let mut plans = Vec::new();
    for format in [Format::Fits, Format::Xisf] {
        if !built(format) {
            plans.push(WriteOptions::new(format).plan(&one_image()));
        }
    }
    if cfg!(feature = "fits") {
        let fits = WriteOptions::new(Format::Fits)
            .with_compression(Compression::new(Codec::Zlib))
            .with_checksum(Checksum::Sha1)
            .with_byte_order(ByteOrder::Big)
            .with_location(BlockLocation::EmbeddedBase64)
            .with_block_alignment(8)
            .with_max_inline_block_bytes(16)
            .with_fits_checksum(true);
        plans.push(every_field(fits).plan(&one_image()));
    }
    if cfg!(feature = "xisf") {
        let xisf = WriteOptions::new(Format::Xisf)
            .with_fits_layout(FitsLayout::Extensions)
            .with_fits_string_padding(FitsStringPadding::Natural)
            .with_fits_checksum(true)
            .with_compression(Compression::new(Codec::Zstd))
            .with_checksum(Checksum::Sha1)
            .with_creator_application("")
            .with_creator_os("")
            .with_creation_time(SystemTime::UNIX_EPOCH + Duration::from_secs(300_000_000_000));
        plans.push(every_field(xisf).plan(&one_image()));
        // Block text past the header cap, embedded and inline: step 5.4.
        let embedded = ImageSpec::new(2000, 2000, 1, SampleFormat::U16).expect("sizes");
        let embedded = Document::from(embedded);
        plans.push(
            WriteOptions::new(Format::Xisf)
                .with_location(BlockLocation::EmbeddedBase64)
                .plan(&embedded),
        );
        let mut inline = image();
        inline
            .properties_mut()
            .extend(common::generate::bulk().into_iter().take(200));
        plans.push(
            WriteOptions::new(Format::Xisf)
                .with_max_inline_block_bytes(65_535)
                .plan(&Document::from(inline)),
        );
    }
    let carried: Vec<Subject> = plans
        .iter()
        .flat_map(|plan| plan.report().findings().iter().map(|f| f.subject()))
        .collect();
    for name in ATTRIBUTES {
        if built(Format::Fits) || built(Format::Xisf) {
            assert!(
                carried.contains(&Subject::Attribute(name)),
                "no finding carries Attribute({name:?})"
            );
        } else {
            eprintln!("Attribute({name:?}): no format in this build; graded in a build with one");
        }
    }
    for name in SETTINGS {
        if setting_raised_here(name) {
            assert!(
                carried.contains(&Subject::Setting(name)),
                "no finding carries Setting({name:?})"
            );
        } else {
            eprintln!("Setting({name:?}): no plan of this build raises it; graded in another lane");
        }
    }
    // And no finding carries a name outside the twenty-four.
    for subject in carried {
        match subject {
            Subject::Attribute(name) => assert!(ATTRIBUTES.contains(&name), "{name:?}"),
            Subject::Setting(name) => assert!(SETTINGS.contains(&name), "{name:?}"),
            _ => {}
        }
    }
}

// ------------------------------------------------------------------ the rows a plan can raise

/// The property test of § Testing mechanics: plans of documents and options from the seeded
/// generator of `tests/common/generate.rs`, under both conformance values, against a table of
/// every row a plan can raise in this build.
///
/// A row is what a finding's public fields tell apart: the target, whether it is about the
/// unit or an image, its effect, its cause or change, and its subject, with the field name for
/// an attribute or a setting. Texts are not an interface, so two rules that differ only in
/// their wording are one row; the tests named for each step tell them apart. Each row names
/// the steps of § Errors → Write validation order that raise it.
mod rows {
    use super::*;
    use astroframe::Cause::{
        Build, Conformance, Converter, Declined, Invalid, ReaderLimits, TargetFormat,
        ValueUnavailable, WriterOwned,
    };
    use astroframe::Change::{Added, Removed, Reordered, Replaced};
    use astroframe::Effect::{Altered, Converted, NonConforming, NotWritten, Note, Refused};
    use astroframe::Format::{Fits, Xisf};
    use astroframe::{Change, Finding, SinkKind, Supply};
    use common::generate;

    /// Whether a finding is about the unit (`image()` is `None`) or one image.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Scope {
        Unit,
        Image,
    }
    use Scope::{Image, Unit};

    /// A finding's cause, or its change for a `Converted` one.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Why {
        C(Cause),
        D(Change),
    }
    use Why::{C, D};

    /// What a finding is about.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum K {
        Samples,
        Attribute(&'static str),
        Keyword,
        Property,
        Keywords,
        Properties,
        Setting(&'static str),
        Document,
    }

    /// The builds and hosts a row is raised in. A row outside the build under test is graded
    /// by its own test, in the lane whose build raises it.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Needs {
        /// Every build: step 1a looks at the document alone.
        Any,
        /// A build that writes the target.
        Built,
        /// A build that does not write the target: step 1b.
        Unbuilt,
        /// An XISF target in a build without `checksum`: step 2b's digest.
        NoChecksum,
        /// An XISF target in a build without `libzstd`: step 2b's zstd case.
        NoLibzstd,
        /// A value only the XISF reader reports, in a build that has it: an unusable declared
        /// range, a property value the reader did not hand over.
        ReadXisf,
    }
    use Needs::{Any, Built, NoChecksum, NoLibzstd, ReadXisf, Unbuilt};

    #[derive(Debug)]
    struct Row {
        steps: &'static str,
        target: Format,
        scope: Scope,
        effect: Effect,
        why: Why,
        about: K,
        needs: Needs,
    }

    const fn row(
        steps: &'static str,
        target: Format,
        scope: Scope,
        effect: Effect,
        why: Why,
        about: K,
        needs: Needs,
    ) -> Row {
        Row {
            steps,
            target,
            scope,
            effect,
            why,
            about,
            needs,
        }
    }

    impl Row {
        fn in_this_build(&self) -> bool {
            match self.needs {
                Any => true,
                Built => built(self.target),
                Unbuilt => !built(self.target),
                NoChecksum => built(self.target) && !cfg!(feature = "checksum"),
                NoLibzstd => built(self.target) && !cfg!(feature = "libzstd"),
                ReadXisf => built(self.target) && cfg!(all(feature = "read", feature = "xisf")),
            }
        }

        fn is(&self, target: Format, f: &Finding) -> bool {
            let scope = if f.image().is_some() { Image } else { Unit };
            let why = match (f.cause(), f.change()) {
                (Some(cause), None) => Some(C(cause)),
                (None, Some(change)) => Some(D(change)),
                _ => None,
            };
            let about = match (f.subject(), self.about) {
                (Subject::Attribute(name), K::Attribute(want))
                | (Subject::Setting(name), K::Setting(want)) => name == want,
                (Subject::Samples, K::Samples)
                | (Subject::Keyword(_), K::Keyword)
                | (Subject::Property(_), K::Property)
                | (Subject::Keywords, K::Keywords)
                | (Subject::Properties, K::Properties)
                | (Subject::Document, K::Document) => true,
                _ => false,
            };
            self.target == target
                && self.scope == scope
                && self.effect == f.effect()
                && Some(self.why) == why
                && about
        }
    }

    /// Every row a plan can raise, in the order of the target, the scope, the effect, the cause
    /// or change and the subject.
    const ROWS: &[Row] = &[
        row(
            "5.5",
            Fits,
            Image,
            Altered,
            C(TargetFormat),
            K::Keyword,
            Built,
        ),
        row(
            "5.5",
            Fits,
            Image,
            Altered,
            C(WriterOwned),
            K::Keyword,
            Built,
        ),
        row("3a", Fits, Image, Converted, D(Added), K::Property, Built),
        row(
            "3a 3b",
            Fits,
            Image,
            Converted,
            D(Removed),
            K::Keyword,
            Built,
        ),
        row("3a", Fits, Image, Converted, D(Removed), K::Property, Built),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Reordered),
            K::Keywords,
            Built,
        ),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Reordered),
            K::Properties,
            Built,
        ),
        row(
            "3a 3b",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("bounds"),
            Built,
        ),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("cfa"),
            Built,
        ),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("color_space"),
            Built,
        ),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("display_function"),
            Built,
        ),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("id"),
            Built,
        ),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("image_type"),
            Built,
        ),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("offset"),
            Built,
        ),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("orientation"),
            Built,
        ),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("pixel_storage"),
            Built,
        ),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("resolution"),
            Built,
        ),
        row(
            "3a",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("uuid"),
            Built,
        ),
        row(
            "3a 3b",
            Fits,
            Image,
            Converted,
            D(Replaced),
            K::Keyword,
            Built,
        ),
        row("3b", Fits, Image, Converted, D(Replaced), K::Samples, Built),
        row(
            "5.5",
            Fits,
            Image,
            NonConforming,
            C(Conformance),
            K::Keyword,
            Built,
        ),
        row(
            "5.2",
            Fits,
            Image,
            Note,
            C(TargetFormat),
            K::Attribute("bounds"),
            Built,
        ),
        row("5.5", Fits, Image, Note, C(TargetFormat), K::Keyword, Built),
        row("5.5", Fits, Image, Note, C(WriterOwned), K::Keyword, Built),
        row(
            "5.5",
            Fits,
            Image,
            NotWritten,
            C(Conformance),
            K::Keyword,
            Built,
        ),
        row(
            "5.2",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Attribute("bounds"),
            Built,
        ),
        row(
            "5.3",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Attribute("cfa"),
            Built,
        ),
        row(
            "5.3",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Attribute("color_space"),
            Built,
        ),
        row(
            "5.3",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Attribute("display_function"),
            Built,
        ),
        row(
            "4c 5.3",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Attribute("id"),
            Built,
        ),
        row(
            "5.3",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Attribute("image_type"),
            Built,
        ),
        row(
            "5.3",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Attribute("offset"),
            Built,
        ),
        row(
            "5.3",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Attribute("orientation"),
            Built,
        ),
        row(
            "5.3",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Attribute("pixel_storage"),
            Built,
        ),
        row(
            "5.3",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Attribute("resolution"),
            Built,
        ),
        row(
            "5.3",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Attribute("uuid"),
            Built,
        ),
        row(
            "5.5",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Keyword,
            Built,
        ),
        row(
            "5.6",
            Fits,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Property,
            Built,
        ),
        row(
            "5.2",
            Fits,
            Image,
            NotWritten,
            C(ValueUnavailable),
            K::Attribute("bounds"),
            ReadXisf,
        ),
        row(
            "5.5",
            Fits,
            Image,
            NotWritten,
            C(WriterOwned),
            K::Keyword,
            Built,
        ),
        row("3b", Fits, Image, Refused, C(Converter), K::Samples, Built),
        row("3b", Fits, Image, Refused, C(Declined), K::Samples, Built),
        row("5.1", Fits, Image, Refused, C(Invalid), K::Samples, Built),
        row(
            "5.1",
            Fits,
            Image,
            Refused,
            C(TargetFormat),
            K::Samples,
            Built,
        ),
        row(
            "4a",
            Fits,
            Unit,
            Altered,
            C(TargetFormat),
            K::Keyword,
            Built,
        ),
        row("4a", Fits, Unit, Altered, C(WriterOwned), K::Keyword, Built),
        row("3a", Fits, Unit, Converted, D(Added), K::Keyword, Built),
        row("3a", Fits, Unit, Converted, D(Added), K::Property, Built),
        row("3a", Fits, Unit, Converted, D(Removed), K::Keyword, Built),
        row("3a", Fits, Unit, Converted, D(Removed), K::Property, Built),
        row(
            "3a",
            Fits,
            Unit,
            Converted,
            D(Reordered),
            K::Keywords,
            Built,
        ),
        row(
            "3a",
            Fits,
            Unit,
            Converted,
            D(Reordered),
            K::Properties,
            Built,
        ),
        row(
            "4a",
            Fits,
            Unit,
            NonConforming,
            C(Conformance),
            K::Keyword,
            Built,
        ),
        row("6c", Fits, Unit, Note, C(ReaderLimits), K::Document, Built),
        row("4a", Fits, Unit, Note, C(TargetFormat), K::Document, Built),
        row("4a", Fits, Unit, Note, C(TargetFormat), K::Keyword, Built),
        row("4a", Fits, Unit, Note, C(WriterOwned), K::Document, Built),
        row("4a", Fits, Unit, Note, C(WriterOwned), K::Keyword, Built),
        row("4b", Fits, Unit, Note, C(WriterOwned), K::Property, Built),
        row(
            "4a",
            Fits,
            Unit,
            Note,
            C(WriterOwned),
            K::Setting("fits_checksum"),
            Built,
        ),
        row(
            "4a",
            Fits,
            Unit,
            NotWritten,
            C(Conformance),
            K::Keyword,
            Built,
        ),
        row(
            "4a",
            Fits,
            Unit,
            NotWritten,
            C(TargetFormat),
            K::Keyword,
            Built,
        ),
        row(
            "4b",
            Fits,
            Unit,
            NotWritten,
            C(TargetFormat),
            K::Property,
            Built,
        ),
        row(
            "4a",
            Fits,
            Unit,
            NotWritten,
            C(WriterOwned),
            K::Keyword,
            Built,
        ),
        row(
            "1b",
            Fits,
            Unit,
            Refused,
            C(Build),
            K::Setting("format"),
            Unbuilt,
        ),
        row("3a", Fits, Unit, Refused, C(Converter), K::Document, Built),
        row("1a", Fits, Unit, Refused, C(Invalid), K::Document, Any),
        row(
            "2a",
            Fits,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("block_alignment"),
            Built,
        ),
        row(
            "2a",
            Fits,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("byte_order"),
            Built,
        ),
        row(
            "2a",
            Fits,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("checksum"),
            Built,
        ),
        row(
            "2a",
            Fits,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("compression"),
            Built,
        ),
        row(
            "2a",
            Fits,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("location"),
            Built,
        ),
        row(
            "2a",
            Fits,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("max_inline_block_bytes"),
            Built,
        ),
        row(
            "6a",
            Fits,
            Unit,
            Refused,
            C(TargetFormat),
            K::Document,
            Built,
        ),
        row(
            "5.5",
            Xisf,
            Image,
            Altered,
            C(TargetFormat),
            K::Keyword,
            Built,
        ),
        row("3a", Xisf, Image, Converted, D(Added), K::Property, Built),
        row(
            "3a 3b",
            Xisf,
            Image,
            Converted,
            D(Removed),
            K::Keyword,
            Built,
        ),
        row("3a", Xisf, Image, Converted, D(Removed), K::Property, Built),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Reordered),
            K::Keywords,
            Built,
        ),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Reordered),
            K::Properties,
            Built,
        ),
        row(
            "3a 3b",
            Xisf,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("bounds"),
            Built,
        ),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("cfa"),
            Built,
        ),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("color_space"),
            Built,
        ),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("display_function"),
            Built,
        ),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("id"),
            Built,
        ),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("image_type"),
            Built,
        ),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("offset"),
            Built,
        ),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("orientation"),
            Built,
        ),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("pixel_storage"),
            Built,
        ),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("resolution"),
            Built,
        ),
        row(
            "3a",
            Xisf,
            Image,
            Converted,
            D(Replaced),
            K::Attribute("uuid"),
            Built,
        ),
        row("3b", Xisf, Image, Converted, D(Replaced), K::Samples, Built),
        row(
            "5.2",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Attribute("bounds"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Attribute("cfa"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Attribute("color_space"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Attribute("display_function"),
            Built,
        ),
        row(
            "4c 5.3",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Attribute("id"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Attribute("image_type"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Attribute("offset"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Attribute("orientation"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Attribute("resolution"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Attribute("uuid"),
            Built,
        ),
        row(
            "5.5",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Keyword,
            Built,
        ),
        row(
            "5.6",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Properties,
            Built,
        ),
        row(
            "5.6",
            Xisf,
            Image,
            NonConforming,
            C(Conformance),
            K::Property,
            Built,
        ),
        row(
            "5.6 6c",
            Xisf,
            Image,
            Note,
            C(ReaderLimits),
            K::Property,
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Note,
            C(TargetFormat),
            K::Attribute("color_space"),
            Built,
        ),
        row("5.5", Xisf, Image, Note, C(WriterOwned), K::Keyword, Built),
        row(
            "5.4",
            Xisf,
            Image,
            Note,
            C(WriterOwned),
            K::Setting("compression"),
            Built,
        ),
        row(
            "5.5",
            Xisf,
            Image,
            NotWritten,
            C(Conformance),
            K::Keyword,
            Built,
        ),
        row(
            "5.6",
            Xisf,
            Image,
            NotWritten,
            C(Conformance),
            K::Properties,
            Built,
        ),
        row(
            "5.6",
            Xisf,
            Image,
            NotWritten,
            C(Conformance),
            K::Property,
            Built,
        ),
        row(
            "5.6",
            Xisf,
            Image,
            NotWritten,
            C(Invalid),
            K::Property,
            Built,
        ),
        row(
            "5.5",
            Xisf,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Keyword,
            Built,
        ),
        row(
            "5.6",
            Xisf,
            Image,
            NotWritten,
            C(TargetFormat),
            K::Property,
            Built,
        ),
        row(
            "5.2",
            Xisf,
            Image,
            NotWritten,
            C(ValueUnavailable),
            K::Attribute("bounds"),
            ReadXisf,
        ),
        row(
            "5.6",
            Xisf,
            Image,
            NotWritten,
            C(ValueUnavailable),
            K::Property,
            ReadXisf,
        ),
        row(
            "5.5",
            Xisf,
            Image,
            NotWritten,
            C(WriterOwned),
            K::Keyword,
            Built,
        ),
        row(
            "5.2",
            Xisf,
            Image,
            Refused,
            C(Conformance),
            K::Attribute("bounds"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(Conformance),
            K::Attribute("cfa"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(Conformance),
            K::Attribute("color_space"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(Conformance),
            K::Attribute("display_function"),
            Built,
        ),
        row(
            "4c 5.3",
            Xisf,
            Image,
            Refused,
            C(Conformance),
            K::Attribute("id"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(Conformance),
            K::Attribute("image_type"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(Conformance),
            K::Attribute("offset"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(Conformance),
            K::Attribute("orientation"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(Conformance),
            K::Attribute("resolution"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(Conformance),
            K::Attribute("uuid"),
            Built,
        ),
        row("3b", Xisf, Image, Refused, C(Converter), K::Samples, Built),
        row("3b", Xisf, Image, Refused, C(Declined), K::Samples, Built),
        row("5.1", Xisf, Image, Refused, C(Invalid), K::Samples, Built),
        row(
            "5.4",
            Xisf,
            Image,
            Refused,
            C(ReaderLimits),
            K::Setting("compression"),
            Built,
        ),
        row(
            "5.4",
            Xisf,
            Image,
            Refused,
            C(ReaderLimits),
            K::Setting("location"),
            Built,
        ),
        row(
            "5.4",
            Xisf,
            Image,
            Refused,
            C(ReaderLimits),
            K::Setting("max_inline_block_bytes"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(TargetFormat),
            K::Attribute("cfa"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(TargetFormat),
            K::Attribute("color_space"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(TargetFormat),
            K::Attribute("display_function"),
            Built,
        ),
        row(
            "4c 5.3",
            Xisf,
            Image,
            Refused,
            C(TargetFormat),
            K::Attribute("id"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(TargetFormat),
            K::Attribute("image_type"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(TargetFormat),
            K::Attribute("offset"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(TargetFormat),
            K::Attribute("orientation"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(TargetFormat),
            K::Attribute("resolution"),
            Built,
        ),
        row(
            "5.3",
            Xisf,
            Image,
            Refused,
            C(TargetFormat),
            K::Attribute("uuid"),
            Built,
        ),
        row(
            "5.1",
            Xisf,
            Image,
            Refused,
            C(TargetFormat),
            K::Samples,
            Built,
        ),
        row(
            "4a",
            Xisf,
            Unit,
            Altered,
            C(TargetFormat),
            K::Keyword,
            Built,
        ),
        row("3a", Xisf, Unit, Converted, D(Added), K::Keyword, Built),
        row("3a", Xisf, Unit, Converted, D(Added), K::Property, Built),
        row("3a", Xisf, Unit, Converted, D(Removed), K::Keyword, Built),
        row("3a", Xisf, Unit, Converted, D(Removed), K::Property, Built),
        row(
            "3a",
            Xisf,
            Unit,
            Converted,
            D(Reordered),
            K::Keywords,
            Built,
        ),
        row(
            "3a",
            Xisf,
            Unit,
            Converted,
            D(Reordered),
            K::Properties,
            Built,
        ),
        row(
            "4a",
            Xisf,
            Unit,
            NonConforming,
            C(Conformance),
            K::Keyword,
            Built,
        ),
        row(
            "4b",
            Xisf,
            Unit,
            NonConforming,
            C(Conformance),
            K::Property,
            Built,
        ),
        row("6c", Xisf, Unit, Note, C(ReaderLimits), K::Document, Built),
        row(
            "4b 6c",
            Xisf,
            Unit,
            Note,
            C(ReaderLimits),
            K::Property,
            Built,
        ),
        row("4a", Xisf, Unit, Note, C(TargetFormat), K::Document, Built),
        row("4a", Xisf, Unit, Note, C(WriterOwned), K::Document, Built),
        row("4a", Xisf, Unit, Note, C(WriterOwned), K::Keyword, Built),
        row("4b", Xisf, Unit, Note, C(WriterOwned), K::Property, Built),
        row(
            "4a",
            Xisf,
            Unit,
            NotWritten,
            C(Conformance),
            K::Keyword,
            Built,
        ),
        row(
            "4b",
            Xisf,
            Unit,
            NotWritten,
            C(Conformance),
            K::Property,
            Built,
        ),
        row("4b", Xisf, Unit, NotWritten, C(Invalid), K::Property, Built),
        row(
            "4a",
            Xisf,
            Unit,
            NotWritten,
            C(TargetFormat),
            K::Keyword,
            Built,
        ),
        row(
            "4b",
            Xisf,
            Unit,
            NotWritten,
            C(TargetFormat),
            K::Property,
            Built,
        ),
        row(
            "4a",
            Xisf,
            Unit,
            NotWritten,
            C(WriterOwned),
            K::Keyword,
            Built,
        ),
        row(
            "2b",
            Xisf,
            Unit,
            Refused,
            C(Build),
            K::Setting("checksum"),
            NoChecksum,
        ),
        row(
            "2b",
            Xisf,
            Unit,
            Refused,
            C(Build),
            K::Setting("compression"),
            NoLibzstd,
        ),
        row(
            "1b",
            Xisf,
            Unit,
            Refused,
            C(Build),
            K::Setting("format"),
            Unbuilt,
        ),
        row("3a", Xisf, Unit, Refused, C(Converter), K::Document, Built),
        row("1a", Xisf, Unit, Refused, C(Invalid), K::Document, Any),
        row(
            "2c",
            Xisf,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("compression"),
            Built,
        ),
        row(
            "2c",
            Xisf,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("creation_time"),
            Built,
        ),
        row(
            "2c",
            Xisf,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("creator_application"),
            Built,
        ),
        row(
            "2c",
            Xisf,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("creator_os"),
            Built,
        ),
        row(
            "2a",
            Xisf,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("fits_checksum"),
            Built,
        ),
        row(
            "2a",
            Xisf,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("fits_layout"),
            Built,
        ),
        row(
            "2a",
            Xisf,
            Unit,
            Refused,
            C(Invalid),
            K::Setting("fits_string_padding"),
            Built,
        ),
        row(
            "6a 6b",
            Xisf,
            Unit,
            Refused,
            C(TargetFormat),
            K::Document,
            Built,
        ),
    ];

    /// Two calls to `plan` with the same options and document give equal findings, image
    /// reports and residency, and every finding of every plan is a row of the table. Every row
    /// of the table that this build can raise occurs. A failure names the seed, and
    /// `generate::case(seed)` rebuilds its input.
    #[test]
    fn every_row_a_plan_can_raise_occurs_and_planning_is_pure() {
        let mut seen = vec![0_usize; ROWS.len()];
        for seed in 0..10_000 {
            let case = generate::case(seed);
            for conformance in [
                astroframe::Conformance::Strict,
                astroframe::Conformance::Lenient,
            ] {
                let options = case.options.clone().with_conformance(conformance);
                let first = options.plan(&case.document);
                let second = options.plan(&case.document);
                assert_eq!(first.report(), second.report(), "seed {seed}");
                for sink in [SinkKind::Seekable, SinkKind::Sequential] {
                    for supply in [Supply::Whole, Supply::Runs] {
                        assert_eq!(
                            first.residency(sink, supply),
                            second.residency(sink, supply),
                            "seed {seed} {sink:?} {supply:?}"
                        );
                    }
                }
                for f in first.report().findings() {
                    let Some(at) = ROWS.iter().position(|r| r.is(options.format, f)) else {
                        panic!("seed {seed} {conformance:?}: no row for `{f}`: {f:?}");
                    };
                    assert!(
                        ROWS[at].in_this_build(),
                        "seed {seed}: {:?} is raised in a build its table excludes",
                        ROWS[at]
                    );
                    seen[at] += 1;
                }
            }
        }
        let missing: Vec<&Row> = ROWS
            .iter()
            .zip(&seen)
            .filter(|(row, n)| row.in_this_build() && **n == 0)
            .map(|(row, _)| row)
            .collect();
        assert!(
            missing.is_empty(),
            "rows no generated plan raised: {missing:#?}"
        );
        // The rows outside this build, named so that a skip is never read as a pass.
        for row in ROWS.iter().filter(|r| !r.in_this_build()) {
            eprintln!("outside this build, graded in its own lane: {row:?}");
        }
    }

    /// The samples written for `spec`: a seeded walk of its format, finite for a float, or
    /// `None` past what a test writes. A geometry the generator draws to judge a size (gigabytes,
    /// or more than a machine holds) is planned and opened but not written.
    fn samples(spec: &ImageSpec, seed: u64) -> Option<common::roundtrip::Native> {
        use common::roundtrip::Native;
        let n = Some(spec.sample_count()).filter(|&n| n <= 1 << 20)?;
        let mut rng = generate::Rng::new(seed);
        let mut draw = || rng.next();
        let native = match spec.sample_format() {
            SampleFormat::U8 => Native::U8((0..n).map(|_| draw() as u8).collect()),
            SampleFormat::U16 => Native::U16((0..n).map(|_| draw() as u16).collect()),
            SampleFormat::U32 => Native::U32((0..n).map(|_| draw() as u32).collect()),
            SampleFormat::U64 => Native::U64((0..n).map(|_| draw()).collect()),
            SampleFormat::I16 => Native::I16((0..n).map(|_| draw() as i16).collect()),
            SampleFormat::I32 => Native::I32((0..n).map(|_| draw() as i32).collect()),
            SampleFormat::I64 => Native::I64((0..n).map(|_| draw() as i64).collect()),
            SampleFormat::F32 => {
                let value = |b: u64| ((b % 2001) as f32 / 1000.0 - 1.0).to_bits();
                Native::F32((0..n).map(|_| value(draw())).collect())
            }
            SampleFormat::F64 => {
                let value = |b: u64| ((b % 2001) as f64 / 1000.0 - 1.0).to_bits();
                Native::F64((0..n).map(|_| value(draw())).collect())
            }
            other => panic!("no sample format {other:?} in the generator"),
        };
        Some(native)
    }

    /// The bytes of every block-valued property `document` holds, a shared one once per
    /// occurrence, as a writer stores them.
    fn block_bytes(document: &Document) -> usize {
        let images = document.images().iter().flat_map(|s| s.properties());
        document
            .properties()
            .iter()
            .chain(images)
            .filter_map(|p| p.value().as_bytes())
            .map(|b| b.as_slice().len())
            .sum()
    }

    /// Criterion 27, *The query and the write agree*, over the generator's documents and
    /// options under both settings: every row of its table on every case (`tests/common/agree.rs`
    /// grades purity, the verdict on both sink kinds, the round trip, completeness,
    /// truthfulness, the converters and the list afterwards). A case whose samples are past
    /// what a test writes is planned twice and opened on both sinks; its rows that read a
    /// written unit are graded on every other case. A failure names the seed.
    #[cfg(feature = "read")]
    #[test]
    fn the_query_and_the_write_agree_over_generated_cases() {
        use std::time::{Duration, SystemTime};
        let mut written = 0;
        for seed in 0..10_000 {
            let case = generate::case(seed);
            for conformance in [
                astroframe::Conformance::Strict,
                astroframe::Conformance::Lenient,
            ] {
                let what = format!("seed {seed} {conformance:?}");
                let mut options = case.options.clone().with_conformance(conformance);
                if options.creation_time.is_none() {
                    options = options
                        .with_creation_time(SystemTime::UNIX_EPOCH + Duration::from_secs(1 << 30));
                }
                let images = case.document.images().iter().enumerate();
                let samples: Option<Vec<_>> = images
                    .map(|(i, spec)| samples(spec, seed ^ (i as u64) << 32))
                    .collect();
                let samples = samples.filter(|_| block_bytes(&case.document) <= 1 << 24);
                match samples {
                    Some(samples) => {
                        common::agree::assert_query_and_write_agree(
                            &options,
                            &case.document,
                            &samples,
                            &what,
                        );
                        written += 1;
                    }
                    None => {
                        let first = options.plan(&case.document);
                        let second = options.plan(&case.document);
                        assert_eq!(first.report(), second.report(), "{what}");
                        if !first.is_refused() {
                            drop(first.sequential(Vec::new()).expect(&what));
                            drop(
                                second
                                    .seekable(std::io::Cursor::new(Vec::new()))
                                    .expect(&what),
                            );
                        }
                    }
                }
            }
        }
        assert!(written > 18_000, "{written} cases written");
    }

    /// Criterion 27's first row, *Pure, and the verdict is the outcome*, in a build without a
    /// reader, over the generator's documents and options under both settings: two plans have
    /// equal reports and residencies; a plan not refused builds a writer on both sink kinds,
    /// which take the planned samples and finish; a refused plan fails every opener with the
    /// class of its first refusal, and `create` leaves no file. A case whose samples are past
    /// what a test writes is opened on both sinks and not written. With `read` the same row is
    /// graded, with the reread, by `the_query_and_the_write_agree_over_generated_cases`. A
    /// failure names the seed.
    #[cfg(not(feature = "read"))]
    #[test]
    fn the_verdict_is_the_outcome_over_generated_cases_without_a_reader() {
        use std::time::{Duration, SystemTime};
        /// The class § Errors → The class of a refused plan gives a refusal with `cause`: a
        /// value a reader can report, or this build, is a skip; a cap is `LimitExceeded`; what
        /// only the caller's code states is the caller's to fix.
        fn class_of(cause: Cause) -> &'static str {
            match cause {
                TargetFormat | Conformance | Build | Declined => "Unsupported",
                ReaderLimits => "LimitExceeded",
                Invalid | Converter => "InvalidRequest",
                other => panic!("{other:?} never refuses"),
            }
        }
        let path = std::env::temp_dir().join(format!(
            "astroframe-generated-refusal-{}.out",
            std::process::id()
        ));
        let (mut written, mut classes) = (0, std::collections::BTreeSet::new());
        for seed in 0..10_000 {
            let case = generate::case(seed);
            for conformance in [
                astroframe::Conformance::Strict,
                astroframe::Conformance::Lenient,
            ] {
                let what = format!("seed {seed} {conformance:?}");
                let mut options = case.options.clone().with_conformance(conformance);
                if options.creation_time.is_none() {
                    options = options
                        .with_creation_time(SystemTime::UNIX_EPOCH + Duration::from_secs(1 << 30));
                }
                let plan = || options.plan(&case.document);
                let (first, second) = (plan(), plan());
                assert_eq!(first.report(), second.report(), "{what}");
                for sink in [SinkKind::Seekable, SinkKind::Sequential] {
                    for supply in [Supply::Whole, Supply::Runs] {
                        assert_eq!(
                            first.residency(sink, supply),
                            second.residency(sink, supply),
                            "{what} {sink:?} {supply:?}"
                        );
                    }
                }
                if first.is_refused() {
                    let cause = first
                        .report()
                        .findings()
                        .iter()
                        .find(|f| f.effect() == Refused)
                        .and_then(Finding::cause)
                        .unwrap_or_else(|| panic!("{what}: refused with no refusal"));
                    let want = class_of(cause);
                    let errors = [
                        first.sequential(Vec::new()).err(),
                        second.seekable(std::io::Cursor::new(Vec::new())).err(),
                        plan().create(&path).err(),
                    ];
                    for error in errors {
                        let error = error.unwrap_or_else(|| panic!("{what}: a refused plan opens"));
                        assert_eq!(kind(&error), want, "{what}: {error}");
                    }
                    assert!(!path.exists(), "{what}: a refused plan created a file");
                    classes.insert(want);
                    continue;
                }
                let images = case.document.images().iter().enumerate();
                let samples: Option<Vec<_>> = images
                    .map(|(i, spec)| samples(spec, seed ^ (i as u64) << 32))
                    .collect();
                let samples = samples.filter(|_| block_bytes(&case.document) <= 1 << 24);
                let sequential = first.sequential(Vec::new()).expect(&what);
                let seekable = second
                    .seekable(std::io::Cursor::new(Vec::new()))
                    .expect(&what);
                let Some(samples) = samples else {
                    continue;
                };
                fn feed<W: std::io::Write>(
                    mut writer: astroframe::Writer<W>,
                    samples: &[common::roundtrip::Native],
                    what: &str,
                ) {
                    for (i, image) in samples.iter().enumerate() {
                        writer
                            .write_image(image.to_samples().as_slice())
                            .unwrap_or_else(|e| panic!("{what}: image {i} is refused: {e}"));
                    }
                    writer
                        .finish()
                        .unwrap_or_else(|e| panic!("{what}: finish fails: {e}"));
                }
                feed(sequential, &samples, &format!("{what} sequential"));
                feed(seekable, &samples, &format!("{what} seekable"));
                written += 1;
            }
        }
        // Both branches ran. With both formats and `checksum`, the `build` lane's no-read run,
        // about a tenth of the cases are written and the refusals reach each class; a build
        // short of a format or a digest refuses more of them for the build.
        if cfg!(all(
            feature = "fits",
            feature = "xisf",
            feature = "checksum"
        )) {
            assert!(written > 1_000, "{written} cases written");
            assert_eq!(
                classes.into_iter().collect::<Vec<_>>(),
                ["InvalidRequest", "LimitExceeded", "Unsupported"]
            );
        } else {
            assert!(
                written > 0 || !cfg!(any(feature = "fits", feature = "xisf")),
                "no case written"
            );
            assert!(classes.contains("Unsupported"), "{classes:?}");
        }
    }

    /// § Errors → Write validation order: the `Invalid` refusals are steps 1a, 2a, 2c and the
    /// scaling case of 5.1, and the table holds no other row that refuses with that cause.
    #[test]
    fn only_steps_1a_2a_2c_and_5_1_refuse_as_invalid() {
        for row in ROWS {
            if row.effect == Refused && row.why == C(Invalid) {
                assert!(["1a", "2a", "2c", "5.1"].contains(&row.steps), "{row:?}");
            }
        }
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

    /// Every HDU of such a file pushed in order: the primary's list is left out.
    pub(super) fn array_primary(extensions: usize) -> Document {
        let mut document = Document::new();
        for header in &array_primary_over(extensions) {
            document.push_header(header).expect("one source");
        }
        document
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

    /// The one HDU of a one-HDU file holds the array, so no list is left out, and the plan
    /// carries no such note.
    #[test]
    fn step_4a_notes_nothing_for_a_one_hdu_file() {
        let document = array_primary(0);
        assert_eq!(document.images().len(), 1);
        for target in targets() {
            let plan = WriteOptions::new(target).plan(&document);
            assert!(notes(&plan).is_empty(), "{target:?}: {}", plan.report());
        }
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

// ------------------------------------------------------------------ station 1

/// Station 1, the description: each call refuses with `InvalidRequest` before anything is
/// stored, and no description exists afterwards.
mod station_1 {
    use super::*;
    use astroframe::SampleRange;

    /// `ImageSpec::new`: a zero axis, then a sample count past `usize`, then a byte count past
    /// `u64`, in that order, in `u64`.
    #[test]
    fn station_1_image_spec_new() {
        for (w, h, c) in [(0, 1, 1), (1, 0, 1), (1, 1, 0)] {
            let error = ImageSpec::new(w, h, c, SampleFormat::U8).expect_err("a zero axis");
            assert_eq!(kind(&error), "InvalidRequest");
        }
        // 2^96 samples: past `u64`, so past `usize` on every target. A zero axis is still
        // named first.
        let count = ImageSpec::new(u32::MAX, u32::MAX, u32::MAX, SampleFormat::U8);
        assert_eq!(kind(&count.expect_err("the count")), "InvalidRequest");
        let zero_first = ImageSpec::new(0, u32::MAX, u32::MAX, SampleFormat::U8);
        assert!(
            zero_first
                .expect_err("a zero axis")
                .to_string()
                .contains("width is 0")
        );
        // 2^64 - 1 samples fit `u64`; at two bytes each the byte count does not.
        let bytes = ImageSpec::new(u32::MAX, 6_700_417, 641, SampleFormat::U16);
        assert_eq!(kind(&bytes.expect_err("the bytes")), "InvalidRequest");
        // On a 32-bit target the `usize` check binds at 2^32 samples.
        let at_2_32 = ImageSpec::new(1 << 16, 1 << 16, 1, SampleFormat::U8);
        assert_eq!(at_2_32.is_ok(), usize::BITS > 32);
        assert!(ImageSpec::new(1, 1, 1, SampleFormat::F64).is_ok());
    }

    /// `with_fits_scaling` refuses a non-finite value and accepts `bscale == 0`, which the
    /// reader reports; `with_sample_format` refuses a byte count past `u64` at the new width.
    #[test]
    fn station_1_with_fits_scaling_and_with_sample_format() {
        for (bscale, bzero) in [
            (f64::NAN, 0.0),
            (1.0, f64::INFINITY),
            (f64::NEG_INFINITY, 1.0),
        ] {
            let error = image()
                .with_fits_scaling(bscale, bzero)
                .expect_err("non-finite");
            assert_eq!(kind(&error), "InvalidRequest");
        }
        assert!(image().with_fits_scaling(0.0, 5.0).is_ok());
        let wide = ImageSpec::new(u32::MAX, 6_700_417, 641, SampleFormat::U8).expect("sizes");
        let error = wide
            .with_sample_format(SampleFormat::U16)
            .expect_err("the bytes");
        assert_eq!(kind(&error), "InvalidRequest");
        assert!(image().with_sample_format(SampleFormat::F64).is_ok());
    }

    /// `SampleRange::new` is the reader's rule on a range: no range exists to assign.
    #[test]
    fn station_1_sample_range_new() {
        for (lo, hi) in [
            (1.0, 0.0),
            (5.0, 5.0),
            (f64::NAN, 1.0),
            (0.0, f64::INFINITY),
        ] {
            assert!(SampleRange::new(lo, hi).is_none(), "{lo} {hi}");
        }
        assert!(SampleRange::new(0.0, 1.0).is_some());
    }

    /// The header constructors: a declined position raises its own class, and `push_header`
    /// of another source's document scope is `InvalidRequest`, the document unchanged.
    #[cfg(all(feature = "read", feature = "fits"))]
    #[test]
    fn station_1_from_header_and_push_header() {
        use astroframe::{Error, Header, Reader};
        use common::{Hdu, file};
        let headers = |bytes: Vec<u8>| -> Vec<Header> {
            let mut reader = Reader::seekable(std::io::Cursor::new(bytes)).expect("a source");
            let mut out = Vec::new();
            while reader.next_image().expect("advances") {
                out.push(reader.current_header().expect("a header"));
            }
            out
        };
        // Four axes: a geometry the reader declines, `Unsupported`.
        let declined = headers(file(&[Hdu::primary()
            .card("BITPIX", "8")
            .card("NAXIS", "4")
            .card("NAXIS1", "1")
            .card("NAXIS2", "1")
            .card("NAXIS3", "1")
            .card("NAXIS4", "1")
            .data_u8(&[0])]));
        let want = Error::from(declined[0].decline_reason().expect("declined"));
        let got = ImageSpec::from_header(&declined[0]).expect_err("declined");
        assert_eq!(kind(&got), "Unsupported");
        assert_eq!(kind(&got), kind(&want));
        assert_eq!(got.decline_class(), want.decline_class());
        assert!(Document::from_header(&declined[0]).is_err());

        let dataless = |observer: &str| {
            file(&[
                Hdu::primary()
                    .card("BITPIX", "8")
                    .card("NAXIS", "0")
                    .card("EXTEND", "T")
                    .card("OBSERVER", &format!("'{observer}'")),
                Hdu::extension("IMAGE")
                    .image_2d(8, 2, 2)
                    .card("PCOUNT", "0")
                    .card("GCOUNT", "1")
                    .data(vec![1; 4]),
            ])
        };
        let mut document = Document::new();
        for header in headers(dataless("A")) {
            document.push_header(&header).expect("one source");
        }
        let before = format!("{document:?}");
        let error = document
            .push_header(&headers(dataless("B"))[0])
            .expect_err("another source's scope");
        assert_eq!(kind(&error), "InvalidRequest");
        assert_eq!(format!("{document:?}"), before);
    }
}

// ------------------------------------------------------------------ station 2, per step

/// A target this build writes.
#[cfg(any(feature = "fits", feature = "xisf"))]
fn written() -> Option<Format> {
    [Format::Fits, Format::Xisf].into_iter().find(|f| built(*f))
}

#[cfg(any(feature = "fits", feature = "xisf"))]
/// The findings that are not the notes of the `Metadata` properties an XISF writer generates,
/// which every XISF plan carries.
fn own(plan: &WritePlan) -> Vec<(Effect, Option<Cause>, String)> {
    shape(plan)
        .into_iter()
        .zip(plan.report().findings())
        .filter(|(_, f)| !f.detail().starts_with("the writer generates"))
        .map(|(shape, _)| shape)
        .collect()
}

#[cfg(any(feature = "fits", feature = "xisf"))]
fn on(subject: Subject<'_>) -> String {
    format!("{subject:?}")
}

/// The findings of station 2 whose step this build reaches on either target: steps 3a and 3b,
/// and the class of what each raises.
#[cfg(any(feature = "fits", feature = "xisf"))]
mod either_target {
    use super::*;
    use astroframe::{Conversion, Keyword, SampleConverter, SampleRange};

    fn options() -> WriteOptions {
        WriteOptions::new(written().expect("a format"))
    }

    /// Step 3a: each metadata converter's change is recorded under its name, `Converted`; one
    /// that changes the image count is `Refused`, `Converter`, on the document.
    #[test]
    fn step_3a_metadata_converters() {
        let plan = options()
            .with_metadata_converter("tag", |d, _| {
                d.images_mut()[0]
                    .keywords_mut()
                    .push(Keyword::string("ORIGIN", "a pipeline").with_comment("by"))
            })
            .plan(&one_image());
        assert_eq!(
            own(&plan),
            [(
                Effect::Converted,
                None,
                on(Subject::Keyword(
                    &Keyword::string("ORIGIN", "a pipeline").with_comment("by")
                ))
            )],
        );
        assert_eq!(plan.report().findings()[0].converter(), Some("tag"));
        assert!(plan.is_lossless() && !plan.is_verbatim());
        let grow = options()
            .with_metadata_converter("grow", |d, _| d.push(image()))
            .plan(&one_image());
        assert_eq!(
            own(&grow),
            [refused(Cause::Converter, on(Subject::Document))]
        );
        assert_eq!(class(grow), "InvalidRequest");
    }

    /// Step 3b: a sample converter's answer. A `decline` is `Refused`, `Declined`, a skip; a
    /// `map` of another input type is `Refused`, `Converter`, the caller's bug; a conversion is
    /// recorded as the change of the samples, of `bounds`, then of each `BITPIX`, `BSCALE`,
    /// `BZERO` and `BLANK` copy it edits.
    #[test]
    fn step_3b_a_sample_converters_answer() {
        let declined = options()
            .with_sample_converter(SampleConverter::new("no", |_, _| Conversion::decline("no")))
            .plan(&one_image());
        assert_eq!(
            own(&declined),
            [refused(Cause::Declined, on(Subject::Samples))]
        );
        assert_eq!(class(declined), "Unsupported");

        let wrong = options()
            .with_sample_converter(SampleConverter::new("u8", |_, _| {
                Conversion::map(|v: u8| v)
            }))
            .plan(&one_image());
        assert_eq!(
            own(&wrong),
            [refused(Cause::Converter, on(Subject::Samples))]
        );
        assert_eq!(class(wrong), "InvalidRequest");

        let mut described = image();
        described.bounds = SampleRange::new(0.0, 65_535.0);
        let blank = Keyword::literal("BLANK", "0");
        described.keywords_mut().push(blank.clone());
        let converted = options()
            .with_sample_converter(SampleConverter::new("float", |_, _| {
                Conversion::map(|v: u16| f32::from(v) / 65_535.0)
                    .with_bounds(SampleRange::new(0.0, 1.0).expect("a range"))
            }))
            .plan(&Document::from(described));
        let changes: Vec<_> = converted
            .report()
            .findings()
            .iter()
            .filter(|f| f.effect() == Effect::Converted)
            .map(|f| (f.subject() == Subject::Samples, f.change(), f.converter()))
            .collect();
        assert_eq!(
            changes,
            [
                (true, Some(astroframe::Change::Replaced), Some("float")),
                (false, Some(astroframe::Change::Replaced), Some("float")),
                (false, Some(astroframe::Change::Removed), Some("float")),
            ]
        );
        assert!(
            !converted.is_refused() && !converted.samples_lossless(),
            "{}",
            converted.report()
        );
    }

    /// Step 6c: output past `options.limits`, one `Note`, `ReaderLimits`, on the document per
    /// cap; none refuses.
    #[test]
    fn step_6c_output_past_the_limits() {
        let mut limits = astroframe::Limits::default();
        limits.total_samples = 1;
        let plan = options().with_limits(limits).plan(&one_image());
        assert_eq!(
            own(&plan),
            [(
                Effect::Note,
                Some(Cause::ReaderLimits),
                on(Subject::Document)
            )]
        );
        assert!(plan.is_lossless());
    }

    /// Step 5.1, the case no file reaches: `U16`, `U32` or `U64` samples beside a scaling
    /// other than (1, 0) are the caller's contradiction, `Invalid`, on either target.
    #[test]
    fn step_5_1_an_unsigned_type_beside_a_scaling() {
        for format in [SampleFormat::U16, SampleFormat::U32, SampleFormat::U64] {
            let scaled = ImageSpec::new(2, 2, 1, format)
                .expect("sizes")
                .with_fits_scaling(2.0, 0.0)
                .expect("finite");
            let plan = options().plan(&Document::from(scaled));
            assert_eq!(own(&plan), [refused(Cause::Invalid, on(Subject::Samples))]);
            assert_eq!(class(plan), "InvalidRequest");
        }
    }

    /// Two faults: a metadata converter that changes the image count, and a sample converter
    /// that declines. Step 3a is first, so the class is `InvalidRequest`, and both findings
    /// stand.
    #[test]
    fn step_3a_comes_before_steps_3b_to_6() {
        let plan = options()
            .with_metadata_converter("grow", |d, _| d.push(image()))
            .with_sample_converter(SampleConverter::new("no", |_, _| Conversion::decline("no")))
            .plan(&one_image());
        assert_eq!(
            own(&plan),
            [
                refused(Cause::Converter, on(Subject::Document)),
                refused(Cause::Declined, on(Subject::Samples)),
            ]
        );
        assert_eq!(class(plan), "InvalidRequest");
    }
}

/// Station 2 on a FITS target: the steps a FITS plan alone raises, and the order of all of
/// them.
#[cfg(feature = "fits")]
mod fits_steps {
    use super::*;
    use astroframe::{
        ByteOrder, ColorSpace, Conversion, FitsLayout, Keyword, Limits, Orientation, Property,
        PropertyType, SampleConverter, SampleRange,
    };

    fn fits() -> WriteOptions {
        WriteOptions::new(Format::Fits)
    }

    fn property() -> Property {
        Property::new("Own:Note", PropertyType::String, "x")
    }

    /// A keyword the FITS rules leave out under `Strict`: a lower-case exponent.
    fn lower_exponent() -> Keyword {
        Keyword::literal("FOO", "1.0e-5")
    }

    /// Step 4b: a document property has no FITS home: `NotWritten`, `TargetFormat`, once.
    #[test]
    fn step_4b_a_document_property() {
        let mut document = one_image();
        document.properties_mut().push(property());
        let plan = fits().plan(&document);
        assert_eq!(
            shape(&plan),
            [(
                Effect::NotWritten,
                Some(Cause::TargetFormat),
                on(Subject::Property(&property()))
            )]
        );
        assert_eq!(plan.report().findings()[0].image(), None);
    }

    /// Step 5.2 going to FITS: a stated range has no home, `NotWritten`, `TargetFormat`.
    #[test]
    fn step_5_2_a_stated_range() {
        let mut spec = image();
        spec.bounds = SampleRange::new(0.0, 1.0);
        let plan = fits().plan(&Document::from(spec));
        assert_eq!(
            shape(&plan),
            [(
                Effect::NotWritten,
                Some(Cause::TargetFormat),
                on(Subject::Attribute("bounds"))
            )]
        );
    }

    /// Step 5.3 going to FITS: another attribute has no home, `NotWritten`, `TargetFormat`.
    #[test]
    fn step_5_3_another_attribute() {
        let mut spec = image();
        spec.orientation = Some(Orientation::Flip);
        let plan = fits().plan(&Document::from(spec));
        assert_eq!(
            shape(&plan),
            [(
                Effect::NotWritten,
                Some(Cause::TargetFormat),
                on(Subject::Attribute("orientation"))
            )]
        );
    }

    /// Step 5.5: an image keyword by the rule tiers.
    #[test]
    fn step_5_5_an_image_keyword() {
        let mut spec = image();
        spec.keywords_mut().push(lower_exponent());
        let plan = fits().plan(&Document::from(spec));
        assert_eq!(
            shape(&plan),
            [(
                Effect::NotWritten,
                Some(Cause::Conformance),
                on(Subject::Keyword(&lower_exponent()))
            )]
        );
        assert_eq!(plan.report().findings()[0].image(), Some(0));
    }

    /// Step 5.6: an image property has no FITS home.
    #[test]
    fn step_5_6_an_image_property() {
        let mut spec = image();
        spec.properties_mut().push(property());
        let plan = fits().plan(&Document::from(spec));
        assert_eq!(
            shape(&plan),
            [(
                Effect::NotWritten,
                Some(Cause::TargetFormat),
                on(Subject::Property(&property()))
            )]
        );
        assert_eq!(plan.report().findings()[0].image(), Some(0));
    }

    /// A fault at every step a FITS plan raises, from 2a: 2a, 3a, 3b, 4a, 4b, 5.1 to 5.3, 5.5,
    /// 5.6, 6a and 6c. A FITS target raises no 2b, 2c, 4c, 5.4 or 6b: step 2a refuses every
    /// XISF setting, the creator statements are not judged, and FITS has no image identifier,
    /// no block setting and no XML header. `findings()` lists them all, in step order.
    #[test]
    fn every_step_in_order_on_fits() {
        let mut first = ImageSpec::new(2, 2, 1, SampleFormat::U16)
            .expect("sizes")
            .with_fits_scaling(2.0, 0.0)
            .expect("finite");
        first.bounds = SampleRange::new(0.0, 1.0);
        first.color_space = Some(ColorSpace::Rgb);
        first.keywords_mut().push(lower_exponent());
        first.properties_mut().push(property());
        let declined = ImageSpec::new(2, 2, 1, SampleFormat::I32).expect("sizes");
        let huge = ImageSpec::new(u32::MAX, 6_700_417, 641, SampleFormat::U8).expect("sizes");
        let mut document = Document::from(first);
        document.push(declined);
        document.push(huge);
        document.keywords_mut().push(lower_exponent());
        document.properties_mut().push(property());
        let mut limits = Limits::default();
        limits.images_per_source = 1;
        let options = fits()
            .with_byte_order(ByteOrder::Big)
            .with_fits_checksum(true)
            .with_limits(limits)
            .with_metadata_converter("tag", |d, _| {
                d.keywords_mut()
                    .push(Keyword::string("ORIGIN", "a pipeline"))
            })
            .with_metadata_converter("grow", |d, _| d.push(image()))
            .with_sample_converter(SampleConverter::new("no-i32", |image, _| {
                match image.sample_format() {
                    SampleFormat::I32 => Conversion::decline("no"),
                    _ => Conversion::unchanged(),
                }
            }));
        let plan = options.plan(&document);
        let got: Vec<_> = plan
            .report()
            .findings()
            .iter()
            .map(|f| (f.image(), f.effect(), f.cause(), on(f.subject())))
            .collect();
        let doc = on(Subject::Document);
        let lost = |image, cause, subject| (image, Effect::NotWritten, Some(cause), subject);
        let keyword = on(Subject::Keyword(&lower_exponent()));
        let property = on(Subject::Property(&property()));
        let origin = on(Subject::Keyword(&Keyword::string("ORIGIN", "a pipeline")));
        let want = [
            // 2a
            (
                None,
                Effect::Refused,
                Some(Cause::Invalid),
                setting("byte_order"),
            ),
            // 3a, in attachment order
            (None, Effect::Converted, None, origin),
            (None, Effect::Refused, Some(Cause::Converter), doc.clone()),
            // 3b
            (
                Some(1),
                Effect::Refused,
                Some(Cause::Declined),
                on(Subject::Samples),
            ),
            // 4a: the `fits_checksum` note, then the document keywords
            (
                None,
                Effect::Note,
                Some(Cause::WriterOwned),
                setting("fits_checksum"),
            ),
            lost(None, Cause::Conformance, keyword.clone()),
            // 4b
            lost(None, Cause::TargetFormat, property.clone()),
            // 5.1, 5.2, 5.3, 5.5 and 5.6 on image 0
            (
                Some(0),
                Effect::Refused,
                Some(Cause::Invalid),
                on(Subject::Samples),
            ),
            lost(
                Some(0),
                Cause::TargetFormat,
                on(Subject::Attribute("bounds")),
            ),
            lost(
                Some(0),
                Cause::TargetFormat,
                on(Subject::Attribute("color_space")),
            ),
            lost(Some(0), Cause::Conformance, keyword),
            lost(Some(0), Cause::TargetFormat, property),
            // 6a, then 6c: one note per cap the output reaches
            (
                None,
                Effect::Refused,
                Some(Cause::TargetFormat),
                doc.clone(),
            ),
        ];
        let (head, notes) = got.split_at(want.len().min(got.len()));
        assert_eq!(head, want, "{}", plan.report());
        assert!(!notes.is_empty(), "{}", plan.report());
        let note = (None, Effect::Note, Some(Cause::ReaderLimits), doc);
        assert!(notes.iter().all(|f| *f == note), "{notes:?}");
        assert_eq!(class(plan), "InvalidRequest");
    }

    /// The once-per-document notes of step 4a on a FITS target, in the order its row gives and
    /// ahead of the first finding on a document keyword, over plans that between them raise
    /// each: the left-out-primary note where a build reads, each layout note, the
    /// `fits_checksum` note.
    #[test]
    fn step_4a_notes_in_their_order_on_fits() {
        let left_out = cfg!(feature = "read");
        // Two images, pushed from a file whose primary holds an array where the build reads.
        let base = || -> Document {
            #[cfg(feature = "read")]
            {
                super::left_out_primary::array_primary(1)
            }
            #[cfg(not(feature = "read"))]
            {
                let mut d = one_image();
                d.push(image());
                d
            }
        };
        let document_note = |cause| (Effect::Note, Some(cause), on(Subject::Document));
        let checksum_note = (
            Effect::Note,
            Some(Cause::WriterOwned),
            setting("fits_checksum"),
        );
        let keyword_finding = (
            Effect::NotWritten,
            Some(Cause::Conformance),
            on(Subject::Keyword(&lower_exponent())),
        );
        let mut with_keywords = base();
        with_keywords.keywords_mut().push(lower_exponent());
        let cases = [
            // `PrimaryImage` under document keywords.
            (
                FitsLayout::PrimaryImage,
                with_keywords,
                Cause::TargetFormat,
                true,
            ),
            // The primary of several images, no document keywords.
            (FitsLayout::Derived, base(), Cause::TargetFormat, false),
            // `Extensions` writes a data-less primary the document does not state.
            (FitsLayout::Extensions, base(), Cause::WriterOwned, false),
        ];
        for (layout, document, cause, keywords) in cases {
            let plan = fits()
                .with_fits_layout(layout)
                .with_fits_checksum(true)
                .plan(&document);
            let mut want = Vec::new();
            if left_out {
                want.push(document_note(Cause::WriterOwned));
            }
            want.push(document_note(cause));
            want.push(checksum_note.clone());
            if keywords {
                want.push(keyword_finding.clone());
            }
            let got: Vec<_> = shape(&plan).into_iter().take(want.len()).collect();
            assert_eq!(got, want, "{layout:?}: {}", plan.report());
        }
    }
}

/// Station 2 on an XISF target: the steps only an XISF plan raises, the two-fault tests whose
/// faults are XISF's, and the order of all of them.
#[cfg(feature = "xisf")]
mod xisf_steps {
    use super::*;
    use astroframe::{
        BlockLocation, ColorSpace, Compression, Conversion, Keyword, Limits, Property,
        PropertyType, SampleConverter, Subblocks,
    };
    use std::sync::Arc;

    fn xisf() -> WriteOptions {
        WriteOptions::new(Format::Xisf)
    }

    /// 8 MB of `U16`: embedded as Base64, past the default header cap.
    fn past_the_cap() -> ImageSpec {
        ImageSpec::new(2000, 2000, 1, SampleFormat::U16).expect("sizes")
    }

    fn embedded() -> WriteOptions {
        xisf().with_location(BlockLocation::EmbeddedBase64)
    }

    fn with_id(mut spec: ImageSpec, id: &str) -> ImageSpec {
        spec.id = Some(Arc::from(id));
        spec
    }

    /// Step 4b: a document property outside the `XISF:` namespace is not one `Metadata` holds
    /// under `Strict`: `NotWritten`, `Conformance`, once, on the unit.
    #[test]
    fn step_4b_a_document_property() {
        let p = Property::new("Own:Note", PropertyType::String, "x");
        let mut document = one_image();
        document.properties_mut().push(p.clone());
        let plan = xisf().plan(&document);
        assert_eq!(
            own(&plan),
            [(
                Effect::NotWritten,
                Some(Cause::Conformance),
                on(Subject::Property(&p))
            )]
        );
    }

    /// Step 4c: an `id` repeated within the unit refuses the plan on the later image,
    /// `Conformance`, a skip.
    #[test]
    fn step_4c_a_repeated_id() {
        let mut document = Document::from(with_id(image(), "frame"));
        document.push(with_id(image(), "frame"));
        let plan = xisf().plan(&document);
        assert_eq!(
            own(&plan),
            [refused(Cause::Conformance, on(Subject::Attribute("id")))]
        );
        let at = plan
            .report()
            .findings()
            .iter()
            .find(|f| f.effect() == Effect::Refused)
            .and_then(|f| f.image());
        assert_eq!(at, Some(1));
        assert_eq!(class(plan), "Unsupported");
    }

    /// Step 5.1: samples XISF has no form for, `TargetFormat`, a skip.
    #[test]
    fn step_5_1_samples_the_target_cannot_hold() {
        let signed = ImageSpec::new(2, 2, 1, SampleFormat::I16).expect("sizes");
        let plan = xisf().plan(&Document::from(signed));
        assert_eq!(
            own(&plan),
            [refused(Cause::TargetFormat, on(Subject::Samples))]
        );
        assert_eq!(class(plan), "Unsupported");
    }

    /// Step 5.2: a float image with no range is refused under `Strict`, `Conformance`, on
    /// `Attribute("bounds")`.
    #[test]
    fn step_5_2_a_float_image_without_a_range() {
        let float = ImageSpec::new(2, 2, 1, SampleFormat::F32).expect("sizes");
        let plan = xisf().plan(&Document::from(float));
        assert_eq!(
            own(&plan),
            [refused(
                Cause::Conformance,
                on(Subject::Attribute("bounds"))
            )]
        );
        assert_eq!(class(plan), "Unsupported");
    }

    /// Step 5.3: an attribute with no form, `TargetFormat`, a skip.
    #[test]
    fn step_5_3_an_attribute_with_no_form() {
        let mut spec = ImageSpec::new(2, 2, 3, SampleFormat::U8).expect("sizes");
        spec.color_space = Some(ColorSpace::CieLab);
        let plan = xisf().plan(&Document::from(spec));
        assert_eq!(
            own(&plan),
            [refused(
                Cause::TargetFormat,
                on(Subject::Attribute("color_space"))
            )]
        );
        assert_eq!(class(plan), "Unsupported");
    }

    /// Step 5.4: the block settings as they fall on an image. Shuffling one-byte samples is a
    /// `Note`; block text past the header cap and a subblock count past its cap refuse the
    /// plan, `ReaderLimits`, on the setting that causes it, `LimitExceeded`.
    #[test]
    fn step_5_4_block_settings_as_they_fall_on_an_image() {
        let bytes = ImageSpec::new(2, 2, 1, SampleFormat::U8).expect("sizes");
        let shuffled = xisf()
            .with_compression(Compression::new(astroframe::Codec::Lz4).with_shuffle(true))
            .plan(&Document::from(bytes));
        assert_eq!(
            own(&shuffled),
            [(
                Effect::Note,
                Some(Cause::WriterOwned),
                setting("compression")
            )]
        );

        let plan = embedded().plan(&Document::from(past_the_cap()));
        assert_eq!(
            own(&plan),
            [refused(Cause::ReaderLimits, setting("location"))]
        );
        assert_eq!(class(plan), "LimitExceeded");

        let mut inline = image();
        inline
            .properties_mut()
            .extend(common::generate::bulk().into_iter().take(200));
        let plan = xisf()
            .with_max_inline_block_bytes(65_535)
            .plan(&Document::from(inline));
        assert_eq!(
            own(&plan),
            [refused(
                Cause::ReaderLimits,
                setting("max_inline_block_bytes")
            )]
        );
        assert_eq!(class(plan), "LimitExceeded");

        let mut limits = Limits::default();
        limits.subblock_count = 4;
        let plan = xisf()
            .with_limits(limits)
            .with_compression(
                Compression::new(astroframe::Codec::Zlib).with_subblocks(Subblocks::Bytes(1)),
            )
            .plan(&one_image());
        assert_eq!(
            own(&plan),
            [refused(Cause::ReaderLimits, setting("compression"))]
        );
        assert_eq!(class(plan), "LimitExceeded");
    }

    /// Step 5.5: an image keyword by the rule tiers; text outside XML `Char` has no form.
    #[test]
    fn step_5_5_an_image_keyword() {
        let k = Keyword::string("OBJECT", "a\u{1}b");
        let mut spec = image();
        spec.keywords_mut().push(k.clone());
        let plan = xisf().plan(&Document::from(spec));
        assert_eq!(
            own(&plan),
            [(
                Effect::NotWritten,
                Some(Cause::TargetFormat),
                on(Subject::Keyword(&k))
            )]
        );
    }

    /// Step 5.6: an image property by the rule tiers; an identifier outside §8.4.1 is left out
    /// under `Strict`.
    #[test]
    fn step_5_6_an_image_property() {
        let p = Property::new("1bad", PropertyType::String, "x");
        let mut spec = image();
        spec.properties_mut().push(p.clone());
        let plan = xisf().plan(&Document::from(spec));
        assert_eq!(
            own(&plan),
            [(
                Effect::NotWritten,
                Some(Cause::Conformance),
                on(Subject::Property(&p))
            )]
        );
    }

    /// Step 6a on an XISF target: a size that does not compute in 64 bits, `TargetFormat`, on
    /// the document.
    #[test]
    fn step_6a_a_size_past_64_bits() {
        let huge = ImageSpec::new(u32::MAX, 6_700_417, 641, SampleFormat::U8).expect("sizes");
        let mut limits = Limits::default();
        limits.xml_header_bytes = u64::MAX;
        let plan = xisf().with_limits(limits).plan(&Document::from(huge));
        let refusals: Vec<_> = own(&plan)
            .into_iter()
            .filter(|(effect, _, _)| *effect == Effect::Refused)
            .collect();
        assert_eq!(
            refusals,
            [refused(Cause::TargetFormat, on(Subject::Document))]
        );
        assert_eq!(class(plan), "Unsupported");
    }

    /// Step 6b: a header bound above 2^32 - 1 bytes, whatever the limits, `TargetFormat`.
    #[test]
    fn step_6b_a_header_bound_past_32_bits() {
        let four_gib = ImageSpec::new(1 << 16, 1 << 15, 2, SampleFormat::U8).expect("sizes");
        let mut limits = Limits::default();
        limits.xml_header_bytes = u64::MAX;
        let plan = xisf()
            .with_location(BlockLocation::EmbeddedBase16)
            .with_limits(limits)
            .plan(&Document::from(four_gib));
        let refusals: Vec<_> = own(&plan)
            .into_iter()
            .filter(|(effect, _, _)| *effect == Effect::Refused)
            .collect();
        assert_eq!(
            refusals,
            [refused(Cause::TargetFormat, on(Subject::Document))]
        );
        assert_eq!(class(plan), "Unsupported");
    }

    // ---------------------------------------------------------------- two faults

    /// Two faults: an ill-formed setting and a sample converter that declines. Step 2c is
    /// first: the setting, then the decline, and the class is `InvalidRequest`.
    #[test]
    fn step_2c_comes_before_step_3b() {
        let plan = xisf()
            .with_creator_application("")
            .with_sample_converter(SampleConverter::new("no", |_, _| Conversion::decline("no")))
            .plan(&one_image());
        assert_eq!(
            own(&plan),
            [
                refused(Cause::Invalid, setting("creator_application")),
                refused(Cause::Declined, on(Subject::Samples)),
            ]
        );
        assert_eq!(class(plan), "InvalidRequest");
    }

    /// Two faults, in the no-checksum lane: a digest the build cannot compute and a metadata
    /// converter that changes the image count. Step 2b is first, so the class is
    /// `Unsupported`.
    #[cfg(not(feature = "checksum"))]
    #[test]
    fn step_2b_comes_before_step_3a() {
        let plan = xisf()
            .with_checksum(astroframe::Checksum::Sha1)
            .with_metadata_converter("grow", |d, _| d.push(image()))
            .plan(&one_image());
        assert_eq!(
            own(&plan),
            [
                refused(Cause::Build, setting("checksum")),
                refused(Cause::Converter, on(Subject::Document)),
            ]
        );
        assert_eq!(class(plan), "Unsupported");
    }

    /// Two faults, in the no-checksum lane: a digest the build cannot compute and an embedded
    /// block past the cap. Step 2b is first, so the class is `Unsupported`.
    #[cfg(not(feature = "checksum"))]
    #[test]
    fn step_2b_comes_before_step_5_4() {
        let plan = embedded()
            .with_checksum(astroframe::Checksum::Sha256)
            .plan(&Document::from(past_the_cap()));
        assert_eq!(
            own(&plan),
            [
                refused(Cause::Build, setting("checksum")),
                refused(Cause::ReaderLimits, setting("location")),
            ]
        );
        assert_eq!(class(plan), "Unsupported");
    }

    /// Two faults: a repeated `id` and an embedded block past the cap. Step 4c is first, so the
    /// class is `Unsupported` and not `LimitExceeded`.
    #[test]
    fn step_4c_comes_before_step_5_4() {
        let mut document = Document::from(with_id(past_the_cap(), "frame"));
        document.push(with_id(image(), "frame"));
        let plan = embedded().plan(&document);
        assert_eq!(
            own(&plan),
            [
                refused(Cause::Conformance, on(Subject::Attribute("id"))),
                refused(Cause::ReaderLimits, setting("location")),
            ]
        );
        assert_eq!(class(plan), "Unsupported");
    }

    /// Two faults on one image: samples the target cannot hold and an embedded block past the
    /// cap. Step 5.1 is first within the image, so the class is `Unsupported`.
    #[test]
    fn step_5_1_comes_before_step_5_4_within_an_image() {
        let signed = ImageSpec::new(2000, 2000, 1, SampleFormat::I16).expect("sizes");
        let plan = embedded().plan(&Document::from(signed));
        assert_eq!(
            own(&plan),
            [
                refused(Cause::TargetFormat, on(Subject::Samples)),
                refused(Cause::ReaderLimits, setting("location")),
            ]
        );
        assert_eq!(class(plan), "Unsupported");
    }

    /// The same two faults on two images: the block on image 0, the samples on image 1. Step 5
    /// runs in document order, so the class is `LimitExceeded`.
    #[test]
    fn step_5_runs_in_document_order() {
        let mut document = Document::from(past_the_cap());
        document.push(ImageSpec::new(2, 2, 1, SampleFormat::I16).expect("sizes"));
        let plan = embedded().plan(&document);
        let got: Vec<_> = plan
            .report()
            .findings()
            .iter()
            .filter(|f| f.effect() == Effect::Refused)
            .map(|f| (f.image(), f.cause(), on(f.subject())))
            .collect();
        assert_eq!(
            got,
            [
                (Some(0), Some(Cause::ReaderLimits), setting("location")),
                (Some(1), Some(Cause::TargetFormat), on(Subject::Samples)),
            ]
        );
        assert_eq!(class(plan), "LimitExceeded");
    }

    /// Two faults: an embedded block past the cap and a size that overflows. Step 5.4 is first,
    /// so the class is `LimitExceeded`.
    #[test]
    fn step_5_4_comes_before_step_6a() {
        let mut document = Document::from(past_the_cap());
        document.push(ImageSpec::new(u32::MAX, 6_700_417, 641, SampleFormat::U8).expect("sizes"));
        let plan = embedded().plan(&document);
        let got: Vec<_> = plan
            .report()
            .findings()
            .iter()
            .filter(|f| f.effect() == Effect::Refused)
            .map(|f| (f.image(), f.cause(), on(f.subject())))
            .collect();
        assert_eq!(
            got,
            [
                (Some(0), Some(Cause::ReaderLimits), setting("location")),
                (None, Some(Cause::TargetFormat), on(Subject::Document)),
            ]
        );
        assert_eq!(class(plan), "LimitExceeded");
    }

    // ---------------------------------------------------------------- every step

    /// A fault at every station-2 step an XISF plan raises, from 2a: 2a, 2b, 2c, 3a, 3b, 4a,
    /// 4b, 4c, 5.1 to 5.6, 6a, 6b and 6c, in one plan, and `findings()` lists them all in step
    /// order. Step 2b's digest is raised in the no-checksum lane, and its zstd case in every
    /// build without `libzstd`. Steps 6a and 6b meet on one image: attached pixels whose unit size does not
    /// compute, and whose `subblocks` attribute alone takes the header past 2^32 bytes. That
    /// markup is past the header cap before any block text, so step 5.4 crosses no cap here;
    /// its findings are the shuffle notes.
    #[test]
    fn every_step_in_order_on_xisf() {
        let mut first = ImageSpec::new(2, 2, 1, SampleFormat::U8).expect("sizes");
        first.id = Some(Arc::from("frame"));
        first
            .keywords_mut()
            .push(Keyword::string("OBJECT", "a\u{1}b"));
        first
            .properties_mut()
            .push(Property::new("1bad", PropertyType::String, "x"));
        let declined = ImageSpec::new(2, 2, 1, SampleFormat::U16).expect("sizes");
        let mut signed = ImageSpec::new(2, 2, 1, SampleFormat::I16).expect("sizes");
        signed.id = Some(Arc::from("frame"));
        let float = ImageSpec::new(2, 2, 1, SampleFormat::F32).expect("sizes");
        let mut lab = ImageSpec::new(2, 2, 3, SampleFormat::U8).expect("sizes");
        lab.color_space = Some(ColorSpace::CieLab);
        let huge = ImageSpec::new(u32::MAX, 6_700_417, 641, SampleFormat::U8).expect("sizes");
        let mut document = Document::from(first);
        for spec in [declined, signed, float, lab, huge] {
            document.push(spec);
        }
        let lower = Keyword::literal("exptime", "1");
        document.keywords_mut().push(lower.clone());
        let misplaced = Property::new("Own:Note", PropertyType::String, "x");
        document.properties_mut().push(misplaced.clone());
        let mut limits = Limits::default();
        limits.images_per_source = 1;
        let options = xisf()
            .with_fits_checksum(true)
            .with_checksum(astroframe::Checksum::Sha1)
            .with_compression(Compression::new(astroframe::Codec::Zstd).with_shuffle(true))
            .with_creator_os("")
            .with_limits(limits)
            .with_metadata_converter("tag", |d, _| {
                d.keywords_mut()
                    .push(Keyword::string("ORIGIN", "a pipeline").with_comment("by"))
            })
            .with_metadata_converter("grow", |d, _| d.push(image()))
            .with_sample_converter(SampleConverter::new("no-u16", |image, _| {
                match image.sample_format() {
                    SampleFormat::U16 => Conversion::decline("no"),
                    _ => Conversion::unchanged(),
                }
            }));
        let plan = options.plan(&document);
        let got: Vec<_> = plan
            .report()
            .findings()
            .iter()
            .filter(|f| !f.detail().starts_with("the writer generates"))
            .map(|f| (f.image(), f.effect(), f.cause(), on(f.subject())))
            .collect();
        let doc = on(Subject::Document);
        let refusal = |image, cause, subject| (image, Effect::Refused, Some(cause), subject);
        let mut want = vec![
            // 2a
            refusal(None, Cause::Invalid, setting("fits_checksum")),
        ];
        // 2b
        if !cfg!(feature = "checksum") {
            want.push(refusal(None, Cause::Build, setting("checksum")));
        }
        if !cfg!(feature = "libzstd") {
            want.push(refusal(None, Cause::Build, setting("compression")));
        }
        want.extend([
            // 2c
            refusal(None, Cause::Invalid, setting("creator_os")),
            // 3a
            (
                None,
                Effect::Converted,
                None,
                on(Subject::Keyword(
                    &Keyword::string("ORIGIN", "a pipeline").with_comment("by"),
                )),
            ),
            refusal(None, Cause::Converter, doc.clone()),
            // 3b
            refusal(Some(1), Cause::Declined, on(Subject::Samples)),
            // 4a: the document keywords are written under every image; then the keywords
            (None, Effect::Note, Some(Cause::TargetFormat), doc.clone()),
            (
                None,
                Effect::NotWritten,
                Some(Cause::Conformance),
                on(Subject::Keyword(&lower)),
            ),
            // 4b
            (
                None,
                Effect::NotWritten,
                Some(Cause::Conformance),
                on(Subject::Property(&misplaced)),
            ),
            // 4c
            refusal(Some(2), Cause::Conformance, on(Subject::Attribute("id"))),
            // image 0: 5.4, 5.5, 5.6
            (
                Some(0),
                Effect::Note,
                Some(Cause::WriterOwned),
                setting("compression"),
            ),
            (
                Some(0),
                Effect::NotWritten,
                Some(Cause::TargetFormat),
                on(Subject::Keyword(&Keyword::string("OBJECT", "a\u{1}b"))),
            ),
            (
                Some(0),
                Effect::NotWritten,
                Some(Cause::Conformance),
                on(Subject::Property(&Property::new(
                    "1bad",
                    PropertyType::String,
                    "x",
                ))),
            ),
            // image 2: 5.1; image 3: 5.2; images 4 and 5: 5.3, then 5.4
            refusal(Some(2), Cause::TargetFormat, on(Subject::Samples)),
            refusal(
                Some(3),
                Cause::Conformance,
                on(Subject::Attribute("bounds")),
            ),
            refusal(
                Some(4),
                Cause::TargetFormat,
                on(Subject::Attribute("color_space")),
            ),
            (
                Some(4),
                Effect::Note,
                Some(Cause::WriterOwned),
                setting("compression"),
            ),
            (
                Some(5),
                Effect::Note,
                Some(Cause::TargetFormat),
                on(Subject::Attribute("color_space")),
            ),
            (
                Some(5),
                Effect::Note,
                Some(Cause::WriterOwned),
                setting("compression"),
            ),
            // 6a, 6b, then 6c
            refusal(None, Cause::TargetFormat, doc.clone()),
            refusal(None, Cause::TargetFormat, doc.clone()),
        ]);
        let got_6c: Vec<_> = got
            .iter()
            .skip(want.len())
            .map(|(image, effect, cause, subject)| (*image, *effect, *cause, subject.clone()))
            .collect();
        assert_eq!(
            got[..want.len().min(got.len())],
            want[..],
            "{}",
            plan.report()
        );
        assert!(!got_6c.is_empty(), "{}", plan.report());
        assert!(
            got_6c
                .iter()
                .all(|f| *f == (None, Effect::Note, Some(Cause::ReaderLimits), doc.clone())),
            "{got_6c:?}"
        );
        assert_eq!(class(plan), "InvalidRequest");
    }
}

// ------------------------------------------------------------------ findings, once and in order

/// The findings come once per item, and the predicates are the findings' alone.
#[cfg(any(feature = "fits", feature = "xisf"))]
mod once_and_derived {
    use super::*;
    use astroframe::{Conformance, Conversion, Keyword, Property, PropertyType, SampleConverter};

    fn targets() -> impl Iterator<Item = Format> {
        [Format::Fits, Format::Xisf]
            .into_iter()
            .filter(|f| built(*f))
    }

    /// A metadata item this target does not write, under either setting: a property on FITS,
    /// a keyword holding a character outside XML `Char` on XISF.
    fn a_loss(target: Format, spec: &mut ImageSpec) {
        if target == Format::Fits {
            spec.properties_mut()
                .push(Property::new("Own:Note", PropertyType::String, "x"));
        } else {
            spec.keywords_mut()
                .push(Keyword::string("OBJECT", "a\u{1}b"));
        }
    }

    /// An item that breaks one rule `Conformance` moves and nothing else, so it is
    /// `NonConforming` under `Lenient`: a lower-case exponent on FITS, an identifier outside
    /// §8.4.1 on XISF.
    fn a_nonconforming(target: Format, spec: &mut ImageSpec) {
        if target == Format::Fits {
            spec.keywords_mut().push(Keyword::literal("FOO", "1.0e-5"));
        } else {
            spec.properties_mut()
                .push(Property::new("1bad", PropertyType::String, "x"));
        }
    }

    /// A document-scope item this target does not write: a document keyword with a lower-case
    /// exponent on FITS, a document property outside the `XISF:` namespace on XISF. In a
    /// document of three images its finding comes once, not once per image.
    #[test]
    fn a_document_scope_fault_is_reported_once() {
        for target in targets() {
            let mut document = one_image();
            document.push(image());
            document.push(image());
            let subject = if target == Format::Fits {
                let k = Keyword::literal("FOO", "1.0e-5");
                document.keywords_mut().push(k.clone());
                on(Subject::Keyword(&k))
            } else {
                let p = Property::new("Own:Note", PropertyType::String, "x");
                document.properties_mut().push(p.clone());
                on(Subject::Property(&p))
            };
            let plan = WriteOptions::new(target).plan(&document);
            let found: Vec<_> = plan
                .report()
                .findings()
                .iter()
                .filter(|f| on(f.subject()) == subject)
                .map(|f| (f.image(), f.effect()))
                .collect();
            assert_eq!(found, [(None, Effect::NotWritten)], "{}", plan.report());
        }
    }

    /// An item breaking several rules on each axis carries at most one difference finding
    /// (`NotWritten`, `Altered` or `Note`) and at most one `NonConforming` finding: a FITS
    /// keyword whose name is lower case and whose value has a lower-case exponent, and an XISF
    /// document property outside the namespace whose identifier is outside §8.4.1 and whose
    /// comment holds a character outside XML `Char`.
    #[test]
    fn an_item_carries_one_finding_per_axis() {
        for target in targets() {
            for conformance in [Conformance::Strict, Conformance::Lenient] {
                let mut document = one_image();
                let subject = if target == Format::Fits {
                    let k = Keyword::literal("foo", "1.0e-5");
                    document.keywords_mut().push(k.clone());
                    on(Subject::Keyword(&k))
                } else {
                    let p = Property::new("1bad", PropertyType::String, "x").with_comment("\u{1}");
                    document.properties_mut().push(p.clone());
                    on(Subject::Property(&p))
                };
                let mut options = WriteOptions::new(target);
                options.conformance = conformance;
                let plan = options.plan(&document);
                let effects: Vec<_> = plan
                    .report()
                    .findings()
                    .iter()
                    .filter(|f| on(f.subject()) == subject)
                    .map(|f| f.effect())
                    .collect();
                let differences = effects
                    .iter()
                    .filter(|e| matches!(e, Effect::NotWritten | Effect::Altered | Effect::Note))
                    .count();
                let nonconforming = effects
                    .iter()
                    .filter(|e| **e == Effect::NonConforming)
                    .count();
                assert!(!effects.is_empty(), "{target:?}: {}", plan.report());
                assert!(differences <= 1, "{target:?}: {}", plan.report());
                assert!(nonconforming <= 1, "{target:?}: {}", plan.report());
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Sampler {
        None,
        Unchanged,
        Map,
        Decline,
    }

    /// Every predicate, and `require_lossless`, over sample converter × metadata loss ×
    /// metadata converter × `NonConforming` finding, under `Lenient`, on each built target.
    /// The expectation is the predicate table's, from the case, not from the findings.
    #[test]
    fn the_predicates_follow_the_table() {
        let samplers = [
            Sampler::None,
            Sampler::Unchanged,
            Sampler::Map,
            Sampler::Decline,
        ];
        for target in targets() {
            for sampler in samplers {
                for loss in [false, true] {
                    for converter in [false, true] {
                        for nonconforming in [false, true] {
                            let mut spec =
                                ImageSpec::new(2, 2, 1, SampleFormat::U8).expect("sizes");
                            if loss {
                                a_loss(target, &mut spec);
                            }
                            if nonconforming {
                                a_nonconforming(target, &mut spec);
                            }
                            let mut options = WriteOptions::new(target);
                            options.conformance = Conformance::Lenient;
                            let options = match sampler {
                                Sampler::None => options,
                                Sampler::Unchanged => options.with_sample_converter(
                                    SampleConverter::new("same", |_, _| Conversion::unchanged()),
                                ),
                                Sampler::Map => options.with_sample_converter(
                                    SampleConverter::new("inc", |_, _| {
                                        Conversion::map(|v: u8| v.wrapping_add(1))
                                    }),
                                ),
                                Sampler::Decline => options.with_sample_converter(
                                    SampleConverter::new("no", |_, _| Conversion::decline("no")),
                                ),
                            };
                            let options = if converter {
                                options.with_metadata_converter("tag", |d, _| {
                                    d.images_mut()[0].keywords_mut().push(
                                        Keyword::string("ORIGIN", "a pipeline").with_comment("by"),
                                    )
                                })
                            } else {
                                options
                            };
                            let plan = options.plan(&Document::from(spec));
                            let case = format!(
                                "{target:?} {sampler:?} loss {loss} converter {converter} \
                                 nonconforming {nonconforming}: {}",
                                plan.report()
                            );
                            let refused = sampler == Sampler::Decline;
                            let samples = !refused && sampler != Sampler::Map;
                            let metadata = !refused && !loss;
                            let lossless = samples && metadata;
                            let verbatim = lossless && !converter;
                            assert_eq!(plan.is_refused(), refused, "{case}");
                            assert_eq!(plan.samples_lossless(), samples, "{case}");
                            assert_eq!(plan.metadata_lossless(), metadata, "{case}");
                            assert_eq!(plan.is_lossless(), lossless, "{case}");
                            assert_eq!(plan.is_verbatim(), verbatim, "{case}");
                            assert_eq!(plan.report().is_conforming(), !nonconforming, "{case}");
                            let report = plan.report().clone();
                            assert_eq!(report.is_refused(), refused, "{case}");
                            assert_eq!(report.samples_lossless(), samples, "{case}");
                            assert_eq!(report.metadata_lossless(), metadata, "{case}");
                            assert_eq!(report.is_lossless(), lossless, "{case}");
                            assert_eq!(report.is_verbatim(), verbatim, "{case}");
                            match plan.require_lossless() {
                                Ok(_) => assert!(lossless, "{case}"),
                                Err(error) => {
                                    assert!(!lossless, "{case}");
                                    assert_eq!(kind(&error), "Unsupported", "{case}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// A `Conversion::map` that returns its input is still a conversion: the samples are
    /// `Converted`, and neither `samples_lossless`, `is_lossless` nor `is_verbatim` holds.
    #[test]
    fn an_exact_conversion_counts_as_converted() {
        for target in targets() {
            let plan = WriteOptions::new(target)
                .with_sample_converter(SampleConverter::new("identity", |_, _| {
                    Conversion::map(|v: u16| v)
                }))
                .plan(&one_image());
            let converted = plan
                .report()
                .findings()
                .iter()
                .any(|f| f.effect() == Effect::Converted && f.subject() == Subject::Samples);
            assert!(converted, "{}", plan.report());
            assert!(!plan.is_refused());
            assert!(!plan.samples_lossless() && !plan.is_lossless() && !plan.is_verbatim());
            assert_eq!(
                kind(&plan.require_lossless().expect_err("converted")),
                "Unsupported"
            );
        }
    }
}

/// Step 4a's notes on an XISF target, in one plan that raises each: the left-out primary list
/// where the build reads FITS, the document keywords written under every image, a keyword with
/// no comment, properties at both scopes, then each generated `Metadata` property with no
/// counterpart, in the order of the `Metadata` table; and all of them ahead of the first
/// finding on a document keyword.
#[cfg(feature = "xisf")]
#[test]
fn step_4a_notes_in_their_order_on_xisf() {
    use astroframe::{Codec, Compression, Keyword, Property, PropertyType};
    let left_out = cfg!(all(feature = "read", feature = "fits"));
    #[cfg(all(feature = "read", feature = "fits"))]
    let mut document = left_out_primary::array_primary(1);
    #[cfg(not(all(feature = "read", feature = "fits")))]
    let mut document = one_image();
    document.images_mut()[0]
        .keywords_mut()
        .push(Keyword::literal("EXPTIME", "1.0"));
    document.images_mut()[0]
        .properties_mut()
        .push(Property::new(
            "Instrument:Camera:Name",
            PropertyType::String,
            "C",
        ));
    document
        .keywords_mut()
        .push(Keyword::string("OBSERVER", "O").with_comment("who"));
    let lower = Keyword::literal("exptime", "1");
    document.keywords_mut().push(lower.clone());
    document
        .properties_mut()
        .push(Property::new("XISF:Title", PropertyType::String, "T"));
    let options = WriteOptions::new(Format::Xisf)
        .with_creator_os("Linux")
        .with_compression(Compression::new(Codec::Zlib))
        .with_block_alignment(4096)
        .with_max_inline_block_bytes(16);
    #[cfg(feature = "checksum")]
    let options = options.with_checksum(astroframe::Checksum::Sha256);
    let plan = options.plan(&document);
    let findings = plan.report().findings();
    let first_keyword = findings
        .iter()
        .position(|f| f.image().is_none() && on(f.subject()) == on(Subject::Keyword(&lower)))
        .expect("the document keyword's finding");
    let notes: Vec<_> = findings[..first_keyword]
        .iter()
        .map(|f| (f.effect(), f.cause(), on(f.subject()), f.detail()))
        .collect();
    assert!(
        notes
            .iter()
            .all(|(effect, _, subject, _)| *effect == Effect::Note
                && *subject == on(Subject::Document)),
        "{}",
        plan.report()
    );
    let mut want: Vec<(Option<Cause>, &str)> = Vec::new();
    if left_out {
        want.push((Some(Cause::WriterOwned), "primary"));
    }
    want.extend([
        (Some(Cause::TargetFormat), "under every image"),
        (Some(Cause::TargetFormat), "comment"),
        (Some(Cause::TargetFormat), "merged"),
    ]);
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
    generated.retain(|id| cfg!(feature = "checksum") || *id != "XISF:ChecksumAlgorithms");
    want.extend(generated.iter().map(|id| (Some(Cause::WriterOwned), *id)));
    assert_eq!(notes.len(), want.len(), "{}", plan.report());
    for ((_, cause, _, detail), (want_cause, fragment)) in notes.iter().zip(&want) {
        assert_eq!(cause, want_cause, "{detail}");
        assert!(detail.contains(fragment), "{detail} lacks {fragment}");
    }
}

/// A value read from a file refuses a plan only at steps 3b, 4c, 5.1, 5.2, 5.3 and 6a, each a
/// skip: a document pushed from headers never reaches an `Invalid` or `Converter` step, so a
/// refused plan of one is never `InvalidRequest`. Graded over files of every sample shape the
/// reader reports, on each built target, under both settings and each built-in sample
/// converter.
#[cfg(all(feature = "read", any(feature = "fits", feature = "xisf")))]
#[test]
fn a_value_read_from_a_file_refuses_only_at_a_skip_step() {
    use astroframe::{Conformance, SampleConverter};
    let pushed = |bytes: Vec<u8>| -> Document {
        let mut reader =
            astroframe::Reader::seekable(std::io::Cursor::new(bytes)).expect("a source");
        let mut document = Document::new();
        while reader.next_image().expect("the walk advances") {
            let header = reader.current_header().expect("a header");
            document.push_header(&header).expect("one source");
        }
        document
    };
    let mut files: Vec<Document> = Vec::new();
    #[cfg(feature = "fits")]
    {
        use common::{Hdu, file};
        files.push(pushed(file(&[common::unsigned_2x2x3()])));
        files.push(pushed(file(&[Hdu::primary()
            .image_2d(-32, 2, 2)
            .data_f32(&[0.0, 1.0, 2.0, 3.0])])));
        files.push(pushed(file(&[Hdu::primary()
            .image_2d(16, 2, 2)
            .data_i16(&[-1, 0, 1, 2])])));
        files.push(pushed(file(&[Hdu::primary()
            .image_2d(16, 2, 2)
            .card("BSCALE", "0.5")
            .card("BZERO", "3")
            .card("exptime", "1.0e-5")
            .data_i16(&[-1, 0, 1, 2])])));
        files.push(pushed(file(&[Hdu::primary()
            .image_2d(64, 1, 1)
            .data(vec![0; 8])])));
        files.push(pushed(file(&[
            Hdu::primary().image_2d(8, 2, 2).data_u8(&[9; 4]),
            Hdu::extension("IMAGE")
                .image_2d(-64, 1, 1)
                .card("PCOUNT", "0")
                .card("GCOUNT", "1")
                .data(vec![0; 8]),
        ])));
    }
    #[cfg(feature = "xisf")]
    {
        use common::xisf::Unit;
        files.push(pushed(
            Unit::new()
                .attached(
                    r#"<Image geometry="2:2:1" sampleFormat="Float32" {loc}/>"#,
                    vec![0; 16],
                )
                .build(),
        ));
        files.push(pushed(
            Unit::new()
                .attached_blocks(
                    r#"<Image id="frame" geometry="2:2:1" sampleFormat="UInt8" {loc}/>"#,
                    vec![vec![0; 4]],
                )
                .attached_blocks(
                    r#"<Image id="frame" geometry="2:2:3" sampleFormat="UInt16" colorSpace="RGB" {loc}/>"#,
                    vec![vec![0; 24]],
                )
                .build(),
        ));
    }
    let converters: [Option<fn() -> SampleConverter>; 4] = [
        None,
        Some(SampleConverter::normalize),
        Some(SampleConverter::physical_f32),
        Some(SampleConverter::physical_f64),
    ];
    let mut seen = std::collections::BTreeSet::new();
    for document in &files {
        for target in [Format::Fits, Format::Xisf]
            .into_iter()
            .filter(|f| built(*f))
        {
            for conformance in [Conformance::Strict, Conformance::Lenient] {
                for converter in converters {
                    for where_refused in [false, true] {
                        let mut options = WriteOptions::new(target);
                        options.conformance = conformance;
                        if let Some(make) = converter {
                            let c = make();
                            options = options.with_sample_converter(if where_refused {
                                c.where_refused()
                            } else {
                                c
                            });
                        }
                        let plan = options.plan(document);
                        for f in plan
                            .report()
                            .findings()
                            .iter()
                            .filter(|f| f.effect() == Effect::Refused)
                        {
                            seen.insert(format!("{:?} {:?}", f.subject(), f.cause()));
                            let skip = matches!(
                                (f.subject(), f.cause()),
                                (
                                    Subject::Samples,
                                    Some(Cause::Declined | Cause::TargetFormat)
                                ) | (
                                    Subject::Attribute("id" | "bounds"),
                                    Some(Cause::Conformance)
                                ) | (Subject::Attribute(_), Some(Cause::TargetFormat))
                                    | (Subject::Document, Some(Cause::TargetFormat))
                            );
                            assert!(skip, "{target:?}: {f}\n{}", plan.report());
                        }
                        if plan.is_refused() {
                            assert_ne!(class(plan), "InvalidRequest");
                        }
                    }
                }
            }
        }
    }
    // The files reach the skip steps a reread can: 3b; on XISF 4c and 5.2; and 5.1 where a
    // FITS frame of signed samples goes to XISF.
    let mut want = vec!["Samples Some(Declined)"];
    if cfg!(feature = "xisf") {
        want.extend([
            "Attribute(\"id\") Some(Conformance)",
            "Attribute(\"bounds\") Some(Conformance)",
        ]);
    }
    if cfg!(all(feature = "fits", feature = "xisf")) {
        want.push("Samples Some(TargetFormat)");
    }
    for row in want {
        assert!(seen.contains(row), "{row} not raised: {seen:?}");
    }
}

// ------------------------------------------------------------------ station 3

/// The writer's checks, one test each, named for its step: each trips its check alone, returns
/// `InvalidRequest` with no call made on the sink and the writer's state kept, and the
/// corrected calls then give the bytes of a write without the misuse. The two-fault tests pin
/// the order.
#[cfg(feature = "fits")]
mod station_3 {
    use super::*;
    use astroframe::{FeedOrder, SampleSlice, Writer};
    use common::sinks::{Failing, Log, Recording};
    use std::cell::RefCell;
    use std::rc::Rc;

    const POISONED: &str = "invalid request: this writer failed earlier and cannot continue";

    fn spec(width: u32, height: u32, channels: u32, order: FeedOrder) -> ImageSpec {
        ImageSpec::new(width, height, channels, SampleFormat::U16)
            .expect("sizes")
            .with_feed_order(order)
    }

    fn planar() -> Document {
        Document::from(spec(5, 3, 2, FeedOrder::Planar))
    }

    fn interleaved() -> Document {
        Document::from(spec(5, 3, 2, FeedOrder::RowInterleaved))
    }

    fn open(document: &Document) -> (Writer<Recording>, Rc<RefCell<Log>>) {
        let (sink, log) = Recording::new();
        let writer = WriteOptions::new(Format::Fits)
            .plan(document)
            .sequential(sink)
            .expect("opens");
        (writer, log)
    }

    /// The samples of a 5 × 3 × 2 image, each different.
    fn samples() -> Vec<u16> {
        (0..30).map(|i| i * 2027 + 1).collect()
    }

    /// The document's images written whole on a fresh writer: what a misused writer must end
    /// up holding.
    fn clean(document: &Document) -> Vec<u8> {
        let (mut writer, log) = open(document);
        for _ in document.images() {
            writer
                .write_image(SampleSlice::U16(&samples()))
                .expect("writes");
        }
        writer.finish().expect("finishes");
        log.borrow().bytes.clone()
    }

    /// The runs of the rest of the current image, in `order`: rows of channel 0 and channel 1
    /// in turn under `RowInterleaved`, at their channel-planar offsets.
    fn rest(writer: &mut Writer<Recording>, order: FeedOrder) {
        let all = samples();
        while writer.remaining() > 0 {
            let done = 30 - writer.remaining();
            let (offset, length) = match order {
                FeedOrder::RowInterleaved => {
                    let (row, channel, column) = (done / 10, (done % 10) / 5, done % 5);
                    (channel * 15 + row * 5 + column, 5 - column)
                }
                _ => (done, writer.remaining()),
            };
            writer
                .write_at(offset, SampleSlice::U16(&all[offset..offset + length]))
                .expect("the next run");
        }
    }

    /// Runs `misuse` after `before` on a fresh writer: it must be `InvalidRequest` with no call
    /// on the sink and the writer's state kept. The rest of the document then goes in whole
    /// or in runs, and the file must be byte-identical to one written without the misuse.
    /// Returns the error text.
    fn trips(
        document: &Document,
        before: impl FnOnce(&mut Writer<Recording>),
        misuse: impl FnOnce(&mut Writer<Recording>) -> astroframe::Result<()>,
    ) -> String {
        let (mut writer, log) = open(document);
        before(&mut writer);
        let state = (writer.image_index(), writer.remaining());
        let calls = log.borrow().calls.len();
        let error = misuse(&mut writer).expect_err("a misuse");
        assert_eq!(kind(&error), "InvalidRequest", "{error}");
        let text = error.to_string();
        assert_eq!(
            log.borrow().calls.len(),
            calls,
            "{text}: the sink was called"
        );
        assert_eq!((writer.image_index(), writer.remaining()), state, "{text}");
        rest(&mut writer, document.images()[0].feed_order());
        writer.finish().expect("the corrected writer finishes");
        assert_eq!(
            log.borrow().bytes,
            clean(document),
            "{text}: the bytes moved"
        );
        text
    }

    fn nothing(_: &mut Writer<Recording>) {}

    fn first_run(writer: &mut Writer<Recording>) {
        writer
            .write_at(0, SampleSlice::U16(&samples()[..3]))
            .expect("the first run");
    }

    #[test]
    fn step_3_1_a_poisoned_writer_refuses_every_call() {
        let document = planar();
        let mut writer = WriteOptions::new(Format::Fits)
            .plan(&document)
            .sequential(Failing::after(2880))
            .expect("the header fits");
        let error = writer
            .write_image(SampleSlice::U16(&samples()))
            .expect_err("the sink is full");
        assert_eq!(kind(&error), "Io");
        for result in [
            writer.write_image(SampleSlice::U16(&samples())),
            writer.write_at(0, SampleSlice::U16(&samples())),
            writer.write_at(7, SampleSlice::U8(&[1])),
            writer.write_at(0, SampleSlice::U16(&[])),
        ] {
            let error = result.expect_err("poisoned");
            assert_eq!(kind(&error), "InvalidRequest");
            assert_eq!(error.to_string(), POISONED);
        }
        let error = writer.finish().expect_err("poisoned");
        assert_eq!(error.to_string(), POISONED);
    }

    #[test]
    fn step_3_2_samples_after_the_last_image() {
        let document = planar();
        let whole = |w: &mut Writer<Recording>| {
            w.write_image(SampleSlice::U16(&samples())).expect("writes");
            assert_eq!((w.image_index(), w.remaining()), (None, 0));
        };
        let text = trips(&document, whole, |w| {
            w.write_image(SampleSlice::U16(&samples()))
        });
        assert_eq!(
            text,
            "invalid request: write_image: every image is complete; expected no more samples"
        );
        trips(&document, whole, |w| w.write_at(30, SampleSlice::U16(&[1])));
        trips(&document, whole, |w| w.write_at(0, SampleSlice::U16(&[])));
    }

    #[test]
    fn step_3_3_samples_not_of_the_supplied_format() {
        let document = planar();
        let text = trips(&document, nothing, |w| {
            w.write_image(SampleSlice::I16(&[0; 30]))
        });
        // The supplied format, and the written and stored ones because they differ from it.
        assert_eq!(
            text,
            "invalid request: write_image: samples of I16; expected U16, the format image 0 was \
             described with (written as U16 and stored as I16)"
        );
        trips(&document, first_run, |w| {
            w.write_at(3, SampleSlice::U8(&[0; 3]))
        });
        // An image whose format is stored as supplied names it alone.
        let spec = ImageSpec::new(5, 3, 2, SampleFormat::F32).expect("sizes");
        let (mut writer, _) = open(&Document::from(spec));
        let error = writer
            .write_image(SampleSlice::F64(&[0.0; 30]))
            .expect_err("a misuse");
        assert_eq!(
            error.to_string(),
            "invalid request: write_image: samples of F64; expected F32, the format image 0 was \
             described with"
        );
    }

    #[test]
    fn step_3_4_write_image_after_write_at_began_the_image() {
        let text = trips(&planar(), first_run, |w| {
            w.write_image(SampleSlice::U16(&samples()))
        });
        assert!(text.starts_with("invalid request: write_image: "), "{text}");
        assert!(text.ends_with("; expected write_at at offset 3"), "{text}");
    }

    #[test]
    fn step_3_4_a_length_that_is_not_the_sample_count() {
        for length in [0, 29, 31] {
            let text = trips(&planar(), nothing, |w| {
                w.write_image(SampleSlice::U16(&vec![0; length]))
            });
            assert_eq!(
                text,
                format!(
                    "invalid request: write_image: {length} samples; expected 30, the sample \
                     count of image 0"
                )
            );
        }
    }

    #[test]
    fn step_3_5_an_offset_that_is_not_the_next_in_the_feed_order() {
        for offset in [0, 2, 4, 30, usize::MAX] {
            let text = trips(&planar(), first_run, |w| {
                w.write_at(offset, SampleSlice::U16(&[1]))
            });
            assert_eq!(
                text,
                format!(
                    "invalid request: write_at: offset {offset} is not the next sample of image \
                     0 in Planar order; expected 3"
                )
            );
        }
        // Row-interleaved: after row 0 of channel 0 comes row 0 of channel 1, at its planar
        // offset, and not the planar sample after the run.
        let row = |w: &mut Writer<Recording>| {
            w.write_at(0, SampleSlice::U16(&samples()[..5]))
                .expect("row 0 of channel 0");
        };
        let text = trips(&interleaved(), row, |w| {
            w.write_at(5, SampleSlice::U16(&samples()[5..10]))
        });
        assert!(
            text.ends_with("in RowInterleaved order; expected 15"),
            "{text}"
        );
        // An empty run is checked like any other.
        trips(&planar(), first_run, |w| {
            w.write_at(4, SampleSlice::U16(&[]))
        });
    }

    #[test]
    fn step_3_5_a_run_past_the_end_of_the_image() {
        let text = trips(&planar(), first_run, |w| {
            w.write_at(3, SampleSlice::U16(&[0; 28]))
        });
        assert_eq!(
            text,
            "invalid request: write_at: a run of 28 samples at offset 3 goes past the end of \
             image 0; expected at most 27"
        );
    }

    #[test]
    fn step_3_5_a_run_across_a_boundary_the_feed_order_does_not_allow() {
        let text = trips(&interleaved(), first_run, |w| {
            w.write_at(3, SampleSlice::U16(&[0; 3]))
        });
        assert_eq!(
            text,
            "invalid request: write_at: a run of 3 samples at offset 3 goes past the end of row \
             0 of channel 0 of image 0 in RowInterleaved order; expected at most 2"
        );
        // A planar run crosses rows and channels freely.
        let (mut writer, _) = open(&planar());
        writer
            .write_at(0, SampleSlice::U16(&samples()[..17]))
            .expect("across a row and a channel");
        writer
            .write_at(17, SampleSlice::U16(&samples()[17..]))
            .expect("the rest");
        writer.finish().expect("finishes");
    }

    #[test]
    fn step_3_6_finish_on_an_incomplete_image() {
        let (mut writer, log) = open(&planar());
        first_run(&mut writer);
        assert_eq!((writer.image_index(), writer.remaining()), (Some(0), 27));
        let calls = log.borrow().calls.len();
        let error = writer.finish().expect_err("incomplete");
        assert_eq!(kind(&error), "InvalidRequest");
        assert_eq!(
            error.to_string(),
            "invalid request: finish: image 0 is incomplete, 27 of its 30 samples are still \
             owed; expected every image complete"
        );
        assert_eq!(log.borrow().calls.len(), calls, "finish wrote");
        // Before any sample, too.
        let (writer, _) = open(&planar());
        assert_eq!(writer.remaining(), 30);
        assert_eq!(
            kind(&writer.finish().expect_err("incomplete")),
            "InvalidRequest"
        );
    }

    /// An empty run at the expected offset does nothing: no call on the sink, no change of
    /// state, and the bytes are those of a write without it.
    #[test]
    fn an_empty_run_at_the_expected_offset_does_nothing() {
        for document in [planar(), interleaved()] {
            let (mut writer, log) = open(&document);
            let calls = log.borrow().calls.len();
            writer.write_at(0, SampleSlice::U16(&[])).expect("empty");
            first_run(&mut writer);
            writer.write_at(3, SampleSlice::U16(&[])).expect("empty");
            assert_eq!(writer.remaining(), 27);
            assert_eq!(
                log.borrow().calls.len(),
                calls,
                "the first run is still held"
            );
            rest(&mut writer, document.images()[0].feed_order());
            writer.finish().expect("finishes");
            assert_eq!(log.borrow().bytes, clean(&document));
        }
        // Not even the header of an image whose first samples have not arrived.
        let document = Document::from(spec(5, 3, 2, FeedOrder::Planar));
        let mut two = document.clone();
        two.push(spec(5, 3, 2, FeedOrder::Planar));
        let (mut writer, log) = open(&two);
        writer
            .write_image(SampleSlice::U16(&samples()))
            .expect("image 0");
        let calls = log.borrow().calls.len();
        writer.write_at(0, SampleSlice::U16(&[])).expect("empty");
        assert_eq!(
            log.borrow().calls.len(),
            calls,
            "the empty run wrote a header"
        );
        writer
            .write_image(SampleSlice::U16(&samples()))
            .expect("image 1");
        writer.finish().expect("finishes");
        assert_eq!(log.borrow().bytes, clean(&two));
    }

    /// Two faults in one call: the earlier step is the one reported.
    #[test]
    fn station_3_reports_the_first_of_two_faults() {
        let whole = |w: &mut Writer<Recording>| {
            w.write_image(SampleSlice::U16(&samples())).expect("writes");
        };
        // 2 before 3: complete, and the wrong variant.
        let text = trips(&planar(), whole, |w| {
            w.write_image(SampleSlice::U8(&[0; 3]))
        });
        assert!(text.contains("every image is complete"), "{text}");
        // 3 before 4: the wrong variant, and the wrong length.
        let text = trips(&planar(), nothing, |w| {
            w.write_image(SampleSlice::U8(&[0; 3]))
        });
        assert!(text.contains("samples of U8"), "{text}");
        // 3 before 5: the wrong variant at the wrong offset.
        let text = trips(&planar(), first_run, |w| {
            w.write_at(9, SampleSlice::U8(&[0]))
        });
        assert!(text.contains("samples of U8"), "{text}");
        // 4 before 4: begun, and the wrong length.
        let text = trips(&planar(), first_run, |w| {
            w.write_image(SampleSlice::U16(&[0; 3]))
        });
        assert!(text.contains("partly written"), "{text}");
        // 5: the wrong offset before a run past the end.
        let text = trips(&planar(), first_run, |w| {
            w.write_at(4, SampleSlice::U16(&[0; 40]))
        });
        assert!(text.contains("expected 3"), "{text}");
    }
}
