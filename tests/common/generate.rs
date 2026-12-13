//! The seeded generator of documents and options that the property test of
//! `tests/write_validation.rs` plans.
//!
//! Hand-written, so no dev-dependency is added for generation, and every draw comes from one
//! `u64`: a failure names its seed, and [`case`] with that seed rebuilds the document and the
//! options it failed on. The pools hold what each rule of the write validation order and of
//! § Conformance reads: a value that conforms, one the specification forbids, one with no form
//! in the target, and the values only a reader reports, taken from fixtures built here byte by
//! byte in a build that reads.
//!
//! Nothing here is an oracle. The generator says nothing about what a plan should find; the
//! test grades the plan against the table of rows it keeps.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use astroframe::{
    BlockBytes, BlockDimensions, BlockLocation, ByteOrder, Cfa, Checksum, Codec, ColorSpace,
    Compression, Conversion, DisplayChannels, DisplayFunction, Document, FitsLayout,
    FitsStringPadding, Format, ImageSpec, ImageType, Keyword, Limits, Orientation, PixelStorage,
    Property, PropertyType, Resolution, ResolutionUnit, SampleConverter, SampleFormat, SampleRange,
    WriteOptions,
};

/// SplitMix64: a 64-bit state stepped by a constant and mixed out, which is enough for drawing
/// test inputs and reproducible on every platform.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number below `n`, which is at least 1.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// True once in `n` draws, on average.
    pub fn one_in(&mut self, n: u64) -> bool {
        self.next().is_multiple_of(n)
    }

    pub fn pick<T: Clone>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())].clone()
    }
}

/// One generated input: the document and the options it is planned under, before a
/// conformance value is chosen, and the seed that rebuilds both.
pub struct Case {
    pub seed: u64,
    pub document: Document,
    pub options: WriteOptions,
}

/// The input drawn from `seed`.
pub fn case(seed: u64) -> Case {
    let mut rng = Rng::new(seed);
    let options = options(&mut rng);
    let document = document(&mut rng);
    Case {
        seed,
        document,
        options,
    }
}

// ------------------------------------------------------------------ options

fn options(rng: &mut Rng) -> WriteOptions {
    let target = if rng.one_in(2) {
        Format::Fits
    } else {
        Format::Xisf
    };
    let mut o = WriteOptions::new(target);
    if rng.one_in(3) {
        o = o.with_compression(compression(rng));
    }
    if rng.one_in(6) {
        o = o.with_checksum(rng.pick(&[
            Checksum::Sha1,
            Checksum::Sha256,
            Checksum::Sha512,
            Checksum::Sha3_256,
            Checksum::Sha3_512,
        ]));
    }
    if rng.one_in(8) {
        o = o.with_byte_order(ByteOrder::Big);
    }
    if rng.one_in(4) {
        o = o.with_location(rng.pick(&[
            BlockLocation::Attachment,
            BlockLocation::EmbeddedBase64,
            BlockLocation::EmbeddedBase16,
        ]));
    }
    if rng.one_in(8) {
        o = o.with_block_alignment(rng.pick(&[1, 8, 4096]));
    }
    if rng.one_in(4) {
        o = o.with_max_inline_block_bytes(rng.pick(&[16, 4096, 65_535]));
    }
    if rng.one_in(8) {
        o = o.with_creator_application(rng.pick(&["an application", "", "a\u{1}"]));
    }
    if rng.one_in(8) {
        o = o.with_creator_os(rng.pick(&["an OS", "", "\u{FFFE}"]));
    }
    if rng.one_in(8) {
        let epoch = SystemTime::UNIX_EPOCH;
        o = o.with_creation_time(rng.pick(&[
            epoch + Duration::from_secs(1_700_000_000),
            epoch + Duration::from_secs(253_402_300_800),
            epoch - Duration::from_secs(62_167_219_201),
        ]));
    }
    if rng.one_in(5) {
        o = o.with_fits_layout(rng.pick(&[
            FitsLayout::Derived,
            FitsLayout::PrimaryImage,
            FitsLayout::Extensions,
        ]));
    }
    if rng.one_in(8) {
        o = o.with_fits_string_padding(FitsStringPadding::Natural);
    }
    if rng.one_in(5) {
        o = o.with_fits_checksum(true);
    }
    if rng.one_in(4) {
        o = o.with_limits(limits(rng));
    }
    for _ in 0..rng.pick(&[0, 0, 0, 1, 1, 2]) {
        o = metadata_converter(rng, o);
    }
    for _ in 0..rng.pick(&[0, 0, 0, 1, 1, 2]) {
        o = o.with_sample_converter(sample_converter(rng));
    }
    o
}

fn compression(rng: &mut Rng) -> Compression {
    let codec = rng.pick(&[Codec::Zlib, Codec::Lz4, Codec::Zstd]);
    let mut c = Compression::new(codec).with_shuffle(rng.one_in(2));
    if rng.one_in(3) {
        c = c.with_level(rng.pick(&[-1, 0, 1, 5, 9, 10, 19, 20]));
    }
    if rng.one_in(2) {
        c = c.with_subblocks(rng.pick(&[
            astroframe::Subblocks::Auto,
            astroframe::Subblocks::Whole,
            astroframe::Subblocks::Bytes(0),
            astroframe::Subblocks::Bytes(1),
            astroframe::Subblocks::Bytes(7),
            astroframe::Subblocks::Bytes(4096),
            astroframe::Subblocks::Bytes((1 << 30) + 1),
        ]));
    }
    c
}

/// The default limits, each cap lowered far enough that a small document passes some of them,
/// or every cap raised.
fn limits(rng: &mut Rng) -> Limits {
    let mut l = Limits::default();
    if rng.one_in(4) {
        l.xml_header_bytes = u64::MAX;
        l.total_samples = u64::MAX;
        l.decoded_output_bytes = u64::MAX;
        l.materialized_bytes = u64::MAX;
        l.skipped_block_bytes = u64::MAX;
        return l;
    }
    l.images_per_source = rng.pick(&[1, 2, u32::MAX]);
    l.subblock_count = rng.pick(&[1, 4, l.subblock_count]);
    l.xml_header_bytes = rng.pick(&[1024, 4096, l.xml_header_bytes]);
    l.xml_elements = rng.pick(&[4, l.xml_elements]);
    l.attribute_value_bytes = rng.pick(&[8, l.attribute_value_bytes]);
    l.keyword_value_bytes = rng.pick(&[4, l.keyword_value_bytes]);
    l.property_block_bytes = rng.pick(&[8, l.property_block_bytes]);
    l.property_blocks_total_bytes = rng.pick(&[16, l.property_blocks_total_bytes]);
    l.fits_header_bytes = rng.pick(&[2880, l.fits_header_bytes]);
    l.fits_header_cards = rng.pick(&[8, l.fits_header_cards]);
    l.hdus_per_advance = rng.pick(&[0, l.hdus_per_advance]);
    l.total_samples = rng.pick(&[8, l.total_samples]);
    l.decoded_output_bytes = rng.pick(&[64, l.decoded_output_bytes]);
    l.materialized_bytes = rng.pick(&[64, l.materialized_bytes]);
    l.skipped_block_bytes = rng.pick(&[0, l.skipped_block_bytes]);
    l
}

/// One metadata converter from a pool of edits, each a change § Metadata converters derives a
/// finding from, or a change of what the samples are, which refuses the plan.
fn metadata_converter(rng: &mut Rng, o: WriteOptions) -> WriteOptions {
    match rng.below(9) {
        0 => o.with_metadata_converter("add", |d, _| {
            d.keywords_mut().push(Keyword::literal("ADDED", "1"));
        }),
        1 => o.with_metadata_converter("grow", |d, _| {
            d.push(ImageSpec::new(1, 1, 1, SampleFormat::U8).expect("sizes"));
        }),
        2 => o.with_metadata_converter("clear", |d, _| {
            for image in d.images_mut() {
                image.keywords_mut().clear();
            }
            d.keywords_mut().clear();
            d.properties_mut().clear();
        }),
        3 => o.with_metadata_converter("reverse", |d, _| {
            for image in d.images_mut() {
                image.keywords_mut().reverse();
                image.properties_mut().reverse();
            }
            d.keywords_mut().reverse();
            d.properties_mut().reverse();
        }),
        4 => o.with_metadata_converter("tag", |d, _| {
            let tag = Property::new("Tag:Name", PropertyType::String, "tagged");
            for image in d.images_mut() {
                image.properties_mut().push(tag.clone());
            }
            d.properties_mut().push(tag);
        }),
        5 => o.with_metadata_converter("bounds", |d, _| {
            for image in d.images_mut() {
                if matches!(image.sample_format(), SampleFormat::F32 | SampleFormat::F64) {
                    image.bounds = SampleRange::new(0.0, 1.0);
                }
            }
        }),
        6 => o.with_metadata_converter("blocks", |d, _| {
            for image in d.images_mut() {
                for p in image.properties_mut() {
                    if let Some(bytes) = p.value().as_bytes() {
                        let mut copy = bytes.as_slice().to_vec();
                        if let Some(first) = copy.first_mut() {
                            *first ^= 0xFF;
                        }
                        let new = BlockBytes::new(copy, bytes.dimensions(), bytes.byte_order());
                        *p = p.clone().with_bytes(new);
                    }
                }
            }
        }),
        7 => o.with_metadata_converter("attributes", |d, _| {
            for image in d.images_mut() {
                image.color_space = Some(ColorSpace::Gray);
                image.pixel_storage = Some(PixelStorage::Planar);
                image.offset = Some(2.0);
                image.orientation = Some(Orientation::Flip);
                image.image_type = Some(ImageType::Flat);
                image.id = None;
                image.uuid = Some(Arc::from("123e4567-e89b-42d3-a456-426614174000"));
                image.cfa = Some(Cfa::new("GRBG", 2, 2));
                image.resolution = Some(Resolution::new(10.0, 10.0, ResolutionUnit::Centimetre));
                image.display_function = Some(DisplayFunction::default());
                image.bounds = SampleRange::new(0.0, 2.0);
            }
        }),
        _ => o.with_metadata_converter("touch", |d, _| {
            for image in d.images_mut() {
                let list = image.keywords_mut();
                if let Some(k) = list.pop() {
                    list.push(k);
                }
            }
        }),
    }
}

/// One sample converter: the three the crate ships, plain or under `where_refused`, and the
/// three answers a caller's own can give, a `map` of another input type among them.
fn sample_converter(rng: &mut Rng) -> SampleConverter {
    match rng.below(9) {
        0 => SampleConverter::normalize(),
        1 => SampleConverter::physical_f32(),
        2 => SampleConverter::physical_f64(),
        3 => SampleConverter::physical_f32().where_refused(),
        4 => SampleConverter::normalize().where_refused(),
        5 => SampleConverter::new("decline", |_, _| Conversion::decline("a generated decline")),
        6 => SampleConverter::new("bytes", |_, _| Conversion::map(|v: u8| v)),
        7 => SampleConverter::new("unchanged", |_, _| Conversion::unchanged()),
        _ => SampleConverter::new("widen", |image, _| match image.sample_format() {
            SampleFormat::U8 => Conversion::map(|v: u8| u16::from(v)),
            SampleFormat::U16 => Conversion::map(|v: u16| f32::from(v))
                .with_bounds(SampleRange::new(0.0, 65_535.0).expect("a range")),
            _ => Conversion::unchanged(),
        }),
    }
}

// ------------------------------------------------------------------ the document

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

fn document(rng: &mut Rng) -> Document {
    let mut document = match rng.below(12) {
        0 => read_fits(),
        1 => read_xisf(),
        _ => None,
    }
    .unwrap_or_default();
    let count = match rng.below(10) {
        0 if !document.images().is_empty() => 0,
        0 => usize::from(!rng.one_in(3)),
        1..=5 => 1,
        6 | 7 => 2,
        _ => 3,
    };
    for _ in 0..count {
        document.push(image(rng));
    }
    if let Some(first) = document.images_mut().first_mut()
        && rng.one_in(400)
    {
        first.properties_mut().extend(bulk());
    }
    for _ in 0..rng.pick(&[0, 0, 1, 2, 3]) {
        document.keywords_mut().push(keyword(rng));
    }
    for _ in 0..rng.pick(&[0, 0, 1, 2]) {
        document.properties_mut().push(property(rng));
    }
    document
}

/// A geometry no machine holds, for the steps that judge a size: 2^64 - 1 one-byte samples
/// (step 6a), 4 GiB of them (step 6b, embedded), 8 MB of `U16` (an embedded block past the
/// header cap), and 137 GB of `F64` (a shuffled block `Auto` must cut, and the read caps).
fn huge(rng: &mut Rng) -> Option<ImageSpec> {
    let (width, height, channels, format) = rng.pick(&[
        (u32::MAX, 6_700_417, 641, SampleFormat::U8),
        (1 << 16, 1 << 15, 2, SampleFormat::U8),
        (2000, 2000, 1, SampleFormat::U16),
        (65_535, 65_535, 4, SampleFormat::F64),
    ]);
    ImageSpec::new(width, height, channels, format).ok()
}

fn image(rng: &mut Rng) -> ImageSpec {
    let small = |rng: &mut Rng| {
        let format = rng.pick(&FORMATS);
        let width = 1 + rng.below(4) as u32;
        let height = 1 + rng.below(4) as u32;
        let channels = 1 + rng.below(4) as u32;
        ImageSpec::new(width, height, channels, format).expect("a small image")
    };
    let mut image = if rng.one_in(25) {
        huge(rng).unwrap_or_else(|| small(rng))
    } else {
        small(rng)
    };
    let format = image.sample_format();
    let table_11 = match format.bytes() {
        4 if format != SampleFormat::F32 => 2_147_483_648.0,
        8 if format != SampleFormat::F64 => 9_223_372_036_854_775_808.0,
        _ => 32_768.0,
    };
    // The five scaling states of the sample-encoding table.
    match rng.below(5) {
        0 => {}
        1 => image = image.with_fits_scaling(1.0, 0.0).expect("finite"),
        2 => image = image.with_fits_scaling(1.0, table_11).expect("finite"),
        3 => image = image.with_fits_scaling(2.0, 0.0).expect("finite"),
        _ => image = image.with_fits_scaling(0.5, 0.25).expect("finite"),
    }
    if rng.one_in(2) {
        image.bounds = rng.pick(&[
            SampleRange::new(0.0, 1.0),
            SampleRange::new(0.0, 65_535.0),
            SampleRange::new(0.0, 255.0),
            SampleRange::new(-1.0, 7.0),
        ]);
    }
    attributes(rng, &mut image);
    for _ in 0..rng.pick(&[0, 1, 2, 3, 4]) {
        image.keywords_mut().push(keyword(rng));
    }
    for _ in 0..rng.pick(&[0, 0, 1, 2]) {
        image.properties_mut().push(property(rng));
    }
    image
}

/// Inline property blocks whose header text passes 2^32 bytes under the largest inline
/// threshold: fifty thousand properties over one shared buffer, so the bound costs no memory.
pub fn bulk() -> Vec<Property> {
    let block = BlockBytes::new(
        vec![0; 65_535],
        BlockDimensions::Vector { length: 65_535 },
        ByteOrder::Little,
    );
    (0..50_000)
        .map(|i| {
            Property::block(
                &format!("Bulk:P{i}"),
                PropertyType::UI8Vector,
                block.clone(),
            )
        })
        .collect()
}

fn display(midtone: f64) -> DisplayFunction {
    DisplayFunction::default().with_midtones(DisplayChannels {
        red_gray: midtone,
        green: 0.5,
        blue: 0.5,
        lightness: 0.5,
    })
}

/// Each attribute, a quarter of the time, from values that conform, that the specification
/// forbids, that have no form, and that equal the default.
fn attributes(rng: &mut Rng, image: &mut ImageSpec) {
    let other = |text: &str| Arc::<str>::from(text);
    if rng.one_in(4) {
        image.color_space = rng.pick(&[
            Some(ColorSpace::Gray),
            Some(ColorSpace::Rgb),
            Some(ColorSpace::CieLab),
        ]);
    }
    if rng.one_in(4) {
        image.pixel_storage = rng.pick(&[Some(PixelStorage::Planar), Some(PixelStorage::Normal)]);
    }
    if rng.one_in(4) {
        image.offset = rng.pick(&[
            Some(0.0),
            Some(-0.0),
            Some(1.0),
            Some(-1.0),
            Some(f64::INFINITY),
            Some(f64::NAN),
        ]);
    }
    if rng.one_in(4) {
        image.orientation = rng.pick(&[
            Some(Orientation::Identity),
            Some(Orientation::Rotate90),
            Some(Orientation::Other(other("45"))),
            Some(Orientation::Other(other("\u{1}"))),
        ]);
    }
    if rng.one_in(4) {
        image.image_type = rng.pick(&[
            Some(ImageType::Light),
            Some(ImageType::Other(other("Science"))),
            Some(ImageType::Other(other("\u{1}"))),
        ]);
    }
    if rng.one_in(3) {
        // A small pool, so that two images of one document often share an identifier.
        image.id = rng.pick(&[
            Some(other("frame")),
            Some(other("frame")),
            Some(other("other")),
            Some(other("1abc")),
            Some(other("a\u{1}")),
        ]);
    }
    if rng.one_in(4) {
        image.uuid = rng.pick(&[
            Some(other("123e4567-e89b-42d3-a456-426614174000")),
            Some(other("123e4567-e89b-12d3-a456-426614174000")),
            Some(other("\u{FFFE}")),
        ]);
    }
    if rng.one_in(4) {
        image.cfa = rng.pick(&[
            Some(Cfa::new("RGGB", 2, 2)),
            Some(Cfa::new("RGB", 2, 2)),
            Some(Cfa::new("RG\u{1}B", 2, 2)),
        ]);
    }
    if rng.one_in(4) {
        image.resolution = rng.pick(&[
            Some(Resolution::default()),
            Some(Resolution::new(2.0, 2.0, ResolutionUnit::Centimetre)),
            Some(Resolution::new(
                72.0,
                72.0,
                ResolutionUnit::Other(other("mm")),
            )),
            Some(Resolution::new(0.0, 72.0, ResolutionUnit::Inch)),
            Some(Resolution::new(
                72.0,
                72.0,
                ResolutionUnit::Other(other("\u{1}")),
            )),
        ]);
    }
    if rng.one_in(4) {
        image.display_function = rng.pick(&[
            Some(DisplayFunction::default()),
            Some(display(0.25)),
            Some(display(f64::NAN)),
            Some(display(f64::from_bits(0x7ff8_0000_0000_0001))),
        ]);
    }
}

/// A keyword from the rows of the keyword rules of either target: owned names, text with no
/// form, text the specification forbids, a reread that differs or that needs another form.
fn keyword(rng: &mut Rng) -> Keyword {
    let lit = Keyword::literal;
    let long = "y".repeat(100);
    let history = "x".repeat(200);
    let pool = [
        Keyword::string("OBJECT", "M31"),
        lit("EXPTIME", "1.5").with_comment("seconds"),
        lit("exptime", "1"),
        lit("EXP TIME", "1"),
        lit("FOO", "1.0e-5"),
        lit("DATE-OBS", "2026-01-01"),
        Keyword::string("OBJECT", "\u{e9}"),
        Keyword::string("OBJECT", "a\u{1}b"),
        Keyword::string("OBJECT", "M31").with_comment("Androm\u{e8}de"),
        Keyword::string("OBJECT", "M31").with_comment("a\u{1}"),
        Keyword::string("OBJECT", "M31 "),
        lit(" EXPTIME ", "1"),
        lit("OBJECT", "'M31' junk"),
        Keyword::commentary("HISTORY", "processed"),
        Keyword::commentary("HISTORY", &history),
        Keyword::commentary("NOTE", "x"),
        Keyword::commentary("", "blank-named"),
        lit("COMMENT", "5"),
        Keyword::string("CONTINUE", "x"),
        Keyword::string("OBJECT", &long),
        lit("HIERARCH ESO DET", "1"),
        lit("HIERARCH", "A B = 1"),
        lit("BITPIX", "16"),
        lit("BITPIX", "8"),
        lit("NAXIS", "2"),
        lit("NAXIS1", "4"),
        lit("SIMPLE", "T"),
        lit("EXTEND", "T"),
        lit("END", ""),
        lit("BSCALE", "1"),
        lit("BZERO", "32768"),
        lit("BZERO", "0"),
        lit("BLANK", "0"),
        lit("INHERIT", "T"),
        Keyword::string("CHECKSUM", "abc"),
        Keyword::string("DATASUM", "0"),
        Keyword::string("XTENSION", "IMAGE"),
        lit("PCOUNT", "0"),
        lit("GCOUNT", "1"),
    ];
    rng.pick(&pool)
}

fn text(id: &str, ty: PropertyType, value: &str) -> Property {
    Property::new(id, ty, value)
}

fn bytes(id: &str, ty: PropertyType, data: &[u8], dimensions: BlockDimensions) -> Property {
    Property::block(
        id,
        ty,
        BlockBytes::new(data.to_vec(), dimensions, ByteOrder::Little),
    )
}

/// A property from the rows of the property rules: identifiers, types, value text, blocks that
/// agree or contradict their dimensions, a generated `XISF:` copy, and a partial solution.
fn property(rng: &mut Rng) -> Property {
    use PropertyType as P;
    let vector = |length| BlockDimensions::Vector { length };
    let pool = [
        text("Own:Note", P::String, "x"),
        text("Instrument:Telescope:Name", P::String, "scope"),
        text("1bad", P::String, "x"),
        text("Observation:Object:RA", P::String, "10"),
        text("XISF:Title", P::Int32, "1"),
        text("A", P::Int32, "abc"),
        text("A", P::Other(Arc::from("Weird")), "x"),
        text("A", P::String, "a\u{1}"),
        text("A", P::String, "a").with_comment("\u{1}"),
        text("A", P::TimePoint, "2026-01-01T00:00:00Z").with_format("\u{FFFF}"),
        text("XISF:CreatorApplication", P::String, "elsewhere"),
        text("AstrometricSolution:ProjectionSystem", P::String, "TAN"),
        text("AstrometricSolution:Catalog", P::String, "a\u{1}"),
        bytes("Blob:Ok", P::F64Vector, &[0; 16], vector(2)),
        bytes("Blob:Short", P::F64Vector, &[0; 12], vector(2)),
        bytes(
            "Blob:Text",
            P::String,
            &[0xff, 0xfe],
            BlockDimensions::Unspecified,
        ),
        bytes("Blob:Big", P::UI8Vector, &[7; 3000], vector(3000)),
    ];
    rng.pick(&pool)
}

// ------------------------------------------------------------------ what only a reader reports

/// A document pushed header by header from a FITS file whose primary holds an array: the
/// primary's list is left out of the document keywords and recorded.
#[cfg(all(feature = "read", feature = "fits"))]
fn read_fits() -> Option<Document> {
    use super::{Hdu, file};
    let bytes = file(&[
        Hdu::primary()
            .image_2d(8, 2, 2)
            .card("BUNIT", "'ADU'")
            .data_u8(&[9; 4]),
        Hdu::extension("IMAGE")
            .image_2d(8, 2, 2)
            .card("PCOUNT", "0")
            .card("GCOUNT", "1")
            .data(vec![1; 4]),
    ]);
    Some(pushed(bytes))
}

#[cfg(not(all(feature = "read", feature = "fits")))]
fn read_fits() -> Option<Document> {
    None
}

/// A document from an XISF unit whose image declares a range the reader cannot use, a
/// property whose value the reader does not hand over, and an unfetched block.
#[cfg(all(feature = "read", feature = "xisf"))]
fn read_xisf() -> Option<Document> {
    let bytes = super::xisf::Unit::new()
        .attached_blocks(
            r#"<Image geometry="2:2:1" sampleFormat="UInt16" bounds="5:5" {loc}><Property id="U" type="String" location="url(https://example.invalid/x)"/><Property id="B" type="UI8Vector" length="2" {loc1}/></Image>"#,
            vec![vec![0; 8], vec![7, 7]],
        )
        .build();
    Some(pushed(bytes))
}

#[cfg(not(all(feature = "read", feature = "xisf")))]
fn read_xisf() -> Option<Document> {
    None
}

#[cfg(all(feature = "read", any(feature = "fits", feature = "xisf")))]
fn pushed(bytes: Vec<u8>) -> Document {
    let mut reader =
        astroframe::Reader::seekable(std::io::Cursor::new(bytes)).expect("the source constructs");
    let mut document = Document::new();
    while reader.next_image().expect("the walk advances") {
        let header = reader.current_header().expect("the advanced position");
        document.push_header(&header).expect("one source");
    }
    document
}
