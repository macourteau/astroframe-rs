//! The options of a write, `WriteOptions` and the enums its fields take: their defaults, their
//! setters, their derives and their wire spellings. What the plan does with each setting is
//! graded in `tests/write_validation.rs`.
//!
//! The shapes that must not compile (no equality on the options, no literal construction, no
//! `Codec::Lz4Hc`, the `#[non_exhaustive]` enums) are `compile_fail` doctests in
//! `src/write/mod.rs`.

#![cfg(feature = "write")]

use std::fmt::Debug;
use std::hash::Hash;
use std::time::{Duration, SystemTime};

use astroframe::{
    BlockLocation, ByteOrder, Checksum, Codec, Compression, Conformance, Document, FitsLayout,
    FitsStringPadding, Format, ImageSpec, Limits, SampleFormat, Subblocks, WriteOptions,
};

fn copy_enum<T: Clone + Copy + Debug + PartialEq + Eq + Hash>() {}
fn defaulted<T: Default>() {}
fn shared<T: Send + Sync + Clone + Debug>() {}

/// Every field, by name: a field added or removed, or one whose type changes, fails to compile
/// here. The binding of a `#[non_exhaustive]` struct outside its crate needs `..`, so the count
/// is the assertion beside it.
fn fields(options: &WriteOptions) -> usize {
    let WriteOptions {
        format,
        conformance,
        limits,
        compression,
        checksum,
        byte_order,
        location,
        block_alignment,
        max_inline_block_bytes,
        creator_application,
        creator_os,
        creation_time,
        fits_layout,
        fits_string_padding,
        fits_checksum,
        ..
    } = options;
    let _: (&Format, &Conformance, &Limits) = (format, conformance, limits);
    let _: (&Option<Compression>, &Option<Checksum>) = (compression, checksum);
    let _: (&ByteOrder, &BlockLocation, &u16, &u16) = (
        byte_order,
        location,
        block_alignment,
        max_inline_block_bytes,
    );
    let _: (&Option<String>, &Option<String>, &Option<SystemTime>) =
        (creator_application, creator_os, creation_time);
    let _: (&FitsLayout, &FitsStringPadding, &bool) =
        (fits_layout, fits_string_padding, fits_checksum);
    15
}

#[test]
fn the_options_have_fifteen_flat_fields() {
    let options = WriteOptions::new(Format::Fits);
    assert_eq!(fields(&options), 15);
    // `Debug` lists them, and nothing else: no nested per-format struct.
    let debug = format!("{options:?}");
    for name in [
        "format",
        "conformance",
        "limits",
        "compression",
        "checksum",
        "byte_order",
        "location",
        "block_alignment",
        "max_inline_block_bytes",
        "creator_application",
        "creator_os",
        "creation_time",
        "fits_layout",
        "fits_string_padding",
        "fits_checksum",
    ] {
        assert!(debug.contains(&format!("{name}:")), "{name} in {debug}");
    }
    // Beside them, by hand, the names of the attached converters.
    assert!(
        debug.ends_with("metadata_converters: [], sample_converters: [] }"),
        "{debug}"
    );
}

#[test]
fn new_gives_every_default() {
    for format in [Format::Fits, Format::Xisf] {
        let o = WriteOptions::new(format);
        assert_eq!(o.format, format);
        assert_eq!(o.conformance, Conformance::Strict);
        assert_eq!(o.conformance, Conformance::default());
        assert_eq!(o.limits, Limits::default());
        assert_eq!(o.compression, None);
        assert_eq!(o.checksum, None);
        assert_eq!(o.byte_order, ByteOrder::Little);
        assert_eq!(o.location, BlockLocation::Attachment);
        assert_eq!(o.location, BlockLocation::default());
        assert_eq!(o.block_alignment, 0);
        assert_eq!(o.max_inline_block_bytes, 0);
        assert_eq!(o.creator_application, None);
        assert_eq!(o.creator_os, None);
        assert_eq!(o.creation_time, None);
        assert_eq!(o.fits_layout, FitsLayout::Derived);
        assert_eq!(o.fits_layout, FitsLayout::default());
        assert_eq!(o.fits_string_padding, FitsStringPadding::Eight);
        assert_eq!(o.fits_string_padding, FitsStringPadding::default());
        assert!(!o.fits_checksum);
    }
}

#[test]
fn each_setter_sets_its_field_and_no_other() {
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let limits = Limits::default().with_images_per_source(3);
    let compression = Compression::new(Codec::Lz4);
    let base = WriteOptions::new(Format::Xisf);
    let reference = format!("{base:?}");
    let o = base
        .clone()
        .with_conformance(Conformance::Lenient)
        .with_limits(limits)
        .with_compression(compression)
        .with_checksum(Checksum::Sha3_512)
        .with_byte_order(ByteOrder::Big)
        .with_location(BlockLocation::EmbeddedBase16)
        .with_block_alignment(4096)
        .with_max_inline_block_bytes(65_535)
        .with_creator_application("app 1.0")
        .with_creator_os("Linux")
        .with_creation_time(time)
        .with_fits_layout(FitsLayout::Extensions)
        .with_fits_string_padding(FitsStringPadding::Natural)
        .with_fits_checksum(true);
    assert_eq!(o.format, Format::Xisf);
    assert_eq!(o.conformance, Conformance::Lenient);
    assert_eq!(o.limits, limits);
    assert_eq!(o.compression, Some(compression));
    assert_eq!(o.checksum, Some(Checksum::Sha3_512));
    assert_eq!(o.byte_order, ByteOrder::Big);
    assert_eq!(o.location, BlockLocation::EmbeddedBase16);
    assert_eq!(o.block_alignment, 4096);
    assert_eq!(o.max_inline_block_bytes, 65_535);
    assert_eq!(o.creator_application.as_deref(), Some("app 1.0"));
    assert_eq!(o.creator_os.as_deref(), Some("Linux"));
    assert_eq!(o.creation_time, Some(time));
    assert_eq!(o.fits_layout, FitsLayout::Extensions);
    assert_eq!(o.fits_string_padding, FitsStringPadding::Natural);
    assert!(o.fits_checksum);
    // The setters are by value: the value they started from is untouched.
    assert_eq!(format!("{base:?}"), reference);
}

#[test]
fn compression_new_and_its_setters() {
    for codec in [Codec::Zlib, Codec::Lz4, Codec::Zstd] {
        let c = Compression::new(codec);
        assert_eq!(c.codec, codec);
        assert!(!c.shuffle);
        assert_eq!(c.level, None);
        assert_eq!(c.subblocks, Subblocks::Auto);
        let set = c
            .with_shuffle(true)
            .with_level(7)
            .with_subblocks(Subblocks::Bytes(9));
        assert_eq!(
            (set.codec, set.shuffle, set.level, set.subblocks),
            (codec, true, Some(7), Subblocks::Bytes(9))
        );
    }
    assert_eq!(Subblocks::default(), Subblocks::Auto);
}

#[test]
fn the_wire_spellings() {
    assert_eq!(
        [Codec::Zlib, Codec::Lz4, Codec::Zstd].map(|c| c.as_str()),
        ["zlib", "lz4", "zstd"]
    );
    assert_eq!(
        [
            Checksum::Sha1,
            Checksum::Sha256,
            Checksum::Sha512,
            Checksum::Sha3_256,
            Checksum::Sha3_512
        ]
        .map(|c| c.as_str()),
        ["sha-1", "sha-256", "sha-512", "sha3-256", "sha3-512"]
    );
}

#[test]
fn the_derives() {
    shared::<WriteOptions>();
    copy_enum::<Conformance>();
    copy_enum::<Compression>();
    copy_enum::<Codec>();
    copy_enum::<Checksum>();
    copy_enum::<BlockLocation>();
    copy_enum::<Subblocks>();
    copy_enum::<FitsLayout>();
    copy_enum::<FitsStringPadding>();
    defaulted::<Conformance>();
    defaulted::<BlockLocation>();
    defaulted::<Subblocks>();
    defaulted::<FitsLayout>();
    defaulted::<FitsStringPadding>();
}

/// One options value, shared by reference across threads, plans each thread's document.
#[test]
fn one_options_value_serves_a_batch_across_threads() {
    let options = WriteOptions::new(Format::Xisf);
    let plans: Vec<bool> = std::thread::scope(|scope| {
        let handles: Vec<_> = (1..=4)
            .map(|width| {
                let options = &options;
                scope.spawn(move || {
                    let image = ImageSpec::new(width, 2, 1, SampleFormat::U8).expect("sizes");
                    options.plan(&Document::from(image)).is_refused()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("joins"))
            .collect()
    });
    assert_eq!(plans.len(), 4);
}
