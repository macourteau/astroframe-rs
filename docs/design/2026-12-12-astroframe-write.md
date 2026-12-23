# astroframe — FITS and XISF write support

Status: Approved
Design date: 2026-12-12

## Problem

`astroframe` writes FITS image HDUs and monolithic XISF units from native samples and a
description of each image, to any `std::io::Write` sink. It writes what its reader decodes and
nothing beyond it (§ Format support matrix). Before a byte is written, it answers whether the
write can happen, what a reread will report differently, and what memory it holds. It is for:

1. **Producing a file from memory.** A caller that read nothing describes an image and writes it.
2. **Copying or converting a file**. Every loss is known before the first byte, and everything
   the reader reports is carried, block-valued properties included as raw bytes
   ([the property-blocks design](2026-12-12-astroframe-property-blocks.md)).
3. **Producing the on-disk shape a consumer requires**: a codec, a byte order, an HDU layout.

Two principles hold throughout. The first is that every choice of shape is an option with a
default (§ Options). The second is that output conforms to its specification unless the caller
asks otherwise, and the writer never stops a caller who asks (§ Conformance). Besides these two,
policy stays with the caller, and the library supplies the places to attach it
(§ Metadata converters, § Sample converters and the sample observer).

**Writing lives in the same library for the reason reading does.** Suppose two private writers
disagree on how `BZERO = 9223372036854775808` is spelled, where a long string is split across
`CONTINUE` records, or what `bounds` a float image carries. They produce frames the shared reader
reports differently, which is the class of defect the library exists to prevent. The writer's
contract is on native samples: what is written decodes to what was supplied or to what a converter
returned.

| Not done | Why |
| --- | --- |
| A sample conversion or a metadata translation (`IMAGETYP` to `imageType`, `BAYERPAT` to `ColorFilterArray`) the caller did not attach; row flips, rotations, applying `orientation`, `ROWORDER`, `offset` or `PEDESTAL` | Each is policy or interpretation (§ The organizing principle: write what the caller states). A converter is where a caller states a sample conversion or a metadata translation |
| A byte-identical copy of a source file; pass-through of stored blocks; update in place | The reader keeps no card columns, `CONTINUE` split points, XML attribute order or compressed bytes, so the contract is on decoded samples and reported metadata. What the reader declines or never surfaces is listed in § Format support matrix, and § Deferred and out of scope has each entry with its reason |

### How this document is scoped

This document has two companions. [The library design](2026-08-18-astroframe-library.md) specifies
decoding. The property-blocks design specifies block-valued XISF properties; this document cites it
and never restates it. This document specifies writing, under the library design's rule:

> **The specifications decide the formats. This document decides what they leave open. The
> acceptance criteria pin the behaviour by test.**

A rule that appears in FITS Standard 4.0 or XISF 1.0 (Revision 2 where §10.6.1 is concerned)
is cited by section and not restated. Where writing changes something the library
design states, § Amendments to the library design document lists the edit.

- **The reader** is this crate's, at `Limits::default()` unless limits are named. A **reread** is
  output read with it. An **opener** is one of `WritePlan::sequential`, `seekable` and `create`.
- **Table 11** is that of FITS Standard 4.0 (XISF sections write "FITS Table 11"). **The flip** is
  the mapping of §5.2.5 that goes with it, done as the sign-bit flip that footnote 9 of §4.4.2.5
  describes. The **Table 11 pair** is the `BSCALE = 1`, `BZERO = 2^(n-1)` pair that states it.

### Licensing boundary

The library design's four disciplines bind the writer unchanged. Writing adds five points.

1. **Transforms are implemented from prose**, never from code a specification embeds: the
   forward shuffle from §10.6.3, the FITS checksum encoding from §4.4.2.7 and Appendix J.1, J.2.
2. **The `HIERARCH` form the writer emits is derived from this crate's own reader**: the records
   that reader folds back to the keyword it was given. No other implementation's output chose it.
3. **Validators are black boxes**, and nobody reads their source. `fitsrs` and `roxmltree` are
   used through public APIs; `fitsverify`, `xmllint` with the XISF schema, and PixInsight are run
   on output.
4. **The XISF schema is not redistributed.** It is fetched by a tool and stays gitignored.
5. **No written file is committed.** Expected bytes are literals in the test source.

**Encoder licences.** The default graph gains no crate: `flate2` and `lz4_flex` are the reader's.
`libzstd` adds `zstd`, `zstd-safe` and `zstd-sys`, which `cargo deny` allows (§ Dependencies).

## Technical Plan

### Layering

```
   source (impl Read) ──► Layer 1 — CONTAINER, reading ──► Header, native samples, planar
   Document, runs of native samples ─────────────────────► observer: before_conversion
   Conversion stage, absent unless a sample converter ◄─── Layer 2 — NORMALIZATION
   is attached                                             (the built-in converters only)
        ▼  runs in the written format ───────────────────► observer: after_conversion
   Layer 1 — CONTAINER, writing: render the header · byte order · flip · interleave ·
   shuffle · compress · digest · place ──► sink (impl Write)
```

Layer 1 has two directions, and the writer is the second: it puts native samples in a container. A
conversion stage stands in front of the writer. The stage exists only for an image the plan resolved
a conversion for, and it is the only place a sample value changes. With no sample converter
attached, no write module calls layer 2. The observer's two taps sit on either side of that stage. A
normalized `Image` is not pixel input: normalized output is written as native samples passed through
`SampleConverter::normalize()`. A CI grep keeps `Normalizer` in `src/write/sample_convert.rs` alone
(criterion *One file names the normalizer* has its scope). `SampleRange` is the one layer-2 type the
unconverted path uses: it validates `bounds` by the reader's own rule.

### The organizing principle: write what the caller states

The reader's rule is "report, don't interpret". Turned around, it generates most of this design:

> **`astroframe` writes what the caller states. It converts no sample of its own accord,
> translates no metadata, infers no attribute, and drops nothing without a finding.** A
> conversion is itself a statement, made by attaching a sample converter, and is reported.

| What the caller hands over | What a writer is tempted to do | What `astroframe` does |
| --- | --- | --- |
| `I16` samples with `BZERO = 0`, going to XISF | Add 32768, or store the bits as `UInt16` | Refuse the plan: XISF has no signed sample format. A sample converter is how a caller chooses a mapping |
| `F32` samples with no `bounds`, going to XISF | Write `0:1`, or scan the pixels for a range | Pick no range. `Strict` refuses the plan and names `bounds` (§11.5.1); `Lenient` writes the image without one |
| An XISF `Observation:Object:Name` property, going to FITS | Write an `OBJECT` card | Report the property as not written. A metadata converter can map it |
| A keyword comment holding text outside 0x20–0x7E, going to FITS | Transliterate it | `Strict` reports the comment as not written; `Lenient` writes it as given (§ Conformance) |
| A source's `CHECKSUM` and `DATASUM` cards | Copy them | Never copy them, and say so. Under `fits_checksum` the writer computes its own |

**The writer synthesizes structure and nothing else.** The mandatory FITS cards (§4.4.1), the
checksum cards, the XISF block attributes and the generated `Metadata` properties are facts about
the bytes being written. A caller's copy of one is therefore judged, never copied (§ Writing FITS →
Writer-owned keywords, § Writing XISF → The `Metadata` element). Nor does the writer **silently
repair** what it is handed: a `Keyword::literal` whose text is not a FITS value is not quoted, and a
property whose block was never fetched is not written empty. Each is a finding.

### Sample encoding

**This section is the single normative home of what the writer does with a sample.** The **supplied
format** is the type the caller hands over. The **written format** is the type the description has
after any conversion, and a reread reports it. The **stored format** is the type on disk after the
flip. The supplied and written formats differ only when a conversion applies (`normalize` on an
`F32` image converts and keeps `F32`, so the `Converted` finding is what says one applied); the written and
stored formats differ exactly under the flip. The table judges the written format and its
`scaling()`, and no pixel.

| Written | FITS target | XISF target |
| --- | --- | --- |
| `U8` | `BITPIX = 8`. A stated scaling is written as stated | `UInt8`. A scaling other than (1, 0) is `Refused`, `TargetFormat` |
| `U16`, `U32`, `U64` | `BITPIX` 16, 32, 64 with the sign bit flipped and `BZERO` 2^15, 2^31, 2^63 (Table 11), which the writer states. A stated scaling must be absent or (1, 0), else `Refused`, `Invalid` | `UInt16`, `UInt32`, `UInt64`, bits as supplied. A stated scaling must be absent or (1, 0), else `Refused`, `Invalid` |
| `I16`, `I32`, `I64` | `BITPIX` 16, 32, 64, bits as supplied. A stated scaling is written as stated | With exactly the Table 11 pair: `UInt16`, `UInt32`, `UInt64` with the sign bit flipped. With any other scaling, or none: `Refused`, `TargetFormat` |
| `F32`, `F64` | `BITPIX` -32, -64, every bit kept (NaN payloads, signalling NaNs, `-0.0`). A stated scaling is written as stated | `Float32`, `Float64`, every bit kept. A scaling other than (1, 0) is `Refused`, `TargetFormat`. §11.5.1 requires `bounds`, and § Conformance governs its absence |

**The library performs the flip, in both directions, and it is storage, never a conversion.**
FITS stores unsigned 16-, 32- and 64-bit integers as signed ones with the `BZERO` of Table 11
(§4.4.2.5). The mapping is exact for every value. Both formats define the pair of types as
holding the same integers, and the plan states when the flip applies (`unsigned_offset()`).
Without the flip, the ordinary camera frame, 16-bit unsigned in either container, could not cross
between the formats. Left to each caller, the flip is the divergence this crate exists to prevent.

- **The writer applies no scaling to a sample.** Stating no pair and stating (1, 0) say the same
  thing, on every row. "Exactly the Table 11 pair", the condition of the signed rows, is
  `bscale == 1.0` with `bzero` 2^15, 2^31 or 2^63, compared as `f64`.
- **`U16`, `U32` and `U64` carry no scaling.** The writer states their Table 11 pair itself, and
  a caller states none or (1, 0). Any other pair beside one of them, the Table 11 pair included,
  is `Refused`, `Invalid` on both targets, and the finding's detail says that the library writes
  the pair. No `Header` reports one of those types beside a scaling, so only caller code can make
  the statement. The Table 11 pair would be read two ways: step 1 of the library design's
  § Normalization adds 2^(n-1) to a `U16`, `U32` or `U64` sample stated beside it, and the file
  the flip writes decodes to the sample itself. `U8` is outside this rule: a FITS header reports
  it beside any pair.
- **A run arrives in the supplied format.** A `U16` image going to FITS takes `SampleSlice::U16`,
  and any other variant is `InvalidRequest`, never a conversion.
- **The flip is fused with the byte-order conversion**, one pass (§ Streaming and memory).
- **The writer picks no `bounds`** and infers no colour space from a channel count.
- **Channels are planes**: `NAXIS = 3` in FITS when there is more than one channel (§3.3.2). XISF
  interleaves for `pixelStorage="Normal"`, which reorders bytes and changes no sample.

**The round-trip statement** of the acceptance criteria compares a reread with the samples in
the written format, which without a conversion are the supplied ones:

- Same format, or `U8`, `F32`, `F64` across formats: the same type, every sample `to_bits()` equal.
- Across formats under a Table 11 pair: the counterpart type (`U16` written, `I16` with
  `BZERO = 32768` reread, or the reverse), each sample differing in exactly the most significant
  bit, so the integer it denotes is equal and its normalized `f32` has the same bits.
- Two crossings (FITS to XISF to FITS, or the reverse) return the written type and bits.

### The API

The reader has three tiers, ordered by how much of a file a caller asks for. The writer has
three steps, ordered by how much has been committed: a description, which commits nothing; a
plan, which fixes an encoding and states its price; and a writer, which puts bytes in a sink.

```
       description                   options                           plan                       writer
  ┌───────────────────┐    ┌───────────────────────────┐    ┌───────────────────────┐    ┌──────────────────────┐
  │ Document          │    │ WriteOptions              │    │ WritePlan             │    │ Writer<W, O>         │
  │  · images()       │    │  · format                 │    │  · report()           │    │  · with_observer(o)  │
  │  · keywords()     │    │  · conformance            │    │  · is_refused()       │    │  · report()          │
  │  · properties()   │    │  · thirteen more fields   │    │  · samples_lossless() │    │  · is_seekable()     │
  │  · push(spec)     │    │  · with_metadata_converter│    │  · metadata_lossless()│    │  · image_index()     │
  │  · push_header(h) │ ─► │  · with_sample_converter  │ ─► │  · is_lossless()      │ ─► │  · remaining()       │
  │  · from_header(h) │    │                           │    │  · is_verbatim()      │    │                      │
  │ ImageSpec         │    │  · plan(&document)        │    │  · residency(k, s)    │    │  · write_image(s)    │
  │  · new(w, h, c, f)│    │  · write(w, d, s)         │    │  · require_lossless() │    │  · write_at(o, s)    │
  │  · from_header(h) │    │  · write_file(p, d, s)    │    │  · sequential(w)      │    │                      │
  │  · eleven fields  │    │                           │    │  · seekable(w)        │    │  · finish()          │
  │  · keywords_mut() │    │                           │    │  · create(path)       │    │     -> (W, report)   │
  └───────────────────┘    └───────────────────────────┘    └───────────────────────┘    └──────────────────────┘
        no target                  no document                  no sink, no sample                bytes
```

**The plan is the constructor.** The reader's constructors come in pairs, `Reader::open` and
`options.open`. The writer has no `Writer::create`, and that asymmetry is the design: a writer
that could be built without a plan is a writer whose losses nobody was shown. The only
constructors are three methods of `WritePlan`: `sequential`, `seekable` and `create`, called the
**openers** here. The shortest path through the plan is one call: `WriteOptions::write` for a
sink, `WriteOptions::write_file` for a path.

**What is fixed when.** Each step freezes what the next one relied on. The reason is the one
for which `DecodeOptions` has no setter on a built reader: if a value that had already governed
bytes could change, the object would have to say which setting governed which bytes.

| Fixed at | What | How a caller changes its mind |
| --- | --- | --- |
| `ImageSpec::new`, `from_header` | Geometry, sample format | Build another spec. `with_sample_format` builds one of another sample type that keeps the metadata |
| `with_fits_scaling`, `with_feed_order` | FITS scaling, feed order | Call again before planning; the last call wins |
| `plan` | The document as the metadata converters left it, each image's conversion, every setting, every finding, the encoding of each image | Edit the document or the options and plan again. A plan costs time linear in the metadata and independent of image size |
| An opener | The sink kind; the creation time when none was stated, which an XISF unit carries as `XISF:CreationTime` | Nothing. The writer has no configuration call, and an observer configures nothing |

#### The public surface

Every item below is gated on `write` unless marked, and re-exported at the crate root, one
path each. Nothing needs `read` and `write` together, and no item is gated on two features.

```rust
// ── Shared metadata types: every configuration. Defined by the property-blocks design ──
//    PropertyValue::{ Text(Arc<str>), Block(PropertyBlock), Bytes(BlockBytes),
//                     Unavailable(PropertyUnavailable) }
//    PropertyBlock, BlockBytes, BlockDimensions, PropertyUnavailable,
//    ByteOrder { #[default] Little, Big }
//    Limits::property_block_bytes, Limits::property_blocks_total_bytes
impl PropertyType {                                            // every configuration
    pub fn as_str(&self) -> &str;                              // canonical §8.4.4 name
}

// ── Constructors on the shared metadata types (write) ────────────────────────────────
impl Keyword {
    pub fn string(name: &str, value: &str) -> Keyword;        // ValueKind::CharacterString
    pub fn literal(name: &str, text: &str) -> Keyword;        // ValueKind::Other
    pub fn commentary(name: &str, text: &str) -> Keyword;     // ValueKind::Commentary
    pub fn with_comment(self, comment: &str) -> Keyword;
}
impl Property {
    pub fn new(id: &str, property_type: PropertyType, value: &str) -> Property;
    pub fn block(id: &str, property_type: PropertyType, bytes: BlockBytes) -> Property;
    pub fn with_bytes(self, bytes: BlockBytes) -> Property;   // keeps id, type, format, comment
    pub fn with_comment(self, comment: &str) -> Property;
    pub fn with_format(self, format: &str) -> Property;
}
impl BlockBytes {
    pub fn new(bytes: Vec<u8>, dimensions: BlockDimensions, byte_order: ByteOrder) -> BlockBytes;
}
impl Cfa {
    pub fn new(pattern: &str, width: u32, height: u32) -> Cfa;
    pub fn with_name(self, name: &str) -> Cfa;
}
impl Resolution {
    pub fn new(horizontal: f64, vertical: f64, unit: ResolutionUnit) -> Resolution;
}
impl DisplayFunction {                                         // starting from Default
    pub fn with_midtones(self, midtones: DisplayChannels) -> DisplayFunction;
    pub fn with_shadows(self, shadows: DisplayChannels) -> DisplayFunction;
    pub fn with_highlights(self, highlights: DisplayChannels) -> DisplayFunction;
    pub fn with_low_range(self, low_range: DisplayChannels) -> DisplayFunction;
    pub fn with_high_range(self, high_range: DisplayChannels) -> DisplayFunction;
}

// ── The description ──────────────────────────────────────────────────────────────────
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ImageSpec {
    pub bounds: Option<SampleRange>,
    pub color_space: Option<ColorSpace>,
    pub pixel_storage: Option<PixelStorage>,
    pub offset: Option<f64>,
    pub orientation: Option<Orientation>,
    pub image_type: Option<ImageType>,
    pub id: Option<Arc<str>>,
    pub uuid: Option<Arc<str>>,
    pub cfa: Option<Cfa>,
    pub resolution: Option<Resolution>,
    pub display_function: Option<DisplayFunction>,
    // private: geometry, sample format, FITS scaling, feed order, keywords, properties,
    //          and the record of a source range the reader could not use
}
impl ImageSpec {
    pub fn new(width: u32, height: u32, channels: u32, sample_format: SampleFormat)
        -> Result<ImageSpec>;
    pub fn from_header(header: &Header) -> Result<ImageSpec>;
    pub fn with_fits_scaling(self, bscale: f64, bzero: f64) -> Result<ImageSpec>;
    pub fn with_feed_order(self, order: FeedOrder) -> ImageSpec;
    pub fn with_sample_format(self, sample_format: SampleFormat) -> Result<ImageSpec>;

    pub fn width(&self) -> u32;
    pub fn height(&self) -> u32;
    pub fn channels(&self) -> u32;
    pub fn geometry(&self) -> Geometry;
    pub fn sample_format(&self) -> SampleFormat;
    pub fn sample_count(&self) -> usize;
    pub fn scaling(&self) -> Option<Scaling>;
    pub fn feed_order(&self) -> FeedOrder;
    pub fn keywords(&self) -> &[Keyword];
    pub fn keywords_mut(&mut self) -> &mut Vec<Keyword>;
    pub fn properties(&self) -> &[Property];
    pub fn properties_mut(&mut self) -> &mut Vec<Property>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum FeedOrder { #[default] Planar, RowInterleaved }

#[derive(Clone, Debug, Default)]
pub struct Document {
    // private: the images, the two document-scope lists, and the record that a pushed
    //          header's array-describing primary list was left out
}
impl Document {
    pub fn new() -> Document;
    pub fn from_header(header: &Header) -> Result<Document>;   // one image and its document scope
    pub fn push(&mut self, image: ImageSpec);
    pub fn push_header(&mut self, header: &Header) -> Result<()>;
    pub fn images(&self) -> &[ImageSpec];
    pub fn images_mut(&mut self) -> &mut [ImageSpec];
    pub fn keywords(&self) -> &[Keyword];
    pub fn keywords_mut(&mut self) -> &mut Vec<Keyword>;
    pub fn properties(&self) -> &[Property];
    pub fn properties_mut(&mut self) -> &mut Vec<Property>;
}
impl From<ImageSpec> for Document { /* one image, empty document scope */ }

// ── Options ──────────────────────────────────────────────────────────────────────────
#[derive(Clone)]                      // Debug by hand: lists both sets of converter names
#[non_exhaustive]
#[must_use]
pub struct WriteOptions {
    pub format: Format,
    pub conformance: Conformance,                  // Strict
    pub limits: Limits,
    pub compression: Option<Compression>,          // XISF
    pub checksum: Option<Checksum>,                // XISF
    pub byte_order: ByteOrder,                     // XISF pixel blocks; Little
    pub location: BlockLocation,                   // XISF; Attachment
    pub block_alignment: u16,                      // XISF; 0: contiguous
    pub max_inline_block_bytes: u16,               // XISF property blocks; 0: none inline
    pub creator_application: Option<String>,       // XISF:CreatorApplication
    pub creator_os: Option<String>,                // XISF:CreatorOS; None: not written
    pub creation_time: Option<std::time::SystemTime>,
    pub fits_layout: FitsLayout,                   // Derived
    pub fits_string_padding: FitsStringPadding,    // Eight
    pub fits_checksum: bool,                       // false
    // private: the metadata converters and the sample converters, each in attachment
    //          order, behind Arc
}
impl WriteOptions {
    pub fn new(format: Format) -> WriteOptions;
    pub fn with_conformance(self, conformance: Conformance) -> WriteOptions;
    pub fn with_limits(self, limits: Limits) -> WriteOptions;
    pub fn with_compression(self, compression: Compression) -> WriteOptions;
    pub fn with_checksum(self, checksum: Checksum) -> WriteOptions;
    pub fn with_byte_order(self, byte_order: ByteOrder) -> WriteOptions;
    pub fn with_location(self, location: BlockLocation) -> WriteOptions;
    pub fn with_block_alignment(self, bytes: u16) -> WriteOptions;
    pub fn with_max_inline_block_bytes(self, bytes: u16) -> WriteOptions;
    pub fn with_creator_application(self, text: impl Into<String>) -> WriteOptions;
    pub fn with_creator_os(self, text: impl Into<String>) -> WriteOptions;
    pub fn with_creation_time(self, time: std::time::SystemTime) -> WriteOptions;
    pub fn with_fits_layout(self, layout: FitsLayout) -> WriteOptions;
    pub fn with_fits_string_padding(self, padding: FitsStringPadding) -> WriteOptions;
    pub fn with_fits_checksum(self, emit: bool) -> WriteOptions;
    pub fn with_metadata_converter(
        self,
        name: impl Into<String>,
        convert: impl Fn(&mut Document, &ConvertContext) + Send + Sync + 'static,
    ) -> WriteOptions;
    pub fn with_sample_converter(self, converter: SampleConverter) -> WriteOptions;

    pub fn plan(&self, document: &Document) -> WritePlan;
    pub fn write<W: std::io::Write>(&self, sink: W, document: &Document, samples: SampleSlice<'_>)
        -> Result<(W, WriteReport)>;                           // a document of exactly one image
    pub fn write_file(
        &self,
        path: impl AsRef<std::path::Path>,
        document: &Document,
        samples: SampleSlice<'_>,
    ) -> Result<(std::fs::File, WriteReport)>;                 // the same, through `create`
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Conformance { #[default] Strict, Lenient }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Compression {
    pub codec: Codec,
    pub shuffle: bool,                                         // false
    pub level: Option<i32>,                                    // None: the codec's default
    pub subblocks: Subblocks,                                  // Auto
}
impl Compression {
    pub fn new(codec: Codec) -> Compression;
    pub fn with_shuffle(self, shuffle: bool) -> Compression;
    pub fn with_level(self, level: i32) -> Compression;
    pub fn with_subblocks(self, subblocks: Subblocks) -> Compression;
}
#[non_exhaustive] pub enum Codec { Zlib, Lz4, Zstd }
#[non_exhaustive] pub enum Checksum { Sha1, Sha256, Sha512, Sha3_256, Sha3_512 }
// each of the two: Clone, Copy, Debug, PartialEq, Eq, Hash, and
//   pub fn as_str(&self) -> &'static str;                     // the wire spelling
#[non_exhaustive] pub enum BlockLocation { #[default] Attachment, EmbeddedBase64, EmbeddedBase16 }
// Clone, Copy, Debug, PartialEq, Eq, Hash, Default; no as_str: both embedded variants
//   are written location="embedded"
#[non_exhaustive] pub enum Subblocks { #[default] Auto, Whole, Bytes(u32) }
#[non_exhaustive] pub enum FitsLayout { #[default] Derived, PrimaryImage, Extensions }
#[non_exhaustive] pub enum FitsStringPadding { #[default] Eight, Natural }
// each of the three: Clone, Copy, Debug, PartialEq, Eq, Hash, Default

// ── Metadata converters ──────────────────────────────────────────────────────────────
#[derive(Debug)]
#[non_exhaustive]
pub struct ConvertContext { /* private */ }
impl ConvertContext {
    pub fn target(&self) -> Format;
}

// ── Sample converters ────────────────────────────────────────────────────────────────
#[derive(Clone)]                       // Debug by hand: prints the name
#[must_use]
pub struct SampleConverter { /* private */ }
impl SampleConverter {
    pub fn new(
        name: impl Into<String>,
        prepare: impl Fn(&ImageSpec, &ConvertContext) -> Conversion + Send + Sync + 'static,
    ) -> SampleConverter;
    pub fn normalize() -> SampleConverter;        // reported as "normalize"
    pub fn physical_f32() -> SampleConverter;     // reported as "physical-f32"
    pub fn physical_f64() -> SampleConverter;     // reported as "physical-f64"
    pub fn where_refused(self) -> SampleConverter;
}

#[must_use]                            // Debug by hand; not Clone
pub struct Conversion { /* private */ }
impl Conversion {
    pub fn map<I: Sample, O: Sample>(
        convert: impl Fn(I) -> O + Send + Sync + 'static,
    ) -> Conversion;
    pub fn unchanged() -> Conversion;
    pub fn decline(reason: impl Into<String>) -> Conversion;
    pub fn with_bounds(self, range: SampleRange) -> Conversion;
}

// ── The sample observer ──────────────────────────────────────────────────────────────
pub trait SampleObserver {
    fn before_conversion(&mut self, run: SampleRun<'_>) {}
    fn after_conversion(&mut self, run: SampleRun<'_>) {}
}
impl<T: SampleObserver + ?Sized> SampleObserver for &mut T { /* forwards both */ }

#[derive(Clone, Copy, Debug, Default)]
pub struct NoObserver;
impl SampleObserver for NoObserver {}

#[derive(Clone, Debug)]
pub struct SampleRun<'a> { /* private */ }
impl<'a> SampleRun<'a> {
    pub fn image(&self) -> usize;                 // index into Document::images()
    pub fn channel(&self) -> u32;
    pub fn range(&self) -> std::ops::Range<usize>; // channel-planar, as write_at's offset
    pub fn samples(&self) -> SampleSlice<'a>;
}

// ── The plan and its report ──────────────────────────────────────────────────────────
#[derive(Debug)]                      // not Clone
#[must_use]
pub struct WritePlan { /* private */ }
impl WritePlan {
    pub fn report(&self) -> &WriteReport;
    pub fn is_refused(&self) -> bool;
    pub fn samples_lossless(&self) -> bool;
    pub fn metadata_lossless(&self) -> bool;
    pub fn is_lossless(&self) -> bool;
    pub fn is_verbatim(&self) -> bool;
    pub fn document(&self) -> &Document;
    pub fn residency(&self, sink: SinkKind, supply: Supply) -> Residency;
    pub fn require_lossless(self) -> Result<WritePlan>;

    pub fn sequential<W: std::io::Write>(self, sink: W) -> Result<Writer<W>>;
    pub fn seekable<W: std::io::Write + std::io::Seek>(self, sink: W) -> Result<Writer<W>>;
    pub fn create(self, path: impl AsRef<std::path::Path>) -> Result<Writer<std::fs::File>>;
}

#[derive(Clone, Debug, PartialEq)]    // + Display, one line per finding
pub struct WriteReport { /* private */ }
impl WriteReport {
    pub fn target(&self) -> Format;
    pub fn is_refused(&self) -> bool;
    pub fn samples_lossless(&self) -> bool;
    pub fn metadata_lossless(&self) -> bool;
    pub fn is_lossless(&self) -> bool;
    pub fn is_verbatim(&self) -> bool;
    pub fn is_conforming(&self) -> bool;                       // on the report only
    pub fn findings(&self) -> &[Finding];
    pub fn images(&self) -> &[ImageReport];
    pub fn bytes_written(&self) -> Option<u64>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageReport { /* private */ }
impl ImageReport {
    pub fn supplied_format(&self) -> SampleFormat;
    pub fn written_format(&self) -> SampleFormat;
    pub fn stored_format(&self) -> SampleFormat;
    pub fn scaling(&self) -> Option<Scaling>;
    pub fn unsigned_offset(&self) -> bool;
    pub fn compression(&self) -> Option<Compression>;          // resolved: the level in force, never Auto
    pub fn stored_bytes(&self) -> Option<u64>;
}

#[derive(Clone, Debug, PartialEq)]    // + Display
pub struct Finding { /* private */ }
impl Finding {
    pub fn image(&self) -> Option<usize>;
    pub fn subject(&self) -> Subject<'_>;
    pub fn position(&self) -> Option<usize>;                   // None for Converted
    pub fn effect(&self) -> Effect;
    pub fn cause(&self) -> Option<Cause>;                      // None for Converted
    pub fn change(&self) -> Option<Change>;                    // Some for Converted
    pub fn converter(&self) -> Option<&str>;
    pub fn detail(&self) -> &str;
}

#[non_exhaustive]
pub enum Subject<'a> {
    Samples, Attribute(&'a str), Keyword(&'a Keyword), Property(&'a Property),
    Keywords, Properties, Setting(&'a str), Document,
}
#[non_exhaustive] pub enum Effect { Refused, NotWritten, Altered, Converted, NonConforming, Note }
#[non_exhaustive] pub enum Cause {
    Invalid, TargetFormat, Conformance, WriterOwned, Build, ValueUnavailable, ReaderLimits,
    Converter, Declined,
}
#[non_exhaustive] pub enum Change { Removed, Added, Replaced, Reordered }
#[non_exhaustive] pub enum SinkKind { Sequential, Seekable }
#[non_exhaustive] pub enum Supply { Whole, Runs }
#[non_exhaustive]
pub enum Residency {
    #[non_exhaustive] Streaming { bytes: u64 },
    #[non_exhaustive] Image { bytes: u64 },
    #[non_exhaustive] Unit { bytes: u64 },
}
impl Residency {
    pub fn bytes(&self) -> u64;                                // whichever variant
}
// Subject: Clone, Copy, Debug, PartialEq, Eq. The six enums after it: those and Hash

// ── The writer ───────────────────────────────────────────────────────────────────────
#[must_use]                           // Debug by hand; Drop writes nothing
pub struct Writer<W: std::io::Write, O: SampleObserver = NoObserver> { /* private */ }
impl<W: std::io::Write> Writer<W> {
    pub fn with_observer<O: SampleObserver>(self, observer: O) -> Writer<W, O>;
    // shown runs from the next accepted one
}
impl<W: std::io::Write, O: SampleObserver> Writer<W, O> {
    pub fn report(&self) -> &WriteReport;
    pub fn is_seekable(&self) -> bool;
    pub fn image_index(&self) -> Option<usize>;
    pub fn remaining(&self) -> usize;
    pub fn write_image(&mut self, samples: SampleSlice<'_>) -> Result<()>;
    pub fn write_at(&mut self, offset: usize, samples: SampleSlice<'_>) -> Result<()>;
    pub fn finish(self) -> Result<(W, WriteReport)>;           // an owned observer is dropped
}

// ── Root re-exports, under #[cfg(feature = "write")] ─────────────────────────────────
pub use spec::{Document, FeedOrder, ImageSpec};
pub use write::{
    BlockLocation, Cause, Change, Checksum, Codec, Compression, Conformance, Conversion,
    ConvertContext, Effect, Finding, FitsLayout, FitsStringPadding, ImageReport, NoObserver,
    Residency, SampleConverter, SampleObserver, SampleRun, SinkKind, Subblocks, Subject, Supply,
    WriteOptions, WritePlan, WriteReport, Writer,
};
```

The write surface is twenty-nine public types and one public trait, `SampleObserver`. `WriteOptions`
has fifteen public fields. `Error` has no variant for writing. No type changes shape with `fits`,
`xisf`, `checksum` or `libzstd`: a format or codec this build cannot write is a `Cause::Build`
finding in the plan, never a missing variant. What the derives do not say: `WriteOptions` holds both
converter lists behind `Arc`, so a clone shares them, and it has no `PartialEq` because closures
have no equality. `WritePlan` is not `Clone`: it holds its own document and report and is consumed
by an opener. `Subject<'a>` borrows the `Finding` it was read from, and `SampleRun<'a>` borrows the
run it shows; these are the only two lifetimes on the surface. `Writer<W, O>` owns the sink and the
plan and is `Send` and `Sync` as `W` and `O` are. `Conversion::map` needs three things of the sealed
half of `Sample`, none of them a public method: a `SampleFormat` constant, the projection back to a
`SampleSlice`, and a `'static` bound (§ Module layout). Dropping an unused `WriteOptions`,
`WritePlan` or `Writer` is a missing call, and for `Writer` it is a truncated file. Each is
therefore `#[must_use]`, as the two converter types are.

#### Constructors on the shared metadata types

`Keyword`, `Property` and `Cfa` have no public constructor in a read-only build, because a
reader is their only source. `Resolution` and `DisplayFunction` have only `Default`, the
values §11.11 and §11.9 name. The constructors of the surface exist to build writer input. Those for
block values, `Property::block`, `Property::with_bytes` and `BlockBytes::new`, are specified by
[the property-blocks design](2026-12-12-astroframe-property-blocks.md), § The writer-facing
contract. `PropertyType::as_str` returns the canonical name of §8.4.4, and for `Other` the text
it carries. Six decisions govern the constructors:

| Decision | Reason |
| --- | --- |
| Infallible, and they validate nothing | Whether a text can be written depends on the target and the conformance setting. A constructor that rejected text would pick one rule, and a keyword a converter builds would be judged differently from one a reader produced. The plan judges all of them once |
| Text in, text out | `Keyword::literal(name, text)` writes `text` as given and never reformats it: the reader's verbatim rule for `ValueKind::Other`, read backwards |
| Three constructors for three value kinds | The kind drives serialization in both formats, so the constructor's name chooses it and nothing guesses it from the text: `Keyword::literal("OBJECT", "M31")` is a bare token and is judged as one. The name `literal` is forced, since `Keyword` has the accessor `value(&self)`. A commentary keyword's text is its comment, which is where the reader reports it, so `with_comment` on a commentary keyword replaces the text |
| The tags are set and not read | A built keyword reports `KeywordOrigin::Image` and a built property `PropertyScope::Image`. Placement on write is by list (§ The input model), so a tag never becomes an instruction |
| `Keyword` stays one allocation | The constructors go through the packing the decoders use, and the `keyword_stays_packed` size test keeps holding |
| `DisplayFunction` is built from its default, one named setter per parameter | The five parameters have one type, so a five-argument constructor would let `shadows` and `highlights` change places and still compile |

#### The input model

**A caller states what it holds; it does not hand back what a file said.** `ImageSpec` is a
write-side description. `Header` is a read-side report: it carries what the reader made of a file
(`granularity`, `decline_reason`, a four-state `Bounds`), which a caller with a camera's image
cannot state. The header constructors give the round trip without making reader state writer input.

**Eleven public fields and four private facts**, split by who may change a thing after
construction. The fields are statements a caller or a metadata converter supplies or corrects
by assignment, in the `Limits` idiom. Each is an `Option`, and `None` means "not stated": the
writer omits it and a reread reports the format's default. Geometry, sample format, FITS
scaling and feed order are private because they state what the samples are and how they
arrive. A metadata converter that changed one of them would make the description disagree with
the caller's buffer, and its plan is refused. A change of sample type is a sample converter's.

| Item | Contract |
| --- | --- |
| `new(width, height, channels, sample_format)` | `InvalidRequest` for a zero axis, for `width × height × channels` beyond `usize`, and for a byte count beyond `u64`, using the reader's checked narrowing. `sample_count()` and every later size are therefore infallible. All eleven fields `None`, both lists empty, no scaling, `FeedOrder::Planar` |
| `from_header(&Header)` | The image a reader position reports, **at image scope only**, and its doc comment says so in its first sentence. It is the form for combining frames from several files; a caller copying one source uses `Document::from_header` or `push_header`, which carry both scopes. At a declined position it returns `Error::from(&DeclineReason)`, the class that position's own pixel calls raise, so a batch tool uses the skip path it already has |
| `with_fits_scaling(self, bscale, bzero)` | States the pair that accompanies the stored integers. `InvalidRequest` for a non-finite value and for nothing else. `bscale == 0` is accepted: the reader reports that pair for a file that states it, and the description has to be writable back. Whether the pair can stand beside the sample type, and whether the target can carry it, are the plan's questions (§ Sample encoding) |
| `with_feed_order(self, FeedOrder)` | States the order in which runs will reach `write_at`. Infallible |
| `with_sample_format(self, SampleFormat)` | Restates the sample type of the image the caller is about to supply. It keeps the geometry, the eleven fields, both lists and the feed order. It clears the FITS scaling, since a pair stated beside one stored type says nothing about another. It converts nothing. `InvalidRequest` when the byte count at that format exceeds `u64`. Keyword copies of `BITPIX`, `BSCALE` and `BZERO` stay in the list and are judged by the plan like any other copy |
| `keywords()`, `properties()`; `keywords_mut()`, `properties_mut()` | `keywords()` and `properties()` return slices in the order they will be written. `keywords_mut()` and `properties_mut()` return `&mut Vec`, copying the list on first use when it is shared. The `Vec` API is the whole edit API: no builder type, no journal |

**Lists share until edited.** A `Header` holds `Arc<[Keyword]>` and `Arc<[Property]>`, and the
header constructors take those allocations. No `&mut Vec<T>` can be lent out of an `Arc<[T]>`, so
each of the four lists is a private `enum List<T> { Shared(Arc<[T]>), Owned(Arc<Vec<T>>) }`. The
first `keywords_mut()` copies a `Shared` list into `Owned`, at a cost of one reference count per
keyword, and later calls go through `Arc::make_mut`. Both arms clone by reference count, so a clone
of a document, the plan's private copy and each converter snapshot cost one count per list. An owned
arm holding a bare `Vec<T>` would copy the list instead. "The same allocation" means pointer
equality on that `Arc`, which lets the converter comparison skip an untouched list (§ Metadata
converters).

**What the header constructors take from a `Header`.** `Document::from_header(h)` is
`Document::new()` followed by `push_header(h)`, so the two share every row.

| `Header` reports | The description states | Notes |
| --- | --- | --- |
| `geometry()`, `sample_format()`, `scaling()` | the same | A header fetched after `select_channel` states one channel, and so does the spec: the description is of what the reader will produce. Geometry never comes from keyword text |
| `bounds()` | `bounds` | `Declared(r)` and `CallerSupplied { effective: r, .. }` give `Some(r)`: a `set_bounds` range is the caller's statement and is written as stated, with no finding. `FormatDefault` and `Unavailable` give `None` |
| `bounds()` of `Unavailable(InvalidDeclared)` | `bounds: None`, and a private record | The source declared a range, or omitted a required one, and the header does not carry its text. Written with no `bounds`, such an integer XISF image would reread as `FormatDefault`: a source the reader refuses to normalize would become one it normalizes over the default range, with nothing said. So a plan over a spec that carries the record and still states no `bounds` has one finding, for any image on a FITS target and for an integer image on an XISF target: `NotWritten`, `ValueUnavailable`, `Subject::Attribute("bounds")`. A floating-point image on an XISF target has the conformance finding in its place (§ Conformance → Rules the setting moves). Assigning `bounds` is the statement and raises no finding. `with_sample_format` keeps the record, and `Unavailable(NoFormatDefault)` makes none. The record has no accessor |
| the ten other attribute accessors | the matching field | `image_id()` and `image_uuid()` give `id` and `uuid`. An XISF header reports the specification default for an absent attribute; the spec states it and the writer omits it again |
| own keywords; image-scope properties | `keywords()`; `properties()` | The header's own allocations, order kept |
| `PrimaryHeader`-origin keywords; `Metadata`-scope properties | `Document::keywords`, unless the list describes an array (the `Document` table below); `Document::properties` | `Document::from_header` and `push_header` only |
| a property whose value is `PropertyValue::Block` | the same description, with no bytes | The header constructors fetch nothing, and a property left that way is reported not written (§ Writing XISF → Properties has the outcome for each value). A caller that copies replaces each one before planning, with `Reader::read_property_blocks` over each list, as sketch (c) does. That method is the reader's, gated on `read` alone and specified by the property-blocks design. No helper on `Document` takes a reader: it would be the one item gated on both `read` and `write` |
| `pixel_storage() == Some(Normal)`, several channels | `FeedOrder::RowInterleaved` | The order that image's chunks arrive in |
| `format()`, `row_order()`, `granularity()`, `channel_index()` | nothing | The target is the options'. `ROWORDER` travels as a keyword. `granularity()` and `channel_index()` describe a reader |

**`Document` holds document scope once**. It holds the images of one output file and the two
lists that belong to the file and to no image: the keywords of a FITS primary header that holds
no image, and the properties of the XISF `Metadata` element. Placement is by list, never by tag.
An item in an `ImageSpec` list belongs to that image, and an item in a `Document` list belongs to
the document. `Keyword::origin()` and `Property::scope()` are not consulted on write.

| Item | Contract |
| --- | --- |
| `new()`, `Default`; `From<ImageSpec>` | `new()` and `Default`: no image and no metadata, and the plan of that document is refused (`Invalid`). `From<ImageSpec>`: one image and empty document scope |
| `push(ImageSpec)` | Appends an image. Infallible: it adds no document-scope metadata, so nothing can conflict |
| `from_header(&Header)`, `push_header(&Header)` | Appends the image and reconciles the header's document scope with the document's, by the next three rows. Errors: the class of a declined position, or `InvalidRequest` naming the list that differed. On an error the document is unchanged |
| A `PrimaryHeader`-origin list that describes an array, in any header pushed | The list is left out of `Document::keywords`, and the document records that it was. The reader reports a primary's cards behind every extension's own cards, whether or not that primary holds data. The cards of a primary that holds an array (`BUNIT`, `DATAMIN`, the axis-indexed WCS cards) describe that array. If adopted, they would be written into a data-less primary, where they describe nothing, and would reread behind every image. Appendix K likewise means inheritance for files whose primary array is null. The header of such a primary itself carries no `PrimaryHeader`-origin list: its cards are that image's own keywords. So the list is met on an extension's header, whether the primary's header was pushed before it or not. The test reads the list as the reader sizes a header (`Sizing::read`, so a quoted card is not a number): the list describes an array when `NAXIS` is above 0 and either no `NAXISn` for n from 1 to `NAXIS` is 0 or `GROUPS` is the logical `T` (random groups: §4.4.1.1 excepts its `NAXIS1 = 0`, and data follow). A `NAXISn` card for n above `NAXIS` is not read. Nothing is sized from those cards. A plan over a document that holds the record carries one finding, however many headers made it: `Note`, `WriterOwned`, `Subject::Document`, saying that the source's primary HDU held an array, that its cards are not document keywords, and that they are in this document only as the own keywords of the image pushed from that primary, if it was pushed |
| The first header pushed into an empty document | Sets `Document::properties` from its `Metadata`-scope properties, and `Document::keywords` from its `PrimaryHeader`-origin keywords, unless the row above leaves that list out |
| Every later header | Its document scope must equal the document's, compared by allocation first and by tuple otherwise, origin tags ignored: equal properties, and keywords that are equal or that describe an array while `Document::keywords` is empty, in which case the row above applies and the same record is made. Any other difference is the `InvalidRequest` of the row on `push_header`. A caller combining several files pushes `ImageSpec::from_header(&header)?` and states the document scope itself. Merging by guesswork (the first source's lists, or the union) writes an observatory property onto images it was never said about |
| `images_mut()` | `&mut [ImageSpec]`: no removal and no insertion, so the image count changes only through `push`. The slice does offer `swap` and the sorts, so "image `i`" means the index when `plan` is called |

The record of a left-out primary list is set only by `from_header` and `push_header`, and it
has no accessor. `Clone` keeps it. The plan reads it from the caller's document, so no metadata
converter can clear it, and step 4a of § Errors → Write validation order emits its `Note`.

**The whole document is described before the first byte**, for both formats and both sink
kinds. The XISF header precedes every block and states where each one is. A FITS primary has
to know whether it holds an image. A query whose answer covers the file needs the file.
Declaring images one at a time is in § Deferred and out of scope.

**One options value names one target.** `WriteOptions` holds everything a write is told that
is not about one image, and § Options specifies every field. `plan`, `write` and `write_file`
take `&self`, so one value is shared by reference across a batch and across threads.

#### The writer

`Writer<W, O = NoObserver>` has no configuration: it reports, accepts samples and finishes.
`with_observer` lends a `Writer<W>` an observer (§ Sample converters and the sample observer).

```
                    ┌──────────────── image i ────────────────┐
 opener ─► Ready(i) ── write_image ─────────────────────────► Ready(i+1) ── … ──► Complete ── finish ──► (W, WriteReport)
              │                                                   ▲
              └── write_at(0, ..) ──► Partial(i) ── write_at ─────┘
                                          │  (last run of image i)
                                          ├── write_image: InvalidRequest, state kept
                                          └── finish: InvalidRequest, the writer consumed
 any state ── Io error · failed internal check · panic in attached code ──► Poisoned
```

| Method | Contract |
| --- | --- |
| `report()` | The plan's report. `bytes_written()` and the `stored_bytes()` of compressed blocks are `None` until `finish` |
| `is_seekable()` | Which opener built it |
| `image_index()`, `remaining()` | The image the next samples belong to, in document order, and the samples it still needs; `None` and `0` once every image is complete. The writer advances by itself when an image's last sample arrives |
| `write_image(samples)` | The current image, whole, channel-planar, whatever its feed order. The length is exactly `sample_count()`, checked with `==` as `read_image_into` checks its destination. Legal only when no sample of the current image has been written |
| `write_at(offset, samples)` | A run of the current image at `offset` samples in channel-planar coordinates, the next one in the image's `FeedOrder` (§ Streaming and memory → Runs). An empty run at the expected offset does nothing |

| Rule | Reason, and what follows |
| --- | --- |
| Samples are borrowed for the call | Both methods take `SampleSlice<'_>`, the type a `Chunk` yields. The writer copies what it must hold and keeps no reference |
| `offset` is redundant by design | The next offset is always determined. `write_at` takes it because a reader's chunks carry one in the same coordinates: passing `chunk.range().start` makes a skipped, repeated or reordered chunk an `InvalidRequest` at the call that did it. A position-free append would instead write a shifted image and report success |
| Every misuse is checked before a byte moves | A run's variant is checked against the supplied format, the image's `sample_format()` as the caller described it, regardless of what a sample converter stores. A wrong variant, length or offset, a run past the image's end or across a boundary its feed order does not allow, a `write_image` on a partly written image, a sample after the last image: each is `InvalidRequest`. The writer is left as it was, and the corrected call succeeds |
| Three things poison the writer | An `Io` error, after which the sink holds an unknown prefix; a failed internal check, which is `Io` as well (§ Errors → A failed internal check); a panic in attached code (§ Errors → No caller input panics). Every later call, `finish` included, is `InvalidRequest` naming the earlier failure |
| No per-image settings and no per-image writer | Everything about image `i` was fixed by the plan, so nothing is passed when it begins and nothing leaks from it to image `i + 1` |

#### Finish semantics

`finish` is the only way a file is completed. It takes the writer by value, returns the sink
and the final report, and drops an owned observer. Dropping a writer writes nothing, since a
drop could only add invented samples (§ Errors → Where a write fault surfaces, and what it
leaves behind).

1. **It checks completeness first.** With any image incomplete it is `InvalidRequest` naming
   the image and the samples still owed, and nothing is written. The call consumed the writer,
   so a caller that may be short of samples asks `remaining()` first.
2. **It writes what is still held.** For FITS that is nothing, under either value of
   `fits_checksum`: every HDU is whole in the sink when its last sample has been accepted. For
   XISF it is the held unit, or the header that goes into its reservation, in the configurations
   the table of § Sinks: Write versus Write + Seek gives for each, and nothing for a unit whose
   header was final at open.
3. **It flushes and does not sync.** One `Write::flush` pushes a caller's `BufWriter` through.
   Durability is a policy, and `finish` returns the `File` to the caller that wants `sync_all`.
4. **It returns the report**, with `bytes_written()` (the length of the unit from the position
   the writer was built at, reservation included) and every `stored_bytes()` filled in. Its
   findings are the plan's, followed only by `Note`s that depend on sample values: the two
   nothing-shrank notes of § Writing XISF → Compression.

#### Remaining surface decisions

| Decision | Reason |
| --- | --- |
| `write` is the whole path in one call, built on the long form | It is `plan(&document).sequential(sink)?`, then `write_image`, then `finish`. That is the case with nothing to decide: one image, its samples held whole, and a writer with no observer. A refused plan fails first, with its class; more than one image is then `InvalidRequest`. Both come before the sink is touched. `write` is the forward-only form whatever the sink is. On a seekable sink under `fits_checksum`, compression or a checksum it holds what the `Sequential` column of § Streaming and memory → What the writer holds states, and a file the caller created before the call exists whether or not the plan is refused |
| `write_file` is the same path for a file | It is `plan(&document).create(path)?`, then `write_image`, then `finish`, and it returns the `File` as `finish` does. The plan's refusal and then the one-image check both come before `create` is called, so a refused plan, and a document of more than one image, leave no file at the path. The sink is seekable, so the cost is the `Seekable` column. A caller writing to a path uses it, and `write` serves pipes and buffers |
| `write` takes a `Document`, never a bare `ImageSpec` | The only spec a reader gives carries image scope alone. A one-call form over it would drop the document scope and report the write lossless, because the plan never saw it |
| The options are `WriteOptions`, beside `DecodeOptions` | They are named for the call they configure. "Encode" names the two private modules that render bytes. It names none of the description, query and converter surface that the options also govern, so `EncodeOptions` lost |
| `ImageSpec::with_sample_format` is offered | A caller that converts samples by hand needs the description of the result. Building it with `new` and copying fields and lists cannot carry the private record of an unusable source range |
| `Finding::change()` returns a `Change` | What a converter did to an item is matched as a value and never parsed out of `detail()` |
| `with_` and no `set_` | Every configuration call is by value, on a value not yet used. The two prefixes keep the contracts the library design gives them |
| One numbering | `Writer::image_index()`, `Finding::image()` and `SampleRun::image()` index `Document::images()`, zero-based. `WritePlan::document()` is the document that is written. It is the one place the converters' combined result can be read, and it is what `Finding::position()` indexes. A position therefore means something while the plan is held, and `subject()` is the handle that lasts |
| `residency` takes the sink kind as a value | The plan cannot know which opener will be called, and the caller often asks in order to choose. `create` is `SinkKind::Seekable` |
| `Debug` is by hand where a derive would ask too much | Converter names for `WriteOptions` and `SampleConverter`. The sink kind, current image and `remaining()` for `Writer`. That requires nothing of `W` or `O`, so a `Writer<&mut dyn Write>` stays `Debug`. The reader's form requires `S: Debug`, and the difference is deliberate |
| Doc comments | Every fallible item has an `# Errors` section listing its classes; for the openers it is the class of the first `Refused` finding. Citations are written `§10.6.1` and "Table 11", never in square brackets, so rustdoc reads no intra-doc link |

#### Usage sketches

Signatures only; errors are `?` in a function returning `astroframe::Result`. Sample converters
and the observer are in § Sample converters and the sample observer.

**(a) An image produced in memory, one call.**
```rust
let mut spec = ImageSpec::new(4096, 2160, 1, SampleFormat::U16)?;
spec.keywords_mut().push(Keyword::literal("EXPTIME", "300.0").with_comment("[s] exposure"));
let (_file, report) = WriteOptions::new(Format::Fits)
    .write_file("light.fits", &Document::from(spec), SampleSlice::U16(&pixels))?;
assert!(report.is_lossless());
```

**(b) The query, before anything is written.**
```rust
let plan = options.plan(&document);
if plan.is_refused() { return skip(path, plan.report()); }       // the report prints every finding
if !plan.samples_lossless() { eprintln!("{path}: samples are converted"); }
if !plan.metadata_lossless() { eprintln!("{path}: metadata loss:\n{}", plan.report()); }
if plan.is_lossless() && !plan.is_verbatim() { eprintln!("{path}: a converter changed the description"); }
```

**(c) A streamed same-format copy of a multi-image file, property blocks fetched first.**
```rust
let (mut headers, mut document) = (Reader::open(&src)?, Document::new());
while headers.next_image()? {
    document.push_header(&headers.current_header()?)?;
}
headers.read_property_blocks(document.properties_mut())?;       // only its own reader fetches
for image in document.images_mut() {
    headers.read_property_blocks(image.properties_mut())?;      // a shared block: once per list
}
let options = WriteOptions::new(Format::Xisf).with_conformance(Conformance::Lenient);
let (mut reader, mut writer) = (Reader::open(&src)?, options.plan(&document).create(&dst)?);
while reader.next_image()? {
    let mut chunks = reader.chunks();
    while let Some(chunk) = chunks.next_chunk()? {
        writer.write_at(chunk.range().start, chunk.samples())?;
    }
}
writer.finish()?.0.sync_all()?;                                 // durability is the caller's
```

**(d) Lossless or error.**
```rust
let writer = options.plan(&document).require_lossless()?.seekable(Cursor::new(Vec::new()))?;
```

**(e) One options value, a batch, several threads, and the reader's skip test.**
```rust
frames.par_iter().try_for_each(|src| match convert_one(&options, src) {   // the caller's pool
    Ok(report) => { log(src, &report); Ok(()) }
    Err(error) if error.is_io() || error.is_invalid_request() => Err(error),   // abort; a bug
    Err(error) => { eprintln!("{}: skipped: {error}", src.display()); Ok(()) }
})?;
```

**(f) Images from scratch, with document-scope metadata and opaque caller data.**
```rust
let mut document = Document::new();
document.keywords_mut().push(Keyword::string("OBSERVER", "..."));
frames.iter().for_each(|frame| document.push(frame.spec.clone()));
let state = BlockBytes::new(blob, BlockDimensions::Vector { length }, ByteOrder::Little);
document.images_mut()[0].properties_mut()
    .push(Property::block("Pipeline:State", PropertyType::UI8Vector, state));
let mut writer = WriteOptions::new(Format::Xisf).plan(&document).create(&path)?;
for frame in &frames { writer.write_image(frame.samples.as_slice())?; }
writer.finish()?;
```

### The losslessness query

The query is the writer's counterpart of `Header::decline_reason()` and `Header::granularity()`.
It answers "what will happen if I write this" before anything is written.

**The inputs are everything that can affect the outcome, and no sample is among them**: the
document, the target, the settings, the `Limits`, the attached converters of both kinds, and
this build's features. The query can be pure because the writer converts no sample of its own
accord. Whether an image's samples can be held is therefore a fact about its type and scaling,
never about its values. Where the caller attaches a sample converter, the plan says that the
samples are converted. It claims nothing about what the conversion preserved: "converted" is
the one statement about a conversion that needs no pixel.

#### What lossless means, per category

The report answers for samples and for metadata separately. Every predicate is derived from
the findings and from nothing else: no cause, no subject and no category is an exception.

| Predicate | Holds when |
| --- | --- |
| `is_refused()` | Some finding is `Refused` |
| `samples_lossless()` | Not refused, and no finding is `Converted` with `Subject::Samples` |
| `metadata_lossless()` | Not refused, and no finding is `NotWritten` or `Altered` |
| `is_lossless()` | Both halves hold |
| `is_verbatim()` | `is_lossless()`, and no finding is `Converted` |
| `is_conforming()` | No finding is `NonConforming`. Always true under `Strict` (§ Conformance) |

Each predicate is on both `WritePlan` and `WriteReport`, except `is_conforming()`, which is on
the report only. Each half is a promise about a reread with this crate's reader, under limits
that admit the file. `samples_lossless()` promises the Samples and Scaling rows below, and
`metadata_lossless()` every other row, as `WritePlan::document()` states it. `is_verbatim()`
adds that the plan's document is the caller's. A refused plan writes no file, so neither half
holds for it. Each cell names the finding a difference yields, and a FITS cell that names
`NotWritten` with no cause has `TargetFormat`. "No finding" or `Note` marks an equivalence adopted
on purpose. A reread that differs in a way no cell names is a defect, and *No silent loss* grades
it.

| Category | Lossless means, on reread | FITS target | XISF target |
| --- | --- | --- | --- |
| **Samples** | § Sample encoding's round-trip statement, against the samples supplied | Every one of the nine formats is held | The six unsigned and float formats as supplied; the three signed ones only under their Table 11 pair. Anything else is `Refused`, `TargetFormat` |
| **Scaling** | `scaling()` reports the stated pair as the same two `f64`s | Written as stated. An absent pair and (1, 0) are the same statement. `U16`, `U32` and `U64` are written under their Table 11 pair, and a pair other than (1, 0) stated beside one of them is `Refused`, `Invalid` | XISF has no scaling. (1, 0) is dropped without a finding. The Table 11 pair on a signed image is absorbed by the flip: the reread reports the unsigned type and no scaling, and `ImageReport::unsigned_offset()` says so. Any other pair is `Refused`: `Invalid` beside `U16`, `U32` or `U64`, and `TargetFormat` beside any other type |
| **Bounds** | `bounds()` reports the stated range as the same two `f64`s with the same provenance: `Declared` when one was stated, the format default when none was | No home in FITS 4.0. A stated range is `NotWritten`, `TargetFormat`; one equal to what the reread's default reports is a `Note`, `TargetFormat`. A source range the reader could not use, with none stated since, is `NotWritten`, `ValueUnavailable` | Written so that it reparses to the identical pair, even when it equals the default. A float image with none is governed by § Conformance. On an integer image, an unusable source range with none stated since is `NotWritten`, `ValueUnavailable` |
| **Colour space** | `color_space()` reports the stated value | No home. `Rgb` and `CieLab` are `NotWritten`. `Gray` on one channel is no finding; on several it is `NotWritten` (§ Writing FITS → Samples, axes and padding) | Written, except `CieLab`, which is `Refused`, `TargetFormat`. None stated on several channels is a `Note`, `TargetFormat`: the default is `Gray` and later channels read as alpha. `Rgb` on fewer than three channels is governed by § Conformance |
| **Channel layout** | Width, height and channel count are equal and every sample is at the same (channel, row, column). `pixel_storage()` reports the stated model | Geometry always exact. A stated `Normal` is `NotWritten`: FITS has one layout, and no sample moves | Geometry always exact. The stated storage model is written |
| **CFA** | `cfa()` reports the same pattern, width, height and name | No home: `NotWritten` when stated | Written |
| **Other attributes** (`offset`, `orientation`, `image_type`, `id`, `uuid`, `resolution`, `display_function`) | Each accessor reports the stated value, floating-point values by bit pattern | No home. A value equal, bit for bit, to the XISF default is no finding; any other is `NotWritten` | Written. A value equal, bit for bit, to the default is omitted and rereads equal; `-0.0` is not the default `0.0` and is written |
| **Keywords** | The keywords the writer does not own reread as the same sequence of (name, value text, value kind, comment), duplicates and order included, at the scope each was stated | Carried. Each departure is a finding of the keyword rules | Carried as `FITSKeyword`, with the scope equivalence below |
| **Properties** | Every property rereads as the same (id, type, value text, format, comment), in order, at the scope it was stated. For a block value, [the property-blocks design](2026-12-12-astroframe-property-blocks.md), § The writer-facing contract, defines a lossless copy | No home. Every property is `NotWritten`, `TargetFormat`, each once, unless a metadata converter consumed it or it is one of the generated `XISF:` properties, below | Carried: `Text` as text, `Bytes` as a block. `Block` and `Unavailable` values are `NotWritten`, `ValueUnavailable` (§ Writing XISF → Properties) |
| **Document** | The reread walks the same number of images in the same order | Always | Always |

On an XISF target, an item the specification does not allow as stated is `Refused` or `NotWritten`
under `Strict`, and written under `Lenient`. On that target, an item the reader would not read back
is `TargetFormat` under both. § Conformance and § Errors → Write validation order hold the
inventory. Four equivalences are adopted. Each is reported, and the comparator the acceptance
criteria use applies the same four.

| Equivalence | What a reread shows, and why it is equal | Reported as |
| --- | --- | --- |
| An absent comment and an empty one | XISF §11.6 makes `comment` a mandatory attribute, so a keyword with no comment rereads from XISF with an empty one. A FITS target keeps the two apart (§ Writing FITS → Card rendering) | One document-scope `Note`, `TargetFormat`, `Subject::Document`, on an XISF plan that holds such a keyword |
| Document scope and "under every image" | Document keywords going to XISF reread as the last keywords of every image, the order `Header::keywords()` reports for a FITS extension. Every tuple is present, in order, on every image the scope covered. XISF has no element that holds a keyword once for the whole unit. `FitsLayout::PrimaryImage` reads the same way | One `Note`, `TargetFormat`, `Subject::Document` (§ Writing XISF → Keywords, § Writing FITS → HDU layout) |
| The cards of a data-less primary | A document keyword under a name the FITS writer owns states the shape of an HDU an XISF unit does not have. One that agrees with a data-less primary is absent from the reread | Its own `Note`, `WriterOwned` (§ Writing XISF → Keywords) |
| The interleaving of the two property scopes | The reader merges `Metadata` properties and an image's own properties in element order. A description holds two lists and no interleaving. The writer puts `Metadata` first. A copy of a source that had `Metadata` after an `Image` therefore rereads each scope equal and in order, but the merged `Header::properties()` comes back in the other order, and `Header::property(id)` answers from the document scope for an identifier stated at both | One document-scope `Note`, `TargetFormat`, `Subject::Document`, on an XISF plan with properties at both scopes |

**A keyword or property the writer owns is compared as a fact, never as text.** A caller's
copy is judged by whether it agrees with the image. § Writing FITS → Writer-owned keywords has
the rule, § Writing XISF → Keywords covers the cards that cross formats, and § Writing XISF →
The `Metadata` element covers the generated properties. One part moves the verdict and is
decided here. A copy of an item that describes how the source was encoded (the
generated `XISF:` properties of §11.4, `CHECKSUM`, `DATASUM`) is a `Note`, `WriterOwned`, on
both targets. Such a copy states a fact about a header and a byte stream that the output does
not contain, and nothing said about the image is lost. If these copies counted as losses,
every copy of an XISF file would be lossy.

**What the writer originates follows one rule on both targets.** An item that restates what the
description states (a mandatory FITS card, `EXTEND = T`, half of a scaling pair) is no difference
and has no finding. An item that states what the description does not, a fact about this write
or its bytes, is a `Note`, `WriterOwned`. Those items are each generated `Metadata` property with
no counterpart in the document, the two checksum cards under `fits_checksum`, and the data-less
primary that `FitsLayout::Extensions` gives a document with no document keywords.

Three consequences of the table:

- **Samples are held exactly, converted, or refused, and the plan knows which without a
  pixel.** Every `NotWritten` and `Altered` finding is about metadata. A converted image is
  never sample-lossless. Whether a conversion preserved every value depends on the values, so
  `physical_f64` over `U16`, which is exact, gets the same verdict as `normalize`, which is not
  invertible at 32 bits. **The verdict follows the conversion that applies, never the
  converter that is attached**: an image for which every converter answers `unchanged` is
  written bit for bit, has no finding and is lossless. A batch under `where_refused` therefore
  reports its exact copies as exact. A conversion the caller makes by hand, describing the
  result with `ImageSpec::with_sample_format`, is not reported, since the plan is shown that
  image alone.
- **Metadata is judged on the document the converters left.** What a metadata converter
  removed is `Converted` and reported with the removed item. It counts against `is_verbatim()`
  alone, because the caller attached that converter and its change is in the report whole. A
  sample conversion counts against the samples half, because its effect on values is unknown
  until they exist.
- **Cross-format lossless is real and it is narrow.** FITS to XISF: a `U8` image, a Table 11
  integer image with its scaling cards, or a float image with a stated `bounds`. XISF to FITS:
  an image with no properties and no non-default attribute, which is rare.

#### Findings

A `WriteReport` is an ordered list of findings. A finding says which item (`image()`,
`subject()`, `position()`), what happens to it (`effect()`), why (`cause()`), and what a
person should read (`detail()`, one sentence naming what was expected and what was found). A
`Converted` finding has a `converter()` and a `change()`, and no cause. The change is typed
(`Removed`, `Added`, `Replaced`, `Reordered`) so that no caller reads a direction out of
`detail()`. A refusal a converter caused (`Cause::Converter`, `Cause::Declined`) has a cause
and a converter, and no change. Every other finding has a cause, and neither a converter nor a
change.

| `Effect` | Meaning | Counts against |
| --- | --- | --- |
| `Refused` | No file is written | every predicate |
| `NotWritten` | A metadata item, or the part `detail` names, is absent from the output | `metadata_lossless()` |
| `Altered` | A metadata item rereads differently from what was stated | `metadata_lossless()` |
| `Converted` | A converter changed the description (`Subject` of the item) or the samples (`Subject::Samples`) | `is_verbatim()`; with `Subject::Samples`, also `samples_lossless()` |
| `NonConforming` | The item is written as stated in a form the specification does not allow, and rereads as stated. `Lenient` only | `is_conforming()` only |
| `Note` | Nothing the caller stated is lost; the report says something the caller may want to know | nothing |

| `Cause` | Meaning | A caller's move |
| --- | --- | --- |
| `Invalid` | The options, or a statement only the caller's code can make, are ill formed. No value a reader reports produces it | Fix the call |
| `TargetFormat` | The format has no form for the item that the reader reads back as stated. No setting and no build changes it | Skip, or convert |
| `Conformance` | The target's specification does not allow the item as stated, and the reader reads the stated form back. `Strict`: `NotWritten`, or `Refused` for an image attribute. `Lenient`: `NonConforming`. A caller's `INHERIT = T` that `Lenient` carries has this cause under `Strict` and no finding under `Lenient`, because the carried card conforms (§ Conformance → Rules the setting moves) | Set `Conformance::Lenient`, or correct the item |
| `WriterOwned` | The item is structure the writer writes by its own rules | None needed |
| `Build` | This build lacks the feature (`fits`, `xisf`, `checksum`, `libzstd`) | Rebuild, or change the setting |
| `ValueUnavailable` | The description names a value it does not hold: an unfetched `PropertyValue::Block`, a `PropertyValue::Unavailable`, a source `bounds` the reader could not use | Fetch or state the value |
| `ReaderLimits` | The output exceeds `WriteOptions::limits`. A `Note`, except where a setting the caller named causes the excess | Raise the limit on the reading side, or change the setting |
| `Converter` | Attached code broke its contract: a metadata converter changed the image count or a private fact; a `Conversion::map` names an input type that is not the image's format | Fix the converter |
| `Declined` | A sample converter answered `Conversion::decline` for the image | State what the detail names, attach another converter, or skip |

**The cause follows who can make the statement and what would lift it**, because the error
class follows the cause (§ Errors → The class of a refused plan). `Invalid` is left for what no
file can state: an empty document, a setting of the other format or ill formed in itself, a
`Bytes` value whose length contradicts its type. A value that came from a file causes
`Conformance` or `TargetFormat`. It is `Conformance` when the target has a form the reader reads
back and a specification alone forbids it (an `Rgb` colour space on one channel, an `imageType`
outside Table 12). A caller can therefore ask the report which losses `Lenient` would write. It
is `TargetFormat` when no such form exists (a property going to FITS, text outside XML `Char`).

**An item has at most one finding on each of two axes.** The keyword and property rules give
an item one difference finding, for the first rule in order that matches it. Under `Lenient`,
an item written outside the specification also has one `NonConforming` finding, directly after
the difference finding. The `NonConforming` finding never counts against losslessness, because
the item rereads as stated.

`subject()` returns one variant per kind of thing, and scope is `image()`'s job alone:

| Variant | What it names |
| --- | --- |
| `Samples` | The image's samples: their format and scaling against the target, or their conversion |
| `Attribute(name)` | One of the eleven public `ImageSpec` fields, by its field name. A float image with no range going to XISF is `Attribute("bounds")`, never `Samples` |
| `Keyword(&Keyword)`, `Property(&Property)` | The item itself, held by the finding, removed items included |
| `Keywords`, `Properties` | A whole list: a metadata converter's `Reordered` finding, or the members of one namespace |
| `Setting(name)` | One of thirteen `WriteOptions` fields, by its field name: every public field but `conformance` and `limits`, which are never what a finding is about |
| `Document` | The document as a whole: its shape, its FITS layout, its size against a cap |

The twenty-four strings, eleven field names of `ImageSpec` and thirteen of `WriteOptions`, are
API. A respelled name breaks every caller that matches on it, and that caller still compiles, so
one test compares each string with a finding that carries it.

**`position()` is an index into `WritePlan::document()`, or it is `None`.** It is `Some` for a
finding whose subject is a keyword or property in that document, whatever its effect: the item's
index in the list `image()` selects. It is `None` for every other subject, and for every
`Converted` finding: with several converters attached, a removal came from an intermediate list
that no accessor exposes. `subject()` hands the item over. **The
order of `findings()` is normative**: it is the step order of § Errors → Write validation order.
Every step runs to its end, so the list is every finding and never just the first fault.

**Findings are linear in what was described, and a per-item finding allocates nothing.** The
reports are built from metadata a reader took from untrusted files, so the library design's
per-occurrence invariant binds them. Document-scope items are examined once, whatever the image
count. A converter adds at most two findings per item it touched. A finding holds its item
by reference count, or holds a `&'static str`. `Subject` borrows what the finding holds, which is
why `Subject` carries a lifetime. Only findings bounded in number per document or per image carry
formatted text in `detail()`.

**`Display` is for a person and is not an interface.** One line per finding, with
`NonConforming` worded `written, non-conforming`. Names are written through `escape_debug` and
cut at 64 characters, since they come from files and a tool prints them to a terminal. No
caller parses the text. § Conformance → Findings and their wording has the one wording a test
reads.

#### The encoding of each image

`WriteReport::images()` has one `ImageReport` per image, in document order, stating what the
write does where the target or a converter forces a choice.

| Accessor | Before the write | After `finish` |
| --- | --- | --- |
| `supplied_format()` | The variant `write_at` and `write_image` require: the caller's description | the same |
| `written_format()` | The type after any conversion, `WritePlan::document().images()[i].sample_format()`, on a report that outlives the plan | the same |
| `stored_format()` | The type on disk: `I16` for a `U16` image going to FITS, `U16` for a Table 11 `I16` image going to XISF | the same |
| `scaling()` | The `BSCALE`/`BZERO` pair that is written; `None` for XISF | the same |
| `unsigned_offset()` | Whether the flip is applied | the same |
| `compression()` | What the plan resolved for this image: shuffling dropped for one-byte samples, `level` the level in force (`None` for LZ4), `subblocks` as `Whole` or `Bytes(n)` and never `Auto` | `None` when the block was stored plain because nothing shrank |
| `stored_bytes()` | The data unit's or block's size; `None` for a compressed block | Always `Some` |

The written format differs from the supplied format only when a conversion applies, which the
`Converted`, `Subject::Samples` finding states whatever the formats, and differs
from the stored format exactly when `unsigned_offset()` holds. At a refused image the report states
what was described.

#### The guarantees

1. **Pure and deterministic.** `plan` reads no clock and no sample, touches no sink and
   returns no error. The same document, options and build give the same plan, provided the
   attached code is deterministic, as its contract requires.
2. **Verdict equals outcome.** A plan that is not refused builds a writer on any sink. A caller that
   supplies samples of the supplied format, count and order gets a complete file. There are three
   exits, and each is `Io`: the sink fails, an allocation is refused (§ Hardening → Allocation), or
   an internal check fails (§ Errors → A failed internal check). The two caller errors an opener
   checks stand apart (§ Errors → Where a write fault surfaces, and what it leaves behind). No
   sample value can refuse: a conversion's function is total, and the raw fallback changes stored
   bytes and never the outcome. A refused plan fails every opener, with the class of its first
   `Refused` finding, before a sink is touched or a file created.
3. **Complete.** Every difference between `WritePlan::document()` and a reread is a
   `NotWritten`, `Altered` or `Note` finding, and every difference between the caller's
   document and the plan's is a `Converted` one. An item the writer originates is a difference
   only when it states what the description does not (§ What lossless means, per category).
4. **The same list, and the same answers, afterwards.** `Writer::finish` returns the plan's
   findings in order, followed only by sample-dependent `Note`s. Its report therefore answers
   every predicate as the plan did, and a batch tool needs no second query.

The second guarantee is structural: the only constructors of a `Writer` take a plan, and no
module after `plan` holds a rule that can refuse (§ Detailed Implementation → Decisions the
implementer must not silently change). The criteria that grade it can only sample.

| The guarantees do not cover | Why, and what stands in its place |
| --- | --- |
| What the reader never surfaced | The guarantee is "nothing the writer was handed is lost silently". § Format support matrix lists what never reaches a `Header` |
| Whether a given reader admits the file | Output past `WriteOptions::limits` is a `Note`, `ReaderLimits`: a default cap is a policy about untrusted input, and the caller's data is the caller's. The note is the warning. Where a setting the caller named causes the excess, the finding refuses (§ Hardening → Output that exceeds a reader's limits) |
| Other readers | Every promise is about this crate's reader. A `NonConforming` item is lossless by that measure and may be refused elsewhere. `is_conforming()` exists for that case |
| Bytes | The contract is on what the output decodes to. Card layout, `CONTINUE` split points, XML attribute order and compressed bytes are not API (§ Operations → Versioning of written output) |
| The sink, and attached code that panics | § Errors → Where a write fault surfaces, and what it leaves behind |

#### The strict form

A sample the target cannot hold is `Refused`: sample loss is always an error. The one way to
write other samples is a converter the caller attached. Metadata loss is reported and the
write proceeds, since XISF properties not reaching FITS is the normal case. A caller that wants
"lossless or error" writes `options.plan(&document).require_lossless()?.create(&path)?`.

`require_lossless(self)` returns the plan when `is_lossless()` holds, the refused plan's own
class when the plan is refused, and otherwise `Error::Unsupported` naming the first finding
that breaks either half. It consumes the plan, so a caller that wants the report on failure
reads `plan.report()` first. It always fails when a sample converter applies to any image, since
the caller asked both for a conversion and for none. It is the one strict form. A check such as
"the metadata must survive this normalization" is the caller's to write: it tests
`metadata_lossless()` and makes its own early return.

### Metadata converters

The library carries metadata across formats verbatim and maps none of it. A metadata converter
is where a developer attaches the mapping the library declines to own: an XISF property to a
FITS keyword, a `bounds` for a float frame. It is a named closure, attached with
`WriteOptions::with_metadata_converter`. It edits the whole document with the same API that
builds a document.

| Decision | Basis |
| --- | --- |
| **A closure, not a trait** | The hook has one operation, so a trait would be one method and every implementation a struct holding what a closure captures |
| **`&mut Document`, not a per-image callback** | A document-scope edit happens once. A converter that works per image writes the loop |
| **`Fn`, `Send + Sync + 'static`** | The options are shared by reference across a batch and across threads, and own the closure behind `Arc`. A converter that needs state captures an atomic or an `Arc<Mutex<_>>`, and the cost is visible where it is paid |
| **A name is required** | Every change is reported under it, and `Debug` for the options lists the names. It is a label and not a key: two converters may share one, and both run |
| **`ConvertContext` has `target()` and nothing else** | That is all a converter needs to decide whether it applies, so one list of converters serves both targets. The struct is `#[non_exhaustive]` with private fields, and telling converters more means adding an accessor |
| **It never sees a sample or a sink** | Samples are a sample converter's (§ Sample converters and the sample observer) |
| **No failure channel** | A converter that cannot do its job leaves the document alone, and the ordinary rules give the verdict. A bounds supplier that found no range leaves `bounds` as `None`, and the float image is reported for exactly that. A `Result` would give `plan` an error path for a failure the report already expresses |
| **The library ships none** | Each one encodes a policy: which property means which keyword, what range a float frame "really" has. The `11_converters` example attaches three, small enough to read as the documentation of the hook |

**When they run.** They run inside `plan`, once per call, in attachment order, on the plan's private
copy of the document. That copy is why `plan` takes `&Document`. Each sees the document as the
previous one left it. They run before any rule, so what a converter produces is judged exactly as
caller input is. Every writer is built from a plan, so every write has run every converter exactly
once, and no second run exists that could disagree with the first. A converter that panics unwinds
through `plan` with nothing written, and the options value stays usable.

**A converter does not report what it did; the library looks.** A reporting API is complete
only if every mutation goes through it. A comparison cannot be bypassed. Before each converter
runs, the plan takes a snapshot of the document, one reference count per list. Afterwards it
compares the two document lists and the two lists of each image:

1. A list still on the snapshot's allocation is unchanged and is not read. The snapshot's own
   reference makes the first mutable access reallocate, so pointer equality is sound.
2. Otherwise the lists are compared as multisets of tuples. A tuple present more often before
   than after has that many surplus occurrences, taken to be its last ones in the list before,
   and each of them is one `Removed` finding. A tuple present more often after gets one `Added`
   finding per surplus occurrence in the same way. Each finding holds the item. An in-place
   rewrite of a keyword therefore shows as a removal and an addition.
3. If the tuples that remain are not in the same order, the list gets one `Reordered` finding,
   with `Subject::Keywords` or `Subject::Properties`.
4. Each of the eleven fields that differs is a `Replaced` finding with `Subject::Attribute`
   naming it. Floating-point fields compare by bit pattern.

**Block values.** A converter reads a block with `property.value().as_bytes()` and replaces it
with `Property::with_bytes` or `Property::block`. Two `Bytes` values are equal when
dimensions, byte order and contents are equal. Shared storage is compared by pointer first, so
an untouched block costs nothing. A converter has no reader and cannot fetch: the
caller fetches before planning (§ The API → The input model).

**What a converter may not do.** A converter can leave a different number of images, or an image
whose geometry, sample format, scaling or feed order differs from the image at the same index
before. Either way it has changed what the caller is about to supply samples for. The plan records
one `Refused` finding with `Cause::Converter`, `Subject::Document` and the converter's name, and
every opener returns `InvalidRequest`: the caller's own converter is the bug. The check is per index
and on those four facts. Swapping two images of equal shape therefore passes it, and shows as the
changes that turn one image's metadata into the other's.

### Sample converters and the sample observer

The writer stores the samples it is handed. Two hooks stand in front of it. A **sample
converter** is attached to the options, resolved once per image by `plan`, and applied to
every run on its way in. A **sample observer** is lent to one writer and is shown every run,
as supplied and as converted. Neither can change geometry, channel count or feed order. A run
passes, in order, station 3, the first tap, the conversion, the second tap, and then the pipeline of
§ Streaming and memory. Conversion is the only place a sample value changes.

#### Sample converters

A sample converter answers one question per image, inside `plan`: what, if anything, happens
to its samples. The answer is a `Conversion`, and the function inside it is what the writer runs.
**That function is element-wise**: one sample in, one sample out, applied by the writer to every
run as it streams. A caller's function is never handed a run, a position or state kept between
calls. That leaves out per-pixel calibration, dithering and a caller's own vectorized loop, and
it is what lets the plan promise that no cut of an image into runs changes the output.
Processing that depends on position or on earlier samples is outside this library, which
decodes and encodes image files. A caller does such processing by hand and supplies the result
(§ Deferred and out of scope).

| Decision | Basis |
| --- | --- |
| **A struct built from a named closure** | One operation, `prepare`, as for a metadata converter. The built-ins are constructors on the same type, so one rustdoc page lists every converter the crate ships |
| **Two steps: `prepare` in `plan` returns the function the writer runs** | The plan needs the output type before any sample exists. What is fixed per image (a `Normalizer`, a lookup table) is built once and owned by the plan. What the plan states and what runs are one object |
| **The run-time half is `Fn(I) -> O`, one sample at a time** | Element-wise by construction: the function cannot read a neighbour, see where a run ends or produce the wrong count, because the loop and both buffers are the writer's. The loop is monomorphized around the function and vectorizes when it allows |
| **`I` and `O` are type parameters of `map`** | The output format is `O`, so a declaration made up front cannot disagree with what the function produces |
| **`Fn`, `Send + Sync + 'static`, on both closures** | The options own `prepare` and the plan owns the function, and both are shared across threads. `FnMut` is excluded because a function with memory of earlier samples is not element-wise |
| **A list on `WriteOptions`, and the first answer decides** | Settings are file-wide, and a file can hold images of several types, so each converter is asked per image in attachment order. At most one conversion applies to an image |
| **Three answers, and no `Result`** | `unchanged` exists because the attachment is file-wide. `decline` exists because "this converter applies and cannot do it" must refuse the image and never degrade into writing it unconverted. `plan` never fails, so the refusal is a finding |
| **The name is a label, and `prepare` is the plan's** | Every finding the converter causes carries the name. `prepare` receives the image as the metadata converters left it, and the same `ConvertContext`. It sees no sample, opens nothing, is deterministic, and is called by `plan` alone, at most once per image per call |
| **A conversion states a type and a range, and nothing else** | Geometry, channel count and feed order are arguments of nothing on `Conversion`, so "dimensions unchanged" needs no check |

| Answer | Meaning | In the plan |
| --- | --- | --- |
| `Conversion::map::<I, O>(f)` | Every sample of this image is replaced by `f` of it. `I` is the image's sample format and `O` the written format | The image is converted (§ What the plan does with a conversion) |
| `Conversion::unchanged()` | This converter does not apply to this image | The next converter is asked. When none applies the image is written as described, with no finding |
| `Conversion::decline(reason)` | This converter applies to this image and cannot convert it | `Refused`, `Cause::Declined`, `Subject::Samples`, under the converter's name, with `reason` as the detail. No later converter is asked |
| `.with_bounds(range)` on a `map` | States the representable range of the converted image. It has no effect on the other two answers | Judged like any stated range. FITS has no home for one, so a converter that wants no `NotWritten` finding states it for an XISF target only |

| The function given to `map` | Consequence |
| --- | --- |
| Receives the sample as supplied: the stored value of the described type, before any `BSCALE` or `BZERO` | A converter that means physical values reads `image.scaling()` in `prepare` and applies the pair itself, as the built-ins do |
| Depends on that one sample and on what `prepare` captured, never on position, earlier samples or how often it has been called | No partition of an image into runs can change the output, and *Supply does not change bytes* is graded with a converter attached |
| Is total. A value it cannot represent is mapped to something it chooses: a saturated bound, NaN | An error channel would make every verdict provisional and break the second guarantee of § The losslessness query. A converter that must know whether it clipped counts in captured state, or the caller observes. Either way the decision is taken after `finish` |
| Is called exactly once per supplied sample, in no promised order | A closure that counts keeps an atomic, and its output may not read it |

`where_refused` narrows a converter to the images step 5.1 of § Errors → Write validation
order refuses with cause `TargetFormat`. For every other image it answers `unchanged` without
calling `prepare`. An image step 5.1 refuses as `Invalid` is among them: the caller's
contradiction stays a refusal with the class `InvalidRequest`, and no converter turns it into a
skip. It is the form for "store natively where the target can, convert where it cannot", and the
verdict is the plan's own, so no converter restates § Sample encoding.

**At a write call.** A run of the wrong variant, offset or length is `InvalidRequest` from
station 3, before the function or an observer has seen it. Attached code is outside the
no-panic contract. The writer poisons itself around every call into the function or an
observer, so a caller that catches an unwind gets `InvalidRequest` from every later call.

#### What the plan does with a conversion

Sample converters are step 3b of § Errors → Write validation order: after every metadata
converter, for each image in document order. A metadata converter can therefore supply what a
sample converter needs, and never sees a converted type. For an image answered `map::<I, O>`:

1. `I` must be the image's `sample_format()`. Otherwise the converter broke its contract:
   `Refused`, `Cause::Converter`, `Subject::Samples`, and every opener returns
   `InvalidRequest`. A converter for one type answers `unchanged` or `decline` for the rest.
2. The converted image is the described image with three facts replaced: its sample format is
   `O`, it states no FITS scaling, and its `bounds` is what the conversion stated, `None` when
   it stated none. Its keyword list is edited as **Keywords that describe the supplied
   samples**, below, states. A byte count past `u64` at the width of `O` is `Refused`,
   `TargetFormat`.
3. Two findings record it, under the converter's name: `Converted`, `Subject::Samples`,
   `Change::Replaced`, always, and `Converted`, `Subject::Attribute("bounds")`,
   `Change::Replaced`, when the two ranges differ. The findings of the keyword edit follow
   them, in list order.
4. Every later step judges the converted image by the rules it applies to any image: a signed
   result going to XISF is refused by § Sample encoding, an unsigned result going to FITS is
   stored under its Table 11 pair. No rule has a second form for converted images.

**The range is dropped unless the conversion states it.** If the range were kept by default, a
described `0:65535` would sit on samples a converter mapped into `0:1`. A reader would then
normalize the result to a black frame that looks like a decode. Dropping it is loud: the change is a
finding. A conversion states no `BSCALE`/`BZERO` pair either: nothing is applied to its output.

**Keywords that describe the supplied samples.** A document built from a FITS header carries
copies of `BITPIX`, `BSCALE`, `BZERO` and sometimes `BLANK`, which after a conversion describe
integers the output does not hold. Step 3b edits the converted image's own keyword list in the
plan's document, so that the list describes the samples the output holds. Each copy it removes
or replaces is `Converted`, `Subject::Keyword`, under the sample converter's name, and the
finding holds the copy as it was stated. A copy "agrees" as § Writing FITS → Writer-owned
keywords defines it, against the `BITPIX` and the pair § Sample encoding gives the converted
image.

| Copy in the image's list | Target | In the plan's document | Finding |
| --- | --- | --- | --- |
| `BLANK`, every copy | either | Removed, whatever the output type: it names a stored value of the supplied array, and the function may send that value anywhere | `Converted`, `Removed` |
| `BSCALE`, `BZERO`, every copy | XISF | Removed | `Converted`, `Removed` |
| `BITPIX` | XISF | Kept. It is text there and is carried (§ Writing XISF → Keywords) | none |
| `BITPIX`, `BSCALE`, `BZERO`: a copy that agrees | FITS | Kept, and judged at step 5.5 like any agreeing copy | none |
| The first copy of a name that disagrees, when no copy of the name agrees and the writer formats that card: `BITPIX` always, a scaling card when the converted image's pair differs from (1, 0) | FITS | Replaced where it stands by a keyword of the same name and comment whose value is the writer's rendering of the fact. The copy then agrees, and is the card | `Converted`, `Replaced` |
| Every other copy of the three that disagrees | FITS | Removed | `Converted`, `Removed` |

**The edit is unconditional, and it is the plan's document that holds it.** A removed copy is
absent from `WritePlan::document()` and a replaced one stands there with its value, so a reread
is compared with what was written and the third guarantee of § The losslessness query holds for
a converted image. A copy is judged once, against the converted image. Whether a rule would have
written it beside the image as described is not asked, so a copy that was stale before the
conversion is `Converted` too. Step 5.5 walks the edited list, and no rule there has a form for
converted images. A copy is never `NotWritten` or `Altered` for the conversion: those cards
state the very fact the caller asked to have changed, and counting them as losses would make
every converted FITS-sourced frame lose metadata. The edit covers those four names in the
image's own list, and no document keyword. `BUNIT`, `DATAMIN`, `DATAMAX` and the like travel
verbatim and are a metadata converter's to correct.

#### Built-in converters

Three converters ship, each an ordinary `SampleConverter`. An image **denotes unsigned integers**
when it is `U8`, `U16`, `U32` or `U64` with no scaling or (1, 0), or `I16`, `I32` or `I64` with
exactly its Table 11 pair. Such an image's range is `0`, `2ⁿ − 1`, built by
`SampleRange::unsigned_default`. The **physical value** of a sample is what step 1 of [the library
design](2026-08-18-astroframe-library.md)'s § Normalization computes from it and the image's
`scaling()`. That section is its only definition; no arithmetic is restated here.

| | `normalize()` | `physical_f32()`, `physical_f64()` |
| --- | --- | --- |
| Writes | The crate's normalized `f32`, the output of layer 2 | Each sample's physical value as a float: integer-to-float widening, with the FITS scaling applied so that the result needs none |
| Applies to | Every image, in all nine sample formats, except the one below | Every image except the one below, and except one already of the named type with no scaling or (1, 0), which is `unchanged` |
| Leaves alone | `U16`, `U32` or `U64` beside a scaling other than (1, 0): `unchanged`. § Sample encoding refuses that image as the caller's contradiction, and step 5.1 reports it | The same |
| Function | `Normalizer::new(image.scaling(), range)`, built once in `prepare` and given to `Conversion::map` as `move \|v\| normalizer.normalize(v)`, the call `normalize_into` loops over | Step 1, then for `physical_f32` one cast to `f32`, rounding to nearest even. No clamp follows: NaN stays NaN and an infinity stays one |
| Range used | The stated `bounds`; with none stated, `0`, `2ⁿ − 1` when the image denotes unsigned integers | None |
| Written image | `F32`, no scaling. `bounds` is `0:1` for an XISF target and unstated for a FITS target | The named type, no scaling. `bounds` is the stated range. With no range stated, an integer source and an XISF target, `bounds` is the physical values of that integer type's least and greatest values, in order, when `SampleRange::new` accepts the pair: `0`, `2ⁿ − 1` for an image that denotes unsigned integers. Otherwise (a float source, a FITS target, or a pair `SampleRange::new` rejects) none, and the image is judged like any float image that states no range |
| Declines | An image with no range in force, including one whose source declared a range the reader could not use, when none has been stated since | Nothing |

**Under `normalize` the file holds what the reader would have produced.** For an image
described from a header, the written samples are, bit for bit, the `f32`s
`Reader::read_image_into` writes at that position, under `set_bounds` when the description
states a range the header did not. The scaling, the range and the primitive are the reader's,
so the equality holds by construction. The refusals follow by construction too: `normalize`
declines exactly when that header's `bounds()` is `Unavailable` and no range has been stated
since. It knows this from the private record `ImageSpec` keeps of an unusable source range.

| Supplied, with no scaling, (1, 0), or a signed type's Table 11 pair | `physical_f64` | `physical_f32` |
| --- | --- | --- |
| `U8`, `U16`, `I16` | exact | exact |
| `U32`, `I32` | exact | rounds above 2^24 |
| `U64`, `I64` | rounds above 2^53; for `I64` under its Table 11 pair the addition of step 1 rounds as well | rounds above 2^24 |
| `F32` | exact | not applied |
| `F64` | not applied | rounds to 24 bits; a magnitude past `f32::MAX` becomes an infinity |
| `U8`, a signed type or a float, any other scaling | step 1's two roundings | those, then the cast |

Whether a physical-value conversion is exact follows from the types, and the `Converted`
finding's detail says which. Exact or not, the image is reported as converted. `BSCALE = 0` is
not refused: the pair states one physical value for every sample, as the reader reports, and
no range. A widened integer image going to XISF declares the range its integers spanned. That
range follows from the type and the pair, so the plan still needs no pixel. Without the
declared range, `Strict` would refuse for want of `bounds` every signed or scaled image
`where_refused` selects (§11.5.1). For an 8- or 16-bit image that denotes unsigned integers, a
reader that normalizes the written image then produces the bits it produces for the source.
`physical_f32().where_refused()` and
`physical_f64().where_refused()` are the converter tool's `--lossy`. Step 1 is the function
`Normalizer::normalize` calls (§ Detailed Implementation → Module layout). A larger built-in
set is deferred.

#### The sample observer

An observer is the caller's own value, for metrics that would otherwise need a second pass:
extent, a histogram, a count of NaN or saturated pixels, a digest of what was written.

| Decision | Basis |
| --- | --- |
| **A trait with two provided methods** | State is the whole point of an observer, so the methods take `&mut self` and a caller overrides the tap it wants. It is the one public trait on the write surface |
| **Lent to one writer, and unknown to the options and the plan** | An accumulator on `WriteOptions` would need a lock and would mix the files of a batch. The plan is complete before any observer exists, so an observer cannot add a finding or move a predicate: "an observer never affects losslessness" is a property of the types |
| **`Writer<W, O = NoObserver>`, and the caller passes `&mut observer`** | The results come back because they never left. `&mut T` implements `SampleObserver` wherever `T` does, so the caller lends its value for the life of the writer. The caller reads the value once `finish` has consumed the writer, or once a poisoned writer is dropped. It is the rule a caller follows to keep its sink |
| **Both taps are always called** | With no conversion on an image, `after_conversion` is shown the supplied run again, so an observer of what is written is correct whether or not a converter applies |
| **`SampleRun` mirrors `Chunk`** | `image()`, `channel()`, `range()`, `samples()`. A run shown to an observer never crosses a channel boundary, so a routine written for a reader's chunks ports directly |
| **No return value** | `SampleSlice` is a shared borrow, so an observer cannot change a sample. It also cannot stop, fail or delay a write. A caller that wants to abandon a write stops calling `write_at` |

| The contract | In detail |
| --- | --- |
| Every sample accepted after the observer was attached is shown exactly once at each tap, in the order supplied | For any one sample `before_conversion` precedes `after_conversion`. The extent of a run is the writer's choice, as chunk extent is the reader's |
| `after_conversion` shows what a reread reports | Samples of the written format, before the flip |
| A rejected run is not shown, and shown is not written | Station 3 runs first. After an `Io` error the observer holds results for samples no file contains |
| `with_observer` exists on the unobserved writer only | It cannot fail and takes effect from the next accepted run, as its doc comment says, so an observer of a whole file is attached before the first sample. `finish` drops an owned observer, which suits one that publishes elsewhere. A caller that wants results passes `&mut` |
| With none attached there is no cost | `Writer<W>` is monomorphized over `NoObserver`'s empty methods, and the bytes written are the same with any observer or none. `residency` does not ask about one. `WriteOptions::write` and `write_file` build an unobserved writer |

Normalized frames, measured as they are written, with the results read after `finish`:

```rust
struct Extent { min: f64, max: f64 }
impl SampleObserver for Extent {
    fn after_conversion(&mut self, run: SampleRun<'_>) {       // what the file holds
        for value in run.samples().iter_f64().filter(|v| !v.is_nan()) {
            (self.min, self.max) = (self.min.min(value), self.max.max(value));
        }
    }
}
let options = WriteOptions::new(Format::Xisf).with_sample_converter(SampleConverter::normalize());
let mut extent = Extent { min: f64::INFINITY, max: f64::NEG_INFINITY };
let mut writer = options.plan(&document).create(&dst)?.with_observer(&mut extent);
while let Some(chunk) = chunks.next_chunk()? {
    writer.write_at(chunk.range().start, chunk.samples())?;    // the source's own samples
}
let (_file, _report) = writer.finish()?;                       // `extent` was lent, and is
println!("{} to {}", extent.min, extent.max);                  // the caller's again
```

A caller's own converter. The function receives stored values, so a converter that means to
cover a FITS source's `I16` beside its Table 11 pair adds an arm for it:

```rust
let high_byte = SampleConverter::new("high-byte", |image, _context| match image.sample_format() {
    SampleFormat::U8 => Conversion::unchanged(),
    SampleFormat::U16 => Conversion::map(|v: u16| (v >> 8) as u8),
    other => Conversion::decline(format!("{other:?} samples have no high byte to keep")),
});
```

### Options

A write is told what the image is (`ImageSpec`, `Document`), what must hold of the output whatever
it carries (`conformance`, `limits`), and which of several valid on-disk shapes to produce. This
section owns the third, the on-disk shape: the rule that admits a shape, every option it admits,
what it declines, and what the options cost in tests. `WriteOptions` stays flat.

#### The admission rule

An option exists when all three hold:

- **(a) It changes bytes that a consumer downstream of the file could require**: a decoder
  that reads one form, an archive that demands an integrity record or a size, a tool that maps
  blocks into memory, software written to an earlier edition of a standard.
- **(b) The crate's own reader reads back every value of it**, in a build with the writer's
  features and under `Limits::default()`. A value that reads only under raised limits is not
  a value of the option.
- **(c) It has a default**, so a caller who states nothing gets one defined file.

Nothing is written that this crate cannot read back, so (b) also bounds each option's range.

**Where an option lives.** A fact the reader reports per image is stated per image, on `ImageSpec`,
so a round trip keeps it. Pixel storage and FITS scaling are such facts. A fact the reader does not
report (codec, level, split, digest algorithm, byte order, location, alignment, HDU layout, string
padding) is a setting of the file, on `WriteOptions`. A copy stores its images as the options say
and never as the source did, with no finding: nothing a `Header` reported is lost. Every value below
is a shape its specification permits, so none is gated by `conformance`. `conformance` governs what
a caller's metadata may say, never structure the writer owns.

#### The options

`format` is required by `new`. "Bytes" names the section that specifies what a value writes.

| Field | Default | Other values | A consumer can require it because | Read back | Bytes |
| --- | --- | --- | --- | --- | --- |
| `conformance` | `Strict` | `Lenient` | A validator requires conforming output; a copy requires everything its source held | The reader reads everything either value writes | § Conformance |
| `compression`: `codec` | `None`, plain blocks | `Zlib`, `Lz4`, `Zstd` | A decoder has one codec; an archive has a size budget | All three decode. `Zstd` is written under the `libzstd` feature only | § Writing XISF → Compression |
| `compression`: `shuffle` | `false` | `true` | The same size budget, on samples wider than one byte | Unshuffled by the reader | the same |
| `compression`: `level` | `None`: level 1 for zlib and zstd | zlib 1 to 9, zstd 1 to 19; LZ4 has none | A size budget or a transfer deadline: the top level stores 10 to 13 percent less than level 1 on unshuffled 16-bit data | The reader dispatches on the codec name and never on a level; every admitted zstd level declares a window within the default `zstd_window_bytes` | the same |
| `compression`: `subblocks` | `Auto`: a shuffled block whole, an unshuffled one split at 4 MiB, at 8 MiB when the block is past 16 GiB | `Whole`, `Bytes(n)` for `n` from 1 to 2^30 | A decoder that predates Revision 2 (§2.1) needs a block with no uncompressed subblock; a reader that must not hold an image needs an unshuffled block split; a parallel decoder needs subblocks to exist | Any split, up to `subblock_count` | the same |
| `checksum` | `None` | `Sha1`, `Sha256`, `Sha512`, `Sha3_256`, `Sha3_512` | A signed unit and many archives require a digest on every block (§9.5, §10.5) | All five are verified, under the `checksum` feature | § Writing XISF → Checksums |
| `byte_order` | `Little` | `Big` | A big-endian host, or a tool that maps a block and reads it unswapped | Both orders decode. Pixel blocks only | § Writing XISF → Image attributes |
| `location` | `Attachment` | `EmbeddedBase64`, `EmbeddedBase16` | A consumer receives the header alone: a database field, a message body. `EmbeddedBase16` is for one whose decoder implements the hexadecimal encoding alone | Both encodings decode | § Writing XISF → Embedded blocks |
| `block_alignment` | 0, contiguous | 1 to 65,535 | A reader maps an uncompressed block as typed samples, or does direct I/O on sector multiples (§9.2) | An attachment is taken from wherever the header says | § Writing XISF → File layout |
| `max_inline_block_bytes` | 0, none inline | 1 to 65,535 | A tool that reads the header and nothing else needs the small arrays of an astrometric solution in it | Attached, embedded and inline property blocks are fetched alike | § Writing XISF → Properties |
| `creator_application` | `None`: `astroframe <version>` | Any non-empty text | An ingest rule names the producing application | Reported as a `Metadata` property | § Writing XISF → The `Metadata` element |
| `creator_os` | `None`: not written | Any non-empty text | An ingest rule asks for the set §11.4.2 recommends | the same | the same |
| `creation_time` | `None`: the clock, read once by the opener | Any representable time | A build that must reproduce a file byte for byte | the same | the same |
| `fits_layout` | `Derived` | `PrimaryImage`, `Extensions` | Software that reads only the primary HDU needs the image there; a multi-extension pipeline needs a data-less primary even for one image | The reader steps over a data-less primary and reports its cards behind each extension's | § Writing FITS → HDU layout |
| `fits_string_padding` | `Eight` | `Natural` | Editions of the standard before 4.0 required eight characters, and a file is read by software of every age; matching another writer's cards needs the natural form | Trailing blanks are insignificant (§4.2.1.1) and stripped: one tuple either way | § Writing FITS → Card rendering |
| `fits_checksum` | `false` | `true` | Archives require valid checksum cards on what they ingest (§4.4.2.7) | Both cards are reported as string keywords and neither is verified | § Writing FITS → `CHECKSUM` and `DATASUM` |
| `ImageSpec::pixel_storage` | `None`, planar | `Planar`, `Normal` | A consumer reads interleaved pixels | `Header::pixel_storage()` | § Writing XISF → Image attributes |
| `ImageSpec::with_fits_scaling` | none stated | Any finite pair beside `U8`, signed integers and floats; `U16`, `U32` and `U64` state none, and the library writes their Table 11 pair | A consumer expects scaled integers | `Header::scaling()` | § Sample encoding |
| `limits` | `Limits::default()` | Any | Not a shape: the reading side the plan compares the output with | | § Hardening → Output that exceeds a reader's limits |

| Decision | Reason |
| --- | --- |
| Settings are file-wide | The reader reports none of them per image, so a copy has no per-image value to carry. One options value serves a batch, and the generated `Metadata` properties stay true of every block. Per-image block settings are deferred (§ Deferred and out of scope) |
| `Auto` leaves a shuffled block whole | The choice is between decoder reach and memory, and the default takes reach (§ Writing XISF → Compression has the reason and the two cases it does not cover). The price is in § Streaming and memory, and `Bytes(n)` buys the memory back |
| Both level defaults are 1 | On shuffled data the spread across levels is at most 1.6 percent of stored size for 10 to 400 times the encoder time, and zlib level 1 stores less than levels 6 and 9 (§ Dependencies → Measurement record). The documentation of `with_level` carries the figures |
| `XISF:CompressionLevel` is derived and is not a field | The level is the option, and the property is how a file states it. The property is written whenever a level is in force, the default one included. One level is in force for every compressed block of a unit, so §11.4.2's case of varying parameters cannot arise. The property is therefore written even when the unit holds a codec and its `+sh` form |
| The inline threshold defaults to 0, although 2,010 of the corpus's 2,052 property blocks are inline, at a median of 16 bytes | No default may refuse a write, and any threshold above zero can. Inline text counts against `limits.xml_header_bytes`, so enough blocks under the threshold refuse the plan (step 5.4). An attached block's location, by contrast, is a few dozen bytes of header whatever its length. A reread is equal either way, since the reader reports no location. The price is that a default copy moves those blocks out of the header. The consumer the option serves, one that reads the header alone, is served by a stated threshold |
| `creator_os` is stated and never detected | A source's `XISF:CreatorOS` describes the machine that wrote the source and is writer-owned, so without a field no caller could state the property. The documentation lists the four spellings of Table 10. Which one fits the machine is the caller's statement |

#### Declined

| Candidate | Fails | Reason |
| --- | --- | --- |
| Detecting the operating system for `XISF:CreatorOS` | (c) | It would be the one setting whose bytes depend on the build target: two writes of one document with a stated `creation_time` would differ between machines |
| A switch that suppresses `XISF:CompressionLevel` | (a) | No consumer can require its absence |
| A `value` attribute for a `String` property | (a) | §11.1.6 forbids it, and the reader reports the same text for either carrier without saying which, so `Lenient` has nothing "as given" to write. A source that used the attribute is written as character data, with no finding |
| `lz4hc` | a dependency decision | The reader reads it. The label on the block is all an encoder would buy (§ Dependencies) |
| zstd levels 20 to 22 | (b) | Windows of 32 to 128 MiB against the reader's 8 MiB default, on any subblock above 8 MiB |
| zstd levels below 1 | (a) | §11.4.2 has no place for them on its scale. The field is an `i32`, so admitting them changes no type |
| zlib level 0 | (a) | It stores: every subblock takes the raw fallback. `compression: None` asks for that directly |
| A zstd window parameter; a zlib strategy or window size | (a) | Every decoder of the codec reads every setting of them |
| A shuffle item size other than the sample width | (a) | It is the only size at which the planes are planes of equal significance |
| Merging subblocks that do not shrink | | A merged subblock can grow to the whole block: `Whole`'s memory without its simplicity |
| A degenerate third axis for a one-channel FITS image | (a) | The reader reads both spellings as one channel, and honouring a `NAXIS` copy would derive structure from keyword text |
| `INHERIT = T` originated by the writer, or carried under `Strict` | (a) | Reserved by §4.4.2.6 for the convention of Appendix K, which is outside the standard, so no consumer of conforming output can require it. A caller's copy is carried under `Lenient` alone (§ Writing FITS → HDU layout) |
| Blank records reserved before `END` | (a) | They help a tool that inserts cards in place. No reader requires them |
| A timestamp comment on `CHECKSUM` and `DATASUM` | (a) | A recommendation, and a clock read that makes two writes of one document differ |
| Attributes written at their default; indented XML; an initial XML comment | (a) | The specification defines the default and makes the white space and the comment insignificant (§9.5) |
| `Reference` and `uid` for shared keywords | (a) | It changes size only, and the reader flattens it |
| `XISF:OutputHints` | (a) | Implementation-defined text that §11.4.2 forbids a decoder to rely on |
| Tile-compressed FITS, distributed XISF, `Thumbnail`, `ICCProfile` | (b) | The reader does not read them |
| Explicit `BSCALE = 1`, `BZERO = 0` cards | | Not a setting: they are written when the caller's keyword list carries them |

#### A setting the target cannot carry out

**A setting of the other format at any value but its default refuses the plan**: `Refused`,
`Invalid`, `Subject::Setting`. Under a FITS target that is `compression`, `checksum`,
`byte_order`, `location`, `block_alignment` and `max_inline_block_bytes`; under an XISF
target, `fits_layout`, `fits_string_padding` and `fits_checksum`. There is no per-setting
judgement: nothing is written without what was asked for, and an options value names one
target. The three `creat*` fields are statements, and a FITS target ignores them without a
finding. Every other refusal a setting can cause is a row of steps 2b, 2c and 5.4 of § Errors →
Write validation order: a feature this build lacks, a value outside its range, and a stated
size or location that takes the output past a reader limit when the excess is the setting's
doing and not the data's. Each `detail` names the field and the values it admits:
"`Compression::level` 20 is outside 1 to 19 for `Codec::Zstd`".

#### The test matrix

The full product of the XISF axes is above 10^7 units, so a rule decides which axes meet. The
writer is a chain of stages, each handing bytes to the next:

```
 runs → convert → interleave → byte order, flip → shuffle → split → compress → digest → place
                                                                                          │
 describe → plan (verdicts, findings) → render header ◄───────── sizes, positions, digest ┘
```

An option is read by one stage. A **shape axis** changes what a later stage, or the reader's
choice of route, consumes: an item width, a count or length of pieces, which element carries
an attribute, when the header is written. A **content axis** changes only bytes that every later
stage treats as opaque, and cannot interact with those stages.

1. Shape axes are crossed with every axis whose stage or reader route depends on that shape.
2. Content axes are swept: each value once, on a small fixed set of shapes, all else default.
3. The independence a sweep assumes is tested: *A swept option changes only what it owns*.
4. Reductions are made in image size and never in a crossed set: removing a combination from
   a crossed set is how the untested combination comes to exist.
5. The write fuzz targets draw every option from their input, to reach what the sets do not.

| Axis | Values | Kind | Treatment |
| --- | --- | --- | --- |
| Sample format; channels; pixel storage | 6 for XISF, 9 for FITS; 1, 3, 4; 2 | shape: item width and order | core product |
| Byte order | 2 | shape: which bytes a shuffle plane holds | core product |
| Codec and shuffle | 7 spellings with "none"; 5 without `libzstd` | shape: container, attributes, reader route | core product |
| Checksum | none and 5 algorithms | shape: reader route, attribute placement | core product |
| Location | 3 | shape: which element carries the block attributes | core product |
| Subblocks | `Auto`, `Whole`, 5 sizes | shape: piece count and lengths | crossed with spelling, checksum presence, location class, sink |
| Block alignment | 6 | shape: positions | crossed with header layout mode and image count |
| Inline threshold | 3 | shape: header content | crossed with block length, location, compression presence |
| Sink | 2 | shape: when the header is written | crossed with header layout mode and supply |
| Supply | whole, planar runs, interleaved runs | none: the same bytes by another road | *Supply does not change bytes* |
| Level | 9 for zlib, 19 for zstd | content | swept |
| `creator_os`, `creator_application`, `creation_time` | stated or not | content | one test each |
| FITS layout; FITS checksum | 3; 2 | shape: HDU sequence; two cards and sink behaviour | FITS product; checksum also crossed with sample format |
| FITS string padding | 2 | content of one card | crossed with the card boundary sweep |
| Conformance | 2 | acts in the plan, on metadata only | crossed with each rule it governs and with target; never with a block axis |

| Set, in `tests/write_matrix.rs` | Members | Units |
| --- | --- | --- |
| **Core product**, on a 5 × 3 image, seekable sink, supplied whole | 7 spellings × 6 checksums × 2 byte orders × 2 storages × 3 locations × 6 formats × 3 channel counts | 9,072 under `libzstd`; 6,480 in the default lane |
| Subblocks, on images of a few hundred bytes | 7 values × 6 compressed spellings × 2 (no digest, SHA-1) × 2 (attached, Base64) × 2 sinks × 2 formats | 672; 448 in the default lane |
| Alignment | 6 values × 3 header layout modes × 2 image counts | 36 |
| Inline threshold | 3 values × 5 block lengths × 3 locations × 2 (compressed or not) | 90 |
| Level sweep | each level × 2 shapes | 18 for zlib; 38 for zstd, `libzstd` lane |
| Sink and supply | 2 sinks × 3 supplies × the residency rows of § Streaming and memory | as that section lists |
| FITS product, on a 5 × 3 image | 3 layouts × 3 image counts × 3 (no document keywords, ordinary ones, structural copies) × 2 checksum × 2 sinks × 2 supplies | 216 |
| FITS formats; FITS cards | 9 formats × 2 checksum × 2 sinks; 2 paddings × the boundary sweep | 36; twice that sweep |

The sets total between 10,000 and 11,000 units under `libzstd` and about 7,400 in the default lane.
Each unit is a few hundred bytes of image, and each is reread. A stated subblock size is what puts
the splitter within reach of such fixtures: under `Subblocks::Bytes(7)` a 12 × 11 `Float32` image
has 76 subblocks, a short last one and boundaries inside samples. A structural rule keeps the
classification true as code moves: `plan` destructures `WriteOptions` once into one parameter value
per stage, and no stage function takes the options whole.

### Streaming and memory

**One pipeline, three ways in.** The stages are those of § Options → The test matrix.
Only the first stage has more than one form. FITS and plain XISF skip from byte order to placement.

| Entry | When | What happens |
| --- | --- | --- |
| Direct | Runs arrive in stored order | Each run is converted to stored bytes (byte order, the flip) through the run buffer |
| From a whole image | A transform spans the block (shuffling, §10.6.3; planar to `Normal`) and the image is supplied whole | The transform strides the caller's planar buffer |
| Accumulate first | The same transform, when samples arrive in runs or a sample converter applies | The writer fills an image-sized buffer, then strides it |

`write_image` is `write_at(0, ..)` when no transform spans the block. There is no second
encoder, compressor or placement path. So whole and incremental supply produce byte-identical
files for one plan (*Supply does not change bytes*), and each sample is converted once.

#### Runs

`write_at(offset, samples)` accepts a run: consecutive samples in channel-planar order, at an
offset in channel-planar coordinates (the coordinates of `Chunk::range()`). The image's `FeedOrder`
fixes which run is next and where a run may end.

| `FeedOrder` | The sequence of samples | A run may |
| --- | --- | --- |
| `Planar` | Planar offset 0, 1, 2, … to the end | Be any length up to `remaining()`, crossing from one channel into the next |
| `RowInterleaved` | Row 0 of channel 0, row 0 of channel 1, …, then row 1 of channel 0 | Be any length up to the end of the current row of the current channel |

`offset` must be the next sample of that sequence. Any other offset is `InvalidRequest`, and the
error names the offset expected. A run longer than its row of the table allows is `InvalidRequest`
as well. These are the two orders a source produces without buffering, and each has a target it
streams into. Accepting runs at any offset would have the writer hold each image whole while it is
written, which is the residency class `Image`.

#### What the writer holds

`WritePlan::residency(sink, supply)` is the write-side counterpart of `Header::granularity()`.
Before an opener is chosen, it says how much the writer holds on that kind of sink when samples
arrive that way. A document has one class, decided by what is held: `Unit` when any stored block is
held to `finish`, else `Image` when an image-sized buffer is held while its image is written,
else `Streaming`. `bytes` bounds what the writer allocates. It counts neither the caller's
sample buffers nor the description (property block bytes included); both are the caller's.

`H` is the header text and metadata. It includes the encoding of every inline and embedded block,
and, in a unit that is not held, the largest attached property block while the opener stores that
block. `R` is the run buffer and `K` the conversion scratch, 256 KiB each. `S` is one image in
stored order and `n` a subblock's size. `B(n)` is the output buffer the writer hands an encoder for
`n` bytes of input. It is one fallible allocation, reused for every subblock and sized by the
codec's own bound: `n` for zlib (an encoder that fills it has not shrunk the subblock), about
`n + n/256` for zstd, and `1.1 n + 20` for LZ4. No encoder allocates its own output. `E` is
what the encoder allocates beyond that, for the codec and level in force. A row with `n + B(n)`
has no `R`: runs are converted straight into the subblock buffer. **`bytes` is computed before a
sample exists, so it takes every held block at its uncompressed size**: `ΣS` sums the images and, in
a held unit under a codec, the attached property blocks, whose stored forms the opener builds and
the unit keeps to `finish`. In such a unit `n` is the largest subblock of either kind, a property
block's included. Without a codec a held property block is the description's own bytes and is not
counted. A run holds less by whatever its data shrank.

| Output | `Seekable`, `Supply::Whole` | `Seekable`, `Supply::Runs` | `Sequential` |
| --- | --- | --- | --- |
| FITS | `Streaming`: `H + R` | the same | the same |
| FITS, `fits_checksum` | `Streaming`: `H + R` | the same | `Image`: `H + R` and the largest data unit |
| XISF, plain blocks, `Attachment` | `Streaming`: `H + R` | the same | the same |
| XISF, checksum only | `Streaming`: `H + R` | the same | `Unit`: `H + R + ΣS` |
| XISF, shuffled, `Auto` or `Whole` | `Image`: `H + S + B(S) + E` | the same | `Unit`: `H + ΣS + B(S) + E` |
| XISF, shuffled, `Bytes(n)` | `Streaming`: `H + n + B(n) + E` | `Image`: `H + S + n + B(n) + E` | `Unit`: `H + ΣS + n + B(n) + E`, plus `S` under `Supply::Runs` |
| XISF, unshuffled, `Auto` or `Bytes(n)` | `Streaming`: `H + n + B(n) + E` | the same | `Unit`: `H + ΣS + n + B(n) + E` |
| XISF, unshuffled, `Whole` | `Image`: `H + S + B(S) + E` | the same | `Unit`: `H + ΣS + B(S) + E` |
| XISF, embedded | `Unit`: as `Sequential`, with every block also in `H` as text, about `1.34 S` in Base64 and `2 S` in Base16 | the same | the same |

| Cause | Adds | Class |
| --- | --- | --- |
| `Normal` storage fed `Planar`, or a planar target (FITS included) fed `RowInterleaved`, under `Supply::Runs` | `S`, released when the image completes | at least `Image` |
| `Normal` storage fed `RowInterleaved` | one row of every channel | unchanged |
| A sample converter applies to any image | `K`, once per writer. `S` is that of the converted image. A converted image under a transform that spans its block is accumulated under either supply, so `Supply::Whole` costs what `Supply::Runs` costs | as the `Runs` column |

**The rows for an unsplit block follow from how the encoders are called.** Every encoder is called slice to slice.
A block compressed in one call therefore exists whole beside an output buffer sized for the worst
case, whatever the data shrinks to. The first shuffled row is the commonest XISF configuration.
Under it, a 49 MB frame makes the writer hold about twice that. *An unsplit shuffled block's
residency is measured* grades the figure. A caller who needs bounded memory states `Bytes(n)`,
supplies the image whole to a seekable sink, and accepts subblocks that only a Revision 2 decoder
reads.

**`E` is a table by codec and level, defined without reference to this writer**: each entry is the
peak of one bare encoder call into a supplied output buffer, under the counting allocator, with the
input and that buffer excluded. The call runs on a subblock no smaller than the level's window, so
that the entry is the encoder's ceiling. *Peak write memory meets the stated target* asserts the
table against that call for each admitted level, so an extra buffer in the writer cannot hide
inside `E`. No release is tagged with an entry that criterion has not graded; § Local corpus
validation records the graded table. A release that changes a `bytes` figure breaks nothing,
because the figure is no part of § Operations → Versioning of written output.

**A held block is a list of segments, never one growing buffer.** Its final size is unknown when its
first piece arrives. One `Vec` grown to hold it would own two allocations at every growth, which
would make the `Unit` rows false. Each stored subblock, or each run buffer's worth of a plain block,
is copied into an allocation of exactly its length. An unsplit block's input is released before its
stored form is copied. When that input was accumulated from runs, the accumulated image is released
as soon as the shuffled block exists and before the output buffer is allocated, and an unsplit
block's output buffer is released when its image completes; this is what makes the `Runs` column
equal the `Whole` column on those rows. An accumulated image is one fallible allocation of its known
size. None of these buffers is capped. The reader caps allocations because a file states sizes its
caller could not inspect first; here every size is the caller's and is reported first (§ Hardening →
Allocation).

The two reports compose: a streamed copy's peak above the two headers is what
`Header::granularity()` says the reader holds plus what `residency` says the writer holds.

| Conversion, to a seekable sink unless stated | Reader | Writer | Held above the headers |
| --- | --- | --- | --- |
| FITS to FITS, or to plain XISF; planar or one-channel plain XISF to FITS | `Rows` | `Streaming` | one row and `R` |
| FITS to shuffled XISF under `Auto` | `Rows` | `Image` | one row and `S + B(S) + E` |
| Plain XISF in `Normal` storage with several channels, to FITS | `Rows` | `Image` | one row of every channel and `S + R` |
| Shuffled XISF to FITS | `WholeImage` | `Streaming` | the reader's stored and decoded block, and `R` |
| Any to compressed XISF on a pipe | as the source | `Unit` | the reader's, and the `Sequential` column |

### Sinks: `Write` versus `Write + Seek`

`plan.sequential(sink)` takes any `std::io::Write`, forward-only. `plan.seekable(sink)` takes
`Write + Seek`, and `plan.create(path)` is `seekable` over `File::create(path)`. The seek buys
two things and no others. An XISF header is patched into its reservation, so that compressed or
checksummed blocks stream. FITS checksum cards are patched after the data they sum.

| Output | `sequential` | `seekable` |
| --- | --- | --- |
| FITS | Each header is written when its image's first samples arrive; the first header, and a data-less primary, are written at open. Samples follow, and the fill to 2,880 bytes is written when the image completes | The same. No seek happens |
| FITS, `fits_checksum` | Each data unit is held while it is summed; the complete header and then the data are written when the image completes | The header goes out with both cards blank, samples stream and are summed, and the two cards are patched when the image completes |
| XISF, plain blocks, `Attachment` | The header is final at open, positions resolved by the fixed point (§ Writing XISF → File layout). Attached property blocks follow it, then pixel blocks stream | The same. No seek happens |
| XISF, any block compressed or checksummed, `Attachment` | The unit is held: header, then blocks, are written at `finish` | The header reservation is written at open, blocks stream, and `finish` seeks back to write the header |
| XISF, `EmbeddedBase64` or `EmbeddedBase16` | The header carries the pixels: held, and written at `finish` | The same |

`finish` writes nothing for FITS under any setting. The opener writes a streamed unit's
attached property blocks. One rule covers each sequential case. A checksum without
compression, or a whole image handed to a summed FITS write, could stream after a hashing
pass, and neither is special-cased. A seekable sink is the answer for both.

**Openers check the plan first.** A refused plan fails with the class of its first `Refused`
finding. It fails before the sink is touched and before `create` opens anything, so a refused write
leaves no empty file. After the check, each opener may return `Io`: an opener writes the reservation
or the first header and stores a streamed unit's attached property blocks, which allocates, and a
zstd plan creates its compression context there.

**`seekable` verifies the seek that matters.** A file opened in append mode accepts a seek
and then writes at the end. After every patch the writer compares `stream_position()` with
where it must be. On a difference it returns `Io`, as a sink fault and not an internal check
(§ Errors → Where a write fault surfaces, and what it leaves behind).

**One sink parameter, and the mode is private.** `sequential` and `seekable` both return
`Writer<W>`, which is `Writer<W, NoObserver>`; only `with_observer` names the second parameter.
`seekable` stores `<W as Seek>::seek` as a function pointer beside the sink. So there is no sealed
sink trait and no wrapper, `finish` returns `W` itself, and `Writer::is_seekable()` answers what
generic code could not otherwise ask. Every position the writer states or seeks to is relative
to where the sink stood when the opener ran, just as a source begins where its `Reader` is built.

**The writer buffers its own writes.** The run buffer, a header and a stored subblock are each
one `write_all`. So a `File` needs no `BufWriter`, and `create` adds none. `Ok` from `write_at`
therefore means the run was accepted. A sink failure for that run surfaces from a later call: at
the latest, the call that completes the image, or `finish` for a held unit.

**The writer never retries, truncates or rolls back.** After an error the sink holds an unspecified
prefix. `create` truncates an existing file and applies no temporary-file policy; the converter tool
shows the rename pattern. `seekable` truncates nothing. Bytes a sink already holds past the end of
the unit are the caller's, and a FITS file with such a tail is not a FITS file (§3.1). A caller that
wants its sink back passes `&mut`.

### Connecting a reader and a writer

Nothing in the crate needs both `read` and `write`. The halves meet in types that exist in
every configuration, and a copy is caller code over two independent APIs:

```rust
document.push_header(&reader.current_header()?)?;                             // description
reader.read_property_blocks(document.properties_mut())?;                      // block values
writer.write_at(chunk.range().start, chunk.samples())?;                       // samples
```

**Headers first, then property blocks, then pixels.** The document is complete before the first
byte. One image needs one pass and one reader, on a pipe too. Several images from a seekable source
need a second `Reader` for the pixels. On a pipe they are held or spooled. Property blocks are
fetched before the plan, with one `Reader::read_property_blocks` call for the document list and one
for each image list, on the reader that reported them. That call stops at the first fetch that
fails, so a copy that skips an unreadable block and carries the rest calls `read_property_block` for
each block. On a forward-only source, the order constraint is that of the property-blocks design,
§ Sources: one call takes its list's attachments in ascending position, and the order across lists
is the caller's. This writer puts attached property blocks ahead of the pixel blocks, those of
`Metadata` and then each image's (§ Writing XISF → File layout), so its own output copies on a pipe
with the lists taken in that order. A block element that two lists share, as when two images reach
one `Property` through `Reference`, is fetched by each call that meets it (the property-blocks
design, § The API): two fetches, and two charges against the reader's
`property_blocks_total_bytes`. On a forward-only source the second fetch of an attachment lies
behind the cursor and ends its call as `Unsupported`. Sketch (c) reads a file, which is seekable, so
it pays the second fetch and nothing fails. A copy of such a source from a pipe fetches the block
once with `read_property_block` and gives each property a clone of the `BlockBytes`, which copies no
bytes. This writer never writes `Reference`, so its own output holds no shared element.

**What carries over from the reader.** Chunks arrive in planar order, except from an XISF image in
`Normal` storage with several channels, whose chunks are one row of each channel in turn.
`from_header` sets `RowInterleaved` for exactly that case. A header fetched after
`select_channel(k)` describes one channel. It still reports the image's colour space, so one channel
taken from an RGB image states `Rgb` on one channel, which § Conformance refuses on an XISF target
under `Strict` until the caller or a metadata converter sets `color_space`. The header constructors
do not clear it: which colour space one plane of an RGB image has is the caller's statement. A
header fetched after `set_bounds` states the override as `bounds`. `push_header` at a declined
position returns the decline's own class, so the copy loop skips it with the same `decline_class()`
test a decoding loop uses.

| From, to | Crosses untouched | The caller or a converter supplies |
| --- | --- | --- |
| FITS to FITS; XISF to XISF | Everything a `Header` reports, block values once fetched, less the writer-owned keywords and `Metadata` properties | nothing |
| FITS to XISF: `BITPIX` 8, or 16, 32, 64 under Table 11 | Samples, keywords | a colour space, for a cube that is RGB |
| FITS to XISF: float | Samples, keywords | `bounds`, or `Conformance::Lenient` |
| FITS to XISF: signed integers, any other scaling | nothing: refused | a sample converter, such as `physical_f32().where_refused()`, which states the range of an integer source. A scaled float source needs `bounds` as well, or `Conformance::Lenient` |
| XISF to FITS | Samples, keywords | a metadata converter for whatever properties and attributes matter |

### Format support matrix

| Format | Written | Not written |
| --- | --- | --- |
| **FITS** | Primary HDU and `IMAGE` extensions in three layouts; `BITPIX` 8, 16, 32, 64, -32, -64; `BSCALE`/`BZERO` beside the samples; `NAXIS = 2`, and `NAXIS = 3` with axis 3 as channels; several image HDUs; keywords, long strings by `CONTINUE`, long names by `HIERARCH`; `CHECKSUM` and `DATASUM` on request | Tile-compressed images, tables, random groups, special records; `INHERIT`, except a caller's `INHERIT = T` under `Conformance::Lenient` (§ Writing FITS → HDU layout) |
| **XISF** | One monolithic unit; `UInt8`, `UInt16`, `UInt32`, `UInt64`, `Float32`, `Float64`; Gray and RGB; planar and `Normal` storage; little- and big-endian blocks; attached and embedded locations, aligned on request; `zlib`, `lz4` and, under `libzstd`, `zstd`, each with or without shuffling; subblocks; five checksum algorithms; several images; the `Metadata` element; `Property` with a text value or a block value as raw bytes, attached, embedded or inline; `FITSKeyword`; `ColorFilterArray`, `Resolution`, `DisplayFunction` | `lz4hc`; distributed units and `url()`/`path()` locations; complex formats and CIELab; `Thumbnail`, `ICCProfile`, `RGBWorkingSpace`, `Table`, `Structure`; `Reference` and `uid`; signatures |
| **Both** | Native samples, channel-planar, in the nine types of `Samples`, as supplied or through a sample converter | The normalized `Image` as pixel input; any change of geometry or channel count |

The matrix is the reader's, with four differences. `lz4hc` is decoded and not written. `zstd` is
decoded by every build and written only under `libzstd` (§ Dependencies). The FITS checksum
cards are written on request and verified by no read. And `inline` is a location for property
blocks only, since §11.5 forbids it for an `Image`. Block values are raw bytes in both
directions, by [the property-blocks design](2026-12-12-astroframe-property-blocks.md).

**The conformance claims** are made for `Strict` output, and for `Lenient` output whose report
`is_conforming()`. §7.1 defines a baseline XISF encoder by eight abilities (a monolithic file,
the `Metadata` element with its mandatory properties, properties of every 8-, 16-, 32- and
64-bit scalar type, a single `Image`, an attached pixel block, planar storage, `UInt16`
samples, Gray and RGB). All eight are met without qualification. Everything beyond the
list is held to its own section, under §7's rule that an encoder generates only conforming
units. The requirements the plan does not check are rows of § Deliberate departures from
the specifications. A FITS file conforms to FITS Standard 4.0 in its records, its structure and
the type of every value the standard defines. The content of such a value is the caller's
(§ Deliberate departures from the specifications). The writer emits one convention from outside
the standard, `HIERARCH`, in a form the 4.0 grammar reads as commentary. Under `Lenient` it
carries a second, a caller's `INHERIT = T`, under the keyword §4.4.2.6 reserves for it.

**What the reader never surfaces.** What never reaches a `Header` is never handed to the
writer and cannot be reported. This is the complete set, for a tool's own documentation. A
reader-side inventory of what was skipped would let a plan report these items too, which would
close the one gap in the rule that nothing is lost silently. It is deferred (§ Deferred and out
of scope).

| Source | Not carried | Why |
| --- | --- | --- |
| FITS | Non-image HDUs, tile-compressed images, random groups, special records | The reader skips or declines them |
| FITS | Entirely blank cards; `CONTINUE` split points and the comments of intermediate records; the column a value sat in; the spacing of a folded `HIERARCH` name | The reader folds cards into tuples and keeps no bytes |
| FITS | The original bytes of non-ASCII text in comments and commentary | Decoded lossily to U+FFFD |
| FITS | The difference between the null string `''` and a string of blanks (§4.2.1.1) | The reader trims every string and reports both as empty; the writer renders `''` |
| XISF | `Thumbnail`, `ICCProfile`, `RGBWorkingSpace`, `Table`, `Structure`, extension elements, unknown attributes, XML comments | The reader skips or declines them |
| XISF | An XML signature | Not read, and the output is a different byte stream |
| XISF | Root-level `Property` and `FITSKeyword` elements no image references; `FITSKeyword` elements inside `Metadata` | Attached to no image, so reported against none |
| XISF | The `Reference` structure | Flattened on read: a shared element is reported, and written, once per image that reaches it |
| XISF | The second and later `ColorFilterArray`, `Resolution`, `DisplayFunction` of one image; a `DisplayFunction`'s `name` | First wins on read; the name is not reported |
| XISF | How a block was stored: codec, level, shuffling, split, checksum, byte order of pixels, location, alignment | Storage is not part of what the file says. A copy stores each block as `WriteOptions` says, with no finding |
| XISF | The spelling of anything parsed: a `bounds` text, a type's alternate name, whether a value sat in an attribute or in character data | The parsed value is reported and written in the writer's spelling |

### Writing FITS

Everything in this section is a choice FITS Standard 4.0 leaves to a writer, or a hazard whose
cost is silent. Record layout, the value grammar and the data-unit size formula are in the
standard and are cited, not restated.

The writer is the inverse of the reader's FITS decisions. It writes what the caller states. It
judges **names and grammar, never the meaning of a value**. The only cards it originates are the
ones the format requires or an option asks for. It writes no `DATE`, `ORIGIN`, `EXTNAME`,
`ROWORDER` or `LONGSTRN`, no comment of its own and no reserved blank records. A caller's keyword
of one of those names passes through as text. § Conformance says which items
`WriteOptions::conformance` governs. This section fixes the bytes of each form.

#### HDU layout

`WriteOptions::fits_layout` chooses the HDU sequence. Software that reads only the primary HDU
requires the image there. A pipeline built on multi-extension files requires a data-less
primary, even for one image. The document cannot say which consumer the caller has.

| `FitsLayout` | Primary HDU | Other HDUs | Document keywords |
| --- | --- | --- | --- |
| `Derived` (default) | The first image when the document has no document keywords; no data (`NAXIS = 0`) when it has | Every other image an `IMAGE` extension, in document order | In the data-less primary, which exists because of them |
| `PrimaryImage` | The first image, always | Every later image an `IMAGE` extension | In the primary header, after the first image's own keywords |
| `Extensions` | No data, always | Every image an `IMAGE` extension | In the primary header |

`EXTEND = T` is written whenever the file has more than one HDU. In a one-HDU file the card is
written only if the caller's list carries it, and then as given, since §4.4.2.1 makes it
advisory. Nothing follows the last block (§3.1). Each HDU writes its own mandatory cards. Whenever
its pair differs from (1, 0), it also writes both scaling cards. The writer originates no
`INHERIT`. Under `Strict` no HDU carries one, so every HDU is self-contained. No reader is
authorized to apply a primary card to an extension (§4.4.2.6), and the hazard Appendix K names
(an inherited `BSCALE` or `BZERO`) cannot arise. Under `Lenient`, a caller's `INHERIT = T` is
carried where this crate's reader applies nothing through it that the document does not state
(the last table of this section). `Derived` reproduces a source whose primary holds no array,
the only source for which `push_header` yields document keywords (§ The API → The input model).
A data-less primary writes `BITPIX` from the caller's copy when it is a value of Table 8, and
`8` otherwise. The reader reports no layout, so no `FitsLayout` value loses anything a `Header`
said. These findings keep a reread from differing silently from `WritePlan::document()`:

| Case | Finding |
| --- | --- |
| The first image is in the primary of a multi-image file with no document keywords | `Note`, `TargetFormat`, `Subject::Document`: the reader reports the primary's cards again behind every extension, tagged `PrimaryHeader` |
| `PrimaryImage` with document keywords | `Note`, `TargetFormat`, `Subject::Document`: they reread as the first image's own and behind every extension, the reading an XISF target gives them |
| `PrimaryImage`, a document keyword under an owned name | Not written: it states a fact about a data-less primary the output does not have. Judged as the same card is judged on its way to XISF (§ Writing XISF → Keywords): `Note`, `WriterOwned` where it agreed with a data-less primary; `NotWritten`, `WriterOwned` where it did not |
| `Extensions` with no document keywords | `Note`, `WriterOwned`, `Subject::Document`: the primary's mandatory cards are reported behind every image |

**Under `Lenient`, `INHERIT = T` is carried exactly where no card of the first image reaches another
image through it.** An image asks for the card when the first keyword named `INHERIT` in its list is
the logical `T`, which is the reader's test. Under that card the reader gives an extension the
primary's `BSCALE`, `BZERO` and `ROWORDER`, each only where the extension's own header has no card
of that name. It applies nothing else (library design, § FITS decisions). The document states a
scaling pair for the image. It states the image's row order as keywords: the image's own `ROWORDER`,
or, under the card and with none of its own, the document keywords'. The plan decides on the two
headers as laid out, comparing numbers as `f64`:

| The asking image is written to | The card is carried |
| --- | --- |
| The primary HDU, under any layout | Never. §4.4.2.6 defines the card for an extension, and the reader gates nothing on one in a primary, so no applied value moves |
| An extension behind a data-less primary: `Extensions`, and `Derived` with document keywords | Always. The only scaling cards such a primary holds are agreeing copies, `BSCALE = 1` and `BZERO = 0`, which are what an extension without the card states. The primary's `ROWORDER` is the document's |
| An extension behind the first image: `PrimaryImage`, and `Derived` without document keywords | When two conditions both hold. The first, for each of `BSCALE` and `BZERO`: the extension's header has the card, or the primary's has none, or the primary's states the number of the extension's own pair. The second: the extension's header has a keyword named `ROWORDER`, or the first image's keywords put none in the primary's |

A carried card is the image's first `INHERIT = T` copy, as given, directly after the mandatory
cards (§4.4.2.6). It has no finding: the output conforms, and the reread reports the stated
pair and row order. Under `Strict`, where `Lenient` carries the card, the copy is `NotWritten`,
`Conformance`, in the `Strict` shape of § Conformance → Findings and their wording, citing
§4.4.2.6 and Appendix K. The cause names what would lift the loss, which is the setting.
Everywhere else, under both values, the copy is `NotWritten`, `WriterOwned`
(§ Writer-owned keywords).

#### Header assembly

One header is built per HDU, from the plan alone, in this order (§4.4.1.1, §4.4.1.2, §7.1.1):

| Step | Cards |
| --- | --- |
| 1 | The mandatory cards, fixed format, once each, nothing between them. Primary: `SIMPLE`, `BITPIX`, `NAXIS`, `NAXIS1` … `NAXISn`. Extension: `XTENSION` in place of `SIMPLE`, and `PCOUNT`, `GCOUNT` after the axes, then a carried `INHERIT` copy (§ HDU layout) |
| 2 | The cards the writer formats itself because no caller copy agrees and the HDU needs them: `EXTEND` (primary, more than one HDU), then `BSCALE`, then `BZERO` |
| 3 | The caller's keywords in list order, each rendered by § Card rendering or left out with a finding: the image's, followed under `PrimaryImage` by the document keywords; the document keywords alone in a data-less primary |
| 4 | Under `fits_checksum`, `DATASUM` and then `CHECKSUM` |
| 5 | `END`, bytes 9 to 80 blank, then ASCII spaces to the 2880-byte boundary (§3.3.1) |

The header is rendered into one buffer and written with one `write_all`. Its length depends on
the record count only, so the plan knows every header size and data offset before a byte is
written. **One layout function serves the plan and the renderer**: `fits/encode.rs` holds a
total function from a keyword and its context to a layout (its records and their shape) or the
reason it has none. The plan calls it to decide, to count records for the
`limits.fits_header_cards` note and to word findings. The renderer executes what the plan kept.

#### Writer-owned keywords

Each owned keyword states a fact about the HDU or the file, and a caller's copy is compared as
a fact, never as text. A copy **agrees** when it is a value of the type §4.4 gives the keyword
and equals the fact. A quoted `BITPIX = '16'` is a string and agrees with nothing, as in the
reader. The value is read with the reader's lexers, shared through `keyword_text.rs`, so the
two sides cannot disagree on what a card says: `32768`, `32768.`, `3.2768E4` and `0032768` all
agree with a `bzero` of 2^15. Position in the file never makes a copy disagree. A name is
owned by exact match: `NAXIS01` and `NAXIS0` are not `NAXISn` (§ Keywords never written).

| Keyword | Type | HDU in which it may appear | Fact a copy is compared with |
| --- | --- | --- | --- |
| `SIMPLE` | logical | primary | `T` |
| `XTENSION` | string | extension | `IMAGE` |
| `BITPIX` | integer | every HDU | The value § Sample encoding gives; any Table 8 value in a data-less primary |
| `NAXIS` | integer | every HDU | 2 for one channel, 3 for more; 0 in a data-less primary |
| `NAXISn` | integer | n up to `NAXIS` | Width, height, channels. For n above `NAXIS`: 1 |
| `PCOUNT`, `GCOUNT` | integer | extension | 0 and 1 |
| `EXTEND` | logical | primary | `T` when the file has more than one HDU; any logical value otherwise |
| `BSCALE`, `BZERO` | real | every HDU | The pair § Sample encoding gives; (1, 0) in a data-less primary |
| `INHERIT` | logical | an extension in which § HDU layout carries it | `T` there. Elsewhere `F`, which is what an absent card means to the reader |

**The card is decided per name, and the finding per copy**, so that no copy changes what
another copy's row wrote. When the keyword may appear in this HDU and any copy agrees, the
first agreeing copy is the card. When none agrees, the card is the writer's own where the
writer formats one (step 1 or 2 above; a scaling card only when the pair differs from (1, 0)).
Otherwise the name has no card. Each copy then takes the first row that matches it:

| Copy | Written | Finding |
| --- | --- | --- |
| Agrees, may appear in this HDU, first agreeing copy of its name | The copy, value text and comment as given. A mandatory keyword goes to its mandated position and `INHERIT` directly after the last of them; `EXTEND`, `BSCALE` and `BZERO` stay where the list has the copy. `XTENSION` is always rendered `'IMAGE   '` (§7.1.1) | none |
| The same, with value text longer than 20 characters under a mandatory keyword, or not a §4.2 value as spelled (a lower-case exponent the lexer accepts) | The writer's rendering of the value, with the copy's comment | `Note`, `WriterOwned`: the fact is the same and the spelling is the writer's |
| Agrees, and may not appear in this HDU, or an earlier copy of the name agrees | nothing | `Note`, `WriterOwned`: the output states the fact once, in the card of that name or in none where an absent card means it |
| Disagrees, and the name has a card in this HDU | Nothing of this copy. The card stands: the first agreeing copy with its comment, or the writer's own with none | `Altered`, `WriterOwned`, with a static detail saying the card states the HDU's value: the copy's value is the subject's, and a per-item finding is formatted from nothing |
| Disagrees, and the name has no card in this HDU | nothing | `NotWritten`, `WriterOwned`. For an `INHERIT = T` that `Lenient` would carry, under `Strict`: `NotWritten`, `Conformance` (§ HDU layout) |
| `CHECKSUM`, `DATASUM`, under either value of `fits_checksum` and either conformance setting | Nothing of the copy | `Note`, `WriterOwned`: the value described the source's bytes, and the cards are the writer's as a block digest is |
| `END`; a `CONTINUE` that is not commentary | nothing | `NotWritten`, `WriterOwned`: `END` ends the header, and the `CONTINUE` would append to a string ending in `&` |

A copy that agrees is never a loss, and a copy that disagrees always is. So `INHERIT = F` beside
no card and a second `BZERO = 32768` are `Note`s, while an `INHERIT = T` that is not carried and a
stale `NAXIS3` are losses. The comment of an owned card is judged like any other, by § Header
character set and the fit rule. Cards the writer originates from the description carry no
finding. The two checksum cards state a fact about the bytes and carry one `Note`
(§ `CHECKSUM` and `DATASUM`).

**An agreeing copy is the card.** Every read hands the structural cards back. Rejecting
them would fail every read-then-write, and formatting them afresh would lose the comment on
`NAXIS1 = 4656 / [px] width` with no finding. So `BSCALE = 1` and `BZERO = 0` beside a scaling
of (1, 0) are written when the caller's list carries them and omitted when it does not. Two
consequences surprise once. First, a source stored as `NAXIS = 3`, `NAXIS3 = 1` is one channel to
the reader and is written as `NAXIS = 2`. Its `NAXIS = 3` copy is `Altered` and its `NAXIS3 = 1`
copy agrees, because honouring the copies would derive structure from keyword text. Second,
`INHERIT = T` is `NotWritten` wherever § HDU layout does not carry it. The pixel meaning is
preserved, since the extension writes the pair `Header::scaling()` reported. But a reread does
not apply the primary's `ROWORDER` to the extension. The `detail` says so, and gives the reason:
the row of the `INHERIT` table of § HDU layout and the card of the first image that decides it.
Where the only reason is `Strict`, the finding is the `Conformance` one § HDU layout gives, and
its `detail` has the shape of every such finding.

**Writer-formatted values.** A rendering of at most 20 characters is fixed format; a longer
one starts at byte 11, which §4.2 permits for a keyword that is not mandatory.

| Value | Rendering |
| --- | --- |
| Integers, logicals | Decimal without sign or leading zeros; `T` |
| `BSCALE` or `BZERO`, integral, magnitude up to 2^64 | The exact decimal integer, taken through a 128-bit integer, keeping the sign of a zero. Rust's `Display` prints the shortest digits that round-trip and pads with zeros, so 2^63 comes out as `9223372036854776000`. That parses back to the same `f64`, so no round-trip test would notice. A reader applying `BZERO` in integer arithmetic would be off by 192 on every sample. A test compares the three Table 11 cards with their literals |
| `BSCALE` or `BZERO`, any other value | The shorter of `Display` and the upper-case exponent form (`{:E}`), `Display` on a tie. Both are shortest-round-trip and both are §4.2.4 reals. `with_fits_scaling` has refused non-finite values |
| The scaling pair | Both cards whenever the pair differs from (1, 0), so a reader never defaults one half of a pair the file depends on. `BITPIX = 8` with `BZERO = -128`, the signed-byte row of Table 11, is never chosen by the writer and is written when a caller states it for `U8` samples. Scaling beside floats is written as stated. §5.3 does not recommend it, but that does not make it invalid, and a source that carried it must round-trip |

#### Keywords never written

Two keywords are written under no setting, because the reader declines the image position of a file
that carries them. The first is `GROUPS` with the logical value `T`, which redefines a primary data
unit as random groups (§6). The second is a `BLANK` whose kind is not `CharacterString` and whose
value the reader's `lex_integer` does not read; that covers an empty value, a commentary record of
that name and an integer past `i64` (§4.4.2.5). Both are `NotWritten`, `TargetFormat`. `GROUPS = T`
is left out even behind another `GROUPS`, where this reader does not consult it: software that takes
the last of two cards would read the whole data unit as random groups, while a later `BLANK` bears
only on which pixels are undefined, and is carried as an ordinary keyword. The names
below are outside what the standard allows in an image HDU, and the reader gives none of them a
meaning there. `Strict` leaves each out as `NotWritten`, `Conformance`. `Lenient` writes the card
as text (§ Conformance → Rules the setting moves).

| Names | Basis |
| --- | --- |
| `BLOCKED`, in an extension | §7.1.2 excludes it there. In a primary it is deprecated and not forbidden (§4.4.2.1), and passes through |
| `GROUPS` with any other value, `PTYPEn`, `PSCALn`, `PZEROn` | Random groups (§6) |
| `TFIELDS`, `TFORMn`, `TBCOLn`, `TTYPEn`, `TUNITn`, `TSCALn`, `TZEROn`, `TNULLn`, `TDISPn`, `TDIMn`, `THEAP`, `TDMAXn`, `TDMINn`, `TLMAXn`, `TLMINn` | They define the structure of a table (§7.2, §7.3). A reader that honours one looks for fields an image HDU does not have |
| The tile-compression set of §10: `ZIMAGE`, `ZTABLE`, `ZBITPIX`, `ZNAXIS`, `ZNAXISn`, `ZCMPTYPE`, `ZTILEn`, `ZNAMEi`, `ZVALi`, `ZMASKCMP`, `ZQUANTIZ`, `ZDITHER0`, `ZBLANK`, `ZSIMPLE`, `ZEXTEND`, `ZBLOCKED`, `ZTENSION`, `ZPCOUNT`, `ZGCOUNT`, `ZHECKSUM`, `ZDATASUM`, `ZFORMn`, `ZCTYPn`, `ZTILELEN`, `ZTHEAP`, `FZTILELN`, `FZALGOR`, `FZALGn` | They describe a compressed HDU this writer does not produce. The list is that of Appendix C with `ZBLANK`, which §10.1.3 defines as a header keyword and Appendix C omits |
| `TIMEOFFS`, `TIMEDEL`, `TIMEPIXR` | "Must not be used in images" (§9.4.1, §9.4.2) |
| `BLANK` with an integer value, when `BITPIX` is negative | Only with positive `BITPIX` (§4.4.2.5, §5.3) |
| A reserved indexed root with a zero or zero-led counter (`NAXIS01`, `NAXIS0`, `PTYPE01`) | §4.1.2.1, whose rule is for a single positive counter. The parameter index `m` of `PVi_m` and `PSi_m` runs from 0 (§8.2), so `PV1_0` is in the table of standard keywords, and `PV1_00` and `PV01_1` are zero-led. A name of no reserved family, such as `TEMP01`, is an ordinary keyword |

**Every other reserved keyword is held to the type its definition gives it, and to nothing else.**
§4.4.2 and §7.1.2 require a reserved keyword to be used only as defined, and each definition fixes a
type. The table of standard keywords in `keyword_text.rs` carries that type (string, logical,
integer or real). The three commentary names carry no type here: the commentary rules of § Card
rendering govern every record under them, and a value stated there is `Altered`, never a conformance
loss. A copy whose kind or text contradicts its type (`OBJECT = 42`, `EXTNAME = T`, `DATAMAX =
'n/a'`, a quoted `BLANK`, a commentary record named `EXTNAME`) is `NotWritten`, `Conformance` under
`Strict`. It is written as stated under `Lenient`, where the reader reports the tuple verbatim. An
integer spelling satisfies a real (§4.2.4). WCS and date-time keywords are in the table, with the
table and pixel-list forms of Table 22. What a value says is not judged: a `DATE-OBS` is not checked
against §9.1.1, a `BUNIT` against §4.3, or `CDi_j` against `PCi_j` (§8). Duplicate valued keywords
pass through too: §4.1.2.3 makes them a "should not", and the reader reports them.

**`BLANK` beside integer samples passes through, flipped storage included.** §4.4.2.5 defines
`BLANK` as the value in the stored array, and Table 11 fixes the stored integer of an unsigned
sample. So a FITS to FITS copy stores the integers its source stored, and the source's `BLANK`
names the same pixels. Its value is not checked against the range of `BITPIX`.

#### Card rendering

A keyword is the reader's tuple: name, value text, value kind, comment. "Verbatim" is defined on
that tuple, in list order, duplicates included. It is never defined on card bytes: the reader keeps
no column positions, split points or blank records, so the writer has none to reproduce.
`KeywordOrigin` is not part of the tuple and follows from where the layout put the card. The kind
chooses the layout, and value text is never reformatted.

| Kind | Record | Standard |
| --- | --- | --- |
| `CharacterString` | Name in bytes 1 to 8, `= ` in 9 and 10, opening quote in byte 11, each embedded quote doubled, closing quote, then the comment | §4.2.1.1 |
| `Other`, text of at most 20 characters | Value right-justified to byte 30: the fixed format of a logical, an integer and a real, and a legal position for a complex value | §4.2.2 to §4.2.6 |
| `Other`, longer text | Value from byte 11 (free format) | §4.2 |
| `Other`, empty text | Bytes 11 to 30 blank: the undefined value | §4.1.2.3 |
| `Commentary` | Name in bytes 1 to 8, the text in bytes 9 to 80, no value indicator | §4.4.2.4, Appendix A |

**String padding.** Under `FitsStringPadding::Eight`, the default, a non-empty string shorter
than eight characters in a single-record card is padded inside the quotes to eight
(`'M31     '`), as long as a shape of the fit rule holds the padded card with its comment;
otherwise the string is written unpadded, with its comment. `Natural` writes `'M31'`. Editions
before 4.0 required eight characters of every fixed-format string, and software written to them can
require it, so padding is the default. A caller matching another writer's cards byte for byte states
`Natural`. The reader strips trailing blanks (§4.2.1.1), so both reread as one tuple with no
finding. The null string, a piece of a `CONTINUE` chain and a string in a `HIERARCH` record are
never padded.

**Non-string values.** An `Other` value must be a §4.2 value: a logical, an integer, a real with an
upper-case `E` or `D` exponent, a complex pair, or empty. The test is on the text with the blanks
`trim_ascii` removes taken off both ends, which is what `parse_value` reports, so it does not depend
on which lexer happens to trim (`lex_logical` does, `lex_integer` and `lex_number` do not). A value
that had such blanks is written as given and is `Altered`, `TargetFormat` (§ Conformance → Rules the
setting does not move). The reader has no lexer for a pair, so `keyword_text.rs` holds a predicate
for `(part, part)`, built from `lex_integer` and `lex_number`, with blanks allowed around each part
(§4.2.5, §4.2.6). Other text, such as `1.0e-5` or an unquoted date, is governed by § Conformance.
`Strict` leaves the keyword out, since respelling it would be reformatting. `Lenient` writes the
text when the reader's split of the record as laid out returns the same value, outer blanks apart,
and the same comment; the record as laid out is the value, then the separator and comment its shape
adds. Text that fails alone is `NotWritten`, `TargetFormat`. Text that fails only beside its comment
is written without the comment, and the comment alone is `NotWritten`, `TargetFormat`. `1'2` fails
that way, because its open quote hides the slash.

**Comments.** `None` writes no slash, `Some(text)` writes ` / ` and the text, and `Some("")`
writes the separator of its fit step and no text (` /`, or `/` at the tighter steps), which the
reader reports as an empty comment. Writing nothing for `Some("")` would make every keyword read
from an XISF `FITSKeyword` (whose comment is always present) reread as another tuple. The price
is a trailing ` /` on cards converted from XISF.

**Fit.** A record that does not fit is tried in a fixed sequence of shapes, and the first that
fits is used. Each step gives up a recommendation of the standard and never a requirement: the
space before the slash (§4.1.2.3), then fixed format outside the mandatory keywords (§4.2).

| Step | Non-string value | String value | Mandatory keyword |
| --- | --- | --- | --- |
| 1 | Fixed format, ` / ` before the comment | One record, ` / ` | Fixed format, ` / ` (comment up to 47 characters; 57 after `XTENSION`'s string) |
| 2 | Value from byte 11, ` / ` | One record, `/` with no spaces | Fixed format, `/` (up to 49; 59) |
| 3 | Value from byte 11, `/` with no spaces | A `CONTINUE` chain | none |
| Otherwise, `TargetFormat` | A value over 70 characters: the keyword is `NotWritten`. A value that fits without its comment: the comment alone is `NotWritten` | A string that fits alone: the comment alone is `NotWritten` | The comment alone is `NotWritten` |

Step 3 for a string exists only where continuation is allowed (**Long strings**, below): for a
keyword the standard does not define, and for any keyword under `Lenient`. Elsewhere a string that
fits alone loses only its comment, as `NotWritten`, `Conformance`.

The sequence gives closure for conforming sources. A keyword the writer does not own, read
from a record of the standard's grammar, rereads as the same tuple. It does because a comment
that fitted its source record with a bare slash fits the record this writer builds. One loss
precedes the writer: `' '` and `''` are one tuple to the reader (§ Format support matrix).

**Long strings** (§4.2.1.2). The escaped text is cut greedily into substrings of at most 67
characters, never inside a doubled quote, and every substring but the last gets `&` appended.
The first substring is the keyword's value. Each later one is a record named `CONTINUE`, with
blanks in bytes 9 and 10 and its quote in byte 11. A continued keyword is a `Note`, `TargetFormat`.

| Rule | Reason |
| --- | --- |
| The comment goes on the last record. When it does not fit beside the last substring, one more record carries it beside an empty string, `CONTINUE  '' / comment`: 65 characters with ` / `, 67 with a bare slash. That empty string is then the last substring, so the one before it gains `&` whatever it ends with. A longer comment is `NotWritten` alone | The reader reports the last record's comment, and the empty-string record is §4.2.1.2's own idiom. Without the `&` the reader takes the record for an orphan |
| A keyword the standard defines is continued under `Lenient` only. Under `Strict` a 69-character `OBJECT` is `NotWritten`, `Conformance`. The set is the keywords §4.4, §7, §8 (Table 22) and §9 define, held as one table in `keyword_text.rs` and checked against Appendix C. Of the `DATE` keywords it holds the ones the standard names (`DATE`, `DATE-OBS`, `DATE-AVG`, `DATE-BEG`, `DATE-END`, `DATEREF`) and not the `DATE` prefix: §4.4.2.2 binds a `DATExxxx` keyword only when its value holds a date, which the writer does not judge. `DATEFLAG` is an ordinary keyword | `CONTINUE` "must not be used with any of the mandatory or reserved keywords" unless one is declared long-string (§4.2.1.2), and no definition in 4.0 makes that declaration. The reader folds a chain under any name, which is what lets `Lenient` write it |
| A value that ends in `&` is written as it is | The record after it is never `CONTINUE` unless the writer is continuing that keyword, and inside a chain the reader strips exactly the one `&` the writer appended |

**Commentary.** One record carries 72 characters. The reader reports a record named `COMMENT`,
`HISTORY` or blank as commentary whatever follows the name (§4.4.2.4). These rules are the inverse
of that reading. Where § Conformance governs a row, `Strict` gives `NotWritten`, `Conformance`.

| Commentary item | Written | Finding |
| --- | --- | --- |
| Text over 72 characters under the three names | Split across records of the same name. Each cut moves left past the characters the reader trims from the end of a record, so that no record ends in such a character and concatenation gives back the text. A window made only of such characters is cut at 72. It rereads as empty, or, under the blank name, not at all, since the reader drops a blank record | `Altered`, `TargetFormat`: one keyword rereads as several. The detail says when the text is not recoverable by concatenation |
| Text over 72 characters under any other name | nothing | `NotWritten`, `TargetFormat`: a later piece can open with `= `, which makes a valued card (§4.1.2.2) |
| A keyword of the three names with another kind and an empty value | A commentary record whose text is the comment | `Altered`, `TargetFormat`: a reread reports `Commentary` |
| A keyword of the three names with a non-empty value | One record in the valued layout, `COMMENT = value / comment`, never continued and never split | `Altered`, `TargetFormat`, under both settings: the reread is commentary whose text opens with `= `. A comment the record does not hold is `NotWritten` alone, and a value it does not hold takes the keyword, both `TargetFormat` |
| Text that opens with `= ` | As given under the three names. Nothing under any other name, where the record is a valued card | None; `NotWritten`, `TargetFormat` under another name |
| A name outside §4.1.2.1 | `Lenient`: the name-field form below. The `HIERARCH` form carries values only | § Conformance; `NotWritten`, `TargetFormat` for a name that form does not hold |
| The name `HIERARCH`, with `=` in the text after any character other than the space (0x20) | nothing | `NotWritten`, `TargetFormat`: the reader takes everything before the `=` as a name field. It folds the record into a keyword of another name, or, when a character there is outside 0x20 to 0x7E, refuses the header as `Malformed` (`hierarch`) |
| The name `CONTINUE`: an orphaned continuation record | `Lenient`: the record, where it stays an orphan | § Conformance. Directly after the last record of a string keyword whose value, as the reader assembles it from the records laid out, ends in `&` (`continuable`), with text that begins with a quoted string, it would continue that keyword: `NotWritten`, `TargetFormat` under both. Such a keyword is a single record ending in `&`, a chain whose last substring ends in `&`, or a value ending in `&` whose comment is carried by `CONTINUE  ''` |
| A blank name with empty text | A blank record | `Altered`, `TargetFormat`: the reader reports no blank record |

**`HIERARCH`.** The convention appears nowhere in FITS 4.0, and it is the only one from
outside the standard that the writer emits. Under the 4.0 grammar a record that begins
`HIERARCH ` is commentary, because bytes 9 and 10 are not `= `. So emitting one conforms, and
both settings emit it. The form, `HIERARCH <name> = <value> / <comment>`, is the inverse of this
crate's own fold and of nothing else. Without it, a file the reader accepts could not be copied.

| Aspect | Rule |
| --- | --- |
| When | A valued keyword whose name is not a §4.1.2.1 name: longer than eight characters, or holding lower case, spaces or other punctuation. Each is a `Note`, `TargetFormat`, naming the form |
| Condition | The reader must fold the record back to the same name: every character in 0x21 to 0x7E or a single space between words, no leading or trailing space, no `=` |
| Fit | The value is not right-justified. Three shapes are tried: ` = ` with ` / `, ` = ` with `/`, then `=` with `/`, the tightest record the reader folds. A source can have used that spelling, and every spelling of the convention is equally outside the standard. A comment no shape holds is `NotWritten` alone, `TargetFormat` |
| A string too long for the record | `Strict` writes one record and never a chain: `NotWritten`, `Conformance`. §4.2.1.2 writes the first substring as the value of the keyword. Under the standard a `HIERARCH` record has no value, so the `CONTINUE` records after it are orphans, which that section calls a likely error. The reader folds such a chain, so `Lenient` writes it |
| A name the record does not hold: it has `=` or a run of blanks, or leaves the value no room; under `Lenient` also a name whose `HIERARCH` record cannot hold a value or comment the name-field form holds | `Strict`: `NotWritten`, `Conformance`, and for the last case the `HIERARCH` form with its fit as above. `Lenient` writes the name-field form: the name in bytes 1 to 8, when it is at most eight characters, begins and ends with a non-blank, and is not `END` or `CONTINUE`. The reader reports a name field verbatim. A name that meets neither form is `NotWritten`, `TargetFormat` |

**What the reader trims.** The constructors validate nothing, and the reader reports a trailing
blank a source kept through a chain, so a document can hold `Keyword::string("A", "x ")`. Three
cases are written as given and are `Altered`, `TargetFormat`: a string value whose last record, as
laid out, holds a substring ending in a character `trim_ascii_end` removes (space, tab, LF, FF, CR),
or commentary text ending in one; a non-string value with a blank `trim_ascii` removes at either
end, which the reader reports trimmed (`parse_value`); and a comment with a character `str::trim`
removes at either end. A string whose comment is carried by `CONTINUE  ''` ends its last non-empty
substring in `&`, so its trailing blanks reread, and it has the `Note` of a continued keyword and no
`Altered`. Under `Strict` all three sets of characters come down to the space.

#### Header character set

Under `Strict` every byte of a header is 0x20 to 0x7E, and there is no escape mechanism (§3.2,
§4.1.2.3). The writer substitutes nothing and truncates nothing.

| Where a character outside 0x20 to 0x7E appears | `Strict` | `Lenient` |
| --- | --- | --- |
| The name, or the value | The keyword is `NotWritten`, `TargetFormat` | The same: the reader refuses the whole header as `Malformed` |
| The comment of a valued keyword | Written without the comment; `NotWritten`, `Conformance`, for the comment alone | The comment as UTF-8, `NonConforming`. Room in a record is counted in bytes |
| Commentary text | The record is `NotWritten`, `Conformance` | The text as UTF-8, `NonConforming`. A split never falls inside a character |

`Lenient` writes UTF-8 because UTF-8 is what the reader decodes, and the same rule admits a
control character. A source whose `HISTORY` records held Latin-1 bytes was reported with U+FFFD
in their place. A `Lenient` copy holds U+FFFD, three bytes each, because the original bytes were
gone before the writer saw anything. A comment that grew past every shape of the fit rule is
`NotWritten` alone, `TargetFormat`, and commentary text that grew past 72 bytes is judged by the
commentary rules of § Card rendering.

#### Samples, axes and padding

§ Sample encoding decides the `BITPIX` and the scaling from the written format. FITS holds
every native type the crate has, exactly. So the one refusal by sample encoding is a caller's
own contradiction: `U16`, `U32` or `U64` samples beside a scaling other than (1, 0).

| Matter | Decision |
| --- | --- |
| Byte order | Big-endian, always (§5, §3.3.2). `WriteOptions::byte_order` is an XISF setting and refuses a FITS plan (§ Options → A setting the target cannot carry out) |
| Float values | Every bit is kept. §5.3 admits the full IEEE set, so NaN payloads, infinities and `-0.0` are written as their bit patterns. The writer inspects no sample value and generates no `BLANK` |
| Row order | As supplied. Axis 1 varies fastest (§3.3.2), and the standard says nothing about which row is the top. `ROWORDER` is never derived from `orientation` |
| Colour | FITS 4.0 has no statement that axis 3 is colour. `color_space` of `Rgb` or `CieLab` is `NotWritten`, `TargetFormat`, and so is `Gray` on an image of several channels, where it designates the later channels as alpha. Without that finding, every XISF image with alpha channels would convert "losslessly". No `CTYPE3` is invented to carry either |
| Other attributes, and properties | Every stated attribute with no FITS home, and every property, is `NotWritten`, `TargetFormat`. The two exceptions are those of § The losslessness query: an attribute at its XISF default has no finding, and a copy of a generated `Metadata` property is a `Note` |
| A converted image | Step 3b has edited its keyword list: no `BLANK` is in it, and every copy of `BITPIX`, `BSCALE` or `BZERO` left in it agrees with the converted image. Each copy removed or replaced is `Converted` under the converter's name, and the header is assembled from the list as edited (§ Sample converters and the sample observer → What the plan does with a conversion) |
| `FeedOrder::RowInterleaved` | The writer accumulates the image and writes it planar, which reorders bytes and changes no sample |

| Unit | Size | Fill |
| --- | --- | --- |
| Header | Records times 80, rounded up to 2880 | ASCII space, 0x20 (§3.3.1) |
| Data | `\|BITPIX\|/8` times the sample count, rounded up to 2880 | Zero bytes (§3.3.2, §7.1.3) |
| Data-less primary | Header only | No data block (§4.4.1.1) |

An image's last sample writes what the run buffer holds and then the data fill. So a FITS file
is whole in the sink when `Writer::remaining()` reaches zero on the last image, and `finish`
writes nothing for FITS: it checks completeness and flushes. `ImageReport::stored_bytes()` is
the data unit including its fill. **The fills are asserted on bytes, not through a reader**:
this crate's fixture builder pads data with spaces, and the reader and `fitsrs` both forgive it.
A writer with the same habit would pass every round-trip test while not conforming.

#### `CHECKSUM` and `DATASUM`

Under `WriteOptions::fits_checksum` (off by default), every HDU carries both cards, the data-less
primary included. Each card is valid for the HDU as written (§4.4.2.7 recommends all HDUs or none).
Archives require valid cards on what they ingest. The values are computed from the prose of §4.4.2.7
and of Appendix J.1 and J.2, never from the appendix's listings. A plan under the setting has one
`Note`, `WriterOwned`, `Subject::Setting("fits_checksum")`, for the two keywords every HDU rereads
with and the document does not hold.

| Step | Computation |
| --- | --- |
| The data sum | The data unit as stored, fill included, is read as big-endian 32-bit unsigned integers and summed in ones' complement arithmetic: a carry out of bit 31 is added back into bit 0. The summer keeps up to three pending bytes between calls, because a run need not end on a word boundary |
| `DATASUM` | That sum as an unsigned decimal integer in a character string, `'0'` for a data-less HDU. It follows `fits_string_padding` like any string card |
| `CHECKSUM` | The header is rendered with the final `DATASUM` card and with `CHECKSUM` holding sixteen ASCII zeros. The words of that header are summed the same way and added to the data sum. The complement of the total is encoded by Appendix J.2, in four steps. First, each of the complement's four bytes is divided into four near-equal parts, the remainder going to the first part. Second, 48 is added to each part. Third, the four parts of a byte form two pairs, and within each pair the first part is incremented and the second decremented until both are digits or letters. Fourth, the sixteen characters are interleaved byte by byte and rotated right by one, because the value starts at byte 12 of its card. With that string in place of the zeros, the sum over the whole HDU is all 32 bits set |
| The card forms | `CHECKSUM` is fixed format with its quotes in bytes 11 and 28, as Appendix J requires. Neither card carries a comment: §4.4.2.7 recommends a timestamp there, and a clock read would make two writes of one document differ |

Both cards sit ahead of the data they sum, so the cost depends on the sink. FITS seeks
under this setting and no other (§ Sinks: Write versus Write + Seek).

| Sink | What happens |
| --- | --- |
| Seekable | The header goes out with both cards holding blanks between their quotes, sixteen for `CHECKSUM` (quotes in bytes 11 and 28) and eight for `DATASUM`, never the null string `''`: a string of blanks is the value §4.4.2.7 gives for "unknown". Samples stream and are summed as written. When the last arrives the writer writes the fill, seeks to the two cards, writes their 160 bytes, seeks back to the end of the data unit, and compares `stream_position()` with where that must be. A mismatch is `Io`: a file opened for appending |
| Sequential | The image's stored data unit is held while it is summed, then the complete header and the data unit are written. A whole image is not special-cased into two passes: one rule per sink kind, and `create` gives a seekable sink |

An abandoned seekable write leaves the two cards blank, so a partial file never carries a
wrong sum. The blank form is never written for a completed HDU. The reader reports both
cards as ordinary string keywords and verifies neither, so *FITS checksums verify* grades the
values on bytes. The encoder has one known answer, the worked example of Appendix J.3: the
complement `CC3FDFE2` encodes to `hcHjjc9ghcEghc9g` (computed 2026-12-12, from the prose).

### Writing XISF

The writer produces one monolithic XISF unit (§9.1.1): a `Metadata` element and one or more
`Image` elements, each with its samples in one pixel block (§11.5), and the property blocks the
description holds. It writes nothing else: no `Thumbnail`, `ICCProfile`, `RGBWorkingSpace`,
`Table`, `Structure`, `Reference`, `uid`, signature, extension element or XML comment.

The root carries `xsi:schemaLocation`, so the header claims validity against the schema that §9.5
references. In places the schema is stricter than the prose: decimal-only positions and sizes,
finite floats only, a closed `type` enumeration, a keyword name pattern. Where the schema and the
prose differ, the writer under `Strict` meets the stricter one in every number it formats and in
every attribute this section gives a pattern for. Claiming the schema and failing it is worse than
not claiming it. Where the schema rejects a form this section writes under `Strict`, the form
changes and the row here says so. A property's `value` is the caller's text and is held to the §8.3
grammar of its type. `Lenient` adds only the forms § Conformance lists, each for an item the caller
stated in that form.

#### File layout

§9.2 fixes the order: the eight-byte signature, the header length as a little-endian `u32`,
four reserved bytes written as zero, the XML header at byte 16, optional zero-filled unused
space, then the attached blocks. The header states each block's position and stored size as
plain decimal integers (§10.3, §8.3.1).

| Decision | Basis |
| --- | --- |
| **Attached property blocks precede the pixel blocks**, in document order: those of `Metadata`, then each image's. Pixel blocks follow, one per image in document order, never shared between images | The bytes of a property block are in the description before the plan exists, so the opener stores them and nothing about them waits for `finish`. This order also lets the unit be copied through a forward-only source: every property block is ahead of the cursor when a plan-first copier fetches it, and the pixels are still ahead afterwards (§ Connecting a reader and a writer) |
| **Positions are measured from where the sink stood when the writer was built**, and the writer records that position. A seek "to the start" goes there, never to `SeekFrom::Start(0)` | The output is a monolithic file when the sink stood at the start of one, and otherwise a unit inside a larger stream, readable by a reader started at that offset |
| **`block_alignment` of 0 or 1 gives contiguous blocks. From 2 to 65,535 every attached block, pixel or property, starts on a multiple of the value**, counted from the start of the unit | §11.4.2 gives 0 and 1 one meaning. The value need not be a power of two: the specification does not restrict it and the arithmetic does not need it |
| **Every gap, after the header or between blocks, is zero bytes the writer writes** and never seeks over | §9.2's unused space |

**The header-length circularity.** The first block starts after the header, the header's length
depends on how many digits each position takes, and the positions depend on where the first
block starts. Fixed-width positions are closed: §8.3.1 admits no leading zeros, and the
schema's location pattern admits neither white space nor the hexadecimal form of §8.3.2. The
unused space after the header is the only slack the format gives an encoder, and the writer uses
it.

**One function resolves every layout.** Let `F` be the byte length of the rendered header with
the digits of every attachment position removed, `s_i` the stored size of attached block `i` in
file order, `n` their count, `d(x)` the number of decimal digits of `x`, and `a` the alignment,
with 0 read as 1. The header's length `U` is the least solution of

```
U = F + Σ d(p_i)        p_1 = ⌈(16 + U) / a⌉ · a        p_(i+1) = ⌈(p_i + s_i) / a⌉ · a
```

found by iteration from `U = F + n`. The right-hand side is non-decreasing in `U`, rounding up
included. It is bounded by `F + 20n` because a position is a `u64`, so the integer sequence
stops. The sequence can increase at most `19n` times. The loop counts its steps, and a step past
`19n + 1` is the failed internal check `xisf-layout-convergence` (§ Errors → A failed internal
check). The preamble states the header's own length. **`plan` never runs the iteration**:
`plan` returns no error, and the loop can end in that failed check. Step 6b, the
`xml_header_bytes` note and the `H` of `residency` therefore use the closed bound `F + 20n`. An
opener runs the function, in one of two ways:

- **With exact sizes**, when every stored size and header value is known before the header is
  written. `U` is the header's true length.
- **As the header reservation**, for a header written last. `F` is computed with every unknown
  value rendered at its widest, and each block's `s_i` is its uncompressed size. The
  header rendered at `finish` is at most `U` bytes, and the preamble states its true length. The
  bytes between are unused space, zero because the opener wrote them. Each block is placed at
  the rounded end of the one before, and the reserved positions bound the real ones because
  rounding preserves order.

A property block is reserved for in the same way as a pixel block, so the opener stores property
blocks one at a time and holds one. The values a reservation does not know, each with a maximum
the plan computes:

| Value | Maximum | Why it holds |
| --- | --- | --- |
| A block's stored size, pixel or property, and each position after it | The uncompressed size, and the positions that follow from it | The raw fallback: no subblock is stored longer than its input |
| Each `subblocks` pair `c,u` | `u` is exact, and `c` has at most the digits of `u` | The same; the number of pairs is fixed by the plan |
| `compression`, `subblocks` | Their full text; either may be absent at `finish` | Codec, uncompressed size and item size are known |
| `checksum` | Exact | The digest length is fixed by the algorithm (§10.5) |
| `XISF:CompressionCodecs`, `XISF:CompressionLevel` | Every spelling the unit can use; the level's text | § The `Metadata` element |

So the reservation is exact arithmetic over the plan, with no heuristic budget and no search at
`finish`. The writer checks it all the same, because the price of being wrong is the first
block's bytes: `finish` renders the header, compares its length with `U`, and only then seeks.
A longer header is the failed internal check `xisf-header-reservation`, and nothing is written
over the blocks.

The table of § Sinks: Write versus Write + Seek gives which configurations reserve, which write
an exact header at open, and which hold the unit until `finish`. A reserving writer's first
sixteen bytes are zero until `finish`, so an abandoned or failed write leaves a file whose
signature does not match. This follows from the reservation. It is stated so that nobody "fixes"
it by writing the signature early.

#### The XML header

| Decision | Basis |
| --- | --- |
| **The emitter is hand-written**, in `src/xisf/encode.rs` | An XML library's escaping leaves tab and line feed alone, which is right for character data and wrong for attribute values. The vocabulary is nine element shapes. The header is also rendered twice, with identical lengths except for the back-patched values, and that is easiest to guarantee with a function that owns every byte it emits |
| **The prolog is exactly the XML declaration §9.5 gives**, with no byte order mark and no comment. The root is `xisf` with `version="1.0"` and the namespace and schema attributes of §9.5, in its order | `XISF:CreatorApplication` and `XISF:CreatorModule` identify the software where a program can read it. The reader matches local names within the declared namespace |
| **White space is written only where §9.5 names it insignificant**: one line feed after the declaration and one between children of the root. Nothing is written inside a `Property` or `Data` element except its content | Inside a `String` property white space is the value (§11.1.6) |
| **In an attribute value, always double-quoted**, `&`, `<`, `>`, `"` are written as references, and tab, line feed and carriage return as `&#9;`, `&#10;`, `&#13;` | XML 1.0 §3.3.3 normalizes a literal tab, line feed or carriage return in an attribute value to a space. A character reference survives |
| **In character data**, `&`, `<`, `>` are written as references, and carriage return as `&#13;`. No CDATA section is written | XML 1.0 §2.11 folds a literal carriage return into a line feed. Tab and line feed are literal: §11.1.6 makes them part of the value. Escaping `>` always keeps `]]>` from appearing |
| **Attribute order is fixed.** `Image`: `geometry`, `sampleFormat`, `bounds`, `colorSpace`, `pixelStorage`, `imageType`, `offset`, `orientation`, `id`, `uuid`, `byteOrder`, then `location`, `compression`, `subblocks`, `checksum`. `Property`: `id`, `type`, `value`, `format`, `comment`, and for a block `length` or `rows` and `columns`, `byteOrder` and the same four. `FITSKeyword`: `name`, `value`, `comment` | Determinism. It also makes two renderings of one header differ only where they must: the back-patched values are the tail of the start tag |
| **Child order inside `Image` is fixed**: `FITSKeyword` elements, `Property` elements, `ColorFilterArray`, `Resolution`, `DisplayFunction`, and `Data` last | An embedded block's text follows the metadata |
| **Unsigned integers are plain decimal. A finite float is the shortest text that parses back to the identical `f64`**: Rust's `Display` form when the value is zero or its magnitude is in `[1e-5, 1e17)`, its `LowerExp` form otherwise | Both satisfy §8.3.3, the schema's stricter pattern and the reader's parser. `Display` alone writes three hundred digits for `1e300`. *Float text reparses to the same bits* grades it |
| **A non-finite float is written only under `Lenient`, where § Conformance admits it**, as `+Inf`, `-Inf`, `NaN` or `-nan`: the spelling whose parsed bits are the value's | §8.3.3 has the spellings and the schema's pattern does not |

Text outside the XML 1.0 `Char` production cannot be carried even as a reference. Such text
never reaches the emitter, because the plan has judged every text the emitter is handed. The
emitter has no failing path, and that holds only if this list is complete:

| Text the emitter writes | What bounds it |
| --- | --- |
| `FITSKeyword` `name`, `value`, `comment` | `Strict`: the name pattern, and 0x20 to 0x7E for all three. `Lenient`: the `Char` production, with the attribute escaping applied in full |
| `Property` `id`, `type` | `Strict`: the §8.4.1 pattern and the canonical type names. `Lenient`: the `Char` production |
| `Property` `value`, character data, `format`, `comment` | The `Char` production; under `Strict`, the §8.3 grammar for scalar and complex values |
| `Image` `id`, `uuid`, `imageType`, `orientation`; `Resolution` `unit` | `Strict`: the specification's patterns and spellings. `Lenient`: the `Char` production |
| `ColorFilterArray` `pattern`, `name` | `Strict`: the §11.10.1 alphabet for the pattern. The `Char` production for both |
| `XISF:CreatorApplication`, `XISF:CreatorOS` | The options are checked as text (§ The `Metadata` element) |
| Every enumerated spelling, number and encoded block | The writer's own text |

A text field added to the emitter is added to this table with its rule. The `write_xisf_text`
fuzz target finds a field that was left out of it.

#### The `Metadata` element

§11.4 requires exactly one `Metadata` child of the root. It is written first, so the reader's
merged property view comes back in the order the document states it. The element holds the
properties the writer generates, in the order of this table, then `Document::properties` in
list order. The generated properties are the stated exception to "never synthesizes": each
describes this header or its encoder, so no caller datum can stand in for it.

| Identifier | Type | Written when | Value |
| --- | --- | --- | --- |
| `XISF:CreationTime` | `TimePoint` | always (§11.4.1) | `WriteOptions::creation_time`, or the clock read once by the opener, as `YYYY-MM-DDThh:mm:ssZ`: UTC, seconds truncated, `Z` always written (§8.4.4.4; the carrier is §11.1.7) |
| `XISF:CreatorApplication` | `String` | always (§11.4.1) | `WriteOptions::creator_application`, or `astroframe <version>` |
| `XISF:CreatorModule` | `String` | always | `astroframe <version>`. §11.4.2 describes it for software whose XISF support is a versioned module, which is this crate's position inside any caller |
| `XISF:CreatorOS` | `String` | `WriteOptions::creator_os` is stated | The text as stated. Never detected (§ Options) |
| `XISF:CompressionCodecs` | `String` | at least one block is stored with a `compression` attribute | The distinct codec spellings stored, comma-separated, in order of first use |
| `XISF:CompressionLevel` | `Int32` | the same, and the codec has levels | zlib level `L`: `1 + 11L`. zstd level `L`: `round(1 + 99(L − 1) / 21)`. None for LZ4 |
| `XISF:ChecksumAlgorithms` | `String` | blocks carry a checksum | The algorithm name |
| `XISF:BlockAlignmentSize` | `UInt16` | `block_alignment` is 2 or more and the unit has an attached block | The alignment |
| `XISF:MaxInlineBlockSize` | `UInt16` | `max_inline_block_bytes` is above zero and `location` is `Attachment` | The threshold. Under an embedded `location` a block of any size is header text and the property has no true value |
| `XISF:OutputHints` | | never | Implementation-defined text §11.4.2 forbids a decoder to rely on |

| Decision | Basis |
| --- | --- |
| **The creation time covers years 0000 to 9999.** A stated time outside them is `Refused`, `Invalid`, `Subject::Setting("creation_time")`; a clock reading outside them is clamped to the nearer end | The formatter is a civil-from-days computation in integer arithmetic with no dependency. An opener must not fail on a plan that was not refused, and a machine with an unset clock has no true time to state |
| **A target without a clock must be told the time**: an XISF plan with no `creation_time` there is `Refused`, `Invalid`, `Subject::Setting("creation_time")` | The check is one constant, `cfg!(all(target_family = "wasm", any(target_os = "unknown", target_os = "none")))`, which selects the targets where `SystemTime::now` panics, so `plan` reads no clock. A unit test plans with the constant forced, and the `targets` lane checks one such target. A fixed epoch would put a false value in a mandatory property unasked |
| **`creator_application` and `creator_os` are validated as text**: empty, or holding a character outside `Char`, is `Refused`, `Invalid`, `Subject::Setting("creator_application")` or `Subject::Setting("creator_os")` | Whether `creator_application` "contains the name and version" (§11.4.1), and whether `creator_os` is the Table 10 spelling for the machine, are the caller's statements |
| **`XISF:CompressionCodecs` reports what was stored, not what was asked** | Whether a block ends up compressed depends on its bytes (§10.6.1), and every configuration that compresses renders its header at `finish`. An 8-bit image or a property block in a shuffled unit contributes the plain codec name, so the list can hold two spellings |
| **`XISF:CompressionLevel` states the level in force**, on the 1 to 100 scale of §11.4.2 by the linear mappings it gives: 12 at zlib level 1 and 100 at 9; 1 at zstd level 1 and 86 at 19 | § Options → The options has the decision and why §11.4.2's case of varying parameters cannot arise |
| **Every generated value is a caller's statement, a constant of the build or a consequence of the options** | Two writes of one document with a stated `creation_time` are identical |
| **A copy of any of the ten identifiers of the table in `Document::properties`, `XISF:OutputHints` among them, is not written as stated and is one `Note`, `WriterOwned`**, on an XISF target and on a FITS target | The copy described the source's header and encoder. Reported as a loss, the two mandatory properties that every conforming source carries would make every copy built with `push_header` lossy |
| **Each generated property with no counterpart in the document is one `Note`, `WriterOwned`, `Subject::Document`** | The property states what the description does not, so a reread differs from `WritePlan::document()`. This is the rule for whatever the writer originates, on both targets (§ The losslessness query → What lossless means, per category) |
| **An identifier outside the `XISF:` namespace under `Metadata`, and an identifier §11.4.2 defines stated with another type, are governed by § Conformance** | §11.4 gives every `Metadata` property the prefix and fixes the types. The schema enforces neither, and the reader reports whatever the element holds |
| **An `XISF:` identifier the specification does not define is written as stated under both settings**, and so is any `XISF:` identifier in an image's own list | A closed list would drop the properties of a later revision. §11.4 reserves the identifiers against whoever coins a use, and the writer coins only the nine of the table it writes (§ Deliberate departures from the specifications) |
| **The source's `XISF:CreationTime` is not moved to `XISF:OriginalCreationTime`** | Moving a value between identifiers is a translation, and a metadata converter's to make |

#### Image attributes

One `Image` element per image, a child of the root, in document order.

| Attribute | Written when | Value | Decision |
| --- | --- | --- | --- |
| `geometry` | always | `width:height:channels` | §11.5.1. A zero axis cannot be constructed |
| `sampleFormat` | always | the stored format (§ Sample encoding) | §11.5.1 |
| `bounds` | `ImageSpec::bounds` is `Some` | `lo:hi` | A stated integer range is written even when it equals the format default, against §11.5.1's "should not". The reader distinguishes a declared range from the default, and omitting it would change what a reread reports. A `SampleRange` cannot be built invalid |
| `colorSpace` | `Some(Rgb)` | `RGB` | `Gray` and `None` write nothing; absent means Gray (§11.5.2). Never inferred from the channel count: `None` on several channels is one `Note`, `TargetFormat`, `Subject::Attribute("color_space")` |
| `pixelStorage` | `Some(Normal)` | `Normal` | `Planar` and `None` write nothing |
| `imageType` | `Some` | the Table 12 spelling | Never derived from `IMAGETYP`: §11.5.1's "must" binds acquisition software, and a library knows only what its caller states |
| `offset` | `Some(x)`, `x` not `+0.0` bit for bit | formatted float | §11.5.2. `-0.0` is written, as `-0` |
| `orientation` | `Some`, not the identity | one of the eight spellings of §11.5.2 | Written, never applied |
| `id` | `Some` | as stated | §11.5.2's identifier pattern. Never generated |
| `uuid` | `Some` | as stated | A canonical version 4 UUID in lower case (§11.5.2): 8-4-4-4-12 lowercase hexadecimal digits, version digit 4, variant digit 8, 9, a or b. The schema admits upper case and the prose does not, and the writer meets the stricter rule. Never generated: generating one needs a random source of stated quality, and an image the caller did not identify has no identity to state |
| `byteOrder` | `WriteOptions::byte_order` is `Big` and samples are wider than one byte | `big` | §10.4: absent means little-endian, and the attribute should not be used for 8-bit data |
| `location` | always | `attachment:position:size`, or `embedded` | Spelled `attachment`, the normative form of §10.3 |

**Defaults are omitted, and "at its default" is bit equality for a float.** An attribute or
child element at the specification's default is not written. A reread reports the same value,
because the specification defines the default that way. Integer `bounds` is the one exception.
A comparison by value would call `-0.0` equal to the default `0.0`, omit it, and reread `+0.0`.
That is the sign-of-zero defect this repository compares buffers with `to_bits()` to catch.

**A value outside its rules refuses the plan, where a keyword or property is only left out.**
An attribute is one field of the description, cleared in one line. Leaving out a colour space or a
mosaic pattern changes what the image is said to be. Which refusal a value gets depends on who can
lift it. A value the specification forbids and the reader reports as stated is `Refused`,
`Conformance` under `Strict`, and is written, `NonConforming`, under `Lenient`. A value that would
make the reader decline the position, or that the reader could not return, is `Refused`,
`TargetFormat` under both settings. § Conformance lists the values of each kind. Both kinds have the
class `Unsupported`, which a batch tool skips on, because the value may have come from a file
(§ Errors → The class of a refused plan).

**Block encoding is the caller's instruction and never the source's.** The reader reports no
codec, split, digest, byte order, location or alignment of a source, so a copy stores its
blocks as `WriteOptions` says and no finding is raised (§ Options). Pixel storage is treated
differently only because the reader reports it.

#### Keywords

Every keyword is one `FITSKeyword` child of its `Image`: the image's keywords in list order, then
the document's, which is the order `Header::keywords()` reports. No keyword is written under
`Metadata`, where the reader ignores keywords and §11.6 does not place them. None is written at the
root either, which would need a `uid` and a `Reference`. All three attributes are always present.

| Part | Written | Basis |
| --- | --- | --- |
| `name` | the keyword name, never padded | §11.6.1 and the schema's `[A-Z0-9_-]{1,8}` |
| `value`, `ValueKind::CharacterString` | the text between single quotes, each embedded quote doubled, never padded to eight characters | §11.6 keeps the FITS form and §11.6.1 says an encoder should not pad. `FitsStringPadding` is a FITS setting |
| `value`, `ValueKind::Other` | the text as stated | Never reformatted: a formatter can lose digits |
| `value`, `ValueKind::Commentary` | the empty string, with the text in `comment` | §11.6.1 |
| `comment` | the comment, or the empty string | §11.6.1 makes the attribute mandatory. One `Note`, `TargetFormat`, `Subject::Document`, when any keyword has none |

Both writers render a value through the one quoting routine of `src/keyword_text.rs`, so a
keyword means the same thing in either container on the way out, as the reader makes it mean on
the way in.

| Decision | Basis |
| --- | --- |
| **The three attributes are held to FITS 4.0 under `Strict`, character set included.** A character outside 0x20 to 0x7E leaves out the keyword when it is in the name or the value, the comment alone when it is in the comment of a valued keyword, and the record when it is in commentary text. Under `Lenient` any XML `Char` is written, escaped | §11.6 says the data a `FITSKeyword` serializes must comply with the FITS 4.0 requirements, and FITS confines a header to 0x20 to 0x7E. The reader applies no character rule, so the stated form rereads |
| **The same sentence governs** a name outside the schema's pattern (a name folded from `HIERARCH` among them), blank-named commentary, a non-string value that is not a FITS value, `COMMENT` or `HISTORY` stated with a value, and commentary named `CONTINUE` | Each is a row of § Conformance, with the form `Lenient` writes |
| **One element per keyword, whatever its length.** A long string, a non-string value whose comment runs past column 80, and `COMMENT` text over 72 characters are each one element | An attribute has no eighty-byte card, and the FITS fit rules apply to FITS targets only. `CONTINUE` elements would reread identically here, but would show `&`-terminated fragments to any consumer that does not fold. This is a narrow reading of §11.6, which binds the data and not the record length (§ Deliberate departures from the specifications) |
| **Commentary under a valid name other than `COMMENT`, `HISTORY` or `CONTINUE` is written with an empty value and is `Altered`, `TargetFormat`**, under both settings | The reader reports `COMMENT` and `HISTORY` with an empty value as `ValueKind::Commentary`, and an element named `CONTINUE` that continues nothing likewise (§ Conformance has that row). Under another name a reread reports kind `Other`, and no form gives it back |
| **A keyword named `COMMENT` or `HISTORY`, or with the empty name, of kind `Other` with a value that is empty or ASCII blanks only, is written with its `value` as stated and is `Altered`, `TargetFormat`**, under both settings where the name is written; the empty name is itself a row of § Conformance | A reread reports `Commentary`, as on a FITS target. "An empty value" is the reader's test: the `value` attribute is absent, empty or ASCII blanks only. `Keyword::string("COMMENT", "")` writes `value="''"`, the null string, which stays a valued keyword and is a row of § Conformance |
| **A keyword named `CONTINUE` that is not commentary is `NotWritten`, `WriterOwned`** | The reader folds chains in both formats |
| **Outer blanks in a `comment` are no finding on this target.** In a name, or at either end of a non-string value, they are `Altered`, `TargetFormat`; in a string value only at the end | The XISF reader trims a name and a non-string value at both ends and a string value at the end (`trim_ascii`, `trim_ascii_end`: space, tab, LF, FF, CR), and does not trim a comment |
| **`BSCALE`, `BZERO` and `BLANK` are not written beside flipped samples.** A `BSCALE` or `BZERO` that agrees with the image's scaling is a `Note`, `WriterOwned`; one that disagrees, and any `BLANK`, is `NotWritten`, `WriterOwned` | Beside unsigned samples, the pair invites a FITS-aware consumer to apply the offset a second time, and the unsigned sample format states what an agreeing pair stated. `BLANK` names a value of the signed FITS array, while the block stores the unsigned one, and XISF has no element that marks an undefined sample |
| **Every other keyword of an image is text and is carried**, its structural copies (`BITPIX`, `NAXISn`, `XTENSION`) included, **and so is a keyword named `END` at either scope** | XISF gives them no meaning, and its reader gives `END` none: the name ends a FITS header and ends nothing here |
| **Beside a converted image, a copy of `BSCALE`, `BZERO` or `BLANK` is not written and is `Converted`, `Removed`, under the sample converter's name**, never `NotWritten` or `Altered`. Step 3b removes it from the plan's document, so this step meets none. `BITPIX` is text and is carried | The cards describe integers the output does not hold, and state the very fact the caller asked to have changed (§ Sample converters and the sample observer → What the plan does with a conversion) |
| **Document keywords are written under every image, after its own**, with one `Note`, `TargetFormat`, `Subject::Document` | XISF has no document-scope keyword surface, so document keywords reread at image scope, and the definition of lossless treats that as equal |
| **A document keyword under a name the FITS writer owns is not written.** It has one document-scope finding: a `Note`, `WriterOwned`, where a FITS target would accept the copy in a data-less primary, and `NotWritten`, `WriterOwned`, where it would not | Such a card (`SIMPLE`, `BITPIX`, `NAXIS`, `EXTEND` and the rest of § Writing FITS → Writer-owned keywords) states a fact about a primary HDU the unit does not have. `push_header` adopts such cards from every multi-extension source whose primary holds no array. Under each image, `BITPIX = 8` and `NAXIS = 0` would contradict the image's own copies, and no such unit could return to FITS losslessly. The rule reads the name and the scope, nothing about the source, and leaves an image's own structural copies alone |

#### Properties

A property in `Document::properties` is a child of `Metadata`; one in `ImageSpec::properties`
is a child of its `Image`. Placement is by list, and `Property::scope()` is not read.

**Text values.**

| Decision | Basis |
| --- | --- |
| **A `String` is character data** between a start tag and an end tag, always that pair even when empty, with no `value` attribute. **A text value of any other type is the `value` attribute**, as stated | §11.1.6; §11.1.4, §11.1.5, §11.1.7. The reader reports the same `PropertyValue::Text` for either carrier, so a source that put a `String` in a `value` attribute is corrected on the way out with no finding |
| **`type` is the canonical name** of §8.4.4, from `PropertyType::as_str` | The reader resolves an alternate spelling (`Byte`, `Vector`, `ByteArray`) to the same variant and a reread classifies the canonical name to it again, so no finding is raised |
| **`format` and `comment` are written when present**, as stated | |
| **Scalar and complex text is checked against its type under `Strict`, by the table below, and written as given under both.** A failure is `NotWritten`, `Conformance`; `Lenient` writes it | §11.1.4 and §11.1.5 require a valid plain-text serialization, so an `Int32` whose text is `abc` is an element §7 forbids an encoder to generate. The text is parsed for the check only and never re-rendered. Floats and complex parts go through `parse_float`. Integers go through a strict predicate in `src/xisf/scalars.rs` beside `parse_integer`, which the reader keeps: `parse_integer` admits a sign before a radix prefix, which §8.3.2 does not, and holds a magnitude in `i128` |
| **`TimePoint` text and `format` are written as stated** and never parsed | The only property text the conformance claim leaves to the caller (§ Deliberate departures from the specifications) |
| **Governed by § Conformance**, `NotWritten` under `Strict` and written under `Lenient`: an identifier outside §8.4.1; a repeated identifier on one object, each occurrence after the first; an identifier §11.5.3 defines, stated with another type; a type name the specification does not define; a vector or matrix type with a text value; the members of an `AstrometricSolution:` namespace on an object where another member is not written | §7 forbids generating each, and the reader reads each back. §11.5.3 reserves its identifiers for the uses it describes, and each definition opens with a type; the identifier-to-type table is held beside the §11.4.2 one, and a FITS target holds a reserved keyword to its type in the same way. The first occurrence is kept because `Header::property(id)` returns the first. §11.1.8 and §11.1.9 serialize vectors and matrices as blocks only. §11.5.3.7.8 requires a solution to be preserved whole, and half of one looks present and cannot be evaluated |
| **`Processing:History` is carried and not appended to** | §11.5.3.6 obliges an application that processes an image, and a change of container does not |

| Types | Text `Strict` accepts |
| --- | --- |
| `Boolean` | `true` or `false` (§8.3.4). `1` and `0` are what a decoder accepts, and are not serializations |
| `Int8` to `UInt128` | A §8.3.1 decimal integer in the type's range, or a §8.3.2 binary, octal or hexadecimal integer that fits its width. A radix form takes no sign and is a bit pattern: `0x80E950AB` is a valid `Int32` (§8.3.2) |
| `Float32`, `Float64`, `Float128` | The §8.3.3 grammar, its non-numeric spellings included. No range is checked |
| `Complex32`, `Complex64`, `Complex128` | `(real,imag)`, each part by §8.3.3 |

The integer predicate reads a magnitude as a `u128` and rejects one that does not fit. A decimal
form is a sign, then the magnitude: for a signed type it is accepted at up to 2^(bits-1) under `-`
and up to 2^(bits-1) - 1 otherwise; for an unsigned type at up to 2^bits - 1, where `-0` is zero
and no other magnitude takes `-`. A radix form has no sign, and its magnitude is accepted when it
is below 2^bits, signed or not, which for a 128-bit type is every magnitude a `u128` holds.

**Block values.** [The property-blocks design](2026-12-12-astroframe-property-blocks.md) owns
the types, the fetch and what a lossless copy of a block is (its § The writer-facing contract).
The writer's part is this table, read on the property's value:

| Value | Outcome | Under both settings |
| --- | --- | --- |
| `Bytes` under a vector or matrix type, with dimensions of that kind and a length of dimensions × item size; or under `String` with `Unspecified` dimensions, in UTF-8 with no byte 0x00 | Written as a block. No finding | yes |
| `Bytes` whose dimension kind does not fit the type, or whose length contradicts type and dimensions. A vector type takes `Vector`, a matrix type `Matrix`, and a scalar, complex, `TimePoint` or `String` type `Unspecified` alone | `NotWritten`, `Invalid`. The reader could not read it back, and only caller code can build one: the reader's fetch refuses such a block as `Malformed` | yes |
| `Bytes` under `String` that are not UTF-8, or hold the byte 0x00 | `Strict`: `NotWritten`, `Conformance` (§8.4.4.3). `Lenient`: written as given, `NonConforming`; the reader validates no `String` block, so it rereads as stated | no |
| `Bytes` of zero length under a type that is not a vector or matrix | `Strict`: `NotWritten`, `Conformance`: §10 defines one zero-length block, the empty vector or matrix. `Lenient`: the empty inline block of the decisions below, wherever `location` would put a block, never an empty attachment, `NonConforming` | no |
| `Bytes` under a scalar, complex or `TimePoint` type | `Strict`: `NotWritten`, `Conformance`, since §11.1.4, §11.1.5 and §11.1.7 require a `value` attribute. `Lenient`: written as a block with no dimension attribute, `NonConforming`. The reader reports such an element as a block and returns its bytes, so a file that holds one copies whole | no |
| `Bytes` under `PropertyType::Other(name)` | `Strict`: `NotWritten`, `Conformance` (§8.4.4). `Lenient`: written under the name verbatim, with the dimension attributes its `BlockDimensions` states, `NonConforming` | no |
| `Block`: a description whose bytes were not fetched | `NotWritten`, `ValueUnavailable`. `detail` names `Reader::read_property_blocks`, `Reader::read_property_block` and `Property::with_bytes` | yes |
| `Unavailable(_)` | `NotWritten`, `ValueUnavailable`: there are no bytes to write | yes |

The plan fetches nothing: a caller replaces each `Block` with its bytes before planning
(§ The API → The input model). A caller's own opaque data is a `UI8Vector`, as the property-blocks
design states, and the documentation of `Property::block` says so. The plan judges a type by
`PropertyType::classify(property_type.as_str())`, so an `Other` whose name the specification
defines, in either spelling, is judged and written as that type. Written as `Other`, it would reread
as the defined type. On a FITS target every property is `NotWritten`, `TargetFormat`, whatever its
value, except a copy of a generated `Metadata` property, which is a `Note` (§ The `Metadata`
element).

| Decision | Basis |
| --- | --- |
| **A vector states `length`, a matrix `rows` and `columns`, a `String` block neither.** The element carries no `value` attribute | §11.1.8, §11.1.9, §11.1.6 |
| **Byte order is the block's own.** The writer never swaps property bytes. It writes `byteOrder="big"` when the `BlockBytes` says `Big` and nothing otherwise | Swapping needs an item size, which an unknown type does not have, and the round trip is defined on the bytes. `WriteOptions::byte_order` governs pixel blocks only |
| **The stored form is that of an unshuffled pixel block under the same options**: the codec and level in force, the `Subblocks` rule for an unshuffled block, the raw fallback and the nothing-shrank case, the checksum and the alignment | One code path |
| **A property block is never shuffled** | Shuffling needs an item size, which `String`, `Other` and scalar-typed blocks lack, and a property block is small beside the image: the median in the corpus is 16 bytes, by the property-blocks design's count |
| **A non-empty block of at most `max_inline_block_bytes` bytes, measured before compression, is the element's own character data**: `location="inline:base64"`, or `inline:hex` when `location` is `EmbeddedBase16`. A larger one goes where `location` puts a pixel block. The default threshold is 0 | A consumer that reads the header alone needs small arrays in it. Measuring before compression keeps the verdict from depending on how well a block compresses. The default is 0 so that no default write is refused over the header bound (§ Options → The options) |
| **An empty vector or matrix is an inline block with empty character data**, under every setting: `location="inline:base64"`, or `inline:hex` when `location` is `EmbeddedBase16`, as for a non-empty inline block. It carries no `compression`, and it carries `checksum`, over zero bytes, when an algorithm is chosen. The element is a start tag and an end tag with nothing between | §11.1.8, §11.1.9. §10.3 gives an inline location no form without an encoding, and the reader reads none. Every block the writer stores carries a digest (§ Checksums) |
| **`plan` compresses nothing.** It bounds each block's stored size by its uncompressed size. The opener stores the attached ones, one at a time, ahead of the pixel blocks | The nothing-shrank rule makes the bound true, and the plan stays free of encoder work |
| **The plan compares each block with `limits.property_block_bytes`**, a `Note`, `ReaderLimits`, on the property, **and their sum with `limits.property_blocks_total_bytes`**, a `Note`, `ReaderLimits`, `Subject::Document`. Inline and embedded blocks count toward the header bound | § Hardening → Output that exceeds a reader's limits; § Embedded blocks |
| **`residency` does not count the description's bytes** | They are the caller's, shared by reference count. § Streaming and memory counts what the header text and the opener add |

#### `ColorFilterArray`, `Resolution`, `DisplayFunction`

Each is a child of its `Image`, written from the `ImageSpec` field of the same name. A failed
check refuses by the two classes of § Image attributes.

| Element | Written when | Attributes | Checked in the plan |
| --- | --- | --- | --- |
| `ColorFilterArray` (§11.10) | `cfa` is `Some` | `pattern`, `width`, `height`, and `name` when present | Width and height above zero, the pattern's length equal to their product, every character one §11.10.1 admits: by § Conformance. `name` within `Char`, else `Refused`, `TargetFormat` |
| `Resolution` (§11.11) | `resolution` is `Some` and differs, bit for bit, from 72 by 72 per inch | `horizontal`, `vertical`, and `unit="cm"` for centimetres | Both values above zero and not NaN, else `Refused`, `TargetFormat`. An infinite value and a unit outside §11.11.2 are by § Conformance |
| `DisplayFunction` (§11.9) | `display_function` is `Some` and differs, bit for bit, from the identity | `m`, `s`, `h`, `l`, `r`, each four floats joined by colons | All twenty values finite, by § Conformance. The constraints of §8.5.6 are not checked: the reader does not check them, and a display function is carried, never evaluated (§ Deliberate departures from the specifications) |

**A `ColorFilterArray` is written exactly when the caller states one.** §11.10 says an encoder
shall associate the element with an image known to be mosaiced, and shall not associate it with
one that is not. What this library knows about an image is its `ImageSpec`. A FITS source
describes its mosaic in convention keywords (`BAYERPAT`, `XBAYROFF`, `YBAYROFF`). Reading a
pattern out of them is an interpretation, with at least two conventions for offsets and row
order, so it is a metadata converter's job. The keywords themselves cross as keywords.

#### Multi-image units

| Decision | Basis |
| --- | --- |
| **The root holds `Metadata` and then one `Image` per image of the document, in order**, and the pixel blocks follow in the same order | A sequential reader of the output never meets a block behind its cursor |
| **The block settings are file-wide; what they produce is decided and reported per image.** Shuffling is dropped for an image of one-byte samples, and an unshuffled block that does not shrink carries no `compression`. Nothing computed for one image is reused for the next | § Options |
| **`id` is unique across the unit, by § Conformance.** Under `Strict` a repeat refuses the plan until a metadata converter clears or renames it; under `Lenient` every occurrence is written. A repeated `uuid` is written under both settings with no finding | §11.5.2 requires uniqueness of `id` and sets no such rule for `uuid`, which identifies an image object. One real case trips it: a source that spells four images as one `Image` and three root-level `Reference` elements (the shape of §11.13's example, when its `Image` also states an `id`). It reads as four positions reporting one `id`, and is written as four independent images with four blocks. The samples and metadata survive and the sharing does not |
| **`Reference` and `uid` are never written**, although document keywords under every image are a duplication §11.13 would have an encoder avoid | Sharing those keywords would make the writer generate identifiers and hold a uniqueness rule across the caller's `id`s and its own, for a structure the reader flattens on the way back in |

#### Compression

**The pipeline** is fixed and is the inverse of the reader's order: convert, when a sample
converter decided the image; interleave when the storage is `Normal`; convert to the stored
byte order, with the flip fused in; shuffle when asked; split into subblocks; compress each,
falling back to its raw bytes; digest the stored bytes; place.

**Encoders and levels.** `Codec` has three variants and the writer emits six spellings: `zlib`,
`lz4`, `zstd` and their `+sh` forms. `Compression::level` is the codec's own number, and `None`
asks for the default.

| `Codec` | Encoder | Stored shape | Levels | Default |
| --- | --- | --- | --- | --- |
| `Zlib` | `flate2` | the zlib format, header included (§10.6.4) | 1 to 9 | 1 |
| `Lz4` | `lz4_flex` with `safe-encode` | the bare block (§10.6.6), never the crate's size-prefixed variant | none | |
| `Zstd` | libzstd through the `zstd` crate, under the `libzstd` feature | one frame per subblock (§10.6.10) | 1 to 19 | 1 |

| Decision | Basis |
| --- | --- |
| **A default build writes no zstd**: without `libzstd`, `Codec::Zstd` is `Refused`, `Build`, `Subject::Setting("compression")`. **Fast LZ4 output is never labelled `lz4hc`**, although every decoder would accept it | `ruzstd` decodes and is never called to encode. The feature changes stored bytes and never a decoded sample (§ Dependencies → The encoder behind each codec). The declared codec names the encoder that ran, and `XISF:CompressionCodecs` would repeat a false label |
| **The libzstd context is created by the opener**, before it writes a byte. A failure is `Io` with the sink untouched | Creating the context allocates the context alone. libzstd allocates its workspace, the `E` of § Streaming and memory → What the writer holds, inside the first compress call, and again when a later subblock needs a larger one |
| **An allocation libzstd is refused is `Io` with `ErrorKind::OutOfMemory`, and never the raw fallback.** Under `with-rust-allocator` the allocator shim returns null for a request the Rust allocator refuses and does not unwind. libzstd then returns its `memory_allocation` code from the compress call, and the `zstd` crate maps that code to `io::ErrorKind::OutOfMemory`. The writer tests for that kind ahead of the fallback, returns the error from the call that was compressing, and is poisoned | A subblock stored raw because memory ran out would make a valid file that hides the condition § Hardening → Allocation reports, in a process that will meet it again on the next frame. Read on 2026-12-12 in `zstd` 0.14.5, `zstd-safe` 8.4.0 and the bundled libzstd 1.6.0: creating a context allocates the context structure, and the first compress call creates the workspace. *Allocation from the description is fallible* grades it |
| **A level outside the table, and any level with `Codec::Lz4`, is `Refused`, `Invalid`, `Subject::Setting("compression")`** | Nothing is written without what was asked for |
| **Both defaults are 1, and zlib 0, zstd 20 to 22, zstd below 1 and a window parameter are not offered** | § Options has the measurement behind the defaults and, under Declined, the clause of the admission rule each of the others fails |

**The zstd window follows the level.** For inputs above 256 KiB libzstd 1.6.0 declares:

| Level | 1 | 2 | 3 to 8 | 9 to 16 | 17 to 19 |
| --- | --- | --- | --- | --- | --- |
| Window, bytes | 2^19 | 2^20 | 2^21 | 2^22 | 2^23 |

The level-1 figure was measured on 2026-12-07; the others were read from the parameter table of
the bundled source on 2026-12-12. The plan holds the table and compares the figure for the
level in force with `limits.zstd_window_bytes` for a `Note`, `ReaderLimits`. *No zstd frame
declares a window above the reader's cap* asserts the table against emitted frames.

| Byte shuffling | Basis |
| --- | --- |
| **The item size in the attribute is the sample's byte width**, 2, 4 or 8, under `Normal` storage as well | §10.6 leaves it free. It is the only size at which the planes are planes of equal significance |
| **The shuffle runs over the whole block in stored byte order, before the split** | §10.6.3. A block is a whole number of items, so the trailing-partial-item clause is never exercised |
| **On one-byte samples the shuffle is dropped** and the plain codec name is written, with a `Note`, `WriterOwned`, `Subject::Setting("compression")` | Shuffling one-byte items is the identity, and the attribute would describe a transform that did nothing |
| **The documentation of `Compression` says that compression without shuffling on float data buys encoder time and little else** | Unshuffled `Float32` is close to incompressible for every encoder measured (§ Dependencies → Measurement record) |

**Subblocks.** `Compression::subblocks` decides the split (§10.6). A block of one subblock carries
no `subblocks` attribute.

| Value | A shuffled block | An unshuffled block |
| --- | --- | --- |
| `Auto` | as `Whole` | as `Bytes(4 MiB)`, and `Bytes(8 MiB)` once the block is past 16 GiB |
| `Whole` | one subblock, compressed in one encoder call | the same |
| `Bytes(n)` | cut every `n` bytes, each piece compressed on its own, the last one shorter | the same |

| Decision | Basis |
| --- | --- |
| **No subblock is larger than 2^30 bytes.** Under `Whole` a larger block is cut at 2^30. `Bytes(n)` is valid for `n` from 1 to 2^30, and anything else is `Refused`, `Invalid`, `Subject::Setting("compression")` | This is the split §10.6 requires above a codec's input limit, made at one size below every codec's limit, so the writer carries no per-codec table |
| **`n` need not be a multiple of the item size** | A boundary inside a sample is legal, and both of the reader's subblock walks deliver bytes and not samples |
| **A stated size that gives an image more subblocks than `limits.subblock_count` is `Refused`, `ReaderLimits`, `Subject::Setting("compression")`.** When `Auto` and the data exceed it, past 32 GiB of block under the default of 4096, it is a `Note`, `ReaderLimits` | An excess under a stated size is the setting's doing, and an excess under `Auto` is the data's |
| **`Auto` leaves a shuffled block whole** | Decoder reach. A shuffled block is a run of compressible high-order planes followed by planes of sensor noise. Cut at 4 MiB, the noise planes are their own subblocks and do not shrink. Of the 16 subblocks of a shuffled `Float32` image, 8 do not shrink under libzstd and zlib and 12 under LZ4; of the 12 of a shuffled `UInt16` image, 5 under LZ4. §10.6.1 stores such a subblock uncompressed. Revision 2 introduced that construct (§2.1, October 2026), and Revision 2 lets an encoder serving earlier decoders avoid it. Compressed whole, the block shrinks as a whole and any decoder of the codec reads it. The split is free in ratio (under 0.001 from 1 MiB up, on every encoder measured), so the choice is between reach and memory. The price is that the writer holds a shuffled image and an output buffer of its size (§ Streaming and memory → What the writer holds), and `Bytes(n)` buys the memory back. The reach has three limits, and the documentation of `Subblocks` states them: an unshuffled block is split under `Auto` and can hold an uncompressed subblock; a shuffled block in which nothing shrank is itself an uncompressed subblock (the third case below); and a shuffled block past 2^30 bytes is cut, with a `Note`, `WriterOwned`, `Subject::Setting("compression")` |
| **`Auto` splits an unshuffled block** | The split bounds what the writer holds on a seekable sink to one subblock in and one out. It also bounds what a reader holds: a bare LZ4 block decompresses only whole, so the reader reports `Granularity::WholeImage` for an unsplit one and `Block` for a split one |
| **The size has one owner.** A function of the setting and the block's byte length returns the size. The plan calls it once per block and records the result, and `src/xisf/compress.rs` splits by the recorded value. No `cfg(test)` or `cfg(fuzzing)` value alters the split in a built library | The function is unit-tested at its thresholds with no buffer existing. `Bytes(7)` puts many subblocks, a short last one and boundaries inside samples within reach of a 528-byte image. A test that passed only against another constant would grade a library nobody ships |

**The raw fallback.** Each subblock is handed to the encoder as a slice, with the writer's output
buffer to fill (§ Streaming and memory → What the writer holds). Empty output, output not shorter
than the input, output too long for the buffer, and an encoder error all take one path: the
subblock's own bytes are stored and its pair is written `u,u`. A compressed subblock of exactly its
uncompressed length is never emitted, because the reader by default reads equal lengths as raw
bytes. No encoder outcome is an error class. One encoder report is not an outcome of the data and
does not take this path: an allocation libzstd was refused, which is `Io` (the table under
**Encoders and levels**, above). The header reservation rests on this bound, and the internal check
`subblock-growth` compares each stored subblock with its input before it is placed.

Compression is absent from the output in three cases, and they are different facts:

| Case | Output | Reported |
| --- | --- | --- |
| Not requested | no `compression` | nothing |
| Requested; the block is unshuffled and nothing shrank | no `compression`, no `subblocks`: the block is its plain bytes (§10.6.1's "should", and the reader rejects `subblocks` without `compression`) | for a pixel block, a `Note`, `WriterOwned`, `Subject::Setting("compression")`, on that image, appended at `finish`, and `ImageReport::compression()` is `None` |
| Requested with shuffling; nothing shrank | `compression` kept, `subblocks` kept when split, every pair equal | a `Note`, `WriterOwned`, `Subject::Setting("compression")`, on that image, appended at `finish`; `ImageReport::compression()` stays `Some` |

The third row knowingly declines §10.6.1's "should". The stored bytes are in shuffled order and
only the attribute says so. Under a stated subblock size, the earlier subblocks are already in
the sink when the last one fails to shrink. Rewriting the block in natural order would cost a
second pass and a mid-stream seek, to serve a block that is noise in every byte plane, which no
camera produces. One rule serves every split, and the output conforms either way. A stored
block is never longer than its samples, so none approaches the reader's cap of twice that size.

#### Checksums

| Decision | Basis |
| --- | --- |
| **The digest covers the block exactly as stored**: the compressed subblocks and the raw ones, concatenated in order; for an embedded or inline block the decoded bytes, never the Base64 or Base16 text | §10.5, §10.6.2. It is computed as each subblock is placed, so a block is hashed once and never held for the purpose |
| **Every block the writer stores carries one**, pixel and property | A signed unit and many archives require a digest on every block |
| **The attribute is on `Image` or `Property` in every location mode**, while `compression` and `subblocks` move to `Data` for an embedded block | §10.6 moves the compression attributes explicitly; §10.5 says only "the element serializing the block". `Image` or `Property` is where the reader looks, and a digest the reader does not find is a digest nobody verified |
| **The names are the primary spellings of Table 9**: `sha-1`, `sha-256`, `sha-512`, `sha3-256`, `sha3-512`; the digest is lowercase Base16 | §10.5 |
| **There is no default algorithm and no default-on** | §10.5 recommends checksums as a user-selectable option. A library default would be a policy about someone else's archive |
| **A request without the `checksum` feature refuses the plan**: `Refused`, `Build`, `Subject::Setting("checksum")` | The build's reader could not read the output back, and nothing is written without the digest it was asked for |

#### Embedded blocks

`location="embedded"` with a child `Data` element carrying `encoding="base64"` or
`encoding="hex"` and the block as text (§10.3). Base64 is the standard alphabet with padding
and no line breaks; Base16 is lowercase. The pipeline before the text encoding is the
attachment pipeline unchanged, so an embedded block can be compressed and shuffled, with its
`compression` and `subblocks` on `Data`. An inline property block has the same text encodings
and keeps every attribute on its own element.

**The header bound.** An embedded or inline block is part of the header, so the header's upper
bound includes, for each such block, `4 · ⌈S / 3⌉` bytes for Base64 or `2S` for Base16, where `S`
is the uncompressed size. The uncompressed size is used even when compression is on: a plan that
admitted the image on the hope that it compresses would be a verdict that depends on sample
values. A bound above `limits.xml_header_bytes` is `Refused`, `ReaderLimits`, class
`LimitExceeded`, because the excess is the setting's doing and not the data's. The subject is
`Setting("location")` when embedded blocks cause it and `Setting("max_inline_block_bytes")`
when inline ones do. The default 8 MiB admits about three megapixels of embedded `UInt16`. A
header whose bound exceeds the 2^32 − 1 bytes the preamble can state (§9.2) is `Refused`,
`TargetFormat`, `Subject::Document`.

Embedding exists because a consumer can receive the header alone and the reader decodes both
encodings. Reader fixtures stay hand-built and are never generated with it (§ Testing
mechanics). Nothing recommends it for an image of any size, and the documentation says so.

### Conformance

The writer produces output that conforms to FITS Standard 4.0 and to XISF 1.0 unless the caller asks
otherwise, and it never stops a caller who asks otherwise. Conforming by default lets a consumer
hand the output to any software. Never stopping the caller lets a file the reader accepts be copied
whole. Real files break rules the reader tolerates, and a writer that could only drop what they hold
would be lossy on its own input. One setting decides for the whole write,
`WriteOptions::conformance`.

| Value | What the plan does with an item the target's specification does not allow |
| --- | --- |
| `Conformance::Strict`, the default | Leaves it out, or refuses the plan where the item is an image attribute, and reports it. The finding names this setting and the value that would write the item |
| `Conformance::Lenient` | Writes it as stated when this crate's reader reads the stated form back as the same value, and reports it as written outside the specification. An item the reader would not read back is treated as under `Strict` |

| Decision | Reason |
| --- | --- |
| A field of `WriteOptions`, read for both targets | It is a policy about the write and not a fact about an image, so it is not on `ImageSpec`. A FITS plan does not refuse it the way it refuses an XISF block setting |
| It meets the admission rule (§ Options → The admission rule) | It changes bytes a consumer can require (a validator on one side, a copy that keeps everything on the other), the reader reads back everything either value writes, and it has a default |
| An enum and not a flag | `Conformance::Lenient` reads at the call and in a message the way `lenient: true` does not. A `#[non_exhaustive]` enum also admits a value between the two |
| One setting, not one per rule | A caller who wants one rule relaxed and another kept strips the items that break the kept rule with a metadata converter, the tool for policy about single items. Finer control is an addition to the enum |
| Only `plan` reads it | The plan resolves each item to a layout or to a finding, and the two `encode` modules render what the plan resolved. So the query and the write cannot disagree about a rule |
| `Subject::Setting("conformance")` is never produced | Like `limits`, the setting is never the thing a finding is about |

#### The test `Lenient` applies

`Lenient` relaxes a rule for an item exactly when the three conditions below hold, and **it
departs from the specification only where `Strict` reports a loss.** Where a conforming form
holds the item (a `HIERARCH` record for a lower-case name), both values write that form. A
document whose `Strict` plan has no finding that names the setting is the same bytes under both.

| Condition | Meaning |
| --- | --- |
| A specification is the only reason the item is not written | The target has a form that carries the item as stated |
| The reader reads that form back as stated | The same tuple for a keyword, the same id, type, value, format and comment for a property, the same accessor value for an attribute, floats by bit pattern. This is the admission rule applied per item. Each rule below gives the predicate as the reader function that satisfies it. The predicates are part of the contract, and *The lenient predicates are the reader's* grades them against the reader itself |
| The item is not writer-owned | Structure follows the writer's own rules under both values. `INHERIT = T` is the one owned card the setting reaches, by a rule of its own, and where the setting decides, its `Strict` finding has cause `Conformance` (§ Rules the setting moves) |

#### Findings and their wording

The setting accounts for one cause and one effect of § The losslessness query → Findings.
`Cause::Conformance` marks an item that the specification does not allow as stated and that the
reader reads back, under both values. `Effect::NonConforming` marks such an item written that
way, under `Lenient` only, and `Display` words it `written, non-conforming`. `Cause::TargetFormat`
is left with what no setting changes, so a caller can ask the report which losses the setting lifts.
One `Conformance` finding has no `NonConforming` counterpart: that of an `INHERIT = T` which
`Lenient` carries, whose output conforms (§ Rules the setting moves).

| Setting | Effect of a `Conformance` finding | `is_refused()` | `metadata_lossless()` | `is_conforming()` | Shape of `detail()` |
| --- | --- | --- | --- | --- | --- |
| `Strict` | `NotWritten`, for the item or the part named | | false | true | ``<what was found> (<FITS 4.0 or XISF 1.0> §<section>); set `WriteOptions::conformance` to `Conformance::Lenient` to write it as given`` |
| `Strict` | `Refused`, for the image attributes of the fourth table below | true | false | true | ``<what was found> (<specification> §<section>); <the other correction>, or set `WriteOptions::conformance` to `Conformance::Lenient` to write <what lenient writes>``. Both corrections are named because both exist: ``state a range, or set … to write the image without one`` |
| `Lenient` | `NonConforming` | | not affected | false | ``<what was found> (<specification> §<section>); written as given because `WriteOptions::conformance` is `Conformance::Lenient` `` |

| Rule | Reason, and what follows |
| --- | --- |
| A `NonConforming` finding never counts against losslessness | `metadata_lossless()` is defined on a reread through this crate's reader, and the item rereads as stated. A `Lenient` copy of a non-conforming source can be lossless and not conforming, and a `Strict` copy of it conforming and not lossless. `require_lossless` reads only losslessness |
| `is_conforming()` is on `WriteReport` alone and covers the rules of this section, nothing wider | No opener depends on it, so `WritePlan` does not forward it. Text the plan does not check (§ Deliberate departures from the specifications) can break a specification under either value with no finding |
| A refusal with cause `Conformance` has the class `Unsupported` | A value read from a file can cause it, so it is a skip (§ Errors → The class of a refused plan) |
| Conformance is a second axis, and an item has at most one finding on each | Under `Lenient`, an item written outside the specification has one `NonConforming` finding, for the first rule it breaks in rule order. When the item also has a difference finding, the `NonConforming` finding comes directly after it: a comment holding `é` and trailing blanks is `Altered` for the blanks and `NonConforming` for the character. The report stays linear in what was described |
| A rule no setting lifts outranks a rule the setting lifts, at equal severity (the tiers of § Errors → Write validation order) | The message has to stay true: a `Strict` finding names the setting only when `Lenient` writes the item or part the finding names |
| Each `detail()` is a string literal chosen by the rule, built with `concat!` from two constants: the setting and the value by path, in backticks, as a caller types them | A finding still allocates nothing, and an error that quotes a first finding carries the same sentence (§ Errors → The text of an error) |
| Texts are not an interface, with one exception that is a requirement and has a test | The `detail()` of every `Strict` finding with cause `Conformance` contains both constants. The test that asserts it reads the field and names the variant, so a rename that leaves the message behind does not compile |

#### Rules the setting moves

These four tables, with the rule that closes this section, are the inventory. In every row the
`Strict` finding has cause `Conformance` and the effect shown. The `Lenient` finding is
`NonConforming`, `Conformance`, with the item written in the form shown; § Writing FITS and
§ Writing XISF give its bytes. "Reader" is what makes that form reread as stated. Sections are
FITS Standard 4.0 in the first table and XISF 1.0 in the others, except where marked. §11.6
holds a `FITSKeyword` to the FITS rules, so rules of the first table appear again in the second.
Under `Strict` an attribute outside its rules refuses the plan, where a keyword or property is
left out, because leaving an attribute out changes what the image is said to be.

| FITS target: a keyword | Section | `Strict` | Reader | `Lenient` writes |
| --- | --- | --- | --- | --- |
| A reserved indexed root with a zero or zero-led counter (`NAXIS01`, `NAXIS0`, `PTYPE01`, `PV1_01`). `PV1_0` is not one: the parameter index of `PVi_m` and `PSi_m` runs from 0 | §4.1.2.1, §8.2 | `NotWritten` | Structural keywords are looked up by exact name (`structural_value`), so the card is text | The card |
| `BLOCKED` in an extension; `PTYPEn`, `PSCALn`, `PZEROn`; `GROUPS` with any value but the logical `T`; the table keywords; the tile-compression set; `TIMEOFFS`, `TIMEDEL`, `TIMEPIXR`; `BLANK` with an integer value beside negative `BITPIX` | §7.1.2, §6, §7.2, §7.3, §10, §9.4, §4.4.2.5 | `NotWritten` | None has a meaning in an image HDU: `ZIMAGE` is consulted only on a `BINTABLE` (`is_image_position`), and `BLANK` is lexed and applied to no sample (`first_fault`) | The card |
| A reserved keyword whose kind or text is not of the type its definition gives: `OBJECT = 42`, `DATAMAX = 'n/a'`, a quoted `BLANK`, commentary named `EXTNAME` | §4.4.2, §7.1.2 | `NotWritten` | The tuple is reported verbatim, and a structural keyword is read only when it is not a string (`structural_value`) | The card as stated |
| A valued keyword whose name is outside §4.1.2.1 and which the `HIERARCH` record does not hold: the name has `=` or a run of blanks, or the record is too short for the value | §4.1.2.1 | `NotWritten` | The name field is checked for 0x20 to 0x7E, trimmed, and reported verbatim (`fold_cards`) | The name in bytes 1 to 8, when it is at most eight characters, begins and ends with a non-blank, and is not `END` or `CONTINUE`. This is a fallback: a name a `HIERARCH` record holds is written that way under both values, since the 4.0 grammar reads the record as commentary and the output conforms |
| A commentary keyword under a name outside §4.1.2.1 | §4.1.2.1 | `NotWritten` | The same, for a record with no value indicator | The same form, under the same condition |
| A non-string value that is not a §4.2 value (`1.0e-5`, an unquoted date) | §4.2 | `NotWritten` | An unquoted value field is reported as its trimmed text (`parse_value`) | The text, when the reader's own split of the record as laid out returns the same value, outer blanks apart, and the same comment (`split_value_comment`); the comment alone is `NotWritten`, `TargetFormat`, when it is what breaks the split |
| A character outside 0x20 to 0x7E in the comment of a valued keyword | §3.2, §4.1.2.3 | `NotWritten`, for the comment alone | Comments are decoded as UTF-8, lossily, and trimmed (`comment_text`), so well-formed UTF-8 rereads. A source comment in Latin-1 was reported with U+FFFD and the copy holds U+FFFD: the same tuple | The comment as UTF-8. Room in a record is counted in bytes |
| A character outside 0x20 to 0x7E in commentary text | §3.2, §4.1.2.3 | `NotWritten` | The same decoding, trimmed at the end (`trim_end_lossy`) | The text as UTF-8. A split never falls inside a character |
| A string under a keyword the standard defines that needs a chain, for its length or to carry its comment | §4.2.1.2 | `NotWritten`, for the comment alone when the string fits without it | A chain is folded under any name: a string ending in `&` opens one whatever the keyword (`fold_cards`) | A `CONTINUE` chain |
| A string too long for the one `HIERARCH` record | §4.2.1.2 | `NotWritten` | The same: a `HIERARCH` record goes through the same fold | A `CONTINUE` chain after the `HIERARCH` record |
| A commentary keyword named `CONTINUE`: an orphaned record | §4.2.1.2, read strictly (§ Deliberate departures from the specifications) | `NotWritten` | An orphan is reported as commentary under that name, text from byte 9 (`fold_cards`) | The record, where it stays an orphan. After the last record of a string keyword whose value, as the reader assembles it from the records laid out, ends in `&` (`continuable`), a `CONTINUE` whose text begins with a quoted string is a continuation to the reader, and in that position it is `NotWritten`, `TargetFormat` under both values. The plan decides on the records as laid out, since a card the writer owns can move |

| XISF target: a keyword | Section | `Strict` | Reader | `Lenient` writes |
| --- | --- | --- | --- | --- |
| A name outside `[A-Z0-9_-]{1,8}`: longer, lower case, with blanks (a name folded from `HIERARCH`) | §11.6.1 | `NotWritten` | `name` is trimmed of ASCII blanks and reported verbatim; only the `HIERARCH` and `CONTINUE` spellings are folded (`read_keyword`) | `name` as stated |
| A reserved indexed root with a zero or zero-led counter (`NAXIS01`, `NAXIS0`, `PTYPE01`, `PV1_01`), by the rule of the FITS table, under which `PV1_0` is not one | §11.6.1, FITS §4.1.2.1, §8.2 | `NotWritten` | The same | `name` as stated |
| Blank-named commentary | §11.6.1 | `NotWritten` | An empty `name` with an empty `value` is commentary, by the rule that covers `COMMENT` and `HISTORY` (§ Amendments to the library design document) | `name=""`, `value=""`, the text in `comment` |
| A character outside 0x20 to 0x7E in the name or the value | §11.6, FITS §3.2 | `NotWritten` | No character rule is applied to any of the three attributes | The attribute as stated, escaped by § Writing XISF → The XML header |
| The same in the comment, or in commentary text | §11.6, FITS §3.2 | `NotWritten`, for the comment alone; for the record when it is commentary | The same | The same |
| A non-string value that is not a FITS value | §11.6, FITS §4.2 | `NotWritten` | An unquoted `value` is reported as its trimmed text (`fold_records`) | `value` as stated |
| `COMMENT` or `HISTORY` with a value that is not empty, the null string `''` included | §11.6.1 | `NotWritten` | Reported as the valued tuple it is; only an empty value (a `value` attribute that is absent, empty or ASCII blanks only) makes the keyword commentary | Both attributes as stated |
| A commentary keyword named `CONTINUE` | FITS §4.2.1.2 | `NotWritten` | An element named `CONTINUE` whose `value` is not a quoted string is an orphan, reported as commentary with the `comment` text (`fold_records`) | `name="CONTINUE"`, `value=""`, the text in `comment`. An empty value continues nothing, in any position |

| XISF target: a property | Section | `Strict` | `Lenient` writes. The reader reports identifier, type name and value text verbatim and validates none (`read_property`), takes every `Property` child of `Metadata`, and returns a block's bytes whatever its declared type |
| --- | --- | --- | --- |
| A document property whose identifier is outside the `XISF:` namespace | §11.4 | `NotWritten` | The property under `Metadata` |
| An identifier §11.4.2 defines, stated with another type | §11.4.2 | `NotWritten` | The property as stated |
| An identifier §11.5.3 defines, stated with another type | §11.5.3 | `NotWritten` | The property as stated |
| An identifier outside the §8.4.1 pattern | §8.4.1 | `NotWritten` | The property as stated |
| A repeated identifier on one object | §8.4.1 | `NotWritten`, for each occurrence after the first | Every occurrence. The finding is on each one after the first |
| Scalar or complex value text outside the §8.3 grammar or the range of its type | §11.1.4, §11.1.5 | `NotWritten` | The `value` attribute as stated |
| A vector or matrix type with a text value | §11.1.8, §11.1.9 | `NotWritten` | A `value` attribute, which is where the reader finds a text value for any type |
| Raw bytes under a scalar, complex or `TimePoint` type | §11.1.4, §11.1.5, §11.1.7 | `NotWritten` | A block with no dimension attribute. The reader reports such an element as a block and returns its bytes, so a file that holds one copies whole |
| A `String` block that is not UTF-8, or holds the byte 0x00 | §8.4.4.3 | `NotWritten` | The bytes as given |
| A zero-length block under a type that is not a vector or matrix | §10 | `NotWritten` | The empty inline block of § Writing XISF → Properties, wherever `location` would put a block |
| A type name the specification does not define, `PropertyType::Other` | §8.4.4 | `NotWritten` | The name verbatim, with its text value, or with its block and the dimension attributes its `BlockDimensions` states |
| Members of an `AstrometricSolution:` namespace on an object where another member is not written | §11.5.3.7.8 | `NotWritten`: one finding per object, `Subject::Properties`, covering every member that has no finding of its own | The members that can be written; the same one finding, `NonConforming` |

| XISF target: an image attribute or element | Section | `Strict` | Reader | `Lenient` writes |
| --- | --- | --- | --- | --- |
| A float image with no `bounds` | §11.5.1, §8.5.5 | `Refused` | A missing or unusable range is not a decline: the header reports `Bounds::Unavailable(InvalidDeclared)` and native samples decode (`read_bounds`) | The image with no `bounds` attribute. The writer still picks no range. When the source declared a range the reader could not use, a reread of the written image gives the report the source's header gave, so such an image has this finding and no other. On an integer image the reread differs, and the `NotWritten`, `ValueUnavailable` finding of § The API → The input model stands under both values |
| `colorSpace="RGB"` on fewer than three channels | §8.5.1, §11.5.2 | `Refused` | The colour space is never compared with the channel count (`read_color_space`) | The attribute |
| `imageType` outside Table 12; `orientation` outside its eight spellings; a `Resolution` unit that is neither `inch` nor `cm` | §11.5.1, §11.5.2, §11.11.2 | `Refused` | Each is classified into an `Other` variant that carries the text (`classify`) | The text. A value is judged by its spelling, never by its variant: `ImageType::Other("Light")` writes `imageType="Light"`, which conforms |
| `id` outside its pattern; `uuid` not a canonical version 4 UUID in lower case, tested on its layout, its version digit and its variant digit | §11.5.2 | `Refused` | Both are reported as the attribute's text | The text |
| `id` repeated within the unit | §11.5.2 | `Refused`, on each image after the first | No value is compared across images | Every occurrence. The finding is on each image after the first |
| A `ColorFilterArray` whose pattern is not its width times its height, holds a character outside the §11.10.1 alphabet, or has a zero dimension | §11.10.1 | `Refused` | The element needs its three attributes and two unsigned integers and nothing more (`built_cfa`) | The element as stated |
| A non-finite value the reader accepts: `+Inf` in `offset` or `Resolution`; an infinity or a NaN in `DisplayFunction` | §8.3.3 admits the spellings and the schema's float pattern does not | `Refused` | `parse_float` reads `+Inf`, `-Inf`, `NaN` and `-nan`; `read_offset` and `read_resolution` decline only a NaN or a sign the attribute forbids, and `read_display_function` declines nothing that parses | `+Inf`, `-Inf`, `NaN` or `-nan`, for a value whose bits are the ones the parser returns for that spelling |

**One rule moves with the setting and is in no table, because its output conforms.** A
caller's `INHERIT = T` is carried under `Lenient` wherever § Writing FITS → HDU layout shows
that this crate's reader applies nothing through it that the document does not state. There the
card has no finding, so `is_conforming()` holds. Under `Strict` the same card is `NotWritten`,
`Conformance`, worded as every `Strict` finding of that cause is. `Strict` output is for any
software, and what the card makes an extension mean depends on a convention outside the standard
(Appendix K). Where `Lenient` would not carry the card, it is `NotWritten`, `WriterOwned` under
both values, and no setting lifts it.

#### Rules the setting does not move

Each of these is the same under both values. The table is the first group: what `Lenient` cannot
write because the reader would not read it back as stated. Writer-owned structure is a second group,
which the setting reaches in one card, an `INHERIT = T` that `Lenient` carries (§ Writing FITS →
Writer-owned keywords; § Writing XISF → The `Metadata` element, → Keywords). A third group is no
conformance rule: what the target has no form for, and every finding with cause `Invalid`, `Build`,
`ValueUnavailable`, `ReaderLimits`, `Converter` or `Declined`. The readings of § Deliberate
departures from the specifications are written under both values and are never `NonConforming`:
under the reading taken, the output conforms. Its `INHERIT` row is the card above, carried under
`Lenient` alone.

| Item | Outcome under both values | Why |
| --- | --- | --- |
| FITS: a character outside 0x20 to 0x7E in a name or a value | `NotWritten`, `TargetFormat` | The reader refuses the whole header as `Malformed` (`check_ascii`) |
| FITS: `GROUPS` with the logical value `T`; the first `BLANK` of an image's keywords, when it is not a string and `lex_integer` does not read it | `NotWritten`, `TargetFormat` | The reader declines the image position (`first_fault`). It consults that `BLANK` alone, so a later one is an ordinary keyword |
| FITS: a keyword named `END`; a keyword named `CONTINUE` that is not commentary | `NotWritten`, `WriterOwned` | The first ends the header. The second rereads as commentary or as part of the string before it |
| FITS: a name longer than eight characters that does not fold back from a `HIERARCH` record; commentary under such a name; commentary named `HIERARCH` with `=` after any character other than the space | `NotWritten`, `TargetFormat` | No record gives the reader that name, or the reader refuses the header |
| FITS: a non-string value the reader's split would cut or read as a string; commentary text opening with `= ` under a name that is not commentary by name | `NotWritten`, `TargetFormat` | The reread is another tuple |
| FITS: `COMMENT`, `HISTORY` or the blank name with a non-empty value | Written in the valued layout, `Altered`, `TargetFormat` | The reader reports a record under those names as commentary whatever follows the name |
| XISF: text outside the XML 1.0 `Char` production, anywhere | `NotWritten`, `TargetFormat`; `Refused` in an attribute of the image | No XML document holds it |
| XISF: a keyword the reader folds into another name: a name that is `HIERARCH`, ASCII whitespace, then at least one other character; or the name `HIERARCH` with a rendered `value` that holds `=` with no quote before it and a non-blank before it (`hierarch`). A non-string value the reader reads as a string: one that opens, after leading blanks, with a quote that is later closed, whatever follows the closing quote (`quoted_content`) | `NotWritten`, `TargetFormat` | The reread is another keyword, or another kind and value |
| XISF: a commentary keyword under a name other than `COMMENT`, `HISTORY`, `CONTINUE` or the empty name | Written with an empty value, `Altered`, `TargetFormat` | The reread reports kind `Other` |
| XISF: `COMMENT`, `HISTORY` or the empty name with kind `Other` and a value that is empty or ASCII blanks only | Written with its `value` as stated, `Altered`, `TargetFormat` | The reread reports `Commentary` |
| XISF: `colorSpace` of `CIELab`; a negative or NaN `offset`; a `Resolution` value that is zero, negative or NaN; a NaN whose bits no spelling returns | `Refused`, `TargetFormat` | The reader declines the position, or cannot return the value |
| XISF: raw bytes whose dimension kind does not fit the type, or whose length is not dimensions times item size | `NotWritten`, `Invalid` | The reader's fetch refuses such a block as `Malformed`, so only caller code can build one |
| Both: text that is not in the form the reader reports (blanks the reader trims: at the end of a string value, at both ends of a non-string value, on an XISF target at both ends of a name, and on a FITS target at the end of commentary text and at both ends of a comment) | `Altered`, `TargetFormat` | The reader trims it. The rule follows each reader exactly: the XISF reader does not trim a `comment`, so outer blanks in a comment are no finding on an XISF target, and the FITS reader keeps the trailing blanks of a string whose comment is carried by `CONTINUE  ''`, so that string has no finding on a FITS target (§ Writing FITS → Card rendering) |

#### Same-format copies under `Lenient`

**The guarantee.** Take a file the reader accepts, a document built from its headers with
`Document::from_header` or `push_header`, every `PropertyValue::Block` replaced by its fetched
bytes, the same target format, `Conformance::Lenient`, no converter, and limits that admit the
output. The plan is not refused, and every keyword, property and attribute the document holds
is written and rereads as stated, except in the cases below. Each is a finding, with the effect
and cause its row gives, save the last row, which the writer is never handed.
"Accepts" is per image position: a position the reader declines has no description to copy.
Everything else such a copy can meet is in the tables of § Rules the setting moves. Across
formats the same rules apply by target, but without the guarantee. Only a same-format source
settles, by existing, that the format can hold the item.

| Still not carried | Why |
| --- | --- |
| FITS: `CHECKSUM` and `DATASUM` as the source stated them; a structural card that disagrees with the image as the reader reports it (`NAXIS = 3` with `NAXIS3 = 1`, `EXTEND = F` beside extensions) | Structure. The sums are false for a rewritten HDU, and geometry comes from the description. The sums are a `Note`, `WriterOwned`. A card that disagrees is `Altered`, `WriterOwned`, or `NotWritten`, `WriterOwned` where its name has no card (§ Writing FITS → Writer-owned keywords) |
| FITS: `INHERIT = T` in a primary header, or in an extension where a card of the first image would reach the image through it | § Writing FITS → HDU layout has the condition. The card is defined for an extension (§4.4.2.6) and gates nothing in a primary. In an extension the condition fails on a copy when the first image holds a `ROWORDER` the extension lacks, or when `FitsLayout` puts an image where the source had a data-less primary. Each HDU is written with its own scaling pair, so the pixel meaning is kept and what a reread loses is the card: `NotWritten`, `WriterOwned` |
| FITS: the comment of a mandatory card, when it is longer than fixed format leaves room for | The source placed the value outside the standard's columns. The writer does not, under either value. The comment alone is `NotWritten`, `TargetFormat` |
| FITS: a comment that holds U+FFFD and fits no record as UTF-8; commentary text that holds it and is split | Each byte the reader could not decode became a three-byte character. The format has room for the bytes the source held and not for what the reader made of them. The comment alone is `NotWritten`, `TargetFormat`; the split commentary is `Altered`, `TargetFormat` |
| FITS: an orphaned `CONTINUE` that the output's record order would turn into a continuation | `NotWritten`, `TargetFormat`. Reachable only when a card the writer owns stood between the two records in the source |
| FITS: `GROUPS` with the logical value `T`, in a primary without data or behind another `GROUPS`; in a primary without data, a first `BLANK` that is neither a string nor an integer `lex_integer` reads | `NotWritten`, `TargetFormat`, by the rule of § Keywords never written. The reader declines an image position for either card, but a primary without data is no position, and of several `GROUPS` the reader consults the first alone |
| FITS and XISF: a string value ending in a blank, which the source kept through a chain, where the output ends the string with that blank in its last record or in its one element | `Altered`, `TargetFormat`. Trailing blanks are not significant (§4.2.1.1), and the reader keeps them only where a `&` followed. On a FITS target the blank rereads when the keyword's comment is carried by `CONTINUE  ''`, and then there is no finding |
| XISF: a `COMMENT`, `HISTORY` or empty-named keyword whose value is ASCII white space and not the space alone, such as a tab | `Altered`, `TargetFormat`. The reader takes only an absent, empty or space-filled value as empty, so it reports kind `Other`, with the value trimmed to nothing. The copy states that empty value, which rereads as `Commentary` with the same text in `comment` |
| XISF: `CHECKSUM` and `DATASUM` keywords | `Note`, `WriterOwned`. They describe the bytes of a FITS HDU, which the unit does not have |
| XISF: the generated `Metadata` properties | `Note`, `WriterOwned`. They describe this header, and the source's describe another |
| XISF: a property whose value the reader could not hand over: a `url(...)` or `path(...)` location, a block declaration the reader cannot read, a block past its cap, a block already passed on a sequential source | `NotWritten`, `ValueUnavailable`: there are no bytes to write. A seekable source under limits that admit the blocks has only the first two cases |
| XISF: a declared `bounds` the reader could not use, on an integer image | `NotWritten`, `ValueUnavailable`. The header does not carry the declared text |
| XISF: text holding a character outside the XML 1.0 `Char` production, which the reader accepted from a header that is not well-formed XML | `NotWritten`, `TargetFormat`. No XML document holds the character, not even as a reference, so the source's existence settles nothing here. The reader reports what it accepted, and only the item holding the character is left out. In an attribute of the image the plan is `Refused`, `TargetFormat` instead, as § Rules the setting does not move has it, and the copy is not written |
| Either: what the reader never surfaces | No finding. § Format support matrix lists the set. The writer is never handed it |

### Errors

The writer adds no variant to `Error` and no second error type. A caller has the same three
moves with a writer as with a reader, and `decline_class()` answers as it does on the read side.
A batch tool therefore runs one skip path over both a declined read and a refused write. A
`Refused` or `Lossy` variant carrying the report was rejected: its move is the skip, the caller
already holds the report with the plan, and the variant would exist, unreachable, in a build
without `write`.

| Variant | Meaning on the write side | Caller's move |
| --- | --- | --- |
| `Io` | The sink failed (a write, a flush, a seek, `stream_position`) or did not write where it was told, `create` could not open the file, the allocator refused a buffer the write needs or an allocation libzstd asked for, the libzstd context could not be created, or an internal check failed | abort: the next frame will probably fail too |
| `Unsupported` | This write cannot take this document: the target has no form for it, its specification forbids it under `Strict`, this build lacks the feature, or a sample converter declined the image. Also `require_lossless` on a plan with any loss | skip this frame |
| `LimitExceeded` | A setting the caller named puts the output past `WriteOptions::limits`: an embedded block or inline property blocks past `xml_header_bytes`, a stated subblock size past `subblock_count`. Also the class of a declined reader position, relayed by the header constructors | skip this frame, or raise the cap |
| `InvalidRequest` | The call is wrong: an empty document, a setting of the other format or one ill formed in itself, a statement only caller code can make, attached code that broke its contract, samples of the wrong type, count or order, `finish` on an incomplete image, any call on a poisoned writer. Never a consequence of what a file holds | fix the call |
| `Malformed`, `ChecksumMismatch` | No writer source. They appear only as the class of a declined reader position, relayed unchanged by `ImageSpec::from_header`, `Document::from_header` and `push_header` | skip, as for the read that would have raised it |

#### The class of a refused plan

**The class of a refused plan is the class of its first `Refused` finding**, in the order
§ Write validation order fixes. The rule takes the first finding, not the worst or the most
specific, because only an order makes a document with two faults report one class every time.

| `Cause` of the first `Refused` finding | Class | Why |
| --- | --- | --- |
| `TargetFormat`, `Conformance`, `Build`, `Declined` | `Unsupported` | A value a reader can report causes the first two: `Conformance` where a specification forbids it, `TargetFormat` where the format has no form for it. A frame with no usable range causes `Declined`. Each is a skip |
| `ReaderLimits` | `LimitExceeded` | The class the library design gives a cap |
| `Invalid`, `Converter` | `InvalidRequest` | Given only to what no value from a `Header` can state: the empty document, a setting, `U16`, `U32` or `U64` samples beside a scaling other than (1, 0), attached code that broke its contract. Raw bytes that contradict their dimensions are `Invalid` too, and are left out without refusing |

`WriterOwned` and `ValueUnavailable` never refuse. The cause follows who can make the statement,
because **`InvalidRequest` never depends on what a file holds**. A batch tool aborts on
`InvalidRequest`. Yet a document built from a file can be ill formed for a target (the reader
decodes an XISF image declaring `colorSpace="RGB"` on one channel), and one odd input must not
stop a batch as a program bug on the one-call path. The price is that a caller who hand-builds
`Rgb` on one channel is told "this frame cannot be written", where "fix the call" was more exact.
In exchange, the reader's skip test is right on every write path
(*A file never causes `InvalidRequest`*).

#### The text of an error

Every variant but `Io` carries a reason naming the call or the item, what was expected and what was
found. Texts are not API, and tests assert classes. Two texts are exceptions on both counts, being
fixed and asserted by tests: the conformance constants and the message of a failed internal check.
The error of a refused plan and the error of `require_lossless` each end with counts of the
refusals and losses they do not quote. A log line from the one-call path, where the caller holds
no plan, therefore says that the report holds more than the line shows. Structure is read from the
report, never out of a text.

| Raised by | Form | Example |
| --- | --- | --- |
| Construction | `<call>: <what>; expected <rule>` | `invalid request: ImageSpec::new: width is 0; every axis must be at least 1` |
| A refused plan | `cannot write <FORMAT>: <first refusal as its Finding displays>; <n> more refusals and <m> losses are in the report`. With the format's feature off, the reader's own wording: ``this build has the `xisf` feature disabled`` | `unsupported: cannot write XISF: image 0: samples: refused (target format): Int16 with BZERO = 0 has no XISF sample format; 0 more refusals and 3 losses are in the report` |
| `require_lossless` | `writing <FORMAT> is not lossless: <first loss>; <n> more losses are in the report`. Under `Strict`, the loss count of this form and of the one above gains a clause when the clause applies, ``, 7 of which `WriteOptions::conformance` set to `Conformance::Lenient` writes``. The number counts the losses with cause `Conformance`. The line then names the setting even when the first loss is one the setting does not lift | `unsupported: writing FITS is not lossless: image 0: property Instrument:Telescope:Name #7: not written (target format): FITS has no property surface; 41 more losses are in the report` |
| The writer | `<call>: <found>; expected <planned>`; a fixed text from a poisoned writer | `invalid request: write_at: offset 4096 is not the next sample of image 0 in Planar order; expected 2048`; `invalid request: this writer failed earlier and cannot continue` |
| Allocation | `std::io::ErrorKind::OutOfMemory`, with the size and what it was for | `i/o error: 2147483648 bytes for the shuffle buffer of image 0 could not be allocated` |

#### A failed internal check

The writer's own arithmetic is argued to be closed. Behind each argument is an internal check that
runs in release builds, before the bytes it protects. It runs in release builds because a
`debug_assert` is absent from the build a consumer ships, and a wrong argument costs a file that
states one thing and holds another. No correct build fails a check, so each check is graded by a
`#[cfg(test)]` unit test in `src/write/writer.rs`. The test uses a writer built through a private
constructor from a plan with one field overwritten: a reservation shortened, a bound lowered. No
test-only public item and no feature exists for it. A failed check returns one line in this form,
after the `i/o error: ` that `Error`'s `Display` adds:

```text
astroframe internal check failed: <check>: <observed>. This is a defect in astroframe, not in the calling program, its data or the sink. The output is incomplete and must be discarded. Please report it at https://github.com/macourteau/astroframe-rs/issues and paste this message whole. It carries what the report needs: astroframe <version>; features <features>; <arch>-<os>, <bits>-bit; target <FORMAT>; options <options>; sink <sink>, supply <supply>; images <images>. Do not add pixel data, the input or output file, or any keyword, property or attribute text: they can carry observatory coordinates.
```

| Decision | Reason |
| --- | --- |
| A failed check returns `Error::Io(std::io::Error::other(message))` and poisons the writer | The move that fits is the abort: the output is not to be trusted and the next frame is likely to meet the same defect. `InvalidRequest` would tell the caller to fix a call that is correct, and a skip class would let a batch run on past a defect in the library |
| The writer returns where the reader panics | The reader panics on a decoder-internal invariant because the only error it could return there is a skip class, which a caller's documented skip would absorb. Nothing absorbs `Io`: a batch loop that follows the error table stops on it, and the text names the crate. A returned error keeps the no-panic contract and leaves the caller's cleanup on its ordinary path (the temporary file is removed, the rename does not happen). The fuzz oracle fails on an `Io` from a sink that did not fail, so a fuzzer finds the defect as surely as it finds a panic. The reader keeps its panics, which its tests and the library design pin. `docs/intentional-patterns.md` records the difference in both directions so that neither is "corrected" to match the other |
| The message carries the facts and asks for one thing: itself, whole | Whoever meets this error is running someone's batch tool and does not know which features the build has. A request for a list would get a report without it |
| The exclusion of caller data is structural | The message is formatted from one private value that holds integers and enumerations and has no field of text taken from the document, the options or a path. A later edit cannot leak a keyword without first adding a text field to that type, which is what a review looks for |

| Part | Content |
| --- | --- |
| `<check>` | A fixed name a report can be searched by. `xisf-header-reservation`: the rendered header fits the header reservation. The comparison is made before the seek to the recorded start, so a header that would not fit is never written over the first block and the file keeps its zero signature. `xisf-layout-convergence`: the header length and first block position reach the fixed point, before the header is written. `subblock-growth`: a stored subblock is no longer than its input, before it is placed. `position-overflow`: a position or size the plan bounded computes without overflow, before the bytes at it are written |
| `<observed>` | The numbers the check compared, and nothing else: `the rendered header is 10432 bytes and the reservation is 10400` |
| `<version>`, `<features>`, `<arch>-<os>`, `<bits>` | `CARGO_PKG_VERSION`; the enabled features of this crate, in manifest order; `std::env::consts::ARCH` and `OS`, and the pointer width, since size arithmetic is where these checks live |
| `<FORMAT>`, `<sink>`, `<supply>` | `FITS` or `XISF`; `sequential` or `seekable`; `whole` or `runs`, and `not started` for a check that fails in an opener |
| `<options>` | Every `WriteOptions` field that is an enumeration, a number or a flag, as `name=value` in declaration order, `conformance` among them. A field that holds caller text or a time is `set` or `unset`, and `limits` is `default` or `custom`. Then `metadata-converters=<n>`, `sample-converters=<n>`, and `observer=attached` or `observer=none` |
| `<images>` | The image count, then for each image its width, height and channel count, its supplied and stored formats, its pixel storage and feed order, and how many keywords and properties it holds: `2: 6248x4176x1 U16>I16 planar planar 212kw 0pr; …`. Sixteen images at most, then a count of the rest |
| The address | Built from `CARGO_PKG_REPOSITORY`, so the manifest is its one home |
| Never present, and what the reporter is asked not to add | Anything that comes from a file or from the caller's own text: sample values or any statistic of them; keyword names, values and comments; property identifiers, values, formats and comments; attribute values (`id`, `uuid`, `bounds`, `offset`, a CFA pattern or name, resolution, display function, the scaling pair); `creator_application`, `creator_os`, the creation time and the name of any converter; file names and paths. Observatory coordinates live in keywords and properties, a frame's file name often holds a target and a date, and the output file, the natural thing to attach, holds all of them |

#### Write validation order

**This is the single normative home of the write validation order.** Nothing is checked at two of
its three stations, and nothing after station 2 can discover that the target cannot hold the data.
The findings of a plan appear in this order, and the class of a refused plan follows from it.
Reordering a step is therefore an observable change (§ Operations → Versioning of written output).
Each step has one test that trips it alone, named for it, in `tests/write_validation.rs`.

**Station 1, the description.** Checks that need no target. Failure is an `Err` at the call and
no description exists afterwards. The constructors of `Keyword`, `Property` and `BlockBytes`
validate nothing and cannot fail: what they hold is judged at station 2.

| Call | Refuses | Class |
| --- | --- | --- |
| `ImageSpec::new` | A zero axis; a sample count that does not fit `usize`; a byte count that does not fit `u64`. Checked in that order, in `u64`, before anything is stored. On a 32-bit target the `usize` check binds at 2^32 samples whatever the sink and supply, because `sample_count()` and `write_at` speak `usize` as `Chunk::range()` does | `InvalidRequest`, where the reader's narrowing is `LimitExceeded`: the reader narrows a file's statement, and here the statement is the caller's own |
| `ImageSpec::with_fits_scaling`; `with_sample_format` | A non-finite value, where `bscale == 0` is accepted because the reader reports it; a byte count at the stated format that does not fit `u64` | `InvalidRequest` |
| `SampleRange::new` | The reader's rule on the range, through the reader's own constructor, which returns `None` | no range exists to assign |
| `ImageSpec::from_header`, `Document::from_header`, `Document::push_header` | A declined position; for `push_header`, a header whose document scope is another source's | the decline's class; `InvalidRequest` |

**Station 2, `plan`.** The only place that decides whether something can be written. Every
step runs to its end and appends findings. Only step 1 stops the walk: it leaves nothing to examine.

| Step | Checked | Finding | Class if first |
| --- | --- | --- | --- |
| 1a | The document holds no image | `Refused`, `Invalid`, `Document` | `InvalidRequest` |
| 1b | The target format's feature is off | `Refused`, `Build`, `Setting("format")` | `Unsupported` |
| 2a | A setting of the other format at any value but its default, in field order | `Refused`, `Invalid`, `Setting` | `InvalidRequest` |
| 2b | A feature the build lacks: a `checksum` without the `checksum` feature; `Codec::Zstd` without `libzstd` | `Refused`, `Build`, `Setting` | `Unsupported` |
| 2c | A setting ill formed in itself: a level outside the codec's range, or any level with `Codec::Lz4`; `Subblocks::Bytes(0)` or above 2^30; `creator_application` or `creator_os` empty or holding a character outside `Char`; a `creation_time` outside years 0000 to 9999, or none on a target without a clock | `Refused`, `Invalid`, `Setting` | `InvalidRequest` |
| 3a | Each metadata converter, in attachment order: every change recorded under its name; a changed image count, or an image whose private facts differ | `Converted`; `Refused`, `Converter`, `Document` | `InvalidRequest` |
| 3b | Each image, in document order, offered to the sample converters: a `map` whose input type is not the image's format; a `decline`; a conversion, recorded under the converter's name as the change of samples, the change of `bounds`, then each copy of `BITPIX`, `BSCALE`, `BZERO` and `BLANK` it removes from the image's keyword list or replaces there, in list order | `Refused`, `Converter`, `Samples`; `Refused`, `Declined`, `Samples`; `Converted`, with `Samples`, `Attribute("bounds")` and `Keyword` | `InvalidRequest`; `Unsupported` |
| 4a | The once-per-document notes, in this order. On either target: a left-out array-describing primary list (§ The API → The input model). On a FITS target: the `Subject::Document` note of § Writing FITS → HDU layout that applies, of which a plan has at most one; then the `fits_checksum` note (§ Writing FITS → `CHECKSUM` and `DATASUM`). On an XISF target: document keywords written under every image; a keyword with no comment; properties at both scopes (the equivalences of § The losslessness query → What lossless means, per category); then each generated `Metadata` property with no counterpart in the document, in the order of the table of § Writing XISF → The `Metadata` element. Then the document keywords in list order, by the rule tiers below | `Note`, with `Document`, or `Setting("fits_checksum")` for that note; per rule | none refuses |
| 4b | The document properties, in list order, by the rule tiers | per rule | none refuses |
| 4c | `id` unique across the unit, XISF target (§11.5.2) | `Refused`, `Conformance`, `Attribute` on each later image; `NonConforming` under `Lenient` | `Unsupported` |
| 5.1 | Per image, document order: the sample encoding of the written format (§ Sample encoding) | `Refused`, `TargetFormat`, `Samples`; `Refused`, `Invalid`, `Samples` for `U16`, `U32` or `U64` samples beside a scaling other than (1, 0), on either target | per cause |
| 5.2 | `bounds`, first match of three: absent on a float image going to XISF; absent, on either target, on a spec that records a source range the reader could not use; stated and going to FITS | On `Attribute("bounds")`, for the three cases in that order: `Refused`, `Conformance`, or `NonConforming` under `Lenient`; `NotWritten`, `ValueUnavailable`; `NotWritten`, `TargetFormat`, or `Note`, `TargetFormat`, when the range equals the default a reread reports | `Unsupported` |
| 5.3 | The other attributes, in declaration order | Going to FITS, `NotWritten`, `TargetFormat`. Going to XISF: `Refused`, `Conformance` or `NonConforming` for a value in the fourth table of § Conformance → Rules the setting moves; `Refused`, `TargetFormat` for a value with no form; a `Note`, `TargetFormat`, `Attribute("color_space")`, for no colour space on several channels | `Unsupported` |
| 5.4 | Block settings as they fall on this image: shuffling on one-byte samples, and a shuffled block past 2^30 bytes that `Auto` must cut; the embedded bound and the inline bound against `limits.xml_header_bytes`; a stated subblock size against `limits.subblock_count` | `Note`, `WriterOwned`, `Setting("compression")`; `Refused`, `ReaderLimits`, `Setting("location")`, `Setting("max_inline_block_bytes")` or `Setting("compression")` | `LimitExceeded` |
| 5.5, 5.6 | The image's keywords, then its properties, by the rule tiers | per rule | none refuses |
| 6a, 6b | 6a: sizes, in checked `u64`: each FITS data unit with its padding, each stored block's upper bound, the unit's total; a size that does not compute. 6b: on an XISF target, a header bound above 2^32 - 1 bytes (§9.2) | `Refused`, `TargetFormat`, `Document` | `Unsupported` |
| 6c | The output against `options.limits`, one finding per cap exceeded (§ Hardening → Output that exceeds a reader's limits) | `Note`, `ReaderLimits` | none refuses |

Step 2 judges the settings first. They depend on nothing in the document, so what they refuse is the
same for every frame of a batch whatever a converter answers, and an ill-formed options value is not
hidden behind a frame a sample converter declines. Step 3b follows every metadata converter, so a
metadata converter can supply what a sample converter needs. It precedes every step that judges an
image, so each such step judges the image as converted. Step 6 is last because every size depends on
what precedes it. Step 4a opens with the once-per-document notes, in the one order its row gives,
ahead of every finding on a document keyword. Under `PrimaryImage` a document keyword's layout
follows image 0's keywords, so the orphan-`CONTINUE` test of step 4a reads the last record step 5.5
lays out for image 0. The plan lays headers out before it lists findings, and the finding stays at
4a. A value read from a file can refuse a plan at steps 3b, 4c, 5.1, 5.2, 5.3 and 6a, each a skip.
The `Invalid` steps are 1a, 2a, 2c and the scaling case of 5.1, which no `Header` reaches.

Two-fault tests pin the order between steps whose classes differ, the only place the order shows
through the error. Each test asserts the opener's class and both findings. Steps that share a class
are ordered in `findings()` (*Findings come in the stated order, all of them, once*).

| Faults in one document | Pins |
| --- | --- |
| No image, and a target whose feature is off (formats-off lane) | 1a (`InvalidRequest`) before 1b (`Unsupported`) |
| An ill-formed setting, and a sample converter that declines | 2c (`InvalidRequest`) before 3b (`Unsupported`): the setting, then the decline |
| An ill-formed setting, and samples the target cannot hold | 2c (`InvalidRequest`) before 5.1 (`Unsupported`) |
| A digest the build cannot compute (no-checksum lane), and a metadata converter that replaces an image | 2b (`Unsupported`) before 3a (`InvalidRequest`) |
| A metadata converter that replaces an image, and any later refusal, a sample converter that declines among them | 3a (`InvalidRequest`) before 3b to 6 |
| An embedded block past the cap, beside a digest the build cannot compute (no-checksum lane), and beside a repeated `id` | 2b and 4c (`Unsupported`) before 5.4 (`LimitExceeded`) |
| An embedded block past the cap beside samples the target cannot hold: on one image, and on image 0 with the samples on image 1 | 5.1 (`Unsupported`) before 5.4 (`LimitExceeded`) within an image; document order within step 5 |
| An embedded block past the cap, and a size that overflows | 5.4 (`LimitExceeded`) before 6a (`Unsupported`) |

**The rule tiers** (steps 4a, 4b, 5.5, 5.6). The first tier that matches decides an item's one
difference finding, so an earlier match is never a lesser loss than a later one. § Writing FITS,
§ Writing XISF and § Conformance give each rule's content, and the boundaries are fixed here.
Commentary is recognised by name as well as by kind. Nothing is substituted or truncated.

| Tier | An item lands here when | Effect and cause |
| --- | --- | --- |
| 1 | Its name is one the writer owns. Going to FITS: the owned keywords and `END`. Going to either target: a `CONTINUE` that is not commentary, and a generated `Metadata` property. Going to XISF: `BSCALE`, `BZERO` and `BLANK` beside flipped samples, and a document keyword under a FITS-owned name. `END` is owned on a FITS target alone and is text on an XISF one | `Note`, `Altered` or `NotWritten`, `WriterOwned`. One owned copy has another cause: under `Strict`, an `INHERIT = T` that `Lenient` carries is `NotWritten`, `Conformance`. An agreeing copy that is the card written does not stop here. Its comment is still caller text, which tiers 4 and 5 judge; otherwise an agreeing `BITPIX` whose comment holds U+FFFD would put a byte outside 0x20 to 0x7E in a `Strict` header |
| 2 | The whole item has no form the reader reads back as stated | `NotWritten`, `TargetFormat`: the table of § Conformance → Rules the setting does not move, and every property going to FITS, document properties once. For a property value, `ValueUnavailable` (a `Block` or `Unavailable` value) or `Invalid` (raw bytes that contradict their dimensions) |
| 3 | The whole item is outside the specification | `Strict`: `NotWritten`, `Conformance`. `Lenient`: written, `NonConforming` |
| 4 | A part, the comment, has no form: it fits no record, or holds text outside `Char` | `NotWritten` for the part, `TargetFormat` |
| 5 | A part is outside the specification | As tier 3, for the part |
| 6 | The item is written and a reread differs: commentary split across records, a valued `COMMENT`, a keyword of a commentary name with another kind and an empty value, commentary under another name going to XISF, text not in the form the reader reports | `Altered`, `TargetFormat` |
| 7 | The item is written and a reread is equal: `CONTINUE` used, the `HIERARCH` form used | `Note`, `TargetFormat` |

**Station 3, the writer.** Only what depends on the samples supplied. Every check runs before a byte
moves and before attached code sees the run. The writer and the sink are therefore as they were, and
the call can be corrected. All are `InvalidRequest`, in this order: (1) the writer is poisoned; (2)
a `write_image` or `write_at` call when every image is complete; (3) the `SampleSlice` variant is
not the image's supplied format, and the
error names the written and stored formats when they differ; (4) `write_image` after `write_at`
began the image, or a length that is not the image's sample count; (5) an offset that is not the
next one in the declared `FeedOrder`, or a run past the end of the image or across a boundary the
feed order does not allow; (6) for `finish`, an incomplete image, which ends the writer.

#### Where a write fault surfaces, and what it leaves behind

Every fault has a class and a place, and the place decides what the sink holds. Three contracts
hold, the write-side form of the reader's. **No partial result is returned with an error.**
**The writer does nothing about the prefix**: it does not truncate, seek back, zero or delete.
A poisoned writer refuses every later call, because its bookkeeping has stopped describing the
sink. **No prefix decodes to a sample the caller did not supply**, which is why `Drop`
writes nothing. The last four rows say what an "unspecified prefix" is, by layout.

| Place, or output | What surfaces, or what the bytes are | The sink, and what the own reader makes of it |
| --- | --- | --- |
| Building the description; `plan` | Station 1 at the call. From `plan` nothing: findings, never an error | No sink exists, or none is involved |
| An opener, `WriteOptions::write` and `write_file` | A refused plan, with its class. For `write` and `write_file`, a document of more than one image, and for `seekable`, a start position that leaves no room in `u64` for the unit's bound (both `InvalidRequest`). Then `Io`: `create` cannot open the path, `stream_position` fails, an allocation is refused, the libzstd context cannot be created, or the bytes written at opening fail | **Untouched unless the error is `Io`: no byte written, no seek made, no file created.** After `Io`, an unspecified prefix, and no `Writer` exists |
| `write_image`, `write_at` | Station 3 (`InvalidRequest`); the sink, a refused allocation or a failed internal check (`Io`); a panic in attached code, which unwinds | Unchanged after `InvalidRequest`. Otherwise an unspecified prefix and a poisoned writer |
| `finish` | An incomplete image (`InvalidRequest`); the sink, a sink that did not seek where it was told (§ Sinks: Write versus Write + Seek), or a failed internal check (`Io`) | An unspecified prefix. No `WriteReport` and no sink is returned |
| FITS, any sink | Whole HDUs, then possibly one cut short. Under `fits_checksum` on a seekable sink the unfinished HDU's two cards are blank | The complete images decode. A cut data unit is `Malformed` at the pixel call. **A prefix that ends exactly on an HDU boundary is a valid FITS file holding fewer images than the document**: FITS states no image count, so nothing can mark it incomplete |
| XISF, streamed | A complete header naming every block, then blocks up to the failure | Every header is reported. Images whose block is complete decode, and the rest are `Malformed` at the pixel call |
| XISF, header reservation | A zero-filled reservation, then blocks | Not an XISF file: the signature is part of what `finish` writes, so construction fails as `Malformed` |
| XISF, held unit | Nothing until `finish`, then a prefix of header and blocks | As the streamed row |

#### No caller input panics

**No public function of the write API panics on any argument, any document, any sequence of
calls, or any failure of a sink that honours `std::io::Write`.** A converter fed frames it did
not produce is a long-running process with no cheap way to recover from a panic. The contract
covers this crate's code and the encoder crates as this crate calls them. It does not cover the
last two rows.

| Site where the obvious code could panic | Closed by |
| --- | --- |
| Geometry and size arithmetic; Base64 and Base16 text lengths | Checked `u64` at stations 1 and 2, each length computed before its buffer is (§ Hardening → Size arithmetic) |
| Buffers sized from the description; slicing with a caller's offset or length | Fallible allocation (§ Hardening → Allocation); station 3 runs before any slice is taken |
| `flate2`, `lz4_flex`, libzstd | Each returns its output or an error, and an error takes the raw fallback of §10.6.1, so no encoder outcome is an error class. Two libzstd reports are not outcomes of the data, and both are `Io`: a context the opener could not create, and an allocation libzstd was refused inside a compress call (§ Writing XISF → Compression) |
| The writer's own invariants | Checked in release builds and returned as `Io`, never asserted (§ A failed internal check) |
| The clock; formatting (`Display`, `Debug`, float text for `bounds`) | `plan` reads no clock. The opener reads it once and clamps a reading outside years 0000 to 9999 to the nearer end. A target without a clock was refused in the plan. Formatting has no fallible step |
| Not covered: a sink that breaks `Write`'s contract | One returning a count larger than its buffer panics inside `std`'s own `write_all` |
| Not covered: attached code | A metadata converter and a sample converter's `prepare` run inside `plan`, which holds no sink, and a panic there unwinds with nothing written. A conversion function and an observer run inside the write calls. The writer poisons itself before each call into either and clears the mark on return, so a caller that catches the unwind holds a writer whose every later call is `InvalidRequest` |

### Hardening

#### What is trusted, and how

The reader's hardening rests on one fact: a file states sizes its caller cannot inspect before
the reader acts on them, so the reader carries caps. A writer's input differs in kind: the
document and the samples are the caller's own, and the plan reports what the write will hold
before anything is allocated. `Limits` bounds no writer input, and four rules replace the caps.

| Rule | What it means |
| --- | --- |
| The description is validated, and the samples are not believed | A document is checked in full at stations 1 and 2, and a `SampleSlice` for type, count and position at station 3. Nothing about a sample's value is checked, because no value can refuse a write |
| The cost is reported before it is paid | `WritePlan::residency` is the caller's cap: a service that will not hold more than 256 MiB compares that number and skips the frame |
| The writer's defaults stay inside the reader's default limits | Where the writer picks a number a later reader must accept (the subblock size and count under `Subblocks::Auto`, the zstd window of every admitted level), it picks one the default `Limits` admit |
| The trust runs out at a converter tool | Its document is built by `push_header` from a file nobody vetted, so the content is attacker-shaped though its construction was the caller's. Two reader-side rules bind the writer unchanged: the no-panic contract, and the per-occurrence invariant of `docs/intentional-patterns.md` for anything built per image |

#### Output that exceeds a reader's limits

| Who caused the excess | Rule | Cases |
| --- | --- | --- |
| A setting the caller named | `Refused`, `ReaderLimits`, class `LimitExceeded`: the setting was an option, and the excess is its doing | An embedded location, or an inline threshold, whose header bound exceeds `limits.xml_header_bytes`; a stated `Subblocks::Bytes(n)` that gives an image more subblocks than `limits.subblock_count` |
| A setting, for `materialized_bytes` and `zstd_window_bytes` | `Note`, `ReaderLimits`, although a setting causes it; refusing was the alternative | Under the default `Limits`, `materialized_bytes` equals `decoded_output_bytes`, so a shuffled or checksummed block past it is already an image a default reader refuses for its size. Every admitted level's window is inside the default window cap. The `materialized_bytes` case differs from the `decoded_output_bytes` one, and a level's window exceeds the window cap, only when a caller sets those caps to values of its own. Shuffled compression is the common XISF configuration, and embedding is not |
| Any, where the plan cannot know a size exactly: the stored size of a compressed block, the positions after it, and the XML header's length | Measured at its upper bound | A note can be raised for output that ends under the cap, and output above a cap always carries its note (*`ReaderLimits` notes are true in both directions*). A fuzz assertion, not review, holds the list of caps complete |
| The caller's data, or a default meeting it | `Note`, `ReaderLimits`; the write proceeds | More than 256 images; a string that renders to more than 4096 cards; a 549-megapixel image; keywords that carry the XML header past 8 MiB; a block so large that `Subblocks::Auto` exceeds the subblock count |

The reader's defaults are a policy about unvetted input and not a format limit, so a file its
author can read with raised limits is a legitimate file. A caller that wants the strict reading
asks whether any finding has `Cause::ReaderLimits`. A caller that reads with raised limits passes
them in `WriteOptions::limits`. The 32-bit XISF header length and `u64` arithmetic are not
policy and refuse whatever the options say (step 6). Step 6c measures, for every cap:

| Target | Cap, and what the plan compares with it |
| --- | --- |
| Both | `images_per_source`: the image count. `total_samples`: each image's `width × height × channels`. `decoded_output_bytes`: each image's sample bytes at its native width, which is what `read_samples` fills (a normalized read costs four bytes a sample whatever the width, and that path is not measured). `materialized_bytes`: one staging row, and for XISF the image's sample bytes when the own reader holds the block whole (embedded, checksummed, shuffled, or LZ4 in one subblock) and one subblock's length under LZ4. `skipped_block_bytes`, which only a forward-only reader consults: for FITS, each data unit with its padding; for XISF, the distance from the end of the XML header to the start of the last attached block. The XISF reader steps over nothing at `next_image` and reaches a block with one read-and-discard from wherever its cursor stands, across the unused space, every block ahead and every alignment gap, so the longest skip any read order makes is the one a reader of the last block alone makes. Under the default `Limits` an XISF unit with more than 1 GiB ahead of its last block therefore carries the note, although a reader that takes every block in order skips less |
| FITS | `fits_header_cards`, `fits_header_bytes`: each header's card count and its length in whole 2880-byte blocks. `hdus_per_advance`: 1 when a data-less primary precedes the first image, otherwise 0. The reader counts the HDUs an advance steps over and refuses when the count exceeds the cap, so a file whose primary holds an image never raises this note. `keyword_value_bytes`: the assembled value of each string written as a `CONTINUE` chain |
| XISF | `xml_header_bytes`: the header's length. `xml_elements`, `xml_depth`, `attributes_per_element`: the element count, and the emitter's nesting depth and widest element, both constants. `attribute_value_bytes`: each attribute value after escaping, since the reader measures the raw value and one `"` is six bytes there. `subblock_count`: each block's count. `stored_block_multiple`, `stored_block_floor_bytes`: each stored block against the cap the pair defines. `zstd_window_bytes`: the window of the level in force. `property_block_bytes`: each property block, the finding on the property. `property_blocks_total_bytes`: their sum, the finding on `Subject::Document` |

#### Size arithmetic

Every size the writer computes is a `u64`, computed with checked operations. It is narrowed to
`usize` exactly once, at the allocation or slice that needs it. This is the reader's rule carried
over. The `i686` lane runs `tests/write_sizes.rs`, since the narrowing is a no-op elsewhere in CI.

| Quantity | Computed at | On overflow |
| --- | --- | --- |
| `width * height * channels`, then times the sample width | `ImageSpec::new`; step 3b for a converted image | `InvalidRequest` at the call; `Refused`, `TargetFormat` |
| A FITS data unit rounded up to 2880, and its header blocks; an XISF block's stored upper bound, subblock count and Base64 or Base16 text length; attachment positions, alignment gaps and the unit's total; the XISF header's upper bound, refused above 2^32 - 1 | Steps 5.4 and 6 | `Refused`, `TargetFormat` |
| The sink's start position plus the unit's bound | `seekable` | `InvalidRequest` |
| `Residency::bytes`; `WriteReport::bytes_written`, `ImageReport::stored_bytes` | `residency`; the writer | `Residency::bytes` saturates at `u64::MAX`, since the query cannot fail and a saturated bound is still an upper bound. The others cannot overflow: step 6a's total bounds them |
| The writer's own position arithmetic | The writer | Cannot overflow, because the plan computed every position and bound. It uses checked operations regardless: a subtraction that "cannot" underflow is the line a later change breaks. One that fails is the `position-overflow` check |

#### Allocation

**A writer allocation is bounded by bytes the caller already supplied, or it is made fallibly.**

| Rule | Reason |
| --- | --- |
| What grows with arrived bytes is allocated plainly: the stored blocks of a held unit, the header text, buffers of fixed size. A held block grows as a list of segments, each an allocation of its own length | It cannot exceed what the caller handed over, however large the geometry stated, and growing one never copies what is held |
| Four buffers sized from the description before their samples exist (the image-sized buffer when a transform spans the block, an encoder's output buffer, the zero-filled header reservation, the text of an embedded block) are allocated with `try_reserve_exact` after the size is narrowed. A size that does not narrow to `usize` is a refused allocation | `ImageSpec::new(u32::MAX, u32::MAX / 2, 1, SampleFormat::U16)` passes station 1 on a 64-bit target. A shuffled XISF write then sizes a buffer of about 1.8e19 bytes, and `Vec::with_capacity` above `isize::MAX` panics |
| libzstd's own allocations go through the Rust global allocator (§ Dependencies), and one that is refused is reported by the compress call that asked, never absorbed by the raw fallback (§ Writing XISF → Compression) | They are the `E` of `residency`, megabytes at the higher levels, and their size follows the level and the subblock, which the description fixes |
| A refused allocation is `Error::Io` carrying `std::io::ErrorKind::OutOfMemory`, and not `LimitExceeded` or `InvalidRequest` | No configured cap tripped, the request was legal, and the plan said what it would cost. `std` reports the condition the same way (`Read::read_to_end`). The move is the abort: a process that could not allocate for this frame is unlikely to do better on the next |
| The bound a caller acts on is `residency`, before the write | On a system that overcommits, a reservation succeeds and the process is killed when the pages are touched. Fallible allocation removes the panic and nothing more |

#### What a hostile source can make the writer hold

A document built from an unvetted file read at default `Limits` costs a FITS target little: one
header is held at a time, bounded by what the reader admitted for one image. For an XISF target the
header is rendered whole, and **XISF output multiplies what the reader shared**: the writer never
emits `Reference`, and document keywords are written under every image. Two shapes inside every
default cap show it. A 1.8 MB FITS file of 256 `IMAGE` extensions under a primary of 4096 cards
needs 256 copies of 4096 keywords, about 84 MB of text. A 2.2 MB XISF unit whose 256 images each
reach a distinct 1 MiB `CONTINUE` chain through `Reference` needs 256 MiB. Escaping multiplies
either by up to six, and past 2^32 - 1 bytes the plan refuses. This cost is accepted and not capped,
as the reader accepts its own joint figure. Every count is inside its cap, and the plan says so
first, in the `ReaderLimits` note for `xml_header_bytes` and in `residency` (*Peak write memory
meets the stated target* measures both shapes). The plan does not multiply: 256 images sharing one
unwritable keyword are 256 findings holding one reference-counted keyword.

#### No caller text changes the structure of the output

**Text is validated or escaped, never trusted, on every surface, so no keyword, property or
attribute value can open, close or add a record**, under either conformance value. Each row has
one adversarial test, and the structured fuzz target feeds all three.

| Surface | How a value could alter structure | Closed by |
| --- | --- | --- |
| A FITS card | A byte outside 0x20 to 0x7E in a name or value; a quote that ends the string early; a bare value containing ` / ` or a second value; a keyword named `END`, `SIMPLE`, `XTENSION` or `CONTINUE` | Tier 2; the quoting rule (every quote doubled); the reader's own split, which a `Lenient` bare value must survive whole; tier 1 |
| XML attribute and character data | `<`, `&`, a quote; a tab, line feed or carriage return that normalization would turn into a space; a character outside the `Char` production | The hand-written escaper, and a plan rule for every text field the emitter writes (§ Writing XISF → The XML header) |
| The XML document | A `DOCTYPE`, a processing instruction, a comment | The emitter writes none and has no entry point that takes markup |

#### `unsafe`, and what the encoders add

`#![forbid(unsafe_code)]` covers the writer as it covers the reader. `lz4_flex` is compiled
with `safe-encode` whenever `write` is on, which forbids `unsafe` in its compressor. `flate2` runs
on the `rust_backend` the reader uses. `ruzstd` decodes and never encodes. The `libzstd` feature
is the one place C enters. It adds an encoder, and no byte a reader consumes passes through it.

#### Fuzzing

The writer adds two kinds of input no read-side target produces: a document a reader reported
from hostile bytes, and one only a caller could build. Seven targets reach each stage with its
own failure mode. Each draws every option, conformance included, and each built-in converter.

| Target | Input | What it reaches |
| --- | --- | --- |
| `transcode` | Arbitrary bytes, read under the fuzz `Limits` | The pipeline a converter tool runs: `push_header` on every position, the property-block fetch for each block, `plan` for both targets, the write, the reread. Options come from the bytes before the last, each field reduced modulo its number of values. Nothing is taken off the front, which is the format signature the seeds start from |
| `write_structured` | A description decoded from the input by a forgiving byte cursor | Caller input the reader never produces: any sample format with any scaling bits, any `bounds`, attribute text outside its grammar, keyword and property text and raw bytes of every awkward shape, small `Limits`, metadata converters interpreted from the input, run lengths, deliberate misuse between runs, and a sink that fails at a chosen byte |
| `write_fits_cards` | Keyword tuples | Card rendering alone, deeper than the structured target gets per second: quoting, `CONTINUE` splitting, the `HIERARCH` form, both paddings, the comment rules |
| `write_xisf_text` | Keyword and property tuples and attribute values | The XML emitter and escaper: character references, the `Char` production, `String` white space, the fixed point as text length varies |
| `write_xisf_block` | Sample bytes, with the block settings taken from the last bytes | Byte order, the flip, interleaving, shuffle, every `Subblocks` value, each encoder and level, and the raw fallback, on data that is adversarial for a compressor |
| `write_lenient` | Keywords, properties and attributes built from arbitrary text | The lenient predicates: each target is planned under `Lenient`, written and reread, and the target fails on a `NonConforming` item that does not compare equal and on output the reader refuses |
| `copy_lenient` | Arbitrary bytes | The same-format guarantee: a `Lenient` copy of every accepted position fails on a refused plan and on a `NotWritten` or `Altered` finding outside the exceptions table, each exception recognised by subject and cause |

| Rule | Content |
| --- | --- |
| The oracle is the property test's, not "it did not crash" | Every call returns, `plan` is pure, the verdict is the outcome, errors carry the class § Errors states, a failing sink is `Io`, and where a reread happens the rows of *The query and the write agree* hold |
| A plan with no `ReaderLimits` finding rereads under the fuzz `Limits`, set as `WriteOptions::limits` | It turns the notes into a checked claim over inputs nobody chose. One direction only, because a note computed from an upper bound may be raised for output that ends under the cap |
| No file causes `InvalidRequest` | In `transcode` and `copy_lenient` the document comes from the header constructors alone, so that class from an opener is a failure of the target |
| `Io` comes from the sink or the allocator | A target whose sink did not fail and whose allocations were granted fails on any `Io`, which is how a fuzzer finds a failed internal check |
| FITS header bytes are asserted on the bytes | Every header is a whole number of 2880-byte blocks, every record passes the Appendix A classifier of § Independent validation, and under `Strict` every byte is 0x20 to 0x7E. A reread cannot see a stray byte in a comment the reader replaces |
| Allocation is bounded for each half separately | The read half keeps `ALLOC_MULTIPLE × input_length + header_cap`, plus the property-block allowance the property-blocks design gives its own target, since `transcode` and `copy_lenient` fetch every block. The counter is reset. The write half is bounded by `WRITE_MULTIPLE × predicted_output + header_cap`, where the predicted output is the sample bytes at the written format plus the metadata as the plan's document places it. Input length is the wrong base: output is legitimately a product of image count and document keyword count, and a bound on input length would fail correct code or be loosened until it asserted nothing. `WRITE_MULTIPLE` is 16, derived by measurement over the seven targets; § Local corpus validation records the measurement and the library design's § Fuzzing the buffers that make it up. It is changed only under the three one-way conditions the library design attaches to `ALLOC_MULTIPLE` |
| The structured input is decoded by hand, in one file used twice | The stable replay lane (`tests/fuzz_replay.rs`) decodes the corpus the nightly targets do, under the same oracle, in the main crate's test build. An `arbitrary`-derived input would put that crate in the dev-dependencies and make a hand-written seed unreadable. So a small cursor (take a byte, take a length-prefixed string, stop quietly at the end of input) lives in one file with no dependency beyond the crate and `std`. The fuzz crate compiles that file and the replay test includes it by path. The same file holds the allocation bound and the fuzz `Limits` |
| Plumbing, each a place a target is silently not run if forgotten | `fuzz/Cargo.toml` has a `[[bin]]` table for each of the seven and names `read` and `write` in its features, the `heavy.yml` matrix lists them, and `tests/fuzz_replay.rs` dispatches each corpus directory to its own oracle and fails on one it does not recognise. Seeds are synthetic. With the reader's six targets and the property-blocks design's `xisf_property_blocks`, the crate has fourteen |
| What the fuzzer does not reach | The `Subblocks::Auto` split of an unshuffled block, which needs more than 4 MiB of input: a stated `Bytes(n)` reaches the splitter, and *Every stored form decodes to the input* carries the default boundary. The libzstd encoder, since the fuzz crate builds the default feature set. Large geometry, which the fuzz `Limits` keep to a quarter of a megapixel and which belongs to the memory criteria and the corpus |

### Features and packaging

Writing and reading live in one crate, behind `write` and `read`, both on by default.

```toml
[features]
default  = ["read", "write", "fits", "xisf", "checksum"]
read     = []
write    = ["lz4_flex?/safe-encode"]
fits     = []
xisf     = ["dep:quick-xml", "dep:lz4_flex", "dep:flate2", "dep:ruzstd", "dep:base64"]
checksum = ["dep:sha1", "dep:sha2", "dep:sha3"]
libzstd  = ["write", "xisf", "dep:zstd"]   # off by default; the one feature that compiles C
```

`fits` and `xisf` say which formats, `read` and `write` which directions; `checksum` modifies
XISF in whichever directions are on, and `libzstd` supplies the `Codec::Zstd` encoder. `write`
is a weak dependency feature: it turns `lz4_flex`'s safe encoder on when `xisf` has brought the
crate in (§ Dependencies).

| Gate | Public items |
| --- | --- |
| none | `Error`, `Result`, `Format`, `Header` and every type it reports, `Geometry`, `Limits`, `Keyword`, `Property` and the other metadata types with their accessors (the block types of [the property-blocks design](2026-12-12-astroframe-property-blocks.md) and `ByteOrder` among them), `Samples`, `SampleSlice` with `F64Iter`, `SampleFormat`, `Normalizer`, `SampleRange`, `Scaling`, `Sample`, `PropertyType::as_str` |
| `read` | `Reader`, with `read_property_block` and `read_property_blocks`, `Chunk`, `Chunks`, `DecodeOptions`, `EqualLengthSubblocks`, `Source`, `Sequential`, `Seekable`, `Image`. A `read`-only build therefore holds a `Property` whose value is `Bytes` |
| `write` | The twenty-nine types and the one trait of § The API → The public surface, and the constructors on the shared metadata types |
| `fits`, `xisf`, `checksum`, `libzstd` | Nothing public: a format's decoder under `read` and its encoder under `write`; verification and digests; the zstd encoder |

The asymmetry is deliberate. A disabled direction removes its types, because a `Reader` that
can never be built is dead surface. A disabled format, `checksum` or `libzstd` removes nothing
and is a run-time reason, so a caller's `match` on `Format`, `Codec` or `Checksum` does not
change shape with somebody else's features. No public item is gated on two features.

The five features other than `libzstd` give 32 combinations and 19 distinct behaviours. With
no direction a build is the shared types and the normalization primitive. What a build lacks
is refused at run time: a reader constructor returns `Unsupported`, and a plan for a missing
format, codec or digest is `Refused` with `Cause::Build` (steps 1b and 2b).

**What the `read` feature costs and buys.** It buys a write-only consumer a smaller API and
less code to compile, and sheds no dependency, since every codec crate serves both directions.
It costs a breaking release, 24 of the 32 combinations, three CI steps and a gate on nearly
every test file. The alternatives are worse (§ Alternatives).

**Keeping the gates readable.** A direction or a format is switched at a `mod` declaration. `plan`
calls one function per target and one per optional capability (a digest, the zstd encoder). Each
function is defined twice at item level: the real one under its feature, and, under `not(feature)`,
a stub that returns the `Build` refusal of step 1b or 2b. An `if cfg!(…)` would not do, since it
leaves the call to a module that is not compiled in front of the type checker. So no statement or
expression in `src/write/`, `src/spec.rs` or the `encode` and `compress` modules carries a `#[cfg]`,
and a grep enforces that. `src/reader.rs` keeps the gated match arms it has. `src/lib.rs` holds the
only compound gates: `fits` and `xisf`, each under its format and `any(read, write)`, and
`keyword_text` under `any(write, all(read, any(fits, xisf)))`, because `push_header` and both
writers' quoting need it with no format compiled. The keyword packing (`Keyword::new`, and
`collapse_whitespace` beside it) has the same callers as `keyword_text` and moves there as an `impl`
block, so `src/metadata.rs` keeps no compound gate. Below `lib.rs` every gate names one feature. A
helper on a shared type that only a decoder calls is defined in an `impl` block inside the gated
module that calls it.

**Documentation, tests and examples.** Documentation on an always-compiled item links only to
always-compiled items, since rustdoc fails on a link to an item a disabled direction removed.
The crate documentation is an overview and one chapter per direction under `src/`, each chapter
included under its feature. Tests keep the file-level `#![cfg(…)]`.

### Dependencies

No crate is added to the default graph: none for calendar time, argument parsing or XML output.

| Crate | Change | Basis |
| --- | --- | --- |
| `lz4_flex` | `safe-encode` under `write` | `block::compress` is compiled whatever the features, and `safe-encode` is what applies `forbid(unsafe_code)` to it: the encode-side twin of `safe-decode`. The dev-dependency enables the feature itself. So every `cargo test` passes without the entry, and only a tree without dev edges shows the entry missing |
| `flate2`, `base64`, `sha1`, `sha2`, `sha3` | None | `rust_backend` already carries `miniz_oxide`'s deflate; encoding and hashing use the entry points the reader's crates expose |
| `ruzstd` | None. Decode-only: no write module calls its encoder | Below |
| `quick-xml` | None. Used by the reader only | The emitter is hand-written. The crate still compiles under `write` + `xisf` without `read` |
| `zstd` | `zstd = { version = "0.14", optional = true, default-features = false, features = ["with-rust-allocator"] }`, behind `libzstd` | The established libzstd binding, encoder only. Its default set adds legacy decoders and the dictionary builder, which no encoder call uses. With `with-rust-allocator`, libzstd's context and workspace are allocated through the Rust global allocator, which is what lets the counting allocator of *Peak write memory meets the stated target* grade `E` for zstd; without it they come from C `malloc` and `E_bare` measures zero. A request the allocator refuses comes back as an error from the compress call, which the writer returns as `Io` (§ Writing XISF → Compression). The feature enables `zstd-sys`'s `experimental` bindings and adds no crate. `zstd-safe` and `zstd-sys` follow: `zstd-sys` bundles libzstd 1.6.0, carries `links = "zstd"` and builds through `cc`. All three declare Rust 1.64 |
| `roxmltree` | `roxmltree = "0.21"` under `[dev-dependencies]` | A parser that shares nothing with the emitter or the reader's parser, for *Every written header parses under an independent XML parser*. Checked 2026-12-12: release 0.21.3; MIT OR Apache-2.0, both in `deny.toml`; declares Rust 1.60; `#![forbid(unsafe_code)]`; one dependency, `memchr`, already in the lockfile; DTDs rejected by default; applies XML 1.0 §3.3.3 attribute-value normalization, the property the escaper exists for |

#### The encoder behind each codec

One question was asked of every codec the reader decodes: is there an established pure-Rust
encoder, and if not, what does the established alternative cost. Every row describes the version
it names as surveyed on 2026-12-07, on the inputs of § Measurement record; a later release of a
crate may differ.

| Codec | Candidate | Standing | Finding |
| --- | --- | --- | --- |
| zlib | `flate2` 1.1 on `miniz_oxide` | In the graph; 945 M downloads | Taken, levels 1 to 9. The `zlib-rs` backend was measured and not taken: its level 1 expands unshuffled `Float32` (1.047), and `flate2` has one backend per build, so the reader's inflate would change with it |
| lz4 | `lz4_flex` 0.14.2 | In the graph; 192 M downloads | Taken. Matches liblz4's fast mode in ratio exactly and is within 1.2x of its speed |
| zstd | `ruzstd` 0.9.1 | MIT; 89 M downloads, all of them the decoder's history | Not taken. Of the encoders measured, its output was the largest and its speed the lowest: about 17 percent larger than libzstd level 1 on integer data, no compression of unshuffled `Float32` (0.996), and 5 to 13 times slower (91 MB/s against 454 plain, 119 against 1545 shuffled). Two of its five levels are implemented, and selecting one of the other three panics |
| zstd | `structured-zstd` 0.4.4; `zrip` 0.8.35 | Created 2026-03-25 and 2026-06-13 | Both matched libzstd's ratio. The first needs Rust 1.92 and has about 1,600 `unsafe` sites. The second needs Rust 1.89, and its one-shot frames declared a 16 MiB window on a 16 MiB input, which the reader refuses at its default |
| zstd | Five other crates created in 2026; `zstd` with its `rust-backend` | | Not benchmarked: age, an MSRV up to 1.96, a corruption bug one README reports. The backend is a prerelease that still needs a C compiler |
| zstd | `zstd` 0.14.5 (C, libzstd 1.6.0) | BSD-3-Clause; first released 2016; 530 M downloads | Taken behind `libzstd`, levels 1 to 19. Needs a C compiler |
| lz4hc | `lz4_flex`; `lz4-pure-rs` 0.1.2; `oxiarc-lz4` 0.4.2; `lz4` 1.28 (C) | | No HC mode (the upstream request and two pull requests are open); described by its own README as an experimental machine translation, with 293 `unsafe` sites; its highest level did not reduce the test inputs; works, 0.499 on shuffled 16-bit data at level 9 against 0.530 for fast LZ4 |

**zstd is written by libzstd only, and `lz4hc` is read and never written.** No pure-Rust zstd
encoder is both established and good. A default build therefore writes no zstd, and the plan says
so. A caller on a default build who wants ratio asks for zlib with shuffling. The reader keeps
`ruzstd`. `Codec` has no `lz4hc` variant. On shuffled data the C encoder saves 6 to 9 percent over
fast LZ4 at 100 to 500 times the time, and `zstd+sh` beats it at every level (0.353). §10.6.8
stores `lz4hc` data in the LZ4 block format, so a binding would buy only the label on the block.

#### The pure-Rust rule, amended

[The library design](2026-08-18-astroframe-library.md) requires every runtime dependency to be
pure Rust and asks that a C codec be a stated change to that rule. This is the change: **the
default feature set is pure Rust, and `libzstd` is the single named exception.** It costs a C
compiler on the build host, a `links` key in the graph, no `wasm32` build and one more lane.
It is off by default, adds no public item, supplies one encoder call, and passes no byte the
reader consumes. Features unify across a graph, so a consumer who chose this crate for its
pure-Rust graph can acquire a C build through another crate's feature; `cargo tree` shows it.

#### Measurement record

Every ratio and speed in this document comes from two runs made on 2026-12-07 with throwaway
programs. Inputs: a 16-bit light frame (FITS, about 49 MB of sample bytes) and an integrated
`Float32` master (XISF), decoded by this crate's reader, plain and byte-shuffled, copied from the
maintainer's corpus for the run and deleted after it. An Apple Silicon desktop, release build, one thread, one
run per cell; repeated runs moved a speed by up to 20 percent. The first table gives stored size
over original on the first 16 MiB of each frame and MB/s on the 16-bit input, plain then shuffled
(`lz4_flex` stored 0.735 and 0.530 of the 16-bit input):

| Encoder | `UInt16` plain | `UInt16` shuffled | `Float32` plain | `Float32` shuffled | MB/s |
| --- | --- | --- | --- | --- | --- |
| zlib level 1 | 0.490 | 0.362 | 0.836 | 0.699 | 230 / 506 |
| zlib level 6 | 0.452 | 0.368 | 0.824 | 0.692 | 12.8 / 62 |
| zlib level 9 | 0.441 | 0.368 | 0.824 | 0.690 | 5.9 / 51 |
| libzstd level 1 | 0.450 | 0.353 | 0.828 | 0.688 | 454 / 1545 |
| libzstd level 19 | 0.391 | 0.350 | 0.786 | 0.677 | 1.9 / 3.9 |
| `ruzstd` `Fastest` | 0.530 | 0.413 | 0.996 | 0.812 | 91 / 119 |

The whole light frame and the first 64 MiB of the master in 4 MiB subblocks: ratio at MB/s of
encoder time, and the subblocks that did not shrink.

| Encoder | `UInt16` plain, 12 | `UInt16` shuffled, 12 | `Float32` plain, 16 | `Float32` shuffled, 16 |
| --- | --- | --- | --- | --- |
| libzstd level 1 | 0.475 at 470; 0 raw | 0.371 at 1390; 0 raw | 0.831 at 930; 0 raw | 0.689 at 1720; 8 raw |
| zlib level 1 | 0.509 at 236; 0 raw | 0.382 at 490; 0 raw | 0.838 at 229; 0 raw | 0.700 at 297; 8 raw |
| `lz4` | 0.766 at 450; 0 raw | 0.543 at 4700; 5 raw | 1.000, all 16 raw | 0.814 at 3270; 12 raw |

The subblock size is free in ratio. From 64 KiB to 1 MiB and every larger size, unsplit included,
libzstd level 1 stored 0.3713 and 0.3709 of shuffled `UInt16` and 0.6894 and 0.6892 of shuffled
`Float32`, and zlib level 1 stored 0.3822 and 0.3815. LZ4 on plain `UInt16` stored 0.7779 at 64 KiB,
0.7669 at 1 MiB, 0.7663 at 4 and 8 MiB and 0.7662 unsplit. The levels measured are zlib 1, 6 and 9
and libzstd 1 and 19. libzstd level 1 declared a 512 KiB window at every input from 1 MiB to 64 MiB.
A window log set on it raised the window to the subblock size without moving the ratio, so no
window log is set.
The windows of the other levels were read on 2026-12-12 from the parameter table `zstd-sys` 2.2
bundles. Every output was decoded by the reader's own decoder and compared byte for byte, none by
an independent one (§ Independent validation). Not measured: residency and the encoder memory `E`,
which are derived; `UInt8`, `UInt32` and `Float64` inputs; big-endian order; throughput through
`Writer`; a second machine.

### Operations

#### The powerset

Five features give 32 combinations. The `build` lane's clippy loop builds all of them. It enumerates
the subsets of `read write fits xisf checksum` from a bit mask, so the count cannot drift from the
list. The 8-combination step of 0.4.1 takes 16 to 18 s warm, so 70 to 80 s is the working figure
until the first run is timed. Nothing is pruned: the thirteen combinations redundant by behaviour
are where a wrong gate shows as a dead-code warning and nowhere else. A feature that gates a public
item joins the powerset. One that supplies an implementation behind an unchanged API, as `libzstd`
does, gets its own lane: in the loop it would double the count for one call.

#### Lanes

| Lane or step | What runs | Why |
| --- | --- | --- |
| `build-test`, `release` | Clippy, rustdoc, test, the named criterion steps and `cargo package` on the default set, without `--all-features`. `tests/write_xml_independent.rs` and the allocation half of *Peak write memory meets the stated target* run here on every push | The default set is what a consumer gets: the pure-Rust graph, and a zstd request refused for the build |
| `build`: three test runs | `--no-default-features` with `read,write,fits,xisf`; with `write,fits,xisf,checksum`; with `read,write` | No `checksum`: grades step 2b, a digest refused for the build. No `read`: the only run that proves the writer stands without the reader. No format: the powerset runs no test, so "every constructor returns `Unsupported`" and "every plan is refused for the build" execute nowhere else |
| `build`: two checks no test makes | `cargo doc --no-deps --no-default-features --features <d>,fits,xisf,checksum` under `-D warnings`, for `read` and `write`. `cargo tree --locked -e features,no-dev -i lz4_flex --no-default-features --features write,xisf` must list `lz4_flex feature "safe-encode"` | Links from shared items to a direction's items break only with that direction off. The dev-dependency masks a missing `safe-encode` entry from every test run: probed, the line is present for `write,xisf` and absent for `read,xisf` |
| `build`: examples | `cargo build --locked --examples`, then the frameless examples, `14_sample_hooks` included, and the synthetic chain are run | § Examples and the converter tool |
| `libzstd` | Clippy with `--all-targets --features libzstd`; the writer and round-trip tests with the feature, which compiles the zstd rows of `tests/write_matrix.rs` (9,072 core units against 6,480 in the default lane) and *No zstd frame declares a window above the reader's cap*; the `Send + Sync` assertions of *The write types cross threads*; the refused-workspace test of *Allocation from the description is fallible*. A graph check: the feature adds exactly `zstd`, `zstd-safe`, `zstd-sys`, `cc`, `pkg-config`, `jobserver`, `shlex`, `libc`, `find-msvc-tools`, `getrandom`, `cfg-if` and `r-efi` to `cargo tree --target all -e normal,build` (probed against `zstd` 0.14.5) | The feature's only lane. Its round trip decodes libzstd's frames with the `ruzstd` reader under default `Limits`, and the one exception to the pure-Rust rule cannot grow unseen |
| `msrv`, `targets` | `cargo check --locked --all-targets` on the default set, at 1.88 as in 0.4.1. Both targets run `tests/write_roundtrip_memory.rs` by name, and `i686` also `tests/write_sizes.rs`. A third target, `wasm32-unknown-unknown`, is checked and runs nothing | The `libzstd` call site is not checked on the floor: a few lines against a crate declaring 1.64. `i686` is where the `usize` narrowing is not a no-op. The third target has no clock. The check keeps the constant that refuses an unstated creation time compiling there. `libzstd` is not offered on `wasm32` |
| `greps` | Every file under `examples/` has an `[[example]]` table; the scope of *One file names the normalizer*; no `#[cfg]` on a statement or expression under `src/write/`, in `src/spec.rs` or in the `encode` and `compress` modules; no `debug_assert` in those same files; `--all-features` appears in the workflows, `tools/`, `.oss-scanner/`, `CLAUDE.md` and `CONTRIBUTING.md` only on the `cargo deny` line | Each failure is otherwise silent. A check that exists only in debug builds is not one (§ Errors → A failed internal check). `all-features` is on 51 lines of 15 files outside `docs/design/` at `a31cbd3`. With `libzstd` in the manifest, it means "and compile C" on each of those lines, and the pure-Rust gate would fail on every Dependabot pull request for an unrelated reason |
| `deps-greps`, `deny` | The default graph; `cargo deny --all-features check licenses` | `safe-encode` adds no package. The ban guards the arithmetic that produces decoded samples, none of which passes through an encoder. Licences hold for everything a consumer can switch on, and `deny.toml` already allows what the three `zstd` crates and `roxmltree` declare |
| `fuzz` (`heavy.yml`) | The seven write-side targets; `fuzz/Cargo.toml` names `read` and `write` | § Hardening → Fuzzing |

#### Local verification

The block in `CLAUDE.md` and `CONTRIBUTING.md` mirrors the table command for command, with
`--all-features` on the `cargo deny` line alone. Only the `libzstd` commands and those that build the
command in `cli/` need a C compiler.

#### Release

**The release that carries the writer is 0.5.0**, a minor bump at `0.x` for the feature gate
and the reader's reported metadata. Nothing is deprecated and no path moves.

| What moves | Who meets it |
| --- | --- |
| The reading API sits behind `read` | A build with `default-features = false, features = ["fits"]` loses `Reader` until it adds `"read"`: a compile error naming `Reader`, fixed by one word. Cargo cannot deprecate the absence of a feature |
| A FITS record named `COMMENT`, `HISTORY` or blank is reported as commentary whatever follows the name. It has an empty value, and its text is bytes 9 to 80 trimmed at the end, so `COMMENT = 'x' / y` reports the text `= 'x' / y` | A file whose such record the 0.4.1 reader reported with a value |
| An XISF `COMMENT` or `HISTORY` keyword with an empty value is `ValueKind::Commentary`, with the `comment` attribute as the text and an absent one as the empty text. "An empty value" is one test, here and in the row below: the `value` attribute is absent, empty or ASCII blanks only, which is the case the reader otherwise reports as kind `Other` with empty text. `value="''"` is the null string and stays a valued keyword | Every XISF file carrying one. With the row above, the two formats agree on what a commentary keyword is, which the writer needs |
| An XISF keyword with an empty `name` and an empty `value` is `ValueKind::Commentary` by the same rule | Every XISF file carrying one. The rule is here for the writer's sake alone: it is the form a blank-named FITS record takes in XISF, and without it such a record crosses under neither setting. It is a third change to reported metadata. *Commentary is commentary in both formats* grades the three rules |
| Block-valued properties are reported as the property-blocks design specifies, the shape of `PropertyValue::Unavailable` included. `Reader::read_property_block` and `Reader::read_property_blocks` are additions | Every XISF file with a property block, and code that matches on the variant |

The changelog entry opens with decoded output, and says that it does not move. That claim needs more
evidence than usual, because the write work moves code the reader calls. So does the property-blocks
design: `decode_text` and `decode_hex` decode an inline or embedded block from the shared header
text into one buffer, with no stripped copy, for the pixel path as for the fetch. The decoded bytes
and the error classes are the same, and the messages name the location form, `inline` or `embedded`.
Three things are compared against 0.4.1. The first is the test suite, on the default set and in the
three other test runs of § Lanes, `tests/normalization.rs` included. The second, over the corpus, is
every position's sample digest, error class and granularity under each `EqualLengthSubblocks`
reading. The third, over the corpus as well, is every reported keyword and property tuple, where the
only differences expected are those of the last four rows of the table above. Any other difference
is a defect.

#### Versioning of written output

For written output the contract is what it decodes to and what the plan says, never the bytes.

| A release that changes | Is |
| --- | --- |
| The bytes written for a document, with every reread result unchanged: an encoder upgrade, what a default level or `Subblocks::Auto` resolves to, element order, the version string in `XISF:CreatorModule` | Not breaking. Every release changes written bytes, since the version string is in them |
| What a reread of the output reports for some document and options: a sample bit, a keyword or property tuple, an attribute. This includes the output of a built-in converter | Breaking |
| A plan's verdict for some document and options: what is refused, a finding's `Effect` or `Cause`, a finding added to or removed from the list (a `Note` included), the order of findings, the class of a refusal, one of the twenty-four names a `Subject` carries | Breaking. A caller's skip logic and the converter tool's exit status depend on it |
| `Finding::detail`, a `Display` form, an error's text; a variant added to a `#[non_exhaustive]` enum | Not breaking, as for the reader's reason strings |

`CLAUDE.md`'s release rule asks each changelog entry the same question of a reread of written output
and of a plan's verdict; `tests/write_matrix.rs` and `tests/write_validation.rs` answer it.

#### Crate metadata

| Where | Value | Note |
| --- | --- | --- |
| `description` | "Pure-Rust reader and writer for FITS and XISF astronomical image frames" | "Pure-Rust" stays true of the default set |
| `keywords`, `categories` | `fits`, `xisf`, `astronomy`, `astrophotography`, `codec`; `encoding`, `parser-implementations`, `science`, `multimedia::images` | crates.io allows five keywords, and `decoder`, the fifth in 0.4.1, is false for half the crate |
| `repository` | Unchanged | The report address of a failed internal check is built from it, so the manifest is its one home |
| `[package.metadata.docs.rs]` | No `all-features` key: docs.rs builds the default set | `libzstd` gates no public item, so the pages are the same and no C is compiled to render them |
| `exclude`, `[[example]]` | `exclude` unchanged; one `[[example]]` table per file, with `path` and `required-features` | `examples/` ships: a table whose `path` is missing from the package fails `cargo package`. The crate-level documentation files live under `src/` for the same reason |

### Examples and the converter tool

Reading examples live in `examples/read/` under the names they have in 0.4.1, so every
`cargo run --example 01_header` line in the documentation and every row of
`tools/run-examples.sh` stays valid. Writing examples live in `examples/write/` and continue the
numbering. Each example is one file: no shared module, and no `main.rs` in either folder, which
Cargo would read as one example named `read` or `write`.

Cargo discovers `examples/*.rs` and `examples/<name>/main.rs` only. A file one level down with
no table is silently never built, and the `-D warnings` contract stops covering it with no lane
going red. So the manifest sets `autoexamples = false` and declares every example in an
`[[example]]` table with its `path` and its `required-features`: `read` for `01` to `07`,
`write` for `08`, `09`, `12`, `13` and `14`, both for `10` and `11`.

| Decision | Basis |
| --- | --- |
| **`required-features` names directions only, never a format** | `Reader` does not exist without `read`, so the direction is not optional. A format is a run-time answer: with `xisf` off a plan for XISF is refused with `Cause::Build`, and an example prints that finding and exits. Requiring `fits` or `xisf` would hide the examples from the configurations where that answer is the lesson |
| **Every file has a table, and every table is built** | In the `greps` lane, each path from `git ls-files 'examples/*.rs'` appears as a `path =` in `Cargo.toml`. In the `build` lane, after the default-feature build, a binary exists for each declared name, which catches a table whose `required-features` can never be satisfied |

**The writing examples.** Each teaches one thing. `examples/README.md` indexes both
ladders and what this set adds: the writer writes what the caller states, `plan` answers before
a file exists, a loss is listed with its item and cause, policy is the caller's and lives in a
converter, and `residency` is to a writer what `granularity()` is to a reader.

| Example | Arguments | What it teaches |
| --- | --- | --- |
| `08_write_image` | `[OUT_STEM]` | Start here. One `ImageSpec` built by hand, turned into a `Document` with `From`, three kinds of keyword, and `WriteOptions::new(format).write_file(path, &document, samples)` for both formats from one description. Each `WriteReport` is printed, and the `U16` image is seen going to FITS as `BITPIX = 16` under the flip without being asked |
| `09_lossless_query` | none | Ask before writing, with no sink in the file: a float image for XISF with no `bounds` (refused, and the finding names both corrections), the same with `bounds`, and an image with properties for FITS (not refused, not metadata-lossless, each loss listed). Then the four losslessness predicates, `require_lossless` turning the third into an error, and `residency` for both sink kinds |
| `10_streamed_copy` | `FRAME [OUT]` | A same-format copy that holds no image: headers into a `Document`, property blocks fetched with `read_property_blocks` over each list, then a second reader whose chunks go to `write_at(chunk.range().start, chunk.samples())`. It prints the residency the plan promised for each sink kind and writes to a discarding sink unless given a path, which must not exist yet, so it is safe to sweep and cannot overwrite its input |
| `11_converters` | `FRAME` | Metadata converters. Three attached to one options value per target: a property-to-keyword mapper, a float `bounds` supplier, and an `IMAGETYP` to `image_type` mapper (§ Metadata converters). The `Converted` findings are printed with the converter that made each, and a counter shows each converter ran once per plan. The same plans are then printed with no converter attached, so what each converter bought is a difference in findings |
| `12_multi_image` | `[OUT_STEM]` | Images of different geometry and sample format in one `Document`, document-scope keywords and properties, `Writer::image_index` and `remaining` driving the loop, the FITS layout that follows from the document and the same document under `FitsLayout::Extensions` |
| `13_xisf_codecs` | `[OUT_STEM]` | The XISF options as a table: each codec with and without shuffling, a level, a subblock size, a checksum, big-endian, `Normal` storage, an embedded block. For each it prints `ImageReport::compression()` and `stored_bytes()`, including an image of noise that no codec shortens. With `libzstd` off the zstd rows print the `Cause::Build` refusal. Its files are the set the PixInsight check opens (§ Detailed Implementation → Independent validation) |
| `14_sample_hooks` | none | A synthetic image through `SampleConverter::normalize()`, with a `SampleObserver` that reports the extent of the samples before and after and is read once `finish` has returned. The report shows the image as converted and not sample-lossless |

**CI runs the examples that need no frame.** A frame may not be committed, so the reading
examples run only against the corpus. Five writing examples take none:
`tools/run-examples.sh --synthetic` runs in the `build` job with no variable set, builds with
the default feature set, and grades exit status as the corpus sweep does.

| Step | What runs |
| --- | --- |
| 1 | `08`, `12` and `13` write their files under a temporary directory; `09` and `14` run |
| 2 | `astroframe convert` takes the synthetic FITS file to XISF with zlib, shuffling and SHA-1, which a default build writes, and takes that output back to FITS. It converts the multi-image pair in one invocation. It also converts a signed 16-bit FITS frame to XISF under `--lossy float32` with no `--bounds`; that run exits 0 because the converter states the range |
| 3 | The exit statuses, on purpose: a repeat without `--force` exits 1 and leaves the output byte-identical; `--dry-run` into an empty directory exits 0 and leaves it empty; `--dry-run --strict` over an input with a known loss exits 1; `--strict --lossy float32` and an unknown target exit 2; an input that maps onto itself exits 1 |
| 4 | `01_header`, `03_native_samples` and `04_metadata` over every file the chain produced. Here an exit of 1 is a failure: it is a file this crate wrote and then declined to read |

No output is compared: written bytes are not API, and the test suite owns bit identity. The
frames are synthetic gradients with invented keywords.

**The converter tool** is `astroframe convert`, a subcommand of the crate in `cli/`
([its design](2026-12-18-astroframe-cli.md)). It uses the public API of this library and nothing
else of it. Below, `convert` stands for `astroframe convert`.

```text
convert FRAME... --to fits|xisf [options]    frames and options in any order; `--` ends options
  --out-dir DIR | -o, --output FILE   where outputs go (default: beside each input; -o: one input)
  --force | -n, --dry-run             replace an existing output | print each report, write nothing
  --codec zlib|lz4|zstd [--shuffle]   XISF: compress blocks, byte-shuffled first
  --checksum NAME                     XISF: sha-1, sha-256, sha-512, sha3-256 or sha3-512
  --bounds LO:HI                      XISF: the range for images whose header reports no usable one
  --rgb                               XISF: RGB for images of 3+ channels that state no colour space
  --map ID=KEYWORD                    FITS: write property ID as keyword KEYWORD (repeatable)
  --strict | --lenient                refuse any loss | write what the specification forbids
  --lossy float32|float64             XISF: samples the target cannot hold become physical values
  -q, --quiet | -v, --verbose | -h, --help
```

| Decision | Basis |
| --- | --- |
| **The arguments are defined with `clap`** | `cli/` is a workspace of its own, so the parser reaches no user of the library |
| **The input format is the reader's own sniff; inputs are paths** | `Reader::format()` answers and file names are not consulted. Standard input is not accepted: the document is described before the first byte is written, so the tool reads headers and then pixels with a second reader, and a pipe cannot be read twice |
| **A setting of the other format is a usage error** | `--codec` with `--to fits` would refuse every plan at step 2a of § Errors → Write validation order. The tool says so once, before opening anything. A codec the build lacks is left to the plan, whose `Cause::Build` finding names the feature |
| **One options value serves every input** | It is built once, before the loop, and each input calls `options.plan(&document)` |
| **`--rgb` and `--map` are metadata converters; `--bounds` is a statement** | The first two are closures attached with `with_metadata_converter` when the flag is present, and each change is reported as `Converted` under the flag's name. `--bounds` needs the header's answer, which a converter does not see. So the header pass states the range on every float image whose header reports `Bounds::Unavailable` and on every image whose declared range the reader could not use, and prints that it did. A signed or scaled integer image is left alone: no range was ever stated for it, and `--lossy` states the range of what it converts |
| **`--lossy` is a built-in sample converter, narrowed** | `physical_f32()` or `physical_f64()` with `where_refused`, attached with `with_sample_converter`. The tool holds no sample arithmetic. An image the target holds exactly is written exactly with the flag present: the flag widens what converts and never degrades what already did. The flag takes the type so that the user chooses the precision. With `--strict`, `--lossy` is a usage error, since the two flags ask for opposite things |
| **`--lenient` sets `Conformance::Lenient`; `--strict` is `require_lossless`** | They are independent, as the two predicates are. Together they mean "copy everything the reader reported, or skip". `NonConforming` findings are printed with the losses and do not change the exit status |
| **No flag drops a refused image and writes the rest** | An output missing an image is a loss no finding lists, since the report covers what is written. For the same reason a declined position skips the whole input |

| Step | What the tool does with one input |
| --- | --- |
| 1 | `Reader::open(path)`, then a header pass: `next_image()` and `document.push_header(&reader.current_header()?)` for every position. An input that yields no image is skipped, and no empty document is planned |
| 2 | Every property the description holds as `PropertyValue::Block`, in either scope, is replaced with `property.clone().with_bytes(reader.read_property_block(block)?)` (§ Writing XISF → Properties). A fetch refused with a skip class leaves the description as it is: the tool prints the reason and the plan reports the property `NotWritten`, `ValueUnavailable`. The tool calls the per-block fetch because `Reader::read_property_blocks` ends at the first fetch that fails, and the tool carries every block that can be read |
| 3 | `options.plan(&document)`. The report is printed at the chosen verbosity |
| 4 | The verdict. A refused plan skips the input; with `--strict`, so does any loss |
| 5 | The output path is resolved and checked by the rules below |
| 6 | With `--dry-run`, stop. Every decision that needs no pixel has been made and nothing exists |
| 7 | The file is created under a temporary name in the output's directory with `create_new` and handed to `plan.seekable(file)`. A file is seekable, and that sink kind never holds more |
| 8 | A second `Reader::open(path)`; every chunk goes to `write_at(chunk.range().start, chunk.samples())` |
| 9 | `finish` returns the file and the report. `finish` flushes and does not sync (§ The API → Finish semantics), so the tool syncs the file and then renames it. On any failure after step 7 the temporary file is removed |

Steps 4 and 5 precede the stop, so `--dry-run` skips exactly the inputs a real run would skip,
and `convert --dry-run --strict --to fits *.xisf` answers "which of these convert without loss".
The temporary name and the rename are the tool's because `WritePlan::create` applies no policy.

| Output rule | Reason |
| --- | --- |
| The output is the input's stem plus `.fits` or `.xisf`, in `--out-dir` or beside the input | §9.6 requires the `.xisf` suffix for a monolithic file. `-o` with `--to xisf` and another suffix is a usage error |
| An existing output is kept and the input skipped, unless `--force` | A converter must not destroy a file because two names collided. The check guards against accidents and is not a lock |
| The output is never an input of the run, even with `--force`, compared after canonicalization | A same-format conversion with no `--out-dir` is refused for that input, with a message naming `--out-dir`. Converting `b.fits` and `b.xisf` together would replace the second before it is read |
| An output written earlier in the same run is never replaced, even with `--force` | `a.fit` and `a.fits` map to one output name, and `--force` would leave one output and no word about the other |
| `--out-dir` must exist | The tool creates files, not directory trees |

| Situation | Class from the library | The tool | Exit |
| --- | --- | --- | --- |
| Every input converted, or with `--dry-run` would be; reported metadata loss without `--strict` | none | Prints the reports | 0 |
| The input is not a frame, is malformed, or holds no image | `Malformed`, `Unsupported`, or none | Skips the input and prints the reason | 1 |
| A position is declined (tile-compressed FITS, complex samples) | The decline's class, from `push_header` | Skips the whole input and prints which position. A reader walks on past a decline. A converter's output claims to be the input in another format, and an output written without its second image breaks that claim with no finding to show for it | 1 |
| The plan is refused, `--strict` and it has loss, or an output rule fails | Read from the findings, which say more than the error | Skips; prints the refusing findings, the losses or the rule | 1 |
| A pixel read fails mid-copy, or the input changed between the two passes | `ChecksumMismatch`, `Malformed`, `LimitExceeded`; `InvalidRequest` from `write_at` or `finish` | Removes the temporary file and skips. For the second situation it says the input changed during the run, which it cannot tell from a defect of its own | 1 |
| Reading or writing fails at the operating system, or an internal check fails | `Io` | Removes the temporary file and stops the run: `Io` is the abort class, and a full disk fails every later input the same way. A `--skip-declined` or continue-on-`Io` flag is not offered | 3 |

Each input is converted independently, in command-line order, and a final line gives the counts.
A wrong command line exits 2 with nothing opened. A panic exits 101 and is a defect. These are the
statuses `tools/run-examples.sh` grades. Default output is one line per input: source, target,
verdict, counts of findings by effect. `--verbose` adds every finding, an `ImageReport` line per
image and the residency. Reports go to standard output, refusals and errors to standard error.
Once per XISF-reading run the tool prints what the reader never surfaces (§ Format support matrix).

**The corpus sweep** adds rows for the tool. Outputs go to a `mktemp -d` directory removed by the
script's exit trap. Each output is deleted as soon as it has been reread, because converted corpus
frames carry the coordinates their sources do. That is also why the grade is the exit status. A row
must come back 0 at least once over the pool, or a tool broken against every frame would look like a
tidy column of skips.

| Row | What it adds |
| --- | --- |
| `convert --to fits`; `convert --to xisf --bounds 0:1` | Every frame to each format. XISF inputs report their property loss going to FITS and still exit 0. The range is a sweep fixture, not advice |
| `convert --to xisf --codec zlib --shuffle --checksum sha-1 --bounds 0:1`; the same with `lz4` | Both default-build encoders on real pixels. Rereading verifies every block digest through the reader |
| `convert --lenient --to <the input's format> --bounds 0:1`; `convert --to xisf --lossy float32 --bounds 0:1` | The same-format copy of § Conformance → Same-format copies under `Lenient`, property blocks included; the built-in converter on the frames XISF cannot hold as stored, each under the range the converter states, since `--bounds` leaves those frames alone |
| `convert --dry-run --strict --to fits` | The query alone. The output directory must be empty afterwards |
| After each row that wrote a file: `01_header` and `03_native_samples` over the output | A status of 1 is fatal. `03` decodes every pixel, so it is a full reread |
| `10_streamed_copy`, `11_converters` | Frame first, no output path, so they write nothing to disk |

### Deliberate departures from the specifications

This section is the single home for these departures. The writer was derived from no other
implementation, so it has no divergences from prior art. It has only places where it declines what a
specification recommends, or reads an obligation narrowly. Every "must" and "shall" that binds an
encoder is met, except where a row opens by saying it is read narrowly or left to the caller. Each
row is pinned by a test. Every row except the one read strictly and the `INHERIT` row is written
under both values of `WriteOptions::conformance`, and none of those is ever `NonConforming`: under
the reading taken, the output conforms (§ Conformance).

| The specification says | The writer does | Why |
| --- | --- | --- |
| XISF §11.4.2: `XISF:CreatorOS` should be defined | Writes it only when `WriteOptions::creator_os` states it | Stated and never detected, so that the bytes do not depend on the build target. § Options |
| XISF §11.5.1: `bounds` should not be written for an integer image whose range is the format default | Writes a stated integer `bounds`, even at the default range | So that `Bounds::Declared` rereads as declared. An unstated one is not written |
| XISF §10.6.1: a block in which no subblock shrinks should be stored uncompressed | Done for an unshuffled block. A shuffled block keeps `compression` and stores every subblock raw | The stored bytes are in shuffled order and only the attribute says so. § Writing XISF → Compression |
| XISF §11.13: an element shared by several images should be written once and referenced | Never writes `Reference` or `uid`; a shared element is written under each image | The reader flattens the structure, so the writer would be generating identifiers for something no caller stated |
| XISF §11.5.1: `imageType` must be defined by acquisition software; §11.10: a mosaiced image shall carry a `ColorFilterArray` | Writes each when stated and derives neither | The obligation binds software that knows what the image is. Deriving either from FITS keywords is a metadata converter |
| XISF §11.4.1: `XISF:CreatorApplication` must name the creating application and its version; `XISF:CreationTime` is the time the unit was created | **Left to the caller.** Writes `creator_application` and `creation_time` as stated; unstated, `astroframe <version>` and the clock, read once | Whether the text names an application, and whether the time is the creation time, are the caller's statements. Byte-reproducible output needs a stated time. § Writing XISF → The `Metadata` element |
| XISF §8.3 admits number forms the published schema rejects (the binary, octal and hexadecimal forms of §8.3.2, surrounding white space, the non-finite floats) | In every number it formats, writes only forms both accept. A property's `value` is the caller's text, held to §8.3. The non-finite spellings are set by § Conformance | Where the writer chooses the spelling, the stricter of prose and schema wins. Whether the schema narrows `value` text further is not established here: the schema is fetched, never kept |
| XISF §10.4: `byteOrder` should not be used on a block of single bytes | Writes `byteOrder="big"` on a property block of a single-byte type when its `BlockBytes` says `Big` | So that `byte_order()` rereads as stated. The writer never swaps property bytes |
| XISF §8.4.4.4: a `TimePoint` value is an ISO 8601 date and time; §8.4.3: `format` is a format specifier; §8.4.3.1, §8.4.4.4: a `TimePoint` has no format specifier | **Left to the caller.** Writes both as stated and parses neither. A `format` stated on a `TimePoint` is written as stated | Checking them needs a date parser and a format-specifier grammar the reader does not have, and the reader reports both as text. § Writing XISF → Properties |
| XISF §11.1.6: a `String` property is character data or a data block | Writes character data for a text value and a block for raw bytes. Never writes a `value` attribute, and raises no finding for a source that used one | The reader reports the same text for either carrier and not which one, so no description states the attribute form |
| XISF §11.6: the data of a `FITSKeyword` must comply with the FITS 4.0 requirements for header keywords | **Read narrowly.** Holds the name, the character set and the value grammar to FITS. Writes one element per keyword whatever its length, including one no FITS record or `CONTINUE` chain could hold. Does not hold a reserved keyword to the type its definition gives, to an HDU kind, or to a position: `OBJECT = 42`, a table or tile-compression keyword and `END` are carried as text | Record length belongs to the eighty-byte card, which XISF does not have. Splitting into `CONTINUE` elements would show fragments to a consumer that does not fold. A unit has no HDU for a keyword to be misplaced in, `END` ends nothing, and the reader gives none of these a meaning, so a structural copy or a mistyped reserved keyword a source held is text that round-trips. § Writing XISF → Keywords |
| XISF §11.4 reserves the `XISF:` namespace and places its properties under `Metadata` | **Read narrowly.** An `XISF:` property stated on an `Image` is written there as stated | The reservation binds whoever coins a use. Dropping what a source stated on an image is a loss the specification does not ask for |
| XISF §8.5.6 constrains the parameters of a display function | **Left to the caller.** Checks no relation among the twenty values | The reader does not check the constraints either, so a source that breaks them round-trips |
| XISF §11.5.3.6: an application that processes an image records it in `Processing:History` | Carries the property and appends nothing | A change of container does not process the image |
| FITS §4.4.2, §7.1.2: a reserved keyword must be used only as defined | **Left to the caller**, except the type of the value, which `Strict` holds. This covers the date-time syntax of §9.1.1, the units of §4.3, the relations among the WCS keywords of §8 (`CDi_j` beside `PCi_j`), where in a primary header `BLOCKED` stands, and the `BINTABLE` and pixel-list forms of Table 22 in an image HDU, which §8.2 reserves without forbidding them there as §9.4 forbids `TIMEDEL`. A `DATE`-prefixed name the standard does not itself name (`DATEFLAG`) is not reserved at all: §4.4.2.2 binds a `DATExxxx` keyword only when its value holds a date | The writer judges names, types and grammar, never what a value says. § Writing FITS → Keywords never written |
| FITS §4.2.1.2: an orphaned `CONTINUE` record does not invalidate a file and is read as commentary | **Read strictly.** `Strict` leaves a commentary record named `CONTINUE` out, and `Lenient` writes it as `NonConforming` | The same sentence calls it a likely error, and it stands outside the long-string procedure the name belongs to. A `Strict` file holds nothing a validator queries |
| FITS §4.1.2.3: the space before a comment's slash is strongly recommended; §4.2: fixed format is recommended | Gives up each, in a fixed order, before dropping a comment or a value | Both are recommendations. Without the fixed order, a comment that fitted its source record could fail to fit this writer's record. § Writing FITS → Card rendering |
| FITS §4.4.2.4: it is recommended that `COMMENT`, `HISTORY` and blank-named records not contain the value indicator | Writes commentary text that opens with `= ` as given under those names, and the valued layout when a caller states a non-empty value there | The record conforms: the standard and the reader both read it as commentary whose text opens with `= `, so the commentary text rereads as stated and the stated value is `Altered`. Respelling the text would be a substitution |
| FITS §4.1.2.3: a keyword should not appear twice; §5.3: scaling keywords are not recommended beside floating-point data | Carries duplicate valued keywords, and a scaling pair beside floats, as stated | Neither is invalid and the reader reports both, so a FITS source that carried them must round-trip. Removing a duplicate is a choice between two statements |
| FITS Appendix K, which is informative and to which §4.4.2.6 refers: `INHERIT` should only be used in files that have a null primary array | Under `Lenient`, carries a caller's `INHERIT = T` behind an image-holding primary when the `INHERIT` table of § Writing FITS → HDU layout shows that no card of the first image reaches the extension through it. Under `Strict`, carries none | The hazard the appendix names is an inherited `BSCALE` or `BZERO`, and the table's condition excludes it. The recommendation is that of an appendix which is not part of the standard |
| FITS §4.4.2.1 defines `DATE` as the date the HDU was created | Writes none; a caller's `DATE` passes through | The writer synthesizes no keyword the standard does not make mandatory, and a clock value would make two identical writes differ |

## Alternatives

Each row is an approach that was seriously considered and rejected. The rows are recorded so
they are not re-litigated, and because several of them are the obvious answer: a later reader
who does not find the argument here will reach for them again. The rows are grouped by area. For
everything about reading, the tables of the library design and of the property-blocks design apply.

**The API and the input model.**

| Alternative | Why it was rejected |
| --- | --- |
| **`Header` as the writer's input, made constructible** | It would turn reader state into writer input (`granularity`, `decline_reason`, a four-state `Bounds`). It would need a dialect so that a `Vec<u16>` bound for FITS has a meaning. It would freeze `Header`'s construction as public API. `ImageSpec::from_header` gives the round trip without any of it |
| **The format as a type parameter** (`WriteOptions<F>`); **a non-generic `target` enum holding `FitsOptions` or `XisfOptions`**; **a table of which settings of the other format are harmless** | The type parameter keeps an XISF setting off a FITS writer at compile time. It costs every caller that picks the format at run time a generic function or a two-armed match. The enum field removes the misplaced-setting check of § Errors → Write validation order at compile time as well, with no type parameter. A caller that takes the format and the settings at run time, as the converter tool does, then writes the two-armed match and the misplaced-setting message itself. It nests every setter and every field assignment, `Subject::Setting` could not name a `WriteOptions` field, and `DecodeOptions` already carries a format-specific field flat. The table is a second rule to maintain for no caller. `format` is a field, so one options value names one target, and the plan refuses a misplaced setting |
| **A writer built without a plan; a writer that recomputes the plan; separate `Assessment`, `Plan` and `Refusal` types** | A writer that can be built without a plan is a writer whose losses nobody was shown. The agreement of query and write would then rest on a test instead of on the type. Recomputing the plan makes that agreement depend on converters being deterministic. One `WritePlan`, whose openers fail when it is refused, carries the proof with one type and no second failure type |
| **`WriteOptions::write` taking an `ImageSpec`** | The only way from a reader position to an `ImageSpec` is `ImageSpec::from_header`, which is image scope only. The shortest read-to-write path would then leave out the primary header's cards and the `Metadata` properties with no finding, because the plan never saw them. Taking the document, with `Document::from_header` to build it, makes the short path the complete one |
| **`push_header` keeps no record of an array-holding primary's list it left out, and the plan carries no `Note` for it** | The HDU-layout `Note` of § Writing FITS → HDU layout is a finding about FITS output, so it does not reach an XISF target or an extension pushed without its primary. There the later images would stop reporting cards the source's headers reported, with no finding. `ImageSpec::from_header` is the one form that takes image scope alone, and its doc comment says so |
| **Typed enums for the names a `Subject` carries** | Two more public types for twenty-four names. The strings are the field names, they are declared API, and one test walks every one. The price is that a misspelled name in a caller's match compiles and never matches |
| **Declaring images as they come** (a `declare` call and a reserved header budget) | The document's verdict could change after bytes are out. A budget can fail at `finish` with gigabytes on disk. It is an addition that changes no file already written (§ Deferred and out of scope) |
| **Document scope on each image, or decided by the reader's tags** | Document scope on each image needs a conflict rule and runs a metadata converter's document edit once per image. Scope decided by the reader's tags turns `KeywordOrigin` and `PropertyScope`, tags the reader set, into instructions. A `Document` holds document scope once |
| **A borrowed per-image writer; `write_chunk(&Chunk)` and `copy_image(&mut Reader)`; a helper that fetches a header's property blocks into a document** | The borrowed writer is a type and a per-image call to catch a short image one call earlier than `write_at` or `finish` does. `write_chunk` and `copy_image` are each one line over `write_at`. The fetch helper, a method of `Document` taking a reader, is not one line over `Property::with_bytes`: its loop has an order rule on a forward-only source and a rule about which reader fetches. That loop is `Reader::read_property_blocks`, gated on `read` alone and specified by the property-blocks design. All three would be the only items gated on `read` and `write` together |
| **Typed value constructors** (`Keyword::integer`, `Property::scalar<T>`); **fallible or validating constructors** | The reader reports text and does not reformat it, and the writer takes text for the same reason. Whether text can be written depends on the target and the conformance setting. A validating constructor would have to pick one rule, and a converter's keyword would then be judged differently from a reader's. Typed constructors are an addition (§ Deferred and out of scope) |
| **Block settings per image, by index** | An index goes stale when images are reordered. The reader reports no codec, digest or location per image, so no round trip needs one. One unit would also state several encodings. Settings are file-wide (§ Deferred and out of scope) |
| **Returning the sink from a failed `finish`**, in the manner of `std::io::IntoInnerError`; **syncing in `finish` for a writer `create` built** | Returning the sink is a second error type, for a caller who can pass `&mut sink` and keep it. Syncing in `finish` makes durability, which is a policy, differ by opener. The converter tool syncs before its rename |
| **Recording nothing of a source `bounds` the reader could not use, or refusing such an integer image** | If nothing is recorded, an integer XISF image the reader refuses to normalize is copied to one it normalizes over the default range, and no finding says so. Refusing the image stops a copy that loses no sample, over a file that is already non-conforming. § The API → The input model has the record and its finding |
| **`EncodeOptions` as the name; no `ImageSpec::with_sample_format`** | `EncodeOptions` matches `DecodeOptions`. But the objects are `Reader` and `Writer`, every write-side name follows the verb, and the options govern the description, the query and the converters as well as the `encode` modules. Without `ImageSpec::with_sample_format`, a caller that converts by hand builds a spec with `new` and copies eleven fields and two lists |
| **`with_converter` as the name of the metadata hook** | Beside `with_sample_converter` the bare name reads as the general hook. The hook is `with_metadata_converter` |
| **A parser and its formatter in one file per grammar** | The two are inverse functions, so a shared file would share a name and no code. Every writer change would also land in a file that the reader's "decoded output did not move" statement has to cover. What the directions share is tables, predicates and the value lexers. The one formatter in a file the reader calls is the quoting routine in `keyword_text.rs`, which both writers call: it sits under a `write` gate, so the reader neither calls nor compiles it (§ Detailed Implementation → Module layout) |

**The query, strictness, conformance and converters.**

| Alternative | Why it was rejected |
| --- | --- |
| **A preflight function beside the write path** | Two implementations of every representability rule, which drift apart without any test noticing. The plan is the object the writer is built from |
| **Strictness as an option** (a `MetadataLoss` policy in `WriteOptions`) | With the plan in hand it is one method, `require_lossless`, and needs no state |
| **Refusing any metadata loss unless the caller opts in** | XISF properties not reaching FITS is the normal case. A library that refused it would make the common conversion need a ceremony, and callers would learn to pass the flag that silences it. The query shows the loss before the write either way |
| **Counting every writer-owned item that is replaced or left out as a loss; counting none** | If every such item counted, no XISF to XISF copy would be lossless, because every conforming source carries the generated `Metadata` properties. A FITS source with `CHECKSUM` and `DATASUM` is in the same position for any target. Those items describe a byte stream the output does not have, and are `Note`s. If none counted, a stale `NAXIS3` or an `INHERIT = T` that is not carried would pass `require_lossless` unheard, though each states something about the image that the output contradicts or drops |
| **A metadata converter's removal counts against `is_lossless()`** | A converter that maps a property to a keyword removes one item and adds another, which is the use the hook exists for. The tool's `--strict` and `--map` could then never be used together, and whether the pair lost information is a judgement the library cannot make. `is_verbatim()` is the predicate for the caller who wants none |
| **A strict form per half, or for `is_verbatim()`; dividing refusals between the two halves by subject** | Each strict form is one `if` on a predicate with the plan in hand. Three more methods would quadruple the strict surface. A division by subject has no answer for a refused setting or an empty document, so a refused plan satisfies neither half |
| **A `Converter` trait with a journaled working copy of the document** | The journal is some thirty methods that re-create `Vec`'s. Its completeness rests on every mutation going through it. Comparison needs no API and cannot be bypassed. A trait can be added beside the closure without breaking it |
| **Fallible metadata converters; per-image and per-document hooks; converters the writer runs at write time** | Fallible converters give `plan` an error path it does not otherwise have, for a failure the report already expresses more precisely. With per-image and per-document hooks, a document-scope edit runs once per image and needs a rule for the disagreement. If the writer ran converters, one that consulted a clock would produce a file the query had not described |
| **Metadata-only converters**, with sample conversion left to caller code between reader and writer | Every caller that normalizes or widens would write a loop over every sample, around arithmetic the crate already pins. No report could say that a conversion happened. The shape taken meets the objections: the output type is `map`'s type parameter and is known without a pixel, the function is element-wise so no cut of runs changes its output, and a converted image is reported as converted and never as lossless |
| **Shipping a set of standard metadata converters** | Each encodes a policy: which property means which keyword. The example writes three, and they are the documentation of the hook. The built-in sample converters are arithmetic the library design already pins and carry no such policy |
| **A public trait for sample converters** (`output()` and `convert()`); **a chain of converters on one image** | The hook has one operation. Two methods could state one type and produce another, with per-image state behind a lock. A chain needs a scratch buffer per stage and a rule for what two exact stages compose to. A caller composes two functions in one closure |
| **A plan with any sample converter attached reports the samples of every image as converted** | A batch under `where_refused` would report the frames it stored bit for bit as converted. `samples_lossless()`, `is_lossless()` and `require_lossless` could not tell them from the frames it widened. The predicates are derived from findings alone, so this rule also needs a `Converted` finding on every image no conversion applies to |
| **A conversion function handed a whole run**, a slice in and a slice out with its position | It admits per-pixel calibration, dithering and a caller's own vectorized loop. It also admits a function whose output depends on where the writer cut the run or on the runs before it, and one that fills the wrong count. *Supply does not change bytes* would then rest on each converter's care, and a count check would join the write path. Normalization, widening and a caller's mapping of one type onto another are element-wise, and processing that depends on position or on earlier samples is outside this library (§ Deferred and out of scope) |
| **An observer on `WriteOptions`; a boxed observer that `finish` returns; `observer()` accessors, or `finish` returning an owned `O`** | The options are shared across a batch and across threads, so an accumulator there needs a lock and mixes the files of a batch. An observer the plan can see could also move a verdict. A boxed observer needs a downcast to give its results back. Lent as `&mut`, the results never leave the caller, on every path: after a failed `finish` and after a poisoned writer too, where a returned `O` is lost with the writer. An owned observer is for one that publishes elsewhere. The accessors are an addition a later release can make without breaking a caller |
| **`Lenient` writes whatever the bytes can carry; `Lenient` prefers the stated form wherever the reader accepts it** | Writing whatever the bytes can carry breaks the admission rule: a FITS value holding `é` fits a card and makes the crate's own reader refuse the file. Preferring the stated form makes output less conforming than it has to be, as a lower-case name in the name field would where a `HIERARCH` record holds it. The stated form is the fallback, used only where `Strict` reports a loss |
| **Written outside the specification reported as a `Note`, or as `Altered`** | As a `Note`, "is my output conforming" becomes a search of texts. As a loss, a `Lenient` copy that rereads identically fails `require_lossless`, which is the one thing the caller chose `Lenient` to get |
| **`Strict` losses keep `Cause::TargetFormat`** | A caller could not tell a loss the setting lifts from one nothing lifts without parsing `detail()` |
| **Under `Strict`, an attribute outside its rules is left out and the image written** | Leaving out a `ColorFilterArray` or a colour space changes what the image is said to be, which is why the reader declines over an unreadable one. The refusal names both corrections (§ Conformance → Findings and their wording) |
| **A conformance setting per rule or per target; `ConvertContext::conformance()`** | A caller who wants one rule relaxed and another kept strips the items that break the kept rule with a metadata converter, and `Conformance` and `WriteOptions` are both `#[non_exhaustive]` (§ Deferred and out of scope). The caller who attaches a converter chose the setting on the same options value, so the accessor is an addition for a shared converter library that asks |

**Sinks, streaming and memory.**

| Alternative | Why it was rejected |
| --- | --- |
| **`Write`-only sinks; a sequential XISF sink that refuses compression and checksums** | With `Write`-only sinks, compressed XISF to a file holds every stored block, which a seekable sink avoids. A refusing sequential sink follows the reader's refusal of a block behind the cursor. But that rule guards against a buffer sized by untrusted input. Here the data is the caller's and `residency` states the cost before the write |
| **The sink mode in the type** (`Writer<K: Sink>`, or reuse of `Sequential` and `Seekable`) | Those structs carry reader state, and a sink-kind parameter makes `finish` return `K::Inner`. A private mode suffices |
| **Compressing twice, or spilling stored blocks to a temporary file, on a plain sink** | Compressing twice doubles the encode time to save memory the plan already reported. Spilling is hidden filesystem behaviour in a library that takes a `Write` |
| **Plane-wise streaming shuffle** | It holds `(n-1)/n` of the block instead of all of it, a saving of an eighth to a half, for a second shuffle path whose output must equal the first's |
| **Runs accepted at any offset** | Every image would become `Residency::Image`, to serve a source order no reader produces |
| **Hard caps on the writer's own buffers; a writer-side `Limits`** | The reader caps allocations because a file states sizes the caller cannot inspect first. The writer's sizes come from the caller's document and are reported by `residency` before any allocation. A cap would refuse legitimate large frames by default and protect nobody who reads the plan |
| **A temporary file and rename, or a `BufWriter`, inside `create`; truncating or rolling back after a failure; padding an incomplete image on `Drop`** | Hidden filesystem policy, and impossible on a plain `Write` sink: the prefix is the caller's on every sink. The writer already buffers a run at a time, so a second layer copies every byte twice. The only bytes available for padding are invented samples |

**FITS.**

| Alternative | Why it was rejected |
| --- | --- |
| **Accepting the Table 11 pair beside `U16`, `U32` or `U64` on a FITS target, as a restatement of what the writer states** | The pair would mean two things. By step 1 of the library design's § Normalization, which is the only definition of a physical value, `U16` beside (1, 32768) denotes the sample plus 32768, and the file the flip writes decodes to the sample. No `Header` reports the combination, so refusing it costs no read-then-write path, and stating nothing writes the same file. With it refused, the images accepted on both targets, the images that denote unsigned integers and the images the built-in converters take are one set (§ Sample encoding) |
| **The library stores the bits it is given, and the Table 11 flip is the caller's; dropping `BLANK` beside flipped samples** | Both formats define the mapping as the same integers, exact for every value. Without it, the ordinary camera frame cannot cross formats unless caller code touches every sample. §4.4.2.5 defines `BLANK` against the stored value and gives the unsigned 16-bit case as its example, so the card stays true under the offset |
| **Filter every owned keyword and format every structural card afresh; omit an empty comment** | Under fresh formatting, comments on `BITPIX`, `NAXISn`, `BZERO` and `EXTEND` vanish without a finding, where an agreeing copy is the card. Omitting an empty comment gives cleaner cards from XISF sources, and a finding on nearly every one of their keywords |
| **Write `BSCALE` and `BZERO` card by card**, each only when it differs from its default | Closer to a source that carried one card, and equally conforming. A reader would have to default one half of a pair the file depends on |
| **Truncate what does not fit, or replace an unrepresentable character with `?`; upper-case an exponent or quote an unquoted string on the caller's behalf** | Truncating or substituting is the silent repair § The organizing principle: write what the caller states excludes. Upper-casing or quoting reformats value text. A metadata converter can do either and is then named in the report |
| **Multi-record comments on a continued string; re-emitting an orphaned `CONTINUE` as `COMMENT`** | The reader keeps the last record's comment only, so everything before it would be written and never read back. Re-emitting as `COMMENT` changes the name of a keyword the caller did not ask to rename |
| **A layout derived from the document as the only form; a data-less primary always** | The document cannot say whether the consumer reads the primary HDU alone or requires every image in an extension, so `FitsLayout` states it. As the default, a data-less primary would give a single-image file an HDU nobody stated, and a FITS to FITS copy of the commonest file would change shape |
| **The `Strict` finding for an `INHERIT = T` that `Lenient` carries has cause `WriterOwned`; the carried card is `NonConforming` under `Lenient`** | With `WriterOwned`, the one loss the setting lifts outside `Cause::Conformance` could be told from a loss nothing lifts only by reading `detail()`, and a document with no `Conformance` finding would have two outputs. The cause follows what would lift the loss. `NonConforming` is for a form the specification does not allow, and §4.4.2.6 reserves the keyword and fixes its place, so the carried card conforms: marking it would make `is_conforming()` false for conforming output |
| **Never carrying `INHERIT = T`, under either setting; carrying it wherever the source had it; carrying it under `Strict`** | If it is never carried, a multi-extension source that holds the card never copies metadata-lossless, and under `Lenient` every file the reader accepts is meant to copy whole. Carrying it wherever the source had it conforms, but leaves the scaling and row order a reread applies to depend on which cards the layout put in which header. Carrying it under `Strict` makes what an extension means depend on a convention outside the standard, in output meant for any software (§ Writing FITS → HDU layout) |
| **Blank records reserved before `END`** | They serve software that edits headers in place, which this writer does not do (§ Options → Declined) |
| **Never emitting `HIERARCH`** | Every keyword with a long or mixed-case name, which the reader reports from real files, would be dropped on a FITS to FITS copy |
| **Natural-length strings as the only form** | Editions of the standard before 4.0 required eight characters, a file is read by software of every age, and the padding rereads as the same tuple. A caller matching another writer's cards states `FitsStringPadding::Natural` |
| **No finding for `Gray` on several channels going to FITS** | Every XISF image with alpha channels would convert to FITS "losslessly", with the designation of those channels gone |
| **Changing the reader's commentary reporting for XISF alone, or not at all** | With the change for XISF alone, FITS records under `COMMENT`, `HISTORY` or a blank name are still reported as valued when `= ` follows the name. Such text does not round-trip, and a later release would move reported metadata a second time. With neither change, commentary written to XISF rereads with another kind and is `Altered` |
| **An XISF `COMMENT` or `HISTORY` keyword reported as commentary whenever its reported value is empty, the null string `''` included** | Under those two names the null string could not be told from an absent value, which the reader keeps apart everywhere else. `Keyword::string("COMMENT", "")` is a valued keyword in XISF, and a row of § Conformance |
| **The reader trims an assembled string at the end of its chain; the writer keeps a trailing blank by writing `'x &'` and `CONTINUE  ''`** | The first moves reported metadata for every file that holds such a chain, to remove a difference the standard calls not significant (§4.2.1.1); the copy's loss is an exception of § Conformance → Same-format copies under `Lenient` instead. The second spends a record on characters that are not significant, and is unavailable under `Strict` for a keyword the standard defines, so the finding would stay conditional |
| **Reserving the whole `DATE` prefix** | §4.4.2.2 binds a `DATExxxx` keyword only when its value holds a date, and the writer judges no value's content. The prefix would only refuse `DATEFLAG = T` and forbid a chain under names the standard does not define |
| **No commentary rule for an XISF keyword with an empty `name` and an empty `value`** | A blank-named FITS commentary record would have no XISF form that rereads as commentary, and would be `NotWritten`, `TargetFormat`, under both settings. The price of the rule is a third change to reported metadata in 0.5.0, for XISF files that hold such a keyword |

**XISF.**

| Alternative | Why it was rejected |
| --- | --- |
| **A fixed header budget** (reserve, say, 64 KiB and fail at `finish` if the header is larger) | The plan can compute the exact maximum, so a budget adds a failure after the pixels are on disk and removes nothing |
| **White space between root children as the slack; indenting the header** | White space as slack is legal under §9.5, but it makes the stated header length count padding as header; the unused space of §9.2 exists for this. §9.5 licenses white space between root children only, and inside a `String` property white space is the value |
| **`quick-xml`'s writer with a custom escaper; CDATA sections for `String` properties** | `quick-xml`'s writer owns attribute quoting and event framing, and the emitter must guarantee two renderings of equal structure. Nine element shapes do not need a framework. With CDATA, `]]>` inside a value needs splitting, and character references cover every case with one rule |
| **Writing `colorSpace="Gray"`, `pixelStorage="Planar"`, `byteOrder="little"` explicitly** | Harmless, and not what the source said. The reader reports the default either way |
| **Defaulting a float `bounds` to `0:1`, or computing it from the pixels** | A `0:1` default is the plausible-looking wrong answer the reader refuses to read back. Computing it needs the pixels before the header and is a claim about meaning |
| **Generating a `uuid` for every image; deriving `ColorFilterArray` from `BAYERPAT`, or `imageType` from `IMAGETYP`** | A generated `uuid` needs a random source held to §11.5.2's quality bar and makes output non-reproducible, to state an identity nobody assigned. The derivations are interpretations with competing conventions, which a metadata converter exists for |
| **`creator_application` required; detecting the operating system; the source's `XISF:CreationTime` moved to `XISF:OriginalCreationTime`; a fixed epoch without a clock** | Requiring `creator_application` is stricter to §11.4.1's wording and makes the one-call path need a setting. Detection makes `XISF:CreatorOS` the only bytes that depend on the build target. Moving the creation time is a translation between identifiers on a loose reading of §11.4.2. A fixed epoch is a false value in a mandatory property, where the plan refuses and names the setting |
| **Emitting long strings as `CONTINUE` elements** | Identical on reread through this crate, and fragments to any consumer that does not fold |
| **Document keywords going to XISF left out; those under a name the FITS writer owns written under every image, or always `NotWritten`** | If they are left out, a multi-extension file's primary header vanishes from its XISF copy. If those under a writer-owned name are written under every image, each image carries two `BITPIX` and two `NAXIS` records that disagree, and a consumer that takes the last reads 8 beside 16-bit samples. If they are always `NotWritten`, the commonest multi-extension source is never lossless going to XISF, over four cards that say only that a header had no array |
| **Scalar property text unchecked under `Strict`; `TimePoint` and `format` text checked as well** | §11.1.4 says the value shall be a valid serialization of its type, and §7 forbids an encoder to generate an element that is not. Unchecked, the conformance claim would rest on the caller's text. The check is four grammars the reader already parses. Checking `TimePoint` and `format` text needs a date parser and a format-specifier grammar the reader does not have, and both are listed as departures |
| **Leaving out an identifier §11.4 defines when it is stated on an `Image`** | The reservation binds whoever coins a use. Dropping what a source stated there is a loss the specification does not ask for |
| **The FITS fit rules run on an XISF target, or a `Note` on each `FITSKeyword` no FITS record could hold** | Under the fit rules, an XISF to XISF copy would drop or shorten what the source held and the format holds. It would do so to protect a FITS conversion nobody asked for, and that conversion reports the same items when it happens. The `Note` is a finding on every long `HISTORY` line of every XISF file |
| **`XISF:CompressionLevel` written only when `Compression::level` is `Some`, or left out by a `bool` on `WriteOptions`** | The level is a fact of the file either way, and two units with identical blocks would differ by whether the caller spelled the default |
| **Every compressed block split at 4 MiB** | The noise planes of a shuffled block would be stored as uncompressed subblocks, which only a Revision 2 decoder reads (§ Writing XISF → Compression has the counts). The price of leaving it whole is memory, which `residency` reports, and `Subblocks::Bytes(n)` gives the split to the caller who wants it |
| **Rewriting a shuffled block in natural order when nothing shrank** | A second pass and a mid-stream seek for a block of noise |
| **A repeated `uuid` refused under `Strict`** | §11.5.2 requires uniqueness of `id` alone. A source flattened from `Reference` elements that states a `uuid` would not copy under `Strict`, over a rule the specification does not state |
| **The type of an identifier §11.5.3 defines left to the caller** | The section reserves its identifiers for the uses it describes, and each definition gives a type. A FITS reserved keyword and a §11.4.2 identifier are held to theirs, and `Strict` output would otherwise claim less on this target. The price is that a source whose writer used another type loses that property under `Strict`, with a finding that names `Lenient` |
| **Deferring `byte_order` and `location`, or `location` alone** | No round trip needs either, which is true of every block setting, since the reader reports none of them. A consumer on a big-endian host and one that receives the header alone can each require its form. The reader reads both back, and that is the admission rule |
| **Attached property blocks after the pixel blocks, as the corpus's files have them; shuffled property blocks** | A plan-first copier fetches every property block before the first pixel, so on a forward-only source that layout makes this writer's own output uncopyable. Shuffling needs an item size, which `String`, `Other` and scalar-typed blocks lack, and the blocks it would serve have a median size in the corpus of 16 bytes (§ Deferred and out of scope) |
| **`Lenient` never writes a block under a scalar, complex or `TimePoint` type** | The reader reports such an element as a block and returns its bytes, so a file that holds one would not copy whole, against the same-format guarantee. `Strict` leaves it out |

**Errors and hardening.**

| Alternative | Why it was rejected |
| --- | --- |
| **An `Error::Refused` or `Error::Lossy` variant carrying the report; a second error type for the writer** | A refusal variant is a fifth skip class handled exactly as `Unsupported`. It duplicates what the plan already holds, and would exist, unreachable, in builds without `write`. With a second error type, a converter tool is generic over two error types to express one batch loop. That is the argument that rejected per-format errors |
| **The class of a refused plan taken from its most severe finding** | Needs a severity order over causes that nothing else in the design defines. First-in-order is determinate with the order alone |
| **`InvalidRequest` for every ill-formed document, wherever its values came from; `Unsupported` for every refused plan** | An `imageType` outside Table 12 or `Rgb` on one channel is something a reader reports from a file. On the one-call path, where no plan is consulted, `InvalidRequest` for every such document would stop a batch as a program bug over one odd input. `Unsupported` for every refused plan loses the class for the mistakes that really are the caller's |
| **A plan refused over `limits` classed `Unsupported`; a refused allocation classed `LimitExceeded`** | The library design gives a tripped cap `LimitExceeded`, and its remedy, raising the cap, is the right one here. For a refused allocation, no configured cap tripped, so the error is `Io` with `ErrorKind::OutOfMemory` |
| **A failed internal check as a panic, as the reader has it; as `InvalidRequest`; as a `debug_assert`** | § Errors → A failed internal check argues the first two. A `debug_assert` is absent from a release build, where the failure it guards is a header written over the first block and `Ok` from `finish` |
| **A subblock size that shrinks under `cfg(fuzzing)`** | The target would then exercise a library nobody ships. `Subblocks::Bytes(n)` is drawn from the fuzz input and reaches the splitter through the public API |
| **`skipped_block_bytes` compared with each XISF stored block** | The XISF reader skips from wherever its cursor stands to the block it wants, in one read-and-discard. A forward-only reader that takes the last image alone crosses every block ahead of it, so a per-block measure leaves output with no note that such a reader refuses |
| **Refusing any output the default reader refuses**, a shuffled or checksummed block past `materialized_bytes` included | A caller who raised its limits to read a frame could not write it back, and shuffled compression is the ordinary way to store a large mosaic. Such output is a `Note` |
| **The converters ahead of the settings checks; the two `Invalid` settings checks alone ahead of the converters** | With the converters first, a sample converter's decline (`Unsupported`) precedes an ill-formed setting (`InvalidRequest`). A batch loop then skips every frame the converter declines, and the fault in the options shows only at the first frame it accepts. The settings checks read nothing in the document, so judging them first costs nothing. Placing the two `Invalid` checks alone ahead leaves the build check apart from the group it belongs to, for no caller |

**Features, packaging and encoders.**

| Alternative | Why it was rejected |
| --- | --- |
| **A separate `astroframe-write` crate** | The shared metadata types, spelling tables and keyword predicates would be reachable by version range. That admits builds where reader and writer disagree on what a keyword is. Features give the same trimming with no such seam |
| **A disabled direction keeps its types and fails at run time, as a disabled format does** | A `Reader` that can never be built is dead surface, and `read` off would then remove nothing |
| **`read = ["dep:quick-xml"]`; separate features per direction and format** (`fits-read`, `xisf-write`, …) | With `quick-xml` under `read`, every `read` + `fits` build compiles an XML parser, where a FITS-only reader has no dependency beyond `thiserror` and is the commoner consumer. Per-direction features express the `quick-xml` case exactly, but their powerset is full of builds that read one format and write the other, and a caller cannot say "FITS" or "writing" in one word |
| **`fits` and `xisf` imply `read` for one release, to soften the break** | Two breaking releases in place of one, and `write` without `read` would not exist in the first |
| **Pruning the powerset with `cargo hack` grouping; `libzstd` inside the powerset; `cfg` aliases from a build script or item-wrapping `cfg` macros** | Pruning drops the behaviourally redundant combinations, which are where wrong gates show, and adds a CI tool to save under a minute. `libzstd` inside the powerset is 64 combinations for one call site. The `cfg` aliases are a build script for every consumer, or gated code hidden from `rustfmt` |
| **`--all-features` kept as the spelling of "everything pure Rust"; docs.rs keeps `all-features = true`** | With `libzstd` in the manifest, keeping that spelling makes it false, and its consequences are silent. `all-features = true` on docs.rs compiles libzstd from C to render pages that are identical without it |
| **`ruzstd` as the zstd encoder, alone or as the default beside a C feature** | At version 0.9.1 its encoder gave the largest and slowest output of those measured: about 17 percent larger and 5 to 13 times slower than libzstd's, more stored than zlib level 1, and no gain on unshuffled `Float32` (2026-12-07, § Dependencies → Measurement record). It also costs a call-shape rule, a hand audit at every bump and a cross-decode test. A default build writes no zstd and the plan says so |
| **A younger pure-Rust zstd encoder (`zrip`, `structured-zstd`) as the default** | libzstd-grade output from crates under a year old when surveyed on 2026-12-07 (`zrip` 0.8.35, `structured-zstd` 0.4.4), with an MSRV of 1.89 and 1.92. The first emitted single-segment frames above the reader's window cap, and the second has about 1,600 `unsafe` sites (§ Deferred and out of scope) |
| **A caller-supplied encoder** | It moves the dependency, and the hardening of its call, to every consumer |
| **libzstd in the default feature set** | The default graph would stop being pure Rust, and `wasm32` would stop building |
| **`lz4hc`: a C binding in this release; a `Codec::Lz4Hc` variant that always refuses; fast LZ4 output under the `lz4hc` label** | For a second C feature, the binding buys six to nine percent over fast LZ4 on shuffled data, which `zstd+sh` beats at any level (§ Deferred and out of scope). `Codec` lists what the crate can produce, and a variant is added on the day an encoder exists. Mislabelled bytes would decode, and the label would misdescribe how they were produced |
| **Switching `flate2` to the `zlib-rs` backend** | Its level 1 expands unshuffled `Float32`, and `flate2` has one backend per build, so the reader's inflate would change with it |

**Testing and examples.**

| Alternative | Why it was rejected |
| --- | --- |
| **Grade the writer against the reader's fixture builders; build the reader's fixtures with the writer** | XML attribute order and white space are free choices, so equality would be brittle. The FITS builder pads data with spaces and truncates long cards, so agreement with it would be agreement with two defects. In the other direction every reader test would depend on the writer, and bytes a person typed would be replaced by bytes a program under test produced |
| **Golden files of compressed output** | Any encoder upgrade, a level, or the `libzstd` feature changes them. Only decoded samples are stable |
| **The reader's own parser and assertions on bytes as the only check of the XML** | The emitter and its escaper are hand-written. The escaper exists so that a conforming processor sees the stated text after attribute-value normalization, and `quick-xml` does not test that. `roxmltree` is a dev-dependency and stays out of the default graph |
| **An independent LZ4 decoder in CI** (the C `lz4` crate in the `libzstd` lane) | A second C build, and a crate whose last release was 23 months before the encoder survey. liblz4 decodes the synthetic set once, maintainer-local (§ Independent validation) |
| **An `arbitrary`-derived structured fuzz input** | It would put `arbitrary` in the crate's dev-dependencies, since the stable replay lane decodes the same corpus, and would make a hand-written seed unreadable |
| **Run the examples from an integration test in place of the script** | Cargo exposes built binaries to tests through `CARGO_BIN_EXE_*` for `[[bin]]` targets and not for examples. A test still reaches the example binaries a full `cargo test` builds in the same run, in the profile's `examples/` directory, and `tests/write_examples.rs` runs them for the behaviours a test states precisely. A test target run alone (`--test`) builds no example, so it grades whatever binary is there; the script builds before it runs, which is why it, and not a test, is what the `build` job and the corpus sweep run |
| **The converter as a `[[bin]]` target of the library or a member of its workspace; a `--verify` flag for it** | Either would put an argument parser in the library's dependency graph or lockfile. The crate in `cli/` is a workspace of its own. `--verify` would be the cross-format comparison rule, with two whole images in memory, in a converter. The corpus round trip is that comparison |

## Acceptance Criteria

Every item is observable and checkable, and a review grades the implementation against this list.
Criteria are referenced by name, since numbers shift. The two tiers of evidence are the library
design's, under the same rule: committed fixtures run on every push, and the corpus is reached only
through `ASTROFRAME_CORPUS`, which no CI lane may set. A criterion grades `Strict` output unless it
names `Lenient`. "Equal" means the rules below, held once in `tests/common/roundtrip.rs`.

| Compared | Rule |
| --- | --- |
| Native samples, same format | Variant and `to_bits()` equality through the test suite's `Native` type, which stores floats as bit patterns. `assert_eq!` on two `Samples` is never used: it accepts `-0.0 == 0.0` and rejects equal NaN patterns |
| Native samples, across formats | `to_bits()` equality for `U8`, `F32`, `F64`. For a Table 11 pair, equality of the unsigned integer (the stored signed value flipped in integer arithmetic in the test, never by the crate) and of the normalized `f32` bits (§ Sample encoding) |
| Keywords | The ordered sequence of (name, value text, `ValueKind`, comment), duplicates included, at the scope stated, over the keywords the writer does not own. The keyword equivalences apply (§ The losslessness query → What lossless means, per category). A writer-owned keyword is compared as a fact: what it states is checked against the reread image, and its text and comment only where the plan says the copy is the card |
| Properties and attributes | The ordered sequence of (id, type, value text, format, comment) at each scope, the two scopes compared apart, a block value by the definition of a lossless copy in [the property-blocks design](2026-12-12-astroframe-property-blocks.md), § The writer-facing contract; every `Header` accessor equal |

### Numeric correctness

1. **Exhaustive 16-bit round trip.** A 256 × 256 image of all 65 536 levels is written and reread,
   with no converter attached, on every path a 16-bit sample takes: `U16` to XISF, `U16` to FITS
   (the flip), `I16` to FITS, and FITS `I16` under (1, 32768) to XISF. Zero mismatches.
2. **The Table 11 flip is asserted on the emitted bytes.** With no reader, which could hide a wrong
   flip: bytes `2i` and `2i + 1` of the data unit equal `(v ^ 0x8000).to_be_bytes()` for all 65 536
   `U16` values, and likewise at 32 and 64 bits over `{0, 1, 2^(n-1) - 1, 2^(n-1), 2^(n-1) + 1, 2^n
   - 2, 2^n - 1}`. The 64-bit `BZERO` is `9223372036854775808`.
3. **Same-format round trip is bit-identical for every sample type.** The six FITS types (unscaled,
   under their Table 11 pair, and under (0.5, -3), which is applied to nothing) and the six XISF
   formats, over integer extremes, mid-range values and 257, and over both zeros, a subnormal, the
   infinities and quiet and signalling NaNs. The float rows also run on `i686` and `wasm32-wasip1`,
   in `tests/write_roundtrip_memory.rs`.
4. **Cross-format round trip returns the same samples, and two crossings return the same bits.** At
   16, 32 and 64 bits a Table 11 image crosses each way with equal unsigned integers and normalized
   bits. A double crossing returns the starting file's native bits and its `BSCALE` and `BZERO`
   cards, each of which is a `Note`, `WriterOwned` on the XISF leg.
5. **Every row of the sample-encoding table has its verdict pinned.** For nine formats, five scaling
   states and two targets, a test asserts `ImageReport::stored_format()`, `scaling()` and
   `unsigned_offset()`, or a `Refused` finding with the stated cause, and builds no pixel buffer.
   The five states are none, (1, 0), the Table 11 pair of the type's width (that of 16 bits for
   `U8` and the floats), another integral pair and a fractional pair. `U16`, `U32` and `U64`
   are `Refused`, `Invalid` under the last three on both targets, and the opener returns
   `InvalidRequest`.
6. **Supply does not change bytes.** Under a stated creation time, `write_image` and `write_at` give
   byte-identical files for runs of one sample, one row, 7919 samples (a prime that straddles rows,
   channels, the run buffer and a subblock boundary) and the reader's chunks, in both feed orders.
   Across sink kinds the stored blocks, and the FITS data units, are identical.
7. **Differential FITS check, for writing.** `fitsrs` reads every FITS file the fixture suite
   writes: samples, image count and per-HDU lengths equal the expectation, computed by the integer
   flip for unsigned input. Gated on `write` and `fits` only, it runs without `read`.
8. **Float text reparses to the same bits.** The formatter of `bounds`, `offset`, `Resolution`,
   `DisplayFunction`, `BSCALE` and `BZERO` is tested over boundaries (zeros, subnormals, 0.1, 1/3,
   2^53 ± 1, `MAX`) and 2^20 seeded bit patterns: the text parses back to the same `f64`.
9. **Every stored form decodes to the input.** `tests/write_matrix.rs` generates every set of
   § Options → The test matrix, the core product on a 5 × 3 image (9,072 units under `libzstd`,
   6,480 without). A crossed set is never pruned: reductions are made in image size. Named shapes
   cover what no set reaches: a block just over 4 MiB, which `Subblocks::Auto` splits when
   unshuffled and leaves whole when shuffled; a block whose first subblock is incompressible
   (`c == u`) and whose second is not; nothing shrank; shuffle on one-byte samples. A subblock
   compressed to exactly `u` bytes is never emitted, since the reader takes that pair as raw.
10. **Every level decodes to the input, and the level property states it.** Each admitted level
    (zlib 1 to 9; zstd 1 to 19 under `libzstd`) rereads equal, with `XISF:CompressionLevel` matching
    a literal table. Zlib 0 and 10, zstd 0 and 20, and any LZ4 level are `Refused`, `Invalid`, in
    every build: without `libzstd` the zstd cases carry that finding after the `Build` finding of
    step 2b.
11. **A stated subblock size is honoured exactly.** `Auto`, `Whole` and `Bytes(n)` for `n` of 7, 256
    and the block's length and one either side, crossed with spelling, checksum, location and sink:
    the `subblocks` attribute matches the stored pieces. More than `limits.subblock_count` pieces is
    `Refused`, `ReaderLimits`; `Bytes(0)` or above 2^30, `Invalid`.
12. **Normalized output is the reader's normalization.** For all nine formats, output through
    `SampleConverter::normalize()` rereads as the bits `read_image_into` gives the source,
    exhaustively at 8 and 16 bits; it declines exactly where a header reports `Bounds::Unavailable`.
13. **Physical values are exact where the table says so, and defined elsewhere.** `physical_f32()`
    and `physical_f64()` are exhaustive at 8 and 16 bits, and at 32 and 64 bits match literals
    either side of 2^24 and 2^53, at the extremes, and for the `I64` value that reaches `0.0`. A
    signed `I16` FITS image through `physical_f32().where_refused()` plans for XISF under `Strict`
    with `bounds` of -32768 and 32767. A range stated on the image is written in its place. Under
    `BSCALE = 0` the converter states no range, and under `Strict` the XISF plan is refused for want
    of one: `Refused`, `Conformance`, `Subject::Attribute("bounds")`.
14. **A conversion does not depend on how samples arrive.** Each built-in and one `Conversion::map`
    closure give byte-identical files under every supply, and the closure's function is called
    exactly once per supplied sample.

### Byte-level conformance

A reader is a lenient judge: this crate's accepts a FITS data unit padded with spaces, and `fitsrs`
checks no padding. What a reader forgives is asserted on the bytes by tests that call no reader.

15. **One whole file per format is written out as a literal.** A 2 × 2 `UInt16` image with a string
    keyword, a commentary keyword and, for XISF, a property: 36 typed 80-character lines and the
    data unit, or the preamble, header text and eight sample bytes. The XISF text has one spliced
    token, `env!("CARGO_PKG_VERSION")`, and the test computes the header length and the block
    position from it, so a version bump moves no literal. Layout is pinned nowhere else.
16. **FITS structure, asserted on bytes.** Over each layout, channel count and `BITPIX`:

    | Assertion | Rule |
    | --- | --- |
    | File length is a multiple of 2880 and nothing follows the last block; every header byte is 0x20 to 0x7E | §3.1, §3.2 |
    | The primary opens `SIMPLE`, `BITPIX`, `NAXIS`, `NAXISn`, and an extension `XTENSION= 'IMAGE   '`, `BITPIX`, `NAXIS`, `NAXISn`, `PCOUNT = 0`, `GCOUNT = 1`, nothing between, each fixed-format: `XTENSION`'s string opens in byte 11 and closes in byte 20, and every other value ends in byte 30 | §4.4.1, §4.2, §7.1.1 |
    | Each mandatory keyword occurs once; no `SIMPLE` or `EXTEND` in an extension, no `XTENSION` in the primary; one channel writes `NAXIS = 2` and more write `NAXIS = 3`. `END` sits in the last header block with bytes 9 to 80 blank, and the block is space-filled after it | §4.1.2.3, §7.1.2, §3.3.1 |
    | The data unit starts at the next block, is big-endian, and its last block is filled with 0x00 and not 0x20: the reader's fixture builder pads data with spaces, both readers accept it, and a writer with that habit would pass every round trip | §3.3.2, §5 |
17. **Card formatting at every boundary.** Each case asserts the record against a typed literal and
    the reread. Two sweeps under both paddings require the input or a finding: string lengths 0 to
    300 crossed with seven comment states, and lengths 60 to 140 with a quote at each offset. The
    seven states are absent, empty, one character, the longest the record that ends the string
    holds after ` / `, one character more, 67 characters (the longest `CONTINUE  ''` carries with a
    bare slash) and 68.

    | Axis | Cases |
    | --- | --- |
    | String value | Lengths (after quote doubling) 0, 1, 8, 67, 68 (the last that fits one record), 69 (the first `CONTINUE`), 134 (the last that fits two records), 135 (the third record), 1000; lengths 0 to 9 under `Eight` and `Natural`, with no comment, one that fits padded and one that fits only unpadded; a `CONTINUE` piece and a `HIERARCH` string never padded |
    | Quotes and ampersand | A quote as the last character before a split at each of the three offsets around it, so a doubled quote is never divided (§4.2.1.2); a value of only quotes; a value ending in `&`, alone, as the last substring of a chain, before the extra record that carries a comment (the reread value ends in one `&`), and followed in the list by an orphan `CONTINUE` keyword; under `PrimaryImage`, image 0's last keyword a string ending in `&` and the first document keyword a commentary `CONTINUE` whose text begins with a quoted string (`NotWritten`, `TargetFormat`, at document scope); `Keyword::string("K", "hello&")` with a comment long enough to need the empty-string record, followed by commentary `CONTINUE` with text `'foo'` (`NotWritten`, `TargetFormat`) |
    | Blanks and comments | Leading blanks kept; trailing blanks (a finding); `Keyword::string("K", "a ")` with a 67-character comment under a name the standard does not define (the comment rides `CONTINUE  ''`, the reread is equal, no `Altered`); a comment that fits exactly, one over (carried on the last `CONTINUE`), one beside a keyword that may not be continued (the comment alone `NotWritten`, `Conformance`), and absent against empty (nothing against a bare slash) |
    | Other values and commentary | A non-string value of 20 characters (fixed format), 21 (free format), the longest that fits and one more (`NotWritten`), with a comment that fits exactly and one that does not (`NotWritten` for the comment alone). `Keyword::literal("FLAG", "  T ")` and `Keyword::literal("N", " 5")` (each written, `Altered`, rereading `T` and `5`). Under `Lenient`, `1'2` alone (written) and with a comment (the comment alone `NotWritten`, `TargetFormat`). Commentary that opens with `= ` under `COMMENT` (rereads as stated), and of 0, 72, 73 (split across records, `Altered`) and 145 characters; `a`, one hundred blanks, `b` under `HISTORY`, where the cut is made at 72 |
    | Name | 1 and 8 characters; digits, hyphen and underscore only; 9 characters, lower case and an embedded blank (the `HIERARCH` form); a name the reader does not fold back (over eight characters, `NotWritten`, `TargetFormat` under both settings; at most eight, `NotWritten`, `Conformance` under `Strict` and the name-field form under `Lenient`); a string under a `HIERARCH` name that fits its one record, and one that does not (`Strict`: `NotWritten` and no `CONTINUE` record; `Lenient`: the chain); `NAXIS01`, `NAXIS0`, `PTYPE01` and `PV1_01` beside `TEMP01` and `PV1_0`, which pass; `DATEFLAG = T` and a 69-character string under `DATEFLAG`, both written under `Strict` |
    | Character set | 0x1F, 0x7F and a non-ASCII character in a name and in a value (`NotWritten` under both settings, nothing substituted) and in a comment (`Strict`: the comment alone `NotWritten`; `Lenient`: UTF-8, room counted in bytes, no split inside a character) |
18. **Every FITS record parses under Appendix A.** A classifier written from Appendix A alone,
    sharing no code with the writer or the reader's lexer, accepts every record of every `Strict`
    header the FITS tests and fuzz targets write. The reader cannot stand in: it folds `HIERARCH`.
19. **FITS checksums verify.** `tests/fits_checksum.rs`, sharing nothing with the encoder, sums each
    written HDU in ones' complement and requires all ones, and the data unit's sum in `DATASUM`,
    across sinks, supplies, layouts and the nine formats. Known answer (Appendix J.3): `CC3FDFE2`
    encodes to `hcHjjc9ghcEghc9g`. Named shapes: a sum that carries repeatedly, runs ending off a
    word boundary, an abandoned seekable write (cards blank), an append-mode file (`Io`).
20. **Each FITS layout is the HDU sequence it names.** The cases are each `FitsLayout` value crossed
    with one, two and three images and with document keywords absent, ordinary and structural, 27 in
    all. Each case is asserted on the bytes and by `fitsrs`, together with each `Note` of § Writing
    FITS → HDU layout that applies to it. Under `Strict` no `INHERIT` card is in the output. Under
    `Lenient`, one case each side of every condition of that section's `INHERIT` table: a carried
    card directly follows the mandatory cards, has no finding and leaves `is_conforming()` true, and
    the reread reports the stated pair and `row_order()`; a card not carried is `NotWritten`,
    `WriterOwned` under both values. Under `Strict`, a card `Lenient` carries is `NotWritten`,
    `Conformance`.
21. **XISF structure, asserted on bytes.** Each stored subblock is also decompressed by its codec
    crate directly and compared with `tests/common`'s own `shuffle` of the input.

    | Assertion | Rule |
    | --- | --- |
    | Bytes 0 to 7 are `XISF0100`; bytes 8 to 11 are the XML length, little-endian; bytes 12 to 15 are zero. The header starts at byte 16 with the exact XML declaration, so no byte-order mark; the root is `xisf` with `version="1.0"` and the namespace attributes; no `DOCTYPE`; one `Metadata` element, the first child of the root, carrying `XISF:CreationTime` and `XISF:CreatorApplication` | §9.2, §9.5, §11.4.1 |
    | `location` is `attachment:position:size` in plain decimal, no sign, no blank, no leading zero; `position >= 16 + header length`; blocks lie in document order, property blocks ahead of pixel blocks, without overlap; every byte between the header's end and the first block is zero; the file ends where the last block ends | §9.2, §10.3, §8.3.1 |
    | Uncompressed samples at `position` are the input's, little-endian unless `byteOrder="big"`, and `byteOrder` is absent for one-byte samples | §10.4 |
    | `checksum` is `name:digest`, lowercase Base16, equal to a digest the test computes over the stored bytes; `compression` spells codec, uncompressed size and item size exactly; `subblocks` lengths sum to the stored size and to the uncompressed size. An embedded block is a `Data` child with `encoding`, carrying `compression` and `subblocks`, with `checksum` on `Image` | §10.3, §10.5, §10.6 |
    | `FITSKeyword` carries `name`, `value` and `comment`, sits under `Image`, never under `Metadata`; no `Reference` is written; a `String` property is character data with no `value` attribute and no white space the caller did not supply | §11.6, §11.1.6 |
22. **The header-length fixed point converges at every digit boundary.** A comment grows byte by
    byte across each power of ten of the header's length from 10^3 to 10^6: positions are where the
    blocks are, the gap is zero, and no rendered header exceeds its reservation.
23. **Blocks start on the alignment and the gaps are zero.** `block_alignment` of 0, 1, 2, 3000,
    4096 and 65,535, under each header layout: every attached block starts on a multiple, every gap
    byte is zero, and `XISF:BlockAlignmentSize` states the value (absent for 0 and 1).
24. **Text survives XML, or is reported.** Under both settings, tab, line feed and carriage return
    in attribute text become character references and reread, `<`, `&`, quotes and `]]>` round-trip,
    and a non-`Char` character is `NotWritten`, `TargetFormat`. Non-ASCII text in a `FITSKeyword`
    attribute is `NotWritten` under `Strict` and written under `Lenient`.
25. **Every written header parses under an independent XML parser.** `roxmltree` parses every header
    these tests write, under both settings, and each attribute and text value equals the document's.
    It grades well-formedness and attribute-value normalization (XML 1.0 §3.3.3), not XISF.
26. **No zstd frame declares a window above the reader's cap.** Under `libzstd`, levels 1, 9, 17 and
    19 on an unsplit block above 8 MiB: each window is at most 8 MiB and equals the plan's table.

### Behavioral correctness

27. **The query and the write agree.** A property test over 10,000 documents and options from the
    seeded generator of § Testing mechanics, under both settings, fails unless every row a plan can
    raise in § Errors → Write validation order and § Conformance occurred. A row only another build
    can raise (step 1b, a case of step 2b whose feature the build has) is outside the table of the
    build under test, and its own test in `tests/write_validation.rs` grades it in the lane that has
    it. The no-clock refusal of step 2c is outside the table too, and no lane runs tests on a host
    without a clock: the unit test that plans with the clock constant forced grades it. The first
    row needs no reader.

    | Property | Assertion |
    | --- | --- |
    | Pure, and the verdict is the outcome | Two calls to `plan` give equal findings, image reports and residency. Not refused: a writer is built on both sink kinds, the planned samples are accepted, `finish` returns `Ok`. Refused: every opener fails with the class § Errors → The class of a refused plan gives the first `Refused` finding |
    | Lossless means round trip | When `metadata_lossless()` holds, the reread equals `WritePlan::document()`. `samples_lossless()` holds exactly when the plan is not refused and no `Converted` finding is on `Subject::Samples`, and then the reread samples equal the supplied ones. Both use the comparison rules. Neither converse is asserted: a conversion that returns its input rereads equal and is reported as converted |
    | Complete | Otherwise the test diffs `WritePlan::document()` against the reread, item by item, and every difference is named by a finding (image, subject, position) |
    | Truthful | An item under `NotWritten` is absent on reread, one under `Altered` is present and different, one under `Note` or `NonConforming` rereads as stated. For a `Note`, `WriterOwned` on a keyword, the card may be absent, and the fact it stated is asserted on the reread image. A writer that reported everything and dropped nothing fails here |
    | Converted | Every difference between the caller's document and `WritePlan::document()` is a `Converted` finding naming its converter |
    | The same list afterwards | `finish` returns the plan's findings, in order, followed only by `Note`s, with `stored_bytes` and `bytes_written` filled in, and every predicate answers as the plan's did |
28. **No silent loss.** Every `Header` accessor, keyword and property of a fixture that states all
    of them reappears on reread or in the report, for each target. A check pins the count of public
    `Header` accessors against the comparator's list, so an added accessor fails the build.
29. **Findings come in the stated order, all of them, once.** With a fault at every step from 2a of
    § Errors → Write validation order that one target and one build can raise together, for each
    target, `findings()` lists all of them in that order. It lists a
    document-scope fault once among three images, and at most one difference and one `NonConforming`
    finding per item. The once-per-document notes come in the order the row of step 4a gives, ahead
    of the first finding on a document keyword: on FITS plans that between them raise each note of
    that row, and on one XISF plan that raises every note of its own.
30. **The predicates follow the table.** All six and `require_lossless` over: no sample converter;
    one that answers `unchanged`, applies, or declines; each with a metadata loss, a metadata
    converter and a `NonConforming` finding, and without. An exact conversion counts as converted.
31. **A refused plan touches nothing.** Every opener and `WriteOptions::write` return the error with
    zero calls on a recording sink, and `create` and `WriteOptions::write_file` with no file at the
    path, as do `write` and `write_file` given no image or two.
32. **A file never causes `InvalidRequest`.** Fixtures carry every value the reader reports and a
    target refuses: an `imageType`, `orientation` or resolution unit outside its table,
    `colorSpace="RGB"` on one channel, a repeated `id`, signed FITS samples, a float image without
    `bounds`. Each is described by the header constructors and planned for both targets and
    settings, with each built-in converter and without. Every opener returns `Ok` or an error with a
    `decline_class()`. The fuzz target `transcode` asserts the same.
33. **A setting of the other format refuses the plan.** Each of the six XISF block settings on a
    FITS target and three FITS settings on an XISF target, off its default, is `Refused`, `Invalid`,
    `Subject::Setting` naming the field. The three `Metadata` values on a FITS target raise nothing.
34. **The plan's cost does not depend on the image.** `ImageSpec::new(65535, 65535, 4, F64)`, about
    137 GB of samples, plans with and without `SampleConverter::normalize()`, allocating what a 1 ×
    1 image with the same metadata does, as a counting allocator measures it. The `i686` lane runs
    16384 × 16384 × 4, in `tests/write_sizes.rs`.
35. **Converters run where and as often as the design says.** Metadata converters, by clause:

    | Clause | Test |
    | --- | --- |
    | Attachment order is run order | Two converters whose order matters (one adds a keyword, one renames it), attached both ways, give the two expected documents |
    | Once per plan, never by the writer; the caller's document is not touched | A counter in a converter, and one in a sample converter's `prepare`, reads 1 after `plan` and still 1 after a complete write; the document is equal under the comparison rules before and after |
    | Every change is reported, by comparison | A converter that removes, adds and rewrites a keyword and a property, reorders a list, replaces a block's bytes and changes each of the eleven attributes yields the `Converted` findings § Metadata converters derives, each with its `Change` and its converter's name; one that changes nothing, block bytes included, yields none |
    | Converter output is caller input | A converter that adds a non-ASCII keyword value for a FITS target yields the `Converted` finding and the finding a caller supplying that keyword gets |
    | What refuses | A converter that adds an image, removes one, or leaves an `ImageSpec` with different geometry, sample format, scaling or feed order: one `Refused`, `Converter`, `Document` finding, and `InvalidRequest` from every opener |
    | No failure channel; a panic | A bounds supplier that declines to act leaves a float image refused for the ordinary reason. A panic propagates out of `plan` and leaves the caller's document and options unchanged and usable |
36. **A declined image is a skip, and a broken converter is a bug.** `Conversion::decline` gives
    `Refused`, `Declined` and `Unsupported` from every opener; a `Conversion::map` over the wrong
    input type gives `Refused`, `Converter` and `InvalidRequest`. Under `where_refused`, `prepare`
    runs for the images step 5.1 refuses with cause `TargetFormat` and for no other. The other
    images carry no finding from the converter. An image step 5.1 refuses as `Invalid` is not
    selected: `U16` beside (2, 0) under `physical_f32().where_refused()`, and under each built-in
    attached plain, gives `Refused`, `Invalid` and `InvalidRequest`. A `map` that states no range
    drops the described `bounds` under a `Converted` finding on `Subject::Attribute("bounds")`, and
    `with_bounds` writes the range it states.
37. **Keywords that describe the supplied samples are reported under the conversion.** `BITPIX`,
    `BSCALE`, `BZERO` and `BLANK` beside a converted image, on both targets: each one changed is
    `Converted`, never `NotWritten` or `Altered`, and `metadata_lossless()` holds. The cases are
    each row of the table of § What the plan does with a conversion: `BLANK` after an integer to
    integer conversion, `BITPIX` carried to XISF, an agreeing `BSCALE = 1` kept on FITS, a `BITPIX`
    replaced with its comment kept, a `BZERO = 32768` removed beside float output, a `BZERO = 0`
    replaced beside `U16` output, and a copy that was stale before the conversion. No removed copy
    is in `WritePlan::document()`, a replaced one is there with its value, the findings directly
    follow the image's `Samples` and `bounds` findings, and the reread equals the plan's document.
38. **An observer is shown every sample once per tap and changes nothing.** The `before_conversion`
    runs form the supplied image, and the `after_conversion` runs form the reread. No run crosses a
    channel, a rejected run reaches neither tap, an observer attached after `k` samples is shown the
    rest, and file and report match an unobserved write.
39. **Writer misuse is an error, not a panic, and the writer survives it.** A wrong variant, length
    or offset and a write after the last image each return `InvalidRequest` before a byte moves;
    the right call then succeeds and the file is unaffected. `finish` with an image incomplete
    returns `InvalidRequest` and takes the writer, and `remaining()` said so beforehand.
40. **Attached code that panics poisons the writer.** After a caught panic in a `Conversion::map`
    function or in an observer, every later call on that writer is `InvalidRequest`.
41. **A failing sink is `Io`, at every write site.** The case is a sink that fails after accepting
    `n` bytes. It runs for every `n` below the count of bytes the complete write hands the sink,
    on the 5 × 3 image of § Options → The test matrix, under each row of
    § Sinks: Write versus Write + Seek. Every run gives `Io`, and every later call on that writer
    fails. `Ok(0)`, a failed seek and an appending sink are `Io`.
42. **A sink begins where its writer is built.** A unit written to a sink of either kind already
    holding 1000 bytes decodes from offset 1000 to the same bits, those bytes untouched. Bytes a
    seekable sink holds past the unit's end are still there after `finish`.
43. **The write types cross threads.** Compile-time: `ImageSpec`, `Document`, `WriteOptions`,
    `SampleConverter`, `WritePlan`, `WriteReport`, `Finding` and `Writer<Vec<u8>>` are `Send` and
    `Sync`, in the default build and under `libzstd`, whose compression context is another crate's.
44. **A document round-trips its structure.** Document properties reread at `Metadata` scope once,
    and one image's `bounds` does not leak to the next. `push_header` adopts a data-less FITS
    primary's cards as document keywords. It leaves an array-holding primary's cards out of the
    document keywords, and the plan then carries exactly one `Note`, `WriterOwned`,
    `Subject::Document`, in each of two cases: every HDU of a multi-image file pushed in order,
    and an extension pushed alone. A one-HDU file carries none. Two inputs pin the test of what
    describes an array: a primary with `NAXIS = 2` and a stray `NAXIS3 = 0` holds an array, and
    so does a random-groups primary (`GROUPS = T`, `NAXIS1 = 0`) ahead of an `IMAGE` extension.
    `push_header` returns `InvalidRequest` for a second source's document scope.
45. **Metadata crosses verbatim where the target holds it.** Keyword tuples, in order with
    duplicates, for both same-format copies and both double crossings. For XISF to XISF, property
    tuples, block values included, and the eleven attributes: a stated value rereads equal, and one
    equal to the specification default is absent from the bytes. Going to FITS, every property and
    stated attribute is `NotWritten`, once, except that a copy of a generated `Metadata` property,
    like one of `CHECKSUM` or `DATASUM`, is one `Note`, `WriterOwned`, on every leg. Document scope
    does not survive two crossings. One fixture, a data-less primary with two cards of its own over
    two extensions, pins what happens:

    | Leg | Expected output | Expected findings |
    | --- | --- | --- |
    | FITS to XISF | The primary's two own cards reread under each image, after that image's keywords, and its structural cards under none. Each image keeps its own `XTENSION`, `BITPIX`, `NAXIS`, `NAXISn`, `PCOUNT` and `GCOUNT` as text, and its `BSCALE` and `BZERO` are absent beside `UInt16` samples | One `Note`, `WriterOwned`, for each structural card of the primary and for each image's `BSCALE` and `BZERO`; the one document-scope `Note` for keywords written under each image. No `NotWritten`, no `Altered` |
    | XISF to FITS, from that output | Every keyword rereads with `Image` origin, so the document has no document keywords: the first image is the primary HDU and the second an extension. The source's layout is not restored, and the criterion asserts that it is not | On the first image, one `Note`, `WriterOwned`, each for `XTENSION`, `PCOUNT` and `GCOUNT`; one `Note` for each generated `Metadata` property that came in with `push_header`. No `NotWritten`, no `Altered` |
46. **Block values follow the table.** One case per row of the block-value table of § Writing XISF →
    Properties per setting; thresholds of 0, 16 and 65,535 against blocks of 0, 15, 16, 17 and
    65,536 bytes, three locations, compression on and off. A `Big` block is written unswapped, none
    is shuffled, and attached property blocks precede pixel blocks, shown by a forward-only copy of
    the unit. Named cases: a scalar type with `Vector` dimensions, `String` bytes that are not
    UTF-8, a zero-length block, a type of `Other("F64Vector")`, and `byteOrder="big"` on a block of
    single bytes. The property-blocks design's *A copied block is lossless* is graded here.
47. **`ReaderLimits` notes are true in both directions.** Per row of § Hardening → Output that
    exceeds a reader's limits, under lowered `WriteOptions::limits`, a fixture under the cap carries
    no note and rereads. A fixture just over carries the note, is `LimitExceeded` to a reader at
    those limits, and rereads under raised ones. An excess a setting causes is refused, not noted.
    Where the plan measures a bound (a compressed block's stored size, the positions after one, the
    XML header's length), the under-the-cap fixture is under the cap at the bound, and the just-over
    fixture is uncompressed, so the bound is the size. The header's length is the exception: its
    closed bound `F + 20n` stays above the length an opener writes, so its just-over fixture puts
    the cap one below the length the preamble states. Named fixtures: for `hdus_per_advance`, a
    data-less primary notes and is `LimitExceeded` at a cap of 0 and does neither at 1, and a
    primary image does neither at 0; for `skipped_block_bytes` on XISF, the reader is forward-only
    and reads only the last image.
48. **A swept option changes only what it owns.** The differentials behind each sweep:

    | Option | Asserted |
    | --- | --- |
    | Level | For every level the plan's findings are identical, each `subblocks` pair has the same uncompressed length, and two headers differ only in stored sizes, positions, digests and `XISF:CompressionLevel` |
    | Checksum algorithm | Changing it changes the `checksum` attributes, `XISF:ChecksumAlgorithms` and the positions that follow from the header's length, and no byte of any block |
    | Alignment; FITS string padding; FITS checksum | Every block's bytes are identical at every alignment, and only positions, gap lengths and `XISF:BlockAlignmentSize` differ. The two paddings reread to identical keyword tuples and differ only inside string cards. With the two checksum cards removed from each header, the outputs are identical |
49. **Baseline XISF encoder conformance.** Under `Strict`, each of the eight abilities of §7.1 has a
    test in `tests/conformance_write.rs`. The scalar bullet is graded as text in each type's §8.3
    grammar written and reread, since the writer formats no property scalar.
50. **Each feature combination does what the features table says.** By configuration:

    | Configuration | What is graded |
    | --- | --- |
    | Neither direction; `write` with any formats | A file with no `cfg` line names every shared type and compiles in all 32 combinations. A file gated on `write` alone names every type, variant and constructor of § The API → The public surface, so the surface is shown not to depend on `fits`, `xisf`, `checksum` or `libzstd` |
    | `write` without the target's format, `checksum` or `libzstd` | Every plan for that target, a requested digest, or `Codec::Zstd` is `Refused`, `Build`; every opener is `Unsupported` and the sink is untouched; the same document without the request writes |
    | `write` without `read` | Everything here that calls no reader: the flip on emitted bytes, the sample-encoding table, *Supply does not change bytes*, the `fitsrs` check, the byte-level group, the plan, converter, misuse and sink criteria. The only configuration that shows the writer runs without reader code |
    | `read` without `write`; `libzstd` | The reader's suite, gated on `read`: the 0.4.1 tests, unchanged in what they assert, and the reader criteria of the property-blocks design. The zstd rows of `tests/write_matrix.rs`, reread through the `ruzstd` decoder; *No zstd frame declares a window above the reader's cap*; *The write types cross threads* |
    | `write` and `xisf` without dev-dependencies | `cargo tree -e features` shows `lz4_flex/safe-encode` enabled. A test cannot see this: the dev-dependency enables the feature for every test build |
51. **`Strict` is the default and writes nothing the rules forbid.** For each row of the four tables
    of § Conformance → Rules the setting moves: the default plan has the row's finding with cause
    `Conformance`, the bytes lack the item (for a row of the fourth table the plan is refused and no
    file is written), and `is_conforming()` holds. Named cases for the
    scalar-text table of § Writing XISF → Properties: `-0x10` and `+0b1` (`NotWritten` under any
    integer type); `0x80E950AB` as `Int32` (written) and as `Int16` (`NotWritten`); the decimal text
    of `i128::MIN` as `Int128`, `0x8` followed by 31 zeros as `Int128`, and the decimal text of
    `u128::MAX` as `UInt128` (each written); `-0` as `UInt8` (written) and `-1` as `UInt8`
    (`NotWritten`). An identifier §11.5.3 defines is stated with its type (written) and with another
    (`NotWritten`). A `uuid` with version digit 1, and one with variant digit `c`, are each
    `Refused`; a `uuid` repeated on two images is written with no finding.
52. **`Lenient` writes each row and the reader reads it back.** For the same documents the `Lenient`
    plan is not refused, holds one `NonConforming` finding for the item and no other with cause
    `Conformance`, and the item rereads equal, attribute floats by `to_bits()`.
53. **The setting moves nothing else.** Each row of § Conformance → Rules the setting does not move
    has the same one finding under both values, and a document whose `Strict` plan has no
    `Conformance` finding is written as the same bytes under both.
54. **A message that names the setting is true.** Every `Strict` finding with cause `Conformance`
    has a `detail()` with `` `WriteOptions::conformance` `` and `` `Conformance::Lenient` ``. So
    does the error an opener returns when such a finding is the first `Refused`. The `Lenient`
    plan writes what the message names. The test names both in code, so a rename breaks it.
55. **Losslessness and conformance are independent.** One row's item alone is `metadata_lossless()`
    and not `is_conforming()` under `Lenient`, and the reverse under `Strict`.
56. **A refusal the setting lifts is a skip.** Under `Strict` each `Refused` row gives `Unsupported`
    from every opener, with a `decline_class()` and an untouched sink.
57. **The lenient predicates are the reader's.** The fuzz target `write_lenient` plans keywords,
    properties and attributes built from arbitrary text under `Lenient`, writes and rereads, and
    fails on a `NonConforming` item that does not compare equal or on output the reader refuses. Its
    seeds hold, for an XISF target, `Keyword::string("HIERARCH", "x=y")` and
    `Keyword::literal("HIERARCH", "=1")`, each written and equal on reread, and
    `Keyword::literal("K", "'abc'xyz")`, `NotWritten`; and for a FITS target, commentary named
    `HIERARCH` whose text holds a tab before an `=`, `NotWritten`.
58. **A same-format copy drops nothing but the listed exceptions.** The fuzz target `copy_lenient`
    describes every accepted position of an arbitrary file with its property blocks fetched, plans a
    `Lenient` write to the same format, and fails on a refused plan or a loss outside the exceptions
    of § Conformance → Same-format copies under `Lenient`. A fixture per format holding every row of
    the four tables, and the corpus run, assert the same.
59. **Strict output is what the validators see.** § Independent validation runs on `Strict` output,
    and both conformance claims cover it and `Lenient` output that `is_conforming()`.

### Format decisions, each pinned by a test

60. **Every FITS writing decision has a test.** `tests/fits_write_decisions.rs` holds one test per
    row of § Detailed Implementation → FITS writing decisions, named for it. Whether a writer-owned
    copy agrees is decided by the reader's lexers: `BZERO` as `32768.`, `3.2768E4`, `3.2768D4`,
    `+32768` and `0032768` each gets `lex_number`'s verdict.
61. **Every XISF writing decision has a test.** `tests/xisf_write_decisions.rs`, tallied the same
    way against § Detailed Implementation → XISF writing decisions.
62. **Commentary is commentary in both formats.** One hand-built fixture per reader rule of
    § Operations → Release asserts the reported tuple: a FITS `COMMENT = 'x' / y` record; an XISF
    `HISTORY` keyword with an empty value, with a `comment` attribute and without; an XISF keyword
    with an empty name and value. Each, described and written back to its own format, rereads as
    the same tuple. The blank-named XISF keyword is written back under `Lenient`, since `Strict`
    leaves it out (§ Conformance → Rules the setting moves).

### Hardening criteria

63. **Fuzzing.** Per § Hardening → Fuzzing, the seven write-side targets each build, draw every
    option from the input, attach each built-in converter on a bit of it, and assert the oracle: an
    unrefused plan ends in a file the reader decodes, within `WRITE_MULTIPLE`. Corpora and past
    artifacts replay on stable in `build-test`. A panic here falsifies W5 and blocks a release.
64. **Peak write memory meets the stated target.** § Peak write memory below, conversions included.
    Only the allocation form is a gate.
65. **An unsplit shuffled block's residency is measured.** For a shuffled block under
    `Subblocks::Auto` on a seekable sink, under both supplies, the measured peak is at most what
    `residency` reports; likewise for `Bytes(n)`, which stays `Streaming` under whole supply. The
    `Image` figure of § Streaming and memory → What the writer holds is derived, and is not
    documented as exact until this passes. The cases are the shuffled `zlib` rows of § Peak write
    memory, in `tests/peak_memory_write.rs`.
66. **The writer stays in layer 1 and stays safe.** `#![forbid(unsafe_code)]` compiles with the
    writer in the crate, and the banned-construct grep covers the write modules and the examples.
67. **One file names the normalizer.** The `greps` lane fails on `Normalizer`, or anything of
    `src/normalize.rs` beyond `SampleRange`, `Sample` and `Scaling`, in `src/write/`, `src/fits/encode.rs`,
    `src/xisf/encode.rs` or `src/xisf/compress.rs`, except in `src/write/sample_convert.rs`.
68. **Write validation is ordered and every step has a test.** Each row of the three station tables
    of § Errors → Write validation order, step 3b too, has a test in `tests/write_validation.rs`,
    named for it, that trips it alone; two-fault tests pin the order between classes; and
    `every_subject_name_is_the_documented_one` trips each of the twenty-four `Subject` names,
    `Setting("format")` in the no-format run of § Operations → Lanes, the only build in which
    the step that raises it fires.
69. **No caller text changes the structure of the output.** Under both settings, one adversarial
    test per row of § Hardening's table of that name: quotes, a slash, `END`, markup, white space
    and non-`Char` characters in each text field. The output parses to the stated items only.
70. **Allocation from the description is fallible.** The buffers § Hardening → Allocation names,
    requested for a geometry no machine can hold, give `Io` with `ErrorKind::OutOfMemory` and no
    panic. On `i686`, in `tests/write_sizes.rs`, 2^30 samples of `F64` fail at the narrowing to
    `usize` with the same error. In the `libzstd` lane,
    `zstd_refused_workspace_is_out_of_memory` installs an allocator that refuses the first request
    made inside a compress call: the write call returns `Io` with `ErrorKind::OutOfMemory`, every
    later call on the writer is `InvalidRequest`, and the sink holds no subblock stored raw in place
    of the one that was being compressed.
71. **A failed internal check is `Io`, before the bytes it protects.** Each of
    `xisf-header-reservation`, `xisf-layout-convergence`, `subblock-growth` and `position-overflow`
    is tripped in a unit test of `src/write/writer.rs` on a plan with one field overwritten, as are
    the two message criteria below. Each returns `Error::Io` with `ErrorKind::Other`, a recording
    sink shows no seek or write after it, and every later call on the writer is `InvalidRequest`.
    The `greps` lane fails on a `debug_assert` in the write modules.
72. **The message says what it must.** For each check the text contains the check's name,
    `astroframe`, `https://github.com/macourteau/astroframe-rs/issues`, the crate version, the
    build's feature list, the target format, the `conformance` value, the two converter counts, and
    each image's dimensions, channel count and sample format.
73. **The message says nothing it must not.** One sentinel string sits wherever the document under
    test can hold text: keyword and property text, block bytes, `id`, `uuid`, the CFA pattern and
    name, `creator_application`, `creator_os`, both kinds of converter name and the output path. The
    samples are a second sentinel. Neither appears in any check's message.

### Hygiene

74. **No written file is committed, and corpus-derived output never reaches the tree.** A grep fails
    on a committed `*.fits` or `*.xisf`. Corpus round trips write to memory, and a test that needs a
    real file writes synthetic data to a temporary directory and removes it.
75. **Corpus runs print counts, never text.** Findings are counted by effect, cause and subject
    kind; no `detail` or metadata value is printed, since those hold site coordinates.
76. **Every example file has a manifest table.** A check fails the build on a file under `examples/`
    with no `[[example]]` table, which would never be compiled or held to `-D warnings`.
77. **Documentation.** The crate documentation states the write contract: the writer writes what the
    caller states, the query, the conformance setting, the residency table. Doctests naming the
    reading API are gated on `read`, and rustdoc runs with `-D warnings` with each direction off.
78. **The release states that decoded output did not move.** The 0.5.0 changelog names the evidence
    (§ Operations → Release): the suite per direction, the exhaustive normalization tests and corpus
    digests under 0.4.1 and the release. It lists the reader changes and what 0.4.1 reported.

### Peak write memory

*Peak write memory meets the stated target* has the read side's two forms. The allocation form, in
`tests/peak_memory_write.rs`, is the gate: a 25 MP mono `UInt16` image (6144 × 4096, 50.3 MB) is
generated a row at a time, or whole under `Whole`, before the measured region, and written to a sink
that keeps nothing. For each row, the measured peak is at most the `bytes` of
`WritePlan::residency(sink, supply)`, and that figure is at most the threshold, so overstating does
not satisfy the criterion. The class is asserted too. A row that names no sink kind is asserted on
both. A three-channel row uses the same width and height in three channels, and its `S` is that
image's. Symbols are those of § Streaming and memory → What the writer holds, with `n` of 4 MiB
except in the last row, which states its own.

| Configuration | Sink, supply | Model | Class | Threshold |
| --- | --- | --- | --- | --- |
| FITS, also with `fits_checksum` on a seekable sink; XISF uncompressed with no checksum; XISF with SHA-1 on a seekable sink | `Runs` fed `Planar` | `H + R` | `Streaming` | 2 MiB |
| Three channels: FITS or planar XISF fed `RowInterleaved`; XISF `Normal` storage fed `Planar`. FITS with `fits_checksum` on a sequential sink | `Runs` | `H + S + R` | `Image` | 1.1 `S` + 2 MiB |
| XISF, SHA-1 only | sequential, `Runs` | `H + R + S` | `Unit` | 1.1 `S` |
| XISF, `zlib`, `Auto` | seekable, `Runs` | `H + n + B(n) + E` | `Streaming` | 12 MiB + `E` |
| XISF, `zlib` with shuffle, `Auto`; `zstd` likewise under `libzstd` | seekable, `Whole` and `Runs` | `H + S + B(S) + E` | `Image` | 1.1 (`S` + `B(S)`) + `E` |
| XISF, `zlib` with shuffle, `Bytes(n)` | seekable, `Whole` | `H + n + B(n) + E` | `Streaming` | 12 MiB + `E` |
| XISF, `zlib` with shuffle, `Bytes(n)` | seekable, `Runs` | `H + S + n + B(n) + E` | `Image` | 1.1 `S` + 12 MiB + `E` |
| XISF, `lz4`, incompressible samples | sequential, `Runs` | `H + S + n + B(n) + E` | `Unit` | 1.1 `S` + 12 MiB + `E` |
| XISF, embedded Base64, a 1 MP image | either, `Whole` | The held unit, `H` about 1.34 `S` | `Unit` | 2.6 `S` of that image |
| XISF, uncompressed, `normalize` attached | seekable, `Runs` | `H + R + K` | `Streaming` | 2 MiB |
| XISF, `zlib` with shuffle, `Bytes(n)`, `normalize` attached | seekable, `Whole` and `Runs` | `H + K + S + n + B(n) + E` | `Image` | 1.1 `S` + 12 MiB + `E` |
| XISF, `zlib`, three attached property blocks of 1 MiB beside a 1 × 1 image | seekable, `Whole` | `H`, which holds one block's output buffer and never three | `Streaming` | 2 MiB + `E` |
| The same document and settings | sequential, `Whole` | `H + ΣS + n + B(n) + E`, with the three blocks in `ΣS`. `n` is 1 MiB: one property block, which `Auto` leaves in one subblock | `Unit` | 1.1 `ΣS` + 3 MiB + `E` |

The thresholds are the model with margin for the allocator. The 12 MiB of the split rows is
`n + B(n)` at 4 MiB with that margin, and the 3 MiB of the last row is the same sum at 1 MiB in
the same proportion. Raising one requires naming the buffer that allocated. `E` is not read off the
writer under test, which could fold a stray buffer into it. One bare encoder call per codec and
admitted level, on an incompressible subblock, gives `E_bare`. Each compressed row is asserted with
it, and the constant `residency` adds must lie between `E_bare` and twice it. One shape asserts
total allocation against the stored output, as the fuzz oracle counts it. The two shapes of
§ Hardening → What a hostile source can make the writer hold are written to an XISF target under the
same assertion. Measured figures are recorded in § Local corpus validation. The resident-memory
form, in `tests/peak_memory_resident_write.rs`, is `#[ignore]`d, Linux-only and run by hand. A
streamed conversion of the frame, reader chunks to a writer on a real file, stays within 0.25 `S`
over the process baseline for FITS and uncompressed XISF targets, and within the shuffled `Auto`
row's threshold plus 0.25 `S` for shuffled `zstd`, whether streamed or by `read_samples` then
`write_image`.

### Invariants

Five properties the write design promises everywhere, so one counter-example falsifies them. They
are lettered W so they never collide with I1 to I5 in `tests/COVERAGE.md`.

| Invariant | Criteria that check it |
| --- | --- |
| **W1. The writer converts no sample unless a converter is attached.** With none, every sample reaches the file as the bits supplied, in the target's byte order, or through the Table 11 flip and nothing else. With one, the file holds what its function returned for each sample | *Exhaustive 16-bit round trip*, *The Table 11 flip is asserted on the emitted bytes*, *Same-format round trip is bit-identical for every sample type*, *Cross-format round trip returns the same samples, and two crossings return the same bits*, *Every stored form decodes to the input*, *Normalized output is the reader's normalization*, *Physical values are exact where the table says so, and defined elsewhere*, *One file names the normalizer* |
| **W2. Supply does not change bytes.** Whole-image and incremental supply, in either feed order, with or without a conversion or an observer, produce the same file | *Supply does not change bytes*, *A conversion does not depend on how samples arrive*, *An observer is shown every sample once per tap and changes nothing* |
| **W3. Nothing is lost silently.** Every item supplied is written as stated, written in a form a finding names, or not written with a finding. An item left out because the output states the same fact elsewhere still has its finding, a `Note` | *No silent loss*, the Complete and Truthful rows of *The query and the write agree*, *Metadata crosses verbatim where the target holds it*, *Block values follow the table*, *A same-format copy drops nothing but the listed exceptions* |
| **W4. The query is the write, under both conformance values.** The plan a caller inspected is the plan that runs: its verdict is the outcome, its predicates are the report's, and its findings are the report | *The query and the write agree*, *The predicates follow the table*, *A refused plan touches nothing*, *Findings come in the stated order, all of them, once*, *`ReaderLimits` notes are true in both directions*, *`Lenient` writes each row and the reader reads it back*, *The setting moves nothing else* |
| **W5. Caller input and sink failure error, never abort.** No description, option, converter output, sample call or sink behaviour causes a panic in this crate's code, a hang or a file completed with invented bytes. Attached code is outside the promise, and a panic in it poisons the writer | *Writer misuse is an error, not a panic, and the writer survives it*, *A failing sink is `Io`, at every write site*, *Attached code that panics poisons the writer*, *Allocation from the description is fallible*, *No caller text changes the structure of the output*, *A failed internal check is `Io`, before the bytes it protects*, *A file never causes `InvalidRequest`*, *Fuzzing* |

W2 and W4 are also enforced structurally: one pipeline has three ways in, and a writer can only
be built from a plan. The tests exist because a later change can bypass a structure.

## Detailed Implementation

This is a decision record, not an interface specification. The specifications lay out the
formats, § The API gives every signature, and the criteria above say what must be observable.
What follows is what none of those settles. Choices not named here are the implementer's.

### Module layout

```
src/
  keyword_text.rs     name alphabet, commentary names, keyword packing, quoting rule, value lexers,
                      HIERARCH fold
  spec.rs             ImageSpec, Document, FeedOrder
  write/mod.rs        WriteOptions and the option enums
        plan.rs       plan(), the plan, the report, the findings, residency
        convert.rs    metadata converters: ConvertContext, the before-and-after comparison
        sample_convert.rs observe.rs   sample converters and the conversion stage; the observer
        writer.rs samples.rs           Writer<W, O> and its state machine; stored-order bytes
  fits/encode.rs      keyword layout, card rendering, CONTINUE, padding, the checksum cards
  xisf/wire.rs scalars.rs    spelling tables; the §8.3 grammars (xisf, either direction)
       encode.rs compress.rs XML emitter, header, layout fixed point; split, encoders, digest
```

The reader's files keep their paths. What leaves them is what this section and § Features and
packaging name: the lexers, tables and predicates both directions share, and the keyword packing.
The layout is the implementer's, with these exceptions:

| Path | Why it is named here |
| --- | --- |
| `src/write/plan.rs` | **The only place that decides whether something can be written.** Every rule, every finding and the order of station 2 live here. `plan` destructures `WriteOptions` once into one parameter value per stage. No stage function takes the options whole, so a stage that read another stage's setting would show it in its signature (§ Options → The test matrix). The two `encode` modules render what the plan resolved and hold no rule that can refuse |
| `src/write/sample_convert.rs` | **The only write file that names `Normalizer`.** No other file under `src/write/`, neither `encode` module and not `xisf/compress.rs` names anything of `normalize.rs` beyond `SampleRange`, `Sample` and `Scaling`, the last because `ImageReport::scaling` returns it. A grep in CI holds the line with this one path excepted |
| `src/normalize.rs` | Step 1 of the library design's § Normalization is one crate-private function (`pub(crate)`, no public item), extracted with its body unchanged, called by `Normalizer::normalize` and by `physical_f32` and `physical_f64`. A second copy in the writer is the line `docs/intentional-patterns.md` exists to protect. For `Conversion::map`, the sealed half of `Sample` gains a `SampleFormat` constant and the projection back to a `SampleSlice`, and `Sample` a `'static` bound every implementor meets. No arithmetic and no public method changes |
| `src/keyword_text.rs`, `src/xisf/wire.rs`, `src/xisf/scalars.rs` | **Both directions share tables, predicates and the value lexers. No formatter is shared.** The writer reads a caller's value text to decide whether an owned FITS keyword states the fact the image states and whether a scalar property is a serialization of its type. Both answers must match what the reader later reports, so they come from the reader's own lexers, moved with their bodies unchanged. `wire.rs` differs in timing and in kind: the reader holds its XISF spellings as match arms beside its decline reasons, so it has no table to move. Phase 3 writes the tables there and has the reader's arms read them, which changes reader bodies and is why that phase compares the corpus digests again (§ Build order). One check is not a reader lexer: the `Strict` test of integer property text is a predicate of its own beside `parse_integer` in `scalars.rs`, which accepts a subset of what that lexer reads (§ Writing XISF → Properties). A second parser in `plan.rs` would be a second opinion on what `32768.` means. `keyword_text.rs` also holds what only the writer uses: the quoting routine, the complex-pair predicate and the standard-keyword table with each keyword's declared type. That is why its gate, `any(write, all(read, any(fits, xisf)))`, names `write` with no format beside it (§ Features and packaging) |
| `src/xisf/encode.rs` | **The XML emitter is hand-written** (§ Writing XISF → The XML header) |
| `src/xisf/compress.rs` | **The one file that names an encoder**, and the one file where `libzstd` appears. It holds no level and no subblock size of its own: both arrive as arguments from the plan |
| The internal-check message | Formatted from one private value that holds integers and enumerations and has no text field, so no keyword, path or converter name can reach it (§ Errors → A failed internal check) |

### Build order

One ordering constraint is absolute. It is the read side's constraint turned around:

> **The description and `plan`, with their table-driven tests, come before any byte is
> written.** The query is the part of the writer that is a pure function, so it is the part
> that is cheap to prove. Everything built afterwards executes a plan and adds no rule.

| Phase | Ends when | Why here |
| --- | --- | --- |
| 0 — the split and the reader changes | `read` gates the reader; the shared tables, predicates and lexers are extracted, bodies unchanged, into `src/keyword_text.rs` and `src/xisf/scalars.rs`; step 1 of normalization is its crate-private function and the sealed half of `Sample` has its additions; the reader reports commentary as § Operations → Release lists; test files are gated; the manifest sets `autoexamples = false` and declares the reading examples, moved to `examples/read/`, in `[[example]]` tables that require `read`; the powerset builds 32 combinations; the corpus digests match 0.4.1 | This phase, phase 0b and the `wire.rs` change of phase 3 are the only ones that touch code the reader calls, so they are the only ones that can move decoded output. With each on its own, the "did not move" statement is cheap to establish |
| 0b — the property-blocks reader | The four steps of [the property-blocks design](2026-12-12-astroframe-property-blocks.md)'s build order are on main with the version unchanged, and its reader criteria pass; the suite and the corpus digests still match 0.4.1, since its `decode_text` and `decode_hex` serve the pixel path too | It follows phase 0, so `read_property_block` and `read_property_blocks` are written once, behind the `read` gate. It precedes phase 1, which needs `BlockBytes`, `BlockDimensions` and the item-size table. It also comes before the tuple comparison of § Operations → Release can be read |
| 1 — the description and the query | `ImageSpec`, `Document`, `WriteOptions` with every option and `conformance`, the constructors of the property-blocks design, metadata converters, `SampleConverter::new` with `Conversion`, the three built-in sample converters (their `prepare` half; the conversion stage is phase 2), `plan` and the report types exist; the plan-only criteria pass, among them *Findings come in the stated order, all of them, once* and the first sentence of the Pure row of *The query and the write agree* (two calls to `plan` give equal results); `09_lossless_query` runs | The rule above. After this phase a consumer can already ask whether its frames will convert |
| 2 — FITS | Every sample format through the flip, the three layouts, both paddings and `fits_checksum`, on either sink, in both feed orders, with station 3 and the `Io` contract in force; the conversion stage and the observer; the FITS criteria and the `fitsrs` check pass, and *Supply does not change bytes* passes for FITS | FITS needs no encoder. The state machine, both supplies, the misuse rules and the hooks are therefore settled on the simpler format, which is where the writer first streams |
| 3 — the first XISF envelope | Uncompressed little-endian attached blocks with `Metadata`, keywords and text properties on a sequential sink; the fixed-point criterion for a header written at open, the literal file and *Every written header parses under an independent XML parser* pass; the cross-format criteria pass in both directions; `src/xisf/wire.rs` holds the XISF spelling tables, the reader's match arms read them, and the suite and the corpus digests still match 0.4.1 | This is the first point at which a conversion exists end to end. It is also the first at which the comparator and the corpus round trip can run on real frames |
| 4 — XISF breadth | The codecs with levels and the raw fallback, `Subblocks`, checksums, the seekable sink with its reservation and checks, which completes the fixed-point criterion, alignment, the three locations, big-endian, `Normal` storage, property blocks with the inline threshold, and the `libzstd` feature with its lane | Each item is additive, and none changes a shape settled in phases 1 to 3. The sets of § Options → The test matrix grow as each lands |
| 5 — the examples and the converter tool | `08` to `14` and `convert` exist, the frameless examples run in CI, the sweep covers the tool | The tool is the proof the API composes: anything awkward to express there is a defect in phase 1's surface |
| 6 — hardening to the stated bar | The seven fuzz targets and their replay; the memory criteria with `E` per codec and level and `WRITE_MULTIPLE` recorded, *An unsplit shuffled block's residency is measured* among them; `tests/conformance_write.rs`; the corpus runs with their counts; the five maintainer-local validations, dated; the changelog evidence; outside `docs/design/` and `CHANGELOG.md`, a search of the repository for `decode-only` and `decoder` finds no statement that the crate only reads | A release gate, not a milestone. The release is 0.5.0 |
| 7 — the statements outside the repository | 0.5.0 is tagged and published. The GitHub repository's description is the manifest's `description`, and its `decoder` topic is replaced by `codec`. The crates.io page shows the description, keywords and categories of § Operations → Crate metadata, which it takes from the published manifest, and the docs.rs front page is the reader-and-writer text of `src/lib.rs` | These describe a published crate, so they change after the publish and not before: until then 0.4.1 is what a visitor installs. Nothing here is code, so it is the one phase after the release |

Phase order is a decision. Phase 1 includes the format code that `plan` calls: the FITS keyword
layout function and the length half of the XISF header rendering. Both are total functions that
write nothing. The examples are declared from phase 0, because the powerset builds every target and
a reading example does not compile without `read`. A writing example's table arrives with its file,
`09` in phase 1 and the rest by phase 5. Each row of § Amendments to the library design document,
its tables for other files included, is applied with the phase that makes its sentence true. No
phase is released alone. A version bump is the release, and it is made once, at phase 6, and phase 7
follows it; a breaking release that adds nothing is the worst of both. The tool precedes phase 6,
and phase 6 measures under the load the tool produces.

### Decisions the implementer must not silently change

| Decision | Why |
| --- | --- |
| **The plan decides, and nothing else does.** A `Writer` is built only from a plan. No `encode` module and no writer method holds a rule that turns a non-refused plan into a failure for any reason but the sink, the allocator, or the wrong samples. Only `plan` reads `conformance` | A check added elsewhere breaks *The query and the write agree* in a way no fixture is sure to hit |
| **`write` and `write_file` are the long form with one check added, in a fixed place.** Each makes the plan, fails with a refused plan's class, then fails with `InvalidRequest` when the document has more than one image, and only then calls its opener. `write_file` therefore calls `create` after both checks | *A refused plan touches nothing*. With the count left to `write_image`, `write_file` would leave an empty file at the path for a document of two images, and `write` would have written a header |
| **A cause follows who can make the statement.** `Invalid` is for what only the caller's code can state. A value a reader can report is `TargetFormat` or `Conformance` | No file may yield `InvalidRequest` on any write path (§ Errors → The class of a refused plan) |
| **The writer has one sample mapping of its own, the flip**. The flip is integer arithmetic on stored bits, fused with the byte-order pass. Every other change to a sample is a conversion the plan resolved from an attached converter | § Sample encoding. No path narrows, widens or rescales of its own accord |
| **The encode pipeline order**: conversion, when the plan resolved one → stored-order bytes (byte order, the flip, interleaving) → shuffle over the whole block → split → compress each subblock → raw fallback → digest over the stored bytes → placement | The digest covers what a reader verifies before it decompresses (§10.6.2). Conversion comes first so that everything after it is storage. Nothing is reordered to save a pass |
| **Whole and incremental supply are one pipeline**, differing only in where stored-order bytes come from | A second encoder or placement path is how the two come to produce different files |
| **The level and subblock defaults are resolutions and not constants.** One function resolves `None` and `Subblocks::Auto` per image, the plan records the result, and the encoder and splitter take it as arguments. One stream or frame per subblock, with no window parameter | A second constant gives a header that disagrees with its blocks. The window follows the level, and the window is what the plan compares with the reader's cap |
| **A property block is never shuffled and never swapped**, and is stored by the code path of an unshuffled pixel block | § Writing XISF → Properties. The bytes are the caller's, and some types have no item size |
| **Attached property blocks precede the pixel blocks, and `plan` compresses nothing**: `plan` bounds each by its uncompressed size, and the opener builds the stored forms | This layout is what lets this writer's output be copied through a forward-only source |
| **Placement is by list, never by tag.** `KeywordOrigin` and `PropertyScope` are the reader's and the writer does not read them | § The API → The input model |
| **Text is written as given**: never reformatted, re-quoted, case-folded, trimmed, truncated or substituted. The value kind chooses the serialization | What cannot be written as given is a finding |
| **An item has at most one difference finding, the first rule decides, and `findings()` is in validation order** | Both are observable and versioned (§ Operations → Versioning of written output) |
| **Metadata converters and `prepare` run once, inside `plan`, on the plan's copy.** The writer calls only the function the plan holds and the observer. It poisons itself around each call | Changes are found by comparison, never reported by the converter. § Errors → No caller input panics |
| **The document is complete before the first byte, and the clock is read once, by the opener** | Both headers are rendered from the plan alone, and `plan` stays pure |
| **The writer writes to its sink and seeks within its own unit, and does nothing else**: no retry, truncation, rollback, deletion or sync. `Drop` writes nothing | § Errors → Where a write fault surfaces, and what it leaves behind |
| **A failed internal check returns `Io` and never panics.** Each runs in release builds, before the bytes it protects. None is a `debug_assert` | § Errors → A failed internal check. The reader keeps its panics |
| **Sizes are checked `u64`, narrowed once; allocation from the description is fallible** | § Hardening → Size arithmetic, → Allocation |
| **A finding holds its item by reference count** | A finding on a list many images share allocates nothing per image |
| **Nothing needs `read` and `write` together.** The halves meet in the shared metadata types, `SampleSlice` and `Samples` | No item is gated on two features |

### FITS writing decisions

Each row is pinned by *Every FITS writing decision has a test*. § Writing FITS argues them.

| Decision | Basis |
| --- | --- |
| `FitsLayout::Derived` writes a data-less primary exactly when the document has document keywords. `EXTEND = T` is written whenever the file has more than one HDU. The writer never originates `INHERIT`, and no `Strict` output contains it. Under `Lenient` it is carried by the `INHERIT` table of § Writing FITS → HDU layout and nowhere else. The `Strict` finding for a card `Lenient` carries has cause `Conformance`; every other `INHERIT = T` not carried is `WriterOwned` | §3.1, §4.4.2.1, §4.4.2.6, Appendix K |
| An owned keyword is recognised by its exact name. The first agreeing copy is the card. The card is decided per name before any copy's finding | §4.1.2.1; § Writing FITS → Writer-owned keywords |
| Geometry comes from the description: one channel is `NAXIS = 2`, whatever a keyword says | §4.4.1.1 |
| Unsigned 16-, 32- and 64-bit samples are stored by the Table 11 offset, which the writer states. A scaling other than (1, 0) stated beside them refuses, the Table 11 pair included | §5.2.5, §4.4.2.5; § Sample encoding |
| `BSCALE` and `BZERO` are both written when either differs from its default. An integral `BZERO` is written as its exact integer and never through `Display` | §4.4.2.5, Table 11: the shortest rendering of 2^63 as an `f64` is another integer |
| Pixel data is big-endian two's complement or IEEE with every float bit preserved. Header fill is spaces and data fill is zeros, asserted on bytes | §5.2, §5.3, §3.3.1, §3.3.2 |
| Nothing is generated: no `BLANK`, no `DATE`, no reserved records, no substituted sample. A caller's `BLANK` beside integer samples is written as stated, including where the samples are stored through the Table 11 flip | §4.4.2.5 defines `BLANK` on the stored value; §4.4.2.1, §4.4.2.4 |
| Value text is right-justified to byte 30 when it is at most 20 characters. A short string is padded inside its quotes under `FitsStringPadding::Eight` | §4.2, §4.2.1.1 |
| An empty comment is a bare slash, so `Some("")` stays distinct from `None` | Appendix A |
| The fit sequence gives up the standard's recommendations before it leaves out any of the caller's text. For a `HIERARCH` record it ends at the tightest shape the reader folds | §4.1.2.3, §4.2 |
| Long strings use `CONTINUE` with 67-character substrings, the comment on the last record | §4.2.1.2 |
| Commentary is split only under `COMMENT`, `HISTORY` and the blank name, with cuts moved off the characters the reader trims | §4.4.2.4 |
| The checksum cards are the last cards before `END`, `DATASUM` first. They carry no comment and stay blank until the HDU is complete. FITS seeks under `fits_checksum` and at no other time. One `Note` on the setting reports the cards | §4.4.2.7, Appendix J |

### XISF writing decisions

Each row is pinned by *Every XISF writing decision has a test*. § Writing XISF argues them.

| Decision | Basis |
| --- | --- |
| One least-fixed-point function resolves header length and block positions, with the alignment inside it. It works at exact sizes when the header is written first and at maximum sizes when the header is written last | §9.2, §10.3, §8.3.1: positions are unpadded decimals whose digit count feeds back |
| Slack is zero-filled unused space after the header, never padded numbers. A seekable writer leaves sixteen zero bytes at the start until `finish` | §9.2, §8.3.1 |
| A header written last is compared with its reservation before the seek | The `xisf-header-reservation` check |
| White space appears only between children of the root. Tab, line feed and carriage return are character references in attribute values, and carriage return is one in character data | §9.5; XML 1.0 §3.3.3, §2.11 |
| `Metadata` is the first child of the root and always carries `XISF:CreationTime`, `XISF:CreatorApplication` and `XISF:CreatorModule`, each from a caller's statement or a constant of the build. A stated `creator_application`, `creation_time` and `creator_os` each reread as stated. An unstated `creator_os` writes no `XISF:CreatorOS`. A stated time makes two writes byte-identical | §11.4.1, §11.4.2 |
| The writer never picks, defaults or computes a `bounds`. A stated integer `bounds` is written even at the default range | §11.5.1, §8.5.5: `0:1` is the plausible wrong answer |
| Other attributes at their specification default are omitted. "At its default" means bit equality. `-0.0` is written `-0`, and a float is written as the shortest digits that reparse to the same `f64` | §8.3.3; a reread must be equal |
| A keyword is one `FITSKeyword` whatever its length, with all three attributes. The value is in FITS form with its quotes, from the quoting routine the FITS writer uses | §11.6.1 |
| A `String` property is character data or a block and never a `value` attribute. Type names are canonical | §11.1.6; §8.4.4, Tables 3 to 8 |
| The declared codec is the encoder that ran. The shuffle item size is the sample width, and shuffling is dropped for one-byte samples | §10.6 |
| A subblock that does not shrink is stored raw with an equal pair. A compressed subblock of equal length is never emitted. An unshuffled block in which nothing shrank carries neither `compression` nor `subblocks`; a shuffled one keeps both | §10.6.1; the reader reads an equal pair as raw bytes (`docs/implementation-decisions.md`) |
| The checksum covers the stored block, sits on `Image` or `Property` in every location mode, and uses the primary algorithm names | §10.5, which does not say where an embedded block's attribute goes |
| The embedded and inline bounds are computed on uncompressed sizes. A header bound above 2^32 - 1 bytes is refused whatever `limits` says | §9.2: a verdict must not depend on samples |

### Independent validation

A round trip through this crate's reader shows that writer and reader agree, not that both are
right. **FITS has an independent reader in the test suite**: `fitsrs`, a dev-dependency used as
a black box by *Differential FITS check, for writing*. That check runs without `read`. What
`fitsrs` does not see is carried by *FITS structure, asserted on bytes*, *Card formatting at
every boundary* and *Every FITS record parses under Appendix A*. The classifier of the last is
written from the standard's appendix alone. **XISF has no second decoder**, and these substitute:

| Substitute | What it establishes | What it does not |
| --- | --- | --- |
| Byte-level assertions written from the specification, with the literal file and the fixed-point sweep | The layout §9.2, §10 and §11 state, by tests that call no reader | That the author read the specification correctly |
| `roxmltree`, on every push (*Every written header parses under an independent XML parser*) | Well-formedness, the namespace declaration, and that a strict parser sees the stated text after the attribute-value normalization of XML 1.0 §3.3.3. The reader's own parser does not test that property | Anything about XISF |
| The block check of *XISF structure, asserted on bytes*, which calls the codec crates and the fixtures' `shuffle` helper directly | Byte order, shuffling, splitting and digests, independently of `src/xisf/` | That another implementation of a codec accepts the bytes. Only zstd meets another implementation: libzstd writes it and `ruzstd` reads it. No C LZ4 or zlib decoder joins the dependency graph: the two local decodes below show it for those codecs |
| The reader's own anchor | The reader agrees bit for bit with the FITS files its corpus variants came from, and its fixtures stay hand-built | That an independent decoder accepts the output |
| A leniency table, in `tests/COVERAGE.md` | For every rule the reader relaxes on read, as the library design's § FITS decisions and § XISF decisions record them, the byte-level assertion that shows the writer does not need the relaxation | Leniencies nobody has noticed |

Five checks cannot be CI criteria. Each is maintainer-local, runs once on `Strict` output
before the release, and has its date and result recorded in § Local corpus validation.

| Check | How |
| --- | --- |
| Schema validation | `tools/validate-xisf-schema.sh` fetches the published XISF 1.0 schema into the gitignored `reference/` (it cannot be committed) and runs `xmllint --schema` over the headers an `#[ignore]`d test writes from the conformance fixtures. The fixtures include an embedded image block with a checksum, an embedded property block (`Data` under `Property`) with a checksum, an inline property block, an empty vector, and an `Image` with `offset="-0"`, so that each form whose validity the prose alone does not settle is a graded result |
| Opening written files in PixInsight | The synthetic units of `12_multi_image` and `13_xisf_codecs`. The stronger form has PixInsight convert a written unit to FITS and this crate's reader compare the two bit for bit. Until that is done once, written XISF is validated against this crate's reading of the specification and nothing else |
| `fitsverify` over written FITS | With `fits_checksum` on and off. It is an installed tool, never a dependency, and its source is not consulted |
| An independent LZ4 decode | The LZ4 subblocks of the synthetic set, decompressed by liblz4 through any binding of it as a black box, and compared with the input |
| An independent zlib decode | The zlib subblocks of the synthetic set, at levels 1, 6 and 9, decompressed by the system's zlib through any binding of it as a black box (Python's `zlib` module is one), and compared with the input. It is an installed library, never a dependency, and its source is not consulted |

### Local corpus validation

`tests/corpus.rs` holds the write tests under the decode sweep's variable, `#[ignore]`, walk
and work queue. For each frame: headers into a `Document` with `push_header`; every property
block fetched through a seekable source and placed with `Property::with_bytes`; then, per
target, `plan`, the verdict asserted against the outcome, the write into memory through
`write_at` in the reader's chunks, the reread and the comparison rules of § Acceptance
Criteria. Output never reaches a disk, so no converted frame, with its coordinates, exists
outside the process. A run prints counts and sizes and no value. Every frame gets both targets
uncompressed under `Strict`, on both sink kinds, and its own format under `Lenient`. The codec
sets run over a spread of frames. Each position skipped for the decode sweep's byte budget is
counted.

| Check | What it establishes |
| --- | --- |
| Verdict equals outcome on every frame | The rules meet keyword and property text nobody invented |
| Same-format and cross-format round trips, with `fitsrs` over written FITS | Identical native bits, identical metadata where the plan says lossless, and the flip on the frames it exists for: `BITPIX = 16` under `BZERO = 32768` |
| Same-format copy under `Lenient` | The guarantee of § Conformance on real frames: no refused plan, and no loss outside its exceptions table, counted by subject and cause |
| Every block-valued property copied and reread | *A copied block is lossless* over the corpus's 2,052 blocks, the astrometric solutions of the integrated masters among them, except a block holding a property the writer generates, which a copy restates under the generated-properties row and the test counts apart |
| The outcome counts | How many frames convert losslessly in each direction and what the rest lose, by effect and cause, under each conformance value. Every tile-compressed file fails `push_header` and is counted |
| The cross-revision digest | *The release states that decoded output did not move*: a digest per decoded position, printed at 0.4.1 and at the release and compared outside the repository |

The corpus cannot notice what the reader never surfaces (§ Format support matrix). It does not
cover `UInt64`, `Normal` storage, big-endian or embedded pixel blocks, `RowInterleaved` feed,
or property blocks that are compressed, embedded or big-endian. Fixtures carry those alone.

**Recorded here when run**, before the tag: the outcome counts; `E` per codec and level; the
measurement behind `WRITE_MULTIPLE`, whose value § Hardening → Fuzzing states; the
measured residency of an unsplit shuffled block; the header sizes of the two shapes of § Hardening →
What a hostile source can make the writer hold; encode throughput; the powerset's time; the five
maintainer-local checks.

**Peak write memory, measured 2026-12-14** by `tests/peak_memory_write.rs` (allocation form,
macOS arm64, release profile) and `tests/peak_memory_resident_write.rs` (resident form, the
`rust:1` Linux container). `S` is the 25 MP frame, 50,331,648 bytes.

`E` per codec and level. `E_bare` is one bare encoder call on an 8 MiB incompressible subblock
into a supplied buffer; the constant is what `residency` adds, which the criterion holds between
`E_bare` and twice it.

| Codec, level | `E_bare`, bytes | Constant |
| --- | --- | --- |
| `zlib`, 1 to 9 | 319,326 at every level | 384 KiB |
| `lz4` | 16,384 (the table of 32-bit entries) | 24 KiB, both tables |
| `zstd` 1, 2, 3 | 582,704; 779,312; 1,303,600 | 704, 896, 1,472 KiB |
| `zstd` 4, 5 and 6, 7 and 8 | 2,614,320; 3,138,608; 5,760,048 | 2,880, 3,456, 6,336 KiB |
| `zstd` 9, 10 and 11, 12 | 11,002,928; 21,488,688; 42,460,208 | 12,096, 23,616, 46,656 KiB |
| `zstd` 13, 14, 15 | 34,071,600; 50,848,816; 67,626,032 | 37,440, 55,872, 74,304 KiB |
| `zstd` 16, 17, 18, 19 | 34,220,848; 50,998,064; 51,642,542; 85,196,974 | 37,632, 56,064, 56,768, 93,632 KiB |

The estimates these replace stated 512 KiB for `zlib`, 64 KiB for `lz4` and 16 to 256 MiB for
`zstd`. The writer's own state beside its named buffers, its positions, generated text and digest
state, peaked 1,705 bytes over `H + R` (an XISF digest on a seekable sink) and 9,321 bytes for
256 XISF images, so `residency` adds 4 KiB for it and 64 bytes an XISF image.

The two shapes of § Hardening → What a hostile source can make the writer hold, written to XISF
on either sink: the FITS file of 256 `IMAGE` extensions under a primary of 4096 cards, 1,802,880
bytes, makes a unit of 56,383,243 bytes and peaks at 56,657,268 against a residency of
56,668,427; 256 distinct XISF images reaching one 1 MiB `CONTINUE` chain, a unit of 1,100,022
bytes, make one of 268,484,875 bytes and peak at 268,758,900 against 268,769,803. **Their XML
headers, measured 2026-12-14**, are 56,382,715 bytes, 31.3 times the FITS source, and
268,484,347 bytes, 244 times the XISF one: the header length field of each unit, equal to the
bytes before `</xisf>` ends, the same on a sequential and on a seekable sink. Each unit is its
16-byte preamble, that header and 512 bytes of samples.

The unsplit shuffled block, `Subblocks::Auto` on a seekable sink: under `zlib` the peak is
100,982,846 bytes (2.006 `S`) under both supplies, against a residency of 101,061,414; under
`zstd` level 1, 101,442,832 against 101,585,701. An unshuffled block under `Whole` peaks at
100,982,782 under both. The resident form converts the frame to shuffled `zstd` at 2.015 `S`
above the baseline streamed and 2.006 `S` by `read_samples` then `write_image`, against an
allowance of 2.466 `S`; to FITS at 299,008 bytes and to plain XISF at 262,144.

The measurement behind `WRITE_MULTIPLE`, 16: over the seven write targets' seeds and a 60-second
run of each, no write allocated more than the header-cap term plus 2.8 times its predicted
output. On documents past that term, plain samples cost 1 to 1.4 times, an XISF digest or a
shuffle 2, FITS `CHECKSUM` 3, Base16 text with a digest 5, and 20,000 duplicate-named FITS
keywords of quotes under `Lenient` 14.1. The 25 MP frame shuffled under `zlib` into a `Vec`
allocates 3.01 times its prediction.

**The outcome counts, measured 2026-12-14** by `tests/corpus.rs`,
`write::every_frame_copies_as_its_plan_says` (release profile, `--all-features`), over the 1,566
frames of the walk. 1,437 are described: 60 FITS and 1,377 XISF. Of the rest, 120 are the
tile-compressed files, each of whose positions `push_header` refuses as `Unsupported`, and one
more has no position the reader accepts; 8 hold a position above the decode sweep's 1 GiB budget,
8 positions in all, counted and not written. No frame fails a check.

| Direction | `Strict`: lossless, with a loss, refused | `Lenient`: lossless, with a loss, refused |
| --- | --- | --- |
| FITS to FITS | 60, 0, 0 | 60, 0, 0 |
| FITS to XISF | 46, 0, 14 | 59, 0, 1 |
| XISF to XISF | 988, 389, 0 | 1,377, 0, 0 |
| XISF to FITS | 446, 931, 0 | 446, 931, 0 |

What the rest lose, by frame and by finding. FITS to XISF under `Strict`: 13 frames refused for
`Refused`, `Conformance` on an image attribute, which `Lenient` writes
with 13 `NonConforming` findings, and one refused under both values for `Refused`,
`TargetFormat` on the samples. XISF to XISF under `Strict`: 389 frames with `NotWritten`,
`Conformance`, over 1,183 properties and 18 keywords, which `Lenient` writes as 1,201
`NonConforming` findings. XISF to FITS under either value: 931 frames with `NotWritten`,
`TargetFormat`, over 6,862 properties and 952 attributes, and under `Strict` 2 frames with
`NotWritten`, `Conformance` over 18 keywords, which `Lenient` writes. The `Note` findings are
10,320 `WriterOwned` on properties from an XISF source and 180 `WriterOwned` on the document
and 77 on keywords from a FITS source to XISF.

The same-format copies under `Lenient` meet § Conformance → Same-format copies under `Lenient`
with no exception used: none is refused and none has a `NotWritten` or `Altered` finding. Of the
2,052 property blocks, 2,022 reread equal from a same-format copy under either value. The other
30 are copies of `Metadata` properties the writer generates, held as `String` blocks, which a
copy restates with the writer's own (`Note`, `WriterOwned`, the generated-properties row). Every
image written to FITS, 60 from FITS and 1,377 from XISF under each value, is read by `fitsrs` as
the samples stored, and the flip runs on 282 unsigned XISF images written to FITS and 32 FITS
images under `BITPIX = 16`, `BZERO = 32768` written to XISF. The codec sets ran over one frame in
sixteen, 90 frames with one position of the spread above the budget, under each of `zlib`, `lz4`
and `zstd` with and without shuffling and each of the five digests on a seekable sink, with the
same outcome in every one of the eleven: 63 frames lossless, 26 with `NotWritten`,
`Conformance`, one refused, and 151 property blocks reread equal beside 5 restated.

**Encode throughput, measured 2026-12-14** through `Writer`, on the `Writer` path a caller
takes: `plan`, `sequential` over a sink that keeps nothing, one `write_image` and `finish`,
timed from the opener to the end of `finish` and the best of three. The frames are two of the
corpus's `xisf_variants`, 9,576 by 6,388 by one channel (61,171,488 samples), read with
`read_samples` before the clock starts: the `UInt16` frame, 122,342,976 bytes, and its `Float32`
counterpart, 244,685,952 bytes. Release profile, `--features libzstd`, macOS on Apple M5 Max,
one thread. Figures are input megabytes (10^6 bytes) a second, then stored bytes over input
bytes. The `UInt16` rows were measured twice, and agree within 5 percent.

| Configuration | `UInt16`: MB/s, stored/input | `Float32`: MB/s, stored/input |
| --- | --- | --- |
| FITS | 40,426; 1.000 | 47,835; 1.000 |
| FITS, `fits_checksum` | 7,154; 1.000 | 7,158; 1.000 |
| XISF, plain | 45,000; 1.000 | 46,901; 1.000 |
| XISF, SHA-256 | 3,234; 1.000 | 3,096; 1.000 |
| XISF, `lz4`; `lz4+sh` | 525, 0.578; 1,615, 0.570 | 879, 0.449; 686, 0.570 |
| XISF, `zlib` 1; `zlib+sh` 1 | 332, 0.461; 453, 0.324 | 273, 0.380; 276, 0.326 |
| XISF, `zlib` 6; `zlib+sh` 6 | 20, 0.361; 84, 0.325 | 22, 0.228; 23, 0.294 |
| XISF, `zlib` 9; `zlib+sh` 9 | 7, 0.358; 47, 0.324 | 6, 0.214; 9, 0.290 |
| XISF, `zstd` 1; `zstd+sh` 1 | 510, 0.377; 1,042, 0.301 | 627, 0.238; 653, 0.276 |
| XISF, `zstd` 3; `zstd+sh` 3 | 336, 0.353; 493, 0.312 | 615, 0.235; 345, 0.308 |
| XISF, `zstd` 9; `zstd+sh` 9 | 79, 0.349; 109, 0.317 | 89, 0.223; 72, 0.292 |
| XISF, `zstd` 19; `zstd+sh` 19 | 4, 0.308; 2, 0.289 | 4, 0.169; 2, 0.256 |

Uncompressed output runs at memory speed, the byte-order pass and the flip included, and a
digest costs what the hash costs. Every compressed row is the encoder's own speed: the default
level, 1, of each codec writes either frame in under a second, and the top level of each takes 3
to 108 s and stores from 0 percent less than level 1 (shuffled `UInt16` under `zlib`) to 44
percent less (unshuffled `Float32` under `zlib`).

**The feature powerset's time, measured 2026-12-14** by `tools/feature-powerset.sh`, the 32
combinations, on macOS on Apple M2 Ultra (24 cores): 57 s from an empty target directory, 33 s
after an edit to `src/lib.rs` with the dependencies built, and 4 s with nothing changed. The
estimate of § Operations → The powerset, 70 to 80 s from 0.4.1's 16 to 18 s for 8
combinations, was for the second case; the `build` lane's runner is slower than this machine.

**The five maintainer-local checks, run 2026-12-14** on macOS arm64, every unit written under
`Strict` by the `#[ignore]`d tests of `local_validators` in `tests/conformance_write.rs` or by the
two examples, synthetic, and removed after the run. No check found a defect.

| Check | Tool | Result |
| --- | --- | --- |
| Schema validation | `tools/validate-xisf-schema.sh`: `xmllint` of libxml2 2.9.13 against `xisf-1.0.xsd` as published on 2026-12-14 (SHA-256 `0ca64e8ae33e75e58dad8e0abdb41900fe86752f7a058bed125f792545951ab2`) | 35 headers, all valid: the 22 keyword and property rows of the conformance tables and the 8 rows of the unmoved table that `Strict` writes (16 documents are refused and write nothing, the image-attribute rows among them), and five documents holding an embedded image block and an embedded property block each with a checksum, in Base64 and in Base16, an inline property block, an empty `F64Vector`, `offset="-0"`, compressed subblocks under big-endian, alignment, and several images in `Normal` and planar storage |
| PixInsight | PixInsight Core 1.9.6 Lockhart, build 1723 (arm64), in automation mode | The 26 units of `13_xisf_codecs` built with `libzstd` and the unit of `12_multi_image`, 29 images, open with no read-side warning, as do the four FITS files of `12_multi_image`. The stronger form: each of the 29 images saved by PixInsight as FITS and read back by this crate's reader is the XISF image bit for bit, native samples compared, `UInt16` through the Table 11 flip |
| `fitsverify` | `fitsverify` 4.22 (CFITSIO 4.7.0) | 138 units, 69 with `fits_checksum` off and the same 69 with it on: the FITS conformance rows `Strict` writes, the nine sample formats, the three layouts. 0 errors. 18 warnings, one on each of the 18 sample-format units, the units that hold a `CONTINUE` string: the long-string convention without the `LONGSTRN` keyword, which FITS 4.0 Appendix H says is no longer required or recommended, and which the writer, stating no keyword the caller did not, does not add. The checksum units verify their `CHECKSUM` and `DATASUM`. The five FITS files of `08_write_image` and `12_multi_image` verify with no warning |
| Independent LZ4 decode | liblz4 1.11.1 (`LZ4_decompress_safe` through `ctypes`), `tools/independent-decode.py` | 8 units, `UInt16` and `Float32`, shuffled and not, whole and in 4 KiB subblocks: 20 subblocks decoded, every block equal to its input |
| Independent zlib decode | the system's zlib 1.2.12 through Python's `zlib` module, the same tool | 24 units at levels 1, 6 and 9 over the same axes: 60 subblocks decoded, every block equal to its input |

Written XISF is therefore validated against another implementation's reading, PixInsight's, as
well as against this crate's reading of the specification.

### Testing mechanics

The test tree is the implementer's, except as follows. Test files are gated in-file.

| Rule or path | Why |
| --- | --- |
| Samples are compared by `to_bits()` through `tests/common/roundtrip.rs`. That file also holds the document-against-reread diff, which compares properties per scope. `Native` moves there from `tests/differential.rs` and gains `U16`, `U32` and `U64`. Compressed bytes are never compared with a stored expectation | A test with its own notion of "equal" is how a loss goes ungraded |
| Generated documents come from a hand-written seeded generator in `tests/common/`. The rows a plan can raise are a `const` table the property test ticks off | No dev-dependency is added for generation, and a failure reproduces from its seed |
| The four internal checks and their two message criteria are `#[cfg(test)]` unit tests in `src/write/writer.rs` | A file under `tests/` reaches no private item, and a test-only public item or feature would change the surface or the powerset |
| Every test that compares bytes states the creation time | The default reads the clock |
| Where a test asserts expected bytes, they are typed literals, not built by a helper, and reader fixtures stay hand-built. A unit of `tests/write_matrix.rs` asserts none: it is reread and compared with its input | The reader's fixture helpers are not an oracle for the writer, and the writer is not one for the reader |
| Random pixels are a required fixture | The raw fallback is the code that handles an encoder returning nothing shorter |
| Tests assert classes, findings and bytes, never text, except the message tests § Conformance and § Errors name | Texts are not an interface |
| `tests/write_matrix.rs` generates its sets. Each set of § Options → The test matrix is one table of axis values in the source and one loop over their product. A unit is named by its axis values | A failure names its combination. Rows that need `libzstd` compile under it, and only the image size is ever reduced |
| The structured fuzz input is decoded by hand, in one file shared by path between `fuzz/` and `tests/fuzz_replay.rs` | A derived decoder would add a dev-dependency to the crate and make a hand-written seed unreadable |
| `tests/write_validation.rs` | One test per step of § Errors → Write validation order, named for the step, and the two-fault tests |
| `tests/fits_write_decisions.rs`, `tests/xisf_write_decisions.rs`, `tests/conformance_write.rs` | One test per row of the two tables above; the §7.1 claim graded whole and one case per row of the tables of § Conformance |
| `tests/fits_checksum.rs`, and the Appendix A classifier in `tests/common/` | The checker shares nothing with the checksum encoder, and the classifier never calls the reader's card lexer. Otherwise neither is a second opinion |
| `tests/write_roundtrip_memory.rs`, `tests/write_sizes.rs`, and the `fitsrs` check | The first two touch no file, so the `targets` lane runs them by name on `i686`. The third is gated on `write` and `fits` alone |
| `tests/peak_memory_write.rs`, `tests/peak_memory_resident_write.rs` | Each installs an allocator or reads `/proc`, is the one measuring test in its file, and is run by name |

## Deferred and out of scope

Questions considered during design and explicitly not answered. Each entry is a decision, not a
gap: do not treat these as missing design, and do not re-litigate them without genuinely new
evidence. Entries are referred to by their question, not by number.

1. **Deferred** — Should the writer produce tile-compressed FITS images?
   _Reason: The reader declines the family, so no round trip can grade it. It also needs a binary-table writer. It reopens with the reader's second pass (library design, § The extension path)._
2. **Out of scope** — Should the writer produce FITS tables, random groups or special records?
   _Reason: The reader skips or declines each, `Samples` describes none, and their keywords never enter an image HDU (§ Writing FITS → Keywords never written)._
3. **Out of scope** — Should the writer produce distributed XISF, or `url(...)` and `path(...)` locations?
   _Reason: §10.2 forbids external blocks in a monolithic unit and the reader declines them, so the writer would produce files its own reader refuses._
4. **Out of scope** — Should the writer accept complex samples or CIELab images?
   _Reason: `Samples` cannot carry complex samples, and CIELab needs the colour-space machinery the library design declines. On an XISF target a CIELab description is `Refused`, `TargetFormat` (§ Conformance → Rules the setting does not move); on a FITS target its colour space is `NotWritten`, `TargetFormat`, as `Rgb` is._
5. **Out of scope** — Should the writer sign XISF units, or carry a source's signature?
   _Reason: Signing needs an XML-DSig and certificate stack far larger than the writer. A source's signature covers a different byte stream and is not surfaced by the reader._
6. **Out of scope** — Should the library map metadata across formats (`IMAGETYP` to `imageType`, `BAYERPAT` to `ColorFilterArray`)?
   _Reason: Each mapping is a policy with competing conventions. A metadata converter is where a consumer attaches its own; the library ships none._
7. **Out of scope** — Should the writer update a file in place, or append to an existing file?
   _Reason: That needs random-access writing, a header that can grow and a reader for the file being changed, which is a different component. A caller reads, edits the description and writes._
8. **Deferred** — Should images be declarable one at a time, so a multi-image pipe converts in one pass?
   _Reason: A complete document is what lets the plan state every verdict and size before the first byte. An incremental writer changes no file already written, so it can be added._
9. **Deferred** — Should stored compressed blocks pass from an XISF source to an XISF output undecoded?
   _Reason: It bypasses the losslessness query and needs the reader to surface undecoded pixel bytes, which the library design defers (its entry on raw block bytes)._
10. **Deferred** — Should the writer emit `Thumbnail`, `ICCProfile` or `RGBWorkingSpace`?
    _Reason: The reader surfaces none, so a copy has nothing to hand over, and generating a thumbnail is an interpretation. They become writable when the reader reports them._
11. **Deferred** — Should the reader report an inventory of what it skipped?
    _Reason: It would close the one gap in "nothing is lost silently", but it is a reader feature with its own caps and fuzz surface. Meanwhile the set is fixed and listed in § Format support matrix._
12. **Deferred** — Should shared elements be written once and referenced (`Reference`, `uid`)?
    _Reason: Sharing changes size only, and the reader flattens it. The writer would have to generate identifiers unique against the caller's `id`s. It changes no file already written._
13. **Deferred** — Should `Keyword` and `Property` gain typed constructors, and metadata converters a trait form?
    _Reason: The reader reports text, so the writer takes text. Both are additions beside what exists._
14. **Out of scope** — Should the library install the converter as a binary?
    _Reason: A binary is a product with a compatibility surface of its own, flags included. It is the separate crate in `cli/`, which depends on this one and has a design and a version of its own._
15. **Deferred** — Should more sample converters be built in, float-to-integer included?
    _Reason: Quantizing needs a rounding rule and an out-of-range policy with no one obvious answer. The rest are a few lines of `Conversion::map`. This is the named follow-up set._
16. **Out of scope** — Should a conversion take shapes beyond an element-wise `map`: chains, run-level, fallible, stateful or position-aware functions?
    _Reason: Processing that depends on position or on earlier samples (flat-field correction, dithering) is neither decoding nor encoding, and those are all this library takes on. It would also make the output depend on how runs are cut. A fallible function makes every verdict provisional, and a chain is one closure a caller composes._
17. **Out of scope** — Should a sample converter change geometry or channel count (debayering, RGB to grey, binning)?
    _Reason: Each is an interpretation with many defensible algorithms. A caller does it by hand and describes the result with `ImageSpec::new`._
18. **Deferred** — Should vector and matrix property values be built from typed values?
    _Reason: Raw bytes carry every block value. Typed construction arrives with typed decoding (the property-blocks design's Deferred entry), so the reader reads back the form that is written._
19. **Deferred** — Should the reader verify FITS `CHECKSUM` and `DATASUM` on request?
    _Reason: Verification is a reader option with an error path of its own: a change to the decode contract that writing does not need. The cards are reported as keywords, and written ones are test-verified._
20. **Deferred** — Should `lz4hc` be written through a C binding behind a feature, or `Codec::Zstd` by a pure-Rust encoder in a default build?
    _Reason: § Dependencies → The encoder behind each codec: no pure-Rust encoder for either is fit to depend on. Both are additions: `Codec` gains a variant on user demand, and a second zstd encoder moves written bytes and no reread result._
21. **Deferred** — Should compression, checksum, byte order and location be settable per image?
    _Reason: Settings are file-wide, which keeps the plan and the generated `Metadata` properties single-valued. No consumer need is shown, and an override on `ImageSpec` is additive._
22. **Deferred** — Should zstd levels 20 to 22 or below 1 be written, subblocks that do not shrink be merged (§10.6.1), or a one-channel FITS image be writable with a degenerate third axis?
    _Reason: § Options → Declined has each, with the clause of the admission rule it fails. Each is an addition that changes no file already written._
23. **Deferred** — Should blank header records be reserved before `END`?
    _Reason: They serve a tool that inserts cards in place, which is out of scope here, and no reader requires them._
24. **Deferred** — Should conformance be controlled per rule or per target?
    _Reason: One setting answers the caller's question, conforming or carried as given (§ Conformance). `Conformance` and `WriteOptions` are `#[non_exhaustive]`, so finer control is an addition._
25. **Deferred** — Should property blocks be shuffled?
    _Reason: Shuffling needs an item size, which `String`, `Other` and scalar-typed blocks lack, and the median property block in the corpus is 16 bytes (§ Writing XISF → Properties)._

## Amendments to the library design document

[The library design](2026-08-18-astroframe-library.md) stays the specification of decoding. Each
amendment either corrects a sentence that writing makes false or adds a pointer to the section here
that owns a rule. An amended sentence is written in the change that completes the phase of
§ Detailed Implementation → Build order which makes it true, and a pointer in the change that
completes phase 0. A row whose sentences become true in different phases is therefore applied in
parts. Phase 0 writes what the split and the reader changes make true: the five features and the
powerset, the shared lexers, step 1 of normalization, the commentary rules. Phases 1 to 5 write the
write surface, the lanes and the `libzstd` feature as each is built, and phase 6 the fuzz targets.
The tables below for other files follow the same rule. Until an amendment is applied, where the two
documents disagree about writing, this one governs. Every amended sentence describes the crate as it
is; what changed is a line in `CHANGELOG.md`.

| Library design section | Amendment |
| --- | --- |
| Title and § Problem | The title is kept. "It is decode-only: nothing in it writes a frame" is replaced by a sentence scoping the document as the decode specification and naming this document for writing |
| § Licensing boundary | Discipline 1 covers the forward shuffle as well as the unshuffle. The licence paragraph names the `libzstd` feature's three crates and their BSD licences as outside the default graph |
| § Layering | Layer 1 has two directions. Layer 2 is reached from the reader, and from the writer's conversion stage only when a caller attaches a sample converter |
| § Normalization | Step 1 is a crate-private function shared with the built-in converters, and the sealed half of `Sample` carries what `Conversion::map` needs (§ Module layout here). No arithmetic changes |
| § The organizing principle: report, don't interpret | "Never synthesizes a keyword" gains the writer's stated exception: structure, and the generated `Metadata` properties (§ The organizing principle: write what the caller states here) |
| § The API | The write surface is listed in this document. The constructors on `Keyword`, `Property`, `Cfa`, `Resolution` and `DisplayFunction` exist under `write`, and `PropertyType::as_str` in every configuration. `ValueKind` chooses a keyword's serialization on write |
| § Streaming | One contract is added: for XISF `Normal` storage with several channels, chunks arrive row-major across channels and a chunk never spans rows. `FeedOrder::RowInterleaved` relies on it |
| § Format support matrix | "Writing" leaves the Declined column of the "Both" row. The conformance paragraph names the §7.1 baseline-encoder claim of § Format support matrix here |
| § Errors | Each class gains its writer meaning (§ Errors here): `LimitExceeded` is also the class of a plan refused over `WriteOptions::limits`, and `Io` also carries a failed internal check of the writer. `InvalidRequest` means caller errors on every write path. No variant is added for writing |
| § Hardening and § The caps | `Limits` does not bound writer input. Output that exceeds a cap is a note, or a refusal where a setting the caller named causes the excess (§ Hardening → Output that exceeds a reader's limits) |
| § Fuzzing | The seven write-side targets are named. `ALLOC_MULTIPLE` bounds the read half only; `WRITE_MULTIPLE` bounds the write half against predicted output |
| § Dependencies | The rule reads: the default feature set is pure Rust, and `libzstd` is the single named exception (§ Dependencies → The pure-Rust rule, amended). `ruzstd` stays decode-only. The `lz4_flex` row records `safe-encode` under `write`. The table gains the optional `zstd` row, and the MSRV table `zstd` 0.14, `zstd-safe` 8.4 and `zstd-sys` 2.2 at 1.64. The crate-layout paragraph names five default features |
| § Operations | The powerset is 32 combinations by a generated loop. The lanes table gains the steps and the `libzstd` job of § Operations → Lanes here. "No C dependency anywhere" is qualified to the default feature set. The versioning paragraph gains the clause on written output |
| § Acceptance Criteria | *Documentation* covers the write contract as well as the read contract |
| § Module layout | The ban on format modules in `src/normalize.rs` gains its converse: no write module names `Normalizer` except `src/write/sample_convert.rs`. The FITS value lexers and XISF scalar grammars are shared with the writer, which calls them to decide agreement and validity and never to format |
| § Decisions the implementer must not silently change, § FITS decisions, § XISF decisions | Three reporting rules: a FITS record named `COMMENT`, `HISTORY` or blank is commentary whatever follows the name (§4.4.2.4); an XISF `COMMENT` or `HISTORY` keyword with an empty value is `ValueKind::Commentary`; so is an XISF keyword with an empty `name` and an empty `value`. § Operations → Release here gives the text each reports, and the one test for an empty value: a `value` attribute that is absent, empty or ASCII blanks only, the null string `''` excluded. The row on a missing `Metadata` element keeps its ruling and loses its decode-only argument |
| § Testing mechanics | The header-length fixed point is production code in the writer, graded by its own criterion. Reader fixtures stay hand-built and are never generated with the writer |
| § Deferred and out of scope | Entry 1, on writing, is replaced by a pointer to this document. The entry on raw undecoded block bytes gains the pass-through reason; the entry on preview paths notes that a `Thumbnail` does not survive a conversion |
| Everything about block-valued properties | Those amendments are [the property-blocks design](2026-12-12-astroframe-property-blocks.md)'s and are not repeated here |
| § How this document is scoped, § Sources: `Read` versus `Read + Seek`, § Deliberate divergences from prior art, § Alternatives, § Invariants, § Local corpus validation, § The extension path | Each gains one pointer to the section of this document that owns the write-side rule. No sentence changes |

**`docs/implementation-decisions.md`.**

| Entry | Amendment |
| --- | --- |
| *A card's value carries its kind* | The kind chooses the serialization on write: quoting for `CharacterString`, text as given for `Other`, the commentary layout for `Commentary` |
| *The equal-length reading* | The writer's side of it: a compressed subblock of exactly its uncompressed length is never emitted |
| *Dependency policy: one reviewed exception* | A banned-construct grep hit from `safe-encode` or the encoder halves of the codec crates is recorded in the same form. None is expected |
| An entry recorded with the others | The chunk order for `Normal` storage is a contract (the § Streaming amendment above) |
| An entry recorded with the others | The three commentary reporting rules of § Operations → Release: for commentary to cross, the two formats must agree on what a commentary keyword is. An XISF keyword with an empty `name` and `value` is the form a blank-named FITS record takes there |

**`docs/intentional-patterns.md`.**

| Entry | Amendment |
| --- | --- |
| *Header-derived text is `Arc<str>`, never `String`* | The invariant covers the write report: a finding holds its item by reference count, and a document-scope finding appears once |
| *The normalization line* | No write module names `Normalizer` or anything of `normalize` beyond `SampleRange`, `Sample` and `Scaling` except `src/write/sample_convert.rs`, and a grep holds it. The conversion loop is element-wise and holds no reduction |
| An entry recorded with the others | A failed internal check returns `Io` from the writer and panics in the reader. The entry records the difference in both directions, so that neither is corrected to match the other (§ Errors → A failed internal check) |

**Files outside `docs/`**, listed so the implementation change is complete. None is edited by
this design. Each changes with the phase that builds what its row names, and the Dependabot merge
skill with the `libzstd` feature, in phase 4.

| File | Change |
| --- | --- |
| `Cargo.toml` | Features, the optional `zstd` dependency, the `roxmltree` dev-dependency, the `[[example]]` tables, crate metadata, the version; `all-features = true` leaves the docs.rs metadata (§ Features and packaging, § Operations) |
| `README.md`, `CHANGELOG.md`, `src/lib.rs` | A reader and a writer; the pure-Rust paragraph qualified to the default feature set; a writing section whose example is a doctest; the 0.5.0 entry (§ Operations → Release); the clause on written output |
| `CLAUDE.md`, `CONTRIBUTING.md` | The block of § Operations → Local verification, the write-side resident-memory command, the maintainer-local validators, and the release rule's sentence on written output |
| `examples/README.md`, `tools/` | § Examples and the converter tool; the maintainer-local schema check; `tools/check-pure-rust.sh` grades the default graph by name |
| `.github/workflows/` | § Operations → Lanes |
| `fuzz/Cargo.toml`, `tests/fuzz_replay.rs` | § Hardening → Fuzzing |
| `tests/COVERAGE.md`, `tests/conformance.rs` | A section for each of W1 to W5, and fourteen fuzz targets named; the §7.1 encoder abilities are graded in `tests/conformance_write.rs` |
| The Dependabot merge skill | A bump of `zstd` or `zstd-sys` changes bundled C and is reviewed by the `libzstd` lane's graph check and the licence lane. A `ruzstd` bump needs no encoder review: the crate decodes only |

