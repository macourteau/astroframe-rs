//! The writer on a FITS target, graded without a reader: the openers and the one-call forms
//! over refused and admitted plans, the state machine and what each call hands the sink, the
//! two sink kinds, a failing sink at every write site, supply and feed order against the bytes,
//! and a panic in attached code. The bytes the writer lays out are graded in
//! `tests/fits_write_decisions.rs`, and the checks of station 3 one by one in
//! `tests/write_validation.rs`.

#![cfg(all(feature = "write", feature = "fits"))]

mod common;

use std::io::{self, Cursor, Seek, SeekFrom, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use astroframe::{
    Cause, Conversion, Document, Effect, FeedOrder, Format, ImageSpec, Keyword, SampleConverter,
    SampleFormat, SampleSlice, Subject, WriteOptions, WritePlan, WriteReport, Writer,
};
use common::kind;
use common::roundtrip::fits_pair;
use common::sinks::{Call, Failing, FailingCursor, Recording, Stalled};

const POISONED: &str = "invalid request: this writer failed earlier and cannot continue";

fn fits() -> WriteOptions {
    WriteOptions::new(Format::Fits)
}

fn u16_spec(width: u32, height: u32, channels: u32) -> ImageSpec {
    ImageSpec::new(width, height, channels, SampleFormat::U16).expect("sizes")
}

/// The 5 × 3 image of the test matrix.
fn small() -> Document {
    Document::from(u16_spec(5, 3, 1))
}

fn ramp(n: usize) -> Vec<u16> {
    (0..n).map(|i| (i * 7919 + 3) as u16).collect()
}

/// A path in a directory of its own under the system temporary directory, removed with it.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("astroframe-writer-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        Scratch(dir)
    }

    fn path(&self, file: &str) -> PathBuf {
        self.0.join(file)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ------------------------------------------------------------------ refused plans

/// Plans refused for different reasons, each with the class its openers must return.
fn refusals() -> Vec<(&'static str, WriteOptions, Document, &'static str)> {
    let fractional = Document::from(u16_spec(5, 3, 1).with_fits_scaling(0.5, 7.0).expect("pair"));
    let integral = Document::from(u16_spec(5, 3, 1).with_fits_scaling(1.0, 7.0).expect("pair"));
    let table_11 = Document::from(
        u16_spec(5, 3, 1)
            .with_fits_scaling(1.0, 32768.0)
            .expect("pair"),
    );
    let declined = fits().with_sample_converter(SampleConverter::new("decliner", |_, _| {
        Conversion::decline("never")
    }));
    let broken = fits().with_sample_converter(SampleConverter::new("broken", |_, _| {
        Conversion::map(|v: f32| v)
    }));
    let mut cases = vec![
        (
            "U16 beside a fractional pair",
            fits(),
            fractional,
            "InvalidRequest",
        ),
        (
            "U16 beside an integral pair",
            fits(),
            integral,
            "InvalidRequest",
        ),
        (
            "U16 beside the Table 11 pair",
            fits(),
            table_11,
            "InvalidRequest",
        ),
        ("a declined image", declined, small(), "Unsupported"),
        (
            "a map over the wrong type",
            broken,
            small(),
            "InvalidRequest",
        ),
    ];
    for (what, converter) in converters_that_refuse() {
        cases.push((
            what,
            fits().with_metadata_converter(what, converter),
            small(),
            "InvalidRequest",
        ));
    }
    cases
}

type MetadataFn = fn(&mut Document, &astroframe::ConvertContext);

/// Metadata converters that change what the plan has already laid out: each is one
/// `Refused`, `Converter`, `Subject::Document` finding.
fn converters_that_refuse() -> Vec<(&'static str, MetadataFn)> {
    vec![
        ("adds an image", |d, _| d.push(u16_spec(5, 3, 1))),
        ("removes an image", |d, _| *d = Document::new()),
        ("changes the geometry", |d, _| {
            d.images_mut()[0] = u16_spec(3, 5, 1)
        }),
        ("changes the sample format", |d, _| {
            d.images_mut()[0] = ImageSpec::new(5, 3, 1, SampleFormat::I16).expect("sizes")
        }),
        ("changes the scaling", |d, _| {
            let spec = ImageSpec::new(5, 3, 1, SampleFormat::I16).expect("sizes");
            d.images_mut()[0] = spec.with_fits_scaling(2.0, 0.0).expect("pair");
        }),
        ("changes the feed order", |d, _| {
            let spec = d.images()[0]
                .clone()
                .with_feed_order(FeedOrder::RowInterleaved);
            d.images_mut()[0] = spec;
        }),
    ]
}

/// Every opener, `write` and `write_file` return the refused plan's class, with no call on a
/// recording sink and no file at the path, an existing file left whole.
#[test]
fn a_refused_plan_touches_nothing() {
    let scratch = Scratch::new("refused");
    for (what, options, document, class) in refusals() {
        let plan = options.plan(&document);
        assert!(plan.is_refused(), "{what}: {}", plan.report());
        let samples = ramp(15);
        for seekable in [false, true] {
            let (sink, log) = Recording::new();
            let plan = options.plan(&document);
            let error = if seekable {
                plan.seekable(sink).map(drop)
            } else {
                plan.sequential(sink).map(drop)
            }
            .expect_err(what);
            assert_eq!(
                kind(&error),
                class,
                "{what}, seekable = {seekable}: {error}"
            );
            assert_eq!(log.borrow().calls, [], "{what}, seekable = {seekable}");
        }
        let (sink, log) = Recording::new();
        let error = options
            .write(sink, &document, SampleSlice::U16(&samples))
            .expect_err(what);
        assert_eq!(kind(&error), class, "{what}, write: {error}");
        assert_eq!(log.borrow().calls, [], "{what}, write");

        let path = scratch.path("refused.fits");
        let error = options.plan(&document).create(&path).expect_err(what);
        assert_eq!(kind(&error), class, "{what}, create");
        assert!(!path.exists(), "{what}: create left a file");
        let error = options
            .write_file(&path, &document, SampleSlice::U16(&samples))
            .expect_err(what);
        assert_eq!(kind(&error), class, "{what}, write_file");
        assert!(!path.exists(), "{what}: write_file left a file");

        let kept = scratch.path("kept.fits");
        std::fs::write(&kept, b"the caller's bytes").expect("a file");
        options.plan(&document).create(&kept).expect_err(what);
        options
            .write_file(&kept, &document, SampleSlice::U16(&samples))
            .expect_err(what);
        assert_eq!(
            std::fs::read(&kept).expect("kept"),
            b"the caller's bytes",
            "{what}"
        );
    }
}

#[test]
fn a_metadata_converter_that_changes_the_layout_is_one_converter_finding() {
    for (what, converter) in converters_that_refuse() {
        let plan = fits()
            .with_metadata_converter(what, converter)
            .plan(&small());
        let refused: Vec<_> = plan
            .report()
            .findings()
            .iter()
            .filter(|f| f.effect() == Effect::Refused)
            .map(|f| (f.cause(), f.subject() == Subject::Document))
            .collect();
        assert_eq!(
            refused,
            [(Some(Cause::Converter), true)],
            "{what}: {}",
            plan.report()
        );
        assert_eq!(
            kind(&plan.sequential(Vec::new()).expect_err(what)),
            "InvalidRequest"
        );
    }
}

/// `write` and `write_file` take one image: none and two are `InvalidRequest`, with no call on
/// the sink and no file.
#[test]
fn the_one_call_forms_take_exactly_one_image() {
    let scratch = Scratch::new("one-image");
    let mut two = small();
    two.push(u16_spec(5, 3, 1));
    for document in [Document::new(), two] {
        let (sink, log) = Recording::new();
        let error = fits()
            .write(sink, &document, SampleSlice::U16(&ramp(15)))
            .expect_err("not one image");
        assert_eq!(kind(&error), "InvalidRequest", "{error}");
        assert_eq!(log.borrow().calls, []);
        let path = scratch.path("one.fits");
        let error = fits()
            .write_file(&path, &document, SampleSlice::U16(&ramp(15)))
            .expect_err("not one image");
        assert_eq!(kind(&error), "InvalidRequest", "{error}");
        assert!(!path.exists());
    }
}

/// The refusal comes before the one-image check: a refused plan of two images has the plan's
/// class.
#[test]
fn the_refusal_check_comes_before_the_one_image_check() {
    let mut document = Document::from(u16_spec(5, 3, 1).with_fits_scaling(0.5, 0.0).expect("pair"));
    document.push(u16_spec(5, 3, 1));
    let declined = fits().with_sample_converter(SampleConverter::new("decliner", |_, _| {
        Conversion::decline("never")
    }));
    let error = declined
        .write(Vec::new(), &document, SampleSlice::U16(&ramp(15)))
        .expect_err("refused");
    assert_eq!(kind(&error), "Unsupported", "{error}");
}

/// A plan that loses metadata and refuses nothing opens and completes.
#[test]
fn a_lossy_plan_that_refuses_nothing_writes() {
    let mut spec = u16_spec(5, 3, 1);
    spec.properties_mut().push(astroframe::Property::new(
        "Own:Note",
        astroframe::PropertyType::String,
        "x",
    ));
    let document = Document::from(spec);
    let plan = fits().plan(&document);
    assert!(
        !plan.is_refused() && !plan.metadata_lossless(),
        "{}",
        plan.report()
    );
    let (bytes, report) = fits()
        .write(Vec::new(), &document, SampleSlice::U16(&ramp(15)))
        .expect("writes");
    assert_eq!(bytes.len(), 5760);
    assert!(!report.metadata_lossless());
}

// ------------------------------------------------------------------ the shapes of the API

/// The usage sketches compile and work as written.
#[test]
fn the_usage_sketches_work() -> astroframe::Result<()> {
    let scratch = Scratch::new("sketches");
    let light = scratch.path("light.fits");
    // (a)
    let mut spec = ImageSpec::new(4096, 2160, 1, SampleFormat::U16)?;
    spec.keywords_mut()
        .push(Keyword::literal("EXPTIME", "300.0").with_comment("[s] exposure"));
    let pixels = vec![0u16; 4096 * 2160];
    let (file, report) = WriteOptions::new(Format::Fits).write_file(
        &light,
        &Document::from(spec),
        SampleSlice::U16(&pixels),
    )?;
    assert!(report.is_lossless());
    assert_eq!(
        file.metadata()?.len(),
        report.bytes_written().expect("finished")
    );
    // (d)
    let options = fits();
    let document = small();
    let mut writer = options
        .plan(&document)
        .require_lossless()?
        .seekable(Cursor::new(Vec::new()))?;
    writer.write_image(SampleSlice::U16(&ramp(15)))?;
    let (cursor, _) = writer.finish()?;
    // The strict form over a path.
    let path = scratch.path("strict.fits");
    let mut writer = options.plan(&document).require_lossless()?.create(&path)?;
    writer.write_image(SampleSlice::U16(&ramp(15)))?;
    writer.finish()?;
    assert_eq!(std::fs::read(&path).expect("written"), cursor.into_inner());
    Ok(())
}

/// Sketches (f) and (c) as written: images from scratch with document-scope metadata and
/// opaque caller data, written to a file; then a streamed same-format copy of that file, its
/// property blocks fetched first. The copy rereads with the block's bytes and every sample.
#[cfg(all(feature = "xisf", feature = "read"))]
#[test]
fn the_xisf_usage_sketches_work() -> astroframe::Result<()> {
    use astroframe::{
        BlockBytes, BlockDimensions, ByteOrder, Conformance, Property, PropertyType, Reader,
        Samples,
    };
    struct Frame {
        spec: ImageSpec,
        samples: Samples,
    }
    let scratch = Scratch::new("xisf-sketches");
    let (path, src, dst) = (
        scratch.path("frames.xisf"),
        scratch.path("frames.xisf"),
        scratch.path("copy.xisf"),
    );
    let frames = [
        Frame {
            spec: ImageSpec::new(5, 3, 1, SampleFormat::U16)?,
            samples: Samples::U16(ramp(15)),
        },
        Frame {
            spec: ImageSpec::new(4, 2, 1, SampleFormat::U16)?,
            samples: Samples::U16((0..8).map(|v| v * 1000).collect()),
        },
    ];
    let blob: Vec<u8> = (0..40).collect();
    let length = blob.len() as u64;
    // (f)
    let mut document = Document::new();
    document
        .keywords_mut()
        .push(Keyword::string("OBSERVER", "..."));
    frames
        .iter()
        .for_each(|frame| document.push(frame.spec.clone()));
    let state = BlockBytes::new(blob, BlockDimensions::Vector { length }, ByteOrder::Little);
    document.images_mut()[0]
        .properties_mut()
        .push(Property::block(
            "Pipeline:State",
            PropertyType::UI8Vector,
            state.clone(),
        ));
    let mut writer = WriteOptions::new(Format::Xisf)
        .plan(&document)
        .create(&path)?;
    for frame in &frames {
        writer.write_image(frame.samples.as_slice())?;
    }
    writer.finish()?;
    // (c)
    let (mut headers, mut document) = (Reader::open(&src)?, Document::new());
    while headers.next_image()? {
        document.push_header(&headers.current_header()?)?;
    }
    headers.read_property_blocks(document.properties_mut())?;
    for image in document.images_mut() {
        headers.read_property_blocks(image.properties_mut())?;
    }
    let options = WriteOptions::new(Format::Xisf).with_conformance(Conformance::Lenient);
    let (mut reader, mut writer) = (Reader::open(&src)?, options.plan(&document).create(&dst)?);
    while reader.next_image()? {
        let mut chunks = reader.chunks();
        while let Some(chunk) = chunks.next_chunk()? {
            writer.write_at(chunk.range().start, chunk.samples())?;
        }
    }
    writer.finish()?.0.sync_all()?;
    // Each file rereads as the frames, the block by its bytes.
    for path in [&src, &dst] {
        let mut copy = Reader::open(path)?;
        for (i, frame) in frames.iter().enumerate() {
            assert!(copy.next_image()?, "image {i}");
            let header = copy.current_header()?;
            let mut list: Vec<_> = header.properties().iter().cloned().collect();
            copy.read_property_blocks(&mut list)?;
            let fetched: Vec<_> = list.iter().filter_map(|p| p.value().as_bytes()).collect();
            match i {
                0 => assert_eq!(fetched, [&state], "{}", path.display()),
                _ => assert!(fetched.is_empty()),
            }
            assert!(copy.read_samples()? == frame.samples, "image {i}");
        }
        assert!(!copy.next_image()?);
    }
    Ok(())
}

fn send_sync<T: Send + Sync>() {}

/// The write types cross threads, and a writer is exactly as `Send` and `Sync` as its sink.
#[test]
fn the_write_types_cross_threads() {
    send_sync::<ImageSpec>();
    send_sync::<Document>();
    send_sync::<WriteOptions>();
    send_sync::<SampleConverter>();
    send_sync::<WritePlan>();
    send_sync::<WriteReport>();
    send_sync::<astroframe::Finding>();
    send_sync::<Writer<Vec<u8>>>();
    send_sync::<Writer<std::fs::File>>();
    send_sync::<Writer<&mut Vec<u8>, astroframe::NoObserver>>();
}

/// `Debug` asks nothing of the sink: a writer over `&mut dyn Write` prints its sink kind, its
/// image and what that image still needs.
#[test]
fn a_writers_debug_needs_nothing_of_its_sink() {
    let mut out = Vec::new();
    let sink: &mut dyn Write = &mut out;
    let writer = fits().plan(&small()).sequential(sink).expect("opens");
    let text = format!("{writer:?}");
    assert!(text.contains("Sequential"), "{text}");
    assert!(text.contains("Some(0)"), "{text}");
    assert!(text.contains("15"), "{text}");
    let writer = fits()
        .plan(&small())
        .seekable(Cursor::new(Vec::new()))
        .expect("opens");
    assert!(format!("{writer:?}").contains("Seekable"));
}

// ------------------------------------------------------------------ the state machine

/// From `Ready(0)` through runs and whole images to `Complete`: `image_index` and `remaining`
/// at each step, the writer advancing by itself, and the report the plan's until `finish`.
#[test]
fn the_writer_walks_its_states() {
    let mut document = Document::from(u16_spec(5, 3, 1));
    document.push(ImageSpec::new(2, 2, 3, SampleFormat::F32).expect("sizes"));
    let plan = fits().plan(&document);
    let planned = plan.report().clone();
    let mut writer = plan.sequential(Vec::new()).expect("opens");
    assert!(!writer.is_seekable());
    assert_eq!((writer.image_index(), writer.remaining()), (Some(0), 15));
    assert_eq!(writer.report().bytes_written(), None);
    assert_eq!(format!("{:?}", writer.report()), format!("{planned:?}"));
    writer
        .write_at(0, SampleSlice::U16(&ramp(15)[..4]))
        .expect("a run");
    assert_eq!((writer.image_index(), writer.remaining()), (Some(0), 11));
    writer
        .write_at(4, SampleSlice::U16(&ramp(15)[4..]))
        .expect("the rest");
    assert_eq!((writer.image_index(), writer.remaining()), (Some(1), 12));
    writer
        .write_image(SampleSlice::F32(&[0.5; 12]))
        .expect("image 1");
    assert_eq!((writer.image_index(), writer.remaining()), (None, 0));
    assert_eq!(writer.report().bytes_written(), None);
    let (bytes, report) = writer.finish().expect("finishes");
    assert_eq!(report.bytes_written(), Some(bytes.len() as u64));
    assert_eq!(bytes.len(), 4 * 2880);
    // The final report is the plan's, with the sizes filled in.
    assert_eq!(report.findings().len(), planned.findings().len());
    for (got, want) in report.findings().iter().zip(planned.findings()) {
        assert_eq!(format!("{got:?}"), format!("{want:?}"));
    }
    for (got, want) in report.images().iter().zip(planned.images()) {
        assert_eq!(got.stored_format(), want.stored_format());
        assert_eq!(fits_pair(got.scaling()), fits_pair(want.scaling()));
        assert_eq!(got.stored_bytes(), want.stored_bytes());
        assert_eq!(got.stored_bytes().map(|b| b % 2880), Some(0));
    }
    assert_eq!(report.images()[0].stored_format(), SampleFormat::I16);
    assert_eq!(report.images()[1].stored_bytes(), Some(2880));
    assert_eq!(report.is_lossless(), planned.is_lossless());
}

/// What each call hands a sequential sink: the first header at open, a later header with its
/// image's first samples, each HDU whole when its last sample is accepted, and from `finish`
/// one flush and nothing else.
#[test]
fn each_hdu_is_whole_in_the_sink_when_its_last_sample_is_accepted() {
    let mut document = Document::from(u16_spec(5, 3, 1));
    document.push(u16_spec(5, 3, 2));
    let (sink, log) = Recording::new();
    let mut writer = fits().plan(&document).sequential(sink).expect("opens");
    assert_eq!(log.borrow().bytes.len(), 2880, "the first header at open");
    writer
        .write_at(0, SampleSlice::U16(&ramp(15)[..14]))
        .expect("a run");
    assert_eq!(log.borrow().bytes.len(), 2880, "a run is held");
    writer
        .write_at(14, SampleSlice::U16(&ramp(15)[14..]))
        .expect("the last");
    assert_eq!(log.borrow().bytes.len(), 2 * 2880, "HDU 0 whole");
    writer
        .write_at(0, SampleSlice::U16(&ramp(30)[..1]))
        .expect("a first sample");
    assert_eq!(
        log.borrow().bytes.len(),
        3 * 2880,
        "HDU 1's header with its first samples"
    );
    writer
        .write_at(1, SampleSlice::U16(&ramp(30)[1..]))
        .expect("the rest");
    assert_eq!(log.borrow().bytes.len(), 4 * 2880, "HDU 1 whole");
    let calls = log.borrow().calls.len();
    let (_, report) = writer.finish().expect("finishes");
    assert_eq!(log.borrow().calls[calls..], [Call::Flush]);
    assert_eq!(report.bytes_written(), Some(4 * 2880));
    assert!(
        log.borrow()
            .calls
            .iter()
            .all(|c| !matches!(c, Call::Seek(_)))
    );
}

/// A data-less primary goes out at open, before the first image's header.
#[test]
fn a_data_less_primary_and_the_first_header_go_out_at_open() {
    let mut document = small();
    document
        .keywords_mut()
        .push(Keyword::string("ORIGIN", "test"));
    let (sink, log) = Recording::new();
    let writer = fits().plan(&document).sequential(sink).expect("opens");
    assert_eq!(log.borrow().bytes.len(), 2 * 2880);
    assert!(log.borrow().bytes.starts_with(b"SIMPLE  ="));
    assert!(log.borrow().bytes[2880..].starts_with(b"XTENSION= 'IMAGE   '"));
    drop(writer);
}

/// Dropping a writer, whatever it holds, writes nothing more.
#[test]
fn dropping_a_writer_writes_nothing() {
    for runs in [0, 1] {
        let (sink, log) = Recording::new();
        let mut writer = fits().plan(&small()).sequential(sink).expect("opens");
        if runs == 1 {
            writer
                .write_at(0, SampleSlice::U16(&ramp(15)[..7]))
                .expect("a run");
        }
        let calls = log.borrow().calls.clone();
        drop(writer);
        assert_eq!(log.borrow().calls, calls);
    }
}

/// `finish` returns the sink itself; a caller passing `&mut` keeps its sink after a failed
/// `finish`.
#[test]
fn a_sink_passed_by_reference_is_the_callers_after_a_failed_finish() {
    let mut sink = Vec::new();
    let writer = fits().plan(&small()).sequential(&mut sink).expect("opens");
    writer.finish().expect_err("incomplete");
    assert_eq!(sink.len(), 2880);
    let mut cursor = Cursor::new(Vec::new());
    let mut writer = fits().plan(&small()).seekable(&mut cursor).expect("opens");
    writer
        .write_image(SampleSlice::U16(&ramp(15)))
        .expect("writes");
    let (back, _) = writer.finish().expect("finishes");
    let _: &mut Cursor<Vec<u8>> = back;
    assert_eq!(cursor.get_ref().len(), 5760);
}

// ------------------------------------------------------------------ the two sink kinds

/// A seekable sink gets the bytes a sequential one does and no seek but the one
/// `stream_position` makes.
#[test]
fn a_seekable_fits_write_is_the_sequential_one() {
    let mut document = Document::from(u16_spec(300, 200, 3));
    document
        .keywords_mut()
        .push(Keyword::string("ORIGIN", "test"));
    document.push(ImageSpec::new(7, 5, 1, SampleFormat::F64).expect("sizes"));
    let first = ramp(180_000);
    let second: Vec<f64> = (0..35).map(|i| f64::from(i) * 0.25 - 3.0).collect();
    let mut files = Vec::new();
    for seekable in [false, true] {
        let (sink, log) = Recording::new();
        let plan = fits().plan(&document);
        let mut writer = if seekable {
            plan.seekable(sink).expect("opens")
        } else {
            plan.sequential(sink).expect("opens")
        };
        assert_eq!(writer.is_seekable(), seekable);
        writer
            .write_image(SampleSlice::U16(&first))
            .expect("image 0");
        writer
            .write_image(SampleSlice::F64(&second))
            .expect("image 1");
        writer.finish().expect("finishes");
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
        assert_eq!(seeks, want);
        files.push(log.borrow().bytes.clone());
    }
    assert_eq!(files[0], files[1]);
}

/// A unit begins where the sink stands when its writer is built: 1000 bytes before it are
/// untouched, and bytes a seekable sink holds past its end are still there. With and without
/// `fits_checksum`, whose seekable patches seek within the unit.
#[test]
fn a_sink_begins_where_its_writer_is_built() {
    for checksum in [false, true] {
        let options = fits().with_fits_checksum(checksum);
        let alone = options
            .write(Vec::new(), &small(), SampleSlice::U16(&ramp(15)))
            .expect("writes")
            .0;
        let before: Vec<u8> = (0..1000).map(|i| (i % 251) as u8).collect();
        // Sequential, after 1000 bytes the caller wrote.
        let mut sink = before.clone();
        let mut writer = options.plan(&small()).sequential(&mut sink).expect("opens");
        writer
            .write_image(SampleSlice::U16(&ramp(15)))
            .expect("writes");
        let (_, report) = writer.finish().expect("finishes");
        assert_eq!(sink[..1000], before[..], "fits_checksum = {checksum}");
        assert_eq!(sink[1000..], alone[..], "fits_checksum = {checksum}");
        assert_eq!(report.bytes_written(), Some(alone.len() as u64));
        // Seekable, at byte 1000 of a sink holding more past where the unit ends.
        let tail = vec![0xA5u8; alone.len() + 777];
        let mut held = before.clone();
        held.extend_from_slice(&tail);
        let mut cursor = Cursor::new(held);
        cursor.seek(SeekFrom::Start(1000)).expect("seeks");
        let mut writer = options.plan(&small()).seekable(&mut cursor).expect("opens");
        writer
            .write_image(SampleSlice::U16(&ramp(15)))
            .expect("writes");
        let (_, report) = writer.finish().expect("finishes");
        let bytes = cursor.into_inner();
        let what = format!("seekable, fits_checksum = {checksum}");
        assert_eq!(bytes.len(), 1000 + alone.len() + 777, "{what}: truncated");
        assert_eq!(bytes[..1000], before[..], "{what}");
        assert_eq!(bytes[1000..1000 + alone.len()], alone[..], "{what}");
        assert!(
            bytes[1000 + alone.len()..].iter().all(|&b| b == 0xA5),
            "{what}"
        );
        assert_eq!(report.bytes_written(), Some(alone.len() as u64));
    }
}

/// A seekable sink standing where the unit's bound no longer fits in a `u64`.
struct FarOut;

impl Write for FarOut {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        panic!("the opener wrote")
    }
    fn flush(&mut self) -> io::Result<()> {
        panic!("the opener flushed")
    }
}

impl Seek for FarOut {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        assert_eq!(to, SeekFrom::Current(0));
        Ok(u64::MAX - 1000)
    }
}

/// A seekable sink whose `stream_position` fails.
struct Lost;

impl Write for Lost {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        panic!("the opener wrote")
    }
    fn flush(&mut self) -> io::Result<()> {
        panic!("the opener flushed")
    }
}

impl Seek for Lost {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::Error::other("no position"))
    }
}

#[test]
fn seekable_refuses_a_start_with_no_room_for_the_unit() {
    let error = fits().plan(&small()).seekable(FarOut).expect_err("no room");
    assert_eq!(kind(&error), "InvalidRequest", "{error}");
    assert!(
        error.to_string().contains("18446744073709550615"),
        "{error}"
    );
    let error = fits()
        .plan(&small())
        .seekable(Lost)
        .expect_err("no position");
    assert_eq!(kind(&error), "Io", "{error}");
}

/// `create` truncates an existing file, and returns `Io` for a path it cannot create.
#[test]
fn create_truncates_and_reports_a_path_it_cannot_open() {
    let scratch = Scratch::new("create");
    let path = scratch.path("frame.fits");
    std::fs::write(&path, vec![0xEEu8; 50_000]).expect("a longer file");
    let mut writer = fits().plan(&small()).create(&path).expect("creates");
    assert!(writer.is_seekable());
    writer
        .write_image(SampleSlice::U16(&ramp(15)))
        .expect("writes");
    let (file, report) = writer.finish().expect("finishes");
    file.sync_all().expect("the caller syncs");
    assert_eq!(std::fs::metadata(&path).expect("exists").len(), 5760);
    assert_eq!(report.bytes_written(), Some(5760));
    let missing = scratch.path("no-such-directory").join("frame.fits");
    let error = fits()
        .plan(&small())
        .create(&missing)
        .expect_err("no directory");
    assert_eq!(kind(&error), "Io", "{error}");
}

// ------------------------------------------------------------------ a failing sink

/// The bytes a complete write of the 5 × 3 image hands its sink.
const SMALL_BYTES: usize = 5760;

/// A sink that fails after `n` bytes, for every `n` short of the whole write, on each sink
/// kind and each supply: every run ends in `Io` from some call, and every later call fails.
#[test]
fn a_failing_sink_is_io_at_every_write_site() {
    let samples = ramp(15);
    for n in 0..SMALL_BYTES {
        for seekable in [false, true] {
            for runs in [false, true] {
                let what = format!("n = {n}, seekable = {seekable}, runs = {runs}");
                let plan = fits().plan(&small());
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
    // And the whole write passes.
    let (sink, _) = fits()
        .write(
            Failing::after(SMALL_BYTES),
            &small(),
            SampleSlice::U16(&samples),
        )
        .expect("the whole write fits");
    assert_eq!(sink.bytes.len(), SMALL_BYTES);
}

/// The same sweep under `fits_checksum`, on a sequential sink, which holds the data unit, and
/// on a seekable one, which patches the two cards: the seekable write hands its sink the 160
/// bytes of the patch beside the file, and the sweep covers them and both seeks.
#[test]
fn a_failing_sink_is_io_at_every_write_site_under_fits_checksum() {
    let samples = ramp(15);
    let summed = fits().with_fits_checksum(true);
    for seekable in [false, true] {
        let total = if seekable {
            SMALL_BYTES + 160
        } else {
            SMALL_BYTES
        };
        for n in 0..total {
            for runs in [false, true] {
                let what = format!("n = {n}, seekable = {seekable}, runs = {runs}");
                let plan = summed.plan(&small());
                let outcome = if seekable {
                    plan.seekable(FailingCursor::after(n))
                        .map(|w| drive(w, &samples, runs))
                } else {
                    plan.sequential(Failing::after(n))
                        .map(|w| drive(w, &samples, runs))
                };
                match outcome {
                    Err(error) => assert_eq!(kind(&error), "Io", "{what}: {error}"),
                    Ok((Err(error), later)) => {
                        assert_eq!(kind(&error), "Io", "{what}: {error}");
                        assert_eq!(later, [POISONED; 3], "{what}");
                    }
                    Ok((Ok(()), later)) => {
                        assert_eq!(later.len(), 1, "{what}: {later:?}");
                        assert!(later[0].starts_with("i/o error"), "{what}: {later:?}");
                    }
                }
            }
        }
        // And the whole write passes.
        let plan = summed.plan(&small());
        if seekable {
            let mut writer = plan.seekable(FailingCursor::after(total)).expect("opens");
            writer
                .write_image(SampleSlice::U16(&samples))
                .expect("writes");
            let (sink, _) = writer.finish().expect("the whole write fits");
            assert_eq!(sink.cursor.get_ref().len(), SMALL_BYTES);
        } else {
            let mut writer = plan.sequential(Failing::after(total)).expect("opens");
            writer
                .write_image(SampleSlice::U16(&samples))
                .expect("writes");
            let (sink, _) = writer.finish().expect("the whole write fits");
            assert_eq!(sink.bytes.len(), SMALL_BYTES);
        }
    }
}

/// Writes the 5 × 3 image whole or in runs of one sample, then makes every later call: the
/// result of the writing, and the errors of `write_image`, `write_at` and `finish` after a
/// failure, or of `finish` alone after a write that went through.
fn drive<W: Write>(
    mut writer: Writer<W>,
    samples: &[u16],
    runs: bool,
) -> (astroframe::Result<()>, Vec<String>) {
    let result = if runs {
        (0..15).try_for_each(|i| writer.write_at(i, SampleSlice::U16(&samples[i..i + 1])))
    } else {
        writer.write_image(SampleSlice::U16(samples))
    };
    let failed = |r: astroframe::Result<()>| r.err().map(|e| e.to_string());
    let mut later = Vec::new();
    if result.is_err() {
        later.extend(failed(writer.write_image(SampleSlice::U16(samples))));
        later.extend(failed(writer.write_at(0, SampleSlice::U16(&samples[..1]))));
    }
    later.extend(writer.finish().err().map(|e| e.to_string()));
    (result, later)
}

/// A sink whose `write` accepts nothing is `Io`, not a hang and not a panic.
#[test]
fn a_sink_that_accepts_nothing_is_io() {
    let error = fits()
        .plan(&small())
        .sequential(Stalled)
        .expect_err("stalled");
    assert_eq!(kind(&error), "Io", "{error}");
    let astroframe::Error::Io(io) = &error else {
        unreachable!()
    };
    assert_eq!(io.kind(), io::ErrorKind::WriteZero);
}

/// A sink that claims more than it was handed breaks `Write`'s contract, and the crate adds
/// no guard for it: `std`'s own `write_all` panics.
#[test]
fn a_sink_that_breaks_the_write_contract_is_not_guarded() {
    struct Liar;
    impl Write for Liar {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len() + 1)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let opened = catch_unwind(AssertUnwindSafe(|| fits().plan(&small()).sequential(Liar)));
    assert!(
        opened.is_err(),
        "the opener returned instead of panicking in std"
    );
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
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let options = fits().with_creation_time(time);
    let reference = {
        let document = Document::from(u16_spec(width, height, channels));
        let (bytes, report) = options
            .write(Vec::new(), &document, SampleSlice::U16(&samples))
            .expect("writes");
        common::appendix_a::assert_conforming_fits_parses(&bytes, &report, "the reference");
        bytes
    };
    for order in [FeedOrder::Planar, FeedOrder::RowInterleaved] {
        let document = Document::from(u16_spec(width, height, channels).with_feed_order(order));
        for run in [1usize, width as usize, 7919, count] {
            for seekable in [false, true] {
                let plan = options.plan(&document);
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
        // And whole, in either order.
        let bytes = options
            .write(Vec::new(), &document, SampleSlice::U16(&samples))
            .expect("writes")
            .0;
        assert!(bytes == reference, "{order:?}, whole");
    }
}

/// The ranges, in destination coordinates, that this crate's reader yields chunk by chunk for
/// the first image of `bytes`.
#[cfg(feature = "read")]
fn chunk_ranges(bytes: Vec<u8>) -> Vec<std::ops::Range<usize>> {
    let mut reader = astroframe::Reader::sequential(Cursor::new(bytes)).expect("reads");
    assert!(reader.next_image().expect("an image"));
    let mut chunks = reader.chunks();
    let mut ranges = Vec::new();
    while let Some(chunk) = chunks.next_chunk().expect("a chunk") {
        ranges.push(chunk.range());
    }
    ranges
}

/// *Supply does not change bytes* in runs of the reader's chunks, in `order`: `write_at` at
/// each range `ranges` names, on both sinks, gives the bytes of the image written whole.
#[cfg(feature = "read")]
fn supplied_in_ranges_is_the_whole_write(order: FeedOrder, ranges: &[std::ops::Range<usize>]) {
    let (width, height, channels) = (300u32, 200u32, 3u32);
    let samples = ramp((width * height * channels) as usize);
    assert!(
        ranges.len() > channels as usize,
        "{order:?}: {} chunks",
        ranges.len()
    );
    let covered: usize = ranges.iter().map(ExactSizeIterator::len).sum();
    assert_eq!(
        covered,
        samples.len(),
        "{order:?}: the chunks cover the image"
    );
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let options = fits().with_creation_time(time);
    let document = Document::from(u16_spec(width, height, channels).with_feed_order(order));
    let reference = options
        .write(Vec::new(), &document, SampleSlice::U16(&samples))
        .expect("writes")
        .0;
    for seekable in [false, true] {
        let plan = options.plan(&document);
        let sink = Cursor::new(Vec::new());
        let mut writer = if seekable {
            plan.seekable(sink).expect("opens")
        } else {
            plan.sequential(sink).expect("opens")
        };
        for range in ranges {
            writer
                .write_at(range.start, SampleSlice::U16(&samples[range.clone()]))
                .expect("the next chunk");
        }
        let bytes = writer.finish().expect("finishes").0.into_inner();
        assert!(
            bytes == reference,
            "{order:?}, the reader's chunks, seekable = {seekable}: the bytes differ"
        );
    }
}

/// In `Planar` order, the chunks the reader yields for the FITS file written whole.
#[cfg(feature = "read")]
#[test]
fn supply_in_the_readers_fits_chunks_does_not_change_bytes() {
    let (width, height, channels) = (300u32, 200u32, 3u32);
    let samples = ramp((width * height * channels) as usize);
    let document = Document::from(u16_spec(width, height, channels));
    let bytes = fits()
        .write(Vec::new(), &document, SampleSlice::U16(&samples))
        .expect("writes")
        .0;
    supplied_in_ranges_is_the_whole_write(FeedOrder::Planar, &chunk_ranges(bytes));
}

/// In `RowInterleaved` order, the chunks the reader yields for an XISF image of the same
/// geometry in `Normal` pixel storage, which it delivers one row of each channel in turn.
#[cfg(all(feature = "read", feature = "xisf"))]
#[test]
fn supply_in_the_readers_row_interleaved_chunks_does_not_change_bytes() {
    let stored = vec![0u8; 300 * 200 * 3 * 2];
    let attrs =
        r#"geometry="300:200:3" sampleFormat="UInt16" colorSpace="RGB" pixelStorage="Normal""#;
    let xisf = common::xisf::attached_image(attrs, stored);
    supplied_in_ranges_is_the_whole_write(FeedOrder::RowInterleaved, &chunk_ranges(xisf));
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

// ------------------------------------------------------------------ attached code

/// A panic in a conversion function unwinds out of the call and leaves the writer poisoned.
#[test]
fn a_panic_in_a_conversion_poisons_the_writer() {
    let options = fits().with_sample_converter(SampleConverter::new("panics", |_, _| {
        Conversion::map(|v: u16| {
            assert!(v != 7, "the caller's function panicked");
            f32::from(v)
        })
    }));
    let plan = options.plan(&small());
    assert!(!plan.is_refused(), "{}", plan.report());
    let mut writer = plan.sequential(Vec::new()).expect("opens");
    writer
        .write_at(0, SampleSlice::U16(&[1, 2, 3]))
        .expect("no panic yet");
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        writer.write_at(3, SampleSlice::U16(&[4, 7, 9]))
    }));
    assert!(unwound.is_err(), "the panic did not unwind");
    let error = writer
        .write_at(6, SampleSlice::U16(&[1]))
        .expect_err("poisoned");
    assert_eq!(error.to_string(), POISONED);
    assert_eq!(writer.finish().expect_err("poisoned").to_string(), POISONED);
}

/// A metadata converter runs once, in `plan`: opening a writer and writing run it no more,
/// and neither does a sample converter's `prepare`.
#[test]
fn the_writer_runs_no_converter() {
    let metadata = Arc::new(AtomicUsize::new(0));
    let prepared = Arc::new(AtomicUsize::new(0));
    let (m, p) = (Arc::clone(&metadata), Arc::clone(&prepared));
    let options = fits()
        .with_metadata_converter("counts", move |_, _| {
            m.fetch_add(1, Ordering::SeqCst);
        })
        .with_sample_converter(SampleConverter::new("counts", move |_, _| {
            p.fetch_add(1, Ordering::SeqCst);
            Conversion::unchanged()
        }));
    let plan = options.plan(&small());
    assert_eq!(
        (
            metadata.load(Ordering::SeqCst),
            prepared.load(Ordering::SeqCst)
        ),
        (1, 1)
    );
    let mut writer = plan.sequential(Vec::new()).expect("opens");
    writer
        .write_image(SampleSlice::U16(&ramp(15)))
        .expect("writes");
    writer.finish().expect("finishes");
    assert_eq!(
        (
            metadata.load(Ordering::SeqCst),
            prepared.load(Ordering::SeqCst)
        ),
        (1, 1)
    );
}

/// The caller's document is not touched: before `plan` and after a complete write from it with
/// a metadata converter and a sample converter attached, it compares equal under the
/// comparison rules, while the plan's document holds what the converters made of it.
#[test]
fn the_callers_document_is_not_touched() {
    use common::roundtrip::{Tuple, tuples};
    fn seen(document: &Document) -> (Vec<Tuple>, Vec<String>) {
        let mut keywords = tuples(document.keywords());
        let mut images = Vec::new();
        for image in document.images() {
            keywords.extend(tuples(image.keywords()));
            images.push(format!(
                "{:?} {:?} {:?} {:?}",
                image.geometry(),
                image.sample_format(),
                image.feed_order(),
                fits_pair(image.scaling()),
            ));
        }
        (keywords, images)
    }
    let mut document = small();
    document
        .keywords_mut()
        .push(Keyword::string("ORIGIN", "here"));
    let mut second = u16_spec(5, 3, 1);
    second
        .keywords_mut()
        .push(Keyword::literal("EXPTIME", "300.0"));
    document.push(second);
    let before = seen(&document);
    let options = fits()
        .with_metadata_converter("adds", |document, _| {
            document
                .keywords_mut()
                .push(Keyword::string("OBSERVER", "me"));
            for image in document.images_mut() {
                image.keywords_mut().clear();
            }
        })
        .with_sample_converter(SampleConverter::normalize());
    let plan = options.plan(&document);
    assert!(!plan.is_refused(), "{}", plan.report());
    assert_ne!(
        seen(plan.document()),
        before,
        "the converters changed the plan's copy"
    );
    let mut writer = plan.sequential(Vec::new()).expect("opens");
    for _ in 0..2 {
        writer
            .write_image(SampleSlice::U16(&ramp(15)))
            .expect("writes");
    }
    writer.finish().expect("finishes");
    assert_eq!(seen(&document), before);
}

/// A header is one buffer handed over with one `write`, and samples go out through the
/// 256 KiB run buffer: runs of one sample reach the sink as writes of 262 144 bytes, then the
/// rest with the fill when the image completes.
#[test]
fn headers_go_out_whole_and_samples_through_the_run_buffer() {
    let mut document = small();
    document
        .keywords_mut()
        .push(Keyword::string("ORIGIN", "test"));
    let (sink, log) = Recording::new();
    let mut writer = fits().plan(&document).sequential(sink).expect("opens");
    assert_eq!(log.borrow().calls, [Call::Write(2880), Call::Write(2880)]);
    writer
        .write_image(SampleSlice::U16(&ramp(15)))
        .expect("writes");
    writer.finish().expect("finishes");
    assert_eq!(log.borrow().calls[2..], [Call::Write(2880), Call::Flush]);

    let (width, height, channels) = (300u32, 300u32, 2u32);
    let count = (width * height * channels) as usize;
    let (sink, log) = Recording::new();
    let document = Document::from(u16_spec(width, height, channels));
    let mut writer = fits().plan(&document).sequential(sink).expect("opens");
    let samples = ramp(count);
    for (i, sample) in samples.iter().enumerate() {
        writer
            .write_at(i, SampleSlice::U16(std::slice::from_ref(sample)))
            .expect("a run");
    }
    let data = 2 * count;
    let unit = data.div_ceil(2880) * 2880;
    assert_eq!(
        log.borrow().calls,
        [
            Call::Write(2880),
            Call::Write(262_144),
            Call::Write(unit - 262_144),
        ]
    );
}

/// `finish` surfaces a flush the sink fails as `Io`, and returns neither the sink nor a
/// report.
#[test]
fn a_failed_flush_in_finish_is_io() {
    #[derive(Debug)]
    struct Unflushable(Vec<u8>);
    impl Write for Unflushable {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("cannot flush"))
        }
    }
    let mut writer = fits()
        .plan(&small())
        .sequential(Unflushable(Vec::new()))
        .expect("opens");
    writer
        .write_image(SampleSlice::U16(&ramp(15)))
        .expect("accepted");
    let error = writer.finish().expect_err("the flush fails");
    assert_eq!(kind(&error), "Io", "{error}");
}

/// `write` is forward-only whatever its sink can do, and a file the caller created before a
/// refused `write` is still there; `create` leaves no other file beside the one it writes.
#[test]
fn write_never_seeks_and_create_leaves_one_file() {
    let (sink, log) = Recording::new();
    fits()
        .write(sink, &small(), SampleSlice::U16(&ramp(15)))
        .expect("writes");
    assert!(
        log.borrow()
            .calls
            .iter()
            .all(|c| !matches!(c, Call::Seek(_)))
    );

    let scratch = Scratch::new("write-file");
    let path = scratch.path("callers.fits");
    let file = std::fs::File::create(&path).expect("the caller's file");
    let refused = Document::from(u16_spec(5, 3, 1).with_fits_scaling(0.5, 0.0).expect("pair"));
    fits()
        .write(file, &refused, SampleSlice::U16(&ramp(15)))
        .expect_err("refused");
    assert!(path.exists());

    let written = scratch.path("written.fits");
    fits()
        .write_file(&written, &small(), SampleSlice::U16(&ramp(15)))
        .expect("writes");
    let mut names: Vec<_> = std::fs::read_dir(&scratch.0)
        .expect("lists")
        .map(|e| e.expect("an entry").file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["callers.fits", "written.fits"]);
}
