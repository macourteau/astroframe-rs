//! The oracles of the six write targets that take no copy: `transcode`, `write_structured`,
//! `write_fits_cards`, `write_xisf_text`, `write_xisf_block` and `write_lenient`. The seventh,
//! `copy_lenient`, has its own file.
//!
//! **The oracle is the property test's, not "it did not crash".** Each target hands a document,
//! its options and its samples to [`check`], which runs `tests/common/agree.rs`'s
//! `assert_query_and_write_agree`, the check criterion 27 grades the seeded generator with: the
//! plan is pure, the verdict is the outcome on both sink kinds, and the reread is diffed
//! against `WritePlan::document()` with every difference named by a truthful finding. Around it
//! [`check`] asserts what only a fuzzer's inputs make worth asserting:
//!
//! | Clause | Asserted |
//! | --- | --- |
//! | Errors carry their class | A refused plan's openers fail with the class of its first `Refused` finding's cause |
//! | `Io` comes from the sink or the allocator | The sink here never fails and the counting allocator refuses nothing, so any `Io` from a plan not refused fails the target: that is how a failed internal check is found |
//! | The write half is bounded | `plan`, the writer and `finish` allocate at most `WRITE_MULTIPLE × predicted_output + header_cap` |
//! | FITS header bytes, on the bytes | Whole 2880-byte blocks, an `END` in each header and blanks after it, every byte 0x20 to 0x7E under `Strict`, every record read by the Appendix A classifier when the report conforms |
//! | `ReaderLimits` notes are complete | A plan with no `ReaderLimits` finding rereads, every image, sample and block, under `WriteOptions::limits`, and the last image also through a forward-only source |
//!
//! It names only the crate's public API and the files under `tests/common/`, through the
//! `crate::common` and `crate::alloc` modules each including crate provides, so
//! `tests/fuzz_replay.rs` includes this file by path and replays the committed corpus through
//! it on stable.

#![allow(dead_code)] // each target uses its own entry point

use std::io::{Cursor, Seek, SeekFrom, Write};

use astroframe::{
    Cause, DecodeOptions, Document, Effect, Error, Format, ImageSpec, Keyword, Limits, Reader,
    SampleFormat, Samples, Seekable, WriteOptions, WritePlan, WriteReport,
};

use crate::alloc;
use crate::common::agree::assert_query_and_write_agree;
use crate::common::appendix_a::classify;
use crate::common::roundtrip::Native;
use crate::input::{
    Draw, Input, accumulate_implied, attributes, keyword, limits, options, property,
    property_blocks_bound, write_bound, write_options,
};

/// What [`check`] found, for a replay to grade a seed's expected outcome by.
pub struct Checked {
    /// The plan's report.
    pub report: WriteReport,
    /// The unit written to a sequential sink, empty for a refused plan.
    pub bytes: Vec<u8>,
}

/// The class name of `error`, for assertions and messages.
pub fn class(error: &Error) -> &'static str {
    match error {
        Error::Io(_) => "Io",
        Error::Malformed(_) => "Malformed",
        Error::Unsupported(_) => "Unsupported",
        Error::ChecksumMismatch(_) => "ChecksumMismatch",
        Error::LimitExceeded(_) => "LimitExceeded",
        Error::InvalidRequest(_) => "InvalidRequest",
        _ => "another class",
    }
}

/// The class § Errors → The class of a refused plan gives the first `Refused` finding.
fn refused_class(report: &WriteReport) -> &'static str {
    let first = report
        .findings()
        .iter()
        .find(|f| f.effect() == Effect::Refused)
        .expect("a refused plan has a Refused finding");
    match first.cause() {
        Some(Cause::ReaderLimits) => "LimitExceeded",
        Some(Cause::Invalid | Cause::Converter) => "InvalidRequest",
        _ => "Unsupported",
    }
}

/// The output the plan predicts, the base of the write half's bound: the sample bytes at the
/// written format, and the metadata as the plan's document places it. A keyword or property
/// costs its text and one record of markup or one card where it is written: an XISF unit
/// writes each document keyword under every image, and each image adds a header block.
pub fn predicted_output(plan: &WritePlan) -> usize {
    let document = plan.document();
    let report = plan.report();
    let images = document.images().len().max(1);
    let samples: usize = document
        .images()
        .iter()
        .zip(report.images())
        .map(|(spec, r)| {
            spec.sample_count()
                .saturating_mul(r.written_format().bytes() as usize)
        })
        .sum();
    let keyword =
        |k: &Keyword| 80 + k.name().len() + k.value().len() + k.comment().map_or(0, str::len);
    let property = |p: &astroframe::Property| {
        let value = p.value().as_str().map_or(0, str::len)
            + p.value().as_bytes().map_or(0, |b| b.as_slice().len());
        80 + p.id().len() + value + p.format().map_or(0, str::len) + p.comment().map_or(0, str::len)
    };
    let shared = match report.target() {
        Format::Xisf => images,
        _ => 1,
    };
    let document_text: usize = document.keywords().iter().map(keyword).sum::<usize>() * shared
        + document.properties().iter().map(property).sum::<usize>();
    let image_text: usize = document
        .images()
        .iter()
        .map(|s| {
            2880 + s.keywords().iter().map(keyword).sum::<usize>()
                + s.properties().iter().map(property).sum::<usize>()
        })
        .sum();
    samples
        .saturating_add(document_text)
        .saturating_add(image_text)
        .saturating_add(2880)
}

/// One complete write of `plan` to a `Vec`, every image supplied whole, measured: what the
/// write half allocates.
pub fn measured_write(
    options: &WriteOptions,
    document: &Document,
    samples: &[Samples],
    what: &str,
) -> (WritePlan, Vec<u8>, usize) {
    alloc::reset();
    let plan = options.plan(document);
    if plan.is_refused() {
        let total = alloc::total();
        return (plan, Vec::new(), total);
    }
    let mut writer = plan.sequential(Vec::new()).unwrap_or_else(|e| {
        panic!(
            "{what}: a plan not refused does not open: {}: {e}",
            class(&e)
        )
    });
    for (i, image) in samples.iter().enumerate() {
        if let Err(e) = writer.write_image(image.as_slice()) {
            panic!(
                "{what}: image {i} fails on a sink that did not fail: {}: {e}",
                class(&e)
            );
        }
    }
    let bytes = match writer.finish() {
        Ok((bytes, _)) => bytes,
        Err(e) => panic!(
            "{what}: finish fails on a sink that did not fail: {}: {e}",
            class(&e)
        ),
    };
    let total = alloc::total();
    // Planning is pure (criterion 27 asserts it), so the plan handed back is the one written.
    (options.plan(document), bytes, total)
}

/// The oracle on one document under `options`, image `i` supplied `samples[i]`.
pub fn check(
    options: &WriteOptions,
    document: &Document,
    samples: &[Samples],
    what: &str,
) -> Checked {
    let (plan, bytes, total) = measured_write(options, document, samples, what);
    if plan.is_refused() {
        let want = refused_class(plan.report());
        for got in [
            options.plan(document).sequential(Vec::new()).err(),
            options
                .plan(document)
                .seekable(Cursor::new(Vec::new()))
                .err(),
        ] {
            let got = got.unwrap_or_else(|| panic!("{what}: a refused plan opens"));
            assert_eq!(class(&got), want, "{what}: {got}\n{}", plan.report());
        }
    } else {
        let predicted = predicted_output(&plan);
        assert!(
            total <= write_bound(predicted),
            "{what}: the write allocated {total} bytes for a predicted output of {predicted}, \
             above the {} byte bound. Presume this is a bug in the writer's allocation: name \
             the buffer and show why it is legitimate before touching WRITE_MULTIPLE.",
            write_bound(predicted)
        );
    }
    let native: Vec<Native> = samples.iter().map(|s| Native::from(s.as_slice())).collect();
    let agreed = assert_query_and_write_agree(options, document, &native, what);
    if !plan.is_refused() {
        assert!(agreed == bytes, "{what}: two writes of one plan differ");
        let strict = options.conformance == astroframe::Conformance::Strict;
        if plan.report().target() == Format::Fits {
            fits_bytes(&bytes, strict, plan.report().is_conforming(), what);
        }
        reread_under(&bytes, options.limits, plan.report(), what);
    }
    Checked {
        report: plan.report().clone(),
        bytes,
    }
}

/// FITS header bytes, on the bytes: whole blocks, each header ended by a blank `END` record and
/// blank to its block boundary, printable ASCII alone under `Strict`, and every record
/// classified by Appendix A when the output conforms. A reread cannot see a stray byte in a comment the
/// reader replaces.
fn fits_bytes(bytes: &[u8], strict: bool, conforming: bool, what: &str) {
    const BLOCK: usize = 2880;
    assert_eq!(bytes.len() % BLOCK, 0, "{what}: not whole 2880-byte blocks");
    let mut at = 0;
    let mut hdu = 0;
    while at < bytes.len() {
        let mut integers: Vec<(String, u64)> = Vec::new();
        loop {
            let record = bytes
                .get(at..at + 80)
                .unwrap_or_else(|| panic!("{what}: HDU {hdu}: a header with no END"));
            if strict {
                assert!(
                    record.iter().all(|b| (0x20..=0x7E).contains(b)),
                    "{what}: HDU {hdu}: a byte outside 0x20 to 0x7E under Strict at {at}"
                );
            }
            if conforming && let Err(e) = classify(record) {
                panic!("{what}: HDU {hdu}, byte {at}: Appendix A does not read the record: {e}");
            }
            at += 80;
            let name = String::from_utf8_lossy(&record[..8]).trim_end().to_owned();
            if name == "END" {
                // §4.4.1.1: blanks in bytes 4 to 80, which the classifier, reading such a
                // record as commentary named END, does not hold it to.
                assert!(
                    record[3..].iter().all(|&b| b == b' '),
                    "{what}: HDU {hdu}: the END record is not blank after its name"
                );
                break;
            }
            if &record[8..10] == b"= " {
                let value = String::from_utf8_lossy(&record[10..]);
                let value = value.split('/').next().unwrap_or("").trim();
                if let Ok(v) = value.trim_start_matches(['+', '-']).parse::<u64>() {
                    integers.push((name, v));
                }
            }
        }
        let end = at.div_ceil(BLOCK) * BLOCK;
        assert!(
            bytes[at..end].iter().all(|&b| b == b' '),
            "{what}: HDU {hdu}: the header is not blank after END"
        );
        at = end;
        let integer = |key: &str| integers.iter().find(|(n, _)| n == key).map(|(_, v)| *v);
        let bitpix = integer("BITPIX").unwrap_or_else(|| panic!("{what}: HDU {hdu}: no BITPIX"));
        let naxis = integer("NAXIS").unwrap_or_else(|| panic!("{what}: HDU {hdu}: no NAXIS"));
        let mut length = if naxis == 0 { 0 } else { bitpix / 8 };
        for n in 1..=naxis {
            length *= integer(&format!("NAXIS{n}"))
                .unwrap_or_else(|| panic!("{what}: HDU {hdu}: no NAXIS{n}"));
        }
        at += (length as usize).div_ceil(BLOCK) * BLOCK;
        hdu += 1;
    }
    assert_eq!(
        at,
        bytes.len(),
        "{what}: the last data unit runs past the file"
    );
}

/// A `Read` with no `Seek`, so the reader takes the sequential source.
struct Forward<'a> {
    data: &'a [u8],
    at: usize,
}

impl std::io::Read for Forward<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = (self.data.len() - self.at).min(buf.len());
        buf[..n].copy_from_slice(&self.data[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// The caps-are-complete assertion: a plan with no `ReaderLimits` finding rereads under the
/// limits it was planned with. One direction only, since a note computed from an upper bound
/// may be raised for output that ends under the cap.
///
/// Every image is read, its samples and every property block, through a seekable source; then
/// a forward-only source reads the last image alone, which is the longest skip any read order
/// makes, the one `skipped_block_bytes` bounds.
fn reread_under(bytes: &[u8], limits: Limits, report: &WriteReport, what: &str) {
    if report
        .findings()
        .iter()
        .any(|f| f.cause() == Some(Cause::ReaderLimits))
    {
        return;
    }
    let refused = |e: Error| -> ! {
        panic!(
            "{what}: a plan with no ReaderLimits finding is refused by a reader at its limits: \
             {}: {e}",
            class(&e)
        )
    };
    let options = DecodeOptions::from(limits);
    let mut reader = options
        .seekable(Cursor::new(bytes))
        .unwrap_or_else(|e| refused(e));
    let mut images = 0;
    while reader.next_image().unwrap_or_else(|e| refused(e)) {
        let header = reader.current_header().unwrap_or_else(|e| refused(e));
        if let Some(reason) = header.decline_reason() {
            panic!(
                "{what}: a plan with no ReaderLimits finding is declined at its limits: {reason:?}"
            );
        }
        reader.read_samples().unwrap_or_else(|e| refused(e));
        for p in header.properties().iter() {
            if let Some(block) = p.value().as_block() {
                reader
                    .read_property_block(block)
                    .unwrap_or_else(|e| refused(e));
            }
        }
        images += 1;
    }
    assert_eq!(images, report.images().len(), "{what}: the reread's images");
    let mut reader = options
        .sequential(Forward { data: bytes, at: 0 })
        .unwrap_or_else(|e| refused(e));
    for _ in 0..images {
        assert!(
            reader.next_image().unwrap_or_else(|e| refused(e)),
            "{what}: the forward-only reread ends early"
        );
    }
    if images > 0 {
        reader.read_samples().unwrap_or_else(|e| refused(e));
    }
}

/// Samples for every image of `document`, from `bytes`.
fn samples_for(document: &Document, bytes: &[u8]) -> Vec<Samples> {
    document
        .images()
        .iter()
        .map(|s| crate::input::samples(s.sample_format(), s.sample_count(), bytes))
        .collect()
}

// ------------------------------------------------------------------ transcode

/// The reader that walked the source, kept to fetch the blocks its headers describe.
type Walked<'a> = Option<Reader<Seekable<Cursor<&'a [u8]>>>>;

/// `transcode`: the pipeline a converter tool runs. The input is a file, read under the fuzz
/// `Limits`; each position is described with `push_header` and its blocks fetched, which is the
/// read half; the document is then planned for both targets under options drawn from the bytes
/// before the last, read from the end, and written and reread. Nothing is taken off the front,
/// which is the format signature the seeds start from.
///
/// Returns how many positions the document describes.
pub fn transcode(data: &[u8]) -> usize {
    alloc::reset();
    let mut implied = 0usize;
    // The reader goes out of scope with the read half, before the write; a block rather than
    // `drop`, since a build with no format has a `Reader` that implements no `Drop`.
    let (document, samples) = {
        let (mut document, samples, mut reader) = describe(data, &mut implied);
        fetch(&mut reader, &mut document);
        (document, samples)
    };
    let read = alloc::total();
    let read_bound = property_blocks_bound(data.len()).saturating_add(implied);
    assert!(
        read <= read_bound,
        "transcode: the read half allocated {read} bytes from a {}-byte input, above the \
         {read_bound} byte bound. Presume this is a bug in the allocation, not a bad bound: name \
         the buffer that allocated and show why it is legitimate before touching ALLOC_MULTIPLE.",
        data.len()
    );
    if document.images().is_empty() {
        return 0;
    }
    let tail: Vec<u8> = data[..data.len().saturating_sub(1)]
        .iter()
        .rev()
        .copied()
        .collect();
    for format in [Format::Fits, Format::Xisf] {
        let options = write_options(&mut Input::new(&tail), format, Draw::ForAFile);
        let what = format!("transcode to {format:?}");
        let checked = check(&options, &document, &samples, &what);
        if checked.report.is_refused() {
            assert_ne!(
                refused_class(&checked.report),
                "InvalidRequest",
                "{what}: a file causes InvalidRequest\n{}",
                checked.report
            );
        }
    }
    document.images().len()
}

/// Every position of `data` the reader accepts and whose samples it reads, described with
/// `push_header`; a declined position must fail `push_header` with a decline class, and a
/// described one must not be an `InvalidRequest`. `implied` gathers the destination each read
/// of samples sizes from its geometry, the term `decode_alloc` carries.
fn describe<'a>(data: &'a [u8], implied: &mut usize) -> (Document, Vec<Samples>, Walked<'a>) {
    let mut document = Document::new();
    let mut samples = Vec::new();
    let Ok(mut reader) = options(data).seekable(Cursor::new(data)) else {
        return (document, samples, None);
    };
    while matches!(reader.next_image(), Ok(true)) {
        let Ok(header) = reader.current_header() else {
            break;
        };
        if header.decline_reason().is_some() {
            let mut scratch = Document::new();
            if let Err(e) = scratch.push_header(&header) {
                assert!(
                    e.decline_class().is_some(),
                    "a declined position fails push_header without a decline class: {}: {e}",
                    class(&e)
                );
            }
            continue;
        }
        if let (Some(w), Some(h), Some(c), Some(f)) = (
            header.width(),
            header.height(),
            header.channels(),
            header.sample_format(),
        ) {
            *implied = accumulate_implied(*implied, w, h, c, f.bytes());
        }
        let Ok(read) = reader.read_samples() else {
            continue;
        };
        match document.push_header(&header) {
            Ok(()) => samples.push(read),
            Err(e) => assert!(
                !e.is_invalid_request(),
                "a position the reader accepts fails push_header with InvalidRequest: {e}"
            ),
        }
    }
    (document, samples, Some(reader))
}

/// Every block-valued property of `document` replaced by the bytes `reader` fetches for it, at
/// each scope; one the reader does not hand over keeps its description.
fn fetch(reader: &mut Walked<'_>, document: &mut Document) {
    let Some(reader) = reader else {
        return;
    };
    let mut fetch = |list: &mut [astroframe::Property]| {
        for p in list {
            if let Some(Ok(bytes)) = p.value().as_block().map(|b| reader.read_property_block(b)) {
                *p = p.clone().with_bytes(bytes);
            }
        }
    };
    fetch(document.properties_mut());
    for spec in document.images_mut() {
        fetch(spec.properties_mut());
    }
}

// ------------------------------------------------------------------ write_structured

/// A `Write` and `Seek` sink that fails once it has accepted `fail_at` bytes, every later call
/// failing too.
struct FailingSink {
    inner: Cursor<Vec<u8>>,
    accepted: usize,
    fail_at: Option<usize>,
}

impl Write for FailingSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let room = match self.fail_at {
            Some(at) if self.accepted >= at => {
                return Err(std::io::Error::other("the fuzzed sink fails"));
            }
            Some(at) => (at - self.accepted).min(buf.len()),
            None => buf.len(),
        };
        let n = self.inner.write(&buf[..room])?;
        self.accepted += n;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self.fail_at {
            Some(at) if self.accepted >= at => Err(std::io::Error::other("the fuzzed sink fails")),
            _ => Ok(()),
        }
    }
}

impl Seek for FailingSink {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(to)
    }
}

/// `write_structured`: a description decoded from the input, planned under options drawn from
/// it with every value reachable and small limits, checked by [`check`], then written again in
/// runs whose lengths the input chooses, with deliberate misuse between runs and a sink that
/// fails at a byte the input chooses.
pub fn write_structured(data: &[u8]) -> WriteReport {
    let mut input = Input::new(data);
    let format = input.pick(&[Format::Fits, Format::Xisf]);
    let mut options = write_options(&mut input, format, Draw::Anything);
    if input.flag() {
        options = options.with_limits(crate::input::small_limits(&mut input));
    }
    let document = crate::input::document(&mut input);
    let sample_bytes = input.raw();
    let samples = samples_for(&document, sample_bytes);
    let checked = check(&options, &document, &samples, "write_structured");
    if !checked.report.is_refused() {
        runs(&options, &document, &samples, &checked.bytes, &mut input);
    }
    checked.report
}

/// One misuse between runs, which must be `InvalidRequest` and leave the writer usable.
#[derive(Clone, Copy)]
enum Misuse {
    /// A slice of another sample format.
    Variant,
    /// The next run at an offset one past where it belongs.
    Offset,
    /// A run longer than what the image has left.
    Overlong,
}

/// The write in runs, under misuse and a failing sink. With no failure the unit is the bytes
/// the whole-image write produced on the same sink kind (*Supply does not change bytes*). With
/// one, the first error is `Io`, every later call fails, and the file is not finished.
fn runs(
    options: &WriteOptions,
    document: &Document,
    samples: &[Samples],
    whole: &[u8],
    input: &mut Input<'_>,
) {
    let seekable = input.flag();
    let reference = if seekable {
        let plan = options.plan(document);
        let mut writer = plan
            .seekable(Cursor::new(Vec::new()))
            .expect("a plan not refused opens");
        for image in samples {
            writer.write_image(image.as_slice()).expect("a whole image");
        }
        writer.finish().expect("finish").0.into_inner()
    } else {
        whole.to_vec()
    };
    let fail_at = if input.flag() && !reference.is_empty() {
        Some(usize::from(input.u16()) % reference.len())
    } else {
        None
    };
    let sink = FailingSink {
        inner: Cursor::new(Vec::new()),
        accepted: 0,
        fail_at,
    };
    let plan = options.plan(document);
    let opened = if seekable {
        plan.seekable(sink)
    } else {
        plan.sequential(sink)
    };
    let mut writer = match opened {
        Ok(writer) => writer,
        Err(e) => {
            assert!(
                fail_at.is_some() && e.is_io(),
                "write_structured: an opener fails with {} on a sink that {}: {e}",
                class(&e),
                if fail_at.is_some() {
                    "failed"
                } else {
                    "did not fail"
                }
            );
            return;
        }
    };
    let mut failed = false;
    let mut outcome = |result: astroframe::Result<()>, misuse: bool, what: &str| match result {
        Ok(()) => assert!(
            !failed && !misuse,
            "write_structured: {what} succeeds after a failure or as misuse"
        ),
        Err(e) if failed => {
            let _ = e;
        }
        Err(e) if e.is_io() => {
            assert!(
                fail_at.is_some(),
                "write_structured: {what} is Io on a sink that did not fail: {e}"
            );
            failed = true;
        }
        Err(e) => assert!(
            misuse && e.is_invalid_request(),
            "write_structured: {what} fails with {}: {e}",
            class(&e)
        ),
    };
    for (i, (image, spec)) in samples.iter().zip(document.images()).enumerate() {
        let native = Native::from(image.as_slice());
        // The runs the feed order admits, in its order: the whole image under `Planar`, and
        // under `RowInterleaved` row 0 of each channel in turn, then row 1. A run is a piece
        // of one of these, at its channel-planar offset.
        let (width, height) = (spec.width() as usize, spec.height() as usize);
        let plane = width * height;
        let segments: Vec<(usize, usize)> = match spec.feed_order() {
            astroframe::FeedOrder::RowInterleaved => (0..height)
                .flat_map(|r| {
                    (0..spec.channels() as usize).map(move |c| (c * plane + r * width, width))
                })
                .collect(),
            _ => vec![(0, image.len())],
        };
        for (start, length) in segments {
            let mut offset = start;
            let end = start + length;
            while offset < end {
                if input.below(4) == 3 {
                    let misuse = input.pick(&[Misuse::Variant, Misuse::Offset, Misuse::Overlong]);
                    let result = match misuse {
                        Misuse::Variant => {
                            let other = if image.format() == SampleFormat::U8 {
                                SampleFormat::U16
                            } else {
                                SampleFormat::U8
                            };
                            writer.write_at(offset, Samples::zeroed(other, 1).as_slice())
                        }
                        Misuse::Offset => writer.write_at(
                            offset + 1,
                            native.range(offset, offset + 1).to_samples().as_slice(),
                        ),
                        Misuse::Overlong => writer.write_at(
                            offset,
                            Samples::zeroed(image.format(), end - offset + 1).as_slice(),
                        ),
                    };
                    outcome(
                        result,
                        true,
                        &format!("misuse before image {i} at {offset}"),
                    );
                }
                let len = 1 + input.below(end - offset);
                let run = native.range(offset, offset + len).to_samples();
                outcome(
                    writer.write_at(offset, run.as_slice()),
                    false,
                    &format!("image {i}, run at {offset}"),
                );
                offset += len;
            }
        }
    }
    match writer.finish() {
        Ok((sink, _)) => {
            assert!(!failed, "write_structured: finish succeeds after a failure");
            assert!(
                sink.fail_at.is_none_or(|at| at >= reference.len()),
                "write_structured: a write finished on a sink that failed"
            );
            assert!(
                sink.inner.into_inner() == reference,
                "write_structured: runs and misuse write other bytes than the whole image"
            );
        }
        Err(e) => assert!(
            failed || (fail_at.is_some() && e.is_io()),
            "write_structured: finish fails with {}: {e}",
            class(&e)
        ),
    }
}

// ------------------------------------------------------------------ the text targets

/// A one-sample image, its sample from the input.
fn one_sample(input: &mut Input<'_>) -> ImageSpec {
    ImageSpec::new(1, 1, 1, input.pick(&crate::input::FORMATS)).expect("one sample")
}

/// Keyword tuples, at document or image scope, until the input ends.
fn keyword_tuples(input: &mut Input<'_>, document: &mut Document) {
    for _ in 0..1024 {
        if input.is_empty() {
            break;
        }
        let k = keyword(input);
        match document.images_mut().first_mut() {
            Some(image) if input.flag() => image.keywords_mut().push(k),
            _ => document.keywords_mut().push(k),
        }
    }
}

/// `write_fits_cards`: keyword tuples on a FITS target, which reach card rendering alone:
/// quoting, `CONTINUE` splitting, the `HIERARCH` form, both paddings and the comment rules.
pub fn write_fits_cards(data: &[u8]) -> WriteReport {
    let mut input = Input::new(data);
    let options = write_options(&mut input, Format::Fits, Draw::Anything);
    let mut document = Document::new();
    for _ in 0..1 + input.below(2) {
        document.push(one_sample(&mut input));
    }
    keyword_tuples(&mut input, &mut document);
    let samples = samples_for(&document, data);
    check(&options, &document, &samples, "write_fits_cards").report
}

/// `write_xisf_text`: keyword and property tuples and attribute values on an XISF target, which
/// reach the XML emitter and escaper. The header is parsed by an independent XML parser and
/// every text compared on reread, so a text field the emitter writes and the plan does not bound
/// is found here.
pub fn write_xisf_text(data: &[u8]) -> WriteReport {
    let mut input = Input::new(data);
    let options = write_options(&mut input, Format::Xisf, Draw::Anything);
    let mut document = Document::new();
    let mut image = one_sample(&mut input);
    attributes(&mut input, &mut image);
    document.push(image);
    for _ in 0..1024 {
        if input.is_empty() {
            break;
        }
        let image = input.flag();
        if input.flag() {
            let p = property(&mut input);
            match image {
                true => document.images_mut()[0].properties_mut().push(p),
                false => document.properties_mut().push(p),
            }
        } else {
            let k = keyword(&mut input);
            match image {
                true => document.images_mut()[0].keywords_mut().push(k),
                false => document.keywords_mut().push(k),
            }
        }
    }
    let samples = samples_for(&document, data);
    check(&options, &document, &samples, "write_xisf_text").report
}

/// How many of `write_xisf_block`'s last bytes are its settings.
pub const BLOCK_SETTINGS: usize = 32;

/// `write_xisf_block`: sample bytes, with the block settings taken from the last bytes: byte
/// order, the flip, interleaving, shuffle, every `Subblocks` value, each encoder and level, and
/// the raw fallback, on data adversarial for a compressor.
pub fn write_xisf_block(data: &[u8]) -> WriteReport {
    let split = data.len().saturating_sub(BLOCK_SETTINGS);
    let (bytes, settings) = data.split_at(split);
    let mut input = Input::new(settings);
    let options = write_options(&mut input, Format::Xisf, Draw::Anything);
    let format = input.pick(&crate::input::FORMATS);
    let channels = 1 + input.below(4) as u32;
    let width = 1 + u32::from(input.u16() % 1024);
    let per_row = (width * channels) as usize;
    let available = (bytes.len() / format.bytes() as usize).min(limits().total_samples as usize);
    let height = (available / per_row).max(1) as u32;
    let mut spec = ImageSpec::new(width, height, channels, format).expect("a bounded image");
    if input.flag() {
        spec = spec.with_feed_order(astroframe::FeedOrder::RowInterleaved);
    }
    spec.pixel_storage = Some(input.pick(&[
        astroframe::PixelStorage::Planar,
        astroframe::PixelStorage::Normal,
    ]));
    if input.flag() {
        let table_11 = match format.bytes() {
            4 => 2_147_483_648.0,
            8 => 9_223_372_036_854_775_808.0,
            _ => 32_768.0,
        };
        if let Ok(scaled) = spec.clone().with_fits_scaling(1.0, table_11) {
            spec = scaled;
        }
    }
    if matches!(format, SampleFormat::F32 | SampleFormat::F64) {
        spec.bounds = astroframe::SampleRange::new(0.0, 1.0);
    }
    let mut document = Document::new();
    document.push(spec);
    let samples = samples_for(&document, bytes);
    check(&options, &document, &samples, "write_xisf_block").report
}

/// `write_lenient`: keywords, properties and attributes built from arbitrary text, planned under
/// `Lenient` for each target, written and reread. The oracle fails on a `NonConforming` item
/// that does not reread as stated (the Truthful row) and on output the reader refuses.
///
/// Returns each target's report, in the order FITS, XISF.
pub fn write_lenient(data: &[u8]) -> Vec<WriteReport> {
    let mut reports = Vec::new();
    for format in [Format::Fits, Format::Xisf] {
        let mut input = Input::new(data);
        let options = write_options(&mut input, format, Draw::Anything)
            .with_conformance(astroframe::Conformance::Lenient);
        let mut document = Document::new();
        let mut image = one_sample(&mut input);
        attributes(&mut input, &mut image);
        document.push(image);
        for _ in 0..1024 {
            if input.is_empty() {
                break;
            }
            let image = input.flag();
            match (input.flag(), image) {
                (true, true) => document.images_mut()[0]
                    .properties_mut()
                    .push(property(&mut input)),
                (true, false) => document.properties_mut().push(property(&mut input)),
                (false, true) => document.images_mut()[0]
                    .keywords_mut()
                    .push(keyword(&mut input)),
                (false, false) => document.keywords_mut().push(keyword(&mut input)),
            }
        }
        let samples = samples_for(&document, data);
        let what = format!("write_lenient to {format:?}");
        reports.push(check(&options, &document, &samples, &what).report);
    }
    reports
}
