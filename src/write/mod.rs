//! The writing direction's options: [`WriteOptions`], one value per target and per batch, and
//! the enums its fields take.
//!
//! Whether something can be written is decided in `plan.rs` alone (station 2 of the write
//! validation order). This module holds the settings and does not judge them: a setter stores
//! what it is given, and the plan reports what it cannot carry out.

mod plan;

pub use plan::{
    Cause, Change, Effect, Finding, ImageReport, Residency, SinkKind, Subject, Supply, WritePlan,
    WriteReport,
};

use crate::header::Format;
use crate::limits::Limits;
use crate::metadata::ByteOrder;
use crate::spec::Document;

/// Everything a write is told that is not about one image: the target format, the on-disk shape
/// of the output, whether it must conform to its specification, and the reading side the plan
/// compares the output with.
///
/// One value names one target. [`WriteOptions::new`] takes the format and gives every other
/// setting its default, so a caller who states nothing gets one defined file, and the `with_`
/// setters change one setting each. The fields are public and flat: the settings of both
/// formats sit side by side, and a setting of the format this value does not name refuses the
/// plan unless it is at its default.
///
/// [`plan`](Self::plan) takes `&self`, so one value serves a batch, across threads.
///
/// ```
/// use astroframe::{Codec, Compression, Conformance, Document, Format, ImageSpec, SampleFormat,
///                  WriteOptions};
///
/// let options = WriteOptions::new(Format::Xisf)
///     .with_compression(Compression::new(Codec::Zlib).with_shuffle(true))
///     .with_conformance(Conformance::Lenient);
/// let document = Document::from(ImageSpec::new(64, 64, 1, SampleFormat::U16)?);
/// let plan = options.plan(&document);
/// if plan.is_refused() {
///     eprintln!("skipped:\n{}", plan.report());
/// }
/// # Ok::<(), astroframe::Error>(())
/// ```
#[derive(Clone, Debug)]
#[non_exhaustive]
#[must_use]
pub struct WriteOptions {
    /// The target format. Required by [`WriteOptions::new`].
    pub format: Format,
    /// Whether an item the target's specification does not allow is left out or written as
    /// stated. [`Conformance::Strict`] unless set. Read for both targets.
    pub conformance: Conformance,
    /// The reading side the plan compares the output with: output past these caps is reported.
    /// [`Limits::default()`] unless set. It bounds no writer input.
    pub limits: Limits,
    /// XISF: how pixel and property blocks are compressed. `None`, plain blocks, unless set.
    pub compression: Option<Compression>,
    /// XISF: the digest every stored block carries (§10.5). `None` unless set: there is no
    /// default algorithm.
    pub checksum: Option<Checksum>,
    /// XISF: the byte order of pixel blocks. [`ByteOrder::Little`] unless set. Property blocks
    /// keep the byte order of their own bytes.
    pub byte_order: ByteOrder,
    /// XISF: where pixel blocks, and property blocks above the inline threshold, are stored.
    /// [`BlockLocation::Attachment`] unless set.
    pub location: BlockLocation,
    /// XISF: the alignment of attached blocks, in bytes (§9.2). 0, contiguous, unless set.
    pub block_alignment: u16,
    /// XISF: the largest property block held inline in the header, in bytes before
    /// compression. 0, no property block inline, unless set.
    pub max_inline_block_bytes: u16,
    /// XISF: the text of `XISF:CreatorApplication` (§11.4.2). `None` unless set, which writes
    /// this crate's name and version. Any non-empty text of XML `Char`.
    pub creator_application: Option<String>,
    /// XISF: the text of `XISF:CreatorOS` (§11.4.2). `None` unless set, which writes no such
    /// property: the operating system is the caller's statement and is never detected.
    /// XISF Table 10 names four spellings, `FreeBSD`, `Linux`, `macOS` and `Windows`, and the
    /// alternate `OSX` for `macOS`.
    pub creator_os: Option<String>,
    /// XISF: the time `XISF:CreationTime` states (§11.4.2). `None` unless set, which has the
    /// writer read the clock once when it starts; a stated time makes two writes of one
    /// document identical. Any time in the years 0000 to 9999.
    pub creation_time: Option<std::time::SystemTime>,
    /// FITS: the HDU sequence. [`FitsLayout::Derived`] unless set.
    pub fits_layout: FitsLayout,
    /// FITS: how a short character string is padded on its card.
    /// [`FitsStringPadding::Eight`] unless set.
    pub fits_string_padding: FitsStringPadding,
    /// FITS: whether each HDU carries `CHECKSUM` and `DATASUM` cards (§4.4.2.7). `false` unless
    /// set.
    pub fits_checksum: bool,
}

impl WriteOptions {
    /// The options of a write to `format`, every other setting at its default.
    ///
    /// | Setting | Default |
    /// | --- | --- |
    /// | `conformance` | [`Conformance::Strict`] |
    /// | `limits` | [`Limits::default()`] |
    /// | `compression`, `checksum` | `None` |
    /// | `byte_order` | [`ByteOrder::Little`] |
    /// | `location` | [`BlockLocation::Attachment`] |
    /// | `block_alignment` | 0, contiguous |
    /// | `max_inline_block_bytes` | 0, no property block inline |
    /// | `creator_application`, `creator_os`, `creation_time` | `None` |
    /// | `fits_layout` | [`FitsLayout::Derived`] |
    /// | `fits_string_padding` | [`FitsStringPadding::Eight`] |
    /// | `fits_checksum` | `false` |
    pub fn new(format: Format) -> WriteOptions {
        WriteOptions {
            format,
            conformance: Conformance::default(),
            limits: Limits::default(),
            compression: None,
            checksum: None,
            byte_order: ByteOrder::default(),
            location: BlockLocation::default(),
            block_alignment: 0,
            max_inline_block_bytes: 0,
            creator_application: None,
            creator_os: None,
            creation_time: None,
            fits_layout: FitsLayout::default(),
            fits_string_padding: FitsStringPadding::default(),
            fits_checksum: false,
        }
    }

    /// [`WriteOptions::conformance`], chained.
    pub fn with_conformance(mut self, conformance: Conformance) -> WriteOptions {
        self.conformance = conformance;
        self
    }

    /// [`WriteOptions::limits`], chained.
    pub fn with_limits(mut self, limits: Limits) -> WriteOptions {
        self.limits = limits;
        self
    }

    /// [`WriteOptions::compression`], chained.
    pub fn with_compression(mut self, compression: Compression) -> WriteOptions {
        self.compression = Some(compression);
        self
    }

    /// [`WriteOptions::checksum`], chained.
    pub fn with_checksum(mut self, checksum: Checksum) -> WriteOptions {
        self.checksum = Some(checksum);
        self
    }

    /// [`WriteOptions::byte_order`], chained.
    pub fn with_byte_order(mut self, byte_order: ByteOrder) -> WriteOptions {
        self.byte_order = byte_order;
        self
    }

    /// [`WriteOptions::location`], chained.
    pub fn with_location(mut self, location: BlockLocation) -> WriteOptions {
        self.location = location;
        self
    }

    /// [`WriteOptions::block_alignment`], chained.
    pub fn with_block_alignment(mut self, bytes: u16) -> WriteOptions {
        self.block_alignment = bytes;
        self
    }

    /// [`WriteOptions::max_inline_block_bytes`], chained.
    pub fn with_max_inline_block_bytes(mut self, bytes: u16) -> WriteOptions {
        self.max_inline_block_bytes = bytes;
        self
    }

    /// [`WriteOptions::creator_application`], chained.
    pub fn with_creator_application(mut self, text: impl Into<String>) -> WriteOptions {
        self.creator_application = Some(text.into());
        self
    }

    /// [`WriteOptions::creator_os`], chained. XISF Table 10 names four spellings, `FreeBSD`,
    /// `Linux`, `macOS` and `Windows`, and the alternate `OSX` for `macOS`.
    pub fn with_creator_os(mut self, text: impl Into<String>) -> WriteOptions {
        self.creator_os = Some(text.into());
        self
    }

    /// [`WriteOptions::creation_time`], chained.
    pub fn with_creation_time(mut self, time: std::time::SystemTime) -> WriteOptions {
        self.creation_time = Some(time);
        self
    }

    /// [`WriteOptions::fits_layout`], chained.
    pub fn with_fits_layout(mut self, layout: FitsLayout) -> WriteOptions {
        self.fits_layout = layout;
        self
    }

    /// [`WriteOptions::fits_string_padding`], chained.
    pub fn with_fits_string_padding(mut self, padding: FitsStringPadding) -> WriteOptions {
        self.fits_string_padding = padding;
        self
    }

    /// [`WriteOptions::fits_checksum`], chained.
    pub fn with_fits_checksum(mut self, emit: bool) -> WriteOptions {
        self.fits_checksum = emit;
        self
    }

    /// What writing `document` under these options will do, decided before anything is
    /// written: whether the write can happen, what a reread will report differently, and what
    /// the writer will hold.
    ///
    /// The plan reads no sample, no clock and no sink, and it never fails: a document these
    /// options cannot write is a refused plan, whose report says why. Its cost is linear in the
    /// metadata and independent of the image size. The plan keeps its own copy of the
    /// document, so editing `document` or these options afterwards changes nothing in it; a
    /// caller who changes its mind plans again.
    pub fn plan(&self, document: &Document) -> WritePlan {
        plan::plan(self, document)
    }
}

/// Whether an item the target's specification does not allow is left out or written as stated.
///
/// One setting decides for the whole write, on either target. It governs what a caller's
/// metadata may say, and never the structure the writer owns: every setting of
/// [`WriteOptions`] is a shape its specification permits under both values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Conformance {
    /// The output conforms to FITS Standard 4.0 or XISF 1.0. An item the specification does not
    /// allow is left out and reported, or refuses the plan when it is an image attribute. The
    /// default.
    #[default]
    Strict,
    /// An item the specification does not allow is written as stated when this crate's reader
    /// reads it back as stated, and reported as written outside the specification. An item the
    /// reader would not read back is treated as under `Strict`.
    Lenient,
}

/// How XISF blocks are compressed (§10.6): the codec, whether the bytes are shuffled first, the
/// codec's level, and how a block is split into subblocks.
///
/// Compression without shuffling buys encoder time and little else on float data: unshuffled
/// `Float32` is close to incompressible for every encoder measured. Shuffled compression is the
/// form that shrinks camera frames.
///
/// ```
/// use astroframe::{Codec, Compression, Subblocks};
///
/// let compression = Compression::new(Codec::Lz4)
///     .with_shuffle(true)
///     .with_subblocks(Subblocks::Bytes(1 << 20));
/// assert_eq!(compression.level, None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Compression {
    /// The codec.
    pub codec: Codec,
    /// Whether the block is byte-shuffled at the sample width before it is compressed
    /// (§10.6.3). `false` unless set. One-byte samples are never shuffled.
    pub shuffle: bool,
    /// The codec's own level number: 1 to 9 for [`Codec::Zlib`], 1 to 19 for [`Codec::Zstd`],
    /// none for [`Codec::Lz4`]. `None`, the codec's default, unless set.
    pub level: Option<i32>,
    /// How a block is split into subblocks. [`Subblocks::Auto`] unless set.
    pub subblocks: Subblocks,
}

impl Compression {
    /// Compression with `codec`, unshuffled, at the codec's default level, split by
    /// [`Subblocks::Auto`].
    pub fn new(codec: Codec) -> Compression {
        Compression {
            codec,
            shuffle: false,
            level: None,
            subblocks: Subblocks::Auto,
        }
    }

    /// [`Compression::shuffle`], chained.
    #[must_use]
    pub fn with_shuffle(mut self, shuffle: bool) -> Compression {
        self.shuffle = shuffle;
        self
    }

    /// [`Compression::level`], chained: the codec's own number. A level outside the codec's
    /// range, or any level with [`Codec::Lz4`], refuses the plan.
    ///
    /// The default level of both zlib and zstd is 1, on measurement: on shuffled data the
    /// spread across levels is at most 1.6 percent of stored size, for 10 to 400 times the
    /// encoder time, and zlib level 1 stores less than levels 6 and 9. The top level stores 10
    /// to 13 percent less than level 1 on unshuffled 16-bit data, which is where a higher level
    /// pays.
    #[must_use]
    pub fn with_level(mut self, level: i32) -> Compression {
        self.level = Some(level);
        self
    }

    /// [`Compression::subblocks`], chained.
    #[must_use]
    pub fn with_subblocks(mut self, subblocks: Subblocks) -> Compression {
        self.subblocks = subblocks;
        self
    }
}

/// An XISF compression codec the writer can produce (§10.6).
///
/// Every variant exists in every build. A codec this build cannot write refuses the plan with
/// [`Cause::Build`]: `Zstd` does, since this crate has no zstd encoder. `lz4hc` is read and
/// never written, so it has no variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Codec {
    /// zlib (§10.6.4).
    Zlib,
    /// LZ4, the block format (§10.6.6).
    Lz4,
    /// Zstandard (§10.6.10).
    Zstd,
}

impl Codec {
    /// The codec's name in an XISF `compression` attribute, without the `+sh` suffix that marks
    /// shuffling.
    ///
    /// ```
    /// assert_eq!(astroframe::Codec::Zlib.as_str(), "zlib");
    /// ```
    pub fn as_str(&self) -> &'static str {
        match self {
            Codec::Zlib => "zlib",
            Codec::Lz4 => "lz4",
            Codec::Zstd => "zstd",
        }
    }
}

/// An XISF block digest algorithm (§10.5, Table 9).
///
/// Every variant exists in every build. A request in a build without the `checksum` feature
/// refuses the plan with [`Cause::Build`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Checksum {
    /// SHA-1.
    Sha1,
    /// SHA-256.
    Sha256,
    /// SHA-512.
    Sha512,
    /// SHA3-256.
    Sha3_256,
    /// SHA3-512.
    Sha3_512,
}

impl Checksum {
    /// The algorithm's primary name in Table 9, as an XISF `checksum` attribute writes it.
    ///
    /// ```
    /// assert_eq!(astroframe::Checksum::Sha3_256.as_str(), "sha3-256");
    /// ```
    pub fn as_str(&self) -> &'static str {
        match self {
            Checksum::Sha1 => "sha-1",
            Checksum::Sha256 => "sha-256",
            Checksum::Sha512 => "sha-512",
            Checksum::Sha3_256 => "sha3-256",
            Checksum::Sha3_512 => "sha3-512",
        }
    }
}

/// Where XISF blocks are stored (§10.3).
///
/// No `as_str`: both embedded variants are written `location="embedded"`, and differ in the
/// encoding of the `Data` element.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum BlockLocation {
    /// After the header, at a stated position. The default.
    #[default]
    Attachment,
    /// In the header, as Base64 text.
    EmbeddedBase64,
    /// In the header, as Base16 text, for a consumer whose decoder implements that encoding
    /// alone.
    EmbeddedBase16,
}

/// How a compressed XISF block is split into subblocks (§10.6).
///
/// No subblock is larger than 2^30 bytes.
///
/// - `Auto` compresses a shuffled block whole, for the reach of decoders written before
///   Revision 2, and splits an unshuffled one at 4 MiB, at 8 MiB once the block is past
///   16 GiB. Its reach has three limits: an unshuffled block can hold a subblock stored
///   uncompressed, which only a Revision 2 decoder reads; a shuffled block in which nothing
///   shrank is itself such a subblock; and a shuffled block past 2^30 bytes is cut.
/// - `Whole` compresses every block in one encoder call, cut at 2^30 bytes.
/// - `Bytes(n)` cuts every `n` bytes, the last subblock shorter, for `n` from 1 to 2^30. It
///   bounds what the writer holds, and `n` need not be a multiple of the sample width.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Subblocks {
    /// A shuffled block whole, an unshuffled one split at 4 MiB. The default.
    #[default]
    Auto,
    /// One subblock per block, up to 2^30 bytes.
    Whole,
    /// Subblocks of this many bytes, from 1 to 2^30.
    Bytes(u32),
}

/// The HDU sequence of a FITS file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum FitsLayout {
    /// Derived from the document. The default.
    #[default]
    Derived,
    /// The first image in the primary HDU, for software that reads only the primary.
    PrimaryImage,
    /// A data-less primary HDU followed by one image extension per image, even for one image.
    Extensions,
}

/// How a FITS character string shorter than eight characters is padded on its card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum FitsStringPadding {
    /// Padded to eight characters inside the quotes, as editions of the standard before 4.0
    /// required. The default.
    #[default]
    Eight,
    /// Written at its own length.
    Natural,
}

/// The shape of the options, graded from outside the crate. Each block fails to compile for the
/// one reason it names.
///
/// `WriteOptions` has no equality: a converter attached to it is code, and code has none.
///
/// ```compile_fail
/// fn f(a: &astroframe::WriteOptions, b: &astroframe::WriteOptions) -> bool { a == b }
/// ```
///
/// `WriteOptions` is `#[non_exhaustive]`: a caller starts from `WriteOptions::new`.
///
/// ```compile_fail
/// use astroframe::{BlockLocation, ByteOrder, Conformance, FitsLayout, FitsStringPadding};
/// let _ = astroframe::WriteOptions {
///     format: astroframe::Format::Fits,
///     conformance: Conformance::Strict,
///     limits: astroframe::Limits::default(),
///     compression: None,
///     checksum: None,
///     byte_order: ByteOrder::Little,
///     location: BlockLocation::Attachment,
///     block_alignment: 0,
///     max_inline_block_bytes: 0,
///     creator_application: None,
///     creator_os: None,
///     creation_time: None,
///     fits_layout: FitsLayout::Derived,
///     fits_string_padding: FitsStringPadding::Eight,
///     fits_checksum: false,
/// };
/// ```
///
/// ```compile_fail
/// let _ = astroframe::Compression {
///     codec: astroframe::Codec::Zlib,
///     shuffle: false,
///     level: None,
///     subblocks: astroframe::Subblocks::Auto,
/// };
/// ```
///
/// A setter's result unused is a missing assignment.
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// fn f(o: astroframe::WriteOptions) { o.with_fits_checksum(true); }
/// ```
///
/// `WriteOptions` is not generic over its target, and holds no per-format sub-struct.
///
/// ```compile_fail
/// fn f(_: astroframe::WriteOptions<astroframe::Format>) {}
/// ```
///
/// ```compile_fail
/// fn f(o: &astroframe::WriteOptions) { let _ = &o.xisf; }
/// ```
///
/// `lz4hc` is read and never written.
///
/// ```compile_fail
/// let _ = astroframe::Codec::Lz4Hc;
/// ```
///
/// There is no strictness policy among the options: `require_lossless` is on the plan.
///
/// ```compile_fail
/// fn f(o: &astroframe::WriteOptions) { let _ = &o.metadata_loss; }
/// ```
///
/// The enums are `#[non_exhaustive]`: a match naming every variant still needs a wildcard arm.
///
/// ```compile_fail
/// fn f(c: astroframe::Conformance) -> u8 {
///     match c { astroframe::Conformance::Strict | astroframe::Conformance::Lenient => 0 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(c: astroframe::Codec) -> u8 {
///     use astroframe::Codec::*;
///     match c { Zlib | Lz4 | Zstd => 0 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(c: astroframe::Checksum) -> u8 {
///     use astroframe::Checksum::*;
///     match c { Sha1 | Sha256 | Sha512 | Sha3_256 | Sha3_512 => 0 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(c: astroframe::BlockLocation) -> u8 {
///     use astroframe::BlockLocation::*;
///     match c { Attachment | EmbeddedBase64 | EmbeddedBase16 => 0 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(c: astroframe::Subblocks) -> u8 {
///     use astroframe::Subblocks::*;
///     match c { Auto | Whole | Bytes(_) => 0 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(c: astroframe::FitsLayout) -> u8 {
///     use astroframe::FitsLayout::*;
///     match c { Derived | PrimaryImage | Extensions => 0 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(c: astroframe::FitsStringPadding) -> u8 {
///     use astroframe::FitsStringPadding::*;
///     match c { Eight | Natural => 0 }
/// }
/// ```
///
/// `BlockLocation` has no `as_str`: both embedded variants are written `embedded`.
///
/// ```compile_fail
/// let _ = astroframe::BlockLocation::EmbeddedBase64.as_str();
/// ```
#[cfg(doctest)]
struct OptionsShape;
