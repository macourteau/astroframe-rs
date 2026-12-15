//! `astroframe` reads and writes FITS and XISF astronomical image frames.
//!
//! Reading a frame produces two things: the header metadata a tool needs — geometry, exposure,
//! gain, pixel scale, pointing, timestamps — and the pixels themselves, either in the file's own
//! sample type or normalized to `f32` in `[0,1]`, row-major and channel-planar. Writing produces
//! FITS image HDUs or a monolithic XISF unit from native samples and a description of each
//! image, to any `std::io::Write` sink, and says before the first byte whether the file will
//! reread as described.
//!
//! The default feature set is pure Rust end to end: no C library, no `-sys` crate, and no
//! build-time toolchain beyond `cargo`. The compression and hashing dependencies are Rust
//! implementations, and the crate sets `#![forbid(unsafe_code)]`. The one exception is named and
//! off by default: the `libzstd` feature, which compiles libzstd from C to write zstd.
//!
//! # Report, don't interpret
//!
//! `astroframe` reports what the file says. It applies exactly one transformation — the
//! sample-to-`[0,1]` normalization the format specifications define — and it applies no
//! other. Policy belongs to the consumer.
//!
//! | Thing the file says | What `astroframe` does |
//! | --- | --- |
//! | FITS `ROWORDER = 'BOTTOM-UP'` | Reports [`RowOrder::BottomUp`]; delivers rows in stored order |
//! | XISF `orientation="90;flip"` | Reports it; delivers samples in stored order |
//! | FITS `PEDESTAL`, XISF `offset` | Reports it; subtracts nothing |
//! | A keyword a consumer cares about | Reports the value as text, verbatim |
//!
//! The rule cuts the other way too: a frame it cannot decode under its documented rules is an
//! error, never a best guess. The writer keeps the same rule from the other side: it writes what
//! the caller states, and converts no sample the caller did not attach a converter for.
//!
//! # Normalization is pinned bit-for-bit
//!
//! One primitive, shared by every container, so the two formats cannot drift apart. Three
//! steps, in this order and no other:
//!
//! ```text
//! k = 1.0f32 / ((hi - lo) as f32)     // the reciprocal, rounded once, computed per range
//! t = (x - lo) as f32                 // the level, offset and narrowed to f32
//! y = t * k                           // the multiply -- never a divide
//! ```
//!
//! It is deliberately **not** the idiomatic `x as f32 / 65535.0`: division is correctly
//! rounded, one rounding, where the pinned form has two, and the two disagree on 512 of
//! 65 536 `UInt16` levels and on 126 of 256 `UInt8` levels. Which is *more* accurate is not
//! the point — the point is that one of them has to be chosen and written down, because a
//! consumer comparing this crate's output against another decoder's needs to know which.
//! See [`Normalizer`] and [`docs/intentional-patterns.md`](https://github.com/macourteau/astroframe-rs/blob/main/docs/intentional-patterns.md).
//!
//! **The decoded bits are part of the public API.** A release that changes one ULP of output
//! for an input it previously decoded is a breaking change. For written output the contract is
//! what a file decodes to and what the plan says, never the bytes: a release that changes what a
//! reread reports, or a plan's verdict, is breaking, and one that changes only the bytes written
//! is not.
//!
//! # Features
//!
//! `fits` and `xisf` say which formats are compiled, `read` and `write` which directions, and
//! `checksum` adds XISF block checksums in whichever directions are on. All five are on by
//! default. A direction gates its public items: the reading API described below exists under
//! `read` and the writing API under `write`, each in its own chapter. A format gates none: a
//! file in a format this build lacks is refused with [`Error::Unsupported`] when it is met, and
//! a plan to write one is refused for the build. With no direction a build is the shared types
//! and the normalization primitive.
//!
//! `libzstd`, off by default, supplies the writer's zstd encoder, libzstd through the `zstd`
//! crate. It is the one feature that compiles C. It gates no public item: without it a plan
//! asking for zstd is refused for the build. Every build with `xisf` reads zstd.
//!
// The reading chapter: it links to the reading API, which exists under `read` alone, and
// rustdoc fails on a link to an item that is not compiled.
#![cfg_attr(feature = "read", doc = include_str!("reading.md"))]
// The writing chapter, under `write` for the same reason.
#![cfg_attr(feature = "write", doc = include_str!("writing.md"))]
#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![warn(missing_debug_implementations)]
// The README's examples are compiled and run as doctests, so a snippet that drifts from the API
// fails the build rather than misleading a reader. `cfg(doctest)` is what keeps the README out
// of the rendered crate documentation, which covers the same ground in its own words. The
// README has a reading and a writing section, so it needs both directions.
#![cfg_attr(
    all(doctest, feature = "read", feature = "write"),
    doc = include_str!("../README.md")
)]

// Every public item has exactly one stable path: the modules are private and the root
// re-exports them. Publishing both `astroframe::Error` and `astroframe::error::Error` would
// document each type twice and semver-lock nine module paths for nothing — a caller writes
// one `use astroframe::{…}` either way. What the modules keep is their `//!` prose, which is
// maintainer-facing; the part a caller needs lives on the types, where it is met.
pub(crate) mod error;
pub(crate) mod header;
pub(crate) mod limits;
pub(crate) mod metadata;
pub(crate) mod normalize;
// `macro_use`, so the XISF decoder's `impl Samples` block reaches `samples_dispatch!`.
#[macro_use]
pub(crate) mod samples;

// The reading direction. A disabled direction removes its types: a `Reader` that can never be
// built is dead surface.
#[cfg(feature = "read")]
pub(crate) mod image;
#[cfg(feature = "read")]
pub(crate) mod options;
#[cfg(feature = "read")]
pub(crate) mod reader;
#[cfg(feature = "read")]
pub(crate) mod source;

// The three gates below are the only ones in the crate that name more than one feature. A
// format module holds a format's code for whichever directions are compiled, so it needs its
// format and a direction, and inside it every gate names one feature.
#[cfg(all(feature = "fits", any(feature = "read", feature = "write")))]
pub(crate) mod fits;
// With `read` off nothing calls the shared spelling and scalar code this module still
// compiles, and the dead-code lint is on wherever the decoder is.
#[cfg(all(feature = "xisf", any(feature = "read", feature = "write")))]
#[cfg_attr(not(feature = "read"), allow(dead_code))]
pub(crate) mod xisf;
// Keyword text is format-independent, and `write` needs it with no format compiled. The
// dead-code lint is on for it in a build that has the reader and both formats, which is where
// every item in it has a caller: the FITS decoder alone calls the value lexers, and the XISF
// decoder alone the text-level `HIERARCH` fold and unquoting.
#[cfg(any(
    feature = "write",
    all(feature = "read", any(feature = "fits", feature = "xisf"))
))]
#[cfg_attr(
    not(all(feature = "read", feature = "fits", feature = "xisf")),
    allow(dead_code)
)]
pub(crate) mod keyword_text;

// The writing direction.
#[cfg(feature = "write")]
pub(crate) mod spec;
#[cfg(feature = "write")]
pub(crate) mod write;

/// The `read` gate, graded. A disabled direction removes its types, so with `read` off none of
/// these lines compiles. Each item has its own block: a block fails as a whole, and one item
/// left ungated would otherwise hide behind another.
///
/// ```compile_fail
/// use astroframe::Reader;
/// ```
///
/// ```compile_fail
/// use astroframe::Chunk;
/// ```
///
/// ```compile_fail
/// use astroframe::Chunks;
/// ```
///
/// ```compile_fail
/// use astroframe::DecodeOptions;
/// ```
///
/// ```compile_fail
/// use astroframe::EqualLengthSubblocks;
/// ```
///
/// ```compile_fail
/// use astroframe::Source;
/// ```
///
/// ```compile_fail
/// use astroframe::Sequential;
/// ```
///
/// ```compile_fail
/// use astroframe::Seekable;
/// ```
///
/// ```compile_fail
/// use astroframe::Image;
/// ```
#[cfg(all(doctest, not(feature = "read")))]
struct ReadGate;

/// The `write` gate, graded as the `read` gate is: with `write` off none of these lines
/// compiles. The description types are the writer's, and the constructors on the shared
/// metadata types exist to build writer input, so a read-only build has none of them: there a
/// reader is the only source of a `Keyword`, a `Property` or a `Cfa`, and `Resolution` and
/// `DisplayFunction` have only `Default`.
///
/// ```compile_fail
/// use astroframe::ImageSpec;
/// ```
///
/// ```compile_fail
/// use astroframe::Document;
/// ```
///
/// ```compile_fail
/// use astroframe::FeedOrder;
/// ```
///
/// ```compile_fail
/// use astroframe::WriteOptions;
/// ```
///
/// ```compile_fail
/// use astroframe::WritePlan;
/// ```
///
/// ```compile_fail
/// use astroframe::WriteReport;
/// ```
///
/// ```compile_fail
/// use astroframe::Finding;
/// ```
///
/// ```compile_fail
/// use astroframe::Residency;
/// ```
///
/// ```compile_fail
/// use astroframe::SampleConverter;
/// ```
///
/// ```compile_fail
/// use astroframe::Conversion;
/// ```
///
/// ```compile_fail
/// use astroframe::ConvertContext;
/// ```
///
/// ```compile_fail
/// let _ = astroframe::Keyword::string("A", "x");
/// ```
///
/// ```compile_fail
/// let _ = astroframe::Keyword::literal("A", "1");
/// ```
///
/// ```compile_fail
/// let _ = astroframe::Keyword::commentary("HISTORY", "x");
/// ```
///
/// ```compile_fail
/// fn f(k: astroframe::Keyword) { let _ = k.with_comment("c"); }
/// ```
///
/// ```compile_fail
/// let _ = astroframe::Property::new("A", astroframe::PropertyType::String, "x");
/// ```
///
/// ```compile_fail
/// fn f(b: astroframe::BlockBytes) {
///     let _ = astroframe::Property::block("A", astroframe::PropertyType::UI8Vector, b);
/// }
/// ```
///
/// ```compile_fail
/// fn f(p: astroframe::Property, b: astroframe::BlockBytes) { let _ = p.with_bytes(b); }
/// ```
///
/// ```compile_fail
/// fn f(p: astroframe::Property) { let _ = p.with_comment("c"); }
/// ```
///
/// ```compile_fail
/// fn f(p: astroframe::Property) { let _ = p.with_format("f"); }
/// ```
///
/// ```compile_fail
/// use astroframe::{BlockBytes, BlockDimensions, ByteOrder};
/// let _ = BlockBytes::new(Vec::new(), BlockDimensions::Unspecified, ByteOrder::Little);
/// ```
///
/// ```compile_fail
/// let _ = astroframe::Cfa::new("RGGB", 2, 2);
/// ```
///
/// ```compile_fail
/// fn f(c: astroframe::Cfa) { let _ = c.with_name("n"); }
/// ```
///
/// ```compile_fail
/// let _ = astroframe::Resolution::new(1.0, 1.0, astroframe::ResolutionUnit::Inch);
/// ```
///
/// ```compile_fail
/// let d = astroframe::DisplayFunction::default();
/// let _ = d.with_midtones(d.midtones());
/// ```
///
/// ```compile_fail
/// let d = astroframe::DisplayFunction::default();
/// let _ = d.with_shadows(d.shadows());
/// ```
///
/// ```compile_fail
/// let d = astroframe::DisplayFunction::default();
/// let _ = d.with_highlights(d.highlights());
/// ```
///
/// ```compile_fail
/// let d = astroframe::DisplayFunction::default();
/// let _ = d.with_low_range(d.low_range());
/// ```
///
/// ```compile_fail
/// let d = astroframe::DisplayFunction::default();
/// let _ = d.with_high_range(d.high_range());
/// ```
///
/// What a read-only build keeps of the two: `Default`, the values XISF §11.11 and §11.9 name.
///
/// ```
/// let resolution = astroframe::Resolution::default();
/// assert_eq!((resolution.horizontal(), resolution.vertical()), (72.0, 72.0));
/// assert_eq!(astroframe::DisplayFunction::default().midtones().red_gray, 0.5);
/// ```
#[cfg(all(doctest, not(feature = "write")))]
struct WriteGate;

pub use error::{Error, Result};
pub use header::{
    Bounds, BoundsUnavailable, ColorSpace, DeclineClass, DeclineReason, Format, Geometry,
    Granularity, Header, ImageType, Orientation, PixelStorage, RowOrder,
};
#[cfg(feature = "read")]
pub use image::Image;
pub use limits::Limits;
pub use metadata::{
    BlockBytes, BlockDimensions, ByteOrder, Cfa, DisplayChannels, DisplayFunction, Keyword,
    KeywordIter, KeywordOrigin, Keywords, Properties, Property, PropertyBlock, PropertyIter,
    PropertyScope, PropertyType, PropertyUnavailable, PropertyValue, Resolution, ResolutionUnit,
    ValueKind,
};
pub use normalize::{Normalizer, Sample, SampleRange, Scaling};
#[cfg(feature = "read")]
pub use options::{DecodeOptions, EqualLengthSubblocks};
#[cfg(feature = "read")]
pub use reader::{Chunk, Chunks, Reader};
pub use samples::{F64Iter, SampleFormat, SampleSlice, Samples};
#[cfg(feature = "read")]
pub use source::{Seekable, Sequential, Source};
#[cfg(feature = "write")]
pub use spec::{Document, FeedOrder, ImageSpec};
#[cfg(feature = "write")]
pub use write::{
    BlockLocation, Cause, Change, Checksum, Codec, Compression, Conformance, Conversion,
    ConvertContext, Effect, Finding, FitsLayout, FitsStringPadding, ImageReport, NoObserver,
    Residency, SampleConverter, SampleObserver, SampleRun, SinkKind, Subblocks, Subject, Supply,
    WriteOptions, WritePlan, WriteReport, Writer,
};
