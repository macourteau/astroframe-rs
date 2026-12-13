//! Criterion: *Each feature combination does what the features table says* — the row for the
//! shared types.
//!
//! This file carries no `cfg` line, on purpose, and that is the whole test: it names every
//! public item that sits under no feature gate, so it compiles in all 32 combinations of
//! `read`, `write`, `fits`, `xisf` and `checksum` or the powerset lane fails on it. An item
//! that picks up a gate stops this file compiling in every combination without its feature,
//! and one that is added to the shared surface belongs in the list below.
//!
//! A direction gates its own items and they are not here: `Reader`, `Chunk`, `Chunks`,
//! `DecodeOptions`, `EqualLengthSubblocks`, `Source`, `Sequential`, `Seekable` and `Image`
//! exist under `read`. A format gates none, so nothing here depends on `fits` or `xisf`.

use astroframe::{
    BlockBytes, BlockDimensions, Bounds, BoundsUnavailable, ByteOrder, Cfa, ColorSpace,
    DeclineClass, DeclineReason, DisplayChannels, DisplayFunction, Error, F64Iter, Format,
    Geometry, Granularity, Header, ImageType, Keyword, KeywordIter, KeywordOrigin, Keywords,
    Limits, Normalizer, Orientation, PixelStorage, Properties, Property, PropertyBlock,
    PropertyIter, PropertyScope, PropertyType, PropertyUnavailable, PropertyValue, Resolution,
    ResolutionUnit, Result, RowOrder, Sample, SampleFormat, SampleRange, SampleSlice, Samples,
    Scaling, ValueKind,
};

/// Names a type without needing a value of it: most of these are built by a reader alone.
fn named<T: ?Sized>() -> &'static str {
    std::any::type_name::<T>()
}

#[test]
fn every_shared_type_is_named_with_no_feature() {
    let names = [
        // The error surface.
        named::<Error>(),
        named::<Result<()>>(),
        // The header and every type it reports.
        named::<Format>(),
        named::<Header>(),
        named::<Geometry>(),
        named::<Granularity>(),
        named::<Bounds>(),
        named::<BoundsUnavailable>(),
        named::<ColorSpace>(),
        named::<PixelStorage>(),
        named::<ImageType>(),
        named::<Orientation>(),
        named::<RowOrder>(),
        named::<DeclineClass>(),
        named::<DeclineReason>(),
        // The caps.
        named::<Limits>(),
        // The metadata types.
        named::<Keyword>(),
        named::<Keywords<'static>>(),
        named::<KeywordIter<'static>>(),
        named::<KeywordOrigin>(),
        named::<ValueKind>(),
        named::<Property>(),
        named::<Properties<'static>>(),
        named::<PropertyIter<'static>>(),
        named::<PropertyScope>(),
        named::<PropertyType>(),
        named::<PropertyValue>(),
        named::<PropertyUnavailable>(),
        named::<ByteOrder>(),
        named::<BlockDimensions>(),
        named::<PropertyBlock>(),
        named::<BlockBytes>(),
        named::<Cfa>(),
        named::<Resolution>(),
        named::<ResolutionUnit>(),
        named::<DisplayFunction>(),
        named::<DisplayChannels>(),
        // Samples.
        named::<Samples>(),
        named::<SampleSlice<'static>>(),
        named::<F64Iter<'static>>(),
        named::<SampleFormat>(),
        // The normalization primitive.
        named::<Normalizer>(),
        named::<SampleRange>(),
        named::<Scaling>(),
    ];
    assert!(names.iter().all(|name| name.contains("astroframe")));
}

/// `Sample` is a trait, so it is named as a bound.
fn widened<T: Sample>(raw: T) -> f64 {
    raw.widen()
}

/// With no direction a build is the shared types and the normalization primitive, and the
/// primitive works: this runs under `--no-default-features`.
#[test]
fn the_normalization_primitive_runs_with_no_feature() {
    let range = SampleRange::unsigned_default(16).expect("a 16-bit range");
    let normalizer = Normalizer::new(None, range);
    assert_eq!(normalizer.normalize(0u16).to_bits(), 0.0f32.to_bits());
    assert_eq!(normalizer.normalize(u16::MAX).to_bits(), 1.0f32.to_bits());
    assert_eq!(widened(7u8).to_bits(), 7.0f64.to_bits());

    let scaled = Normalizer::new(
        Some(Scaling::Fits {
            bscale: 1.0,
            bzero: 32768.0,
        }),
        range,
    );
    assert_eq!(scaled.normalize(i16::MIN).to_bits(), 0.0f32.to_bits());

    let samples = Samples::zeroed(SampleFormat::U16, 4);
    assert_eq!(samples.format(), SampleFormat::U16);
    assert_eq!(Limits::default(), Limits::default());
}

/// `PropertyType::as_str` exists in every configuration and is the inverse of `classify` on
/// the primary names of XISF §8.4.4.
#[test]
fn a_property_type_names_itself_with_no_feature() {
    const PRIMARY: [&str; 51] = [
        "Boolean",
        "Int8",
        "UInt8",
        "Int16",
        "UInt16",
        "Int32",
        "UInt32",
        "Int64",
        "UInt64",
        "Int128",
        "UInt128",
        "Float32",
        "Float64",
        "Float128",
        "Complex32",
        "Complex64",
        "Complex128",
        "String",
        "TimePoint",
        "I8Vector",
        "UI8Vector",
        "I16Vector",
        "UI16Vector",
        "I32Vector",
        "UI32Vector",
        "I64Vector",
        "UI64Vector",
        "I128Vector",
        "UI128Vector",
        "F32Vector",
        "F64Vector",
        "F128Vector",
        "C32Vector",
        "C64Vector",
        "C128Vector",
        "I8Matrix",
        "UI8Matrix",
        "I16Matrix",
        "UI16Matrix",
        "I32Matrix",
        "UI32Matrix",
        "I64Matrix",
        "UI64Matrix",
        "I128Matrix",
        "UI128Matrix",
        "F32Matrix",
        "F64Matrix",
        "F128Matrix",
        "C32Matrix",
        "C64Matrix",
        "C128Matrix",
    ];
    for name in PRIMARY {
        let classified = PropertyType::classify(name);
        assert!(
            !matches!(classified, PropertyType::Other(_)),
            "{name} is a name the specification defines"
        );
        assert_eq!(classified.as_str(), name);
    }

    // An alternate spelling answers the primary name of the type it resolves to.
    for (alternate, primary) in [
        ("Byte", "UInt8"),
        ("Short", "Int16"),
        ("UShort", "UInt16"),
        ("Int", "Int32"),
        ("UInt", "UInt32"),
        ("Float", "Float32"),
        ("Double", "Float64"),
        ("Quad", "Float128"),
        ("Complex", "Complex64"),
        ("ByteArray", "UI8Vector"),
        ("IVector", "I32Vector"),
        ("UIVector", "UI32Vector"),
        ("Vector", "F64Vector"),
        ("ByteMatrix", "UI8Matrix"),
        ("IMatrix", "I32Matrix"),
        ("UIMatrix", "UI32Matrix"),
        ("Matrix", "F64Matrix"),
    ] {
        assert_eq!(PropertyType::classify(alternate).as_str(), primary);
    }

    // A name the specification does not define is carried verbatim.
    assert_eq!(PropertyType::classify("Quaternion").as_str(), "Quaternion");
    assert_eq!(PropertyType::classify("").as_str(), "");
}
