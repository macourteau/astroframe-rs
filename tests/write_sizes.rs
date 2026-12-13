//! *A plan costs time linear in the metadata and independent of image size*: planning reads no
//! sample, so what it allocates for a 65535 × 65535 × 4 `Float64` description, about 137 GB of
//! samples, is what it allocates for a 1 × 1 × 4 one carrying the same metadata, to the byte,
//! and the residency query allocates nothing. Both with no sample converter and with
//! `SampleConverter::normalize()` attached, and each plan succeeds.
//!
//! Where `usize` has 32 bits that sample count does not fit, and the image is 16384 × 16384 × 4
//! in its place; the `i686` lane runs this file for that case.
//!
//! The size of an image is what step 6c compares with the reader's limits, so the plans are
//! made under limits the huge image stays inside: the notes a size raises are findings the plan
//! states, not the cost of planning. One test, since the counter is the process's.

#![cfg(feature = "write")]

#[path = "common/alloc.rs"]
mod alloc;

use astroframe::{
    Codec, Compression, Document, Format, ImageSpec, Limits, SampleConverter, SampleFormat,
    SampleRange, SinkKind, Supply, WriteOptions,
};

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

/// The widest image this target can describe at the criterion's shape.
const SIDE: u32 = if usize::BITS > 32 { 65_535 } else { 16_384 };

fn planned(options: &WriteOptions, document: &Document) -> usize {
    alloc::reset();
    let plan = options.plan(document);
    let total = alloc::total();
    assert!(
        !plan.is_refused(),
        "{:?}: {}",
        options.format,
        plan.report()
    );
    alloc::reset();
    let _ = plan.residency(SinkKind::Sequential, Supply::Runs);
    assert_eq!(alloc::total(), 0, "the residency query allocates nothing");
    total
}

#[test]
fn a_plans_cost_is_independent_of_the_image_size() {
    // `normalize` takes a float image by its stated range, so both carry one.
    let described = |side: u32| {
        let mut spec = ImageSpec::new(side, side, 4, SampleFormat::F64).expect("sizes");
        spec.bounds = SampleRange::new(0.0, 1.0);
        Document::from(spec)
    };
    let (huge, tiny) = (described(SIDE), described(1));
    let mut limits = Limits::default();
    limits.total_samples = u64::MAX;
    limits.decoded_output_bytes = u64::MAX;
    limits.materialized_bytes = u64::MAX;
    limits.skipped_block_bytes = u64::MAX;
    let new = |format| WriteOptions::new(format).with_limits(limits);
    let mut options = Vec::new();
    if cfg!(feature = "fits") {
        options.push(new(Format::Fits));
    }
    if cfg!(feature = "xisf") {
        options.push(new(Format::Xisf));
        options.push(
            new(Format::Xisf).with_compression(Compression::new(Codec::Lz4).with_shuffle(true)),
        );
    }
    let normalized: Vec<WriteOptions> = options
        .iter()
        .map(|o| {
            o.clone()
                .with_sample_converter(SampleConverter::normalize())
        })
        .collect();
    for options in options.iter().chain(&normalized) {
        let huge = planned(options, &huge);
        let tiny = planned(options, &tiny);
        assert_eq!(huge, tiny, "{:?}", options);
        // A plan holds its findings and its copy of the document's lists, not a sample buffer.
        assert!(huge < 4096, "{huge} bytes");
    }
}
