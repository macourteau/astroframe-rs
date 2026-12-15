//! The write surface, named whole: every type, every variant and every constructor and method of
//! the public write API, each method by its signature. The file is gated on `write` alone, so the
//! powerset compiles it with `fits`, `xisf` and `checksum` each on and off: a write item that
//! depended on one of them, or changed shape with it, fails to compile here. The description
//! types' signatures are named in `tests/write_description.rs`.

#![cfg(feature = "write")]
// Spelling each signature out whole is what this file is for.
#![allow(clippy::type_complexity)]

use std::fs::File;
use std::io::Cursor;
use std::path::Path;

use astroframe::{
    BlockLocation, ByteOrder, Cause, Change, Checksum, Codec, Compression, Conformance, Conversion,
    ConvertContext, Document, Effect, FeedOrder, Finding, FitsLayout, FitsStringPadding, Format,
    ImageReport, ImageSpec, Limits, NoObserver, Residency, Result, SampleConverter, SampleFormat,
    SampleObserver, SampleRange, SampleRun, SampleSlice, Scaling, SinkKind, Subblocks, Subject,
    Supply, WriteOptions, WritePlan, WriteReport, Writer,
};

/// Every variant of every write enum, by name.
#[test]
fn every_variant_is_named() {
    let _ = [FeedOrder::Planar, FeedOrder::RowInterleaved];
    let _ = [Conformance::Strict, Conformance::Lenient];
    let codecs = [Codec::Zlib, Codec::Lz4, Codec::Zstd];
    let checksums = [
        Checksum::Sha1,
        Checksum::Sha256,
        Checksum::Sha512,
        Checksum::Sha3_256,
        Checksum::Sha3_512,
    ];
    let _ = [
        BlockLocation::Attachment,
        BlockLocation::EmbeddedBase64,
        BlockLocation::EmbeddedBase16,
    ];
    let _ = [Subblocks::Auto, Subblocks::Whole, Subblocks::Bytes(7)];
    let _ = [
        FitsLayout::Derived,
        FitsLayout::PrimaryImage,
        FitsLayout::Extensions,
    ];
    let _ = [FitsStringPadding::Eight, FitsStringPadding::Natural];
    let keyword = astroframe::Keyword::string("OBJECT", "M31");
    let property = astroframe::Property::new(
        "Observation:Object:Name",
        astroframe::PropertyType::String,
        "M31",
    );
    let _ = [
        Subject::Samples,
        Subject::Attribute("bounds"),
        Subject::Keyword(&keyword),
        Subject::Property(&property),
        Subject::Keywords,
        Subject::Properties,
        Subject::Setting("format"),
        Subject::Document,
    ];
    let _ = [
        Effect::Refused,
        Effect::NotWritten,
        Effect::Altered,
        Effect::Converted,
        Effect::NonConforming,
        Effect::Note,
    ];
    let _ = [
        Cause::Invalid,
        Cause::TargetFormat,
        Cause::Conformance,
        Cause::WriterOwned,
        Cause::Build,
        Cause::ValueUnavailable,
        Cause::ReaderLimits,
        Cause::Converter,
        Cause::Declined,
    ];
    let _ = [
        Change::Removed,
        Change::Added,
        Change::Replaced,
        Change::Reordered,
    ];
    let _ = [SinkKind::Sequential, SinkKind::Seekable];
    let _ = [Supply::Whole, Supply::Runs];
    // `Residency`'s variants are `#[non_exhaustive]`: they are read, and never built, outside
    // the crate.
    let residency = WriteOptions::new(Format::Fits)
        .plan(&Document::from(
            ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes"),
        ))
        .residency(SinkKind::Sequential, Supply::Whole);
    let bytes = match residency {
        Residency::Streaming { bytes, .. }
        | Residency::Image { bytes, .. }
        | Residency::Unit { bytes, .. } => bytes,
        _ => unreachable!("a residency of another class"),
    };
    assert_eq!(bytes, residency.bytes());
    let _: [&'static str; 3] = codecs.map(|c| c.as_str());
    let _: [&'static str; 5] = checksums.map(|c| c.as_str());
    let _ = NoObserver;
}

fn copy_default<T: Clone + Copy + std::fmt::Debug + Default>() {}
fn clone_debug<T: Clone + std::fmt::Debug>() {}

/// The observer types carry the derives the surface states.
#[test]
fn the_observer_types_have_their_derives() {
    copy_default::<NoObserver>();
    clone_debug::<SampleRun<'static>>();
}

/// The options, the compression settings, the converters and the observer, each method by its
/// signature: a function item coerces to a function pointer of exactly its own type. A method
/// that takes `impl Trait` has no such pointer, and is called instead.
#[test]
fn the_options_and_the_hooks_have_the_stated_signatures() {
    let _: fn(Format) -> WriteOptions = WriteOptions::new;
    let _: fn(WriteOptions, Conformance) -> WriteOptions = WriteOptions::with_conformance;
    let _: fn(WriteOptions, Limits) -> WriteOptions = WriteOptions::with_limits;
    let _: fn(WriteOptions, Compression) -> WriteOptions = WriteOptions::with_compression;
    let _: fn(WriteOptions, Checksum) -> WriteOptions = WriteOptions::with_checksum;
    let _: fn(WriteOptions, ByteOrder) -> WriteOptions = WriteOptions::with_byte_order;
    let _: fn(WriteOptions, BlockLocation) -> WriteOptions = WriteOptions::with_location;
    let _: fn(WriteOptions, u16) -> WriteOptions = WriteOptions::with_block_alignment;
    let _: fn(WriteOptions, u16) -> WriteOptions = WriteOptions::with_max_inline_block_bytes;
    let _: fn(WriteOptions, std::time::SystemTime) -> WriteOptions =
        WriteOptions::with_creation_time;
    let _: fn(WriteOptions, FitsLayout) -> WriteOptions = WriteOptions::with_fits_layout;
    let _: fn(WriteOptions, FitsStringPadding) -> WriteOptions =
        WriteOptions::with_fits_string_padding;
    let _: fn(WriteOptions, bool) -> WriteOptions = WriteOptions::with_fits_checksum;
    let _: fn(WriteOptions, SampleConverter) -> WriteOptions = WriteOptions::with_sample_converter;
    let _: fn(&WriteOptions, &Document) -> WritePlan = WriteOptions::plan;
    let _: fn(
        &WriteOptions,
        Vec<u8>,
        &Document,
        SampleSlice<'_>,
    ) -> Result<(Vec<u8>, WriteReport)> = WriteOptions::write::<Vec<u8>>;
    let options = WriteOptions::new(Format::Fits)
        .with_creator_application("app")
        .with_creator_os("os")
        .with_metadata_converter("m", |_: &mut Document, _: &ConvertContext| {});
    let _: fn(&WriteOptions, &Path, &Document, SampleSlice<'_>) -> Result<(File, WriteReport)> =
        |o, p, d, s| o.write_file(p, d, s);
    let _ = options;

    let _: fn(Codec) -> Compression = Compression::new;
    let _: fn(Compression, bool) -> Compression = Compression::with_shuffle;
    let _: fn(Compression, i32) -> Compression = Compression::with_level;
    let _: fn(Compression, Subblocks) -> Compression = Compression::with_subblocks;
    let _: fn(&ConvertContext) -> Format = ConvertContext::target;

    let _: fn() -> SampleConverter = SampleConverter::normalize;
    let _: fn() -> SampleConverter = SampleConverter::physical_f32;
    let _: fn() -> SampleConverter = SampleConverter::physical_f64;
    let _: fn(SampleConverter) -> SampleConverter = SampleConverter::where_refused;
    let _ = SampleConverter::new("c", |_: &ImageSpec, _: &ConvertContext| {
        Conversion::unchanged()
    });
    let _: fn() -> Conversion = Conversion::unchanged;
    let _: fn(Conversion, SampleRange) -> Conversion = Conversion::with_bounds;
    let _ = Conversion::map(|v: u16| f32::from(v));
    let _ = Conversion::decline("why");

    observer_signatures();
}

/// The plan, its report, the findings and the writer, each method by its signature.
#[test]
fn the_plan_the_report_and_the_writer_have_the_stated_signatures() {
    let _: fn(&WritePlan) -> &WriteReport = WritePlan::report;
    let _: fn(&WritePlan) -> bool = WritePlan::is_refused;
    let _: fn(&WritePlan) -> bool = WritePlan::samples_lossless;
    let _: fn(&WritePlan) -> bool = WritePlan::metadata_lossless;
    let _: fn(&WritePlan) -> bool = WritePlan::is_lossless;
    let _: fn(&WritePlan) -> bool = WritePlan::is_verbatim;
    let _: fn(&WritePlan) -> &Document = WritePlan::document;
    let _: fn(&WritePlan, SinkKind, Supply) -> Residency = WritePlan::residency;
    let _: fn(WritePlan) -> Result<WritePlan> = WritePlan::require_lossless;
    let _: fn(WritePlan, Vec<u8>) -> Result<Writer<Vec<u8>>> = WritePlan::sequential::<Vec<u8>>;
    let _: fn(WritePlan, Cursor<Vec<u8>>) -> Result<Writer<Cursor<Vec<u8>>>> =
        WritePlan::seekable::<Cursor<Vec<u8>>>;
    let _: fn(WritePlan, &Path) -> Result<Writer<File>> = |p, path| p.create(path);

    let _: fn(&WriteReport) -> Format = WriteReport::target;
    let _: fn(&WriteReport) -> bool = WriteReport::is_refused;
    let _: fn(&WriteReport) -> bool = WriteReport::samples_lossless;
    let _: fn(&WriteReport) -> bool = WriteReport::metadata_lossless;
    let _: fn(&WriteReport) -> bool = WriteReport::is_lossless;
    let _: fn(&WriteReport) -> bool = WriteReport::is_verbatim;
    let _: fn(&WriteReport) -> bool = WriteReport::is_conforming;
    let _: fn(&WriteReport) -> &[Finding] = WriteReport::findings;
    let _: fn(&WriteReport) -> &[ImageReport] = WriteReport::images;
    let _: fn(&WriteReport) -> Option<u64> = WriteReport::bytes_written;

    let _: fn(&ImageReport) -> SampleFormat = ImageReport::supplied_format;
    let _: fn(&ImageReport) -> SampleFormat = ImageReport::written_format;
    let _: fn(&ImageReport) -> SampleFormat = ImageReport::stored_format;
    let _: fn(&ImageReport) -> Option<Scaling> = ImageReport::scaling;
    let _: fn(&ImageReport) -> bool = ImageReport::unsigned_offset;
    let _: fn(&ImageReport) -> Option<Compression> = ImageReport::compression;
    let _: fn(&ImageReport) -> Option<u64> = ImageReport::stored_bytes;

    let _: fn(&Finding) -> Option<usize> = Finding::image;
    let _: for<'a> fn(&'a Finding) -> Subject<'a> = Finding::subject;
    let _: fn(&Finding) -> Option<usize> = Finding::position;
    let _: fn(&Finding) -> Effect = Finding::effect;
    let _: fn(&Finding) -> Option<Cause> = Finding::cause;
    let _: fn(&Finding) -> Option<Change> = Finding::change;
    let _: fn(&Finding) -> Option<&str> = Finding::converter;
    let _: fn(&Finding) -> &str = Finding::detail;
    let _: fn(&Residency) -> u64 = Residency::bytes;

    writer_signatures();
}

/// The observer and the run, at named lifetimes: a method generic over a lifetime coerces to a
/// pointer at one.
fn observer_signatures<'a: 'b, 'b, 'o: 'b>() {
    let _: fn(&'b mut NoObserver, SampleRun<'a>) =
        <NoObserver as SampleObserver>::before_conversion;
    let _: fn(&'b mut NoObserver, SampleRun<'a>) = <NoObserver as SampleObserver>::after_conversion;
    let _: fn(&'b mut &'o mut NoObserver, SampleRun<'a>) =
        <&'o mut NoObserver as SampleObserver>::before_conversion;
    let _: fn(&'b mut &'o mut NoObserver, SampleRun<'a>) =
        <&'o mut NoObserver as SampleObserver>::after_conversion;
    let _: fn(&'b SampleRun<'a>) -> usize = SampleRun::<'a>::image;
    let _: fn(&'b SampleRun<'a>) -> u32 = SampleRun::<'a>::channel;
    let _: fn(&'b SampleRun<'a>) -> std::ops::Range<usize> = SampleRun::<'a>::range;
    let _: fn(&'b SampleRun<'a>) -> SampleSlice<'a> = SampleRun::<'a>::samples;
}

/// The writer, unobserved and observed, at named lifetimes.
fn writer_signatures<'a, 'b, 'o: 'b>() {
    type Observed<'o> = Writer<Vec<u8>, &'o mut NoObserver>;
    let _: fn(Writer<Vec<u8>>, &'o mut NoObserver) -> Observed<'o> =
        Writer::with_observer::<&'o mut NoObserver>;
    let _: fn(&'b Observed<'o>) -> &'b WriteReport = Writer::report;
    let _: fn(&'b Observed<'o>) -> bool = Writer::is_seekable;
    let _: fn(&'b Observed<'o>) -> Option<usize> = Writer::image_index;
    let _: fn(&'b Observed<'o>) -> usize = Writer::remaining;
    let _: fn(&'b mut Observed<'o>, SampleSlice<'a>) -> Result<()> = Writer::write_image;
    let _: fn(&'b mut Observed<'o>, usize, SampleSlice<'a>) -> Result<()> = Writer::write_at;
    let _: fn(Observed<'o>) -> Result<(Vec<u8>, WriteReport)> = Writer::finish;
}
