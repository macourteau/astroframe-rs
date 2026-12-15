//! *A metadata converter's comparison skips a list still on the snapshot's allocation*: what
//! a converter that touches nothing adds to a plan does not grow with the lists it was handed.
//!
//! One test in its own binary: the counting allocator is the process's, and a second test, or
//! the harness running one, allocates beside it.

#![cfg(all(feature = "write", any(feature = "fits", feature = "xisf")))]

#[path = "common/alloc.rs"]
mod alloc;

use astroframe::{Document, Format, ImageSpec, Keyword, Limits, SampleFormat, WriteOptions};

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;

fn planned(options: &WriteOptions, document: &Document) -> usize {
    alloc::reset();
    let plan = options.plan(document);
    let total = alloc::total();
    drop(plan);
    total
}

/// A metadata converter's comparison skips a list still on the snapshot's allocation, without
/// reading it: what a converter that touches nothing adds to a plan is the same for a list of
/// one keyword as for a list of four thousand.
#[test]
fn an_untouched_list_is_not_compared() {
    let document = |keywords: usize| {
        let mut image = ImageSpec::new(4, 4, 1, SampleFormat::U16).expect("sizes");
        let list: Vec<Keyword> = (0..keywords)
            .map(|i| Keyword::literal(&format!("K{i}"), "1"))
            .collect();
        *image.keywords_mut() = list.clone();
        image.properties_mut().clear();
        let mut document = Document::from(image);
        *document.keywords_mut() = list;
        document
    };
    let target = if cfg!(feature = "fits") {
        Format::Fits
    } else {
        Format::Xisf
    };
    let mut limits = Limits::default();
    limits.fits_header_cards = u32::MAX;
    let plain = WriteOptions::new(target).with_limits(limits);
    let idle = plain.clone().with_metadata_converter("idle", |_, _| {});
    let added = |keywords: usize| {
        let document = document(keywords);
        planned(&idle, &document) as i64 - planned(&plain, &document) as i64
    };
    // The first plan of a process initializes what the standard library keeps lazily.
    let _ = added(1);
    assert_eq!(added(1), added(4096));
}
