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
