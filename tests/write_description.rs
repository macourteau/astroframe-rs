//! The description a write starts from, built by hand: `ImageSpec`, `Document`, `FeedOrder`, and
//! the constructors on the shared metadata types. Station 1 of the write validation order is
//! here, every check of it that needs no reader.
//!
//! No reader is called, so this runs in the `write`-without-`read` configuration too.

#![cfg(feature = "write")]

mod common;

use std::sync::Arc;

use astroframe::{
    BlockBytes, BlockDimensions, ByteOrder, Cfa, DisplayChannels, DisplayFunction, Document, Error,
    FeedOrder, Geometry, ImageSpec, Keyword, KeywordOrigin, PixelStorage, Property, PropertyScope,
    PropertyType, PropertyValue, Resolution, ResolutionUnit, SampleFormat, SampleRange, Scaling,
    ValueKind,
};
use common::kind;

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

fn spec(width: u32, height: u32, channels: u32, format: SampleFormat) -> ImageSpec {
    ImageSpec::new(width, height, channels, format).expect("a geometry that sizes")
}

// ------------------------------------------------------------------ ImageSpec::new

#[test]
fn a_new_spec_states_its_geometry_and_format_and_nothing_else() {
    for format in FORMATS {
        let spec = spec(5, 3, 2, format);
        assert_eq!(
            spec.geometry(),
            Geometry {
                width: 5,
                height: 3,
                channels: 2
            }
        );
        assert_eq!((spec.width(), spec.height(), spec.channels()), (5, 3, 2));
        assert_eq!(spec.sample_format(), format);
        assert_eq!(spec.sample_count(), 30);
        assert_eq!(spec.scaling(), None);
        assert_eq!(spec.feed_order(), FeedOrder::Planar);
        assert!(spec.keywords().is_empty());
        assert!(spec.properties().is_empty());
        assert!(spec.bounds.is_none());
        assert!(spec.color_space.is_none());
        assert!(spec.pixel_storage.is_none());
        assert!(spec.offset.is_none());
        assert!(spec.orientation.is_none());
        assert!(spec.image_type.is_none());
        assert!(spec.id.is_none());
        assert!(spec.uuid.is_none());
        assert!(spec.cfa.is_none());
        assert!(spec.resolution.is_none());
        assert!(spec.display_function.is_none());
    }
}

#[test]
fn a_zero_axis_is_an_invalid_request() {
    for (w, h, c) in [(0, 1, 1), (1, 0, 1), (1, 1, 0), (0, 0, 0)] {
        let error = ImageSpec::new(w, h, c, SampleFormat::U16).expect_err("a zero axis");
        assert_eq!(kind(&error), "InvalidRequest", "{w}x{h}x{c}: {error}");
    }
}

/// `width × height × channels` past `u64` cannot fit any `usize`. On a 64-bit target the same
/// product one under `u64` sizes, with one-byte samples.
#[test]
fn a_sample_count_beyond_usize_is_an_invalid_request() {
    let error = ImageSpec::new(u32::MAX, u32::MAX, 2, SampleFormat::U8).expect_err("past u64");
    assert_eq!(kind(&error), "InvalidRequest", "{error}");
    if usize::BITS == 64 {
        let spec = spec(u32::MAX, u32::MAX, 1, SampleFormat::U8);
        assert_eq!(spec.sample_count() as u64, u64::from(u32::MAX).pow(2));
    }
}

/// On a 32-bit target `sample_count()` speaks a 32-bit `usize`, so 2^32 samples are refused
/// whatever the sample width; on a 64-bit one they are an ordinary image.
#[test]
fn the_usize_check_binds_at_the_targets_width() {
    let result = ImageSpec::new(65_536, 65_536, 1, SampleFormat::U8);
    match usize::BITS {
        32 => assert_eq!(kind(&result.expect_err("2^32 samples")), "InvalidRequest"),
        _ => assert_eq!(result.expect("2^32 samples").sample_count() as u64, 1 << 32),
    }
}

#[test]
fn a_byte_count_beyond_u64_is_an_invalid_request() {
    if usize::BITS < 64 {
        return; // the sample count is refused first; see the test above
    }
    // u32::MAX² samples fit a u64; at eight bytes each they do not.
    for format in [SampleFormat::U64, SampleFormat::I64, SampleFormat::F64] {
        let error = ImageSpec::new(u32::MAX, u32::MAX, 1, format).expect_err("past u64 bytes");
        assert_eq!(kind(&error), "InvalidRequest", "{format:?}: {error}");
    }
    // At two and four bytes the same count fits.
    for format in [SampleFormat::U8, SampleFormat::U16] {
        ImageSpec::new(u32::MAX, u32::MAX / 2, 1, format).expect("fits u64 bytes");
    }
}

// ------------------------------------------------------------------ the by-value methods

#[test]
fn fits_scaling_is_stated_and_the_last_call_wins() {
    let spec = spec(2, 2, 1, SampleFormat::I16)
        .with_fits_scaling(2.0, 10.0)
        .expect("finite")
        .with_fits_scaling(1.0, 32768.0)
        .expect("finite");
    assert_eq!(
        spec.scaling(),
        Some(Scaling::Fits {
            bscale: 1.0,
            bzero: 32768.0
        })
    );
}

#[test]
fn fits_scaling_refuses_a_non_finite_value_and_nothing_else() {
    for (bscale, bzero) in [
        (f64::NAN, 0.0),
        (1.0, f64::NAN),
        (f64::INFINITY, 0.0),
        (1.0, f64::NEG_INFINITY),
    ] {
        let error = spec(1, 1, 1, SampleFormat::I16)
            .with_fits_scaling(bscale, bzero)
            .expect_err("not finite");
        assert_eq!(kind(&error), "InvalidRequest", "({bscale}, {bzero})");
    }
    // `bscale == 0` is what the reader reports for a file that states it; a pair beside an
    // unsigned type is the plan's question, never this call's.
    for format in FORMATS {
        for (bscale, bzero) in [(0.0, 0.0), (-0.0, 5.0), (1.0, 32768.0), (-1e300, 1e300)] {
            let spec = spec(1, 1, 1, format)
                .with_fits_scaling(bscale, bzero)
                .expect("finite");
            let Some(Scaling::Fits {
                bscale: b,
                bzero: z,
            }) = spec.scaling()
            else {
                panic!("the pair is stated");
            };
            assert_eq!(
                (b.to_bits(), z.to_bits()),
                (bscale.to_bits(), bzero.to_bits())
            );
        }
    }
}

#[test]
fn the_feed_order_is_stated_and_the_last_call_wins() {
    let spec = spec(2, 2, 3, SampleFormat::U16).with_feed_order(FeedOrder::RowInterleaved);
    assert_eq!(spec.feed_order(), FeedOrder::RowInterleaved);
    let spec = spec.with_feed_order(FeedOrder::Planar);
    assert_eq!(spec.feed_order(), FeedOrder::Planar);
    assert_eq!(FeedOrder::default(), FeedOrder::Planar);
}

#[test]
fn another_sample_format_keeps_the_description_and_clears_the_scaling() {
    let mut original = spec(4, 3, 3, SampleFormat::I16)
        .with_fits_scaling(1.0, 32768.0)
        .expect("finite")
        .with_feed_order(FeedOrder::RowInterleaved);
    original.bounds = SampleRange::new(0.0, 65535.0);
    original.color_space = Some(astroframe::ColorSpace::Rgb);
    original.pixel_storage = Some(PixelStorage::Normal);
    original.offset = Some(100.0);
    original.id = Some(Arc::from("frame"));
    original.cfa = Some(Cfa::new("RGGB", 2, 2));
    original.resolution = Some(Resolution::new(10.0, 20.0, ResolutionUnit::Centimetre));
    original.display_function = Some(DisplayFunction::default());
    original.keywords_mut().extend([
        Keyword::literal("BITPIX", "16"),
        Keyword::literal("BSCALE", "1"),
        Keyword::literal("BZERO", "32768"),
    ]);
    original
        .properties_mut()
        .push(Property::new("A:B", PropertyType::String, "x"));

    let converted = original
        .clone()
        .with_sample_format(SampleFormat::F32)
        .expect("fits");
    assert_eq!(converted.sample_format(), SampleFormat::F32);
    assert_eq!(converted.scaling(), None);
    assert_eq!(converted.geometry(), original.geometry());
    assert_eq!(converted.sample_count(), original.sample_count());
    assert_eq!(converted.feed_order(), FeedOrder::RowInterleaved);
    assert_eq!(converted.bounds, original.bounds);
    assert_eq!(converted.color_space, original.color_space);
    assert_eq!(converted.pixel_storage, original.pixel_storage);
    assert_eq!(converted.offset, original.offset);
    assert_eq!(converted.id, original.id);
    assert_eq!(converted.cfa, original.cfa);
    assert_eq!(converted.resolution, original.resolution);
    assert_eq!(converted.display_function, original.display_function);
    // The copies of the structural cards stay: the plan judges them.
    assert_eq!(converted.keywords(), original.keywords());
    assert_eq!(converted.properties(), original.properties());
}

#[test]
fn another_sample_format_refuses_a_byte_count_beyond_u64() {
    if usize::BITS < 64 {
        return;
    }
    // About 2^63 samples: two bytes each fit a u64, eight do not.
    let one_byte = spec(u32::MAX, u32::MAX / 2, 1, SampleFormat::U8);
    let error = one_byte
        .clone()
        .with_sample_format(SampleFormat::F64)
        .expect_err("past u64 bytes");
    assert_eq!(kind(&error), "InvalidRequest", "{error}");
    one_byte
        .with_sample_format(SampleFormat::I16)
        .expect("fits at two bytes");
}

// ------------------------------------------------------------------ the lists

/// The `Vec` API is the edit API, and the slices give the items in the order they will be
/// written.
#[test]
fn the_lists_are_edited_as_vecs_and_read_in_order() {
    let mut spec = spec(1, 1, 1, SampleFormat::U8);
    spec.keywords_mut().push(Keyword::literal("B", "2"));
    spec.keywords_mut().insert(0, Keyword::literal("A", "1"));
    spec.keywords_mut().push(Keyword::literal("A", "3"));
    let names: Vec<_> = spec.keywords().iter().map(Keyword::name).collect();
    assert_eq!(names, ["A", "B", "A"]);
    spec.keywords_mut().retain(|k| k.value() != "2");
    assert_eq!(spec.keywords().len(), 2);
    spec.properties_mut()
        .push(Property::new("X", PropertyType::Int32, "1"));
    assert_eq!(spec.properties()[0].id(), "X");
}

/// A clone shares every list, in either arm: it costs a reference count per list and copies no
/// item. Editing the clone copies its list and leaves the original's alone.
#[test]
fn a_clone_shares_its_lists_and_an_edit_copies_only_the_edited_one() {
    let mut document = Document::new();
    document
        .keywords_mut()
        .push(Keyword::string("OBSERVER", "x"));
    document
        .properties_mut()
        .push(Property::new("A:B", PropertyType::String, "y"));
    let mut image = spec(1, 1, 1, SampleFormat::U8);
    image.keywords_mut().push(Keyword::literal("EXPTIME", "1"));
    document.push(image);

    let mut clone = document.clone();
    assert_eq!(clone.keywords().as_ptr(), document.keywords().as_ptr());
    assert_eq!(clone.properties().as_ptr(), document.properties().as_ptr());
    assert_eq!(
        clone.images()[0].keywords().as_ptr(),
        document.images()[0].keywords().as_ptr()
    );

    clone.keywords_mut().push(Keyword::literal("B", "2"));
    assert_ne!(clone.keywords().as_ptr(), document.keywords().as_ptr());
    assert_eq!(document.keywords().len(), 1);
    assert_eq!(clone.keywords().len(), 2);
    // The other lists are still shared.
    assert_eq!(clone.properties().as_ptr(), document.properties().as_ptr());
    // With the clone's copy its own, a later edit moves nothing.
    let at = clone.keywords().as_ptr();
    clone.keywords_mut().push(Keyword::literal("C", "3"));
    clone.keywords_mut().pop();
    assert_eq!(clone.keywords().as_ptr(), at);
}

// ------------------------------------------------------------------ Document

#[test]
fn a_new_document_holds_no_image_and_no_metadata() {
    for document in [Document::new(), Document::default()] {
        assert!(document.images().is_empty());
        assert!(document.keywords().is_empty());
        assert!(document.properties().is_empty());
    }
}

#[test]
fn push_appends_an_image_and_no_metadata() {
    let mut document = Document::new();
    let mut image = spec(1, 1, 1, SampleFormat::U8);
    image.keywords_mut().push(Keyword::literal("EXPTIME", "1"));
    image
        .properties_mut()
        .push(Property::new("A:B", PropertyType::String, "x"));
    document.push(image);
    document.push(spec(2, 2, 1, SampleFormat::F32));
    assert_eq!(document.images().len(), 2);
    assert_eq!(document.images()[0].keywords().len(), 1);
    assert_eq!(document.images()[1].width(), 2);
    assert!(document.keywords().is_empty());
    assert!(document.properties().is_empty());
}

#[test]
fn a_document_from_a_spec_holds_that_image_and_no_document_scope() {
    let mut image = spec(3, 2, 1, SampleFormat::U16);
    image.keywords_mut().push(Keyword::literal("EXPTIME", "1"));
    let document = Document::from(image);
    assert_eq!(document.images().len(), 1);
    assert_eq!(document.images()[0].keywords().len(), 1);
    assert!(document.keywords().is_empty());
    assert!(document.properties().is_empty());
}

/// The images are edited in place and reordered, never removed or added through the slice.
#[test]
fn images_are_edited_in_place() {
    let mut document = Document::new();
    document.push(spec(1, 1, 1, SampleFormat::U8));
    document.push(spec(2, 2, 1, SampleFormat::U8));
    document.images_mut()[0].offset = Some(5.0);
    document.images_mut().swap(0, 1);
    assert_eq!(document.images()[0].width(), 2);
    assert_eq!(document.images()[1].offset, Some(5.0));
}

/// The description types cross threads and carry the derives the surface states.
#[test]
fn the_description_types_cross_threads() {
    fn shared<T: Send + Sync + Clone + std::fmt::Debug + 'static>() {}
    shared::<ImageSpec>();
    shared::<Document>();
    shared::<FeedOrder>();
    fn small<T: Copy + Eq + std::hash::Hash + Default>() {}
    small::<FeedOrder>();
}

// ------------------------------------------------------------------ the shared metadata types

#[test]
fn a_built_keyword_has_the_kind_its_constructor_names() {
    let string = Keyword::string("OBSERVER", "x ");
    assert_eq!(
        (string.name(), string.value(), string.comment()),
        ("OBSERVER", "x ", None)
    );
    assert_eq!(string.value_kind(), ValueKind::CharacterString);

    // Text in, text out: no lexing, no quoting, no trimming.
    for text in ["M31", " 1.0e-5 ", "", "'quoted'", "T"] {
        let literal = Keyword::literal("OBJECT", text);
        assert_eq!(literal.value(), text);
        assert_eq!(literal.value_kind(), ValueKind::Other);
        assert_eq!(literal.comment(), None);
    }

    let commentary = Keyword::commentary("HISTORY", "calibrated");
    assert_eq!(
        (commentary.name(), commentary.value(), commentary.comment()),
        ("HISTORY", "", Some("calibrated"))
    );
    assert_eq!(commentary.value_kind(), ValueKind::Commentary);

    for keyword in [string, Keyword::literal("A", "1"), commentary] {
        assert_eq!(keyword.origin(), KeywordOrigin::Image);
    }
}

#[test]
fn with_comment_replaces_the_comment_and_keeps_the_rest() {
    let keyword = Keyword::literal("EXPTIME", "300")
        .with_comment("first")
        .with_comment("");
    assert_eq!(
        (keyword.name(), keyword.value(), keyword.comment()),
        ("EXPTIME", "300", Some(""))
    );
    assert_eq!(keyword.value_kind(), ValueKind::Other);

    // A commentary keyword's text is its comment, so this replaces the text.
    let history = Keyword::commentary("HISTORY", "old").with_comment("new");
    assert_eq!((history.value(), history.comment()), ("", Some("new")));
    assert_eq!(history.value_kind(), ValueKind::Commentary);
}

/// The constructors accept any text: the judgement is the plan's.
#[test]
fn the_constructors_validate_nothing() {
    let odd = "x\u{0}é\n= / '";
    let keyword = Keyword::string(odd, odd).with_comment(odd);
    assert_eq!(
        (keyword.name(), keyword.value(), keyword.comment()),
        (odd, odd, Some(odd))
    );
    let property = Property::new(odd, PropertyType::Int32, odd)
        .with_format(odd)
        .with_comment(odd);
    assert_eq!(property.id(), odd);
    assert_eq!(property.value().as_str(), Some(odd));
    let cfa = Cfa::new(odd, 0, 0).with_name(odd);
    assert_eq!((cfa.pattern(), cfa.name()), (odd, Some(odd)));
    let resolution = Resolution::new(-1.0, f64::NAN, ResolutionUnit::classify(odd));
    assert_eq!(resolution.horizontal(), -1.0);
    assert!(resolution.vertical().is_nan());
    let bytes = BlockBytes::new(
        vec![1, 2, 3],
        BlockDimensions::Vector { length: 9 },
        ByteOrder::Big,
    );
    assert_eq!(bytes.as_slice(), [1, 2, 3]);
}

#[test]
fn a_built_property_has_no_format_no_comment_and_image_scope() {
    let property = Property::new("Observation:Object:Name", PropertyType::String, "M31");
    assert_eq!(property.id(), "Observation:Object:Name");
    assert_eq!(property.property_type(), &PropertyType::String);
    assert_eq!(property.value(), &PropertyValue::Text(Arc::from("M31")));
    assert_eq!((property.format(), property.comment()), (None, None));
    assert_eq!(property.scope(), PropertyScope::Image);

    let described = property.with_format("%s").with_comment("target");
    assert_eq!(described.format(), Some("%s"));
    assert_eq!(described.comment(), Some("target"));
    let replaced = described.with_comment("other").with_format("%10s");
    assert_eq!(
        (replaced.format(), replaced.comment()),
        (Some("%10s"), Some("other"))
    );
}

#[test]
fn block_bytes_wrap_the_buffer_with_its_dimensions_and_byte_order() {
    let buffer = vec![0u8, 1, 2, 3, 4, 5, 6, 7];
    let at = buffer.as_ptr();
    let dimensions = BlockDimensions::Matrix {
        rows: 2,
        columns: 2,
    };
    let bytes = BlockBytes::new(buffer, dimensions, ByteOrder::Big);
    assert_eq!(bytes.as_slice().as_ptr(), at, "wrapped, not copied");
    assert_eq!(bytes.dimensions(), dimensions);
    assert_eq!(bytes.byte_order(), ByteOrder::Big);
}

#[test]
fn a_block_property_carries_its_bytes_and_with_bytes_keeps_everything_else() {
    let state = BlockBytes::new(
        vec![1, 2, 3],
        BlockDimensions::Vector { length: 3 },
        ByteOrder::Little,
    );
    let property = Property::block("Pipeline:State", PropertyType::UI8Vector, state.clone());
    assert_eq!(property.value(), &PropertyValue::Bytes(state));
    assert_eq!(property.property_type(), &PropertyType::UI8Vector);
    assert_eq!((property.format(), property.comment()), (None, None));
    assert_eq!(property.scope(), PropertyScope::Image);

    let text = Property::new("A:B", PropertyType::Other(Arc::from("Quaternion")), "1")
        .with_format("f")
        .with_comment("c");
    let other = BlockBytes::new(vec![9], BlockDimensions::Unspecified, ByteOrder::Big);
    let swapped = text.clone().with_bytes(other.clone());
    assert_eq!(swapped.id(), text.id());
    assert_eq!(swapped.property_type(), text.property_type());
    assert_eq!(swapped.format(), Some("f"));
    assert_eq!(swapped.comment(), Some("c"));
    assert_eq!(swapped.scope(), text.scope());
    assert_eq!(swapped.value(), &PropertyValue::Bytes(other));
}

#[test]
fn a_built_cfa_and_resolution_report_what_they_were_given() {
    let cfa = Cfa::new("GRBG", 2, 2);
    assert_eq!(
        (cfa.pattern(), cfa.width(), cfa.height(), cfa.name()),
        ("GRBG", 2, 2, None)
    );
    assert_eq!(cfa.with_name("Bayer").name(), Some("Bayer"));

    let resolution = Resolution::new(300.0, 150.0, ResolutionUnit::Centimetre);
    assert_eq!(resolution.horizontal(), 300.0);
    assert_eq!(resolution.vertical(), 150.0);
    assert_eq!(resolution.unit(), &ResolutionUnit::Centimetre);
}

/// Each setter sets its own parameter and no other, starting from the identity.
#[test]
fn each_display_function_setter_sets_its_own_parameter() {
    let identity = DisplayFunction::default();
    let value = |v: f64| DisplayChannels {
        red_gray: v,
        green: v + 0.01,
        blue: v + 0.02,
        lightness: v + 0.03,
    };
    let levels = [0.1, 0.2, 0.3, 0.4, 0.5];
    let set: [(&str, DisplayFunction); 5] = [
        ("midtones", identity.with_midtones(value(levels[0]))),
        ("shadows", identity.with_shadows(value(levels[1]))),
        ("highlights", identity.with_highlights(value(levels[2]))),
        ("low_range", identity.with_low_range(value(levels[3]))),
        ("high_range", identity.with_high_range(value(levels[4]))),
    ];
    for (index, (name, function)) in set.iter().enumerate() {
        let parameters = [
            function.midtones(),
            function.shadows(),
            function.highlights(),
            function.low_range(),
            function.high_range(),
        ];
        let defaults = [
            identity.midtones(),
            identity.shadows(),
            identity.highlights(),
            identity.low_range(),
            identity.high_range(),
        ];
        for (at, (got, default)) in parameters.iter().zip(defaults).enumerate() {
            let want = if at == index {
                value(levels[index])
            } else {
                default
            };
            assert_eq!(*got, want, "{name}: parameter {at}");
        }
    }
}

// ------------------------------------------------------------------ the surface

/// A construction error names the call, what was found and the rule, in the form
/// `<call>: <what>; <rule>`. The text is not API; the form is, and the one example the design
/// gives is held exactly.
#[test]
fn a_construction_error_names_the_call_what_was_found_and_the_rule() {
    let zero = ImageSpec::new(0, 1, 1, SampleFormat::U16).expect_err("zero");
    assert_eq!(
        zero.to_string(),
        "invalid request: ImageSpec::new: width is 0; every axis must be at least 1"
    );
    let errors = [
        (
            "ImageSpec::new: ",
            ImageSpec::new(1, 0, 1, SampleFormat::U8).map(drop),
        ),
        (
            "ImageSpec::new: ",
            ImageSpec::new(u32::MAX, u32::MAX, 2, SampleFormat::U8).map(drop),
        ),
        (
            "ImageSpec::with_fits_scaling: ",
            spec(1, 1, 1, SampleFormat::I16)
                .with_fits_scaling(f64::NAN, 0.0)
                .map(drop),
        ),
    ];
    for (call, result) in errors {
        let error = result.expect_err("refused");
        let Error::InvalidRequest(text) = &error else {
            panic!("{error:?}");
        };
        assert!(text.starts_with(call), "{text}");
        assert!(text.contains("; "), "{text}");
    }
}

/// Each signature as the surface states it: a function item coerces to a function pointer of
/// exactly its own type, so a changed argument or return type fails to compile here.
#[test]
fn the_description_has_the_stated_signatures() {
    use astroframe::{Header, Result};
    let _: fn(u32, u32, u32, SampleFormat) -> Result<ImageSpec> = ImageSpec::new;
    let _: fn(&Header) -> Result<ImageSpec> = ImageSpec::from_header;
    let _: fn(ImageSpec, f64, f64) -> Result<ImageSpec> = ImageSpec::with_fits_scaling;
    let _: fn(ImageSpec, FeedOrder) -> ImageSpec = ImageSpec::with_feed_order;
    let _: fn(ImageSpec, SampleFormat) -> Result<ImageSpec> = ImageSpec::with_sample_format;
    let _: fn(&ImageSpec) -> u32 = ImageSpec::width;
    let _: fn(&ImageSpec) -> u32 = ImageSpec::height;
    let _: fn(&ImageSpec) -> u32 = ImageSpec::channels;
    let _: fn(&ImageSpec) -> Geometry = ImageSpec::geometry;
    let _: fn(&ImageSpec) -> SampleFormat = ImageSpec::sample_format;
    let _: fn(&ImageSpec) -> usize = ImageSpec::sample_count;
    let _: fn(&ImageSpec) -> Option<Scaling> = ImageSpec::scaling;
    let _: fn(&ImageSpec) -> FeedOrder = ImageSpec::feed_order;
    let _: fn(&ImageSpec) -> &[Keyword] = ImageSpec::keywords;
    let _: fn(&mut ImageSpec) -> &mut Vec<Keyword> = ImageSpec::keywords_mut;
    let _: fn(&ImageSpec) -> &[Property] = ImageSpec::properties;
    let _: fn(&mut ImageSpec) -> &mut Vec<Property> = ImageSpec::properties_mut;

    let _: fn() -> Document = Document::new;
    let _: fn(&Header) -> Result<Document> = Document::from_header;
    let _: fn(&mut Document, ImageSpec) = Document::push;
    let _: fn(&mut Document, &Header) -> Result<()> = Document::push_header;
    let _: fn(&Document) -> &[ImageSpec] = Document::images;
    let _: fn(&mut Document) -> &mut [ImageSpec] = Document::images_mut;
    let _: fn(&Document) -> &[Keyword] = Document::keywords;
    let _: fn(&mut Document) -> &mut Vec<Keyword> = Document::keywords_mut;
    let _: fn(&Document) -> &[Property] = Document::properties;
    let _: fn(&mut Document) -> &mut Vec<Property> = Document::properties_mut;
    let _: fn(ImageSpec) -> Document = Document::from;

    let _: fn(&str, &str) -> Keyword = Keyword::string;
    let _: fn(&str, &str) -> Keyword = Keyword::literal;
    let _: fn(&str, &str) -> Keyword = Keyword::commentary;
    let _: fn(Keyword, &str) -> Keyword = Keyword::with_comment;
    let _: fn(&str, PropertyType, &str) -> Property = Property::new;
    let _: fn(&str, PropertyType, BlockBytes) -> Property = Property::block;
    let _: fn(Property, BlockBytes) -> Property = Property::with_bytes;
    let _: fn(Property, &str) -> Property = Property::with_comment;
    let _: fn(Property, &str) -> Property = Property::with_format;
    let _: fn(Vec<u8>, BlockDimensions, ByteOrder) -> BlockBytes = BlockBytes::new;
    let _: fn(&str, u32, u32) -> Cfa = Cfa::new;
    let _: fn(Cfa, &str) -> Cfa = Cfa::with_name;
    let _: fn(f64, f64, ResolutionUnit) -> Resolution = Resolution::new;
    let _: fn(DisplayFunction, DisplayChannels) -> DisplayFunction = DisplayFunction::with_midtones;
    let _: fn(DisplayFunction, DisplayChannels) -> DisplayFunction = DisplayFunction::with_shadows;
    let _: fn(DisplayFunction, DisplayChannels) -> DisplayFunction =
        DisplayFunction::with_highlights;
    let _: fn(DisplayFunction, DisplayChannels) -> DisplayFunction =
        DisplayFunction::with_low_range;
    let _: fn(DisplayFunction, DisplayChannels) -> DisplayFunction =
        DisplayFunction::with_high_range;
    let _: fn(&PropertyType) -> &str = PropertyType::as_str;
}

/// The eleven public fields, each an `Option` assigned in the `Limits` idiom, each with the type
/// the surface states.
#[test]
fn the_eleven_fields_are_assigned_options() {
    let mut spec = spec(2, 2, 1, SampleFormat::U16);
    spec.bounds = SampleRange::new(0.0, 1.0);
    spec.color_space = Some(astroframe::ColorSpace::Gray);
    spec.pixel_storage = Some(PixelStorage::Normal);
    spec.offset = Some(1.0);
    spec.orientation = Some(astroframe::Orientation::Flip);
    spec.image_type = Some(astroframe::ImageType::Dark);
    spec.id = Some(Arc::from("a"));
    spec.uuid = Some(Arc::from("b"));
    spec.cfa = Some(Cfa::new("RGGB", 2, 2));
    spec.resolution = Some(Resolution::default());
    spec.display_function = Some(DisplayFunction::default());
    let unchanged = spec.clone();
    assert_eq!(unchanged.orientation, Some(astroframe::Orientation::Flip));
    assert_eq!(unchanged.image_type, Some(astroframe::ImageType::Dark));
    assert_eq!(unchanged.uuid.as_deref(), Some("b"));
    assert_eq!(unchanged.sample_format(), SampleFormat::U16);
}
