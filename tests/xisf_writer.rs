//! The writer on an XISF target, graded without a reader except where a test says so: the
//! unit's layout asserted on its bytes (§9.2, §10, §11) by a scanner written here from the
//! specification, one whole file as a literal, the header-length fixed point across each power
//! of ten, the two sink kinds, a failing sink at every write site, supply against the bytes,
//! and the configurations whose header this version cannot write at open.
//!
//! What each element states is graded in `tests/xisf_write_decisions.rs`, and the header's
//! well-formedness by an independent parser in `tests/write_xml_independent.rs`.

#![cfg(all(feature = "write", feature = "xisf"))]

mod common;

use std::io::{Cursor, Seek, SeekFrom, Write};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use astroframe::{
    BlockBytes, BlockDimensions, BlockLocation, ByteOrder, Codec, Compression, Document, FeedOrder,
    Format, ImageSpec, Keyword, PixelStorage, Property, PropertyType, SampleFormat, SampleSlice,
    WriteOptions, Writer,
};
use common::kind;
use common::sinks::{Call, Failing, Recording, Stalled};

const POISONED: &str = "invalid request: this writer failed earlier and cannot continue";

fn time() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

/// XISF under a stated creation time, so that two writes are the same bytes.
fn xisf() -> WriteOptions {
    WriteOptions::new(Format::Xisf).with_creation_time(time())
}

fn u16_spec(width: u32, height: u32, channels: u32) -> ImageSpec {
    ImageSpec::new(width, height, channels, SampleFormat::U16).expect("sizes")
}

/// The 5 × 3 image of the test matrix.
fn small() -> Document {
    Document::from(u16_spec(5, 3, 1))
}

fn ramp(n: usize) -> Vec<u16> {
    (0..n).map(|i| (i * 7 + 3) as u16).collect()
}

/// The unit `document` writes, its header graded by `roxmltree`.
fn write(options: &WriteOptions, document: &Document, images: &[SampleSlice<'_>]) -> Vec<u8> {
    let plan = options.plan(document);
    assert!(!plan.is_refused(), "{}", plan.report());
    let planned = plan.document().clone();
    let mut writer = plan.sequential(Vec::new()).expect("opens");
    for samples in images {
        writer.write_image(*samples).expect("writes");
    }
    let bytes = writer.finish().expect("finishes").0;
    common::xml::assert_xisf_header_parses(&bytes, &planned, "a unit of this suite");
    bytes
}

// ------------------------------------------------------------------ a scanner of the unit

/// An XISF unit as its bytes state it, read from §9.2 and §10.3 alone.
struct Unit<'a> {
    bytes: &'a [u8],
    /// The XML header, after the 16 bytes of the preamble.
    header: &'a str,
    /// Each `attachment:position:size`, in the order the header states them.
    blocks: Vec<(u64, u64)>,
}

/// The unit in `bytes`, its preamble checked (§9.2): the signature, the header length as a
/// little-endian `u32`, four zero bytes.
fn unit(bytes: &[u8]) -> Unit<'_> {
    assert_eq!(&bytes[..8], b"XISF0100", "the signature");
    let length = u32::from_le_bytes(bytes[8..12].try_into().expect("four bytes")) as usize;
    assert_eq!(bytes[12..16], [0; 4], "the reserved bytes");
    let header = std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8");
    let blocks = locations(header);
    Unit {
        bytes,
        header,
        blocks,
    }
}

/// Every `location="attachment:position:size"`, each number checked as §8.3.1 plain decimal:
/// digits only, no sign, no blank, no leading zero.
fn locations(header: &str) -> Vec<(u64, u64)> {
    let plain = |text: &str| {
        assert!(
            !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()),
            "{text:?} is not plain decimal"
        );
        assert!(
            text == "0" || !text.starts_with('0'),
            "{text:?} leads with 0"
        );
        text.parse::<u64>().expect("a u64")
    };
    header
        .split("location=\"")
        .skip(1)
        .map(|rest| {
            let value = &rest[..rest.find('"').expect("a closing quote")];
            let fields = value.strip_prefix("attachment:").expect("an attachment");
            let (position, size) = fields.split_once(':').expect("position:size");
            (plain(position), plain(size))
        })
        .collect()
}

impl Unit<'_> {
    /// The layout the header states is the layout of the bytes: every block at or after the
    /// header's end, in order and without overlap, every gap byte zero, and the unit ending
    /// where the last block ends.
    fn assert_laid_out(&self, what: &str) {
        let mut end = 16 + self.header.len() as u64;
        for &(position, size) in &self.blocks {
            assert!(
                position >= end,
                "{what}: a block at {position}, before {end}"
            );
            let gap = &self.bytes[end as usize..position as usize];
            assert!(
                gap.iter().all(|&b| b == 0),
                "{what}: a gap byte is not zero"
            );
            end = position + size;
        }
        assert_eq!(self.bytes.len() as u64, end, "{what}: the unit's end");
    }

    /// The stored bytes of block `i`.
    fn block(&self, i: usize) -> &[u8] {
        let (position, size) = self.blocks[i];
        &self.bytes[position as usize..(position + size) as usize]
    }
}

fn le(samples: &[u16]) -> Vec<u8> {
    samples.iter().flat_map(|v| v.to_le_bytes()).collect()
}

// ------------------------------------------------------------------ the bytes

/// § Acceptance criteria → XISF structure, asserted on bytes, for the rows a header written at
/// open states: the preamble, the prolog, the root and its one `Metadata` first, the
/// attachments in plain decimal and in document order, zero gaps, the samples little-endian
/// and `byteOrder` absent, `FITSKeyword` under `Image` alone, no `Reference`, and a `String`
/// property as character data.
#[test]
fn the_unit_is_laid_out_as_its_header_states() {
    let mut first = u16_spec(5, 3, 2);
    first
        .keywords_mut()
        .push(Keyword::string("OBJECT", "M 31").with_comment("target"));
    first.properties_mut().push(Property::new(
        "Observation:Object:Name",
        PropertyType::String,
        " M 31 ",
    ));
    let second = ImageSpec::new(4, 1, 1, SampleFormat::U8).expect("sizes");
    let mut document = Document::from(first);
    document.push(second);
    document
        .keywords_mut()
        .push(Keyword::commentary("HISTORY", "shared"));
    document
        .properties_mut()
        .push(Property::new("XISF:Title", PropertyType::String, "two"));
    let samples = ramp(30);
    let bytes = write(
        &xisf(),
        &document,
        &[SampleSlice::U16(&samples), SampleSlice::U8(&[1, 2, 3, 4])],
    );
    let unit = unit(&bytes);
    let declaration = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
    assert!(unit.header.starts_with(declaration), "no byte-order mark");
    let root = "<xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\" \
                xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
                xsi:schemaLocation=\"http://www.pixinsight.com/xisf \
                http://pixinsight.com/xisf/xisf-1.0.xsd\">";
    let body = &unit.header[declaration.len()..];
    assert!(body.starts_with(root), "{body}");
    assert!(body.ends_with("</xisf>"));
    assert!(!body.contains("DOCTYPE") && !body.contains("<!") && !body.contains("<?"));
    // One `Metadata`, the root's first child, carrying the two properties §11.4.1 requires.
    let children = &body[root.len()..];
    assert!(children.starts_with("<Metadata>"), "{children}");
    assert_eq!(unit.header.matches("<Metadata").count(), 1);
    let metadata = &children[..children.find("</Metadata>").expect("closed")];
    assert!(metadata.contains("<Property id=\"XISF:CreationTime\" type=\"TimePoint\""));
    assert!(metadata.contains("<Property id=\"XISF:CreatorApplication\" type=\"String\">"));
    assert!(
        !metadata.contains("FITSKeyword"),
        "no keyword under Metadata"
    );
    // The white space: one line feed after the declaration and one between root children.
    assert_eq!(unit.header.matches('\n').count(), 3, "{}", unit.header);
    assert!(!unit.header.contains("\n\n") && !unit.header.contains("\n "));
    // Every keyword under an `Image`, the document's after the image's own, and no `Reference`.
    let images: Vec<&str> = children.split("<Image ").skip(1).collect();
    assert_eq!(images.len(), 2);
    for image in &images {
        assert!(image.contains("<FITSKeyword name=\"HISTORY\" value=\"\" comment=\"shared\"/>"));
    }
    assert!(images[0].contains(
        "<FITSKeyword name=\"OBJECT\" value=\"'M 31'\" comment=\"target\"/>\
         <FITSKeyword name=\"HISTORY\""
    ));
    assert_eq!(unit.header.matches("<FITSKeyword").count(), 3);
    assert!(!unit.header.contains("Reference") && !unit.header.contains("uid="));
    // A `String` property: character data, no `value` attribute, the caller's blanks only.
    assert!(
        unit.header
            .contains("<Property id=\"Observation:Object:Name\" type=\"String\"> M 31 </Property>")
    );
    assert!(
        unit.header
            .contains("<Property id=\"XISF:Title\" type=\"String\">two</Property>")
    );
    assert!(!unit.header.contains("type=\"String\" value="));
    // The attachments, in document order, then the bytes they name.
    assert_eq!(unit.blocks.len(), 2);
    assert_eq!(unit.blocks[0].1, 60);
    assert_eq!(unit.blocks[1].1, 4);
    unit.assert_laid_out("two images");
    assert_eq!(unit.block(0), le(&samples));
    assert_eq!(unit.block(1), [1, 2, 3, 4]);
    assert!(!unit.header.contains("byteOrder"), "{}", unit.header);
}

/// § Acceptance criteria → One whole file per format is written out as a literal: a 2 × 2
/// `UInt16` image with a string keyword, a commentary keyword and a property. The text has one
/// spliced token, the crate's version; the header length and the block position are computed
/// from the spliced text, so a version bump moves no literal. Layout is pinned nowhere else.
#[test]
fn one_whole_file_is_written_out_as_a_literal() {
    let mut spec = u16_spec(2, 2, 1);
    spec.keywords_mut()
        .push(Keyword::string("OBJECT", "M31").with_comment("target"));
    spec.keywords_mut()
        .push(Keyword::commentary("HISTORY", "calibrated"));
    spec.properties_mut().push(Property::new(
        "Observation:Object:Name",
        PropertyType::String,
        "Andromeda",
    ));
    let bytes = write(
        &xisf(),
        &Document::from(spec),
        &[SampleSlice::U16(&[1, 2, 0x0304, 0xFFFE])],
    );
    let text = |position: u64| {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\" \
             xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
             xsi:schemaLocation=\"http://www.pixinsight.com/xisf \
             http://pixinsight.com/xisf/xisf-1.0.xsd\">\
             <Metadata>\
             <Property id=\"XISF:CreationTime\" type=\"TimePoint\" value=\"2023-11-14T22:13:20Z\"/>\
             <Property id=\"XISF:CreatorApplication\" type=\"String\">astroframe {v}</Property>\
             <Property id=\"XISF:CreatorModule\" type=\"String\">astroframe {v}</Property>\
             </Metadata>\n\
             <Image geometry=\"2:2:1\" sampleFormat=\"UInt16\" location=\"attachment:{position}:8\">\
             <FITSKeyword name=\"OBJECT\" value=\"'M31'\" comment=\"target\"/>\
             <FITSKeyword name=\"HISTORY\" value=\"\" comment=\"calibrated\"/>\
             <Property id=\"Observation:Object:Name\" type=\"String\">Andromeda</Property>\
             </Image></xisf>",
            v = env!("CARGO_PKG_VERSION"),
        )
    };
    // The block follows the header directly: its position is 16 and the header's length,
    // which holds the position's own digits.
    let position = (1..=20)
        .map(|digits| 16 + text(10u64.pow(digits - 1)).len() as u64)
        .find(|&p| 16 + text(p).len() as u64 == p)
        .expect("a fixed point");
    let header = text(position);
    let mut want = b"XISF0100".to_vec();
    want.extend_from_slice(&(header.len() as u32).to_le_bytes());
    want.extend_from_slice(&[0; 4]);
    want.extend_from_slice(header.as_bytes());
    want.extend_from_slice(&[1, 0, 2, 0, 4, 3, 0xFE, 0xFF]);
    assert_eq!(
        String::from_utf8_lossy(&bytes),
        String::from_utf8_lossy(&want)
    );
    assert_eq!(bytes, want);
}

/// § Acceptance criteria → The header-length fixed point converges at every digit boundary,
/// for a header written at open: a comment grows byte by byte across each power of ten of the
/// header's length from 10^3 to 10^6. At every length the positions the header states are
/// where the blocks are and every gap byte is zero.
#[test]
fn the_header_length_fixed_point_converges_at_every_digit_boundary() {
    let mut document = small();
    document.push(u16_spec(2, 1, 1));
    let base = {
        let mut spec = document.images()[0].clone();
        spec.keywords_mut()
            .push(Keyword::literal("K", "1").with_comment(""));
        let mut probe = document.clone();
        probe.images_mut()[0] = spec;
        let bytes = write(
            &xisf(),
            &probe,
            &[SampleSlice::U16(&ramp(15)), SampleSlice::U16(&[7, 9])],
        );
        unit(&bytes).header.len()
    };
    let samples = ramp(15);
    for power in [1_000usize, 10_000, 100_000, 1_000_000] {
        // The first block's position on each side of `power`; the fixed point may skip
        // `power` itself, since a position of one more digit lengthens the header past it.
        let (mut below, mut above) = (false, false);
        // The header's end, `16 + U`, crosses `power` inside this window, and so does `U`.
        for header in power - 40..power + 24 {
            let comment = "c".repeat(header - base);
            let mut probe = document.clone();
            probe.images_mut()[0]
                .keywords_mut()
                .push(Keyword::literal("K", "1").with_comment(&comment));
            let bytes = write(
                &xisf(),
                &probe,
                &[SampleSlice::U16(&samples), SampleSlice::U16(&[7, 9])],
            );
            let unit = unit(&bytes);
            let what = format!("a header of about {header} bytes");
            unit.assert_laid_out(&what);
            assert_eq!(unit.blocks[0].0, 16 + unit.header.len() as u64, "{what}");
            assert_eq!(unit.block(0), le(&samples), "{what}");
            assert_eq!(unit.block(1), le(&[7, 9]), "{what}");
            below |= unit.blocks[0].0 < power as u64;
            above |= unit.blocks[0].0 >= power as u64;
        }
        assert!(below && above, "the first block crosses {power}");
    }
}

// ------------------------------------------------------------------ the two sink kinds

/// The header is whole in the sink when the opener returns, every block's position resolved,
/// the pixel blocks stream after it, and `finish` writes nothing but its flush. A seekable
/// sink gets the same bytes and no seek but `stream_position`'s.
#[test]
fn the_header_is_final_at_open_and_finish_writes_nothing() {
    let mut document = Document::from(u16_spec(300, 200, 3));
    let mut float = ImageSpec::new(7, 5, 1, SampleFormat::F64).expect("sizes");
    float.bounds = astroframe::SampleRange::new(-3.0, 6.0);
    document.push(float);
    let first = ramp(180_000);
    let second: Vec<f64> = (0..35).map(|i| f64::from(i) * 0.25 - 3.0).collect();
    let mut files = Vec::new();
    for seekable in [false, true] {
        let (sink, log) = Recording::new();
        let plan = xisf().plan(&document);
        let mut writer = if seekable {
            plan.seekable(sink).expect("opens")
        } else {
            plan.sequential(sink).expect("opens")
        };
        assert_eq!(writer.is_seekable(), seekable);
        {
            let log = log.borrow();
            let header = 16 + u32::from_le_bytes(log.bytes[8..12].try_into().unwrap()) as usize;
            assert_eq!(
                log.bytes.len(),
                header,
                "the opener writes the header whole"
            );
            let stated = locations(std::str::from_utf8(&log.bytes[16..]).expect("UTF-8"));
            assert_eq!(stated.len(), 2);
            assert_eq!(stated[0].0, header as u64);
        }
        writer
            .write_image(SampleSlice::U16(&first))
            .expect("image 0");
        writer
            .write_image(SampleSlice::F64(&second))
            .expect("image 1");
        let calls = log.borrow().calls.len();
        let (_, report) = writer.finish().expect("finishes");
        assert_eq!(
            log.borrow().calls[calls..],
            [Call::Flush],
            "finish only flushes"
        );
        let seeks: Vec<_> = log
            .borrow()
            .calls
            .iter()
            .filter(|c| matches!(c, Call::Seek(_)))
            .cloned()
            .collect();
        let want = if seekable {
            vec![Call::Seek(SeekFrom::Current(0))]
        } else {
            vec![]
        };
        assert_eq!(seeks, want, "no seek over a gap or anywhere else");
        let bytes = log.borrow().bytes.clone();
        assert_eq!(report.bytes_written(), Some(bytes.len() as u64));
        unit(&bytes).assert_laid_out("two images");
        files.push(bytes);
    }
    assert_eq!(files[0], files[1]);
}

/// A unit begins where the sink stands when its writer is built, and every position it states
/// is measured from there: 1000 bytes before it are untouched and the unit after them is the
/// unit written alone, and bytes a seekable sink holds past its end are still there.
#[test]
fn a_sink_begins_where_its_writer_is_built() {
    let alone = write(&xisf(), &small(), &[SampleSlice::U16(&ramp(15))]);
    let before: Vec<u8> = (0..1000).map(|i| (i % 251) as u8).collect();
    let mut sink = before.clone();
    let mut writer = xisf().plan(&small()).sequential(&mut sink).expect("opens");
    writer
        .write_image(SampleSlice::U16(&ramp(15)))
        .expect("writes");
    let (_, report) = writer.finish().expect("finishes");
    assert_eq!(sink[..1000], before[..]);
    assert_eq!(sink[1000..], alone[..]);
    assert_eq!(report.bytes_written(), Some(alone.len() as u64));
    let mut held = before.clone();
    held.extend_from_slice(&vec![0xA5u8; alone.len() + 777]);
    let mut cursor = Cursor::new(held);
    cursor.seek(SeekFrom::Start(1000)).expect("seeks");
    let mut writer = xisf().plan(&small()).seekable(&mut cursor).expect("opens");
    writer
        .write_image(SampleSlice::U16(&ramp(15)))
        .expect("writes");
    writer.finish().expect("finishes");
    let bytes = cursor.into_inner();
    assert_eq!(bytes.len(), 1000 + alone.len() + 777, "truncated");
    assert_eq!(bytes[..1000], before[..]);
    assert_eq!(bytes[1000..1000 + alone.len()], alone[..]);
    assert!(bytes[1000 + alone.len()..].iter().all(|&b| b == 0xA5));
    #[cfg(feature = "read")]
    {
        let mut source = Cursor::new(&sink);
        source.seek(SeekFrom::Start(1000)).expect("seeks");
        let mut reader = astroframe::Reader::seekable(source).expect("reads at the offset");
        assert!(reader.next_image().expect("an image"));
        let samples = reader.read_samples().expect("samples");
        common::roundtrip::assert_same_samples(
            &samples,
            astroframe::Samples::U16(ramp(15)),
            "at 1000",
        );
    }
}

/// The XISF configurations whose header this version cannot write at open are `Unsupported`
/// from every opener before the sink is touched, and the same document without the setting
/// writes.
#[test]
fn a_configuration_this_version_does_not_write_is_unsupported() {
    let mut block = small();
    let bytes = BlockBytes::new(
        vec![1, 2, 3],
        BlockDimensions::Unspecified,
        ByteOrder::Little,
    );
    block.images_mut()[0]
        .properties_mut()
        .push(Property::new("Observation:Object:Name", PropertyType::String, "").with_bytes(bytes));
    let mut normal = u16_spec(5, 3, 3);
    normal.pixel_storage = Some(PixelStorage::Normal);
    let cases = [
        (
            xisf().with_compression(Compression::new(Codec::Lz4)),
            small(),
        ),
        (xisf().with_location(BlockLocation::EmbeddedBase64), small()),
        (xisf().with_block_alignment(4096), small()),
        (xisf().with_byte_order(ByteOrder::Big), small()),
        (xisf(), Document::from(normal)),
        (xisf(), block),
    ];
    for (options, document) in cases {
        let what = format!("{options:?}");
        let plan = options.plan(&document);
        assert!(!plan.is_refused(), "{what}: {}", plan.report());
        let (sink, log) = Recording::new();
        let error = plan.sequential(sink).expect_err(&what);
        assert_eq!(kind(&error), "Unsupported", "{what}: {error}");
        assert!(error.decline_class().is_some(), "{what}");
        let (sink, log2) = Recording::new();
        let error = options.plan(&document).seekable(sink).expect_err(&what);
        assert_eq!(kind(&error), "Unsupported", "{what}: {error}");
        assert!(
            log.borrow().calls.is_empty() && log2.borrow().calls.is_empty(),
            "{what}"
        );
    }
    // A big-endian unit of one-byte samples states no byte order, and writes.
    let bytes = write(
        &xisf().with_byte_order(ByteOrder::Big),
        &Document::from(ImageSpec::new(2, 1, 1, SampleFormat::U8).expect("sizes")),
        &[SampleSlice::U8(&[1, 2])],
    );
    assert!(!unit(&bytes).header.contains("byteOrder"));
    // An alignment of one aligns nothing.
    write(
        &xisf().with_block_alignment(1),
        &small(),
        &[SampleSlice::U16(&ramp(15))],
    );
}

// ------------------------------------------------------------------ a failing sink

/// A sink that fails after `n` bytes, for every `n` short of the whole write of the 5 × 3
/// image, on each sink kind and each supply: every run ends in `Io` from some call, and every
/// later call fails.
#[test]
fn a_failing_sink_is_io_at_every_write_site() {
    let samples = ramp(15);
    let total = write(&xisf(), &small(), &[SampleSlice::U16(&samples)]).len();
    for n in 0..total {
        for seekable in [false, true] {
            for runs in [false, true] {
                let what = format!("n = {n}, seekable = {seekable}, runs = {runs}");
                let plan = xisf().plan(&small());
                let opened = if seekable {
                    plan.seekable(Failing::after(n))
                } else {
                    plan.sequential(Failing::after(n))
                };
                let mut writer = match opened {
                    Ok(writer) => writer,
                    Err(error) => {
                        assert_eq!(kind(&error), "Io", "{what}: {error}");
                        continue;
                    }
                };
                let result = if runs {
                    (0..15)
                        .try_for_each(|i| writer.write_at(i, SampleSlice::U16(&samples[i..i + 1])))
                } else {
                    writer.write_image(SampleSlice::U16(&samples))
                };
                match result {
                    Err(error) => {
                        assert_eq!(kind(&error), "Io", "{what}: {error}");
                        for later in [
                            writer.write_image(SampleSlice::U16(&samples)),
                            writer.write_at(0, SampleSlice::U16(&samples[..1])),
                        ] {
                            assert_eq!(later.expect_err(&what).to_string(), POISONED, "{what}");
                        }
                        let error = writer.finish().expect_err(&what);
                        assert_eq!(error.to_string(), POISONED, "{what}");
                    }
                    Ok(()) => {
                        let error = writer.finish().expect_err(&what);
                        assert_eq!(kind(&error), "Io", "{what}: {error}");
                    }
                }
            }
        }
    }
    let (sink, _) = xisf()
        .write(Failing::after(total), &small(), SampleSlice::U16(&samples))
        .expect("the whole write fits");
    assert_eq!(sink.bytes.len(), total);
}

/// A sink whose `write` accepts nothing is `Io` at the opener.
#[test]
fn a_sink_that_accepts_nothing_is_io() {
    let error = xisf()
        .plan(&small())
        .sequential(Stalled)
        .expect_err("stalled");
    assert_eq!(kind(&error), "Io", "{error}");
}

/// After a fault the prefix is a complete header naming every block, then the blocks up to the
/// failure: the reader reports every header, decodes the image whose block is complete, and
/// reports the other as `Malformed` at the pixel call.
#[cfg(feature = "read")]
#[test]
fn a_prefix_after_a_fault_names_every_block() {
    let mut document = small();
    document.push(u16_spec(5, 3, 1));
    let whole = write(
        &xisf(),
        &document,
        &[SampleSlice::U16(&ramp(15)), SampleSlice::U16(&ramp(15))],
    );
    let cut = whole.len() - 10;
    let mut sink = Failing::after(cut);
    let mut writer = xisf().plan(&document).sequential(&mut sink).expect("opens");
    writer
        .write_image(SampleSlice::U16(&ramp(15)))
        .expect("image 0 is accepted");
    let error = writer
        .write_image(SampleSlice::U16(&ramp(15)))
        .expect_err("the sink fails");
    assert_eq!(kind(&error), "Io");
    assert_eq!(writer.finish().expect_err("poisoned").to_string(), POISONED);
    let prefix = &sink.bytes[..];
    assert_eq!(prefix, &whole[..cut]);
    let mut reader = astroframe::Reader::sequential(Cursor::new(prefix)).expect("the header reads");
    assert!(reader.next_image().expect("image 0"));
    let samples = reader.read_samples().expect("image 0 is complete");
    common::roundtrip::assert_same_samples(&samples, astroframe::Samples::U16(ramp(15)), "image 0");
    assert!(reader.next_image().expect("image 1 is named"));
    reader.current_header().expect("image 1's header");
    let error = reader.read_samples().expect_err("image 1 is cut short");
    assert_eq!(kind(&error), "Malformed", "{error}");
}

// ------------------------------------------------------------------ supply and feed order

/// Under a stated creation time, whole images and runs of one sample, one row, 7919 samples
/// and the rest give the same bytes, in both feed orders and on both sink kinds. The image is
/// larger than the run buffer.
#[test]
fn supply_does_not_change_bytes() {
    let (width, height, channels) = (300u32, 200u32, 3u32);
    let count = (width * height * channels) as usize;
    let samples = ramp(count);
    let reference = write(
        &xisf(),
        &Document::from(u16_spec(width, height, channels)),
        &[SampleSlice::U16(&samples)],
    );
    unit(&reference).assert_laid_out("the reference");
    for order in [FeedOrder::Planar, FeedOrder::RowInterleaved] {
        let document = Document::from(u16_spec(width, height, channels).with_feed_order(order));
        for run in [1usize, width as usize, 7919, count] {
            for seekable in [false, true] {
                let plan = xisf().plan(&document);
                let sink = Cursor::new(Vec::new());
                let mut writer = if seekable {
                    plan.seekable(sink).expect("opens")
                } else {
                    plan.sequential(sink).expect("opens")
                };
                feed(&mut writer, &samples, order, (width, height, channels), run);
                let bytes = writer.finish().expect("finishes").0.into_inner();
                assert!(
                    bytes == reference,
                    "{order:?}, runs of {run}, seekable = {seekable}: the bytes differ"
                );
            }
        }
        let bytes = write(&xisf(), &document, &[SampleSlice::U16(&samples)]);
        assert!(bytes == reference, "{order:?}, whole");
    }
}

/// In both feed orders, the chunks this crate's reader yields: for the unit written whole in
/// `Planar` storage, and for the same geometry in `Normal` storage, which it delivers a row of
/// each channel in turn.
#[cfg(feature = "read")]
#[test]
fn supply_in_the_readers_chunks_does_not_change_bytes() {
    let (width, height, channels) = (300u32, 200u32, 3u32);
    let samples = ramp((width * height * channels) as usize);
    let planar = write(
        &xisf(),
        &Document::from(u16_spec(width, height, channels)),
        &[SampleSlice::U16(&samples)],
    );
    let stored = vec![0u8; 300 * 200 * 3 * 2];
    let attrs =
        r#"geometry="300:200:3" sampleFormat="UInt16" colorSpace="RGB" pixelStorage="Normal""#;
    let normal = common::xisf::attached_image(attrs, stored);
    for (order, source) in [
        (FeedOrder::Planar, planar),
        (FeedOrder::RowInterleaved, normal),
    ] {
        let mut reader = astroframe::Reader::sequential(Cursor::new(source)).expect("reads");
        assert!(reader.next_image().expect("an image"));
        let mut chunks = reader.chunks();
        let mut ranges = Vec::new();
        while let Some(chunk) = chunks.next_chunk().expect("a chunk") {
            ranges.push(chunk.range());
        }
        assert!(
            ranges.len() > channels as usize,
            "{order:?}: {} chunks",
            ranges.len()
        );
        let document = Document::from(u16_spec(width, height, channels).with_feed_order(order));
        let reference = write(&xisf(), &document, &[SampleSlice::U16(&samples)]);
        let mut writer = xisf()
            .plan(&document)
            .sequential(Vec::new())
            .expect("opens");
        for range in ranges {
            writer
                .write_at(range.start, SampleSlice::U16(&samples[range]))
                .expect("the next chunk");
        }
        let bytes = writer.finish().expect("finishes").0;
        assert!(bytes == reference, "{order:?}: the bytes differ");
    }
}

/// The samples of a channel-planar `samples` in runs of at most `run`, in `order`.
fn feed<W: Write>(
    writer: &mut Writer<W>,
    samples: &[u16],
    order: FeedOrder,
    (width, height, channels): (u32, u32, u32),
    run: usize,
) {
    let (width, height, channels) = (width as usize, height as usize, channels as usize);
    let mut segments = Vec::new();
    match order {
        FeedOrder::RowInterleaved => {
            for row in 0..height {
                for channel in 0..channels {
                    let at = channel * width * height + row * width;
                    segments.push((at, at + width));
                }
            }
        }
        _ => segments.push((0, samples.len())),
    }
    for (from, to) in segments {
        let mut at = from;
        while at < to {
            let end = to.min(at + run);
            writer
                .write_at(at, SampleSlice::U16(&samples[at..end]))
                .expect("the next run");
            at = end;
        }
    }
    assert_eq!(writer.image_index(), None);
}
