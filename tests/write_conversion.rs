//! The conversion stage and the sample observer on a FITS target, graded without a reader: what
//! each tap is shown and when, that an observer changes nothing written, that a conversion does
//! not depend on how samples arrive, what a converted image's header and data unit hold, and a
//! panic in attached code. What a plan does with a conversion is graded in
//! `tests/write_converters.rs`, and what a reread of converted output reports in
//! `tests/write_conversion_reread.rs`.

#![cfg(all(feature = "write", feature = "fits"))]

mod common;

use std::cell::Cell;
use std::io::{Cursor, Write};
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use astroframe::{
    Conversion, Document, Effect, FeedOrder, Format, ImageSpec, Keyword, NoObserver,
    SampleConverter, SampleFormat, SampleObserver, SampleRun, SampleSlice, Samples, Subject,
    WriteOptions, WritePlan, WriteReport, Writer,
};
use common::kind;

const POISONED: &str = "invalid request: this writer failed earlier and cannot continue";

fn time() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000)
}

fn fits() -> WriteOptions {
    WriteOptions::new(Format::Fits).with_creation_time(time())
}

fn spec(width: u32, height: u32, channels: u32, format: SampleFormat) -> ImageSpec {
    ImageSpec::new(width, height, channels, format).expect("sizes")
}

fn ramp(n: usize) -> Vec<u16> {
    (0..n).map(|i| (i * 7919 + 3) as u16).collect()
}

/// Every sample of a run as the bits of its type, widened to 64.
fn bits(samples: SampleSlice<'_>) -> Vec<u64> {
    match samples {
        SampleSlice::U8(v) => v.iter().map(|&x| u64::from(x)).collect(),
        SampleSlice::U16(v) => v.iter().map(|&x| u64::from(x)).collect(),
        SampleSlice::U32(v) => v.iter().map(|&x| u64::from(x)).collect(),
        SampleSlice::U64(v) => v.to_vec(),
        SampleSlice::I16(v) => v.iter().map(|&x| u64::from(x as u16)).collect(),
        SampleSlice::I32(v) => v.iter().map(|&x| u64::from(x as u32)).collect(),
        SampleSlice::I64(v) => v.iter().map(|&x| x as u64).collect(),
        SampleSlice::F32(v) => v.iter().map(|&x| u64::from(x.to_bits())).collect(),
        SampleSlice::F64(v) => v.iter().map(|&x| x.to_bits()).collect(),
    }
}

// ------------------------------------------------------------------ an observer that records

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tap {
    Before,
    After,
}

/// One run an observer was shown.
#[derive(Clone, Debug)]
struct Shown {
    tap: Tap,
    image: usize,
    channel: u32,
    range: Range<usize>,
    format: SampleFormat,
    bits: Vec<u64>,
}

/// Every run shown, in the order shown.
#[derive(Default)]
struct Log {
    shown: Vec<Shown>,
}

impl Log {
    fn record(&mut self, tap: Tap, run: &SampleRun<'_>) {
        assert_eq!(
            run.range().len(),
            run.samples().len(),
            "a run's range is its length"
        );
        self.shown.push(Shown {
            tap,
            image: run.image(),
            channel: run.channel(),
            range: run.range(),
            format: run.samples().format(),
            bits: bits(run.samples()),
        });
    }
}

impl SampleObserver for Log {
    fn before_conversion(&mut self, run: SampleRun<'_>) {
        // A run is `Clone` and `Debug`, and a clone shows the same samples.
        let copy = run.clone();
        assert!(format!("{copy:?}").starts_with("SampleRun"), "{copy:?}");
        self.record(Tap::Before, &copy);
    }

    fn after_conversion(&mut self, run: SampleRun<'_>) {
        self.record(Tap::After, &run);
    }
}

/// An observer that counts and overrides nothing but its counters.
#[derive(Default)]
struct Count {
    before: usize,
    after: usize,
}

impl SampleObserver for Count {
    fn before_conversion(&mut self, run: SampleRun<'_>) {
        self.before += run.samples().len();
    }

    fn after_conversion(&mut self, run: SampleRun<'_>) {
        self.after += run.samples().len();
    }
}

/// Overrides neither tap: both do nothing.
struct Silent;

impl SampleObserver for Silent {}

// ------------------------------------------------------------------ the fixture

/// Two images: a 300 × 250 × 2 `U16` image that a converter halves into `F32`, which is more
/// than one scratch's worth in each channel, and a 7 × 5 × 3 `U16` image it leaves alone, which
/// FITS stores under the flip.
fn two_images(order: FeedOrder) -> Document {
    let mut document = Document::from(spec(300, 250, 2, SampleFormat::U16).with_feed_order(order));
    document.push(spec(7, 5, 3, SampleFormat::U16).with_feed_order(order));
    document
}

fn halve() -> Conversion {
    Conversion::map(|v: u16| f32::from(v) * 0.5)
}

fn halving() -> WriteOptions {
    fits().with_sample_converter(SampleConverter::new("halve", |image, _| {
        if image.width() == 300 {
            halve()
        } else {
            Conversion::unchanged()
        }
    }))
}

/// The supplied samples of each image, and what each tap must show for them.
struct Expected {
    supplied: Vec<Vec<u16>>,
    written: Vec<Vec<u64>>,
}

fn expected(document: &Document) -> Expected {
    let supplied: Vec<Vec<u16>> = document
        .images()
        .iter()
        .map(|i| ramp(i.sample_count()))
        .collect();
    let written = supplied
        .iter()
        .zip(document.images())
        .map(|(samples, image)| {
            if image.width() == 300 {
                samples
                    .iter()
                    .map(|&v| u64::from((f32::from(v) * 0.5).to_bits()))
                    .collect()
            } else {
                samples.iter().map(|&v| u64::from(v)).collect()
            }
        })
        .collect();
    Expected { supplied, written }
}

/// The channel-planar positions of an image in the order its feed order supplies them.
fn feed_positions(image: &ImageSpec) -> Vec<usize> {
    let (w, h, c) = (
        image.width() as usize,
        image.height() as usize,
        image.channels() as usize,
    );
    match image.feed_order() {
        FeedOrder::RowInterleaved => (0..h)
            .flat_map(|row| {
                (0..c).flat_map(move |ch| (0..w).map(move |x| ch * w * h + row * w + x))
            })
            .collect(),
        _ => (0..w * h * c).collect(),
    }
}

/// The runs of an image in its feed order, each at most `run` long.
fn runs(image: &ImageSpec, run: usize) -> Vec<Range<usize>> {
    let (w, h, c) = (
        image.width() as usize,
        image.height() as usize,
        image.channels() as usize,
    );
    let segments: Vec<Range<usize>> = match image.feed_order() {
        FeedOrder::RowInterleaved => (0..h)
            .flat_map(|row| {
                (0..c).map(move |ch| {
                    let at = ch * w * h + row * w;
                    at..at + w
                })
            })
            .collect(),
        _ => std::iter::once(0..w * h * c).collect(),
    };
    let mut out = Vec::new();
    for segment in segments {
        let mut at = segment.start;
        while at < segment.end {
            let end = segment.end.min(at + run);
            out.push(at..end);
            at = end;
        }
    }
    out
}

/// Writes every image from sample `from` of the first on, whole when `run` is `None`.
fn supply<W: Write, O: SampleObserver>(
    writer: &mut Writer<W, O>,
    document: &Document,
    samples: &[Vec<u16>],
    run: Option<usize>,
    from: usize,
) {
    for (i, (image, samples)) in document.images().iter().zip(samples).enumerate() {
        match run {
            None if i > 0 || from == 0 => writer
                .write_image(SampleSlice::U16(samples))
                .expect("writes"),
            _ => {
                let mut skip = if i == 0 { from } else { 0 };
                for range in runs(image, run.unwrap_or(usize::MAX)) {
                    let range = if skip >= range.len() {
                        skip -= range.len();
                        continue;
                    } else {
                        let start = range.start + skip;
                        skip = 0;
                        start..range.end
                    };
                    writer
                        .write_at(range.start, SampleSlice::U16(&samples[range]))
                        .expect("the next run");
                }
            }
        }
    }
    assert_eq!(writer.image_index(), None);
}

fn open(plan: WritePlan, seekable: bool) -> Writer<Cursor<Vec<u8>>> {
    let sink = Cursor::new(Vec::new());
    if seekable {
        plan.seekable(sink).expect("opens")
    } else {
        plan.sequential(sink).expect("opens")
    }
}

/// The file and report of an unobserved write, supplied whole.
fn unobserved(options: &WriteOptions, document: &Document) -> (Vec<u8>, WriteReport) {
    let mut writer = open(options.plan(document), false);
    supply(&mut writer, document, &expected(document).supplied, None, 0);
    let (sink, report) = writer.finish().expect("finishes");
    (sink.into_inner(), report)
}

/// What `log` shows of `document` agrees with criterion 38: at each tap, every sample from
/// sample `from` of the first image on is shown exactly once, in the order supplied, in the
/// format of that tap, with no run crossing a channel, and each sample is shown before the
/// conversion before it is shown after it. A whole image is supplied channel-planar, whatever
/// its feed order.
fn check(
    log: &Log,
    document: &Document,
    expected: &Expected,
    from: usize,
    whole: bool,
    what: &str,
) {
    for (i, image) in document.images().iter().enumerate() {
        let plane = (image.width() * image.height()) as usize;
        let positions = if whole {
            (0..image.sample_count()).collect()
        } else {
            feed_positions(image)
        };
        let positions = &positions[if i == 0 { from } else { 0 }..];
        for tap in [Tap::Before, Tap::After] {
            let shown: Vec<&Shown> = log
                .shown
                .iter()
                .filter(|s| s.tap == tap && s.image == i)
                .collect();
            let mut order = Vec::new();
            for run in &shown {
                assert!(!run.range.is_empty(), "{what}: an empty run is shown");
                let channel = run.range.start / plane;
                assert_eq!(
                    (run.range.end - 1) / plane,
                    channel,
                    "{what}: image {i} {tap:?} run {:?} crosses a channel",
                    run.range
                );
                assert_eq!(run.channel as usize, channel, "{what}: the channel");
                let want: Vec<u64> = match tap {
                    Tap::Before => {
                        assert_eq!(run.format, SampleFormat::U16, "{what}: supplied format");
                        expected.supplied[i][run.range.clone()]
                            .iter()
                            .map(|&v| u64::from(v))
                            .collect()
                    }
                    Tap::After => {
                        let format = if image.width() == 300 {
                            SampleFormat::F32
                        } else {
                            SampleFormat::U16
                        };
                        assert_eq!(run.format, format, "{what}: written format");
                        expected.written[i][run.range.clone()].to_vec()
                    }
                };
                assert!(
                    run.bits == want,
                    "{what}: image {i} {tap:?} {:?}",
                    run.range
                );
                order.extend(run.range.clone());
            }
            assert!(
                order == positions,
                "{what}: image {i} {tap:?} is not shown every sample once, in supply order"
            );
        }
    }
    // Before precedes after: at every after run, the samples shown before the conversion are at
    // least those shown after it.
    let (mut before, mut after) = (0usize, 0usize);
    for run in &log.shown {
        match run.tap {
            Tap::Before => before += run.range.len(),
            Tap::After => {
                after += run.range.len();
                assert!(
                    after <= before,
                    "{what}: a sample is shown after before before"
                );
            }
        }
    }
}

// ------------------------------------------------------------------ the observer

/// Criterion 38, *An observer is shown every sample once per tap and changes nothing*, under
/// every supply, both feed orders and both sink kinds: the `before_conversion` runs form the
/// supplied images and the `after_conversion` runs what is written, in the written format and
/// before the flip; no run crosses a channel; the file and the report are those of the same
/// write with no observer.
#[test]
fn an_observer_is_shown_every_sample_once_per_tap_and_changes_nothing() {
    let options = halving();
    for order in [FeedOrder::Planar, FeedOrder::RowInterleaved] {
        let document = two_images(order);
        let expected = expected(&document);
        let (reference, report) = unobserved(&options, &document);
        for run in [None, Some(1), Some(300), Some(7919)] {
            for seekable in [false, true] {
                let what = format!("{order:?}, runs of {run:?}, seekable = {seekable}");
                let mut log = Log::default();
                let mut writer = open(options.plan(&document), seekable).with_observer(&mut log);
                supply(&mut writer, &document, &expected.supplied, run, 0);
                let (sink, got) = writer.finish().expect("finishes");
                assert!(sink.into_inner() == reference, "{what}: the bytes differ");
                assert_eq!(got, report, "{what}: the report differs");
                check(&log, &document, &expected, 0, run.is_none(), &what);
            }
        }
    }
}

/// With no conversion on an image, `after_conversion` is shown the supplied run again: the
/// `U16` samples as supplied, not the flipped ones FITS stores.
#[test]
fn both_taps_are_called_without_a_conversion() {
    let document = Document::from(spec(7, 5, 3, SampleFormat::U16));
    let samples = ramp(105);
    let mut log = Log::default();
    let mut writer = fits()
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens")
        .with_observer(&mut log);
    writer
        .write_image(SampleSlice::U16(&samples))
        .expect("writes");
    let (bytes, _) = writer.finish().expect("finishes");
    let supplied: Vec<u64> = samples.iter().map(|&v| u64::from(v)).collect();
    for tap in [Tap::Before, Tap::After] {
        let shown: Vec<u64> = log
            .shown
            .iter()
            .filter(|s| s.tap == tap)
            .flat_map(|s| s.bits.clone())
            .collect();
        assert!(shown == supplied, "{tap:?}");
    }
    // The file holds the flip of what the observer was shown.
    let data = &bytes[2880..2880 + 210];
    assert_eq!(data[..2], (samples[0] ^ 0x8000).to_be_bytes());
}

/// Criterion 38: an observer attached after `k` samples of the image were accepted is shown
/// exactly the rest at each tap, and none of the first `k`, and the file is the unobserved one.
#[test]
fn an_observer_attached_late_is_shown_the_rest() {
    let options = halving();
    for order in [FeedOrder::Planar, FeedOrder::RowInterleaved] {
        let document = two_images(order);
        let expected = expected(&document);
        let (reference, _) = unobserved(&options, &document);
        for k in [1usize, 4321, 70_000] {
            let what = format!("{order:?}, attached after {k}");
            let mut writer = open(options.plan(&document), false);
            // The first `k` samples in feed order, unobserved.
            let mut left = k;
            for range in runs(&document.images()[0], 7919) {
                if left == 0 {
                    break;
                }
                let end = range.start + left.min(range.len());
                left -= end - range.start;
                writer
                    .write_at(
                        range.start,
                        SampleSlice::U16(&expected.supplied[0][range.start..end]),
                    )
                    .expect("a run");
            }
            let mut log = Log::default();
            let mut writer = writer.with_observer(&mut log);
            supply(&mut writer, &document, &expected.supplied, Some(7919), k);
            let (sink, _) = writer.finish().expect("finishes");
            assert!(sink.into_inner() == reference, "{what}: the bytes differ");
            check(&log, &document, &expected, k, false, &what);
        }
    }
}

/// Criteria 38 and B-654: a run of the wrong variant, offset or length is `InvalidRequest`
/// before the conversion function or an observer has seen it. The variant is checked against
/// the format the image was described with, not the one the converter writes.
#[test]
fn a_rejected_run_reaches_neither_tap_nor_the_function() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let options = fits().with_sample_converter(SampleConverter::new("counts", move |_, _| {
        let counted = Arc::clone(&counted);
        Conversion::map(move |v: u16| {
            counted.fetch_add(1, Ordering::SeqCst);
            f32::from(v)
        })
    }));
    let document = Document::from(spec(5, 3, 2, SampleFormat::U16));
    let (reference, _) = {
        let mut writer = options
            .plan(&document)
            .sequential(Vec::new())
            .expect("opens");
        writer
            .write_image(SampleSlice::U16(&ramp(30)))
            .expect("writes");
        writer.finish().expect("finishes")
    };
    calls.store(0, Ordering::SeqCst);
    let mut count = Count::default();
    let mut writer = options
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens")
        .with_observer(&mut count);
    let samples = ramp(30);
    let floats: Vec<f32> = samples.iter().map(|&v| f32::from(v)).collect();
    let rejected = [
        // The written format is not the supplied one.
        writer.write_image(SampleSlice::F32(&floats)),
        writer.write_at(0, SampleSlice::F32(&floats[..3])),
        writer.write_image(SampleSlice::U8(&[0; 30])),
        // The wrong length, and the wrong offset.
        writer.write_image(SampleSlice::U16(&samples[..29])),
        writer.write_at(1, SampleSlice::U16(&samples[1..4])),
        writer.write_at(0, SampleSlice::U16(&[0; 31])),
    ];
    for result in rejected {
        assert_eq!(kind(&result.expect_err("rejected")), "InvalidRequest");
    }
    writer
        .write_at(0, SampleSlice::U16(&samples[..4]))
        .expect("a run");
    let rejected = [
        writer.write_image(SampleSlice::U16(&samples)),
        writer.write_at(0, SampleSlice::U16(&samples[..4])),
        writer.write_at(5, SampleSlice::U16(&samples[5..6])),
    ];
    for result in rejected {
        assert_eq!(kind(&result.expect_err("rejected")), "InvalidRequest");
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        4,
        "the function ran on a rejected run"
    );
    writer
        .write_at(4, SampleSlice::U16(&samples[4..]))
        .expect("the rest");
    let (bytes, _) = writer.finish().expect("finishes");
    assert_eq!((count.before, count.after), (30, 30));
    assert_eq!(calls.load(Ordering::SeqCst), 30);
    assert!(bytes == reference, "the bytes differ");
}

/// An observer that overrides neither tap does nothing, and an owned observer is dropped when
/// `finish` consumes the writer: it is not returned.
#[test]
fn an_owned_observer_is_dropped_by_finish() {
    struct Dropped(Rc<Cell<bool>>);
    impl SampleObserver for Dropped {}
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    let document = Document::from(spec(5, 3, 1, SampleFormat::U16));
    let (reference, _) = unobserved(&fits(), &document);
    let dropped = Rc::new(Cell::new(false));
    let mut writer = fits()
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens")
        .with_observer(Dropped(Rc::clone(&dropped)));
    writer
        .write_image(SampleSlice::U16(&ramp(15)))
        .expect("writes");
    assert!(!dropped.get());
    let (bytes, _): (Vec<u8>, WriteReport) = writer.finish().expect("finishes");
    assert!(dropped.get(), "finish keeps the observer");
    assert!(bytes == reference);
    let mut writer = fits()
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens")
        .with_observer(Silent);
    writer
        .write_image(SampleSlice::U16(&ramp(15)))
        .expect("writes");
    assert!(writer.finish().expect("finishes").0 == reference);
}

/// A lent observer is the caller's again after a failed `finish` and after a poisoned writer is
/// dropped, holding what it was shown.
#[test]
fn a_lent_observer_keeps_its_results_on_every_path() {
    let document = Document::from(spec(5, 3, 1, SampleFormat::U16));
    let mut count = Count::default();
    let mut writer = fits()
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens")
        .with_observer(&mut count);
    writer
        .write_at(0, SampleSlice::U16(&[1, 2, 3]))
        .expect("a run");
    assert_eq!(
        kind(&writer.finish().expect_err("incomplete")),
        "InvalidRequest"
    );
    assert_eq!((count.before, count.after), (3, 3));

    let mut count = Count::default();
    let mut writer = fits()
        .plan(&document)
        .sequential(common::sinks::Failing::after(2880))
        .expect("opens")
        .with_observer(&mut count);
    assert_eq!(
        kind(
            &writer
                .write_image(SampleSlice::U16(&ramp(15)))
                .expect_err("the sink fails")
        ),
        "Io"
    );
    drop(writer);
    // Shown is not written: the taps ran before the sink failed.
    assert_eq!((count.before, count.after), (15, 15));
}

/// The writers an opener builds have no observer, and lending one is the only way to attach it.
#[test]
fn openers_build_unobserved_writers() {
    let document = Document::from(spec(5, 3, 1, SampleFormat::U16));
    let _: Writer<Vec<u8>, NoObserver> = fits()
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens");
    let _: Writer<Cursor<Vec<u8>>, NoObserver> = fits()
        .plan(&document)
        .seekable(Cursor::new(Vec::new()))
        .expect("opens");
    let mut count = Count::default();
    let _: Writer<Vec<u8>, &mut Count> = fits()
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens")
        .with_observer(&mut count);
}

// ------------------------------------------------------------------ attached code that panics

/// An observer that panics at its `n`th call of one tap.
struct Panics {
    tap: Tap,
    calls: usize,
    at: usize,
}

impl Panics {
    fn call(&mut self, tap: Tap) {
        if tap == self.tap {
            self.calls += 1;
            assert!(self.calls != self.at, "the caller's observer panicked");
        }
    }
}

impl SampleObserver for Panics {
    fn before_conversion(&mut self, _: SampleRun<'_>) {
        self.call(Tap::Before);
    }

    fn after_conversion(&mut self, _: SampleRun<'_>) {
        self.call(Tap::After);
    }
}

/// Every later call on a writer whose attached code panicked is `InvalidRequest`.
fn assert_poisoned<W: Write, O: SampleObserver>(mut writer: Writer<W, O>, what: &str) {
    for result in [
        writer.write_at(0, SampleSlice::U16(&[1])),
        writer.write_at(6, SampleSlice::U16(&[1])),
        writer.write_image(SampleSlice::U16(&ramp(15))),
    ] {
        assert_eq!(result.expect_err(what).to_string(), POISONED, "{what}");
    }
    match writer.finish() {
        Err(error) => assert_eq!(error.to_string(), POISONED, "{what}"),
        Ok(_) => panic!("{what}: finish succeeded"),
    }
}

/// Criterion 40, *Attached code that panics poisons the writer*: a panic in a `Conversion::map`
/// function or in either tap, caught around `write_at` or `write_image`, leaves a writer on
/// which `write_at`, `write_image` and `finish` all return `InvalidRequest`.
#[test]
fn attached_code_that_panics_poisons_the_writer() {
    let document = Document::from(spec(5, 3, 1, SampleFormat::U16));
    let panicking = fits().with_sample_converter(SampleConverter::new("panics", |_, _| {
        Conversion::map(|v: u16| {
            assert!(v != 7, "the caller's function panicked");
            f32::from(v)
        })
    }));
    let mut writer = panicking
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens");
    writer
        .write_at(0, SampleSlice::U16(&[1, 2, 3]))
        .expect("no panic yet");
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        writer.write_at(3, SampleSlice::U16(&[4, 7, 9]))
    }));
    assert!(
        unwound.is_err(),
        "map in write_at: the panic did not unwind"
    );
    assert_poisoned(writer, "map in write_at");
    let mut writer = panicking
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens");
    let mut samples = ramp(15);
    samples[9] = 7;
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        writer.write_image(SampleSlice::U16(&samples))
    }));
    assert!(
        unwound.is_err(),
        "map in write_image: the panic did not unwind"
    );
    assert_poisoned(writer, "map in write_image");
    for tap in [Tap::Before, Tap::After] {
        for at in [1, 2] {
            for whole in [false, true] {
                let what = format!("{tap:?} at call {at}, whole = {whole}");
                let mut writer = fits()
                    .plan(&document)
                    .sequential(Vec::new())
                    .expect("opens")
                    .with_observer(Panics { tap, calls: 0, at });
                let unwound = catch_unwind(AssertUnwindSafe(|| {
                    if whole {
                        writer.write_image(SampleSlice::U16(&ramp(15)))
                    } else {
                        writer.write_at(0, SampleSlice::U16(&[1, 2, 3]))?;
                        writer.write_at(3, SampleSlice::U16(&[4, 5, 6]))
                    }
                }));
                if whole && at == 2 {
                    // A whole one-channel image is one run: the second call never comes.
                    assert!(matches!(unwound, Ok(Ok(()))), "{what}");
                    continue;
                }
                assert!(unwound.is_err(), "{what}: the panic did not unwind");
                assert_poisoned(writer, &what);
            }
        }
    }
}

// ------------------------------------------------------------------ the conversion stage

/// Criterion 14, *A conversion does not depend on how samples arrive*: each built-in and one
/// `Conversion::map` closure give byte-identical files under every supply, both feed orders and
/// both sink kinds, and the closure is called exactly once per supplied sample.
#[test]
fn a_conversion_does_not_depend_on_how_samples_arrive() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let closure = SampleConverter::new("counts", move |_, _| {
        let counted = Arc::clone(&counted);
        Conversion::map(move |v: u16| {
            counted.fetch_add(1, Ordering::SeqCst);
            (v >> 8) as u8
        })
    });
    let converters = [
        ("normalize", SampleConverter::normalize()),
        ("physical-f32", SampleConverter::physical_f32()),
        ("physical-f64", SampleConverter::physical_f64()),
        ("closure", closure),
    ];
    // More than one scratch's worth of `F32` in each channel, and of `F64` in all.
    let (width, height, channels) = (300u32, 250u32, 2u32);
    let count = (width * height * channels) as usize;
    let samples = ramp(count);
    for (name, converter) in converters {
        let options = fits().with_sample_converter(converter);
        calls.store(0, Ordering::SeqCst);
        let reference = {
            let document = Document::from(spec(width, height, channels, SampleFormat::U16));
            let plan = options.plan(&document);
            assert!(
                plan.report()
                    .findings()
                    .iter()
                    .any(|f| f.effect() == Effect::Converted && f.subject() == Subject::Samples),
                "{name}: {}",
                plan.report()
            );
            options
                .write(Vec::new(), &document, SampleSlice::U16(&samples))
                .expect("writes")
                .0
        };
        let mut writes = 1;
        for order in [FeedOrder::Planar, FeedOrder::RowInterleaved] {
            let document = Document::from(
                spec(width, height, channels, SampleFormat::U16).with_feed_order(order),
            );
            for run in [None, Some(1), Some(width as usize), Some(7919)] {
                for seekable in [false, true] {
                    let mut writer = open(options.plan(&document), seekable);
                    supply(
                        &mut writer,
                        &document,
                        std::slice::from_ref(&samples),
                        run,
                        0,
                    );
                    let bytes = writer.finish().expect("finishes").0.into_inner();
                    assert!(
                        bytes == reference,
                        "{name}, {order:?}, runs of {run:?}, seekable = {seekable}: the bytes differ"
                    );
                    writes += 1;
                }
            }
        }
        if name == "closure" {
            assert_eq!(
                calls.load(Ordering::SeqCst),
                writes * count,
                "once per sample"
            );
        }
    }
}

/// The header records of a one-image FITS file, up to `END`, and where its data unit begins.
fn header(bytes: &[u8]) -> (Vec<String>, usize) {
    let mut records = Vec::new();
    for record in bytes.chunks(80) {
        let text = String::from_utf8(record.to_vec()).expect("ASCII");
        let end = text.starts_with("END ");
        records.push(text);
        if end {
            break;
        }
    }
    let data = (records.len() * 80).next_multiple_of(2880);
    (records, data)
}

fn named<'a>(records: &'a [String], name: &str) -> Vec<&'a str> {
    records
        .iter()
        .filter(|r| r.get(..8).is_some_and(|n| n.trim_end() == name))
        .map(String::as_str)
        .collect()
}

/// An unsigned result going to FITS is stored under its Table 11 pair: `BITPIX = 16`, the
/// writer's `BZERO = 32768`, and each stored sample the result with its sign bit flipped. The
/// header is assembled from the keyword list as the plan edited it: the stale `BLANK` is gone
/// and the scaling cards state the converted image's pair.
#[test]
fn an_unsigned_result_is_stored_under_its_table_11_pair() {
    let mut image = spec(4, 3, 1, SampleFormat::I16)
        .with_fits_scaling(0.5, 3.0)
        .expect("a pair");
    image.keywords_mut().extend([
        Keyword::literal("BITPIX", "16").with_comment("as supplied"),
        Keyword::literal("BSCALE", "0.5"),
        Keyword::literal("BZERO", "3.0"),
        Keyword::literal("BLANK", "-32768"),
        Keyword::string("OBJECT", "M31"),
    ]);
    let options = fits().with_sample_converter(SampleConverter::new("abs", |_, _| {
        Conversion::map(|v: i16| v.unsigned_abs())
    }));
    let samples: Vec<i16> = vec![
        i16::MIN,
        -32767,
        -2,
        -1,
        0,
        1,
        2,
        255,
        256,
        32766,
        32767,
        -300,
    ];
    let document = Document::from(image);
    let (bytes, report) = options
        .write(Vec::new(), &document, SampleSlice::I16(&samples))
        .expect("writes");
    let images = report.images();
    assert_eq!(
        (
            images[0].supplied_format(),
            images[0].written_format(),
            images[0].stored_format()
        ),
        (SampleFormat::I16, SampleFormat::U16, SampleFormat::I16)
    );
    assert!(images[0].unsigned_offset());
    let (records, data) = header(&bytes);
    assert_eq!(named(&records, "BITPIX").len(), 1, "{records:#?}");
    assert_eq!(
        named(&records, "BITPIX"),
        [format!(
            "{:<80}",
            "BITPIX  =                   16 / as supplied"
        )]
    );
    assert!(named(&records, "BLANK").is_empty(), "{records:#?}");
    let bzero = named(&records, "BZERO");
    assert_eq!(bzero.len(), 1, "{records:#?}");
    assert!(bzero[0].contains("32768"), "{}", bzero[0]);
    let bscale = named(&records, "BSCALE");
    assert_eq!(bscale.len(), 1, "{records:#?}");
    assert!(!bscale[0].contains("0.5"), "{}", bscale[0]);
    assert_eq!(named(&records, "OBJECT").len(), 1);
    for (i, &v) in samples.iter().enumerate() {
        let stored = &bytes[data + 2 * i..data + 2 * i + 2];
        assert_eq!(
            stored,
            (v.unsigned_abs() ^ 0x8000).to_be_bytes(),
            "sample {i}"
        );
    }
}

/// A conversion states no `BSCALE`/`BZERO` pair, and nothing is applied to its output: an `I16`
/// image under (0.5, 3) mapped to `F32` stores what the function returned, bit for bit, under a
/// header that states no pair, and the copy of `BITPIX` that described the supplied integers is
/// replaced where it stands, its comment kept.
#[test]
fn nothing_is_applied_to_a_conversions_output() {
    let mut image = spec(3, 2, 1, SampleFormat::I16)
        .with_fits_scaling(0.5, 3.0)
        .expect("a pair");
    image.keywords_mut().extend([
        Keyword::literal("BITPIX", "16").with_comment("as supplied"),
        Keyword::literal("BSCALE", "0.5"),
        Keyword::literal("BZERO", "3.0"),
    ]);
    let options = fits().with_sample_converter(SampleConverter::new("raw", |_, _| {
        Conversion::map(|v: i16| f32::from(v))
    }));
    let samples: Vec<i16> = vec![-7, 0, 1, 2, 100, i16::MAX];
    let (bytes, _) = options
        .write(
            Vec::new(),
            &Document::from(image),
            SampleSlice::I16(&samples),
        )
        .expect("writes");
    let (records, data) = header(&bytes);
    assert!(named(&records, "BSCALE").is_empty(), "{records:#?}");
    assert!(named(&records, "BZERO").is_empty(), "{records:#?}");
    let bitpix = named(&records, "BITPIX");
    assert_eq!(bitpix.len(), 1, "{records:#?}");
    assert_eq!(
        bitpix,
        [format!(
            "{:<80}",
            "BITPIX  =                  -32 / as supplied"
        )]
    );
    for (i, &v) in samples.iter().enumerate() {
        let stored = &bytes[data + 4 * i..data + 4 * i + 4];
        assert_eq!(stored, f32::from(v).to_bits().to_be_bytes(), "sample {i}");
    }
}

/// An image for which every attached converter answers `unchanged` is written bit for bit as
/// supplied: the file is the one no converter writes, and no conversion is reported.
#[test]
fn an_image_every_converter_leaves_alone_is_written_as_supplied() {
    let document = Document::from(spec(6, 4, 2, SampleFormat::U16));
    let (reference, _) = unobserved(&fits(), &document);
    let options = fits()
        .with_sample_converter(SampleConverter::new("a", |_, _| Conversion::unchanged()))
        .with_sample_converter(SampleConverter::physical_f32().where_refused());
    let (bytes, report) = options
        .write(Vec::new(), &document, SampleSlice::U16(&ramp(48)))
        .expect("writes");
    assert!(bytes == reference, "the bytes differ");
    // Bit for bit as supplied: each stored sample is the supplied one under the flip alone.
    let (_, data) = header(&bytes);
    for (i, v) in ramp(48).into_iter().enumerate() {
        assert_eq!(
            bytes[data + 2 * i..data + 2 * i + 2],
            (v ^ 0x8000).to_be_bytes(),
            "{i}"
        );
    }
    assert!(
        report
            .findings()
            .iter()
            .all(|f| f.effect() != Effect::Converted)
    );
    assert_eq!(report.images()[0].written_format(), SampleFormat::U16);
}

/// A converted image keeps its geometry: the header of an `F32` normalization of a 6 × 4 × 2
/// image states the same three axes as the unconverted one.
#[test]
fn a_conversion_keeps_the_geometry() {
    let document = Document::from(spec(6, 4, 2, SampleFormat::U16));
    let (plain, _) = unobserved(&fits(), &document);
    let mut count = Count::default();
    let mut writer = fits()
        .with_sample_converter(SampleConverter::normalize())
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens")
        .with_observer(&mut count);
    writer
        .write_image(SampleSlice::U16(&ramp(48)))
        .expect("writes");
    let (converted, _) = writer.finish().expect("finishes");
    let axes = |bytes: &[u8]| -> Vec<String> {
        let (records, _) = header(bytes);
        ["NAXIS", "NAXIS1", "NAXIS2", "NAXIS3"]
            .iter()
            .flat_map(|n| named(&records, n).into_iter().map(str::to_owned))
            .collect()
    };
    assert_eq!(axes(&converted), axes(&plain));
    // Both data units fill one block: 48 samples of two bytes, and of four.
    assert_eq!(converted.len(), plain.len());
    assert_eq!((count.before, count.after), (48, 48));
}

/// The conversion scratch is 256 KiB: a whole channel of 75 000 samples converted to `F32` is
/// shown after the conversion in pieces of at most 65 536 samples, and the first piece is that
/// long. Before the conversion, the pieces are the same.
#[test]
fn the_conversion_scratch_is_256_kib() {
    let document = Document::from(spec(300, 250, 1, SampleFormat::U16));
    let mut log = Log::default();
    let mut writer = halving()
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens")
        .with_observer(&mut log);
    writer
        .write_image(SampleSlice::U16(&ramp(75_000)))
        .expect("writes");
    writer.finish().expect("finishes");
    let pieces = |tap: Tap| -> Vec<Range<usize>> {
        log.shown
            .iter()
            .filter(|s| s.tap == tap)
            .map(|s| s.range.clone())
            .collect()
    };
    assert_eq!(pieces(Tap::After), [0..65_536, 65_536..75_000]);
    assert_eq!(pieces(Tap::Before), pieces(Tap::After));
}

/// `Samples` is the type a caller's buffer is, and a run is shown from it unchanged.
#[test]
fn a_run_borrows_the_callers_samples() {
    let samples = Samples::U16(ramp(15));
    let mut log = Log::default();
    let document = Document::from(spec(5, 3, 1, SampleFormat::U16));
    let mut writer = fits()
        .plan(&document)
        .sequential(Vec::new())
        .expect("opens")
        .with_observer(&mut log);
    writer.write_image(samples.as_slice()).expect("writes");
    writer.finish().expect("finishes");
    assert_eq!(log.shown.len(), 2);
    assert_eq!(log.shown[0].range, 0..15);
    assert!(log.shown[0].bits == bits(samples.as_slice()));
}
