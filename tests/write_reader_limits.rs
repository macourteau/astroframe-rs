//! Criterion 47, *`ReaderLimits` notes are true in both directions*, cap by cap: for each cap
//! step 6c measures, under a lowered `WriteOptions::limits`, a fixture at the cap carries no
//! note and rereads under those limits, and one just over it carries the note, is
//! `LimitExceeded` to a reader at those limits, and rereads under raised ones. Each unit is also
//! the criterion 27 check, on both sink kinds.
//!
//! An excess a setting causes is refused rather than noted, in the same file. Where the plan
//! measures a bound (a compressed block's stored size, the positions after one, the XML header's
//! length), the just-over fixture is uncompressed, so that the bound is the size, and a
//! compressed fixture is graded at its bound, under the cap there. The XML header's length is
//! the exception: the plan measures it at the closed bound `F + 20n` whatever the layout, so an
//! uncompressed header with attachments is shorter than its bound, and its just-over cap is one
//! under the length the unit declares.
//!
//! `zstd_window_bytes` is written only under `libzstd`, the one build with a zstd encoder: there
//! each admitted level's window is graded both ways on a block above 8 MiB, and against the
//! window its frame declares. Without the feature its note is graded on the plan alone, in
//! `tests/xisf_write_decisions.rs`.

#![cfg(all(feature = "write", feature = "read"))]
#![cfg(any(feature = "fits", feature = "xisf"))]

mod common;

use std::io::Cursor;
use std::time::{Duration, SystemTime};

use astroframe::{
    Cause, DecodeOptions, Document, Effect, Format, ImageSpec, Limits, SampleFormat, WriteOptions,
    WritePlan,
};
use common::roundtrip::Native;

fn options(format: Format) -> WriteOptions {
    WriteOptions::new(format).with_creation_time(SystemTime::UNIX_EPOCH + Duration::from_secs(1))
}

fn spec(width: u32, height: u32, channels: u32, format: SampleFormat) -> ImageSpec {
    ImageSpec::new(width, height, channels, format).expect("sizes")
}

/// `UInt16` samples for every image of `document`, a ramp each.
fn ramps(document: &Document) -> Vec<Native> {
    document
        .images()
        .iter()
        .map(|s| Native::U16((0..s.sample_count()).map(|i| (i * 7) as u16).collect()))
        .collect()
}

/// How a row's reader takes the unit.
#[derive(Clone, Copy)]
enum Read {
    /// Seekable: every image's samples and every property block of its own list.
    Whole,
    /// Forward-only, the last image's samples alone: the longest skip any read order makes.
    Last,
}

/// The figure the cap is compared with.
#[derive(Clone, Copy)]
enum Figure {
    /// Counted by hand from the fixture.
    Known(u64),
    /// A constant of the emitter, or a size the layout decides: the one the note quotes.
    Quoted,
    /// The XML header's length, which the plan measures at its bound: just over is under the
    /// length the written unit declares, and at the cap is at the bound the note quotes.
    #[cfg(feature = "xisf")]
    Declared,
}

struct Row {
    cap: &'static str,
    set: fn(&mut Limits, u64),
    figure: Figure,
    options: WriteOptions,
    document: Document,
    samples: Vec<Native>,
    read: Read,
    /// The same document under options whose output the plan measures at a bound.
    bounded: Option<WriteOptions>,
}

impl Row {
    fn new(
        cap: &'static str,
        set: fn(&mut Limits, u64),
        figure: Figure,
        options: WriteOptions,
        document: Document,
    ) -> Row {
        let samples = match document.images().first().map(ImageSpec::sample_format) {
            Some(SampleFormat::U8) => document
                .images()
                .iter()
                .map(|s| Native::U8((0..s.sample_count()).map(|i| (i % 251) as u8).collect()))
                .collect(),
            _ => ramps(&document),
        };
        Row {
            cap,
            set,
            figure,
            options,
            document,
            samples,
            read: Read::Whole,
            bounded: None,
        }
    }

    fn read(mut self, read: Read) -> Row {
        self.read = read;
        self
    }

    #[cfg(feature = "xisf")]
    fn bounded(mut self, options: WriteOptions) -> Row {
        self.bounded = Some(options);
        self
    }

    fn limits(&self, value: u64) -> Limits {
        let mut limits = Limits::default();
        (self.set)(&mut limits, value);
        limits
    }

    /// The details of the plan's notes on this cap.
    fn notes(&self, plan: &WritePlan) -> Vec<String> {
        let name = format!("`Limits::{}`", self.cap);
        plan.report()
            .findings()
            .iter()
            .filter(|f| f.cause() == Some(Cause::ReaderLimits) && f.detail().contains(&name))
            .inspect(|f| assert_eq!(f.effect(), Effect::Note, "{}: {f}", self.cap))
            .map(|f| f.detail().to_owned())
            .collect()
    }

    /// The figure a note quotes: the number after `reaches`, or after `stores up to`.
    fn quoted(detail: &str) -> u64 {
        let rest = detail
            .split("reaches ")
            .nth(1)
            .or_else(|| detail.split("stores up to ").nth(1))
            .unwrap_or_else(|| panic!("no figure in {detail}"));
        rest.split(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|n| n.parse().ok())
            .expect("a number")
    }

    /// The written unit, read back by this row's reader at `limits`.
    fn reread(&self, bytes: &[u8], limits: Limits) -> astroframe::Result<()> {
        let decode = DecodeOptions::from(limits);
        match self.read {
            Read::Whole => {
                let mut reader = decode.seekable(Cursor::new(bytes))?;
                while reader.next_image()? {
                    let header = reader.current_header()?;
                    reader.read_samples()?;
                    let mut own: Vec<_> = header
                        .properties()
                        .iter()
                        .filter(|p| p.value().as_block().is_some())
                        .cloned()
                        .collect();
                    reader.read_property_blocks(&mut own)?;
                }
            }
            Read::Last => {
                let mut reader = decode.sequential(Cursor::new(bytes))?;
                for _ in 0..self.document.images().len() {
                    assert!(reader.next_image()?);
                }
                reader.read_samples()?;
            }
        }
        Ok(())
    }

    fn written(&self, options: &WriteOptions, what: &str) -> Vec<u8> {
        common::agree::assert_query_and_write_agree(options, &self.document, &self.samples, what)
    }

    fn grade(&self) {
        let cap = self.cap;
        let at = |value: u64| self.options.clone().with_limits(self.limits(value));
        let quoted = || {
            let notes = self.notes(&at(0).plan(&self.document));
            Row::quoted(
                notes
                    .first()
                    .unwrap_or_else(|| panic!("{cap}: no note at 0")),
            )
        };
        // The cap just under the output, and the figure at which the plan notes nothing.
        let (over, figure) = match self.figure {
            Figure::Known(n) => (n - 1, n),
            Figure::Quoted => {
                let n = quoted();
                (n - 1, n)
            }
            #[cfg(feature = "xisf")]
            Figure::Declared => {
                let bytes = self.written(&self.options, &format!("{cap} at the defaults"));
                let declared = u32::from_le_bytes(bytes[8..12].try_into().expect("a length"));
                let bound = quoted();
                assert!(
                    u64::from(declared) <= bound,
                    "{cap}: {declared} past {bound}"
                );
                (u64::from(declared) - 1, bound)
            }
        };

        let plan = at(over).plan(&self.document);
        assert!(!plan.is_refused(), "{cap}: {}", plan.report());
        let notes = self.notes(&plan);
        assert!(
            !notes.is_empty(),
            "{cap}: no note just over: {}",
            plan.report()
        );
        if let Figure::Quoted = self.figure {
            assert_eq!(Row::quoted(&notes[0]), figure, "{cap}");
        }
        let bytes = self.written(&at(over), &format!("{cap} just over"));
        let refused = self.reread(&bytes, self.limits(over));
        let error = refused.expect_err(&format!("{cap}: a reader just under the output reads it"));
        assert_eq!(common::kind(&error), "LimitExceeded", "{cap}: {error}");
        self.reread(&bytes, Limits::default())
            .unwrap_or_else(|e| panic!("{cap}: raised limits do not read it: {e}"));

        let under = at(figure);
        let plan = under.plan(&self.document);
        assert!(
            self.notes(&plan).is_empty(),
            "{cap}: a note at the cap: {}",
            plan.report()
        );
        let bytes = self.written(&under, &format!("{cap} at the cap"));
        self.reread(&bytes, self.limits(figure))
            .unwrap_or_else(|e| panic!("{cap}: a reader at the cap does not read it: {e}"));

        if let Some(bounded) = &self.bounded {
            let at = |value: u64| bounded.clone().with_limits(self.limits(value));
            let notes = self.notes(&at(0).plan(&self.document));
            let bound = Row::quoted(notes.first().unwrap_or_else(|| panic!("{cap}: no bound")));
            let under = at(bound);
            assert!(self.notes(&under.plan(&self.document)).is_empty(), "{cap}");
            let bytes = self.written(&under, &format!("{cap} at its bound"));
            self.reread(&bytes, self.limits(bound))
                .unwrap_or_else(|e| panic!("{cap}: the output passes its bound: {e}"));
        }
    }
}

/// Three small images, for the caps a count or a skip decides.
fn three(format: SampleFormat) -> Document {
    let mut document = Document::from(spec(2, 2, 1, format));
    document.push(spec(3, 2, 1, format));
    document.push(spec(2, 3, 1, format));
    document
}

/// The caps both targets measure alike: the image count, each image's samples and sample
/// bytes, one staging row, and the longest skip.
fn both(format: Format) -> Vec<Row> {
    let one = || Document::from(spec(4, 3, 2, SampleFormat::U16));
    vec![
        Row::new(
            "images_per_source",
            |l, v| l.images_per_source = v as u32,
            Figure::Known(3),
            options(format),
            three(SampleFormat::U16),
        ),
        Row::new(
            "total_samples",
            |l, v| l.total_samples = v,
            Figure::Known(24),
            options(format),
            one(),
        ),
        Row::new(
            "decoded_output_bytes",
            |l, v| l.decoded_output_bytes = v,
            Figure::Known(48),
            options(format),
            one(),
        ),
        Row::new(
            "skipped_block_bytes",
            |l, v| l.skipped_block_bytes = v,
            Figure::Quoted,
            options(format),
            three(SampleFormat::U16),
        )
        .read(Read::Last),
    ]
}

#[cfg(feature = "fits")]
#[test]
fn every_fits_cap_is_true_in_both_directions() {
    use astroframe::{FitsLayout, Keyword};
    let mut rows = both(Format::Fits);
    // One staging row: a row of one plane at the stored width, 4 × 2 bytes.
    rows.push(Row::new(
        "materialized_bytes",
        |l, v| l.materialized_bytes = v,
        Figure::Known(8),
        options(Format::Fits),
        Document::from(spec(4, 3, 2, SampleFormat::U16)),
    ));
    let mut long = spec(4, 3, 1, SampleFormat::U16);
    for i in 0..40 {
        long.keywords_mut()
            .push(Keyword::literal(&format!("KEY{i}"), "1"));
    }
    rows.push(Row::new(
        "fits_header_cards",
        |l, v| l.fits_header_cards = v as u32,
        Figure::Quoted,
        options(Format::Fits),
        Document::from(long.clone()),
    ));
    // Forty keywords and the structural cards pass one 2880-byte block.
    rows.push(Row::new(
        "fits_header_bytes",
        |l, v| l.fits_header_bytes = v,
        Figure::Known(5760),
        options(Format::Fits),
        Document::from(long),
    ));
    // The named fixture: a data-less primary is one HDU an advance steps over.
    rows.push(Row::new(
        "hdus_per_advance",
        |l, v| l.hdus_per_advance = v as u32,
        Figure::Known(1),
        options(Format::Fits).with_fits_layout(FitsLayout::Extensions),
        Document::from(spec(4, 3, 1, SampleFormat::U16)),
    ));
    let mut chained = spec(4, 3, 1, SampleFormat::U16);
    chained
        .keywords_mut()
        .push(Keyword::string("LONGSTR", &"abcdefghij".repeat(12)));
    rows.push(Row::new(
        "keyword_value_bytes",
        |l, v| l.keyword_value_bytes = v,
        Figure::Quoted,
        options(Format::Fits),
        Document::from(chained),
    ));
    for row in &rows {
        row.grade();
    }
    // A primary that holds the image is stepped over by no advance: neither a note nor a
    // refusal at a cap of 0.
    let primary = Row::new(
        "hdus_per_advance",
        |l, v| l.hdus_per_advance = v as u32,
        Figure::Known(1),
        options(Format::Fits).with_fits_layout(FitsLayout::PrimaryImage),
        Document::from(spec(4, 3, 1, SampleFormat::U16)),
    );
    let at_zero = primary.options.clone().with_limits(primary.limits(0));
    assert!(primary.notes(&at_zero.plan(&primary.document)).is_empty());
    let bytes = primary.written(&at_zero, "a primary image");
    primary
        .reread(&bytes, primary.limits(0))
        .expect("no HDU stepped over");
}

#[cfg(feature = "xisf")]
#[test]
fn every_xisf_cap_is_true_in_both_directions() {
    use astroframe::{
        BlockBytes, BlockDimensions, BlockLocation, ByteOrder, Codec, ColorSpace, Compression,
        ImageType, Keyword, Orientation, PixelStorage, Property, PropertyType, SampleRange,
        Subblocks,
    };
    let block = |n: usize| {
        let bytes: Vec<u8> = (0..n as u8).collect();
        BlockBytes::new(
            bytes,
            BlockDimensions::Vector { length: n as u64 },
            ByteOrder::Little,
        )
    };
    let xisf = || options(Format::Xisf);
    let zlib = || xisf().with_compression(Compression::new(Codec::Zlib));
    let mut rows = both(Format::Xisf);
    rows[3].bounded = Some(zlib());
    // A shuffled block is held whole by the own reader: the image's 48 sample bytes.
    rows.push(Row::new(
        "materialized_bytes",
        |l, v| l.materialized_bytes = v,
        Figure::Known(48),
        xisf().with_compression(Compression::new(Codec::Zlib).with_shuffle(true)),
        Document::from(spec(4, 3, 2, SampleFormat::U16)),
    ));
    // Keywords carry the header: the data's doing.
    let mut keyed = spec(4, 3, 1, SampleFormat::U16);
    for i in 0..50 {
        keyed
            .keywords_mut()
            .push(Keyword::literal(&format!("KEY{i}"), "1").with_comment("a comment"));
    }
    // A widest value: one `"` is six bytes once escaped.
    keyed
        .keywords_mut()
        .push(Keyword::literal("QUOTED", "2").with_comment(&format!("\"{}\"", "q".repeat(60))));
    for (cap, set) in [
        (
            "xml_header_bytes",
            (|l, v| l.xml_header_bytes = v) as fn(&mut Limits, u64),
        ),
        ("xml_elements", |l, v| l.xml_elements = v),
        ("attribute_value_bytes", |l, v| l.attribute_value_bytes = v),
    ] {
        let document = Document::from(keyed.clone());
        rows.push(match cap {
            // The plan measures the closed bound `F + 20n` whatever the layout, so even an
            // uncompressed unit's bound passes its length by the digits its positions do not
            // use: just over is graded under the length the unit declares, at the cap at the
            // bound.
            "xml_header_bytes" => {
                Row::new(cap, set, Figure::Declared, xisf(), document).bounded(zlib())
            }
            _ => Row::new(cap, set, Figure::Quoted, xisf(), document),
        });
    }
    // The emitter's depth, a constant: the root, `Image`, `Property`, and the `Data` child of
    // an embedded property block, which reaches it.
    let mut embedded = spec(4, 3, 1, SampleFormat::U16);
    embedded.properties_mut().push(Property::block(
        "P:Embedded",
        PropertyType::UI8Vector,
        block(40),
    ));
    rows.push(Row::new(
        "xml_depth",
        |l, v| l.xml_depth = v as u32,
        Figure::Known(4),
        xisf().with_location(BlockLocation::EmbeddedBase64),
        Document::from(embedded),
    ));
    // The widest element, a constant: an `Image` with every attribute, its block's four
    // among them, which only a unit with a digest states.
    if cfg!(feature = "checksum") {
        let mut every = spec(16, 8, 3, SampleFormat::U16);
        every.bounds = SampleRange::new(0.0, 1000.0);
        every.color_space = Some(ColorSpace::Rgb);
        every.pixel_storage = Some(PixelStorage::Normal);
        every.image_type = Some(ImageType::Flat);
        every.offset = Some(2.0);
        every.orientation = Some(Orientation::Rotate90Flip);
        every.id = Some("frame".into());
        every.uuid = Some("0f8fad5b-d9cb-469f-a165-70867728950e".into());
        // Zeros, so that every subblock shrinks and the block states its coding.
        let split = Compression::new(Codec::Zlib).with_subblocks(Subblocks::Bytes(256));
        let mut row = Row::new(
            "attributes_per_element",
            |l, v| l.attributes_per_element = v as u32,
            Figure::Known(15),
            xisf()
                .with_byte_order(ByteOrder::Big)
                .with_compression(split)
                .with_checksum(astroframe::Checksum::Sha1),
            Document::from(every),
        );
        row.samples = vec![Native::U16(vec![0; 16 * 8 * 3])];
        rows.push(row);
    }
    // 17 MiB of `UInt8` under `Auto`, cut in several subblocks: the data's doing.
    rows.push(Row::new(
        "subblock_count",
        |l, v| l.subblock_count = v as u32,
        Figure::Quoted,
        xisf().with_compression(Compression::new(Codec::Lz4)),
        Document::from(spec(4352, 4096, 1, SampleFormat::U8)),
    ));
    // The pair with no multiple: the floor alone is the cap, and the block stores its 24 bytes.
    rows.push(
        Row::new(
            "stored_block_multiple",
            |l, v| {
                l.stored_block_multiple = 0;
                l.stored_block_floor_bytes = v;
            },
            Figure::Known(24),
            xisf(),
            Document::from(spec(4, 3, 1, SampleFormat::U16)),
        )
        .bounded(zlib()),
    );
    let mut blocks = spec(4, 3, 1, SampleFormat::U16);
    blocks.properties_mut().extend([
        Property::block("P:A", PropertyType::UI8Vector, block(8)),
        Property::block("P:B", PropertyType::UI8Vector, block(4)),
    ]);
    rows.push(Row::new(
        "property_block_bytes",
        |l, v| l.property_block_bytes = v,
        Figure::Known(8),
        xisf(),
        Document::from(blocks.clone()),
    ));
    rows.push(Row::new(
        "property_blocks_total_bytes",
        |l, v| l.property_blocks_total_bytes = v,
        Figure::Known(12),
        xisf(),
        Document::from(blocks),
    ));
    for row in &rows {
        row.grade();
    }
}

/// An excess a setting the caller named causes is `Refused`, `ReaderLimits`, class
/// `LimitExceeded`, under the same lowered limits: an embedded location, or an inline threshold,
/// whose header bound passes `xml_header_bytes`, and a stated `Subblocks::Bytes(n)` that gives
/// an image more subblocks than `subblock_count`. The same output under the default setting is
/// a `Note` at most.
#[cfg(feature = "xisf")]
#[test]
fn an_excess_a_setting_causes_is_refused_not_noted() {
    use astroframe::{
        BlockBytes, BlockDimensions, BlockLocation, ByteOrder, Codec, Compression, Property,
        PropertyType, Subblocks, Subject,
    };
    let refused = |options: &WriteOptions, document: &Document, setting: &str| {
        let plan = options.plan(document);
        let on: Vec<_> = plan
            .report()
            .findings()
            .iter()
            .filter(|f| f.subject() == Subject::Setting(setting))
            .map(|f| (f.effect(), f.cause()))
            .collect();
        assert_eq!(
            on,
            [(Effect::Refused, Some(Cause::ReaderLimits))],
            "{}",
            plan.report()
        );
        let error = plan
            .sequential(Vec::new())
            .expect_err("a refused plan opens");
        assert_eq!(common::kind(&error), "LimitExceeded", "{setting}");
    };
    let header = |bytes: u64| {
        let mut limits = Limits::default();
        limits.xml_header_bytes = bytes;
        limits
    };
    // 4 KiB of samples, about 5.5 KB of Base64.
    let image = Document::from(spec(64, 32, 1, SampleFormat::U16));
    let tight = options(Format::Xisf).with_limits(header(4096));
    refused(
        &tight.clone().with_location(BlockLocation::EmbeddedBase64),
        &image,
        "location",
    );
    assert!(!tight.plan(&image).is_refused());
    let mut spec = spec(4, 3, 1, SampleFormat::U16);
    spec.properties_mut().push(Property::block(
        "P:Inline",
        PropertyType::UI8Vector,
        BlockBytes::new(
            vec![7; 6000],
            BlockDimensions::Vector { length: 6000 },
            ByteOrder::Little,
        ),
    ));
    let inline = Document::from(spec);
    refused(
        &tight.clone().with_max_inline_block_bytes(6000),
        &inline,
        "max_inline_block_bytes",
    );
    assert!(!tight.plan(&inline).is_refused());
    let mut counted = Limits::default();
    counted.subblock_count = 2;
    let split = Compression::new(Codec::Lz4).with_subblocks(Subblocks::Bytes(1024));
    let stated = options(Format::Xisf)
        .with_limits(counted)
        .with_compression(split);
    refused(&stated, &image, "compression");
    let auto = stated.with_compression(Compression::new(Codec::Lz4));
    assert!(!auto.plan(&image).is_refused());
}

/// The window a zstd frame declares (RFC 8878 §3.1.1.1): its `Window_Descriptor`, an exponent
/// and a mantissa in eighths. A frame of a block larger than its window is never one segment,
/// so the descriptor is there.
#[cfg(feature = "libzstd")]
fn declared_window(frame: &[u8]) -> u64 {
    assert_eq!(frame[..4], [0x28, 0xB5, 0x2F, 0xFD], "a zstd frame");
    let descriptor = frame[4];
    assert_eq!(
        descriptor & 0x20,
        0,
        "a single-segment frame states no window"
    );
    let window = frame[5];
    let base = 1u64 << (10 + (window >> 3));
    base + base / 8 * u64::from(window & 7)
}

/// The first attached block of `bytes`, as its `location` states it.
#[cfg(feature = "libzstd")]
fn first_block(bytes: &[u8]) -> &[u8] {
    let length = u32::from_le_bytes(bytes[8..12].try_into().expect("a length")) as usize;
    let header = std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8");
    let at = header
        .find("location=\"attachment:")
        .expect("an attached block");
    let rest = &header[at + "location=\"attachment:".len()..];
    let mut parts = rest[..rest.find('"').expect("a quote")].split(':');
    let mut next = || {
        parts
            .next()
            .expect("a part")
            .parse::<usize>()
            .expect("a number")
    };
    let (position, size) = (next(), next());
    &bytes[position..position + size]
}

/// Criterion *No zstd frame declares a window above the reader's cap*, and the
/// `zstd_window_bytes` row of criterion 47. Each admitted level's edge, 1, 2, 3, 9, 17 and 19,
/// on one unsplit 9 MiB block, more than any window: the window its frame declares is the
/// plan's table for that level, never above the default 8 MiB cap, and the plan's note is true
/// both ways, a reader one byte under the window refusing the unit and one at it reading it.
#[cfg(feature = "libzstd")]
#[test]
fn no_zstd_frame_declares_a_window_above_the_readers_cap() {
    use astroframe::{Codec, Compression, Subblocks};
    let cap = Limits::default().zstd_window_bytes;
    assert_eq!(cap, 8 << 20);
    // The plan's window table, as the levels' edges state it.
    for (level, window) in [
        (1, 1u64 << 19),
        (2, 1 << 20),
        (3, 1 << 21),
        (9, 1 << 22),
        (17, 1 << 23),
        (19, 1 << 23),
    ] {
        let compression = Compression::new(Codec::Zstd)
            .with_level(level)
            .with_subblocks(Subblocks::Whole);
        let row = Row::new(
            "zstd_window_bytes",
            |l, v| l.zstd_window_bytes = v,
            Figure::Known(window),
            options(Format::Xisf).with_compression(compression),
            Document::from(spec(2304, 2048, 1, SampleFormat::U16)),
        );
        let bytes = row.written(&row.options, &format!("zstd level {level}"));
        let block = first_block(&bytes);
        assert!(block.len() < 9 << 20, "level {level}: the block is coded");
        let declared = declared_window(block);
        assert_eq!(declared, window, "level {level}: the frame and the table");
        assert!(
            declared <= cap,
            "level {level}: {declared} past the default cap"
        );
        row.grade();
    }
}
