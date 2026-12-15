//! The writer on an XISF target, graded without a reader except where a test says so: the
//! unit's layout asserted on its bytes (§9.2, §10, §11) by a scanner written here from the
//! specification, one whole file as a literal, the header-length fixed point across each power
//! of ten, the two sink kinds, a failing sink at every write site, supply against the bytes,
//! the held unit of compressed or checksummed blocks, each block decompressed by its codec's
//! crate and each digest recomputed here, and the configurations this version does not write.
//!
//! What each element states is graded in `tests/xisf_write_decisions.rs`, and the header's
//! well-formedness by an independent parser in `tests/write_xml_independent.rs`.

#![cfg(all(feature = "write", feature = "xisf"))]

mod common;

use std::io::{Cursor, Seek, SeekFrom, Write};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use astroframe::{
    BlockBytes, BlockDimensions, BlockLocation, ByteOrder, Checksum, Codec, Compression, Document,
    FeedOrder, Format, ImageSpec, Keyword, PixelStorage, Property, PropertyType, SampleFormat,
    SampleSlice, WriteOptions, Writer,
};
use common::kind;
use common::sinks::{Appending, Call, Failing, FailingCursor, Recording, Stalled};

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

/// The unit `document` writes on a seekable sink, its header graded by `roxmltree`.
fn write_seekable(
    options: &WriteOptions,
    document: &Document,
    images: &[SampleSlice<'_>],
) -> Vec<u8> {
    let plan = options.plan(document);
    assert!(!plan.is_refused(), "{}", plan.report());
    let planned = plan.document().clone();
    let mut writer = plan.seekable(Cursor::new(Vec::new())).expect("opens");
    for samples in images {
        writer.write_image(*samples).expect("writes");
    }
    let bytes = writer.finish().expect("finishes").0.into_inner();
    common::xml::assert_xisf_header_parses(&bytes, &planned, "a seekable unit of this suite");
    bytes
}

/// The options whose header states what the stored bytes decide, and so is written last: a
/// codec unsplit, shuffled, split into subblocks a run crosses, and a digest alone and beside a
/// codec, where the build computes one.
fn written_last() -> Vec<WriteOptions> {
    let mut cases = vec![
        xisf().with_compression(Compression::new(Codec::Zlib)),
        xisf().with_compression(Compression::new(Codec::Lz4).with_shuffle(true)),
        xisf().with_compression(
            Compression::new(Codec::Zlib).with_subblocks(astroframe::Subblocks::Bytes(500)),
        ),
    ];
    if cfg!(feature = "checksum") {
        cases.push(xisf().with_checksum(Checksum::Sha256));
        cases.push(
            xisf()
                .with_checksum(Checksum::Sha3_512)
                .with_compression(Compression::new(Codec::Lz4)),
        );
    }
    cases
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
/// digits only, no sign, no blank, no leading zero. An inline or embedded block is not one.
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
        .filter_map(|rest| {
            let value = &rest[..rest.find('"').expect("a closing quote")];
            let fields = value.strip_prefix("attachment:")?;
            let (position, size) = fields.split_once(':').expect("position:size");
            Some((plain(position), plain(size)))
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

/// The same criterion for a header written last into its reservation on a seekable sink, under
/// zlib, two images whose blocks shrink: the comment grows byte by byte across each power of ten
/// of the header's length from 10^3 to 10^6. At every length the first block begins where the
/// reservation ends, at the least fixed point of the layout over the header at its widest,
/// computed here from the sequential unit's header with each stored size replaced by the
/// uncompressed one, which the reservation takes; the header written into it is no longer than
/// it, and a longer one would be the failed `xisf-header-reservation` check; the positions the
/// header states are where the blocks are, the second where the first ends; every gap byte is
/// zero; and the blocks are the sequential unit's.
#[test]
fn the_header_length_fixed_point_converges_into_its_reservation() {
    let options = xisf().with_compression(Compression::new(Codec::Zlib));
    let mut document = small();
    document.push(u16_spec(10, 10, 1));
    let (first, second) = (vec![7u16; 15], vec![5u16; 100]);
    let uncompressed = [30u64, 200];
    let images = [SampleSlice::U16(&first), SampleSlice::U16(&second)];
    let digits = |n: u64| n.to_string().len() as u64;
    let with_comment = |comment: &str| {
        let mut probe = document.clone();
        probe.images_mut()[0]
            .keywords_mut()
            .push(Keyword::literal("K", "1").with_comment(comment));
        probe
    };
    let base = unit(&write(&options, &with_comment(""), &images))
        .header
        .len();
    for power in [1_000usize, 10_000, 100_000, 1_000_000] {
        let (mut below, mut above) = (false, false);
        for header in power - 40..power + 24 {
            let probe = with_comment(&"c".repeat(header - base));
            let what = format!("a header of about {header} bytes");
            let sequential = write(&options, &probe, &images);
            let exact = unit(&sequential);
            // `F` at its widest: the exact header less its positions' digits, each stored size
            // at the digits of the uncompressed one.
            let mut f = exact.header.len() as u64;
            for (&(position, size), &u) in exact.blocks.iter().zip(&uncompressed) {
                assert!(size < u, "{what}: the block shrank");
                f = f - digits(position) - digits(size) + digits(u);
            }
            let mut reserved = f + 2;
            let first_block = loop {
                let p1 = 16 + reserved;
                let next = f + digits(p1) + digits(p1 + uncompressed[0]);
                if next == reserved {
                    break p1;
                }
                reserved = next;
            };
            let bytes = write_seekable(&options, &probe, &images);
            let unit = unit(&bytes);
            unit.assert_laid_out(&what);
            assert_eq!(unit.blocks[0].0, first_block, "{what}: the reservation");
            assert!(16 + unit.header.len() as u64 <= first_block, "{what}");
            assert_eq!(
                unit.blocks[1].0,
                unit.blocks[0].0 + unit.blocks[0].1,
                "{what}: the second block where the first ends"
            );
            for i in 0..2 {
                assert_eq!(unit.block(i), exact.block(i), "{what}: block {i}");
            }
            below |= first_block < power as u64;
            above |= first_block >= power as u64;
        }
        assert!(below && above, "the first block crosses {power}");
    }
}

/// The same two fixed points under a block alignment of 100, whose positions cross a power of
/// ten only in steps of 100: a comment grows byte by byte across each power of ten of the
/// header's length from 10^4 to 10^5 (the aligned header's own 960 bytes put 10^3 out of
/// reach). For a header written at open, every block is at a multiple of 100 and the first is
/// the least one at or after the header's end; the second is where the first ends rounded up.
/// For a header written last into its reservation, the first block begins where the
/// reservation ends, at the least fixed point over the header at its widest with every
/// position rounded, computed here from the sequential unit's header with each stored size
/// replaced by the uncompressed one; the header fits it, the second block is the first's end
/// rounded up, and every gap byte is zero.
#[test]
fn the_aligned_header_length_fixed_point_converges_at_every_digit_boundary() {
    const A: u64 = 100;
    let round = |n: u64| n.next_multiple_of(A);
    let digits = |n: u64| n.to_string().len() as u64;
    let plain = xisf().with_block_alignment(A as u16);
    let options = plain
        .clone()
        .with_compression(Compression::new(Codec::Zlib));
    let mut document = small();
    document.push(u16_spec(10, 10, 1));
    let (first, second) = (vec![7u16; 15], vec![5u16; 100]);
    let uncompressed = [30u64, 200];
    let images = [SampleSlice::U16(&first), SampleSlice::U16(&second)];
    let with_comment = |comment: &str| {
        let mut probe = document.clone();
        probe.images_mut()[0]
            .keywords_mut()
            .push(Keyword::literal("K", "1").with_comment(comment));
        probe
    };
    let base = unit(&write(&options, &with_comment(""), &images))
        .header
        .len();
    for power in [10_000usize, 100_000] {
        let (mut below, mut above) = (false, false);
        for header in power - 120..power + 120 {
            let probe = with_comment(&"c".repeat(header - base));
            let what = format!("a header of about {header} bytes");
            // Written at open.
            let bytes = write(&plain, &probe, &images);
            let unit = unit(&bytes);
            unit.assert_laid_out(&what);
            assert!(unit.blocks.iter().all(|&(p, _)| p % A == 0), "{what}");
            let end = 16 + unit.header.len() as u64;
            assert_eq!(unit.blocks[0].0, round(end), "{what}: the first block");
            assert_eq!(
                unit.blocks[1].0,
                round(unit.blocks[0].0 + 30),
                "{what}: the second block"
            );
            // Written last, into a reservation.
            let sequential = write(&options, &probe, &images);
            let exact = self::unit(&sequential);
            let mut f = exact.header.len() as u64;
            for (&(position, size), &u) in exact.blocks.iter().zip(&uncompressed) {
                assert!(size < u, "{what}: the block shrank");
                f = f - digits(position) - digits(size) + digits(u);
            }
            let mut reserved = f + 2;
            let first_block = loop {
                let p1 = round(16 + reserved);
                let next = f + digits(p1) + digits(round(p1 + uncompressed[0]));
                if next == reserved {
                    break p1;
                }
                reserved = next;
            };
            let bytes = write_seekable(&options, &probe, &images);
            let unit = self::unit(&bytes);
            unit.assert_laid_out(&what);
            assert_eq!(unit.blocks[0].0, first_block, "{what}: the reservation");
            assert!(16 + unit.header.len() as u64 <= first_block, "{what}");
            assert_eq!(
                unit.blocks[1].0,
                round(unit.blocks[0].0 + unit.blocks[0].1),
                "{what}: the second block"
            );
            for i in 0..2 {
                assert_eq!(unit.block(i), exact.block(i), "{what}: block {i}");
            }
            below |= first_block < power as u64;
            above |= first_block >= power as u64;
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

/// A compressed or checksummed unit on a seekable sink writes its header last, into the
/// reservation the opener wrote, and holds no block. The opener writes the reservation alone,
/// zero bytes; each block streams as its samples arrive, the unit's first sixteen bytes still
/// zero; and `finish` seeks to where the sink stood when the writer was built, never to the
/// sink's own start, writes the signature and the header there in one write, seeks back by the
/// distance to the end of the unit, and flushes. The first block begins where the reservation
/// ends, the second where the first ends, which a shrunk first block puts short of the position
/// reserved for it, and every gap byte is zero.
#[test]
fn a_header_written_last_streams_its_blocks_after_its_reservation() {
    let mut document = Document::from(u16_spec(40, 30, 1));
    document.push(u16_spec(20, 10, 3));
    let first = vec![7u16; 1200];
    let second = ramp(600);
    let before: Vec<u8> = (0..1000).map(|i| (i % 251) as u8 | 1).collect();
    for options in written_last() {
        let what = format!("{options:?}");
        let compressed = options.compression.is_some();
        let (sink, log) = Recording::holding(before.clone(), 1000);
        let mut writer = options.plan(&document).seekable(sink).expect("opens");
        assert!(writer.is_seekable());
        let reservation = {
            let log = log.borrow();
            let reservation = log.bytes.len() - 1000;
            assert_eq!(
                log.calls,
                [Call::Seek(SeekFrom::Current(0)), Call::Write(reservation)],
                "{what}: the opener writes the reservation and nothing else"
            );
            assert!(log.bytes[1000..].iter().all(|&b| b == 0), "{what}: zeros");
            reservation
        };
        writer
            .write_image(SampleSlice::U16(&first))
            .expect("image 0");
        let streamed = log.borrow().bytes.len() - 1000;
        assert!(streamed > reservation, "{what}: image 0's block streams");
        for (k, run) in second.chunks(70).enumerate() {
            writer
                .write_at(k * 70, SampleSlice::U16(run))
                .expect("image 1");
        }
        assert_eq!(
            log.borrow().bytes[1000..1016],
            [0; 16],
            "{what}: no signature yet"
        );
        let calls = log.borrow().calls.len();
        let (_, report) = writer.finish().expect("finishes");
        let log = log.borrow();
        assert_eq!(
            log.bytes[..1000],
            before[..],
            "{what}: the bytes before the unit"
        );
        let bytes = &log.bytes[1000..];
        let unit = unit(bytes);
        let header = 16 + unit.header.len();
        assert_eq!(
            log.calls[calls..],
            [
                Call::Seek(SeekFrom::Start(1000)),
                Call::Write(header),
                Call::Seek(SeekFrom::Current((bytes.len() - header) as i64)),
                Call::Flush,
            ],
            "{what}: finish writes the header into the reservation"
        );
        unit.assert_laid_out(&what);
        let (p1, s1) = unit.blocks[0];
        assert_eq!(
            p1, reservation as u64,
            "{what}: the first block ends the reservation"
        );
        assert!(
            header as u64 <= p1,
            "{what}: the header fits its reservation"
        );
        assert_eq!(
            unit.blocks[1].0,
            p1 + s1,
            "{what}: the second where the first ends"
        );
        if compressed {
            assert!(s1 < 2400, "{what}: the first block shrank");
        }
        assert_eq!(report.bytes_written(), Some(bytes.len() as u64), "{what}");
        for (i, &(_, size)) in unit.blocks.iter().enumerate() {
            assert_eq!(report.images()[i].stored_bytes(), Some(size), "{what}");
        }
    }
}

/// The stored blocks of one plan are byte-identical on either sink kind, under each supply, for
/// every configuration whose header is written last; only the header and the slack after it
/// can differ. A unit of plain blocks is the same bytes on both.
#[test]
fn the_stored_blocks_are_the_same_on_either_sink() {
    let mut document = Document::from(u16_spec(40, 30, 1));
    document.push(u16_spec(20, 10, 3));
    let first = vec![7u16; 1200];
    let second = ramp(600);
    let images = [SampleSlice::U16(&first), SampleSlice::U16(&second)];
    for options in written_last() {
        let what = format!("{options:?}");
        let sequential = write(&options, &document, &images);
        let reference = unit(&sequential);
        for runs in [false, true] {
            let plan = options.plan(&document);
            let mut writer = plan.seekable(Cursor::new(Vec::new())).expect("opens");
            if runs {
                for (samples, run) in [(&first, 333), (&second, 70)] {
                    for (k, piece) in samples.chunks(run).enumerate() {
                        writer
                            .write_at(k * run, SampleSlice::U16(piece))
                            .expect("a run");
                    }
                }
            } else {
                for samples in images {
                    writer.write_image(samples).expect("writes");
                }
            }
            let bytes = writer.finish().expect("finishes").0.into_inner();
            let seekable = unit(&bytes);
            seekable.assert_laid_out(&what);
            assert_eq!(seekable.blocks.len(), 2);
            for i in 0..2 {
                assert_eq!(
                    seekable.block(i),
                    reference.block(i),
                    "{what}, runs {runs}: block {i}"
                );
            }
        }
    }
    let plain = write(&xisf(), &document, &images);
    assert_eq!(write_seekable(&xisf(), &document, &images), plain);
}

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

/// Criterion 42 for a unit whose header is written last: on a sequential sink holding 1000
/// bytes, and on a seekable one standing at byte 1000 with bytes of its own past where the
/// unit ends. The 1000 bytes are untouched, the unit after them is the unit written to an empty
/// sink of its kind, its positions measured from byte 1000, the slack of a reservation is the
/// zero bytes the opener wrote over the sink's own, and the bytes past the unit's end are still
/// there after the header was written back. Read from offset 1000 it decodes to the samples.
#[test]
fn a_sink_begins_where_its_writer_is_built_when_the_header_is_written_last() {
    let samples = ramp(15);
    let before: Vec<u8> = (0..1000).map(|i| (i % 251) as u8).collect();
    for options in written_last() {
        let what = format!("{options:?}");
        let images = [SampleSlice::U16(&samples)];
        let alone = write(&options, &small(), &images);
        let mut sink = before.clone();
        let mut writer = options.plan(&small()).sequential(&mut sink).expect("opens");
        writer.write_image(images[0]).expect("writes");
        writer.finish().expect("finishes");
        assert_eq!(sink[..1000], before[..], "{what}");
        assert_eq!(sink[1000..], alone[..], "{what}: sequential");

        let alone = write_seekable(&options, &small(), &images);
        let mut held = before.clone();
        held.extend_from_slice(&vec![0xA5u8; alone.len() + 777]);
        let mut cursor = Cursor::new(held);
        cursor.seek(SeekFrom::Start(1000)).expect("seeks");
        let mut writer = options.plan(&small()).seekable(&mut cursor).expect("opens");
        writer.write_image(images[0]).expect("writes");
        let (_, report) = writer.finish().expect("finishes");
        let bytes = cursor.into_inner();
        assert_eq!(report.bytes_written(), Some(alone.len() as u64), "{what}");
        assert_eq!(bytes.len(), 1000 + alone.len() + 777, "{what}: truncated");
        assert_eq!(bytes[..1000], before[..], "{what}");
        let unit_bytes = &bytes[1000..1000 + alone.len()];
        unit(unit_bytes).assert_laid_out(&what);
        assert_eq!(unit_bytes, &alone[..], "{what}: seekable");
        assert!(
            bytes[1000 + alone.len()..].iter().all(|&b| b == 0xA5),
            "{what}"
        );
        #[cfg(feature = "read")]
        for prefixed in [sink, bytes] {
            let mut source = Cursor::new(prefixed);
            source.seek(SeekFrom::Start(1000)).expect("seeks");
            let mut reader = astroframe::Reader::seekable(source).expect("reads at the offset");
            assert!(reader.next_image().expect("an image"), "{what}");
            let back = reader.read_samples().expect("samples");
            common::roundtrip::assert_same_samples(
                &back,
                astroframe::Samples::U16(samples.clone()),
                &what,
            );
        }
    }
}

/// The settings that change nothing in a unit's bytes write as their absence does: a
/// big-endian unit of one-byte samples and an alignment of one.
#[test]
fn a_setting_that_moves_no_byte_writes_as_its_absence() {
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

/// A block of `n` bytes no codec shrinks much, distinct per `seed`.
fn opaque(n: usize, seed: u8) -> BlockBytes {
    let bytes = (0..n)
        .map(|i| (i as u8).wrapping_mul(151).wrapping_add(seed) ^ (i >> 3) as u8)
        .collect();
    BlockBytes::new(
        bytes,
        BlockDimensions::Vector { length: n as u64 },
        ByteOrder::Little,
    )
}

/// § Acceptance criteria → XISF structure, asserted on bytes (B-1244, B-2726, B-930, B-1236):
/// the attached property blocks follow the header and precede every pixel block, those of
/// `Metadata` first and then each image's in image order; no two blocks overlap, every gap
/// byte is zero, the unit ends where the last block ends, and a block the threshold puts
/// inline is no attachment. The header lists the image's pixel block before the property
/// elements it holds, so the file order is not the header's. Each header layout mode, on
/// either sink, aligned and not; a plain unit's blocks hold the caller's bytes as they are.
#[test]
fn attached_property_blocks_precede_the_pixel_blocks() {
    let (mut document, samples) = two_images();
    let blocks = [opaque(40, 1), opaque(50, 2), opaque(10, 3), opaque(60, 4)];
    let property =
        |id: &str, b: &BlockBytes| Property::block(id, PropertyType::UI8Vector, b.clone());
    document
        .properties_mut()
        .push(property("Pipeline:Meta", &blocks[0]));
    document.images_mut()[0]
        .properties_mut()
        .push(property("Pipeline:First", &blocks[1]));
    for (id, b) in [
        ("Pipeline:Small", &blocks[2]),
        ("Pipeline:Second", &blocks[3]),
    ] {
        document.images_mut()[1]
            .properties_mut()
            .push(property(id, b));
    }
    let images = [SampleSlice::U16(&samples[0]), SampleSlice::U16(&samples[1])];
    let mut cases: Vec<(WriteOptions, bool)> =
        vec![(xisf(), true), (xisf().with_block_alignment(64), true)];
    cases.extend(written_last().into_iter().map(|o| (o, false)));
    for (options, plain) in cases {
        // `Lenient`, which writes a property outside the `XISF:` namespace under `Metadata`.
        let options = options
            .with_max_inline_block_bytes(16)
            .with_conformance(astroframe::Conformance::Lenient);
        let what = format!("{options:?}");
        for bytes in [
            write(&options, &document, &images),
            write_seekable(&options, &document, &images),
        ] {
            let unit = unit(&bytes);
            // The header's order: `Metadata`'s block, image 0's pixel block and its property
            // block, image 1's pixel block and its property block; the inline one is text.
            assert_eq!(unit.blocks.len(), 5, "{what}: {}", unit.header);
            assert!(unit.header.contains("location=\"inline:base64\""), "{what}");
            let mut end = 16 + unit.header.len() as u64;
            for i in [0, 2, 4, 1, 3] {
                let (position, size) = unit.blocks[i];
                assert!(
                    position >= end,
                    "{what}: block {i} at {position}, before {end}"
                );
                let gap = &bytes[end as usize..position as usize];
                assert!(
                    gap.iter().all(|&b| b == 0),
                    "{what}: a gap byte is not zero"
                );
                end = position + size;
            }
            assert_eq!(bytes.len() as u64, end, "{what}: the unit's end");
            if plain {
                assert_eq!(unit.block(0), blocks[0].as_slice(), "{what}");
                assert_eq!(unit.block(2), blocks[1].as_slice(), "{what}");
                assert_eq!(unit.block(4), blocks[3].as_slice(), "{what}");
                assert_eq!(unit.block(1), le(&samples[0]), "{what}");
                assert_eq!(unit.block(3), le(&samples[1]), "{what}");
            }
        }
    }
}

/// The bytes of image `i`'s attached block in `unit`.
fn attached(unit: &Unit<'_>, i: usize) -> Vec<u8> {
    let (position, size) = unit.blocks[i];
    unit.bytes[position as usize..(position + size) as usize].to_vec()
}

/// Under `byteOrder="big"` the block is the samples, most significant byte first, and the
/// attribute is written for samples wider than a byte and for no other: asserted against bytes
/// written out here, on both sinks and both supplies.
#[test]
fn a_big_endian_block_is_the_samples_most_significant_byte_first() {
    let cases: [(SampleFormat, SampleSlice<'_>, &[u8]); 5] = [
        (
            SampleFormat::U16,
            SampleSlice::U16(&[0x0102, 0xfffe, 0x8000]),
            &[1, 2, 0xff, 0xfe, 0x80, 0],
        ),
        (
            SampleFormat::U32,
            SampleSlice::U32(&[0x0102_0304, 1, 0x8000_0000]),
            &[1, 2, 3, 4, 0, 0, 0, 1, 0x80, 0, 0, 0],
        ),
        (
            SampleFormat::U64,
            SampleSlice::U64(&[0x0102_0304_0506_0708, 1, 2]),
            &[
                1, 2, 3, 4, 5, 6, 7, 8, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2,
            ],
        ),
        (
            SampleFormat::F32,
            SampleSlice::F32(&[1.0, -2.0, 0.0]),
            &[0x3f, 0x80, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0],
        ),
        (
            SampleFormat::F64,
            SampleSlice::F64(&[1.0, -2.0, 0.0]),
            &[
                0x3f, 0xf0, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        ),
    ];
    for (format, samples, want) in cases {
        let mut spec = ImageSpec::new(3, 1, 1, format).expect("sizes");
        if matches!(format, SampleFormat::F32 | SampleFormat::F64) {
            spec.bounds = astroframe::SampleRange::new(-2.0, 1.0);
        }
        let document = Document::from(spec);
        let big = xisf().with_byte_order(ByteOrder::Big);
        for runs in [false, true] {
            for seekable in [false, true] {
                let what = format!("{format:?}, runs {runs}, seekable {seekable}");
                let plan = big.plan(&document);
                assert!(!plan.is_refused(), "{what}: {}", plan.report());
                let bytes = match seekable {
                    true => {
                        let mut writer = plan.seekable(Cursor::new(Vec::new())).expect("opens");
                        feed_slice(&mut writer, samples, runs);
                        writer.finish().expect("finishes").0.into_inner()
                    }
                    false => {
                        let mut writer = plan.sequential(Vec::new()).expect("opens");
                        feed_slice(&mut writer, samples, runs);
                        writer.finish().expect("finishes").0
                    }
                };
                let unit = unit(&bytes);
                assert!(unit.header.contains(" byteOrder=\"big\""), "{what}");
                assert_eq!(attached(&unit, 0), want, "{what}");
            }
        }
        let bytes = write(&xisf(), &document, &[samples]);
        assert!(
            !unit(&bytes).header.contains("byteOrder"),
            "{format:?}: little-endian"
        );
    }
}

/// `samples` into `writer` whole, or in runs of two.
fn feed_slice<W: Write>(writer: &mut Writer<W>, samples: SampleSlice<'_>, runs: bool) {
    if !runs {
        writer.write_image(samples).expect("writes");
        return;
    }
    let mut at = 0;
    while at < samples.len() {
        let to = samples.len().min(at + 2);
        let piece = match samples {
            SampleSlice::U16(v) => SampleSlice::U16(&v[at..to]),
            SampleSlice::U32(v) => SampleSlice::U32(&v[at..to]),
            SampleSlice::U64(v) => SampleSlice::U64(&v[at..to]),
            SampleSlice::F32(v) => SampleSlice::F32(&v[at..to]),
            SampleSlice::F64(v) => SampleSlice::F64(&v[at..to]),
            other => panic!("{:?} is not in this test", other.format()),
        };
        writer.write_at(at, piece).expect("writes");
        at = to;
    }
}

/// `pixelStorage="Normal"` stores a pixel's channels one after another, which reorders bytes
/// and changes no sample: a 2 × 2 image of three channels, each channel a decade, supplied whole,
/// in runs that cross a channel and a pixel, and a row of every channel at a time, on both
/// sinks and in both byte orders, is the block written out here.
#[test]
fn a_normal_block_is_the_samples_pixel_by_pixel() {
    // R is 1 to 4, G 5 to 8, B 9 to 12, in raster order.
    let planar: Vec<u16> = (1..=12).collect();
    let pixels: [u16; 12] = [1, 5, 9, 2, 6, 10, 3, 7, 11, 4, 8, 12];
    for order in [ByteOrder::Little, ByteOrder::Big] {
        let want: Vec<u8> = pixels
            .iter()
            .flat_map(|v| match order {
                ByteOrder::Big => v.to_be_bytes(),
                _ => v.to_le_bytes(),
            })
            .collect();
        for feed in [FeedOrder::Planar, FeedOrder::RowInterleaved] {
            let mut spec = u16_spec(2, 2, 3).with_feed_order(feed);
            spec.pixel_storage = Some(PixelStorage::Normal);
            let document = Document::from(spec);
            let options = xisf().with_byte_order(order);
            for seekable in [false, true] {
                for supply in ["whole", "runs of five", "rows"] {
                    if supply == "rows" && feed == FeedOrder::Planar {
                        continue;
                    }
                    let what = format!("{order:?}, {feed:?}, seekable {seekable}, {supply}");
                    let plan = options.plan(&document);
                    assert!(!plan.is_refused(), "{what}: {}", plan.report());
                    let run = |writer: &mut dyn FnMut(usize, &[u16])| match supply {
                        "whole" => writer(0, &planar),
                        "runs of five" if feed == FeedOrder::Planar => {
                            for (k, run) in planar.chunks(5).enumerate() {
                                writer(k * 5, run);
                            }
                        }
                        // The rows of the plan's feed order: row r of channel c at c * 4 + r * 2.
                        _ => {
                            for row in 0..2 {
                                for channel in 0..3 {
                                    let from = channel * 4 + row * 2;
                                    writer(from, &planar[from..from + 2]);
                                }
                            }
                        }
                    };
                    let bytes = match seekable {
                        true => {
                            let mut w = plan.seekable(Cursor::new(Vec::new())).expect("opens");
                            run(&mut |at, run| {
                                match at {
                                    0 if run.len() == 12 => w.write_image(SampleSlice::U16(run)),
                                    _ => w.write_at(at, SampleSlice::U16(run)),
                                }
                                .expect("writes")
                            });
                            w.finish().expect("finishes").0.into_inner()
                        }
                        false => {
                            let mut w = plan.sequential(Vec::new()).expect("opens");
                            run(&mut |at, run| {
                                match at {
                                    0 if run.len() == 12 => w.write_image(SampleSlice::U16(run)),
                                    _ => w.write_at(at, SampleSlice::U16(run)),
                                }
                                .expect("writes")
                            });
                            w.finish().expect("finishes").0
                        }
                    };
                    let unit = unit(&bytes);
                    assert!(unit.header.contains(" pixelStorage=\"Normal\""), "{what}");
                    assert_eq!(attached(&unit, 0), want, "{what}");
                }
            }
        }
    }
}

/// `Codec::Zstd`, in a build without `libzstd`: the plan is `Refused`, `Build`, on the
/// `compression` setting; every opener and both one-call forms return `Unsupported` with the
/// sink untouched and no file created; the same document under zlib writes.
#[cfg(not(feature = "libzstd"))]
#[test]
fn zstd_is_refused_by_every_opener_and_zlib_writes() {
    let zstd = xisf().with_compression(Compression::new(Codec::Zstd));
    let plan = zstd.plan(&small());
    let refusals: Vec<_> = plan
        .report()
        .findings()
        .iter()
        .filter(|f| f.effect() == astroframe::Effect::Refused)
        .map(|f| (f.cause(), f.subject()))
        .collect();
    assert_eq!(
        refusals,
        [(
            Some(astroframe::Cause::Build),
            astroframe::Subject::Setting("compression")
        )]
    );
    let (sink, log) = Recording::new();
    let error = zstd.plan(&small()).sequential(sink).expect_err("refused");
    assert_eq!(kind(&error), "Unsupported", "{error}");
    let (sink, log2) = Recording::new();
    let error = zstd.plan(&small()).seekable(sink).expect_err("refused");
    assert_eq!(kind(&error), "Unsupported", "{error}");
    let (sink, log3) = Recording::new();
    let samples = ramp(15);
    let error = zstd
        .write(sink, &small(), SampleSlice::U16(&samples))
        .expect_err("refused");
    assert_eq!(kind(&error), "Unsupported", "{error}");
    for log in [log, log2, log3] {
        assert!(log.borrow().calls.is_empty());
    }
    let path = std::env::temp_dir().join(format!("astroframe-zstd-{}.xisf", std::process::id()));
    let error = zstd.plan(&small()).create(&path).expect_err("refused");
    assert_eq!(kind(&error), "Unsupported", "{error}");
    let error = zstd
        .write_file(&path, &small(), SampleSlice::U16(&samples))
        .expect_err("refused");
    assert_eq!(kind(&error), "Unsupported", "{error}");
    assert!(!path.exists(), "a refused plan creates no file");
    write(
        &xisf().with_compression(Compression::new(Codec::Zlib)),
        &small(),
        &[SampleSlice::U16(&samples)],
    );
}

/// `Codec::Zstd`, in a build with `libzstd`: the plan carries no refusal, and every opener and
/// both one-call forms write it, each sink kind storing the same block: one zstd frame
/// (§10.6.10) under the `zstd` spelling, or `zstd+sh` when shuffled.
#[cfg(feature = "libzstd")]
#[test]
fn zstd_is_written_by_every_opener() {
    let samples = vec![9u16; 5 * 3];
    for (shuffle, spelling) in [(false, "zstd"), (true, "zstd+sh")] {
        let zstd = xisf().with_compression(Compression::new(Codec::Zstd).with_shuffle(shuffle));
        let plan = zstd.plan(&small());
        assert!(plan.is_lossless(), "{}", plan.report());
        let sequential = write(&zstd, &small(), &[SampleSlice::U16(&samples)]);
        let seekable = write_seekable(&zstd, &small(), &[SampleSlice::U16(&samples)]);
        let (one_call, _) = zstd
            .write(Vec::new(), &small(), SampleSlice::U16(&samples))
            .expect("writes");
        let path = std::env::temp_dir().join(format!(
            "astroframe-zstd-{shuffle}-{}.xisf",
            std::process::id()
        ));
        zstd.write_file(&path, &small(), SampleSlice::U16(&samples))
            .expect("writes");
        let file = std::fs::read(&path).expect("the file");
        std::fs::remove_file(&path).expect("removed");
        assert_eq!(one_call, sequential, "{spelling}");
        assert_eq!(file, seekable, "{spelling}");
        let unit = unit(&sequential);
        // Across sink kinds the stored block is the same; the header's slack is not.
        assert_eq!(
            attached(&self::unit(&seekable), 0),
            attached(&unit, 0),
            "{spelling}"
        );
        assert!(
            unit.header.contains(&format!(
                " compression=\"{spelling}:30{}\"",
                if shuffle { ":2" } else { "" }
            )),
            "{}",
            unit.header
        );
        assert_eq!(
            attached(&unit, 0)[..4],
            [0x28, 0xB5, 0x2F, 0xFD],
            "{spelling}"
        );
    }
}

/// A compressed unit on a sequential sink is held: the opener writes nothing, nor does any
/// sample call, and `finish` writes the header, then the blocks, each stored block in one
/// write. `stored_bytes` is `None` on the writer's report until then, and states the stored
/// size afterwards.
#[test]
fn a_compressed_unit_is_held_and_written_at_finish() {
    let mut document = Document::from(u16_spec(40, 30, 1));
    document.push(u16_spec(20, 10, 3));
    let first = vec![7u16; 1200];
    let second = ramp(600);
    let options = xisf().with_compression(Compression::new(Codec::Zlib).with_shuffle(true));
    let (sink, log) = Recording::new();
    let mut writer = options.plan(&document).sequential(sink).expect("opens");
    assert!(log.borrow().calls.is_empty(), "the opener writes nothing");
    writer
        .write_image(SampleSlice::U16(&first))
        .expect("image 0");
    for (k, run) in second.chunks(70).enumerate() {
        writer
            .write_at(k * 70, SampleSlice::U16(run))
            .expect("image 1");
    }
    assert!(log.borrow().calls.is_empty(), "the samples write nothing");
    assert!(
        writer
            .report()
            .images()
            .iter()
            .all(|i| i.stored_bytes().is_none()),
        "a compressed block's size is unknown before finish"
    );
    let (_, report) = writer.finish().expect("finishes");
    let bytes = log.borrow().bytes.clone();
    let unit = unit(&bytes);
    unit.assert_laid_out("a held unit");
    let header = 16 + unit.header.len();
    let writes: Vec<usize> = log
        .borrow()
        .calls
        .iter()
        .filter_map(|c| match c {
            Call::Write(n) => Some(*n),
            _ => None,
        })
        .collect();
    let sizes: Vec<usize> = unit.blocks.iter().map(|&(_, size)| size as usize).collect();
    assert_eq!(
        writes,
        [vec![header], sizes.clone()].concat(),
        "header, then each block"
    );
    for (i, &size) in sizes.iter().enumerate() {
        assert_eq!(report.images()[i].stored_bytes(), Some(size as u64));
        assert!(size < [2400, 1200][i], "image {i} shrank");
    }
    assert_eq!(report.bytes_written(), Some(bytes.len() as u64));
}

/// An uncompressed unit whose blocks carry a digest is held as a compressed one is, whatever the
/// algorithm: a checksum without compression is not written by streaming after a hashing pass.
/// The opener and the sample calls write nothing, `finish` writes the header and then each
/// block whole, and every `checksum` is the digest, recomputed here, of the bytes stored.
#[cfg(feature = "checksum")]
#[test]
fn a_checksummed_unit_is_held_and_written_at_finish() {
    let mut document = Document::from(u16_spec(40, 30, 1));
    document.push(u16_spec(20, 10, 3));
    let first = ramp(1200);
    let second = ramp(600);
    for (digest, name) in [
        (Checksum::Sha1, "sha-1"),
        (Checksum::Sha256, "sha-256"),
        (Checksum::Sha512, "sha-512"),
        (Checksum::Sha3_256, "sha3-256"),
        (Checksum::Sha3_512, "sha3-512"),
    ] {
        let options = xisf().with_checksum(digest);
        let (sink, log) = Recording::new();
        let mut writer = options.plan(&document).sequential(sink).expect("opens");
        assert!(log.borrow().calls.is_empty(), "{name}: the opener writes");
        writer
            .write_image(SampleSlice::U16(&first))
            .expect("image 0");
        for (k, run) in second.chunks(70).enumerate() {
            writer
                .write_at(k * 70, SampleSlice::U16(run))
                .expect("image 1");
        }
        assert!(log.borrow().calls.is_empty(), "{name}: the samples write");
        let (_, report) = writer.finish().expect("finishes");
        let bytes = log.borrow().bytes.clone();
        let unit = unit(&bytes);
        unit.assert_laid_out(name);
        let header = 16 + unit.header.len();
        let writes: Vec<usize> = log
            .borrow()
            .calls
            .iter()
            .filter_map(|c| match c {
                Call::Write(n) => Some(*n),
                _ => None,
            })
            .collect();
        let sizes: Vec<usize> = unit.blocks.iter().map(|&(_, size)| size as usize).collect();
        assert_eq!(
            writes,
            [vec![header], sizes.clone()].concat(),
            "{name}: header, then each block"
        );
        assert_eq!(sizes, [2400, 1200], "{name}: the blocks are stored plain");
        assert_eq!(report.bytes_written(), Some(bytes.len() as u64));
        let tags: Vec<&str> = unit
            .header
            .match_indices("<Image ")
            .map(|(at, _)| {
                let rest = &unit.header[at..];
                &rest[..rest.find('>').expect("a start tag")]
            })
            .collect();
        assert_eq!(tags.len(), 2);
        for (i, tag) in tags.iter().enumerate() {
            let want = common::digest::checksum_attr(name, unit.block(i));
            assert!(
                tag.contains(&format!(" {want}")),
                "{name}: image {i}: {tag}"
            );
            assert!(!tag.contains("compression"), "{name}: {tag}");
        }
        assert!(
            unit.header.contains(&format!(
                "<Property id=\"XISF:ChecksumAlgorithms\" type=\"String\">{name}</Property>"
            )),
            "{name}"
        );
    }
}

/// `WriteOptions::write` is the forward-only form on any sink: on a seekable one under
/// compression or a checksum it holds the unit as a sequential sink does, and writes its bytes.
#[test]
fn write_on_a_seekable_sink_holds_the_sequential_unit() {
    let mut cases = vec![xisf().with_compression(Compression::new(Codec::Lz4).with_shuffle(true))];
    if cfg!(feature = "checksum") {
        cases.push(xisf().with_checksum(Checksum::Sha512));
    }
    for options in cases {
        let samples = ramp(15);
        let (sink, report) = options
            .write(
                Cursor::new(Vec::new()),
                &small(),
                SampleSlice::U16(&samples),
            )
            .expect("writes");
        let sequential = write(&options, &small(), &[SampleSlice::U16(&samples)]);
        assert_eq!(sink.into_inner(), sequential, "{options:?}");
        assert_eq!(report.bytes_written(), Some(sequential.len() as u64));
    }
}

// ------------------------------------------------------------------ embedded blocks

/// An embedded location, the `encoding` it is written with, and the text of a block in it.
type Embedding = (BlockLocation, &'static str, fn(&[u8]) -> String);

/// The two embedded locations, the `encoding` each is written with, and the text of a block
/// as §10.3 spells it: Base64 in the standard alphabet with padding and no line break, by the
/// `base64` crate, and Base16 in lowercase.
const EMBEDDINGS: [Embedding; 2] = [
    (BlockLocation::EmbeddedBase64, "base64", base64_text),
    (BlockLocation::EmbeddedBase16, "hex", hex_text),
];

fn base64_text(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn hex_text(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// An embedded pixel block as its `Image` element states it (§10.3).
#[derive(Debug)]
struct Embedded {
    /// The `Image` start tag's `location`.
    location: Option<String>,
    /// Whether the `Image` start tag states `compression` or `subblocks`.
    coded_on_image: bool,
    /// The `Image` start tag's `checksum`.
    checksum: Option<String>,
    /// The `Data` child's `encoding`, `compression` and `subblocks`.
    encoding: Option<String>,
    compression: Option<String>,
    subblocks: Option<String>,
    /// Whether `Data` states a `checksum`.
    checksum_on_data: bool,
    /// The `Data` child's text, whole.
    text: String,
}

/// Each `Image` element's embedded block, in order, parsed by `roxmltree`: every `Image` has
/// exactly one `Data` child, and it is the last child element.
fn embedded(header: &str) -> Vec<Embedded> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        ..roxmltree::ParsingOptions::default()
    };
    let tree = roxmltree::Document::parse_with_options(header, options).expect("parses");
    tree.root_element()
        .children()
        .filter(|n| n.has_tag_name("Image"))
        .map(|image| {
            let elements: Vec<_> = image.children().filter(|n| n.is_element()).collect();
            let data: Vec<_> = elements.iter().filter(|n| n.has_tag_name("Data")).collect();
            assert_eq!(data.len(), 1, "one Data child: {header}");
            let data = *data[0];
            assert_eq!(
                elements.last(),
                Some(&data),
                "Data is the last child: {header}"
            );
            assert_eq!(
                data.children().filter(|n| n.is_element()).count(),
                0,
                "{header}"
            );
            let attribute = |name: &str| data.attribute(name).map(str::to_owned);
            Embedded {
                location: image.attribute("location").map(str::to_owned),
                coded_on_image: image.attribute("compression").is_some()
                    || image.attribute("subblocks").is_some(),
                checksum: image.attribute("checksum").map(str::to_owned),
                encoding: attribute("encoding"),
                compression: attribute("compression"),
                subblocks: attribute("subblocks"),
                checksum_on_data: data.attribute("checksum").is_some(),
                text: data.children().filter_map(|n| n.text()).collect(),
            }
        })
        .collect()
}

/// The header text of a unit, after its preamble is checked (§9.2).
fn header_of(bytes: &[u8]) -> &str {
    assert_eq!(&bytes[..8], b"XISF0100", "the signature");
    assert_eq!(bytes[12..16], [0; 4], "the reserved bytes");
    let length = u32::from_le_bytes(bytes[8..12].try_into().expect("four bytes")) as usize;
    std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8")
}

/// Two images, of 2480 and 400 bytes, and their samples: neither a whole number of Base64
/// groups, so that one block's text ends in one padding character and the other's in two.
fn two_images() -> (Document, Vec<Vec<u16>>) {
    let mut document = Document::from(u16_spec(40, 31, 1));
    document.push(u16_spec(20, 10, 1));
    (document, vec![ramp(1240), vec![7; 200]])
}

/// B-935, B-372, B-1921, B-948: an embedded unit is held on either sink. The opener and the
/// sample calls write nothing, and `finish` hands the sink the whole unit in one write, with no
/// seek: the header is the unit, every block in it as text and none after it. Each `Image` is
/// `location="embedded"`, with no `compression`, `subblocks` or `checksum` of an uncompressed,
/// undigested block, and its last child is a `Data` element whose `encoding` is `base64` or
/// `hex` and whose text is the block's little-endian bytes in that encoding exactly: the
/// standard alphabet with padding and no line break, or lowercase Base16. Both sinks write the
/// same bytes, and `stored_bytes` is each block's decoded length.
#[test]
fn an_embedded_unit_is_held_and_written_at_finish() {
    let (document, samples) = two_images();
    for (location, encoding, text) in EMBEDDINGS {
        let options = xisf().with_location(location);
        let mut units = Vec::new();
        for seekable in [false, true] {
            let what = format!("{location:?}, seekable {seekable}");
            let plan = options.plan(&document);
            assert!(!plan.is_refused(), "{what}: {}", plan.report());
            let planned = plan.document().clone();
            let (sink, log) = Recording::new();
            let mut writer = match seekable {
                true => plan.seekable(sink),
                false => plan.sequential(sink),
            }
            .expect("opens");
            let opened = log.borrow().calls.clone();
            assert!(
                opened
                    .iter()
                    .all(|c| matches!(c, Call::Seek(SeekFrom::Current(0)))),
                "{what}: the opener writes {opened:?}"
            );
            writer
                .write_image(SampleSlice::U16(&samples[0]))
                .expect("image 0");
            for (k, run) in samples[1].chunks(70).enumerate() {
                writer
                    .write_at(k * 70, SampleSlice::U16(run))
                    .expect("image 1");
            }
            assert_eq!(log.borrow().calls, opened, "{what}: the samples write");
            let (_, report) = writer.finish().expect("finishes");
            let bytes = log.borrow().bytes.clone();
            common::xml::assert_xisf_header_parses(&bytes, &planned, &what);
            let calls: Vec<Call> = log.borrow().calls[opened.len()..]
                .iter()
                .filter(|c| **c != Call::Flush)
                .cloned()
                .collect();
            assert_eq!(calls, [Call::Write(bytes.len())], "{what}: one write");
            let header = header_of(&bytes);
            assert_eq!(16 + header.len(), bytes.len(), "{what}: nothing after it");
            let blocks = embedded(header);
            assert_eq!(blocks.len(), 2, "{what}");
            for (i, block) in blocks.iter().enumerate() {
                let what = format!("{what}: image {i}");
                assert_eq!(block.location.as_deref(), Some("embedded"), "{what}");
                assert_eq!(block.encoding.as_deref(), Some(encoding), "{what}");
                assert!(
                    !block.coded_on_image && block.compression.is_none(),
                    "{what}"
                );
                assert!(
                    block.subblocks.is_none() && block.checksum.is_none(),
                    "{what}"
                );
                assert_eq!(block.text, text(&le(&samples[i])), "{what}");
                if encoding == "base64" {
                    let padding = block.text.len() - block.text.trim_end_matches('=').len();
                    assert_eq!(padding, [1, 2][i], "{what}: the padding");
                }
                assert_eq!(
                    report.images()[i].stored_bytes(),
                    Some([2480, 400][i]),
                    "{what}"
                );
            }
            assert!(!header.contains("attachment"), "{what}");
            assert!(!header.contains("XISF:BlockAlignmentSize"), "{what}");
            assert_eq!(report.bytes_written(), Some(bytes.len() as u64), "{what}");
            units.push(bytes);
        }
        assert!(units[0] == units[1], "{location:?}: the sinks differ");
    }
}

/// B-1527, B-1533, B-2734, B-1526: an embedded block passes the attachment pipeline unchanged
/// before its text encoding. Compressed, shuffled and split, its `Data` child carries the
/// `compression` and `subblocks` the attached block's `Image` would, the text decodes to the
/// stored bytes an attached write of the same image stores, and the `Image` carries neither.
/// A digest is the `checksum` of `Image`, never of `Data`, and covers the decoded bytes, not the
/// text (B-1523).
#[test]
fn an_embedded_block_is_a_data_child_carrying_its_coding() {
    // A slow ramp, which every codec shrinks.
    let samples: Vec<u16> = (0..1200).map(|i| i / 8).collect();
    let document = Document::from(u16_spec(40, 30, 1));
    let split = Compression::new(Codec::Zlib)
        .with_shuffle(true)
        .with_subblocks(astroframe::Subblocks::Bytes(500));
    let mut cases = vec![
        (xisf().with_compression(split), true),
        (xisf().with_compression(Compression::new(Codec::Lz4)), true),
    ];
    if cfg!(feature = "checksum") {
        cases.push((xisf().with_checksum(Checksum::Sha256), false));
        cases.push((
            xisf().with_compression(split).with_checksum(Checksum::Sha1),
            true,
        ));
    }
    let mut split = 0;
    for (options, compressed) in cases {
        let attached = write(&options, &document, &[SampleSlice::U16(&samples)]);
        let attached_header = header_of(&attached);
        let tag = &attached_header[attached_header.find("<Image ").expect("an image")..];
        let tag = &tag[..tag.find('>').expect("its end")];
        let attribute = |name: &str| {
            tag.split(&format!(" {name}=\""))
                .nth(1)
                .map(|v| v[..v.find('"').expect("a quote")].to_owned())
        };
        let (position, size) = locations(attached_header)[0];
        let stored = &attached[position as usize..(position + size) as usize];
        for (location, encoding, text) in EMBEDDINGS {
            let options = options.clone().with_location(location);
            let what = format!("{options:?}");
            for bytes in [
                write(&options, &document, &[SampleSlice::U16(&samples)]),
                write_seekable(&options, &document, &[SampleSlice::U16(&samples)]),
            ] {
                let header = header_of(&bytes);
                let block = &embedded(header)[0];
                assert_eq!(block.location.as_deref(), Some("embedded"), "{what}");
                assert_eq!(block.encoding.as_deref(), Some(encoding), "{what}");
                assert!(!block.coded_on_image, "{what}: coding on Image");
                assert!(!block.checksum_on_data, "{what}: a checksum on Data");
                assert_eq!(block.compression, attribute("compression"), "{what}");
                assert_eq!(block.subblocks, attribute("subblocks"), "{what}");
                assert_eq!(block.compression.is_some(), compressed, "{what}");
                split += usize::from(block.subblocks.is_some());
                assert_eq!(
                    block.text,
                    text(stored),
                    "{what}: the attached stored bytes"
                );
                assert_eq!(block.checksum, attribute("checksum"), "{what}");
                if let Some(checksum) = &block.checksum {
                    let name = checksum.split(':').next().expect("a name");
                    let want = common::digest::checksum_attr(name, stored);
                    assert_eq!(format!("checksum=\"{checksum}\""), want, "{what}");
                    let over_text = common::digest::checksum_attr(name, block.text.as_bytes());
                    assert_ne!(want, over_text, "{what}");
                }
            }
        }
    }
    assert!(split > 0, "a split block is in the set");
}

/// B-757: both embedded encodings decode on reread, plain, compressed and shuffled, split, and
/// digested where the build computes one, each image bit for bit.
#[cfg(feature = "read")]
#[test]
fn both_embedded_encodings_decode_on_reread() {
    let (document, samples) = two_images();
    let mut cases = vec![
        xisf(),
        xisf().with_compression(
            Compression::new(Codec::Lz4)
                .with_shuffle(true)
                .with_subblocks(astroframe::Subblocks::Bytes(333)),
        ),
    ];
    if cfg!(feature = "checksum") {
        cases.push(
            xisf()
                .with_compression(Compression::new(Codec::Zlib))
                .with_checksum(Checksum::Sha3_256),
        );
    }
    for options in cases {
        for (location, _, _) in EMBEDDINGS {
            let options = options.clone().with_location(location);
            let images: Vec<SampleSlice<'_>> =
                samples.iter().map(|s| SampleSlice::U16(s)).collect();
            let bytes = write(&options, &document, &images);
            let mut reader =
                astroframe::Reader::sequential(Cursor::new(&bytes)).expect("the unit reads");
            for (i, want) in samples.iter().enumerate() {
                let what = format!("{options:?}: image {i}");
                assert!(reader.next_image().expect("walks"), "{what}");
                let back = reader.read_samples().expect("decodes");
                common::roundtrip::assert_same_samples(
                    &back,
                    astroframe::Samples::U16(want.clone()),
                    &what,
                );
            }
            assert!(!reader.next_image().expect("walks"), "{options:?}");
        }
    }
}

/// B-2813: a sink that fails after accepting `n` bytes, for every `n` short of the whole
/// embedded unit of the 5 × 3 image, on either sink, under each supply and each encoding. The
/// unit is held, so every sample call is accepted and `finish`, the one write site, is `Io`;
/// it consumes the writer, so no later call exists to make. What the sink holds is that many
/// bytes of the unit (B-1921), and a sink with room for the whole unit holds it.
#[test]
fn a_failing_sink_under_an_embedded_unit_is_io_at_finish() {
    let samples = ramp(15);
    let mut cases = vec![xisf()];
    if cfg!(feature = "checksum") {
        cases.push(
            xisf()
                .with_checksum(Checksum::Sha256)
                .with_compression(Compression::new(Codec::Zlib).with_shuffle(true)),
        );
    }
    for options in cases {
        for (location, _, _) in EMBEDDINGS {
            let options = options.clone().with_location(location);
            let whole = write(&options, &small(), &[SampleSlice::U16(&samples)]);
            for n in 0..=whole.len() {
                for (seekable, runs) in [(false, false), (false, true), (true, false), (true, true)]
                {
                    let what = format!("{options:?}, n = {n}, seekable {seekable}, runs {runs}");
                    let plan = options.plan(&small());
                    let (finished, held) = if seekable {
                        let mut sink = FailingCursor::after(n);
                        let mut writer = plan.seekable(&mut sink).expect("opens");
                        feed_small(&mut writer, &samples, runs, &what);
                        let finished = writer.finish().map(drop);
                        (finished, sink.cursor.into_inner())
                    } else {
                        let mut sink = Failing::after(n);
                        let mut writer = plan.sequential(&mut sink).expect("opens");
                        feed_small(&mut writer, &samples, runs, &what);
                        let finished = writer.finish().map(drop);
                        (finished, sink.bytes)
                    };
                    match finished {
                        Ok(()) => assert_eq!(n, whole.len(), "{what}: finished"),
                        Err(error) => {
                            assert!(n < whole.len(), "{what}: {error}");
                            assert_eq!(kind(&error), "Io", "{what}: {error}");
                        }
                    }
                    assert_eq!(held, whole[..n], "{what}: a prefix of the unit");
                }
            }
        }
    }
}

/// The 5 × 3 image's samples into `writer`, whole or one sample at a time, every one accepted:
/// a held unit writes nothing before `finish`.
fn feed_small<W: Write>(writer: &mut Writer<W>, samples: &[u16], runs: bool, what: &str) {
    let accepted = if runs {
        (0..samples.len())
            .try_for_each(|i| writer.write_at(i, SampleSlice::U16(&samples[i..i + 1])))
    } else {
        writer.write_image(SampleSlice::U16(samples))
    };
    accepted.unwrap_or_else(|e| panic!("{what}: a held unit writes nothing before finish: {e}"));
}

/// § XISF structure, asserted on bytes, for compressed blocks. Each block's `compression`
/// spells the codec, `+sh` when shuffled, the uncompressed size and, shuffled, the item size,
/// the sample's width; no `subblocks` for an unsplit block. Each stored block is decompressed
/// here by its codec's own crate, `flate2` for the zlib format and `lz4_flex`'s bare-block
/// decoder for LZ4, and is the samples' little-endian bytes, shuffled by `tests/common`'s own
/// shuffle where the block is.
#[cfg(feature = "read")]
#[test]
fn each_compressed_block_decompresses_to_its_stored_bytes() {
    use common::xisf::shuffle;
    use std::io::Read;
    let width = 31u32;
    let ramp16: Vec<u16> = (0..width * 7).map(|i| (i / 3) as u16).collect();
    let ramp32: Vec<f32> = (0..width * 7).map(|i| (i / 5) as f32).collect();
    let ramp64: Vec<u64> = (0..u64::from(width) * 7).map(|i| i / 2).collect();
    let mut float = ImageSpec::new(width, 7, 1, SampleFormat::F32).expect("sizes");
    float.bounds = astroframe::SampleRange::new(0.0, 100.0);
    let images: [(ImageSpec, SampleSlice<'_>, Vec<u8>, usize); 3] = [
        (
            u16_spec(width, 7, 1),
            SampleSlice::U16(&ramp16),
            le(&ramp16),
            2,
        ),
        (
            float,
            SampleSlice::F32(&ramp32),
            ramp32.iter().flat_map(|v| v.to_le_bytes()).collect(),
            4,
        ),
        (
            ImageSpec::new(width, 7, 1, SampleFormat::U64).expect("sizes"),
            SampleSlice::U64(&ramp64),
            ramp64.iter().flat_map(|v| v.to_le_bytes()).collect(),
            8,
        ),
    ];
    for (codec, name, level) in [
        (Codec::Zlib, "zlib", Some(1)),
        (Codec::Zlib, "zlib", Some(9)),
        (Codec::Lz4, "lz4", None),
    ] {
        for shuffled in [false, true] {
            for (spec, samples, raw, item) in &images {
                let what = format!("{name} {level:?}, shuffled {shuffled}, item {item}");
                let mut compression = Compression::new(codec).with_shuffle(shuffled);
                if let Some(level) = level {
                    compression = compression.with_level(level);
                }
                let options = xisf().with_compression(compression);
                let bytes = write(&options, &Document::from(spec.clone()), &[*samples]);
                let unit = unit(&bytes);
                unit.assert_laid_out(&what);
                let tag = &unit.header[unit.header.find("<Image ").expect("an image")..];
                let tag = &tag[..tag.find('>').expect("its end")];
                let spelling = if shuffled {
                    format!("{name}+sh:{}:{item}", raw.len())
                } else {
                    format!("{name}:{}", raw.len())
                };
                assert!(
                    tag.contains(&format!(" compression=\"{spelling}\"")),
                    "{what}: {tag}"
                );
                assert!(!tag.contains("subblocks"), "{what}: {tag}");
                let stored = unit.block(0);
                assert!(stored.len() < raw.len(), "{what}: the block shrank");
                let decoded = match codec {
                    Codec::Zlib => {
                        let mut out = Vec::new();
                        flate2::read::ZlibDecoder::new(stored)
                            .read_to_end(&mut out)
                            .expect("a zlib stream");
                        out
                    }
                    _ => lz4_flex::block::decompress(stored, raw.len()).expect("a bare block"),
                };
                let want = if shuffled {
                    shuffle(raw, *item)
                } else {
                    raw.clone()
                };
                assert_eq!(decoded, want, "{what}");
                let codecs = if shuffled {
                    format!("{name}+sh")
                } else {
                    name.to_owned()
                };
                assert!(
                    unit.header.contains(&format!(
                        "<Property id=\"XISF:CompressionCodecs\" type=\"String\">{codecs}</Property>"
                    )),
                    "{what}"
                );
            }
        }
    }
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

/// A held unit, one with a block compressed or checksummed, meets a failing sink at `finish`,
/// its one write site: for every `n` short of the whole unit, the samples are accepted and
/// `finish` is `Io`, and the writer holds nothing else to fail.
#[test]
fn a_failing_sink_under_a_held_unit_is_io_at_finish() {
    let mut cases = vec![xisf().with_compression(Compression::new(Codec::Zlib).with_shuffle(true))];
    if cfg!(feature = "checksum") {
        cases.push(xisf().with_checksum(Checksum::Sha256));
        cases.push(
            xisf()
                .with_checksum(Checksum::Sha3_512)
                .with_compression(Compression::new(Codec::Lz4)),
        );
    }
    let samples = ramp(15);
    for options in cases {
        let total = write(&options, &small(), &[SampleSlice::U16(&samples)]).len();
        for n in 0..total {
            let what = format!("{options:?}, n = {n}");
            let mut writer = options
                .plan(&small())
                .sequential(Failing::after(n))
                .expect("the opener writes nothing");
            writer
                .write_image(SampleSlice::U16(&samples))
                .expect("the samples write nothing");
            let error = writer.finish().expect_err("the sink fails");
            assert_eq!(kind(&error), "Io", "{what}: {error}");
        }
        let (sink, _) = options
            .write(Failing::after(total), &small(), SampleSlice::U16(&samples))
            .expect("the whole write fits");
        assert_eq!(sink.bytes.len(), total);
    }
}

/// Criterion 41 under a header reservation: a seekable sink that fails after accepting `n` bytes,
/// for every `n` short of what the complete write hands it (the reservation, the blocks and the
/// header written over the reservation), on the 5 × 3 image under each supply. Every run ends in
/// `Io` from some call, and every later call on that writer fails. The sink seeks for real, so
/// the run of the whole count writes the unit an unfailing sink gets. A sink that writes at its
/// end whatever the seek, as a file opened for appending does, is `Io` at `finish`.
#[test]
fn a_failing_sink_under_a_header_reservation_is_io_at_every_write_site() {
    let samples = ramp(15);
    let mut cases = written_last();
    cases.push(xisf().with_compression(
        Compression::new(Codec::Lz4).with_subblocks(astroframe::Subblocks::Bytes(8)),
    ));
    for options in cases {
        let unfailing = write_seekable(&options, &small(), &[SampleSlice::U16(&samples)]);
        let handed = {
            let mut writer = options
                .plan(&small())
                .seekable(FailingCursor::after(usize::MAX))
                .expect("opens");
            writer
                .write_image(SampleSlice::U16(&samples))
                .expect("writes");
            usize::MAX - writer.finish().expect("finishes").0.left
        };
        assert!(
            handed > unfailing.len(),
            "{options:?}: the header is handed over too"
        );
        for n in 0..handed {
            for runs in [false, true] {
                let what = format!("{options:?}, n = {n}, runs = {runs}");
                let opened = options.plan(&small()).seekable(FailingCursor::after(n));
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
        let mut writer = options
            .plan(&small())
            .seekable(FailingCursor::after(handed))
            .expect("opens");
        writer
            .write_image(SampleSlice::U16(&samples))
            .expect("writes");
        let (sink, _) = writer.finish().expect("the whole write fits");
        assert_eq!(sink.cursor.into_inner(), unfailing, "{options:?}");

        let mut writer = options
            .plan(&small())
            .seekable(Appending::default())
            .expect("opens");
        writer
            .write_image(SampleSlice::U16(&samples))
            .expect("writes");
        let error = writer.finish().expect_err("an appending sink");
        assert_eq!(kind(&error), "Io", "{options:?}: {error}");
    }
}

/// What a write under a header reservation leaves when it stops before `finish`, abandoned or
/// at a failing sink, is a zero-filled reservation and then blocks: not an XISF file, since the
/// signature is part of what `finish` writes, so this crate's reader fails to construct on it as
/// `Malformed`.
#[cfg(feature = "read")]
#[test]
fn a_reservation_without_its_header_is_not_an_xisf_file() {
    let mut document = small();
    document.push(u16_spec(5, 3, 1));
    let samples = ramp(15);
    for options in written_last() {
        let what = format!("{options:?}");
        let mut cursor = Cursor::new(Vec::new());
        let mut writer = options
            .plan(&document)
            .seekable(&mut cursor)
            .expect("opens");
        writer
            .write_image(SampleSlice::U16(&samples))
            .expect("image 0");
        drop(writer);
        let mut sink = FailingCursor::after(cursor.get_ref().len() + 3);
        let mut writer = options.plan(&document).seekable(&mut sink).expect("opens");
        writer
            .write_image(SampleSlice::U16(&samples))
            .expect("image 0");
        let error = writer
            .write_image(SampleSlice::U16(&samples))
            .expect_err("the sink fails");
        assert_eq!(kind(&error), "Io", "{what}: {error}");
        for prefix in [cursor.into_inner(), sink.cursor.into_inner()] {
            assert!(prefix.len() > 16, "{what}");
            assert_eq!(prefix[..16], [0; 16], "{what}: no signature");
            let error = astroframe::Reader::seekable(Cursor::new(prefix)).expect_err(&what);
            assert_eq!(kind(&error), "Malformed", "{what}: {error}");
        }
    }
}

/// of each digest, plain and compressed, rereads equal; one flipped bit in the stored block, or
/// in the digest the header states, is `ChecksumMismatch` at the pixel call, before anything is
/// decoded.
#[cfg(all(feature = "read", feature = "checksum"))]
#[test]
fn the_reader_verifies_every_algorithm_the_writer_writes() {
    let samples = ramp(15);
    for digest in [
        Checksum::Sha1,
        Checksum::Sha256,
        Checksum::Sha512,
        Checksum::Sha3_256,
        Checksum::Sha3_512,
    ] {
        for compression in [None, Some(Compression::new(Codec::Zlib).with_shuffle(true))] {
            let what = format!("{digest:?}, {compression:?}");
            let mut options = xisf().with_checksum(digest);
            if let Some(compression) = compression {
                options = options.with_compression(compression);
            }
            let bytes = write(&options, &small(), &[SampleSlice::U16(&samples)]);
            let read = |bytes: &[u8]| {
                let mut reader =
                    astroframe::Reader::sequential(Cursor::new(bytes.to_vec())).expect("reads");
                assert!(reader.next_image().expect("walks"), "{what}");
                reader.read_samples()
            };
            let back = read(&bytes).expect("the written unit verifies");
            common::roundtrip::assert_same_samples(
                &back,
                astroframe::Samples::U16(samples.clone()),
                &what,
            );
            let (position, size) = unit(&bytes).blocks[0];
            let mut block = bytes.clone();
            block[(position + size / 2) as usize] ^= 1;
            let error = read(&block).expect_err("a flipped block bit");
            assert_eq!(kind(&error), "ChecksumMismatch", "{what}: {error}");
            let at = bytes
                .windows(10)
                .position(|w| w == b" checksum=")
                .expect("a checksum attribute");
            let digit = bytes[at..]
                .iter()
                .position(|&b| b == b':')
                .expect("the digest")
                + at
                + 1;
            let mut attribute = bytes.clone();
            attribute[digit] = if attribute[digit] == b'0' { b'1' } else { b'0' };
            let error = read(&attribute).expect_err("a flipped digest digit");
            assert_eq!(kind(&error), "ChecksumMismatch", "{what}: {error}");
        }
    }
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

/// *Supply does not change bytes* on a compressed block split into subblocks: zlib in
/// subblocks of 10,000 bytes, shuffled and not, in both feed orders. Runs of one sample, one
/// row, 7919 samples, whose 15,838 bytes straddle a subblock boundary, and the rest give the
/// file the image written whole gives.
#[test]
fn supply_does_not_change_bytes_on_a_split_block() {
    let (width, height, channels) = (300u32, 200u32, 3u32);
    let count = (width * height * channels) as usize;
    let samples = ramp(count);
    for shuffle in [false, true] {
        let options = xisf().with_compression(
            Compression::new(Codec::Zlib)
                .with_shuffle(shuffle)
                .with_subblocks(astroframe::Subblocks::Bytes(10_000)),
        );
        let reference = write(
            &options,
            &Document::from(u16_spec(width, height, channels)),
            &[SampleSlice::U16(&samples)],
        );
        let tag = unit(&reference).header;
        assert!(tag.contains(" subblocks=\""), "shuffle {shuffle}: split");
        for order in [FeedOrder::Planar, FeedOrder::RowInterleaved] {
            let document = Document::from(u16_spec(width, height, channels).with_feed_order(order));
            for run in [1usize, width as usize, 7919, count] {
                let plan = options.plan(&document);
                let mut writer = plan.sequential(Vec::new()).expect("opens");
                feed(&mut writer, &samples, order, (width, height, channels), run);
                let bytes = writer.finish().expect("finishes").0;
                assert!(
                    bytes == reference,
                    "shuffle {shuffle}, {order:?}, runs of {run}: the bytes differ"
                );
            }
        }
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
