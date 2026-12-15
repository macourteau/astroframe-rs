//! The XML spellings of XISF, from one source.
//!
//! The reader matches these spellings and the writer emits them, so both directions read the
//! constants and tables here and neither holds a spelling literal of its own. What stays with
//! each direction is what it does with a spelling: the reader's decline reasons and defaults
//! beside its match arms, the writer's layout beside its emitter.
//!
//! Two shapes, by what the spelling maps to:
//!
//! - **A table** of `(spelling, value)` entries, for an enumeration whose value is a type the
//!   whole crate shares ([`SAMPLE_FORMATS`], [`COLOR_SPACES`], [`PIXEL_STORAGES`],
//!   [`BYTE_ORDERS`]). A value with an alternate spelling has one entry per spelling, the
//!   primary first, and a later spelling the crate can read or write is one more entry. The
//!   reader looks a spelling up with [`parse`]; the writer looks the primary spelling of a
//!   value up with [`spelling`].
//! - **A constant** for a spelling whose value is a type each direction keeps for itself (the
//!   reader's codec enum and the writer's are different types), so the spelling is shared and
//!   the mapping stays beside the code that owns the type.
//!
//! A table can name a value one direction declines: `CIELab` is an entry of [`COLOR_SPACES`]
//! though the reader declines it, so supporting it is a change to the reader's arm and the
//! writer's plan and none to this file.

use crate::header::{ColorSpace, PixelStorage};
use crate::metadata::{ByteOrder, PropertyType};
use crate::samples::SampleFormat;

/// The value `text` spells in `table`, `None` for a spelling the table does not hold. Exact:
/// no case folding and no trimming.
pub(crate) fn parse<T: Copy>(table: &[(&str, T)], text: &str) -> Option<T> {
    table
        .iter()
        .find_map(|&(name, value)| (name == text).then_some(value))
}

/// The primary spelling of `value` in `table`: its first entry.
pub(crate) fn spelling<T: PartialEq>(
    table: &[(&'static str, T)],
    value: T,
) -> Option<&'static str> {
    table
        .iter()
        .find_map(|(name, held)| (*held == value).then_some(*name))
}

/// `sampleFormat` (§11.5.1 Table 11), the formats this crate reads and writes.
pub(crate) const SAMPLE_FORMATS: &[(&str, SampleFormat)] = &[
    ("UInt8", SampleFormat::U8),
    ("UInt16", SampleFormat::U16),
    ("UInt32", SampleFormat::U32),
    ("UInt64", SampleFormat::U64),
    ("Float32", SampleFormat::F32),
    ("Float64", SampleFormat::F64),
];

/// The `sampleFormat` spellings the specification defines and this crate has no value for: the
/// reader recognizes them to decline them by name, and the writer never emits them.
pub(crate) const COMPLEX_SAMPLE_FORMATS: &[&str] = &["Complex32", "Complex64"];

/// `colorSpace` (§11.5.2 Table 14).
pub(crate) const COLOR_SPACES: &[(&str, ColorSpace)] = &[
    ("Gray", ColorSpace::Gray),
    ("RGB", ColorSpace::Rgb),
    ("CIELab", ColorSpace::CieLab),
];

/// `pixelStorage` (§11.5.2 Table 13).
pub(crate) const PIXEL_STORAGES: &[(&str, PixelStorage)] = &[
    ("Planar", PixelStorage::Planar),
    ("Normal", PixelStorage::Normal),
];

/// `byteOrder` (§10.4), for a pixel block and a property block alike.
pub(crate) const BYTE_ORDERS: &[(&str, ByteOrder)] = &[
    (byte_order::LITTLE, ByteOrder::Little),
    (byte_order::BIG, ByteOrder::Big),
];

/// The two `byteOrder` spellings, for a writer that states one of them and no other.
pub(crate) mod byte_order {
    pub(crate) const LITTLE: &str = "little";
    pub(crate) const BIG: &str = "big";
}

/// Element names (§9, §11).
pub(crate) mod element {
    pub(crate) const ROOT: &str = "xisf";
    pub(crate) const METADATA: &str = "Metadata";
    pub(crate) const IMAGE: &str = "Image";
    pub(crate) const REFERENCE: &str = "Reference";
    pub(crate) const FITS_KEYWORD: &str = "FITSKeyword";
    pub(crate) const PROPERTY: &str = "Property";
    pub(crate) const COLOR_FILTER_ARRAY: &str = "ColorFilterArray";
    pub(crate) const RESOLUTION: &str = "Resolution";
    pub(crate) const DISPLAY_FUNCTION: &str = "DisplayFunction";
    pub(crate) const DATA: &str = "Data";
    /// Elements of an image the reader recognizes and does not read.
    pub(crate) const ICC_PROFILE: &str = "ICCProfile";
    pub(crate) const RGB_WORKING_SPACE: &str = "RGBWorkingSpace";
    pub(crate) const TABLE: &str = "Table";
    pub(crate) const STRUCTURE: &str = "Structure";
    pub(crate) const THUMBNAIL: &str = "Thumbnail";
}

/// The forms of a `location` attribute (§10.3).
pub(crate) mod location {
    pub(crate) const EMBEDDED: &str = "embedded";
    /// `inline:<encoding>`, the prefix with its colon.
    pub(crate) const INLINE: &str = "inline:";
    /// `attachment:<position>:<size>`, the prefix with its colon.
    pub(crate) const ATTACHMENT: &str = "attachment:";
    /// The reader's second spelling of an attachment, which the specification's own examples
    /// use. The writer never emits it.
    pub(crate) const ATTACHED: &str = "attached:";
    /// Forms §10.2 forbids in a monolithic unit; the reader names them to refuse them.
    pub(crate) const URL: &str = "url(";
    pub(crate) const PATH: &str = "path(";
}

/// The `encoding` of an embedded or inline block (§10.3): Base64 and Base16 text.
pub(crate) mod encoding {
    pub(crate) const BASE64: &str = "base64";
    pub(crate) const BASE16: &str = "hex";
}

/// The codec names of a `compression` attribute (§10.6), before any shuffling suffix.
pub(crate) mod codec {
    pub(crate) const ZLIB: &str = "zlib";
    pub(crate) const LZ4: &str = "lz4";
    /// The reader decompresses it; the writer never emits it.
    pub(crate) const LZ4_HC: &str = "lz4hc";
    pub(crate) const ZSTD: &str = "zstd";
    /// Appended to a codec name when the block was byte-shuffled first.
    pub(crate) const SHUFFLED: &str = "+sh";
}

/// The algorithm names of a `checksum` attribute (§10.5 Table 9). The first spelling of each
/// is the one Table 9 gives; the `ALIAS` spellings are read and never written.
pub(crate) mod checksum {
    pub(crate) const SHA1: &str = "sha-1";
    pub(crate) const SHA1_ALIAS: &str = "sha1";
    pub(crate) const SHA256: &str = "sha-256";
    pub(crate) const SHA256_ALIAS: &str = "sha256";
    pub(crate) const SHA512: &str = "sha-512";
    pub(crate) const SHA512_ALIAS: &str = "sha512";
    pub(crate) const SHA3_256: &str = "sha3-256";
    pub(crate) const SHA3_512: &str = "sha3-512";
}

// The vector and matrix item widths are an XISF table, so the method lives with the module
// both directions compile rather than in the always-built `metadata`.
impl PropertyType {
    /// The bytes one item of a vector or matrix type takes: the component width for a real type,
    /// 1 to 16, and twice that for a complex type, 8 to 32 (§8.4.4.2), the same for a matrix as
    /// for a vector. `None` for every other type, whose block has no length the type implies: a
    /// `String`'s is the block's, and a type this crate does not define is read by no table.
    pub(crate) fn item_size(&self) -> Option<u8> {
        use PropertyType as P;
        match self {
            P::I8Vector | P::UI8Vector | P::I8Matrix | P::UI8Matrix => Some(1),
            P::I16Vector | P::UI16Vector | P::I16Matrix | P::UI16Matrix => Some(2),
            P::I32Vector
            | P::UI32Vector
            | P::F32Vector
            | P::I32Matrix
            | P::UI32Matrix
            | P::F32Matrix => Some(4),
            P::I64Vector
            | P::UI64Vector
            | P::F64Vector
            | P::C32Vector
            | P::I64Matrix
            | P::UI64Matrix
            | P::F64Matrix
            | P::C32Matrix => Some(8),
            P::I128Vector
            | P::UI128Vector
            | P::F128Vector
            | P::C64Vector
            | P::I128Matrix
            | P::UI128Matrix
            | P::F128Matrix
            | P::C64Matrix => Some(16),
            P::C128Vector | P::C128Matrix => Some(32),
            P::Boolean
            | P::Int8
            | P::UInt8
            | P::Int16
            | P::UInt16
            | P::Int32
            | P::UInt32
            | P::Int64
            | P::UInt64
            | P::Int128
            | P::UInt128
            | P::Float32
            | P::Float64
            | P::Float128
            | P::Complex32
            | P::Complex64
            | P::Complex128
            | P::String
            | P::TimePoint
            | P::Other(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_spelling_round_trips_and_a_near_spelling_is_not_one() {
        for &(name, value) in SAMPLE_FORMATS {
            assert_eq!(parse(SAMPLE_FORMATS, name), Some(value));
            assert_eq!(spelling(SAMPLE_FORMATS, value), Some(name));
        }
        for near in ["uint8", "UInt8 ", " UInt8", "UInt24", "Complex32", ""] {
            assert_eq!(parse(SAMPLE_FORMATS, near), None, "{near:?}");
        }
        for near in ["gray", "rgb", "cielab", "Gray "] {
            assert_eq!(parse(COLOR_SPACES, near), None, "{near:?}");
        }
        assert_eq!(parse(BYTE_ORDERS, "Big"), None);
        assert_eq!(parse(PIXEL_STORAGES, "Chunky"), None);
    }

    #[test]
    fn the_first_entry_of_a_value_is_its_primary_spelling() {
        let aliased = [("primary", 1u8), ("alias", 1), ("other", 2)];
        assert_eq!(parse(&aliased, "alias"), Some(1));
        assert_eq!(spelling(&aliased, 1), Some("primary"));
        assert_eq!(spelling(&aliased, 3), None);
    }

    /// The public `as_str` of a type is what a build without `xisf` has, so the tables and the
    /// public spellings are held to each other here.
    #[test]
    fn the_tables_agree_with_the_public_spellings() {
        for &(name, space) in COLOR_SPACES {
            assert_eq!(space.as_str(), name);
        }
        for &(name, storage) in PIXEL_STORAGES {
            assert_eq!(storage.as_str(), name);
        }
        for &(name, order) in BYTE_ORDERS {
            assert_eq!(parse(BYTE_ORDERS, name), Some(order));
        }
        #[cfg(feature = "write")]
        {
            use crate::write::{Checksum, Codec};
            assert_eq!(Codec::Zlib.as_str(), codec::ZLIB);
            assert_eq!(Codec::Lz4.as_str(), codec::LZ4);
            assert_eq!(Codec::Zstd.as_str(), codec::ZSTD);
            assert_eq!(Checksum::Sha1.as_str(), checksum::SHA1);
            assert_eq!(Checksum::Sha256.as_str(), checksum::SHA256);
            assert_eq!(Checksum::Sha512.as_str(), checksum::SHA512);
            assert_eq!(Checksum::Sha3_256.as_str(), checksum::SHA3_256);
            assert_eq!(Checksum::Sha3_512.as_str(), checksum::SHA3_512);
        }
    }
}
