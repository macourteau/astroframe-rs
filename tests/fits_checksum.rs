//! Criterion 19, *FITS checksums verify*: under `fits_checksum` every HDU the writer hands a sink
//! carries `DATASUM` and `CHECKSUM`, and both are valid for the bytes written, across both sinks,
//! both supplies, the three layouts and the nine sample formats.
//!
//! The checker here shares nothing with the checksum encoder: it splits the file into HDUs from
//! the bytes, sums each in ones' complement itself, and requires all 32 bits set over the whole
//! HDU and the data unit's sum in `DATASUM`. It calls no reader either, since the reader reports
//! both cards as ordinary string keywords and verifies neither; the one test that rereads says so.

#![cfg(all(feature = "write", feature = "fits"))]

mod common;

use std::io::{self, Cursor, Seek, SeekFrom, Write};
use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    Document, Effect, FeedOrder, FitsLayout, FitsStringPadding, Format, ImageSpec, Keyword,
    SampleFormat, SampleSlice, Samples, Subject, WriteOptions, WritePlan, Writer,
};
use common::kind;
use common::sinks::{Appending, Call, FailingCursor, Recording};

const BLOCK: usize = 2880;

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

const LAYOUTS: [FitsLayout; 3] = [
    FitsLayout::Derived,
    FitsLayout::PrimaryImage,
    FitsLayout::Extensions,
];

/// FITS options with a stated creation time, as every test that compares written bytes has.
fn fits() -> WriteOptions {
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    WriteOptions::new(Format::Fits).with_creation_time(time)
}

fn summed() -> WriteOptions {
    fits().with_fits_checksum(true)
}

// ------------------------------------------------------------------ the checker

/// `a + b` with the carry out of bit 31 added back into bit 0 (Appendix J.1).
fn add(a: u32, b: u32) -> u32 {
    let wide = u64::from(a) + u64::from(b);
    ((wide & 0xFFFF_FFFF) + (wide >> 32)) as u32
}

/// The ones' complement sum of `bytes`, a whole number of big-endian 32-bit words.
fn ones(bytes: &[u8]) -> u32 {
    assert_eq!(bytes.len() % 4, 0, "not whole words");
    bytes
        .chunks(4)
        .map(|w| u32::from_be_bytes([w[0], w[1], w[2], w[3]]))
        .fold(0, add)
}

/// One HDU as its bytes lay it out.
struct Hdu<'a> {
    records: Vec<&'a str>,
    header: &'a [u8],
    data: &'a [u8],
}

impl<'a> Hdu<'a> {
    /// The record named `name`, by bytes 1 to 8 and the value indicator.
    fn record(&self, name: &str) -> Option<&'a str> {
        let key = format!("{name:<8}= ");
        self.records.iter().copied().find(|r| r.starts_with(&key))
    }

    /// Bytes 11 to 30 of `name`'s record, trimmed: a fixed-format value.
    fn number(&self, name: &str) -> usize {
        let record = self.record(name).unwrap_or_else(|| panic!("{name}"));
        let text = record[10..30].trim();
        text.parse::<i64>().expect("an integer").unsigned_abs() as usize
    }

    /// The string between the quotes of `name`'s record, trailing blanks kept.
    fn string(&self, name: &str) -> &'a str {
        let record = self.record(name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(&record[10..11], "'", "{record}");
        let close = record[11..].find('\'').expect("a closing quote") + 11;
        &record[11..close]
    }

    fn whole(&self) -> Vec<u8> {
        [self.header, self.data].concat()
    }
}

/// The HDUs of a FITS file: records to `END`, the header to its block, then `|BITPIX| / 8` times
/// the product of the axes, to its block.
fn hdus(bytes: &[u8]) -> Vec<Hdu<'_>> {
    assert_eq!(bytes.len() % BLOCK, 0, "the file is not whole blocks");
    let mut out = Vec::new();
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
        let mut hdu = Hdu {
            records,
            header: &bytes[at..header_end],
            data: &[],
        };
        let naxis = hdu.number("NAXIS");
        let mut length = if naxis == 0 {
            0
        } else {
            hdu.number("BITPIX") / 8
        };
        for n in 1..=naxis {
            length *= hdu.number(&format!("NAXIS{n}"));
        }
        let data_end = header_end + length.div_ceil(BLOCK) * BLOCK;
        hdu.data = &bytes[header_end..data_end];
        out.push(hdu);
        at = data_end;
    }
    out
}

/// Every HDU carries both cards, last before `END` and `DATASUM` first, with no comment and in
/// their final form; `DATASUM` is the data unit's sum as a decimal string, `'0'` with no data;
/// and the whole HDU sums to all ones.
#[track_caller]
fn verify(bytes: &[u8], what: &str) -> usize {
    let hdus = hdus(bytes);
    for (i, hdu) in hdus.iter().enumerate() {
        let n = hdu.records.len();
        assert!(n >= 3, "{what}: HDU {i}");
        let (datasum, checksum) = (hdu.records[n - 3], hdu.records[n - 2]);
        assert!(
            datasum.starts_with("DATASUM = '"),
            "{what}: HDU {i}: {datasum}"
        );
        assert!(
            checksum.starts_with("CHECKSUM= '"),
            "{what}: HDU {i}: {checksum}"
        );
        let named = |name: &str| {
            hdu.records
                .iter()
                .filter(|r| r.starts_with(&format!("{name:<8}")))
                .count()
        };
        assert_eq!(
            (named("DATASUM"), named("CHECKSUM")),
            (1, 1),
            "{what}: HDU {i}"
        );
        // `CHECKSUM` is fixed format, its quotes in bytes 11 and 28, and nothing follows it.
        assert_eq!(&checksum[10..11], "'", "{what}: HDU {i}");
        assert_eq!(&checksum[27..28], "'", "{what}: HDU {i}");
        assert!(checksum[28..].bytes().all(|b| b == b' '), "{what}: HDU {i}");
        let value = hdu.string("CHECKSUM");
        assert!(
            value.len() == 16 && value.bytes().all(|b| b.is_ascii_alphanumeric()),
            "{what}: HDU {i}: CHECKSUM '{value}'"
        );
        let close = datasum[11..].find('\'').expect("quote") + 12;
        assert!(
            datasum[close..].bytes().all(|b| b == b' '),
            "{what}: HDU {i}"
        );
        let stated = hdu.string("DATASUM").trim_end();
        let sum = ones(hdu.data);
        assert_eq!(stated, sum.to_string(), "{what}: HDU {i}: DATASUM");
        if hdu.data.is_empty() {
            assert_eq!(stated, "0", "{what}: HDU {i}");
        }
        assert_eq!(
            ones(&hdu.whole()),
            0xFFFF_FFFF,
            "{what}: HDU {i}: the HDU does not sum to all ones"
        );
    }
    hdus.len()
}

// ------------------------------------------------------------------ writing

/// Samples of `format` with every bit pattern's top bits in play.
fn samples(format: SampleFormat, count: usize, seed: u64) -> Samples {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut words = || (0..count).map(|_| next()).collect::<Vec<u64>>();
    match format {
        SampleFormat::U8 => Samples::U8(words().iter().map(|&w| w as u8).collect()),
        SampleFormat::U16 => Samples::U16(words().iter().map(|&w| w as u16).collect()),
        SampleFormat::U32 => Samples::U32(words().iter().map(|&w| w as u32).collect()),
        SampleFormat::U64 => Samples::U64(words()),
        SampleFormat::I16 => Samples::I16(words().iter().map(|&w| w as i16).collect()),
        SampleFormat::I32 => Samples::I32(words().iter().map(|&w| w as i32).collect()),
        SampleFormat::I64 => Samples::I64(words().iter().map(|&w| w as i64).collect()),
        SampleFormat::F32 => {
            Samples::F32(words().iter().map(|&w| f32::from_bits(w as u32)).collect())
        }
        SampleFormat::F64 => Samples::F64(words().iter().map(|&w| f64::from_bits(w)).collect()),
        other => unreachable!("a format the writer does not take: {other:?}"),
    }
}

/// Samples `from` to `to` of `samples`.
fn part(samples: &Samples, from: usize, to: usize) -> SampleSlice<'_> {
    match samples {
        Samples::U8(v) => SampleSlice::U8(&v[from..to]),
        Samples::U16(v) => SampleSlice::U16(&v[from..to]),
        Samples::U32(v) => SampleSlice::U32(&v[from..to]),
        Samples::U64(v) => SampleSlice::U64(&v[from..to]),
        Samples::I16(v) => SampleSlice::I16(&v[from..to]),
        Samples::I32(v) => SampleSlice::I32(&v[from..to]),
        Samples::I64(v) => SampleSlice::I64(&v[from..to]),
        Samples::F32(v) => SampleSlice::F32(&v[from..to]),
        Samples::F64(v) => SampleSlice::F64(&v[from..to]),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Supply {
    Whole,
    /// Runs of this many samples, in the image's feed order.
    Runs(usize),
}

/// Hands each image's samples to `writer` as `supply` says, in its feed order.
fn feed<W: Write>(writer: &mut Writer<W>, document: &Document, all: &[Samples], supply: Supply) {
    for (spec, samples) in document.images().iter().zip(all) {
        let count = spec.sample_count();
        let Supply::Runs(run) = supply else {
            writer
                .write_image(part(samples, 0, count))
                .expect("the image");
            continue;
        };
        let (width, height) = (spec.width() as usize, spec.height() as usize);
        let mut segments = Vec::new();
        match spec.feed_order() {
            FeedOrder::RowInterleaved => {
                for row in 0..height {
                    for channel in 0..spec.channels() as usize {
                        let at = channel * width * height + row * width;
                        segments.push((at, at + width));
                    }
                }
            }
            _ => segments.push((0, count)),
        }
        for (from, to) in segments {
            let mut at = from;
            while at < to {
                let end = to.min(at + run);
                writer
                    .write_at(at, part(samples, at, end))
                    .expect("the next run");
                at = end;
            }
        }
    }
    assert_eq!(writer.image_index(), None);
}

fn samples_for(document: &Document, seed: u64) -> Vec<Samples> {
    document
        .images()
        .iter()
        .enumerate()
        .map(|(i, spec)| samples(spec.sample_format(), spec.sample_count(), seed + i as u64))
        .collect()
}

fn plan(options: &WriteOptions, document: &Document) -> WritePlan {
    let plan = options.plan(document);
    assert!(!plan.is_refused(), "{}", plan.report());
    plan
}

/// The file `options` writes for `document` on a sink of the kind named, in `supply`.
fn write(
    options: &WriteOptions,
    document: &Document,
    all: &[Samples],
    seekable: bool,
    supply: Supply,
) -> Vec<u8> {
    let plan = plan(options, document);
    let (bytes, report) = if seekable {
        let mut writer = plan.seekable(Cursor::new(Vec::new())).expect("opens");
        feed(&mut writer, document, all, supply);
        let (sink, report) = writer.finish().expect("finishes");
        (sink.into_inner(), report)
    } else {
        let mut writer = plan.sequential(Vec::new()).expect("opens");
        feed(&mut writer, document, all, supply);
        writer.finish().expect("finishes")
    };
    common::appendix_a::assert_conforming_fits_parses(&bytes, &report, "the written file");
    bytes
}

fn image(width: u32, height: u32, channels: u32, format: SampleFormat) -> ImageSpec {
    ImageSpec::new(width, height, channels, format).expect("sizes")
}

/// A document of `count` images of `format` on the 5 × 3 image, the second of three channels,
/// with document keywords or without.
fn document(format: SampleFormat, count: usize, keywords: bool) -> Document {
    let mut document = Document::new();
    for i in 0..count {
        let channels = if i == 1 { 3 } else { 1 };
        let mut spec = image(5, 3, channels, format);
        spec.keywords_mut()
            .push(Keyword::string("OBJECT", "a ramp").with_comment("for the sums"));
        document.push(spec);
    }
    if keywords {
        document
            .keywords_mut()
            .push(Keyword::string("ORIGIN", "fits_checksum"));
    }
    document
}

// ------------------------------------------------------------------ the criterion

/// Both sinks, both supplies, the three layouts and the nine formats, with one, two and three
/// images and document keywords or none: every HDU verifies, and the bytes are the same
/// whatever the sink and the supply.
#[test]
fn fits_checksums_verify() {
    let mut units = 0;
    for format in FORMATS {
        for layout in LAYOUTS {
            for count in 1..=3 {
                for keywords in [false, true] {
                    let document = document(format, count, keywords);
                    let all = samples_for(&document, count as u64);
                    let options = summed().with_fits_layout(layout);
                    let mut first: Option<Vec<u8>> = None;
                    for seekable in [false, true] {
                        for supply in [Supply::Whole, Supply::Runs(4)] {
                            let what = format!(
                                "{format:?}, {layout:?}, {count} images, keywords {keywords}, \
                                 seekable {seekable}, {supply:?}"
                            );
                            let bytes = write(&options, &document, &all, seekable, supply);
                            let hdus = verify(&bytes, &what);
                            let dataless = layout == FitsLayout::Extensions
                                || (layout == FitsLayout::Derived && keywords);
                            assert_eq!(hdus, count + usize::from(dataless), "{what}");
                            match &first {
                                None => first = Some(bytes),
                                Some(f) => assert!(*f == bytes, "{what}: the bytes differ"),
                            }
                            units += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(units, 9 * 3 * 3 * 2 * 4);
}

/// A row-interleaved feed of a three-channel image is accumulated and summed as stored, on
/// both sinks.
#[test]
fn a_row_interleaved_feed_verifies() {
    for format in [SampleFormat::U8, SampleFormat::I16, SampleFormat::F64] {
        let document =
            Document::from(image(7, 5, 3, format).with_feed_order(FeedOrder::RowInterleaved));
        let all = samples_for(&document, 11);
        let reference = write(&summed(), &document, &all, false, Supply::Whole);
        verify(&reference, &format!("{format:?}"));
        for seekable in [false, true] {
            for run in [1, 3, 7] {
                let bytes = write(&summed(), &document, &all, seekable, Supply::Runs(run));
                assert!(
                    bytes == reference,
                    "{format:?}, seekable {seekable}, runs of {run}"
                );
            }
        }
    }
}

/// A data unit whose ones' complement sum carries out of bit 31 on almost every word: `I32`
/// samples alternating `i32::MIN` and `-1`, and runs of `0x7FFFFFFF`, whose sum is checked
/// against the checker's and against a count of the carries it took.
#[test]
fn a_sum_that_carries_repeatedly() {
    let mut values = Vec::new();
    for i in 0..3000 {
        values.push(match i % 3 {
            0 => i32::MIN,
            1 => -1,
            _ => i32::MAX,
        });
    }
    let mut carries = 0;
    let mut total = 0u32;
    for v in &values {
        let (sum, carry) = total.overflowing_add(*v as u32);
        carries += usize::from(carry);
        total = add(total, *v as u32);
        let _ = sum;
    }
    assert!(carries > 1900, "the fixture carries {carries} times");
    let document = Document::from(image(100, 30, 1, SampleFormat::I32));
    let all = [Samples::I32(values)];
    for seekable in [false, true] {
        for supply in [Supply::Whole, Supply::Runs(7)] {
            let bytes = write(&summed(), &document, &all, seekable, supply);
            verify(&bytes, &format!("seekable {seekable}, {supply:?}"));
            let hdu = &hdus(&bytes)[0];
            assert_eq!(hdu.string("DATASUM").trim_end(), total.to_string());
        }
    }
}

/// Runs that end off a 32-bit word boundary: one-byte samples in runs of 7, and two-byte
/// samples in runs of 9, on an image larger than the run buffer, so the sink is handed pieces
/// of the data unit that end inside a word and the sum carries the bytes over. The bytes are
/// those of the whole supply, and they verify.
#[test]
fn runs_that_end_off_a_word_boundary() {
    for (format, run) in [(SampleFormat::U8, 7), (SampleFormat::I16, 9)] {
        let document = Document::from(image(613, 601, 1, format));
        let all = samples_for(&document, 5);
        let reference = write(&summed(), &document, &all, false, Supply::Whole);
        verify(&reference, &format!("{format:?}"));
        let (sink, log) = Recording::new();
        let mut writer = plan(&summed(), &document).seekable(sink).expect("opens");
        feed(&mut writer, &document, &all, Supply::Runs(run));
        writer.finish().expect("finishes");
        let pieces: Vec<usize> = log
            .borrow()
            .calls
            .iter()
            .filter_map(|c| match c {
                Call::Write(n) => Some(*n),
                _ => None,
            })
            .collect();
        assert!(
            pieces.iter().any(|n| n % 4 != 0),
            "{format:?}: every piece ends on a word: {pieces:?}"
        );
        assert!(log.borrow().bytes == reference, "{format:?}, runs of {run}");
    }
}

/// An abandoned seekable write, dropped partway through its second image or cut by a failing
/// sink: the complete HDU's cards verify, and the unfinished HDU's two cards hold blanks
/// between their quotes, sixteen and eight, never the null string.
#[test]
fn an_abandoned_seekable_write_leaves_the_cards_blank() {
    let document = document(SampleFormat::U16, 2, false);
    let all = samples_for(&document, 3);
    let check = |bytes: &[u8], what: &str| {
        let whole = 2 * BLOCK;
        assert!(bytes.len() > whole, "{what}: the second header is out");
        verify(&bytes[..whole], what);
        let record = |name: &str| {
            let at = bytes[whole..whole + BLOCK]
                .chunks(80)
                .position(|r| r.starts_with(name.as_bytes()))
                .expect(name);
            std::str::from_utf8(&bytes[whole + 80 * at..whole + 80 * at + 80])
                .expect("ASCII")
                .to_owned()
        };
        assert_eq!(
            record("DATASUM "),
            format!("{:<80}", "DATASUM = '        '")
        );
        assert_eq!(
            record("CHECKSUM"),
            format!("{:<80}", "CHECKSUM= '                '")
        );
    };
    // Dropped.
    let mut cursor = Cursor::new(Vec::new());
    let mut writer = plan(&summed(), &document)
        .seekable(&mut cursor)
        .expect("opens");
    writer.write_image(part(&all[0], 0, 15)).expect("image 0");
    writer.write_at(0, part(&all[1], 0, 40)).expect("a run");
    drop(writer);
    check(cursor.get_ref(), "dropped");
    // Cut by the sink inside the second data unit.
    // The first HDU, its 160-byte patch, the second header, and 50 bytes of data.
    let mut sink = FailingCursor::after(3 * BLOCK + 160 + 50);
    let mut writer = plan(&summed(), &document)
        .seekable(&mut sink)
        .expect("opens");
    writer.write_image(part(&all[0], 0, 15)).expect("image 0");
    let error = writer
        .write_image(part(&all[1], 0, 45))
        .expect_err("the sink fails");
    assert_eq!(kind(&error), "Io", "{error}");
    check(sink.cursor.get_ref(), "cut");
}

/// A file opened in append mode, as the seekable sink: it accepts the seek to the cards and
/// writes them at its end, so the writer finds it elsewhere after seeking back, and the write
/// is `Io`.
#[test]
fn an_append_mode_file_is_io() {
    let dir = std::env::temp_dir().join(format!("astroframe-checksum-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    let path = dir.join("appended.fits");
    let file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&path)
        .expect("opens for appending");
    let document = document(SampleFormat::U16, 1, false);
    let all = samples_for(&document, 1);
    let mut writer = plan(&summed(), &document).seekable(file).expect("opens");
    let error = writer
        .write_image(part(&all[0], 0, 15))
        .expect_err("appended");
    assert_eq!(kind(&error), "Io", "{error}");
    let later = writer.write_image(part(&all[0], 0, 15));
    assert_eq!(kind(&later.expect_err("poisoned")), "InvalidRequest");
    drop(writer);
    std::fs::remove_dir_all(&dir).expect("removes the scratch directory");
}

/// The same, on a sink in memory that writes at its end whatever the seek; and a sink whose
/// seek fails is `Io` too.
#[test]
fn an_appending_sink_and_a_failed_seek_are_io() {
    let document = document(SampleFormat::U16, 1, false);
    let all = samples_for(&document, 1);
    let mut writer = plan(&summed(), &document)
        .seekable(Appending::default())
        .expect("opens");
    let error = writer
        .write_image(part(&all[0], 0, 15))
        .expect_err("appended");
    assert_eq!(kind(&error), "Io", "{error}");

    /// A cursor whose every seek but `stream_position`'s fails.
    struct NoSeek(Cursor<Vec<u8>>);
    impl Write for NoSeek {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Seek for NoSeek {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            match to {
                SeekFrom::Current(0) => self.0.seek(to),
                _ => Err(io::Error::other("this sink does not seek")),
            }
        }
    }
    let mut writer = plan(&summed(), &document)
        .seekable(NoSeek(Cursor::new(Vec::new())))
        .expect("opens");
    let error = writer
        .write_image(part(&all[0], 0, 15))
        .expect_err("no seek");
    assert_eq!(kind(&error), "Io", "{error}");
}

/// On a seekable sink each image's header goes out with both cards blank, its samples stream
/// as they arrive, and when the last arrives the writer writes the fill, seeks to the two cards,
/// writes their 160 bytes as one write, and seeks back to the end of the data unit. A data-less
/// primary is complete at open, so its cards are final and it costs no seek.
#[test]
fn a_seekable_sink_streams_and_patches_the_two_cards() {
    let document = document(SampleFormat::U16, 2, true);
    let all = samples_for(&document, 9);
    let (sink, log) = Recording::new();
    let mut writer = plan(&summed(), &document).seekable(sink).expect("opens");
    assert_eq!(
        log.borrow().bytes.len(),
        2 * BLOCK,
        "the primary and a header"
    );
    verify(
        &log.borrow().bytes[..BLOCK],
        "the data-less primary at open",
    );
    let blank = |bytes: &[u8]| {
        let text = std::str::from_utf8(bytes).expect("ASCII");
        text.contains("DATASUM = '        '") && text.contains("CHECKSUM= '                '")
    };
    assert!(blank(&log.borrow().bytes[BLOCK..2 * BLOCK]));
    writer.write_at(0, part(&all[0], 0, 7)).expect("a run");
    assert_eq!(log.borrow().bytes.len(), 2 * BLOCK, "a run is held");
    let calls = log.borrow().calls.len();
    writer.write_at(7, part(&all[0], 7, 15)).expect("the rest");
    let datasum = log.borrow().bytes[BLOCK..2 * BLOCK]
        .chunks(80)
        .position(|r| r.starts_with(b"DATASUM "))
        .expect("DATASUM");
    let at = (BLOCK + 80 * datasum) as u64;
    assert_eq!(
        log.borrow().calls[calls..],
        [
            Call::Write(BLOCK),
            Call::Seek(SeekFrom::Start(at)),
            Call::Write(160),
            Call::Seek(SeekFrom::Current(3 * BLOCK as i64 - at as i64 - 160)),
        ]
    );
    verify(&log.borrow().bytes, "two HDUs");
    feed_rest(&mut writer, &all[1]);
    let (_, report) = writer.finish().expect("finishes");
    assert_eq!(report.bytes_written(), Some(5 * BLOCK as u64));
    let bytes = log.borrow().bytes.clone();
    assert_eq!(verify(&bytes, "the file"), 3);
    let seeks = log
        .borrow()
        .calls
        .iter()
        .filter(|c| matches!(c, Call::Seek(_)))
        .count();
    assert_eq!(
        seeks,
        1 + 2 * 2,
        "stream_position, then two seeks per image HDU"
    );
}

fn feed_rest<W: Write>(writer: &mut Writer<W>, samples: &Samples) {
    writer
        .write_image(part(samples, 0, samples.len()))
        .expect("the image");
}

/// On a sequential sink each image's data unit is held while it is summed: nothing of the HDU
/// reaches the sink until its last sample, and then the complete header and the data unit, each
/// as one write. A whole image goes the same road as runs: no hashing pass ahead of a streaming
/// one, which on an image larger than the run buffer would hand the sink several pieces.
#[test]
fn a_sequential_sink_holds_each_data_unit_whole() {
    let mut document = Document::from(image(601, 600, 1, SampleFormat::U16));
    document
        .keywords_mut()
        .push(Keyword::string("ORIGIN", "held"));
    let all = samples_for(&document, 2);
    let data: usize = 601 * 600 * 2;
    let unit = data.div_ceil(BLOCK) * BLOCK;
    let mut calls_of = Vec::new();
    for supply in [Supply::Whole, Supply::Runs(1000)] {
        let (sink, log) = Recording::new();
        let mut writer = plan(&summed(), &document).sequential(sink).expect("opens");
        assert_eq!(
            log.borrow().bytes.len(),
            BLOCK,
            "the data-less primary alone"
        );
        if let Supply::Runs(_) = supply {
            writer.write_at(0, part(&all[0], 0, 1000)).expect("a run");
            writer
                .write_at(1000, part(&all[0], 1000, 300_000))
                .expect("runs");
            assert_eq!(log.borrow().bytes.len(), BLOCK, "the data unit is held");
            writer
                .write_at(300_000, part(&all[0], 300_000, 360_600))
                .expect("the last");
        } else {
            writer
                .write_image(part(&all[0], 0, 360_600))
                .expect("whole");
        }
        let calls = log.borrow().calls.clone();
        assert_eq!(
            calls,
            [
                Call::Write(BLOCK),
                Call::Write(BLOCK),
                Call::Write(data),
                Call::Write(unit - data),
            ],
            "{supply:?}"
        );
        let (_, report) = writer.finish().expect("finishes");
        assert_eq!(log.borrow().calls[calls.len()..], [Call::Flush]);
        assert_eq!(report.bytes_written(), Some((2 * BLOCK + unit) as u64));
        verify(&log.borrow().bytes, &format!("{supply:?}"));
        calls_of.push(calls);
    }
}

/// `WriteOptions::write` is the forward-only form whatever its sink: on a seekable sink under
/// `fits_checksum` it holds the data unit as a sequential sink does, and never seeks.
#[test]
fn write_holds_what_a_sequential_sink_holds_on_a_seekable_sink() {
    let document = document(SampleFormat::F32, 1, false);
    let all = samples_for(&document, 4);
    let (sink, log) = Recording::new();
    summed()
        .write(sink, &document, part(&all[0], 0, 15))
        .expect("writes");
    let calls = log.borrow().calls.clone();
    assert_eq!(
        calls,
        [
            Call::Write(BLOCK),
            Call::Write(60),
            Call::Write(BLOCK - 60),
            Call::Flush,
        ]
    );
    verify(&log.borrow().bytes, "write");
    let residency = plan(&summed(), &document)
        .residency(astroframe::SinkKind::Sequential, astroframe::Supply::Whole);
    assert!(
        matches!(residency, astroframe::Residency::Image { .. }),
        "{residency:?}"
    );
}

/// The writer computes its own cards: a caller's `CHECKSUM` and `DATASUM` copies, stale or
/// not, are never the values written, under the setting or without it, and each is one `Note`.
#[test]
fn a_callers_cards_are_never_the_values_written() {
    let mut spec = image(5, 3, 1, SampleFormat::U16);
    spec.keywords_mut()
        .push(Keyword::string("CHECKSUM", "ZZZZZZZZZZZZZZZZ"));
    spec.keywords_mut().push(Keyword::string("DATASUM", "1234"));
    let document = Document::from(spec);
    let all = samples_for(&document, 6);
    for checksum in [false, true] {
        let options = fits().with_fits_checksum(checksum);
        let plan = plan(&options, &document);
        let notes = plan
            .report()
            .findings()
            .iter()
            .filter(|f| matches!(f.subject(), Subject::Keyword(k) if k.name().ends_with("SUM")))
            .filter(|f| f.effect() == Effect::Note)
            .count();
        assert_eq!(notes, 2, "fits_checksum = {checksum}");
        let bytes = write(&options, &document, &all, true, Supply::Whole);
        let text = String::from_utf8_lossy(&bytes[..BLOCK]).into_owned();
        assert!(!text.contains("ZZZZ") && !text.contains("'1234"));
        if checksum {
            verify(&bytes, "with the setting");
        } else {
            assert!(!text.contains("CHECKSUM") && !text.contains("DATASUM"));
        }
    }
}

/// Criterion 48 for `fits_checksum`: with the two cards removed from each header, the output
/// written with the setting and the output written without it are identical, record by record
/// and data unit by data unit. Two writes of one document under one plan are identical: no
/// clock is read for the cards.
#[test]
fn the_setting_changes_only_the_two_cards() {
    let records = |bytes: &[u8]| -> Vec<(Vec<String>, Vec<u8>)> {
        hdus(bytes)
            .iter()
            .map(|h| {
                let kept = h
                    .records
                    .iter()
                    .filter(|r| !r.starts_with("DATASUM ") && !r.starts_with("CHECKSUM"))
                    .map(|r| (*r).to_owned())
                    .collect();
                (kept, h.data.to_vec())
            })
            .collect()
    };
    for format in FORMATS {
        for layout in LAYOUTS {
            for padding in [FitsStringPadding::Eight, FitsStringPadding::Natural] {
                let document = document(format, 2, true);
                let all = samples_for(&document, 8);
                let without = fits()
                    .with_fits_layout(layout)
                    .with_fits_string_padding(padding);
                let with = without.clone().with_fits_checksum(true);
                let plain = write(&without, &document, &all, true, Supply::Whole);
                let sums = write(&with, &document, &all, true, Supply::Whole);
                let again = write(&with, &document, &all, true, Supply::Whole);
                assert!(sums == again, "{format:?}, {layout:?}: two writes differ");
                assert_eq!(records(&plain), records(&sums), "{format:?}, {layout:?}");
                assert!(!String::from_utf8_lossy(&plain).contains("CHECKSUM"));
            }
        }
    }
}

/// A header the two cards carry across a block boundary: 33 records of the caller's beside the
/// mandatory ones put `DATASUM` and `CHECKSUM` in the second block, and the HDU still verifies.
#[test]
fn the_cards_may_open_a_header_block() {
    for extra in 25..32 {
        let mut spec = image(5, 3, 1, SampleFormat::I16);
        for k in 0..extra {
            spec.keywords_mut()
                .push(Keyword::literal(&format!("KEY{k}"), "1"));
        }
        let document = Document::from(spec);
        let all = samples_for(&document, extra as u64);
        for seekable in [false, true] {
            let bytes = write(&summed(), &document, &all, seekable, Supply::Whole);
            verify(&bytes, &format!("{extra} keywords, seekable {seekable}"));
        }
    }
}

/// The cards are patched relative to where the sink stood when the writer was built: 1000
/// bytes ahead of the unit are untouched, the unit is the one a fresh sink gets, and bytes the
/// sink holds past the unit's end are still there.
#[test]
fn the_patch_is_relative_to_where_the_sink_began() {
    let document = document(SampleFormat::U16, 2, true);
    let all = samples_for(&document, 21);
    let alone = write(&summed(), &document, &all, true, Supply::Whole);
    let before: Vec<u8> = (0..1000).map(|i| (i % 251) as u8).collect();
    let mut held = before.clone();
    held.extend(std::iter::repeat_n(0xA5u8, alone.len() + 777));
    let mut cursor = Cursor::new(held);
    cursor.seek(SeekFrom::Start(1000)).expect("seeks");
    let mut writer = plan(&summed(), &document)
        .seekable(&mut cursor)
        .expect("opens");
    feed(&mut writer, &document, &all, Supply::Runs(5));
    writer.finish().expect("finishes");
    let bytes = cursor.into_inner();
    assert_eq!(bytes[..1000], before[..]);
    assert!(bytes[1000..1000 + alone.len()] == alone[..]);
    assert!(bytes[1000 + alone.len()..].iter().all(|&b| b == 0xA5));
    verify(&bytes[1000..1000 + alone.len()], "after 1000 bytes");
}

/// `DATASUM` follows the string padding like any string card: a data-less primary's `'0'` is
/// padded to eight characters inside its quotes under `Eight` and written as it is under
/// `Natural`. `CHECKSUM`, sixteen characters, is the same under both.
#[test]
fn datasum_follows_the_string_padding() {
    let document = document(SampleFormat::U8, 1, true);
    let all = samples_for(&document, 13);
    for (padding, want) in [
        (FitsStringPadding::Eight, "DATASUM = '0       '"),
        (FitsStringPadding::Natural, "DATASUM = '0'"),
    ] {
        let options = summed().with_fits_string_padding(padding);
        for seekable in [false, true] {
            let bytes = write(&options, &document, &all, seekable, Supply::Whole);
            verify(&bytes, &format!("{padding:?}"));
            let primary = &hdus(&bytes)[0];
            assert_eq!(
                primary.record("DATASUM"),
                Some(format!("{want:<80}").as_str())
            );
        }
    }
}

/// The reader reports both cards as string keywords with the values written, and verifies
/// neither: a file whose data unit no longer matches its `DATASUM` decodes as before.
#[cfg(feature = "read")]
#[test]
fn the_reader_reports_both_cards_and_verifies_neither() {
    use astroframe::{Reader, ValueKind};
    let document = document(SampleFormat::U16, 1, false);
    let all = samples_for(&document, 12);
    let bytes = write(&summed(), &document, &all, true, Supply::Whole);
    let datasum = hdus(&bytes)[0].string("DATASUM").trim_end().to_owned();
    let checksum = hdus(&bytes)[0].string("CHECKSUM").to_owned();
    let mut broken = bytes.clone();
    let data = broken.len() - BLOCK;
    broken[data] ^= 0x01;
    for file in [bytes, broken] {
        let mut reader = Reader::sequential(Cursor::new(&file)).expect("reads");
        assert!(reader.next_image().expect("advances"));
        let header = reader.current_header().expect("a header").clone();
        let card = |name: &str| {
            header
                .keywords()
                .iter()
                .find(|k| k.name() == name)
                .map(|k| (k.value().to_owned(), k.value_kind()))
        };
        assert_eq!(
            card("DATASUM"),
            Some((datasum.clone(), ValueKind::CharacterString))
        );
        assert_eq!(
            card("CHECKSUM"),
            Some((checksum.clone(), ValueKind::CharacterString))
        );
        reader.read_samples().expect("decodes");
    }
}
