//! Criterion *Every stored form decodes to the input*: the sets of § Options → The test matrix,
//! each one table of axis values and one loop over their product, each unit named by its axis
//! values so that a failure names its combination. Every unit is a few hundred bytes of image
//! and is reread; no unit asserts expected bytes.
//!
//! The FITS sets are also the criterion *Differential FITS check, for writing*: `fitsrs` reads
//! every file they write, and the samples, the HDU count and each data unit's length must be
//! the expectation, computed for unsigned input by the integer flip. That half calls no reader
//! of this crate, so it runs in a build with `write` and `fits` alone; this crate's reread is
//! added where `read` is on. Every record of every header parses under Appendix A.
//!
//! The XISF sets are the codecs': every codec with and without shuffling over every sample
//! format, compressible and random samples, each supply; the zlib level sweep; and the two
//! criteria a sweep assumes, *Every level decodes to the input, and the level property states
//! it* and *A swept option changes only what it owns*; and the subblock set, every
//! `Subblocks` value on each compressed spelling, with the named split shapes no set reaches,
//! the criterion *A stated subblock size is honoured exactly*; and the checksum set, each
//! digest on each coding, which checks every `checksum` attribute against a digest the test
//! computes itself over the stored bytes. Each unit the query and the write are compared on is
//! written on both sink kinds, a seekable one reserving the header a compressed or checksummed
//! unit writes last. They reread every unit, so they need `read`.

#![cfg(feature = "write")]

mod common;

#[cfg(feature = "fits")]
mod fits {
    use std::io::Cursor;
    use std::time::{Duration, UNIX_EPOCH};

    use astroframe::{
        Cause, Conformance, Document, Effect, FitsLayout, Format, ImageSpec, Keyword, SampleFormat,
        Subject, WriteOptions, WritePlan,
    };

    use super::common::appendix_a::{Record, Value, assert_every_record_parses};
    use super::common::independent::{assert_fitsrs_reads, stored};
    use super::common::roundtrip::Native;

    /// What a test names of a finding.
    type Shape = (Effect, Option<Cause>);

    // ------------------------------------------------------------------ the axes

    const LAYOUTS: [FitsLayout; 3] = [
        FitsLayout::Derived,
        FitsLayout::PrimaryImage,
        FitsLayout::Extensions,
    ];

    const IMAGE_COUNTS: [usize; 3] = [1, 2, 3];

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum DocumentKeywords {
        Absent,
        Ordinary,
        /// The copies of a data-less primary's mandatory cards a read of one hands back.
        Structural,
    }

    const DOCUMENT_KEYWORDS: [DocumentKeywords; 3] = [
        DocumentKeywords::Absent,
        DocumentKeywords::Ordinary,
        DocumentKeywords::Structural,
    ];

    const CHECKSUMS: [bool; 2] = [false, true];

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Sink {
        Sequential,
        Seekable,
    }

    const SINKS: [Sink; 2] = [Sink::Sequential, Sink::Seekable];

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Supply {
        Whole,
        /// `write_at` in runs of seven samples, which straddle rows and channels.
        Runs,
    }

    const SUPPLIES: [Supply; 2] = [Supply::Whole, Supply::Runs];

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

    // ------------------------------------------------------------------ one unit

    fn options() -> WriteOptions {
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        WriteOptions::new(Format::Fits).with_creation_time(time)
    }

    /// `count` samples of `format` from a seeded generator, every bit pattern reachable, NaN
    /// payloads and signed zeros among them.
    fn seeded(format: SampleFormat, count: usize, seed: u64) -> Native {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut values: Vec<u64> = (0..count).map(|_| next()).collect();
        // The extremes of each width ride at the front.
        for (slot, v) in values.iter_mut().zip([0, u64::MAX, 1 << 63, (1 << 63) - 1]) {
            *slot = v;
        }
        match format {
            SampleFormat::U8 => Native::U8(values.iter().map(|&v| v as u8).collect()),
            SampleFormat::U16 => Native::U16(values.iter().map(|&v| v as u16).collect()),
            SampleFormat::U32 => Native::U32(values.iter().map(|&v| v as u32).collect()),
            SampleFormat::U64 => Native::U64(values),
            SampleFormat::I16 => Native::I16(values.iter().map(|&v| v as i16).collect()),
            SampleFormat::I32 => Native::I32(values.iter().map(|&v| v as i32).collect()),
            SampleFormat::I64 => Native::I64(values.iter().map(|&v| v as i64).collect()),
            SampleFormat::F32 => Native::F32(values.iter().map(|&v| v as u32).collect()),
            SampleFormat::F64 => Native::F64(values),
            other => panic!("not a sample format of the crate: {other:?}"),
        }
    }

    /// The bytes `plan` writes on `sink`, the samples of each image supplied by `supply`.
    fn write(plan: WritePlan, sink: Sink, supply: Supply, samples: &[Native]) -> Vec<u8> {
        fn feed<W: std::io::Write>(
            mut writer: astroframe::Writer<W>,
            supply: Supply,
            samples: &[Native],
        ) -> W {
            for image in samples {
                match supply {
                    Supply::Whole => {
                        writer
                            .write_image(image.to_samples().as_slice())
                            .expect("writes");
                    }
                    Supply::Runs => {
                        for from in (0..image.len()).step_by(7) {
                            let to = image.len().min(from + 7);
                            let run = image.range(from, to).to_samples();
                            writer.write_at(from, run.as_slice()).expect("writes");
                        }
                    }
                }
            }
            writer.finish().expect("finishes").0
        }
        match sink {
            Sink::Sequential => feed(plan.sequential(Vec::new()).expect("opens"), supply, samples),
            Sink::Seekable => feed(
                plan.seekable(Cursor::new(Vec::new())).expect("opens"),
                supply,
                samples,
            )
            .into_inner(),
        }
    }

    /// This crate's reader, at `Limits::default()`, rereads the images `want` stores, in order,
    /// each sample by its bits.
    #[cfg(feature = "read")]
    fn reread(bytes: &[u8], want: &[Native], what: &str) {
        use super::common::roundtrip::assert_same_samples;
        let mut reader = astroframe::Reader::sequential(Cursor::new(bytes)).expect("reads");
        for (i, want) in want.iter().enumerate() {
            assert!(reader.next_image().expect("walks"), "{what}: image {i}");
            let back = reader.read_samples().expect("samples");
            assert_same_samples(&back, stored(want), &format!("{what}: reread image {i}"));
        }
        assert!(
            !reader.next_image().expect("walks"),
            "{what}: an image more"
        );
    }

    /// Without `read` there is no reader of this crate to reread with; `fitsrs` still reads
    /// every file.
    #[cfg(not(feature = "read"))]
    fn reread(_: &[u8], _: &[Native], _: &str) {}

    /// Criteria 27, *The query and the write agree*, and 28, *No silent loss*, on a unit: the
    /// plan is pure and its verdict the outcome, and its reread, diffed against
    /// `WritePlan::document()` per category, differs exactly where a finding says.
    #[cfg(feature = "read")]
    fn agree(options: &WriteOptions, document: &Document, samples: &[Native], what: &str) {
        super::common::agree::assert_query_and_write_agree(options, document, samples, what);
    }

    /// Without `read` there is no reread to diff.
    #[cfg(not(feature = "read"))]
    fn agree(_: &WriteOptions, _: &Document, _: &[Native], _: &str) {}

    /// Criterion 53, *The setting moves nothing else*: a document whose `Strict` plan has no
    /// finding with cause `Conformance` is written as the same bytes under `Lenient`. Returns
    /// whether the unit is such a document.
    fn the_setting_moves_nothing_else(
        options: &WriteOptions,
        document: &Document,
        samples: &[Native],
        strict: &[u8],
        what: &str,
    ) -> bool {
        assert_eq!(options.conformance, Conformance::Strict, "{what}");
        let plan = options.plan(document);
        let named = plan
            .report()
            .findings()
            .iter()
            .any(|f| f.cause() == Some(Cause::Conformance));
        if named {
            return false;
        }
        let lenient = options.clone().with_conformance(Conformance::Lenient);
        let bytes = write(
            lenient.plan(document),
            Sink::Sequential,
            Supply::Whole,
            samples,
        );
        assert!(
            bytes == strict,
            "{what}: Lenient writes other bytes than Strict"
        );
        true
    }

    /// The names of a header's records, `END` excluded.
    fn names(records: &[Record]) -> Vec<&str> {
        records
            .iter()
            .filter_map(|r| match r {
                Record::Value { name, .. } | Record::Commentary { name, .. } => Some(name.as_str()),
                Record::End => None,
            })
            .collect()
    }

    fn integer(records: &[Record], key: &str) -> Option<u64> {
        records.iter().find_map(|r| match r {
            Record::Value {
                name,
                value: Some(Value::Integer(v)),
                ..
            } if name == key => v.parse().ok(),
            _ => None,
        })
    }

    // ------------------------------------------------------------------ the FITS product

    /// The image at position `i` of a product document: three shapes, so that the HDUs of one
    /// file differ in `BITPIX`, `NAXIS` and the flip. Each carries a keyword of its own and an
    /// `INHERIT = T`, which no `Strict` output may hold.
    fn product_image(i: usize) -> ImageSpec {
        let (channels, format) = [
            (1, SampleFormat::U16),
            (3, SampleFormat::I32),
            (1, SampleFormat::F32),
        ][i];
        let mut spec = ImageSpec::new(5, 3, channels, format).expect("sizes");
        spec.keywords_mut()
            .push(Keyword::string("IMAGE", &format!("image {i}")));
        spec.keywords_mut().push(Keyword::literal("INHERIT", "T"));
        spec
    }

    fn product_document(images: usize, keywords: DocumentKeywords) -> Document {
        let mut document = Document::new();
        for i in 0..images {
            document.push(product_image(i));
        }
        let list = document.keywords_mut();
        match keywords {
            DocumentKeywords::Absent => {}
            DocumentKeywords::Ordinary => {
                list.push(Keyword::string("ORIGIN", "the matrix"));
                list.push(Keyword::literal("EQUINOX", "2000.0").with_comment("J2000"));
            }
            DocumentKeywords::Structural => {
                list.push(Keyword::literal("SIMPLE", "T"));
                list.push(Keyword::literal("BITPIX", "8"));
                list.push(Keyword::literal("NAXIS", "0"));
                list.push(Keyword::literal("EXTEND", "T"));
                list.push(Keyword::literal("INHERIT", "T"));
            }
        }
        document
    }

    /// The document-scope `Note`s of § Writing FITS → HDU layout that apply to a case, and the
    /// finding on each document keyword under an owned name under `PrimaryImage`.
    fn layout_notes(
        layout: FitsLayout,
        images: usize,
        keywords: DocumentKeywords,
    ) -> (Vec<Shape>, Vec<Shape>) {
        use DocumentKeywords::{Absent, Structural};
        let note_tf = (Effect::Note, Some(Cause::TargetFormat));
        let note_wo = (Effect::Note, Some(Cause::WriterOwned));
        let document = match (layout, keywords) {
            // The first image in the primary of a multi-image file with no document keywords.
            (FitsLayout::Derived | FitsLayout::PrimaryImage, Absent) if images > 1 => {
                vec![note_tf]
            }
            // `PrimaryImage` with document keywords.
            (FitsLayout::PrimaryImage, k) if k != Absent => vec![note_tf],
            // `Extensions` with no document keywords.
            (FitsLayout::Extensions, Absent) => vec![note_wo],
            _ => vec![],
        };
        // `PrimaryImage`: each copy of a data-less primary's cards agrees with one and is not
        // written; `INHERIT = T` in a document list is never carried.
        let owned = match (layout, keywords) {
            (FitsLayout::PrimaryImage, Structural) => vec![
                note_wo,
                note_wo,
                note_wo,
                note_wo,
                (Effect::NotWritten, Some(Cause::WriterOwned)),
            ],
            _ => vec![],
        };
        (document, owned)
    }

    /// The FITS product, on a 5 × 3 image: 3 layouts × 3 image counts × 3 document-keyword
    /// states × 2 checksum × 2 sinks × 2 supplies, 216 units. Each asserts the HDU sequence the
    /// layout names on the bytes, the layout's notes, no `INHERIT` card, the checksum cards
    /// where asked, and that `fitsrs` and this crate's reader see that sequence and the
    /// samples. Every sink and supply of one plan writes the same bytes.
    #[test]
    fn the_fits_product() {
        let mut units = 0;
        let mut unmoved = 0;
        for layout in LAYOUTS {
            for images in IMAGE_COUNTS {
                for keywords in DOCUMENT_KEYWORDS {
                    for checksum in CHECKSUMS {
                        let case = format!(
                            "{layout:?}, {images} images, {keywords:?} document keywords, \
                             fits_checksum = {checksum}"
                        );
                        let document = product_document(images, keywords);
                        let samples: Vec<Native> = document
                            .images()
                            .iter()
                            .enumerate()
                            .map(|(i, image)| {
                                seeded(image.sample_format(), image.sample_count(), i as u64)
                            })
                            .collect();
                        let options = options()
                            .with_fits_layout(layout)
                            .with_fits_checksum(checksum);
                        let plan = options.plan(&document);
                        assert!(!plan.is_refused(), "{case}: {}", plan.report());
                        let (document_notes, owned) = layout_notes(layout, images, keywords);
                        let findings = plan.report().findings();
                        let got: Vec<_> = findings
                            .iter()
                            .filter(|f| {
                                f.subject() == Subject::Document
                                    && f.image().is_none()
                                    && f.position().is_none()
                            })
                            .map(|f| (f.effect(), f.cause()))
                            .collect();
                        assert_eq!(got, document_notes, "{case}: the layout notes");
                        let got: Vec<_> = findings
                            .iter()
                            .filter(|f| {
                                f.image().is_none()
                                    && matches!(f.subject(), Subject::Keyword(_))
                                    && f.position().is_some_and(|p| {
                                        document.keywords()[p].name() != "INHERIT"
                                            || layout == FitsLayout::PrimaryImage
                                    })
                            })
                            .map(|f| (f.effect(), f.cause()))
                            .collect();
                        assert_eq!(got, owned, "{case}: the document keywords' findings");
                        agree(&options, &document, &samples, &case);
                        let mut reference: Option<Vec<u8>> = None;
                        for sink in SINKS {
                            for supply in SUPPLIES {
                                let what = format!("{case}, {sink:?} sink, {supply:?} supply");
                                let bytes = write(options.plan(&document), sink, supply, &samples);
                                match &reference {
                                    None => reference = Some(bytes.clone()),
                                    Some(first) => assert!(
                                        bytes == *first,
                                        "{what}: the bytes differ from the first unit's"
                                    ),
                                }
                                product_unit(&bytes, &document, layout, keywords, checksum, &what);
                                let want: Vec<Option<Native>> = dataless(layout, keywords)
                                    .then_some(None)
                                    .into_iter()
                                    .chain(samples.iter().map(|s| Some(stored(s))))
                                    .collect();
                                assert_fitsrs_reads(&bytes, &want, &what);
                                reread(&bytes, &samples, &what);
                                units += 1;
                            }
                        }
                        let reference = reference.expect("a unit was written");
                        if the_setting_moves_nothing_else(
                            &options, &document, &samples, &reference, &case,
                        ) {
                            unmoved += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(units, 216);
        assert!(
            unmoved > 0,
            "no unit of the product has a Strict plan without Conformance"
        );
    }

    fn dataless(layout: FitsLayout, keywords: DocumentKeywords) -> bool {
        match layout {
            FitsLayout::Derived => keywords != DocumentKeywords::Absent,
            FitsLayout::PrimaryImage => false,
            _ => true,
        }
    }

    /// The HDU sequence of one product unit, asserted on the classified records.
    fn product_unit(
        bytes: &[u8],
        document: &Document,
        layout: FitsLayout,
        keywords: DocumentKeywords,
        checksum: bool,
        what: &str,
    ) {
        let headers = assert_every_record_parses(bytes, what);
        let dataless = dataless(layout, keywords);
        assert_eq!(
            headers.len(),
            document.images().len() + usize::from(dataless),
            "{what}: the HDU count"
        );
        // Every document keyword but `INHERIT`, which no primary carries.
        let document_names: Vec<&str> = document
            .keywords()
            .iter()
            .map(|k| k.name())
            .filter(|&n| n != "INHERIT")
            .collect();
        for (h, records) in headers.iter().enumerate() {
            let what = format!("{what}: HDU {h}");
            let names = names(records);
            assert_eq!(
                names[0],
                if h == 0 { "SIMPLE" } else { "XTENSION" },
                "{what}"
            );
            assert!(!names.contains(&"INHERIT"), "{what}: an INHERIT card");
            if checksum {
                assert_eq!(names[names.len() - 2..], ["DATASUM", "CHECKSUM"], "{what}");
            } else {
                assert!(!names.contains(&"DATASUM") && !names.contains(&"CHECKSUM"));
            }
            let image = if dataless { h.checked_sub(1) } else { Some(h) };
            let Some(image) = image else {
                // The data-less primary: no axes, and the document keywords.
                assert_eq!(integer(records, "NAXIS"), Some(0), "{what}");
                assert_eq!(integer(records, "BITPIX"), Some(8), "{what}");
                for name in &document_names {
                    assert!(names.contains(name), "{what}: {name} is missing");
                }
                assert!(!names.contains(&"IMAGE"), "{what}: an image's keyword");
                continue;
            };
            let spec = &document.images()[image];
            let naxis = if spec.channels() > 1 { 3 } else { 2 };
            assert_eq!(integer(records, "NAXIS"), Some(naxis), "{what}");
            assert_eq!(integer(records, "NAXIS1"), Some(5), "{what}");
            assert_eq!(integer(records, "NAXIS2"), Some(3), "{what}");
            let own = records.iter().any(|r| {
                matches!(r, Record::Value { name, value: Some(Value::String(v)), .. }
                    if name == "IMAGE" && v.trim_end() == format!("image {image}"))
            });
            assert!(own, "{what}: the image's own keyword");
            // Document keywords sit in the primary under `PrimaryImage`, after the image's own,
            // and nowhere else; the owned copies there are not written.
            let carries = layout == FitsLayout::PrimaryImage
                && h == 0
                && keywords == DocumentKeywords::Ordinary;
            for name in ["ORIGIN", "EQUINOX"] {
                assert_eq!(names.contains(&name), carries, "{what}: {name}");
            }
            if carries {
                let at = |n: &str| names.iter().position(|x| *x == n).expect("present");
                assert!(at("IMAGE") < at("ORIGIN"), "{what}: the document's after");
            }
        }
    }

    // ------------------------------------------------------------------ the FITS formats

    /// The FITS formats: 9 sample formats × 2 checksum × 2 sinks, 36 units, each a 5 × 3 image
    /// of three channels reread by `fitsrs` and by this crate's reader.
    #[test]
    fn the_fits_formats() {
        let mut units = 0;
        for format in FORMATS {
            for checksum in CHECKSUMS {
                for sink in SINKS {
                    let what = format!("{format:?}, fits_checksum = {checksum}, {sink:?} sink");
                    let document = Document::from(ImageSpec::new(5, 3, 3, format).expect("sizes"));
                    let samples = vec![seeded(format, 45, format.bytes().into())];
                    let options = options().with_fits_checksum(checksum);
                    let plan = options.plan(&document);
                    assert!(!plan.is_refused(), "{what}: {}", plan.report());
                    agree(&options, &document, &samples, &what);
                    let bytes = write(plan, sink, Supply::Whole, &samples);
                    assert!(
                        the_setting_moves_nothing_else(
                            &options, &document, &samples, &bytes, &what
                        ),
                        "{what}: a Conformance finding on a plain image"
                    );
                    let headers = assert_every_record_parses(&bytes, &what);
                    assert_eq!(headers.len(), 1, "{what}");
                    assert_eq!(integer(&headers[0], "NAXIS3"), Some(3), "{what}");
                    assert_fitsrs_reads(&bytes, &[Some(stored(&samples[0]))], &what);
                    reread(&bytes, &samples, &what);
                    units += 1;
                }
            }
        }
        assert_eq!(units, 36);
    }

    // ------------------------------------------------------------------ the FITS cards

    /// The cards set rereads every unit, which needs this crate's reader.
    #[cfg(feature = "read")]
    mod cards {
        use super::super::common::roundtrip::tuple;
        use super::*;
        use astroframe::{Conformance, FitsStringPadding};

        const PADDINGS: [FitsStringPadding; 2] =
            [FitsStringPadding::Eight, FitsStringPadding::Natural];

        /// The FITS cards: both string paddings × the card boundary sweep. Each unit is one
        /// keyword `K` on a 1 × 1 image, its records classified under Appendix A, reread, and
        /// either equal to the input or carrying a `NotWritten` or `Altered` finding, never both.
        /// The two paddings of one case reread as the same tuples and differ only in the
        /// keyword's own records.
        #[test]
        fn the_fits_cards() {
            let mut cases = Vec::new();
            // Sweep 1: string lengths 0 to 300 crossed with seven comment states.
            for length in 0..=300 {
                let value = "x".repeat(length);
                // The record that ends the string: the first, up to 68 characters; past that a
                // `CONTINUE` record holding the last substring of at most 67.
                let last = if length <= 68 {
                    length
                } else {
                    length - 67 * ((length - 1) / 67)
                };
                let room = 65usize.saturating_sub(last);
                let comments = [
                    None,
                    Some(String::new()),
                    Some("c".into()),
                    Some("c".repeat(room)),
                    Some("c".repeat(room + 1)),
                    Some("c".repeat(67)),
                    Some("c".repeat(68)),
                ];
                for comment in comments {
                    let what = format!(
                        "sweep 1, length {length}, comment {:?}",
                        comment.as_ref().map(String::len)
                    );
                    let mut keyword = Keyword::string("K", &value);
                    if let Some(c) = &comment {
                        keyword = keyword.with_comment(c);
                    }
                    cases.push((what, keyword));
                }
            }
            // Sweep 2: string lengths 60 to 140 with a quote at each offset.
            for length in 60..=140 {
                for at in 0..length {
                    let value: String = (0..length)
                        .map(|i| if i == at { '\'' } else { 'q' })
                        .collect();
                    let what = format!("sweep 2, length {length}, quote at {at}");
                    cases.push((what, Keyword::string("K", &value)));
                }
            }
            let mut units = 0;
            for (case, keyword) in &cases {
                let mut written = Vec::new();
                for padding in PADDINGS {
                    let what = format!("{case}, {padding:?}");
                    let mut spec = ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes");
                    spec.keywords_mut().push(keyword.clone());
                    let document = Document::from(spec);
                    let options = options()
                        .with_conformance(Conformance::Strict)
                        .with_fits_string_padding(padding);
                    let plan = options.plan(&document);
                    assert!(!plan.is_refused(), "{what}: {}", plan.report());
                    let lost = plan.report().findings().iter().any(|f| {
                        f.position() == Some(0)
                            && matches!(f.effect(), Effect::NotWritten | Effect::Altered)
                    });
                    let samples = [Native::U8(vec![7])];
                    agree(&options, &document, &samples, &what);
                    let bytes = write(plan, Sink::Sequential, Supply::Whole, &samples);
                    the_setting_moves_nothing_else(&options, &document, &samples, &bytes, &what);
                    let mut headers = assert_every_record_parses(&bytes, &what);
                    let back_tuple = card_reread(&bytes).as_ref().map(tuple);
                    let equal = back_tuple == Some(tuple(keyword));
                    assert!(
                        equal != lost,
                        "{what}: reread {back_tuple:?}, a loss reported: {lost}"
                    );
                    written.push((headers.remove(0), back_tuple));
                    units += 1;
                }
                // The paddings: the same tuples, and the same records but for `K`'s own.
                let (eight, natural) = (&written[0], &written[1]);
                assert_eq!(eight.1, natural.1, "{case}: the paddings reread apart");
                assert_eq!(eight.0.len(), natural.0.len(), "{case}: the record counts");
                for (a, b) in eight.0.iter().zip(&natural.0) {
                    let own = matches!(a, Record::Value { name, .. } if name == "K")
                        || matches!(a, Record::Commentary { name, .. } if name == "CONTINUE");
                    if !own {
                        assert_eq!(a, b, "{case}: a record outside the string card differs");
                    }
                }
            }
            assert_eq!(units, 2 * cases.len());
        }

        /// The one non-structural keyword a written 1 × 1 `U8` file rereads with, if any.
        fn card_reread(bytes: &[u8]) -> Option<Keyword> {
            let mut reader = astroframe::Reader::sequential(Cursor::new(bytes)).expect("reads");
            assert!(reader.next_image().expect("an image"));
            let header = reader.current_header().expect("a header");
            let mut rest = header
                .keywords()
                .iter()
                .filter(|k| {
                    !matches!(
                        k.name(),
                        "SIMPLE" | "BITPIX" | "NAXIS" | "NAXIS1" | "NAXIS2"
                    )
                })
                .cloned();
            let first = rest.next();
            assert!(rest.next().is_none(), "more than one keyword reread");
            first
        }
    }
}

#[cfg(all(feature = "xisf", feature = "read"))]
mod xisf {
    use std::io::Cursor;
    use std::time::{Duration, UNIX_EPOCH};

    use astroframe::{
        BlockLocation, ByteOrder, Checksum, Codec, Compression, Document, Effect, FeedOrder,
        Finding, Format, ImageSpec, Limits, PixelStorage, SampleFormat, SampleRange, SinkKind,
        Subblocks, Subject, WriteOptions, WritePlan,
    };

    use super::common::agree::assert_query_and_write_agree_on;
    use super::common::roundtrip::{Native, assert_same_samples};
    use super::common::xml::assert_xisf_header_parses;

    /// The sink kinds every unit the query and the write are compared on is written on.
    const BOTH: &[SinkKind] = &[SinkKind::Sequential, SinkKind::Seekable];

    // ------------------------------------------------------------------ the axes

    /// Each digest by the primary spelling of Table 9, which §10.5 writes in a `checksum`
    /// attribute: a table, not the writer's `Checksum::as_str`.
    const DIGESTS: [(Checksum, &str); 5] = [
        (Checksum::Sha1, "sha-1"),
        (Checksum::Sha256, "sha-256"),
        (Checksum::Sha512, "sha-512"),
        (Checksum::Sha3_256, "sha3-256"),
        (Checksum::Sha3_512, "sha3-512"),
    ];

    /// No compression, then each codec this build writes, with and without shuffling: five
    /// spellings with "none" in a build without `libzstd`.
    #[cfg(not(feature = "libzstd"))]
    const CODINGS: [Option<(Codec, bool)>; 5] = [
        None,
        Some((Codec::Zlib, false)),
        Some((Codec::Zlib, true)),
        Some((Codec::Lz4, false)),
        Some((Codec::Lz4, true)),
    ];

    /// No compression, then each codec this build writes, with and without shuffling: seven
    /// spellings with "none" under `libzstd`, whose zstd rows are reread through the reader's
    /// `ruzstd` decoder under the default `Limits`.
    #[cfg(feature = "libzstd")]
    const CODINGS: [Option<(Codec, bool)>; 7] = [
        None,
        Some((Codec::Zlib, false)),
        Some((Codec::Zlib, true)),
        Some((Codec::Lz4, false)),
        Some((Codec::Lz4, true)),
        Some((Codec::Zstd, false)),
        Some((Codec::Zstd, true)),
    ];

    /// The core product's units: 9,072 under `libzstd`, 6,480 without it, where the build
    /// computes every digest; a sixth of that without `checksum`.
    #[cfg(not(feature = "libzstd"))]
    const CORE_UNITS: usize = 6_480;

    /// The core product's units: 9,072 under `libzstd`, 6,480 without it, where the build
    /// computes every digest; a sixth of that without `checksum`.
    #[cfg(feature = "libzstd")]
    const CORE_UNITS: usize = 9_072;

    /// The subblock set's units: 672 under `libzstd`, 448 without it, where the build
    /// computes SHA-1; half of that without `checksum`.
    #[cfg(not(feature = "libzstd"))]
    const SUBBLOCK_UNITS: usize = 448;

    /// The subblock set's units: 672 under `libzstd`, 448 without it, where the build
    /// computes SHA-1; half of that without `checksum`.
    #[cfg(feature = "libzstd")]
    const SUBBLOCK_UNITS: usize = 672;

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

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Samples {
        /// A slow ramp, which every codec shrinks.
        Ramp,
        /// Seeded random bits, which no codec shrinks: the raw fallback's fixture.
        Random,
    }

    const SAMPLES: [Samples; 2] = [Samples::Ramp, Samples::Random];

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Supply {
        Whole,
        /// `write_at` in runs of seven samples.
        Runs,
    }

    const SUPPLIES: [Supply; 2] = [Supply::Whole, Supply::Runs];

    /// Each place a pixel block is stored (§10.3).
    const LOCATIONS: [BlockLocation; 3] = [
        BlockLocation::Attachment,
        BlockLocation::EmbeddedBase64,
        BlockLocation::EmbeddedBase16,
    ];

    /// The `XISF:CompressionLevel` of zlib levels 1 to 9, as §11.4.2's 1 to 100 scale puts
    /// them: a table, not the writer's formula.
    const ZLIB_LEVELS: [(i32, &str); 9] = [
        (1, "12"),
        (2, "23"),
        (3, "34"),
        (4, "45"),
        (5, "56"),
        (6, "67"),
        (7, "78"),
        (8, "89"),
        (9, "100"),
    ];

    // ------------------------------------------------------------------ one unit

    fn options() -> WriteOptions {
        let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        WriteOptions::new(Format::Xisf).with_creation_time(time)
    }

    /// A `width × height × channels` image of `format` that writes under `Strict`: a signed
    /// one states its Table 11 pair, which XISF stores unsigned, and a float one its range.
    fn spec(format: SampleFormat, width: u32, height: u32, channels: u32) -> ImageSpec {
        let spec = ImageSpec::new(width, height, channels, format).expect("sizes");
        let bzero = match format {
            SampleFormat::I16 => Some(32768.0),
            SampleFormat::I32 => Some(2_147_483_648.0),
            SampleFormat::I64 => Some(9_223_372_036_854_775_808.0),
            _ => None,
        };
        let mut spec = match bzero {
            Some(bzero) => spec
                .with_fits_scaling(1.0, bzero)
                .expect("the Table 11 pair"),
            None => spec,
        };
        if matches!(format, SampleFormat::F32 | SampleFormat::F64) {
            spec.bounds = SampleRange::new(0.0, 1.0);
        }
        spec
    }

    fn coded(coding: Option<(Codec, bool)>) -> WriteOptions {
        match coding {
            None => options(),
            Some((codec, shuffle)) => {
                options().with_compression(Compression::new(codec).with_shuffle(shuffle))
            }
        }
    }

    /// `count` samples of `format`: the ramp, or random bits from a seeded generator.
    fn samples(format: SampleFormat, count: usize, kind: Samples, seed: u64) -> Native {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let values: Vec<u64> = (0..count as u64)
            .map(|i| match kind {
                Samples::Ramp => i / 4,
                Samples::Random => {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    state
                }
            })
            .collect();
        match format {
            SampleFormat::U8 => Native::U8(values.iter().map(|&v| v as u8).collect()),
            SampleFormat::U16 => Native::U16(values.iter().map(|&v| v as u16).collect()),
            SampleFormat::U32 => Native::U32(values.iter().map(|&v| v as u32).collect()),
            SampleFormat::U64 => Native::U64(values),
            SampleFormat::I16 => Native::I16(values.iter().map(|&v| v as i16).collect()),
            SampleFormat::I32 => Native::I32(values.iter().map(|&v| v as i32).collect()),
            SampleFormat::I64 => Native::I64(values.iter().map(|&v| v as i64).collect()),
            SampleFormat::F32 => Native::F32(match kind {
                Samples::Ramp => values.iter().map(|&v| (v as f32).to_bits()).collect(),
                Samples::Random => values.iter().map(|&v| v as u32).collect(),
            }),
            SampleFormat::F64 => Native::F64(match kind {
                Samples::Ramp => values.iter().map(|&v| (v as f64).to_bits()).collect(),
                Samples::Random => values,
            }),
            other => panic!("not a sample format of the crate: {other:?}"),
        }
    }

    /// What the reader hands back for `supplied`: a signed image is stored under its Table 11
    /// pair, unsigned, its sign bit flipped.
    fn reread_as(supplied: &Native) -> Native {
        match supplied {
            Native::I16(_) | Native::I32(_) | Native::I64(_) => supplied.flipped(),
            other => other.clone(),
        }
    }

    /// The little-endian bytes of `stored` samples: a block as it is stored before any
    /// shuffle.
    fn le(stored: &Native) -> Vec<u8> {
        bytes_of(stored, false)
    }

    /// The bytes of `stored` samples, each in the byte order asked: the test's own reading of
    /// §10.4.
    fn bytes_of(stored: &Native, big: bool) -> Vec<u8> {
        macro_rules! bytes {
            ($v:expr) => {
                $v.iter()
                    .flat_map(|x| match big {
                        true => x.to_be_bytes(),
                        false => x.to_le_bytes(),
                    })
                    .collect()
            };
        }
        match stored {
            Native::U8(v) => v.clone(),
            Native::U16(v) => bytes!(v),
            Native::U32(v) | Native::F32(v) => bytes!(v),
            Native::U64(v) | Native::F64(v) => bytes!(v),
            other => panic!("{other:?} is not a stored XISF type"),
        }
    }

    /// The block `spec` stores `stored` as, before any shuffle: under `Normal` storage each
    /// pixel's channels one after another, where the samples hold each channel whole, then each
    /// sample in the byte order asked (§10.4).
    fn block_bytes(stored: &Native, order: ByteOrder, spec: &ImageSpec) -> Vec<u8> {
        let channels = spec.channels() as usize;
        let mut block = stored.clone();
        if spec.pixel_storage == Some(PixelStorage::Normal) && channels > 1 {
            let plane = stored.len() / channels;
            block = Native::empty(stored.format());
            for j in 0..stored.len() {
                let at = (j % channels) * plane + j / channels;
                block.extend(&stored.range(at, at + 1));
            }
        }
        bytes_of(&block, order == ByteOrder::Big)
    }

    /// The bytes `plan` writes on a sequential sink, each image supplied by `supply`, and the
    /// final report.
    fn write(
        plan: WritePlan,
        supply: Supply,
        images: &[Native],
    ) -> (Vec<u8>, astroframe::WriteReport) {
        write_to(plan, SinkKind::Sequential, supply, images)
    }

    /// The bytes `plan` writes on a `sink` of that kind, each image supplied by `supply`, and
    /// the final report.
    fn write_to(
        plan: WritePlan,
        sink: SinkKind,
        supply: Supply,
        images: &[Native],
    ) -> (Vec<u8>, astroframe::WriteReport) {
        fn feed<W: std::io::Write>(
            mut writer: astroframe::Writer<W>,
            supply: Supply,
            images: &[Native],
        ) -> (W, astroframe::WriteReport) {
            for image in images {
                match supply {
                    Supply::Whole => writer
                        .write_image(image.to_samples().as_slice())
                        .expect("writes"),
                    Supply::Runs => {
                        for from in (0..image.len()).step_by(7) {
                            let to = image.len().min(from + 7);
                            let run = image.range(from, to).to_samples();
                            writer.write_at(from, run.as_slice()).expect("writes");
                        }
                    }
                }
            }
            writer.finish().expect("finishes")
        }
        match sink {
            SinkKind::Seekable => {
                let writer = plan.seekable(Cursor::new(Vec::new())).expect("opens");
                let (sink, report) = feed(writer, supply, images);
                (sink.into_inner(), report)
            }
            _ => feed(plan.sequential(Vec::new()).expect("opens"), supply, images),
        }
    }

    /// This crate's reader rereads each image of `images` by its bits.
    fn reread(bytes: &[u8], images: &[Native], what: &str) {
        let mut reader = astroframe::Reader::sequential(Cursor::new(bytes)).expect("reads");
        for (i, want) in images.iter().enumerate() {
            assert!(reader.next_image().expect("walks"), "{what}: image {i}");
            let back = reader.read_samples().expect("samples");
            assert_same_samples(&back, reread_as(want), &format!("{what}: image {i}"));
        }
        assert!(
            !reader.next_image().expect("walks"),
            "{what}: an image more"
        );
    }

    /// This crate's reader reports, for each image of `bytes`, the storage `document` states:
    /// `Planar` for an image that states none, as an absent attribute reads.
    fn reread_storage(bytes: &[u8], document: &Document, what: &str) {
        let mut reader = astroframe::Reader::sequential(Cursor::new(bytes)).expect("reads");
        for (i, spec) in document.images().iter().enumerate() {
            assert!(reader.next_image().expect("walks"), "{what}: image {i}");
            let header = reader.current_header().expect("a header");
            let want = spec.pixel_storage.unwrap_or(PixelStorage::Planar);
            assert_eq!(header.pixel_storage(), Some(want), "{what}: image {i}");
        }
    }

    /// The header text of a unit.
    fn header(bytes: &[u8]) -> &str {
        let length = u32::from_le_bytes(bytes[8..12].try_into().expect("a length")) as usize;
        std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8")
    }

    /// Each `Image` element's `compression` and attached `(position, size)`, in order.
    fn blocks(header: &str) -> Vec<(Option<String>, u64, u64)> {
        let options = roxmltree::ParsingOptions {
            allow_dtd: false,
            ..roxmltree::ParsingOptions::default()
        };
        let tree = roxmltree::Document::parse_with_options(header, options).expect("parses");
        tree.root_element()
            .children()
            .filter(|n| n.has_tag_name("Image"))
            .map(|image| {
                let location = image.attribute("location").expect("a location");
                let mut parts = location.split(':').skip(1);
                let mut next = || parts.next().expect("a part").parse::<u64>().expect("u64");
                let (position, size) = (next(), next());
                assert!(image.attribute("subblocks").is_none(), "{header}");
                let compression = image.attribute("compression").map(str::to_owned);
                (compression, position, size)
            })
            .collect()
    }

    /// The value of the `Metadata` property `id`, if the header states it.
    fn generated<'a>(header: &'a str, id: &str) -> Option<&'a str> {
        let at = header.find(&format!("<Property id=\"{id}\""))?;
        let rest = &header[at..];
        let end = rest
            .find("/>")
            .into_iter()
            .chain(rest.find("</Property>"))
            .min()?;
        let element = &rest[..end];
        if let Some(v) = element.split("value=\"").nth(1) {
            return Some(&v[..v.find('"').expect("a quote")]);
        }
        element.rsplit('>').next()
    }

    /// The header with every value a block's bytes decide blanked: each position and stored
    /// size, and the `XISF:CompressionLevel` value.
    fn blanked(header: &str) -> String {
        let mut out = blank(header, "location=\"attachment:", '"');
        out = blank(
            &out,
            "<Property id=\"XISF:CompressionLevel\" type=\"Int32\" value=\"",
            '"',
        );
        out
    }

    /// `text` with what follows each `start`, up to `end`, replaced by `*`.
    fn blank(text: &str, start: &str, end: char) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find(start) {
            out.push_str(&rest[..at + start.len()]);
            rest = &rest[at + start.len()..];
            out.push('*');
            rest = &rest[rest.find(end).expect("an end")..];
        }
        out.push_str(rest);
        out
    }

    /// The header with everything compression owns removed: each `compression` attribute,
    /// the two generated properties it decides, and the values `blanked` blanks.
    fn without_compression(header: &str) -> String {
        let mut out = blanked(header);
        for (start, end) in [
            (" compression=\"", "\""),
            ("<Property id=\"XISF:CompressionCodecs\"", "</Property>"),
            ("<Property id=\"XISF:CompressionLevel\"", "/>"),
        ] {
            while let Some(at) = out.find(start) {
                let to = at + start.len() + out[at + start.len()..].find(end).expect("an end");
                out.replace_range(at..to + end.len(), "");
            }
        }
        out
    }

    /// Whether `f` is a finding compression owns: on the `compression` setting, or the
    /// document `Note` on a property it generates.
    fn owned_by_compression(f: &Finding) -> bool {
        f.subject() == Subject::Setting("compression")
            || (f.subject() == Subject::Document
                && f.effect() == Effect::Note
                && f.detail().contains("XISF:Compression"))
    }

    /// One unit of the codec set, asserted: it rereads equal; the report states each stored
    /// size after `finish`, never above the samples; every block is laid out as the header
    /// states, an attached one after the header and an embedded one in it; and a block stored
    /// exactly as long as its samples holds its raw stored form, shuffled where its
    /// `compression` says so.
    fn unit(
        coding: Option<(Codec, bool)>,
        location: BlockLocation,
        document: &Document,
        images: &[Native],
        supply: Supply,
        what: &str,
    ) -> Vec<u8> {
        let options = coded(coding).with_location(location);
        let plan = options.plan(document);
        assert!(!plan.is_refused(), "{what}: {}", plan.report());
        if supply == Supply::Whole {
            assert_query_and_write_agree_on(&options, document, images, BOTH, what);
        }
        let planned = plan.document().clone();
        let (bytes, report) = write(plan, supply, images);
        assert_xisf_header_parses(&bytes, &planned, what);
        reread(&bytes, images, what);
        let text = header(&bytes);
        let mut end = 16 + text.len() as u64;
        let blocks = stated(&bytes);
        assert_eq!(blocks.len(), images.len(), "{what}");
        for (i, (block, image)) in blocks.iter().zip(images).enumerate() {
            let what = format!("{what}: image {i}");
            let raw = le(&reread_as(image));
            let samples = raw.len() as u64;
            let size = block.size;
            assert!(block.subblocks.is_none(), "{what}: split");
            assert_eq!(
                block.embedded,
                location != BlockLocation::Attachment,
                "{what}"
            );
            assert_eq!(report.images()[i].stored_bytes(), Some(size), "{what}");
            assert!(size <= samples, "{what}: {size} stored bytes of {samples}");
            if let Some(position) = block.position {
                assert!(position >= end, "{what}: overlaps");
                end = position + size;
            }
            let stored = &block.stored[..];
            match &block.compression {
                None => assert_eq!(stored, raw, "{what}: a plain block"),
                Some(c) if size == samples => {
                    let item = c.split(':').nth(2);
                    let want = match item {
                        Some(n) => super::common::xisf::shuffle(&raw, n.parse().expect("an item")),
                        None => raw.clone(),
                    };
                    assert_eq!(stored, want, "{what}: {c} of its own length is not raw");
                }
                Some(_) => {}
            }
        }
        assert_eq!(bytes.len() as u64, end, "{what}: the unit's end");
        bytes
    }

    /// An `Image` block as its element states it: `compression`, the `subblocks` pairs and
    /// `checksum`, and the stored bytes, `size` of them: attached at `position`, or embedded.
    struct Stated {
        compression: Option<String>,
        checksum: Option<String>,
        /// The `byteOrder` and `pixelStorage` of the `Image` element.
        byte_order: Option<String>,
        pixel_storage: Option<String>,
        subblocks: Option<Vec<(u64, u64)>>,
        /// Where an attached block begins; `None` for an embedded one.
        position: Option<u64>,
        embedded: bool,
        size: u64,
        stored: Vec<u8>,
    }

    /// Each `Image` element's block in the unit `bytes`, in order (§10.3). An attached one is
    /// `attachment:position:size`, its bytes in the unit. An embedded one is
    /// `location="embedded"` with no `compression` or `subblocks` of its own and a `Data` child,
    /// its last child element, that states them and its `encoding` but no `checksum`, and whose
    /// text is the stored bytes in that encoding as §10.3 spells it: Base64 in the standard
    /// alphabet with padding and no line break, the text the `base64` crate gives for the bytes
    /// it decodes to, or lowercase Base16.
    fn stated(bytes: &[u8]) -> Vec<Stated> {
        use base64::Engine as _;
        let options = roxmltree::ParsingOptions {
            allow_dtd: false,
            ..roxmltree::ParsingOptions::default()
        };
        let text = header(bytes);
        let tree = roxmltree::Document::parse_with_options(text, options).expect("parses");
        let number = |n: &str| n.parse::<u64>().expect("a decimal length");
        let pairs = |list: &str| -> Vec<(u64, u64)> {
            list.split(':')
                .map(|pair| {
                    let (c, u) = pair.split_once(',').expect("c,u");
                    (number(c), number(u))
                })
                .collect()
        };
        tree.root_element()
            .children()
            .filter(|n| n.has_tag_name("Image"))
            .map(|image| {
                let location = image.attribute("location").expect("a location");
                let checksum = image.attribute("checksum").map(str::to_owned);
                let byte_order = image.attribute("byteOrder").map(str::to_owned);
                let pixel_storage = image.attribute("pixelStorage").map(str::to_owned);
                if location != "embedded" {
                    let mut parts = location.split(':').skip(1);
                    let mut next = || parts.next().expect("a part").parse::<u64>().expect("u64");
                    let (position, size) = (next(), next());
                    return Stated {
                        compression: image.attribute("compression").map(str::to_owned),
                        checksum,
                        byte_order,
                        pixel_storage,
                        subblocks: image.attribute("subblocks").map(pairs),
                        position: Some(position),
                        embedded: false,
                        size,
                        stored: bytes[position as usize..(position + size) as usize].to_vec(),
                    };
                }
                assert!(image.attribute("compression").is_none(), "{text}");
                assert!(image.attribute("subblocks").is_none(), "{text}");
                let data = image.children().rfind(|n| n.is_element()).expect("a child");
                assert!(data.has_tag_name("Data"), "Data is the last child: {text}");
                assert!(data.attribute("checksum").is_none(), "{text}");
                let encoded: String = data.children().filter_map(|n| n.text()).collect();
                let stored = match data.attribute("encoding") {
                    Some("base64") => {
                        let engine = &base64::engine::general_purpose::STANDARD;
                        let stored = engine.decode(&encoded).expect("standard Base64");
                        assert_eq!(engine.encode(&stored), encoded, "canonical Base64");
                        stored
                    }
                    Some("hex") => {
                        let lowercase = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
                        assert!(
                            encoded.len().is_multiple_of(2) && encoded.bytes().all(lowercase),
                            "lowercase Base16: {encoded}"
                        );
                        (0..encoded.len())
                            .step_by(2)
                            .map(|i| u8::from_str_radix(&encoded[i..i + 2], 16).expect("hex"))
                            .collect()
                    }
                    other => panic!("an embedded block's encoding: {other:?}"),
                };
                Stated {
                    compression: data.attribute("compression").map(str::to_owned),
                    checksum,
                    byte_order,
                    pixel_storage,
                    subblocks: data.attribute("subblocks").map(pairs),
                    position: None,
                    embedded: true,
                    size: stored.len() as u64,
                    stored,
                }
            })
            .collect()
    }

    /// `piece`, one stored subblock under `codec`, decoded by the codec's own crate to `u`
    /// bytes: the zlib format through `flate2`, which must reach the stream's end exactly at
    /// the piece's last byte, and the bare LZ4 block through `lz4_flex`. One stream per
    /// subblock, whole in its piece.
    fn decoded(codec: Codec, piece: &[u8], u: u64, what: &str) -> Vec<u8> {
        match codec {
            Codec::Zlib => {
                let mut inflate = flate2::Decompress::new(true);
                let mut out = vec![0; u as usize + 1];
                let status = inflate
                    .decompress(piece, &mut out, flate2::FlushDecompress::Finish)
                    .expect("a zlib stream");
                assert_eq!(status, flate2::Status::StreamEnd, "{what}");
                assert_eq!(inflate.total_in(), piece.len() as u64, "{what}: one stream");
                out.truncate(inflate.total_out() as usize);
                out
            }
            Codec::Lz4 => lz4_flex::block::decompress(piece, u as usize).expect("a bare block"),
            Codec::Zstd => zstd_frame(piece, what),
            other => panic!("{what}: {other:?} is not written in this build"),
        }
    }

    /// One zstd frame, the whole of `piece` (§10.6.10), decoded by `ruzstd`.
    #[cfg(feature = "libzstd")]
    fn zstd_frame(piece: &[u8], what: &str) -> Vec<u8> {
        use std::io::Read;
        let mut source = piece;
        let mut decoder =
            ruzstd::decoding::StreamingDecoder::new(&mut source).expect("a zstd frame");
        let mut out = Vec::new();
        decoder.read_to_end(&mut out).expect("decodes");
        drop(decoder);
        assert!(source.is_empty(), "{what}: one frame, whole in its piece");
        out
    }

    /// A build without `libzstd` writes no zstd frame.
    #[cfg(not(feature = "libzstd"))]
    fn zstd_frame(_piece: &[u8], what: &str) -> Vec<u8> {
        panic!("{what}: zstd is not written in this build")
    }

    /// The block `stored`, of the image whose stored-order bytes are `raw`, against what its
    /// element states: a block with no `compression` is the plain bytes; otherwise the pairs,
    /// one for a block that states none, sum to the stored size and to the uncompressed size,
    /// and each piece is the bytes its pair says, decoded alone where `c < u` and its own
    /// bytes where `c == u`, against the block in stored order, shuffled where the spelling
    /// says so by `tests/common`'s own shuffle.
    fn assert_pieces(codec: Option<Codec>, block: &Stated, stored: &[u8], raw: &[u8], what: &str) {
        let Some(compression) = &block.compression else {
            assert!(
                block.subblocks.is_none(),
                "{what}: subblocks without compression"
            );
            assert_eq!(stored, raw, "{what}: a plain block");
            return;
        };
        let want = match compression.split(':').nth(2) {
            Some(item) => super::common::xisf::shuffle(raw, item.parse().expect("an item")),
            None => raw.to_vec(),
        };
        let one = [(stored.len() as u64, raw.len() as u64)];
        let pairs = block.subblocks.as_deref().unwrap_or(&one);
        let c: u64 = pairs.iter().map(|p| p.0).sum();
        let u: u64 = pairs.iter().map(|p| p.1).sum();
        assert_eq!(
            c, block.size,
            "{what}: the stored lengths sum to the stored size"
        );
        assert_eq!(
            u,
            raw.len() as u64,
            "{what}: the lengths sum to the uncompressed size"
        );
        let (mut at, mut from) = (0usize, 0usize);
        for (k, &(c, u)) in pairs.iter().enumerate() {
            let what = format!("{what}: subblock {k} of {}", pairs.len());
            let piece = &stored[at..at + c as usize];
            let want = &want[from..from + u as usize];
            assert!(c <= u, "{what}: {c} stored bytes of {u}");
            if c == u {
                assert_eq!(piece, want, "{what}: an equal pair holds the raw bytes");
            } else {
                let codec = codec.expect("a block that shrank has a codec");
                assert_eq!(decoded(codec, piece, u, &what), want, "{what}");
            }
            at += c as usize;
            from += u as usize;
        }
    }

    /// One unit of the subblock and checksum sets, written on a sequential sink by `supply`: it
    /// rereads equal, every block is the pieces its element states, a digest asked for is on
    /// every block as `name:digest`, the lowercase Base16 of a digest of the stored bytes this
    /// test computes itself, and in `XISF:ChecksumAlgorithms`, and the query and the write
    /// agree on it when `agree`. The bytes, and each image's stated block.
    fn subblock_unit(
        options: &WriteOptions,
        document: &Document,
        images: &[Native],
        supply: Supply,
        agree: bool,
        what: &str,
    ) -> (Vec<u8>, Vec<Stated>) {
        subblock_unit_on(
            SinkKind::Sequential,
            options,
            document,
            images,
            supply,
            agree,
            what,
        )
    }

    /// [`subblock_unit`] on a `sink` of that kind. An embedded block's stored bytes are the
    /// text of its `Data` child, decoded, and its digest covers them, never the text.
    fn subblock_unit_on(
        sink: SinkKind,
        options: &WriteOptions,
        document: &Document,
        images: &[Native],
        supply: Supply,
        agree: bool,
        what: &str,
    ) -> (Vec<u8>, Vec<Stated>) {
        let codec = options.compression.map(|c| c.codec);
        let plan = options.plan(document);
        assert!(!plan.is_refused(), "{what}: {}", plan.report());
        if agree {
            assert_query_and_write_agree_on(options, document, images, BOTH, what);
        }
        let planned = plan.document().clone();
        let (bytes, report) = write_to(plan, sink, supply, images);
        assert_xisf_header_parses(&bytes, &planned, what);
        reread(&bytes, images, what);
        reread_storage(&bytes, document, what);
        let blocks = stated(&bytes);
        let embedded = options.location != BlockLocation::Attachment;
        assert_eq!(blocks.len(), images.len(), "{what}");
        for (i, (block, image)) in blocks.iter().zip(images).enumerate() {
            let what = format!("{what}: image {i}");
            assert_eq!(block.embedded, embedded, "{what}");
            assert_eq!(
                report.images()[i].stored_bytes(),
                Some(block.size),
                "{what}"
            );
            let stored = &block.stored[..];
            let spec = &document.images()[i];
            let raw = block_bytes(&reread_as(image), options.byte_order, spec);
            assert_pieces(codec, block, stored, &raw, &what);
            // `byteOrder` is stated for `big` over samples wider than a byte, and no other
            // (§10.4); `pixelStorage` as the description states it.
            let wide = image.format().bytes() > 1;
            let big = options.byte_order == ByteOrder::Big && wide;
            assert_eq!(block.byte_order.as_deref(), big.then_some("big"), "{what}");
            let normal = spec.pixel_storage == Some(PixelStorage::Normal);
            assert_eq!(
                block.pixel_storage.as_deref(),
                normal.then_some("Normal"),
                "{what}"
            );
            let want = options.checksum.map(|asked| {
                let (_, name) = DIGESTS.iter().find(|(c, _)| *c == asked).expect("a digest");
                super::common::digest::checksum_attr(name, stored)
            });
            let got = block.checksum.as_ref().map(|d| format!("checksum=\"{d}\""));
            assert_eq!(got, want, "{what}: the checksum over the stored bytes");
        }
        let algorithm = options.checksum.map(|asked| {
            DIGESTS
                .iter()
                .find(|(c, _)| *c == asked)
                .expect("a digest")
                .1
        });
        assert_eq!(
            generated(header(&bytes), "XISF:ChecksumAlgorithms"),
            algorithm,
            "{what}"
        );
        (bytes, blocks)
    }

    // ------------------------------------------------------------------ the sets

    /// The codec set: 5 codings (7 under `libzstd`) × 3 locations × 9 formats × 2 kinds of
    /// samples × 2 supplies, 540 units (756), each a 5 × 3 image of three channels. Its named shapes are among them: a
    /// block in which nothing shrank (random samples, unshuffled and shuffled), and shuffling
    /// asked of one-byte samples. Every supply of one plan writes the same bytes.
    #[test]
    fn the_xisf_codecs() {
        let mut units = 0;
        let mut nothing_shrank = 0;
        let mut one_byte_shuffled = 0;
        for coding in CODINGS {
            for location in LOCATIONS {
                for format in FORMATS {
                    for kind in SAMPLES {
                        let case = format!("{coding:?}, {location:?}, {format:?}, {kind:?}");
                        let document = Document::from(spec(format, 5, 3, 3));
                        let images = vec![samples(format, 45, kind, format.bytes().into())];
                        let mut first: Option<Vec<u8>> = None;
                        for supply in SUPPLIES {
                            let what = format!("{case}, {supply:?} supply");
                            let bytes = unit(coding, location, &document, &images, supply, &what);
                            match &first {
                                None => first = Some(bytes),
                                Some(f) => assert!(bytes == *f, "{what}: the supplies differ"),
                            }
                            units += 1;
                        }
                        if coding.is_some() && kind == Samples::Random && format.bytes() > 1 {
                            nothing_shrank += 1;
                        }
                        if coding.is_some_and(|(_, shuffle)| shuffle) && format == SampleFormat::U8
                        {
                            one_byte_shuffled += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(units, CODINGS.len() * 108);
        assert!(nothing_shrank > 0 && one_byte_shuffled > 0);
    }

    /// The core product of § Options → The test matrix: 7 codings under `libzstd` and 5
    /// without × 6 checksums (none and the five algorithms, where the build computes them) × 2
    /// byte orders × 2 pixel storages × 3 locations × 6 XISF sample formats × 3 channel counts,
    /// 9,072 units under `libzstd` and 6,480 without, each a 5 × 3 image on a seekable sink,
    /// supplied whole. Every unit rereads equal and reports the storage it states,
    /// and every block is the samples this test lays out itself, in the byte order and the
    /// storage of the unit, shuffled where its spelling says so; the query and the write agree
    /// on both sink kinds.
    #[test]
    fn the_xisf_core_product() {
        const SIX: [SampleFormat; 6] = [
            SampleFormat::U8,
            SampleFormat::U16,
            SampleFormat::U32,
            SampleFormat::U64,
            SampleFormat::F32,
            SampleFormat::F64,
        ];
        let digests: Vec<Option<(Checksum, &str)>> = if cfg!(feature = "checksum") {
            std::iter::once(None)
                .chain(DIGESTS.into_iter().map(Some))
                .collect()
        } else {
            vec![None]
        };
        let mut units = 0;
        for coding in CODINGS {
            for digest in &digests {
                for order in [ByteOrder::Little, ByteOrder::Big] {
                    for storage in [PixelStorage::Planar, PixelStorage::Normal] {
                        for location in LOCATIONS {
                            for format in SIX {
                                for channels in [1, 3, 4] {
                                    let kind = SAMPLES[units % 2];
                                    let what = format!(
                                        "{coding:?}, {digest:?}, {order:?}, {storage:?}, \
                                         {location:?}, {format:?}, {channels} channels, {kind:?}"
                                    );
                                    let mut spec = spec(format, 5, 3, channels);
                                    spec.pixel_storage = Some(storage);
                                    let document = Document::from(spec);
                                    let count = 15 * channels as usize;
                                    let images =
                                        vec![samples(format, count, kind, 1 + units as u64)];
                                    let mut options = coded(coding)
                                        .with_byte_order(order)
                                        .with_location(location);
                                    if let Some((algorithm, _)) = digest {
                                        options = options.with_checksum(*algorithm);
                                    }
                                    subblock_unit_on(
                                        SinkKind::Seekable,
                                        &options,
                                        &document,
                                        &images,
                                        Supply::Whole,
                                        true,
                                        &what,
                                    );
                                    units += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        let checksums = if cfg!(feature = "checksum") { 6 } else { 1 };
        assert_eq!(units, CORE_UNITS / 6 * checksums);
        assert_eq!(units, CODINGS.len() * checksums * 2 * 2 * 3 * 6 * 3);
    }

    // ------------------------------------------------------------------ sinks and supplies

    /// The three supplies of the sink and supply set: the image whole, in runs of seven in
    /// channel-planar order, and in rows, row 0 of each channel in turn, then row 1.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Arrival {
        Whole,
        PlanarRuns,
        Rows,
    }

    const ARRIVALS: [Arrival; 3] = [Arrival::Whole, Arrival::PlanarRuns, Arrival::Rows];

    /// What `residency` says of a configuration: its class on each sink for each arrival, as
    /// § Streaming and memory → What the writer holds gives it, `S`treaming, `I`mage or `U`nit.
    /// The columns are the sequential sink's three arrivals, then the seekable sink's.
    struct Row {
        name: &'static str,
        options: fn() -> WriteOptions,
        storage: PixelStorage,
        /// Samples changed by a converter attached to the options.
        converted: bool,
        classes: &'static str,
    }

    fn rows() -> Vec<Row> {
        let mut rows = vec![
            Row {
                name: "plain, planar storage",
                options,
                storage: PixelStorage::Planar,
                converted: false,
                classes: "SSI SSI",
            },
            Row {
                name: "plain, Normal storage",
                options,
                storage: PixelStorage::Normal,
                converted: false,
                classes: "SIS SIS",
            },
            Row {
                name: "plain, Normal storage, converted",
                options: || options().with_sample_converter(xor()),
                storage: PixelStorage::Normal,
                converted: true,
                classes: "IIS IIS",
            },
            Row {
                name: "plain, planar storage, converted",
                options: || options().with_sample_converter(xor()),
                storage: PixelStorage::Planar,
                converted: true,
                classes: "SSI SSI",
            },
            Row {
                name: "shuffled, Auto",
                options: || coded(Some((Codec::Zlib, true))),
                storage: PixelStorage::Planar,
                converted: false,
                classes: "UUU III",
            },
            Row {
                name: "shuffled, Normal storage, Auto",
                options: || coded(Some((Codec::Lz4, true))),
                storage: PixelStorage::Normal,
                converted: false,
                classes: "UUU III",
            },
            Row {
                name: "shuffled, Bytes(16)",
                options: || {
                    options().with_compression(
                        Compression::new(Codec::Zlib)
                            .with_shuffle(true)
                            .with_subblocks(Subblocks::Bytes(16)),
                    )
                },
                storage: PixelStorage::Planar,
                converted: false,
                classes: "UUU SII",
            },
            Row {
                name: "unshuffled, Auto",
                options: || coded(Some((Codec::Zlib, false))),
                storage: PixelStorage::Planar,
                converted: false,
                classes: "UUU SSI",
            },
            Row {
                name: "unshuffled, Normal storage, Bytes(16)",
                options: || {
                    options().with_compression(
                        Compression::new(Codec::Lz4).with_subblocks(Subblocks::Bytes(16)),
                    )
                },
                storage: PixelStorage::Normal,
                converted: false,
                classes: "UUU SIS",
            },
            Row {
                name: "unshuffled, Whole",
                options: || {
                    options().with_compression(
                        Compression::new(Codec::Zlib).with_subblocks(Subblocks::Whole),
                    )
                },
                storage: PixelStorage::Planar,
                converted: false,
                classes: "UUU III",
            },
            Row {
                name: "embedded Base64",
                options: || options().with_location(BlockLocation::EmbeddedBase64),
                storage: PixelStorage::Planar,
                converted: false,
                classes: "UUU UUU",
            },
            Row {
                name: "embedded Base16, Normal storage",
                options: || options().with_location(BlockLocation::EmbeddedBase16),
                storage: PixelStorage::Normal,
                converted: false,
                classes: "UUU UUU",
            },
        ];
        if cfg!(feature = "checksum") {
            rows.push(Row {
                name: "checksum only",
                options: || options().with_checksum(Checksum::Sha1),
                storage: PixelStorage::Planar,
                converted: false,
                classes: "UUU SSI",
            });
            rows.push(Row {
                name: "checksum only, Normal storage",
                options: || options().with_checksum(Checksum::Sha256),
                storage: PixelStorage::Normal,
                converted: false,
                classes: "UUU SIS",
            });
        }
        rows
    }

    /// A converter that changes every `UInt16` sample, so that the image is accumulated.
    fn xor() -> astroframe::SampleConverter {
        astroframe::SampleConverter::new("xor", |_, _| {
            astroframe::Conversion::map(|v: u16| v ^ 0x0101)
        })
    }

    /// `image`, a 5 × 3 image of three channels, written as `arrival` has it on a sink of
    /// that kind: the bytes of the unit.
    fn written_as(plan: WritePlan, sink: SinkKind, arrival: Arrival, image: &Native) -> Vec<u8> {
        fn feed<W: std::io::Write>(
            mut writer: astroframe::Writer<W>,
            arrival: Arrival,
            image: &Native,
        ) -> W {
            match arrival {
                Arrival::Whole => writer
                    .write_image(image.to_samples().as_slice())
                    .expect("writes"),
                Arrival::PlanarRuns => {
                    for from in (0..image.len()).step_by(7) {
                        let run = image.range(from, image.len().min(from + 7)).to_samples();
                        writer.write_at(from, run.as_slice()).expect("writes");
                    }
                }
                Arrival::Rows => {
                    for row in 0..3 {
                        for channel in 0..3 {
                            let from = channel * 15 + row * 5;
                            let run = image.range(from, from + 5).to_samples();
                            writer.write_at(from, run.as_slice()).expect("writes");
                        }
                    }
                }
            }
            writer.finish().expect("finishes").0
        }
        match sink {
            SinkKind::Seekable => feed(
                plan.seekable(Cursor::new(Vec::new())).expect("opens"),
                arrival,
                image,
            )
            .into_inner(),
            _ => feed(plan.sequential(Vec::new()).expect("opens"), arrival, image),
        }
    }

    /// The sink and supply set: 2 sinks × 3 supplies × the residency rows of § Streaming and
    /// memory, each row a configuration of one header layout mode (the header written first
    /// over plain blocks, held and written last on a sequential sink, patched into its
    /// reservation on a seekable one), so that the sink axis crosses the mode. Every unit
    /// rereads equal; the three supplies of one plan write the same bytes on a sink, and the
    /// two sinks the same stored blocks; and `residency` states the class the table gives the
    /// row for that sink and supply.
    #[test]
    fn the_xisf_sinks_and_supplies() {
        let mut units = 0;
        for row in rows() {
            let mut stored_on: Vec<Vec<Vec<u8>>> = Vec::new();
            for (s, sink) in [SinkKind::Sequential, SinkKind::Seekable]
                .into_iter()
                .enumerate()
            {
                let mut first: Option<Vec<u8>> = None;
                for (a, arrival) in ARRIVALS.into_iter().enumerate() {
                    let what = format!("{}, {sink:?}, {arrival:?}", row.name);
                    let mut spec = spec(SampleFormat::U16, 5, 3, 3);
                    spec.pixel_storage = Some(row.storage);
                    if arrival == Arrival::Rows {
                        spec = spec.with_feed_order(FeedOrder::RowInterleaved);
                    }
                    let document = Document::from(spec);
                    let options = (row.options)();
                    let plan = options.plan(&document);
                    assert!(!plan.is_refused(), "{what}: {}", plan.report());
                    let supply = match arrival {
                        Arrival::Whole => astroframe::Supply::Whole,
                        _ => astroframe::Supply::Runs,
                    };
                    let class = match plan.residency(sink, supply) {
                        astroframe::Residency::Streaming { .. } => 'S',
                        astroframe::Residency::Image { .. } => 'I',
                        astroframe::Residency::Unit { .. } => 'U',
                        other => panic!("{what}: {other:?}"),
                    };
                    let want = row.classes.replace(' ', "").as_bytes()[s * 3 + a] as char;
                    assert_eq!(class, want, "{what}: the class of its residency");
                    let supplied = samples(SampleFormat::U16, 45, Samples::Random, 11);
                    let reread_from = match &supplied {
                        Native::U16(v) if row.converted => {
                            Native::U16(v.iter().map(|x| x ^ 0x0101).collect())
                        }
                        other => other.clone(),
                    };
                    let bytes = written_as(plan, sink, arrival, &supplied);
                    reread(&bytes, &[reread_from], &what);
                    reread_storage(&bytes, &document, &what);
                    match &first {
                        None => first = Some(bytes),
                        Some(f) => assert!(bytes == *f, "{what}: the supplies differ"),
                    }
                    units += 1;
                }
                let bytes = first.expect("a unit");
                stored_on.push(stated(&bytes).into_iter().map(|b| b.stored).collect());
            }
            assert!(
                stored_on[0] == stored_on[1],
                "{}: the sinks differ",
                row.name
            );
        }
        assert_eq!(units, rows().len() * 6);
    }

    /// The subblock set: 7 values × 6 compressed spellings under `libzstd` and 4 without × 2
    /// (no digest, SHA-1, where the build has the `checksum` feature) × 2 (attached, Base64) ×
    /// 2 sinks × 2 formats, 672 units under `libzstd` and 448 without, half that without
    /// `checksum`, each a 12 × 11 image of one channel: `Float32`, 528 bytes, and
    /// `UInt16`, 264. The values are `Auto`, `Whole`, and `Bytes(n)` for `n` of 7, 256 and the
    /// block's length and one either side. Criterion *A stated subblock size is honoured
    /// exactly*: the `subblocks` attribute, on `Image` attached and on `Data` embedded, matches
    /// the stored pieces, its count and each pair's lengths those of the bytes stored, and a
    /// digest covers all of them, concatenated; a block of one subblock states none; and under
    /// `Bytes(7)` the `Float32` image has 76 subblocks, the last of three bytes, the boundaries
    /// inside its samples. Each unit is written under both supplies, which write the same
    /// bytes; an embedded block is the one an attached write stores, as text; and no subblock
    /// that did not shrink is merged with its neighbour.
    #[test]
    fn the_xisf_subblocks() {
        let digests: &[Option<Checksum>] = if cfg!(feature = "checksum") {
            &[None, Some(Checksum::Sha1)]
        } else {
            &[None]
        };
        let locations = [BlockLocation::Attachment, BlockLocation::EmbeddedBase64];
        let mut units = 0;
        let mut seventy_six = 0;
        for (codec, shuffle) in CODINGS.into_iter().flatten() {
            for (format, length) in [(SampleFormat::F32, 528u32), (SampleFormat::U16, 264)] {
                let document = Document::from(spec(format, 12, 11, 1));
                let images = vec![samples(format, 132, Samples::Ramp, 3)];
                let values = [
                    Subblocks::Auto,
                    Subblocks::Whole,
                    Subblocks::Bytes(7),
                    Subblocks::Bytes(256),
                    Subblocks::Bytes(length - 1),
                    Subblocks::Bytes(length),
                    Subblocks::Bytes(length + 1),
                ];
                for (value, digest) in values
                    .into_iter()
                    .flat_map(|v| digests.iter().map(move |d| (v, *d)))
                {
                    let compression = Compression::new(codec)
                        .with_shuffle(shuffle)
                        .with_subblocks(value);
                    // `Auto` cuts an unshuffled block at 4 MiB, past these images.
                    let n = match value {
                        Subblocks::Bytes(n) => n.min(length),
                        _ => length,
                    };
                    let count = length.div_ceil(n) as usize;
                    // The stored block of the attached unit, which every other unit of this
                    // value and digest stores too.
                    let mut block: Option<Vec<u8>> = None;
                    for location in locations {
                        let mut options = options()
                            .with_compression(compression)
                            .with_location(location);
                        if let Some(digest) = digest {
                            options = options.with_checksum(digest);
                        }
                        for sink in BOTH.iter().copied() {
                            let case = format!(
                                "{codec:?}, shuffle {shuffle}, {format:?}, {value:?}, {digest:?}, \
                                 {location:?}, {sink:?}"
                            );
                            let mut first: Option<Vec<u8>> = None;
                            for supply in SUPPLIES {
                                let what = format!("{case}, {supply:?} supply");
                                // Once per plan, on both sinks.
                                let agree = supply == Supply::Whole && sink == SinkKind::Sequential;
                                let (bytes, blocks) = subblock_unit_on(
                                    sink, &options, &document, &images, supply, agree, &what,
                                );
                                match &first {
                                    None => first = Some(bytes),
                                    Some(f) => assert!(bytes == *f, "{what}: the supplies differ"),
                                }
                                let stated = &blocks[0];
                                match &block {
                                    None => block = Some(stated.stored.clone()),
                                    Some(b) => assert!(stated.stored == *b, "{what}: it moved"),
                                }
                                match (&stated.subblocks, &stated.compression) {
                                    (Some(pairs), Some(_)) => {
                                        assert!(count > 1, "{what}: one subblock states no pairs");
                                        assert_eq!(pairs.len(), count, "{what}: never merged");
                                        let last =
                                            u64::from(length) - (count as u64 - 1) * u64::from(n);
                                        for (k, &(_, u)) in pairs.iter().enumerate() {
                                            let want = if k + 1 == count { last } else { n.into() };
                                            assert_eq!(u, want, "{what}: subblock {k}");
                                        }
                                        let f32 = format == SampleFormat::F32;
                                        if value == Subblocks::Bytes(7) && f32 {
                                            assert_eq!((pairs.len(), last), (76, 3), "{what}");
                                            assert!(7 % format.bytes() != 0, "a sample boundary");
                                            seventy_six += 1;
                                        }
                                    }
                                    (None, Some(_)) => {
                                        assert_eq!(count, 1, "{what}: a split block states pairs")
                                    }
                                    (_, None) => {
                                        assert!(!shuffle, "{what}: a shuffled block is coded")
                                    }
                                }
                            }
                            units += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(units, SUBBLOCK_UNITS / 2 * digests.len());
        assert_eq!(units, 7 * (CODINGS.len() - 1) * digests.len() * 2 * 2 * 2);
        assert!(seventy_six > 0, "the 76-subblock case is in the set");
    }

    /// Named shapes no set reaches, each written on a sequential sink, reread equal and its
    /// pieces checked against its element. A block just over 4 MiB, which `Subblocks::Auto`
    /// splits at 4 MiB when unshuffled and leaves whole when shuffled. A block whose first two
    /// subblocks are incompressible, stored raw with `c == u` and not merged, and whose third
    /// compresses. And the most subblocks the default `Limits` admit, `subblock_count` of
    /// them, one byte each: the split rereads under the default limits, and one byte more of
    /// image is refused by the plan.
    #[test]
    fn the_xisf_subblock_shapes() {
        let zlib = |shuffle: bool, subblocks: Subblocks| {
            options().with_compression(
                Compression::new(Codec::Zlib)
                    .with_shuffle(shuffle)
                    .with_subblocks(subblocks),
            )
        };
        // 1025 × 2048 `UInt16`: 4 MiB and 4096 bytes.
        let over = Document::from(spec(SampleFormat::U16, 1025, 2048, 1));
        let ramp = vec![samples(SampleFormat::U16, 1025 * 2048, Samples::Ramp, 0)];
        for (shuffle, want) in [
            (false, Some(vec![4u64 << 20, 4096])),
            (true, None::<Vec<u64>>),
        ] {
            let what = format!("just over 4 MiB, shuffle {shuffle}, Auto");
            let auto = zlib(shuffle, Subblocks::Auto);
            let (_, blocks) = subblock_unit(&auto, &over, &ramp, Supply::Whole, false, &what);
            let lengths = blocks[0]
                .subblocks
                .as_ref()
                .map(|pairs| pairs.iter().map(|p| p.1).collect::<Vec<u64>>());
            assert_eq!(lengths, want, "{what}");
            assert!(blocks[0].compression.is_some(), "{what}");
        }

        // 24 × 16 `UInt16` in subblocks of 256 bytes: two of random samples, one of a ramp.
        let mixed = Document::from(spec(SampleFormat::U16, 24, 16, 1));
        let Native::U16(mut values) = samples(SampleFormat::U16, 256, Samples::Random, 9) else {
            unreachable!("UInt16 samples")
        };
        values.extend((0..128u16).map(|i| i / 4));
        let images = vec![Native::U16(values)];
        let stated_size = zlib(false, Subblocks::Bytes(256));
        let what = "raw, raw, compressed";
        let (_, blocks) = subblock_unit(&stated_size, &mixed, &images, Supply::Whole, true, what);
        let pairs = blocks[0].subblocks.as_ref().expect("three pairs");
        assert_eq!(pairs[..2], [(256, 256), (256, 256)], "{what}: {pairs:?}");
        assert!(pairs.len() == 3 && pairs[2].0 < 256, "{what}: {pairs:?}");

        let cap = Limits::default().subblock_count;
        let most = Document::from(spec(SampleFormat::U16, cap / 2, 1, 1));
        let images = vec![samples(
            SampleFormat::U16,
            cap as usize / 2,
            Samples::Ramp,
            0,
        )];
        for codec in [Codec::Zlib, Codec::Lz4] {
            let what = format!("{codec:?}, {cap} subblocks");
            let options = options().with_compression(
                Compression::new(codec)
                    .with_shuffle(true)
                    .with_subblocks(Subblocks::Bytes(1)),
            );
            let (_, blocks) = subblock_unit(&options, &most, &images, Supply::Runs, false, &what);
            let pairs = blocks[0].subblocks.as_ref().expect("the pairs");
            assert_eq!(pairs.len(), cap as usize, "{what}");
            assert!(pairs.iter().all(|&p| p == (1, 1)), "{what}");
            let past = Document::from(spec(SampleFormat::U16, cap / 2 + 1, 1, 1));
            assert!(
                options.plan(&past).is_refused(),
                "{what}: one more is refused"
            );
        }
    }

    /// The level sweep: zlib at each of its nine levels × 2 shapes, 18 units, a shuffled
    /// `UInt16` image and an unshuffled `Float32` one. Each rereads equal and states its level
    /// as the table says; `None` is level 1, written the same bytes. Across the levels of one
    /// shape the plan's findings are the same, and the headers differ only in stored sizes,
    /// positions and the level's value.
    #[test]
    fn the_zlib_levels() {
        assert_eq!(level_sweep(Codec::Zlib, &ZLIB_LEVELS), 18);
    }

    /// The `XISF:CompressionLevel` of zstd levels 1 to 19, as §11.4.2's 1 to 100 scale puts
    /// them: a table, not the writer's formula.
    #[cfg(feature = "libzstd")]
    const ZSTD_LEVELS: [(i32, &str); 19] = [
        (1, "1"),
        (2, "6"),
        (3, "10"),
        (4, "15"),
        (5, "20"),
        (6, "25"),
        (7, "29"),
        (8, "34"),
        (9, "39"),
        (10, "43"),
        (11, "48"),
        (12, "53"),
        (13, "58"),
        (14, "62"),
        (15, "67"),
        (16, "72"),
        (17, "76"),
        (18, "81"),
        (19, "86"),
    ];

    /// The level sweep under `libzstd`: zstd at each of its nineteen levels × 2 shapes, 38
    /// units, as the zlib sweep is graded; each frame is reread through `ruzstd`.
    #[cfg(feature = "libzstd")]
    #[test]
    fn the_zstd_levels() {
        assert_eq!(level_sweep(Codec::Zstd, &ZSTD_LEVELS), 38);
    }

    /// Under `libzstd`, a zstd block is coded at the level its header states: at levels 1, 3, 9
    /// and 19, an unsplit, unshuffled block of 128 KiB is the frame `zstd::bulk::compress`
    /// makes of the same bytes at that level, and the four frames differ, so a block coded at
    /// any other level than the stated one does not pass.
    #[cfg(feature = "libzstd")]
    #[test]
    fn a_zstd_block_is_coded_at_the_stated_level() {
        let values: Vec<u16> = (0..256u32 * 256)
            .map(|i| ((i * i / 7) % 1000 + i / 300) as u16)
            .collect();
        let raw: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let document = Document::from(spec(SampleFormat::U16, 256, 256, 1));
        let images = vec![Native::U16(values)];
        let mut frames: Vec<Vec<u8>> = Vec::new();
        for (level, value) in [(1, "1"), (3, "10"), (9, "39"), (19, "86")] {
            let what = format!("zstd level {level}");
            let compression = Compression::new(Codec::Zstd)
                .with_subblocks(Subblocks::Whole)
                .with_level(level);
            let plan = options().with_compression(compression).plan(&document);
            assert!(!plan.is_refused(), "{what}: {}", plan.report());
            let (bytes, _) = write(plan, Supply::Whole, &images);
            assert_eq!(
                generated(header(&bytes), "XISF:CompressionLevel"),
                Some(value),
                "{what}"
            );
            let blocks = stated(&bytes);
            let want = zstd::bulk::compress(&raw, level).expect("libzstd compresses");
            assert!(
                blocks[0].stored == want,
                "{what}: the stored frame is not libzstd's at the stated level"
            );
            frames.push(want);
        }
        for (i, a) in frames.iter().enumerate() {
            for b in &frames[i + 1..] {
                assert!(a != b, "two levels make one frame of this input");
            }
        }
    }

    /// `codec` at each level of `levels`, the level and the `XISF:CompressionLevel` value it
    /// states, on a shuffled `UInt16` image and an unshuffled `Float32` one: the units swept.
    fn level_sweep(codec: Codec, levels: &[(i32, &str)]) -> usize {
        let shapes = [(SampleFormat::U16, true), (SampleFormat::F32, false)];
        let mut units = 0;
        for (format, shuffle) in shapes {
            let document = Document::from(spec(format, 7, 5, 3));
            let images = vec![samples(format, 105, Samples::Ramp, 0)];
            let mut reference: Option<(Vec<Finding>, String)> = None;
            for &(level, stated) in levels {
                let what = format!("{format:?}, shuffle {shuffle}, {codec:?} level {level}");
                let compression = Compression::new(codec)
                    .with_shuffle(shuffle)
                    .with_level(level);
                let stated_level = options().with_compression(compression);
                let plan = stated_level.plan(&document);
                assert!(!plan.is_refused(), "{what}: {}", plan.report());
                let findings = plan.report().findings().to_vec();
                assert_query_and_write_agree_on(&stated_level, &document, &images, BOTH, &what);
                let (bytes, _) = write(plan, Supply::Whole, &images);
                reread(&bytes, &images, &what);
                let text = header(&bytes);
                assert_eq!(
                    generated(text, "XISF:CompressionLevel"),
                    Some(stated),
                    "{what}"
                );
                match &reference {
                    None => reference = Some((findings, blanked(text))),
                    Some((first, header)) => {
                        assert!(findings == *first, "{what}: the findings moved");
                        assert_eq!(blanked(text), *header, "{what}: the header moved");
                    }
                }
                if level == 1 {
                    let unstated = options()
                        .with_compression(Compression::new(codec).with_shuffle(shuffle))
                        .plan(&document);
                    let (default, _) = write(unstated, Supply::Whole, &images);
                    assert!(
                        default == bytes,
                        "{what}: the default level writes otherwise"
                    );
                }
                let (_, blocks) = subblock_unit(
                    &stated_level,
                    &document,
                    &images,
                    Supply::Whole,
                    false,
                    &what,
                );
                assert!(
                    blocks[0].compression.is_some(),
                    "{what}: the block is coded"
                );
                units += 1;
            }
        }
        units
    }

    /// A swept option changes only what it owns: against the same document uncompressed, each
    /// coding moves only the findings on its setting and its generated properties, and in the
    /// header only the `compression` attributes, the two properties it generates, and the
    /// sizes and positions; the samples reread the same.
    #[test]
    fn a_coding_changes_only_what_it_owns() {
        let mut document = Document::from(spec(SampleFormat::U8, 5, 3, 1));
        document.push(spec(SampleFormat::F64, 4, 2, 3));
        let images = vec![
            samples(SampleFormat::U8, 15, Samples::Ramp, 1),
            samples(SampleFormat::F64, 24, Samples::Random, 2),
        ];
        let plain_plan = options().plan(&document);
        let plain_findings: Vec<Finding> = plain_plan.report().findings().to_vec();
        let (plain, _) = write(plain_plan, Supply::Whole, &images);
        let plain_header = without_compression(header(&plain));
        for coding in CODINGS.into_iter().flatten() {
            let what = format!("{coding:?}");
            let plan = coded(Some(coding)).plan(&document);
            let kept: Vec<Finding> = plan
                .report()
                .findings()
                .iter()
                .filter(|f| !owned_by_compression(f))
                .cloned()
                .collect();
            assert!(kept == plain_findings, "{what}: {}", plan.report());
            let (bytes, report) = write(plan, Supply::Whole, &images);
            let kept: Vec<&Finding> = report
                .findings()
                .iter()
                .filter(|f| !owned_by_compression(f))
                .collect();
            assert_eq!(
                kept.len(),
                plain_findings.len(),
                "{what}: finish moved a finding"
            );
            assert_eq!(without_compression(header(&bytes)), plain_header, "{what}");
            reread(&bytes, &images, &what);
        }
    }
    /// The checksum set: 5 codings (7 under `libzstd`) × 5 digests × 3 locations × 9 formats ×
    /// 2 kinds of samples × 2 supplies, 2700 units (3780), each a 5 × 3 image of three channels on a sequential sink. Every
    /// unit's blocks carry `name:digest` on `Image` over their stored bytes, compressed or raw,
    /// an embedded block's decoded from its text, checked in `subblock_unit` against a digest
    /// this test computes. Every supply of one plan writes the same bytes, and every digest and
    /// location of one coding stores the same block.
    #[cfg(feature = "checksum")]
    #[test]
    fn the_xisf_checksums() {
        let mut units = 0;
        for coding in CODINGS {
            for format in FORMATS {
                for kind in SAMPLES {
                    let document = Document::from(spec(format, 5, 3, 3));
                    let images = vec![samples(format, 45, kind, format.bytes().into())];
                    let mut blocks: Option<Vec<u8>> = None;
                    for (location, (digest, name)) in LOCATIONS
                        .into_iter()
                        .flat_map(|l| DIGESTS.into_iter().map(move |d| (l, d)))
                    {
                        let case =
                            format!("{coding:?}, {format:?}, {kind:?}, {location:?}, {name}");
                        let options = coded(coding).with_checksum(digest).with_location(location);
                        let mut first: Option<Vec<u8>> = None;
                        for supply in SUPPLIES {
                            let what = format!("{case}, {supply:?} supply");
                            let agree = supply == Supply::Whole;
                            let (bytes, stated) =
                                subblock_unit(&options, &document, &images, supply, agree, &what);
                            match &first {
                                None => first = Some(bytes.clone()),
                                Some(f) => assert!(bytes == *f, "{what}: the supplies differ"),
                            }
                            let stored = stated[0].stored.clone();
                            match &blocks {
                                None => blocks = Some(stored),
                                Some(b) => assert!(stored == *b, "{what}: the block moved"),
                            }
                            units += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(units, CODINGS.len() * 540);
    }

    #[cfg(feature = "checksum")]
    /// Whether `f` is a finding a digest owns: on the `checksum` setting, or the document
    /// `Note` on the property it generates.
    fn owned_by_checksum(f: &Finding) -> bool {
        f.subject() == Subject::Setting("checksum")
            || (f.subject() == Subject::Document
                && f.effect() == Effect::Note
                && f.detail().contains("XISF:ChecksumAlgorithms"))
    }

    #[cfg(feature = "checksum")]
    /// The header with everything a digest owns removed: each `checksum` attribute, the property
    /// it generates, and the values `blanked` blanks.
    fn without_checksum(header: &str) -> String {
        let mut out = blanked(header);
        for (start, end) in [
            (" checksum=\"", "\""),
            ("<Property id=\"XISF:ChecksumAlgorithms\"", "</Property>"),
        ] {
            while let Some(at) = out.find(start) {
                let to = at + start.len() + out[at + start.len()..].find(end).expect("an end");
                out.replace_range(at..to + end.len(), "");
            }
        }
        out
    }

    /// A swept option changes only what it owns: against the same document with no digest, and
    /// against each other digest, a digest moves only the findings on its setting and its
    /// generated property, and in the header only the `checksum` attributes, that property and
    /// the sizes and positions that follow from the header's length; not one byte of any
    /// block, whatever the coding.
    #[cfg(feature = "checksum")]
    #[test]
    fn a_checksum_algorithm_changes_only_what_it_owns() {
        let mut document = Document::from(spec(SampleFormat::U8, 5, 3, 1));
        document.push(spec(SampleFormat::F64, 4, 2, 3));
        let images = vec![
            samples(SampleFormat::U8, 15, Samples::Ramp, 1),
            samples(SampleFormat::F64, 24, Samples::Random, 2),
        ];
        let stored = |bytes: &[u8]| -> Vec<Vec<u8>> {
            stated(bytes).into_iter().map(|b| b.stored).collect()
        };
        for coding in CODINGS {
            let what = format!("{coding:?}");
            let plain_plan = coded(coding).plan(&document);
            let plain_findings: Vec<Finding> = plain_plan.report().findings().to_vec();
            let (plain, plain_report) = write(plain_plan, Supply::Whole, &images);
            let plain_header = without_checksum(header(&plain));
            let mut previous: Option<(&str, Vec<u8>)> = None;
            for (digest, name) in DIGESTS {
                let what = format!("{what}, {name}");
                let plan = coded(coding).with_checksum(digest).plan(&document);
                let kept: Vec<Finding> = plan
                    .report()
                    .findings()
                    .iter()
                    .filter(|f| !owned_by_checksum(f))
                    .cloned()
                    .collect();
                assert!(kept == plain_findings, "{what}: {}", plan.report());
                assert!(
                    plan.report().findings().iter().any(owned_by_checksum),
                    "{what}: the digest's property is noted"
                );
                let (bytes, report) = write(plan, Supply::Whole, &images);
                let kept: Vec<&Finding> = report
                    .findings()
                    .iter()
                    .filter(|f| !owned_by_checksum(f))
                    .collect();
                assert!(
                    kept.iter().copied().eq(plain_report.findings()),
                    "{what}: finish moved a finding"
                );
                assert_eq!(without_checksum(header(&bytes)), plain_header, "{what}");
                assert_eq!(stored(&bytes), stored(&plain), "{what}: a block moved");
                reread(&bytes, &images, &what);
                if let Some((before, other)) = &previous {
                    let (a, b) = (header(other), header(&bytes));
                    assert_ne!(a, b, "{what}: the header is that of {before}");
                    assert_eq!(stored(other), stored(&bytes), "{what}: against {before}");
                }
                previous = Some((name, bytes));
            }
        }
    }

    // ------------------------------------------------------------------ the alignment set

    /// `block_alignment` values: both readings of no alignment, the least that aligns, a value
    /// that is no power of two, a page and the greatest.
    const ALIGNMENTS: [u16; 6] = [0, 1, 2, 3000, 4096, 65_535];

    /// The three ways an XISF unit's header is laid out.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Mode {
        /// Plain blocks, the header written first.
        First,
        /// Compressed blocks on a sequential sink: the header is held and written last.
        Held,
        /// Compressed blocks on a seekable sink: the header is patched into its reservation.
        Reserved,
    }

    const MODES: [Mode; 3] = [Mode::First, Mode::Held, Mode::Reserved];

    /// The options of `mode` at `alignment`.
    fn aligned(mode: Mode, alignment: u16) -> WriteOptions {
        let coding = match mode {
            Mode::First => None,
            _ => Some((Codec::Zlib, false)),
        };
        coded(coding).with_block_alignment(alignment)
    }

    /// The bytes `plan` writes on `sink`, each image supplied whole.
    fn write_on(plan: WritePlan, sink: SinkKind, images: &[Native]) -> Vec<u8> {
        fn feed<W: std::io::Write>(mut writer: astroframe::Writer<W>, images: &[Native]) -> W {
            for image in images {
                writer
                    .write_image(image.to_samples().as_slice())
                    .expect("writes");
            }
            writer.finish().expect("finishes").0
        }
        match sink {
            SinkKind::Seekable => feed(
                plan.seekable(Cursor::new(Vec::new())).expect("opens"),
                images,
            )
            .into_inner(),
            _ => feed(plan.sequential(Vec::new()).expect("opens"), images),
        }
    }

    /// Whether `f` is the `Note` on the property `block_alignment` generates.
    fn owned_by_alignment(f: &Finding) -> bool {
        f.subject() == Subject::Document
            && f.effect() == Effect::Note
            && f.detail().contains("XISF:BlockAlignmentSize")
    }

    /// The header with the property `block_alignment` generates removed, and the values
    /// `blanked` blanks.
    fn without_alignment(header: &str) -> String {
        let mut out = blanked(header);
        let start = "<Property id=\"XISF:BlockAlignmentSize\"";
        if let Some(at) = out.find(start) {
            let to = at + out[at..].find("/>").expect("an end");
            out.replace_range(at..to + 2, "");
        }
        out
    }

    /// One unit of the alignment set, asserted: it rereads equal on the sink `mode` writes on,
    /// the query and the write agree on both sinks, every block starts on a multiple of the
    /// alignment (and, from the second, at the end of the one before rounded up), every byte
    /// between the header's end and the last block's end that is no block's is zero, the unit
    /// ends with its last block, and `XISF:BlockAlignmentSize` is stated for 2 and more alone.
    /// Returns the bytes.
    fn aligned_unit(mode: Mode, alignment: u16, document: &Document, images: &[Native]) -> Vec<u8> {
        let what = format!("{mode:?}, alignment {alignment}, {} images", images.len());
        let options = aligned(mode, alignment);
        let plan = options.plan(document);
        assert!(!plan.is_refused(), "{what}: {}", plan.report());
        assert_query_and_write_agree_on(&options, document, images, BOTH, &what);
        let planned = plan.document().clone();
        let sink = match mode {
            Mode::Reserved => SinkKind::Seekable,
            _ => SinkKind::Sequential,
        };
        let bytes = write_on(plan, sink, images);
        assert_xisf_header_parses(&bytes, &planned, &what);
        reread(&bytes, images, &what);
        let text = header(&bytes);
        let a = u64::from(alignment.max(1));
        let mut end = 16 + text.len() as u64;
        let mut gaps = 0;
        let placed = blocks(text);
        assert_eq!(placed.len(), images.len(), "{what}");
        for (i, (_, position, size)) in placed.into_iter().enumerate() {
            let what = format!("{what}: block {i}");
            assert_eq!(position % a, 0, "{what}: at {position}");
            assert!(position >= end, "{what}: overlaps");
            // A reservation is longer than the header it holds, so its block is no nearer.
            if i > 0 || mode != Mode::Reserved {
                assert_eq!(position, end.next_multiple_of(a), "{what}: not the next");
            }
            let gap = &bytes[end as usize..position as usize];
            assert!(
                gap.iter().all(|&b| b == 0),
                "{what}: a gap byte is not zero"
            );
            gaps += gap.len();
            end = position + size;
        }
        assert_eq!(bytes.len() as u64, end, "{what}: the unit's end");
        if alignment >= 2 {
            assert!(gaps > 0, "{what}: no gap, so nothing was graded");
        }
        let stated = generated(text, "XISF:BlockAlignmentSize");
        let want = (alignment >= 2).then(|| alignment.to_string());
        assert_eq!(stated, want.as_deref(), "{what}: XISF:BlockAlignmentSize");
        bytes
    }

    /// The alignment set: 6 `block_alignment` values × 3 header layout modes × 2 image counts,
    /// 36 units, each written on a sequential sink or, for the reservation, a seekable one, and
    /// compared on both. Against the unit of alignment 0 in the same mode, an alignment moves
    /// only what it owns: not one byte of any block, no finding but the `Note` on its property,
    /// and in the header only that property and the positions.
    #[test]
    fn the_xisf_alignments() {
        let mut units = 0;
        for count in [1, 2] {
            let mut document = Document::from(spec(SampleFormat::U16, 40, 30, 1));
            let mut images = vec![samples(SampleFormat::U16, 1200, Samples::Ramp, 1)];
            if count == 2 {
                document.push(spec(SampleFormat::F32, 20, 10, 1));
                images.push(samples(SampleFormat::F32, 200, Samples::Random, 2));
            }
            let stored = |bytes: &[u8]| -> Vec<Vec<u8>> {
                blocks(header(bytes))
                    .iter()
                    .map(|&(_, position, size)| {
                        bytes[position as usize..(position + size) as usize].to_vec()
                    })
                    .collect()
            };
            for mode in MODES {
                let mut base: Option<(Vec<Vec<u8>>, String, Vec<Finding>)> = None;
                for alignment in ALIGNMENTS {
                    let bytes = aligned_unit(mode, alignment, &document, &images);
                    let plan = aligned(mode, alignment).plan(&document);
                    let kept: Vec<Finding> = plan
                        .report()
                        .findings()
                        .iter()
                        .filter(|f| !owned_by_alignment(f))
                        .cloned()
                        .collect();
                    let now = (stored(&bytes), without_alignment(header(&bytes)), kept);
                    match &base {
                        None => base = Some(now),
                        Some(first) => {
                            let what = format!("{mode:?}, alignment {alignment}, {count} images");
                            assert!(first.0 == now.0, "{what}: a block moved");
                            assert_eq!(first.1, now.1, "{what}: the header moved");
                            assert!(first.2 == now.2, "{what}: a finding moved");
                        }
                    }
                    units += 1;
                }
            }
        }
        assert_eq!(units, 36);
    }

    // ------------------------------------------------------------------ property blocks

    /// Criterion 46, *Block values follow the table*, and the inline threshold set of § Options →
    /// The test matrix: block-valued properties written from `BlockBytes`, reread and fetched.
    mod property_blocks {
        use super::*;
        use astroframe::{
            BlockBytes, BlockDimensions, Cause, Conformance, Property, PropertyType, Reader,
        };

        /// The thresholds and block lengths of the set (B-2839).
        const THRESHOLDS: [u16; 3] = [0, 16, 65_535];
        const LENGTHS: [usize; 5] = [0, 15, 16, 17, 65_536];

        /// `n` bytes that every codec shrinks, distinct per `seed`.
        fn ramp(n: usize, seed: u8) -> Vec<u8> {
            (0..n).map(|i| (i / 8) as u8 ^ seed).collect()
        }

        /// A one-byte vector block of `bytes`, little-endian.
        fn vector(bytes: Vec<u8>) -> BlockBytes {
            let length = bytes.len() as u64;
            BlockBytes::new(bytes, BlockDimensions::Vector { length }, ByteOrder::Little)
        }

        /// The 5 × 3 image every unit of these sets holds, and its samples.
        fn image() -> (ImageSpec, Native) {
            (
                spec(SampleFormat::U16, 5, 3, 1),
                samples(SampleFormat::U16, 15, Samples::Ramp, 1),
            )
        }

        /// The element of the property `id` in `header`, start tag to end.
        fn element<'a>(header: &'a str, id: &str) -> Option<&'a str> {
            let at = header.find(&format!("<Property id=\"{id}\""))?;
            let rest = &header[at..];
            let tag = rest.find('>').expect("a start tag");
            let end = match rest[..tag].ends_with('/') {
                true => tag + 1,
                false => tag + rest[tag..].find("</Property>").expect("an end tag") + 11,
            };
            Some(&rest[..end])
        }

        /// Every property of every scope of `bytes`, its blocks fetched by the reader that
        /// described them: the document's, then each image's.
        fn reread_properties(bytes: &[u8]) -> (Vec<Property>, Vec<Vec<Property>>) {
            let mut reader = Reader::seekable(Cursor::new(bytes)).expect("reads");
            let mut document = Document::new();
            while reader.next_image().expect("walks") {
                let header = reader.current_header().expect("a header");
                document.push_header(&header).expect("describes");
            }
            reader
                .read_property_blocks(document.properties_mut())
                .expect("fetches");
            for image in document.images_mut() {
                reader
                    .read_property_blocks(image.properties_mut())
                    .expect("fetches");
            }
            let images = document.images().iter().map(|s| s.properties().to_vec());
            (document.properties().to_vec(), images.collect())
        }

        /// The property-blocks design's lossless copy (A-139, B-2848): `got` has `want`'s
        /// identifier, classified type, `format` and `comment`, and bytes of the same
        /// dimensions, byte order and contents.
        fn assert_lossless(got: &Property, want: &Property, what: &str) {
            let classified = |p: &Property| PropertyType::classify(p.property_type().as_str());
            assert_eq!(got.id(), want.id(), "{what}");
            assert_eq!(classified(got), classified(want), "{what}");
            assert_eq!(got.format(), want.format(), "{what}");
            assert_eq!(got.comment(), want.comment(), "{what}");
            let (Some(a), Some(b)) = (got.value().as_bytes(), want.value().as_bytes()) else {
                panic!("{what}: {:?} rereads as {:?}", want.value(), got.value());
            };
            assert_eq!(a.dimensions(), b.dimensions(), "{what}");
            assert_eq!(a.byte_order(), b.byte_order(), "{what}");
            assert!(
                a.as_slice() == b.as_slice(),
                "{what}: the bytes reread otherwise"
            );
        }

        /// The inline threshold set: three thresholds against five block lengths, in each
        /// location, with compression on (zlib, shuffle asked) and off, 90 units. Each is the
        /// criterion 27 check on both sinks, and its block rereads by its bytes: inline when it
        /// is empty or within the threshold measured before compression (B-1443), empty with
        /// nothing between its tags (B-1445), never shuffled (B-1442), and otherwise where
        /// `location` puts the pixel block, attached ahead of it (B-930).
        #[test]
        fn the_inline_threshold_set() {
            let mut units = 0;
            for threshold in THRESHOLDS {
                for length in LENGTHS {
                    for location in LOCATIONS {
                        for compressed in [false, true] {
                            let what = format!(
                                "threshold {threshold}, {length} bytes, {location:?}, \
                                 compressed {compressed}"
                            );
                            let block = vector(ramp(length, 3));
                            let (spec, pixels) = image();
                            let mut document = Document::from(spec);
                            document.images_mut()[0]
                                .properties_mut()
                                .push(Property::block(
                                    "Pipeline:State",
                                    PropertyType::UI8Vector,
                                    block.clone(),
                                ));
                            let mut options = options()
                                .with_location(location)
                                .with_max_inline_block_bytes(threshold);
                            if compressed {
                                let zlib = Compression::new(Codec::Zlib).with_shuffle(true);
                                options = options.with_compression(zlib);
                            }
                            let samples = std::slice::from_ref(&pixels);
                            let bytes = assert_query_and_write_agree_on(
                                &options, &document, samples, BOTH, &what,
                            );
                            let text = header(&bytes);
                            let element = element(text, "Pipeline:State").expect("written");
                            let inline = length == 0 || length <= usize::from(threshold);
                            let hex = location == BlockLocation::EmbeddedBase16;
                            let at = match (inline, location) {
                                (true, _) if hex => "location=\"inline:hex\"",
                                (true, _) => "location=\"inline:base64\"",
                                (false, BlockLocation::Attachment) => "location=\"attachment:",
                                (false, _) => "location=\"embedded\"",
                            };
                            assert!(element.contains(at), "{what}: {element}");
                            assert!(!element.contains("+sh"), "{what}: {element}");
                            // B-1311: the threshold is stated where blocks are attached.
                            let stated = format!(
                                "<Property id=\"XISF:MaxInlineBlockSize\" type=\"UInt16\" \
                                 value=\"{threshold}\"/>"
                            );
                            let states = threshold > 0 && location == BlockLocation::Attachment;
                            assert_eq!(text.contains(&stated), states, "{what}");
                            assert_eq!(text.contains("MaxInlineBlockSize"), states, "{what}");
                            assert!(!element.contains("value="), "{what}: {element}");
                            if length == 0 {
                                assert!(element.ends_with("\"></Property>"), "{what}: {element}");
                                assert!(!element.contains("compression"), "{what}: {element}");
                            }
                            if compressed && length == 65_536 {
                                let coded = format!("compression=\"zlib:{length}\"");
                                assert!(element.contains(&coded), "{what}: {element}");
                                assert!(text.contains("zlib+sh:30:2"), "{what}: the image's");
                            }
                            if !inline && location == BlockLocation::Attachment {
                                let property = element
                                    .split("location=\"attachment:")
                                    .nth(1)
                                    .and_then(|l| l.split(':').next())
                                    .and_then(|p| p.parse::<u64>().ok())
                                    .expect("a position");
                                let (_, pixel, _) = blocks(text)[0];
                                assert!(property < pixel, "{what}: the property block follows");
                            }
                            let (_, images) = reread_properties(&bytes);
                            let got = images[0]
                                .iter()
                                .find(|p| p.id() == "Pipeline:State")
                                .expect("reread");
                            assert_lossless(got, &document.images()[0].properties()[0], &what);
                            reread(&bytes, samples, &what);
                            units += 1;
                        }
                    }
                }
            }
            assert_eq!(units, 90);
        }

        /// What a row of the block-value table gives under one setting.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Outcome {
            /// Written as a block, with no finding.
            Written,
            /// Written as given, `NonConforming`, `Conformance`.
            NonConforming,
            /// `NotWritten`, with this cause.
            Lost(Cause),
        }

        /// One case of the block-value test: its row, the property, what `Strict` and `Lenient`
        /// give, and the attributes its element states when it is written.
        struct Case {
            row: &'static str,
            property: Property,
            strict: Outcome,
            lenient: Outcome,
            attributes: &'static [&'static str],
            absent: &'static [&'static str],
        }

        fn bytes(data: &[u8], dimensions: BlockDimensions, order: ByteOrder) -> BlockBytes {
            BlockBytes::new(data.to_vec(), dimensions, order)
        }

        fn cases() -> Vec<Case> {
            use BlockDimensions::{Matrix, Unspecified, Vector};
            use ByteOrder::{Big, Little};
            use Outcome::{Lost, NonConforming, Written};
            let block = |id: &str, ty: PropertyType, b: BlockBytes| Property::block(id, ty, b);
            let f64s: Vec<u8> = [1.5f64, -2.0, 0.25]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            vec![
                Case {
                    row: "a vector of its dimensions",
                    property: block(
                        "P:Vector",
                        PropertyType::F64Vector,
                        bytes(&f64s, Vector { length: 3 }, Little),
                    )
                    .with_format("%.3f")
                    .with_comment("three"),
                    strict: Written,
                    lenient: Written,
                    attributes: &["type=\"F64Vector\"", "length=\"3\""],
                    absent: &["byteOrder", "rows="],
                },
                Case {
                    row: "a matrix of its dimensions",
                    property: block(
                        "P:Matrix",
                        PropertyType::UI16Matrix,
                        bytes(
                            &[1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0],
                            Matrix {
                                rows: 2,
                                columns: 3,
                            },
                            Little,
                        ),
                    ),
                    strict: Written,
                    lenient: Written,
                    attributes: &["type=\"UI16Matrix\"", "rows=\"2\"", "columns=\"3\""],
                    absent: &["length="],
                },
                Case {
                    // B-2239: a `String` holding raw bytes is a data block.
                    row: "a String block in UTF-8",
                    property: block(
                        "P:String",
                        PropertyType::String,
                        bytes("M 31 \u{e9}".as_bytes(), Unspecified, Little),
                    ),
                    strict: Written,
                    lenient: Written,
                    attributes: &["type=\"String\""],
                    absent: &["length=", "rows="],
                },
                Case {
                    // B-2846: an `Other` the specification defines is that type.
                    row: "Other(\"F64Vector\")",
                    property: block(
                        "P:Other64",
                        PropertyType::Other("F64Vector".into()),
                        bytes(&f64s, Vector { length: 3 }, Little),
                    ),
                    strict: Written,
                    lenient: Written,
                    attributes: &["type=\"F64Vector\"", "length=\"3\""],
                    absent: &[],
                },
                Case {
                    // B-2847, B-2236: big-endian single bytes state their byte order.
                    row: "byteOrder=\"big\" on single bytes",
                    property: block(
                        "P:Bytes",
                        PropertyType::UI8Vector,
                        bytes(&[9, 8, 7], Vector { length: 3 }, Big),
                    ),
                    strict: Written,
                    lenient: Written,
                    attributes: &["byteOrder=\"big\"", "length=\"3\""],
                    absent: &[],
                },
                Case {
                    // B-2840: a big-endian block is written unswapped.
                    row: "a big-endian vector",
                    property: block(
                        "P:Big",
                        PropertyType::UI16Vector,
                        bytes(&[1, 2, 3, 4], Vector { length: 2 }, Big),
                    ),
                    strict: Written,
                    lenient: Written,
                    attributes: &["byteOrder=\"big\"", "length=\"2\""],
                    absent: &[],
                },
                Case {
                    // B-2843.
                    row: "a scalar type with Vector dimensions",
                    property: block(
                        "P:Scalar",
                        PropertyType::Int32,
                        bytes(&[1, 2, 3, 4], Vector { length: 1 }, Little),
                    ),
                    strict: Lost(Cause::Invalid),
                    lenient: Lost(Cause::Invalid),
                    attributes: &[],
                    absent: &[],
                },
                Case {
                    row: "a vector whose length contradicts its dimensions",
                    property: block(
                        "P:Short",
                        PropertyType::UI16Vector,
                        bytes(&[1, 2, 3], Vector { length: 2 }, Little),
                    ),
                    strict: Lost(Cause::Invalid),
                    lenient: Lost(Cause::Invalid),
                    attributes: &[],
                    absent: &[],
                },
                Case {
                    // B-2844, B-1426.
                    row: "String bytes that are not UTF-8",
                    property: block(
                        "P:Latin",
                        PropertyType::String,
                        bytes(&[0x63, 0x61, 0x66, 0xe9], Unspecified, Little),
                    ),
                    strict: Lost(Cause::Conformance),
                    lenient: NonConforming,
                    attributes: &["type=\"String\""],
                    absent: &["length="],
                },
                Case {
                    row: "String bytes holding 0x00",
                    property: block(
                        "P:Nul",
                        PropertyType::String,
                        bytes(&[0x61, 0x00, 0x62], Unspecified, Little),
                    ),
                    strict: Lost(Cause::Conformance),
                    lenient: NonConforming,
                    attributes: &["type=\"String\""],
                    absent: &[],
                },
                Case {
                    // B-2845, B-1428: the empty inline block, never an empty attachment.
                    row: "a zero-length block under String",
                    property: block(
                        "P:Empty",
                        PropertyType::String,
                        bytes(&[], Unspecified, Little),
                    ),
                    strict: Lost(Cause::Conformance),
                    lenient: NonConforming,
                    attributes: &["location=\"inline:base64\"></Property>"],
                    absent: &["attachment", "compression"],
                },
                Case {
                    // B-1430.
                    row: "a scalar, complex or TimePoint type",
                    property: block(
                        "P:Float",
                        PropertyType::Float64,
                        bytes(&1.25f64.to_le_bytes(), Unspecified, Little),
                    ),
                    strict: Lost(Cause::Conformance),
                    lenient: NonConforming,
                    attributes: &["type=\"Float64\""],
                    absent: &["length=", "rows=", "value="],
                },
                Case {
                    row: "a complex type",
                    property: block(
                        "P:Complex",
                        PropertyType::Complex32,
                        bytes(&[0; 8], Unspecified, Little),
                    ),
                    strict: Lost(Cause::Conformance),
                    lenient: NonConforming,
                    attributes: &["type=\"Complex32\""],
                    absent: &["length=", "value="],
                },
                Case {
                    row: "a TimePoint type",
                    property: block(
                        "P:Time",
                        PropertyType::TimePoint,
                        bytes(b"2026", Unspecified, Little),
                    ),
                    strict: Lost(Cause::Conformance),
                    lenient: NonConforming,
                    attributes: &["type=\"TimePoint\""],
                    absent: &["length=", "value="],
                },
                Case {
                    // B-1432, B-1654: the name verbatim, the dimensions as stated.
                    row: "an Other type",
                    property: block(
                        "P:Custom",
                        PropertyType::Other("Custom".into()),
                        bytes(
                            &[1, 2, 3, 4, 5, 6],
                            Matrix {
                                rows: 2,
                                columns: 3,
                            },
                            Little,
                        ),
                    ),
                    strict: Lost(Cause::Conformance),
                    lenient: NonConforming,
                    attributes: &["type=\"Custom\"", "rows=\"2\"", "columns=\"3\""],
                    absent: &[],
                },
            ]
        }

        /// The plan's findings on the one property of image 0.
        fn shapes(plan: &WritePlan) -> Vec<(Effect, Option<Cause>)> {
            plan.report()
                .findings()
                .iter()
                .filter(|f| f.image() == Some(0) && matches!(f.subject(), Subject::Property(_)))
                .map(|f| (f.effect(), f.cause()))
                .collect()
        }

        /// Criterion 46: one case per row of the block-value table of § Writing XISF →
        /// Properties, and the named cases, under each setting (B-2838). Each plan raises what
        /// the row gives; the unit is the criterion 27 check on both sinks; a block written
        /// rereads as the property-blocks design's lossless copy, its element stating the
        /// dimensions and byte order the row gives and no `value` (B-1439, B-1440), its bytes
        /// the caller's, never swapped (B-045, B-986, B-2840); and one not written is absent.
        /// The rows of an unfetched or unavailable value are graded on a unit a reader
        /// described, in `tests/xisf_write_decisions.rs`.
        #[test]
        fn block_values_follow_the_table() {
            let mut graded = 0;
            for case in cases() {
                for conformance in [Conformance::Strict, Conformance::Lenient] {
                    let what = format!("{}, {conformance:?}", case.row);
                    let (spec, pixels) = image();
                    let mut document = Document::from(spec);
                    document.images_mut()[0]
                        .properties_mut()
                        .push(case.property.clone());
                    let options = options().with_conformance(conformance);
                    let plan = options.plan(&document);
                    assert!(!plan.is_refused(), "{what}: {}", plan.report());
                    let outcome = match conformance {
                        Conformance::Strict => case.strict,
                        _ => case.lenient,
                    };
                    let want = match outcome {
                        Outcome::Written => vec![],
                        Outcome::NonConforming => {
                            vec![(Effect::NonConforming, Some(Cause::Conformance))]
                        }
                        Outcome::Lost(cause) => vec![(Effect::NotWritten, Some(cause))],
                    };
                    assert_eq!(shapes(&plan), want, "{what}: {}", plan.report());
                    let samples = std::slice::from_ref(&pixels);
                    let bytes =
                        assert_query_and_write_agree_on(&options, &document, samples, BOTH, &what);
                    let text = header(&bytes);
                    let (_, images) = reread_properties(&bytes);
                    let id = case.property.id();
                    let got = images[0].iter().find(|p| p.id() == id);
                    match outcome {
                        Outcome::Lost(_) => {
                            assert!(got.is_none(), "{what}: written");
                            assert!(element(text, id).is_none(), "{what}");
                        }
                        _ => {
                            let element = element(text, id).expect("written");
                            for attribute in case.attributes {
                                assert!(element.contains(attribute), "{what}: {element}");
                            }
                            for attribute in case.absent {
                                assert!(!element.contains(attribute), "{what}: {element}");
                            }
                            assert!(!element.contains("value="), "{what}: {element}");
                            assert_lossless(got.expect("reread"), &case.property, &what);
                        }
                    }
                    graded += 1;
                }
            }
            assert_eq!(graded, 2 * cases().len());
        }

        /// Criterion 46 (B-2842, B-961, B-2408): attached property blocks precede the pixel
        /// blocks, shown by a forward-only copy of each written unit that fetches every
        /// property block, those of `Metadata` first and then each image's, and then reads
        /// every image's samples, never seeking back. The copy is written and rereads equal.
        #[test]
        fn a_forward_only_copy_fetches_every_block_then_the_pixels() {
            let mut document = Document::from(spec(SampleFormat::U16, 5, 3, 1));
            document.push(spec(SampleFormat::U8, 4, 2, 1));
            document.properties_mut().push(Property::block(
                "XISF:Thumbnail",
                PropertyType::UI8Vector,
                vector(ramp(40, 1)),
            ));
            document.images_mut()[0]
                .properties_mut()
                .push(Property::block(
                    "Pipeline:First",
                    PropertyType::UI8Vector,
                    vector(ramp(50, 2)),
                ));
            document.images_mut()[1]
                .properties_mut()
                .push(Property::block(
                    "Pipeline:Second",
                    PropertyType::UI8Vector,
                    vector(ramp(60, 4)),
                ));
            let images = [
                samples(SampleFormat::U16, 15, Samples::Ramp, 1),
                samples(SampleFormat::U8, 8, Samples::Random, 2),
            ];
            let lenient = options().with_conformance(Conformance::Lenient);
            // A digest is a build feature; the codec mode holds its unit without one.
            let digest =
                cfg!(feature = "checksum").then(|| lenient.clone().with_checksum(Checksum::Sha1));
            let modes = [
                Some(lenient.clone()),
                digest,
                Some(
                    lenient
                        .clone()
                        .with_compression(Compression::new(Codec::Lz4))
                        .with_block_alignment(64),
                ),
            ];
            for (m, options) in modes.iter().enumerate() {
                let Some(options) = options else { continue };
                for sink in BOTH.iter().copied() {
                    let what = format!("mode {m}, {sink:?}");
                    let plan = options.plan(&document);
                    assert!(!plan.is_refused(), "{what}: {}", plan.report());
                    let (bytes, _) = write_to(plan, sink, Supply::Whole, &images);
                    // Sketch (c) on forward-only sources: one reader describes and fetches, in
                    // the order the lists are taken, and a second reads the pixels.
                    let mut headers = Reader::sequential(Cursor::new(&bytes)).expect("reads");
                    let mut copy = Document::new();
                    while headers.next_image().expect("walks") {
                        copy.push_header(&headers.current_header().expect("a header"))
                            .expect("describes");
                    }
                    headers
                        .read_property_blocks(copy.properties_mut())
                        .unwrap_or_else(|e| panic!("{what}: the Metadata block: {e}"));
                    for image in copy.images_mut() {
                        headers
                            .read_property_blocks(image.properties_mut())
                            .unwrap_or_else(|e| panic!("{what}: an image's block: {e}"));
                    }
                    let mut reader = Reader::sequential(Cursor::new(&bytes)).expect("reads");
                    let mut read = Vec::new();
                    while reader.next_image().expect("walks") {
                        read.push(Native::from(reader.read_samples().expect("samples")));
                    }
                    assert_eq!(read.len(), images.len(), "{what}");
                    for (got, want) in read.iter().zip(&images) {
                        assert_same_samples(got.to_samples(), reread_as(want), &what);
                    }
                    let copied = options.plan(&copy);
                    assert!(!copied.is_refused(), "{what}: {}", copied.report());
                    let (again, _) = write_to(copied, sink, Supply::Whole, &read);
                    let (meta, scopes) = reread_properties(&again);
                    let meta = meta.iter().find(|p| p.id() == "XISF:Thumbnail");
                    assert_lossless(meta.expect("reread"), &document.properties()[0], &what);
                    for (i, list) in scopes.iter().enumerate() {
                        let want = &document.images()[i].properties()[0];
                        let got = list.iter().find(|p| p.id() == want.id()).expect("reread");
                        assert_lossless(got, want, &what);
                    }
                }
            }
        }

        /// B-784: a default copy, threshold 0, moves a source's inline property blocks out of
        /// the header into attachments, and the reread is equal either way: the reader
        /// reports no location. Under a threshold that holds them, they stay inline.
        #[test]
        fn a_default_copy_moves_inline_blocks_out_of_the_header() {
            let (spec, pixels) = image();
            let mut source = Document::from(spec);
            source.images_mut()[0]
                .properties_mut()
                .push(Property::block(
                    "Pipeline:State",
                    PropertyType::UI8Vector,
                    vector(ramp(12, 5)),
                ));
            let inline = options().with_max_inline_block_bytes(16);
            let samples = std::slice::from_ref(&pixels);
            let written =
                assert_query_and_write_agree_on(&inline, &source, samples, BOTH, "source");
            assert!(header(&written).contains("location=\"inline:base64\""));
            let mut reader = Reader::seekable(Cursor::new(&written)).expect("reads");
            assert!(reader.next_image().expect("walks"));
            let mut copy = Document::new();
            copy.push_header(&reader.current_header().expect("a header"))
                .expect("describes");
            reader
                .read_property_blocks(copy.images_mut()[0].properties_mut())
                .expect("fetches");
            let read = Native::from(reader.read_samples().expect("samples"));
            for (options, at) in [
                (options(), "location=\"attachment:"),
                (inline, "location=\"inline:base64\""),
            ] {
                let bytes = assert_query_and_write_agree_on(
                    &options,
                    &copy,
                    std::slice::from_ref(&read),
                    BOTH,
                    at,
                );
                let element = element(header(&bytes), "Pipeline:State").expect("written");
                assert!(element.contains(at), "{element}");
                let (_, images) = reread_properties(&bytes);
                let got = images[0].iter().find(|p| p.id() == "Pipeline:State");
                assert_lossless(
                    got.expect("reread"),
                    &source.images()[0].properties()[0],
                    at,
                );
            }
        }

        /// A-141: a block whose type was read from the alternate spelling `ByteArray` is
        /// copied under the primary name, `UI8Vector`, its bytes unchanged.
        #[test]
        fn an_alternate_type_spelling_is_written_under_its_primary_name() {
            use super::super::common::xisf::{PropertyBlock, Stored, Unit, le_u16};
            let source = Unit::new()
                .image_with_properties(
                    r#"geometry="5:3:1" sampleFormat="UInt16""#,
                    le_u16(&[7; 15]),
                    &[PropertyBlock::new(
                        r#"id="Pipeline:State" type="ByteArray" length="3""#,
                        &[1, 2, 3],
                        Stored::InlineBase64,
                    )],
                )
                .build();
            let mut reader = Reader::seekable(Cursor::new(&source)).expect("reads");
            assert!(reader.next_image().expect("walks"));
            let mut copy = Document::new();
            copy.push_header(&reader.current_header().expect("a header"))
                .expect("describes");
            reader
                .read_property_blocks(copy.images_mut()[0].properties_mut())
                .expect("fetches");
            let read = Native::from(reader.read_samples().expect("samples"));
            let bytes = assert_query_and_write_agree_on(
                &options(),
                &copy,
                std::slice::from_ref(&read),
                BOTH,
                "ByteArray",
            );
            let text = header(&bytes);
            let element = element(text, "Pipeline:State").expect("written");
            assert!(element.contains(r#"type="UI8Vector""#), "{element}");
            assert!(!text.contains("ByteArray"), "{text}");
            let (_, images) = reread_properties(&bytes);
            let got = images[0].iter().find(|p| p.id() == "Pipeline:State");
            assert_lossless(
                got.expect("reread"),
                &copy.images()[0].properties()[0],
                "ByteArray",
            );
        }
    }
}
