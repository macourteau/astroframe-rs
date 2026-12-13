//! *A plan costs time linear in the metadata and independent of image size*: planning reads no
//! sample, so what it allocates for a 65535 × 65535 × 4 `Float64` description is what it
//! allocates for a 1 × 1 one, to the byte, and the residency query allocates nothing.

#![cfg(feature = "write")]

#[path = "common/alloc.rs"]
mod alloc;

use astroframe::{
    Codec, Compression, Document, Format, ImageSpec, SampleFormat, SinkKind, Supply, WriteOptions,
};

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

fn planned(options: &WriteOptions, document: &Document) -> usize {
    alloc::reset();
    let plan = options.plan(document);
    let total = alloc::total();
    alloc::reset();
    let _ = plan.residency(SinkKind::Sequential, Supply::Runs);
    assert_eq!(alloc::total(), 0, "the residency query allocates nothing");
    total
}

#[test]
fn a_plans_cost_is_independent_of_the_image_size() {
    let huge = ImageSpec::new(65_535, 65_535, 4, SampleFormat::F64).expect("sizes");
    let tiny = ImageSpec::new(1, 1, 4, SampleFormat::F64).expect("sizes");
    let mut options = vec![WriteOptions::new(Format::Fits)];
    if cfg!(feature = "xisf") {
        options.push(WriteOptions::new(Format::Xisf));
        options.push(
            WriteOptions::new(Format::Xisf)
                .with_compression(Compression::new(Codec::Lz4).with_shuffle(true)),
        );
    }
    for options in &options {
        let huge = planned(options, &Document::from(huge.clone()));
        let tiny = planned(options, &Document::from(tiny.clone()));
        assert_eq!(huge, tiny, "{:?}", options.format);
        // A plan holds its findings and its copy of the document's lists, not a sample buffer.
        assert!(huge < 4096, "{huge} bytes");
    }
}
