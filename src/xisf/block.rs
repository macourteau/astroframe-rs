//! XISF data blocks: where they live, how they are compressed, and how they are verified.
//!
//! The pipeline order is fixed and nothing may be reordered to save a pass:
//!
//! > read the stored block → **verify** → decompress → unshuffle → de-interleave → normalize
//!
//! §10.6.2 is explicit that decompressing a block that failed verification is exploitable.

use crate::error::{Error, Result};
use crate::limits::Limits;
use crate::options::EqualLengthSubblocks;
use crate::xisf::scalars::{parse_u64, split_fields, trim};
use crate::xisf::wire;

/// How an embedded or inline block's bytes are spelled as text (§10.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    /// `base64`.
    Base64,
    /// `hex` — Base16, lowercase digits only.
    Hex,
}

/// Where a block's bytes live (§10.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Location {
    /// `inline:<encoding>` — the bytes are this element's character data.
    Inline(Encoding),
    /// `embedded` — the bytes are a child `<Data>` element's character data.
    Embedded,
    /// `attachment:<position>:<size>`, and the `attached:` spelling the specification's own
    /// examples use.
    Attachment {
        /// Absolute byte offset in the monolithic file.
        position: u64,
        /// Stored length in bytes — compressed length when the block is compressed.
        size: u64,
    },
    /// `url(…)` or `path(…)`. §10.2 forbids external blocks in a monolithic unit outright, so
    /// this is `Malformed` rather than `Unsupported` wherever pixels depend on it.
    External(String),
}

/// Parse a `location` attribute.
///
/// **Both `attachment:` and `attached:` are accepted.** `attachment:` is the only spelling
/// §10.3 defines, and the only one the specification's examples show. `attached:` is read
/// because files written against earlier examples that carried it exist and are otherwise
/// valid. The spellings cannot be confused with each other or with any other location form.
pub(crate) fn parse_location(text: &str) -> Result<Location> {
    let text = trim(text);
    if text == wire::location::EMBEDDED {
        return Ok(Location::Embedded);
    }
    if let Some(encoding) = text.strip_prefix(wire::location::INLINE) {
        return Ok(Location::Inline(parse_encoding(encoding)?));
    }
    if text.starts_with(wire::location::URL) || text.starts_with(wire::location::PATH) {
        return Ok(Location::External(text.to_owned()));
    }
    let rest = text
        .strip_prefix(wire::location::ATTACHMENT)
        .or_else(|| text.strip_prefix(wire::location::ATTACHED));
    if let Some(rest) = rest {
        let fields = split_fields(rest);
        if fields.len() != 2 {
            return Err(Error::malformed(format!(
                "location {text:?}: an attachment is spelled attachment:<position>:<size>"
            )));
        }
        let position = parse_u64(fields[0]).ok_or_else(|| {
            Error::malformed(format!(
                "location {text:?}: block position {:?} is not a non-negative integer",
                fields[0]
            ))
        })?;
        let size = parse_u64(fields[1]).ok_or_else(|| {
            Error::malformed(format!(
                "location {text:?}: block size {:?} is not a non-negative integer",
                fields[1]
            ))
        })?;
        return Ok(Location::Attachment { position, size });
    }
    Err(Error::malformed(format!(
        "location {text:?} is not one of the forms §10.3 defines"
    )))
}

/// Parse an `encoding` attribute value.
///
/// The specification is not silent on digit case, so there is nothing to guess at: an
/// uppercase Base16 spelling is rejected rather than accepted leniently.
pub(crate) fn parse_encoding(text: &str) -> Result<Encoding> {
    match trim(text) {
        wire::encoding::BASE64 => Ok(Encoding::Base64),
        wire::encoding::BASE16 => Ok(Encoding::Hex),
        other => Err(Error::malformed(format!(
            "encoding {other:?}: §10.3 defines base64 and hex"
        ))),
    }
}

/// A compression codec (§10.6.4–§10.6.11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Codec {
    /// zlib-wrapped, not raw deflate. A framed stream, so it decompresses incrementally.
    Zlib,
    /// A bare LZ4 block with no frame header, so it decompresses only as a whole.
    Lz4,
    /// LZ4 high-compression — the same bare block shape.
    Lz4Hc,
    /// Framed, and the only one of the three with a real magic number.
    ///
    /// §10.6.10/§10.6.11 give the attribute syntax as `zstd:<size>` and
    /// `zstd+sh:<size>:<item-size>`, and §7.2 makes support for both an ability every baseline
    /// decoder has. §10.6 recommends this codec over the others.
    Zstd,
}

/// A parsed `compression` attribute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Compression {
    /// Which codec.
    pub(crate) codec: Codec,
    /// Whether the `+sh` byte-shuffling variant was applied before compression.
    pub(crate) shuffled: bool,
    /// The declared uncompressed length — a **cross-check** against the geometry-implied
    /// size, never an allocation size.
    pub(crate) uncompressed_size: u64,
    /// The mandatory third field of a `+sh` codec.
    pub(crate) item_size: Option<u64>,
}

/// Parse a `compression` attribute.
///
/// `item-size` comes from the attribute's mandatory third field and is **never derived from
/// `sampleFormat`**: §10.6 defines it only as "the length in bytes of a data item" and never
/// ties it to the sample width, so a `+sh` codec missing it is `Malformed` rather than a case
/// for inference.
pub(crate) fn parse_compression(text: &str) -> Result<Compression> {
    let text = trim(text);
    let fields = split_fields(text);
    let name = fields.first().copied().unwrap_or("");
    let (codec_name, shuffled) = match name.strip_suffix(wire::codec::SHUFFLED) {
        Some(base) => (base, true),
        None => (name, false),
    };
    let codec = match codec_name {
        wire::codec::ZLIB => Codec::Zlib,
        wire::codec::LZ4 => Codec::Lz4,
        wire::codec::LZ4_HC => Codec::Lz4Hc,
        wire::codec::ZSTD => Codec::Zstd,
        other => {
            return Err(Error::unsupported(format!(
                "compression codec {other:?}: this version reads zlib, lz4, lz4hc and zstd, \
                 each with its +sh variant"
            )));
        }
    };

    let want = if shuffled { 3 } else { 2 };
    if fields.len() != want {
        return Err(Error::malformed(format!(
            "compression {text:?}: {codec_name} takes {} fields",
            want - 1
        )));
    }
    let uncompressed_size = parse_u64(fields[1]).ok_or_else(|| {
        Error::malformed(format!(
            "compression {text:?}: uncompressed size {:?} is not a non-negative integer",
            fields[1]
        ))
    })?;

    let item_size = if shuffled {
        let n = parse_u64(fields[2]).ok_or_else(|| {
            Error::malformed(format!(
                "compression {text:?}: item size {:?} is not a non-negative integer",
                fields[2]
            ))
        })?;
        if n == 0 {
            return Err(Error::malformed(format!(
                "compression {text:?}: an item size of zero describes no transform"
            )));
        }
        Some(n)
    } else {
        None
    };

    Ok(Compression {
        codec,
        shuffled,
        uncompressed_size,
        item_size,
    })
}

/// One entry of a `subblocks` list: `(compressed, uncompressed)` lengths in bytes.
pub(crate) type Subblock = (u64, u64);

/// How one subblock is read — the per-pair decision of §10.6.1, made here and only here.
///
/// Both subblock walks act on it: `codec::decompress`, which materializes a block, and
/// `Stream::open`, which streams one. A block's route is the header's choice for reasons of
/// its own — a checksum, a shuffle, an embedded location — so a rule each walk restated could
/// make the same block decode differently by route, which is the drift this keeps out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PairKind {
    /// An uncompressed subblock (`c == u`): its stored bytes are its data, copied unmodified.
    Raw,
    /// Every other subblock, `c > u` included: decompressed to exactly `u` bytes, and the
    /// codec must end there.
    Compressed,
    /// `c == u` under [`EqualLengthSubblocks::TryDecompress`]: decompressed if the codec takes
    /// it and ends at exactly `u` bytes, copied otherwise. The attempt needs the subblock
    /// resident.
    Probe,
}

/// Classify one `(compressed, uncompressed)` pair.
///
/// An empty pair is raw under either reading: there is nothing to attempt, and building a
/// codec state to learn that zero bytes are zero bytes is work a subblock list of 4096 empty
/// pairs would multiply.
pub(crate) fn classify(
    (compressed, uncompressed): Subblock,
    reading: EqualLengthSubblocks,
) -> PairKind {
    if compressed != uncompressed {
        return PairKind::Compressed;
    }
    match reading {
        _ if compressed == 0 => PairKind::Raw,
        EqualLengthSubblocks::Uncompressed => PairKind::Raw,
        EqualLengthSubblocks::TryDecompress => PairKind::Probe,
    }
}

/// Whether a block's codec has to hold a whole subblock resident to produce any of it.
///
/// This is the one predicate both `granularity()` and the decoder's `is_streamable` read, so
/// the floor a header reports and the path its pixels take cannot disagree. A bare LZ4 block
/// has no framing and decompresses only as a whole; zlib and zstd are framed streams that
/// decompress incrementally, unless a pair is a [`PairKind::Probe`], whose attempt needs it
/// resident.
///
/// `stored` is the block's stored length, which an unsplit block's one pair is made of
/// (§10.6.1); it is `None` only where the header phase does not know it, and such a block is
/// never streamed.
pub(crate) fn holds_whole_subblocks(
    codec: Codec,
    subblocks: Option<&[Subblock]>,
    stored: Option<u64>,
    implied: u64,
    reading: EqualLengthSubblocks,
) -> bool {
    if matches!(codec, Codec::Lz4 | Codec::Lz4Hc) {
        return true;
    }
    let probe = |pair: Subblock| classify(pair, reading) == PairKind::Probe;
    match subblocks {
        Some(list) => list.iter().copied().any(probe),
        None => stored.is_some_and(|stored| probe((stored, implied))),
    }
}

/// Parse a `subblocks` attribute — `c_1,u_1:c_2,u_2:…:c_N,u_N`.
///
/// §10.6 requires no validation of this list and explicitly sets **no** upper limit on the
/// number of subblocks, so three checks are added here. Without them the attribute is a cheap
/// amplification vector the element-count cap does not cover, the whole list being one
/// attribute string rather than elements. The count is capped here; the two sum checks are in
/// [`check_subblock_sums`], and all three run before any allocation.
pub(crate) fn parse_subblocks(text: &str, limits: &Limits) -> Result<Vec<Subblock>> {
    let text = trim(text);
    // Sized from the separator count rather than grown by doubling. This is not an allocation
    // from a *declared* size — the figure comes from bytes the source actually produced, and
    // it is clamped to the cap that bounds the list anyway — so invariant I4 is untouched,
    // while the doubling it removes is real: parsing 4096 pairs cost about 64 KB of
    // reallocation copies, charged against a header far smaller than the buffer.
    let expected =
        (text.bytes().filter(|b| *b == b':').count() + 1).min(limits.subblock_count as usize);
    let mut out = Vec::with_capacity(expected);
    for pair in text.split(':') {
        if out.len() as u64 >= u64::from(limits.subblock_count) {
            return Err(Error::limit(format!(
                "subblock count: the list declares more than the {} subblocks the cap allows",
                limits.subblock_count
            )));
        }
        let (c, u) = trim(pair).split_once(',').ok_or_else(|| {
            Error::malformed(format!(
                "subblocks {text:?}: {pair:?} is not a compressed,uncompressed pair"
            ))
        })?;
        let c = parse_u64(trim(c)).ok_or_else(|| {
            Error::malformed(format!("subblocks {text:?}: {c:?} is not a length"))
        })?;
        let u = parse_u64(trim(u)).ok_or_else(|| {
            Error::malformed(format!("subblocks {text:?}: {u:?} is not a length"))
        })?;
        out.push((c, u));
    }
    if out.is_empty() {
        return Err(Error::malformed("subblocks: the list is empty"));
    }
    Ok(out)
}

/// The two sum checks, run before any allocation.
pub(crate) fn check_subblock_sums(
    subblocks: &[Subblock],
    stored_size: u64,
    geometry_implied: u64,
) -> Result<()> {
    let mut compressed: u64 = 0;
    let mut uncompressed: u64 = 0;
    for (c, u) in subblocks {
        compressed = compressed
            .checked_add(*c)
            .ok_or_else(|| Error::malformed("subblocks: the compressed lengths overflow u64"))?;
        uncompressed = uncompressed
            .checked_add(*u)
            .ok_or_else(|| Error::malformed("subblocks: the uncompressed lengths overflow u64"))?;
    }
    if compressed != stored_size {
        return Err(Error::malformed(format!(
            "subblocks: the declared compressed lengths sum to {compressed}, but the stored \
             block is {stored_size} bytes"
        )));
    }
    if uncompressed != geometry_implied {
        return Err(Error::malformed(format!(
            "subblocks: the declared uncompressed lengths sum to {uncompressed}, but the \
             geometry implies {geometry_implied} bytes"
        )));
    }
    Ok(())
}

/// A cryptographic hashing algorithm (§10.5 Table 9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Algorithm {
    /// `sha-1`, also `sha1`.
    Sha1,
    /// `sha-256`, also `sha256`.
    Sha256,
    /// `sha-512`, also `sha512`.
    Sha512,
    /// `sha3-256`.
    Sha3_256,
    /// `sha3-512`.
    Sha3_512,
}

/// A parsed `checksum` attribute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Checksum {
    /// Which algorithm.
    pub(crate) algorithm: Algorithm,
    /// The declared digest, decoded from its lowercase Base16 spelling.
    pub(crate) digest: Vec<u8>,
}

/// Parse a `checksum` attribute — `algorithm:digest`.
///
/// All five algorithms are supported. §10.5 requires SHA-1, SHA-256 and SHA-512 of every
/// decoder — the "claiming support" qualifier applies to encoders — so a sha1-only build would
/// not be one. The two SHA-3 algorithms are optional and are here for the same reason the
/// other three are mandatory: a feature matrix where a file's decodability depends on which
/// digest its writer chose is worth more than one hash crate.
pub(crate) fn parse_checksum(text: &str) -> Result<Checksum> {
    let text = trim(text);
    let (name, digest) = text.split_once(':').ok_or_else(|| {
        Error::malformed(format!(
            "checksum {text:?}: §10.5 spells it algorithm:digest"
        ))
    })?;
    let algorithm = match trim(name) {
        wire::checksum::SHA1 | wire::checksum::SHA1_ALIAS => Algorithm::Sha1,
        wire::checksum::SHA256 | wire::checksum::SHA256_ALIAS => Algorithm::Sha256,
        wire::checksum::SHA512 | wire::checksum::SHA512_ALIAS => Algorithm::Sha512,
        wire::checksum::SHA3_256 => Algorithm::Sha3_256,
        wire::checksum::SHA3_512 => Algorithm::Sha3_512,
        other => {
            return Err(Error::unsupported(format!(
                "checksum algorithm {other:?}: §10.5 Table 9 defines sha-1, sha-256, sha-512, \
                 sha3-256 and sha3-512"
            )));
        }
    };
    // §10.5: digests are Base16 with the lowercase hexadecimal digits.
    let digest = decode_hex(trim(digest))
        .map_err(|_| Error::malformed(format!("checksum {text:?}: the digest is not Base16")))?;
    Ok(Checksum { algorithm, digest })
}

/// Decode lowercase Base16, ignoring XML white space.
///
/// §10.3 says white space "is irrelevant and *must* be ignored" for both text encodings, and
/// the specification's own embedded example is line-wrapped. Skipping happens **here**, at the
/// decode site, and never at the XML reader: §11.1.6 says the opposite for a `String`
/// property's character data, whose white space "a compliant decoder must preserve", and both
/// surfaces are read by the same parser.
///
/// The digits are read from `text` as it stands, white space skipped as they go, into one
/// buffer allocated at [`hex_len`]: no copy of the text with its white space removed is made,
/// which for Base16 would be twice the size of the bytes it spells.
pub(crate) fn decode_hex(text: &str) -> std::result::Result<Vec<u8>, ()> {
    let len = hex_len(text).ok_or(())?;
    let mut out = Vec::with_capacity(len);
    let mut high = None;
    for b in text
        .bytes()
        .filter(|b| !crate::xisf::scalars::is_xml_space(*b))
    {
        let digit = hex_digit(b)?;
        match high.take() {
            None => high = Some(digit),
            Some(hi) => out.push(hi << 4 | digit),
        }
    }
    Ok(out)
}

/// The length Base16 `text` decodes to, from its count of characters that are not white
/// space, or `None` when that count is odd and so spells no whole number of bytes.
///
/// Counted without decoding and without allocating, so a size can be judged against a cap
/// before anything is sized from it. A digit outside the alphabet is not looked for here; the
/// decode finds it.
pub(crate) fn hex_len(text: &str) -> Option<usize> {
    let digits = text
        .bytes()
        .filter(|b| !crate::xisf::scalars::is_xml_space(*b))
        .count();
    digits.is_multiple_of(2).then_some(digits / 2)
}

fn hex_digit(b: u8) -> std::result::Result<u8, ()> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        // Lowercase only: §10.5 and §10.3 both spell Base16 with the lowercase digits, and
        // the specification is not silent on case, so there is nothing to guess at.
        b'a'..=b'f' => Ok(b - b'a' + 10),
        _ => Err(()),
    }
}

/// One byte of the **unshuffled** block, read without materializing an unshuffled copy.
///
/// The §10.6.3 transform stores the `item_size` subsets of equally significant bytes as
/// compact subsequences in ascending order, so byte `j` of item `i` sits at `j·N + i` for
/// `N = size / item_size` items. Reconstructing one sample therefore needs bytes spread
/// across the entire block and no prefix yields any complete sample — which is why shuffling
/// forces `WholeImage` granularity, ignoring any subblock split.
///
/// A **trailing partial item** is copied through unshuffled, which §10.6.3 states outright:
/// bytes at the end of a block that do not form a complete item "are not shuffled and shall be
/// stored unaltered after the shuffled bytes". The planes are defined over "subsets of
/// equally significant bytes", which exist only for complete items, so a partial
/// item belongs to no plane. That case is reachable on a conforming file precisely because
/// `item-size` is not tied to the sample width: a three-sample `UInt16` block with a legal
/// `item-size="4"` is six bytes with two left over.
///
/// Fusing the reverse transform into the per-sample read is a decision rather than an
/// optimization detail: it is what keeps `Block` granularity's peak at one block rather than
/// two.
#[inline]
pub(crate) fn unshuffled_byte(shuffled: &[u8], item_size: usize, offset: usize) -> u8 {
    if item_size <= 1 {
        // `item-size == 1` is a valid no-op: with one byte per item there is one plane, and
        // the transform is the identity.
        return shuffled[offset];
    }
    let items = shuffled.len() / item_size;
    let shuffled_span = items * item_size;
    let index = if offset < shuffled_span {
        let i = offset / item_size;
        let j = offset % item_size;
        j * items + i
    } else {
        offset
    };
    // Indexed rather than `get(..).unwrap_or(0)`. Every `offset` reaching here has been
    // bounded by `validate_row_range`, and `index` is a permutation of a bounded `offset`:
    // below `shuffled_span` it is `j * items + i` with `i < items` and `j < item_size`, so it
    // is below `items * item_size`. A fabricated zero pixel would be the silent repair this
    // crate refuses everywhere else in the pixel path.
    shuffled[index]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location_accepts_both_attachment_spellings() {
        assert_eq!(
            parse_location("attachment:134217728:67108864").unwrap(),
            Location::Attachment {
                position: 134_217_728,
                size: 67_108_864
            }
        );
        // Four of the specification's own examples write `attached:`.
        assert_eq!(
            parse_location("attached:0:24").unwrap(),
            Location::Attachment {
                position: 0,
                size: 24
            }
        );
        assert_eq!(parse_location("embedded").unwrap(), Location::Embedded);
        assert_eq!(
            parse_location("inline:base64").unwrap(),
            Location::Inline(Encoding::Base64)
        );
        assert_eq!(
            parse_location("inline:hex").unwrap(),
            Location::Inline(Encoding::Hex)
        );
        assert!(matches!(
            parse_location("url(http://example.invalid/b)").unwrap(),
            Location::External(_)
        ));
        assert!(parse_location("attachment:0").is_err());
        assert!(parse_location("attachment:-1:8").is_err());
        assert!(parse_location("nowhere").is_err());
        // An uppercase Base16 spelling is rejected rather than accepted leniently.
        assert!(parse_location("inline:HEX").is_err());
    }

    #[test]
    fn compression_item_size_is_mandatory_for_sh_and_never_inferred() {
        let c = parse_compression("zlib:1024").unwrap();
        assert_eq!(c.codec, Codec::Zlib);
        assert!(!c.shuffled);
        assert_eq!(c.uncompressed_size, 1024);
        assert_eq!(c.item_size, None);

        let c = parse_compression("lz4+sh:1024:2").unwrap();
        assert_eq!(c.codec, Codec::Lz4);
        assert!(c.shuffled);
        assert_eq!(c.item_size, Some(2));

        // The §10.6.10/§10.6.11 zstd syntax.
        assert_eq!(parse_compression("zstd:64").unwrap().codec, Codec::Zstd);
        assert_eq!(
            parse_compression("zstd+sh:64:4").unwrap().item_size,
            Some(4)
        );

        // A `+sh` codec missing its third field is Malformed, not a case for inference.
        assert!(parse_compression("lz4+sh:1024").is_err());
        // Zero describes no transform.
        assert!(parse_compression("lz4+sh:1024:0").is_err());
        // An unknown codec is a declined feature rather than a broken file.
        assert!(matches!(
            parse_compression("brotli:16"),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn subblock_sums_are_checked_against_the_stored_and_implied_sizes() {
        let s = parse_subblocks("10,20:30,40", &Limits::default()).unwrap();
        assert_eq!(s, vec![(10, 20), (30, 40)]);
        assert!(check_subblock_sums(&s, 40, 60).is_ok());
        assert!(check_subblock_sums(&s, 41, 60).is_err());
        assert!(check_subblock_sums(&s, 40, 61).is_err());

        let tight = Limits {
            subblock_count: 1,
            ..Limits::default()
        };
        assert!(matches!(
            parse_subblocks("10,20:30,40", &tight),
            Err(Error::LimitExceeded(_))
        ));
        assert!(parse_subblocks("10", &Limits::default()).is_err());
    }

    #[test]
    fn checksum_attribute_parses_both_spellings_of_each_algorithm() {
        let c = parse_checksum("sha1:97b25345e3bd74bcd6613d24e3ecb47617a31d20").unwrap();
        assert_eq!(c.algorithm, Algorithm::Sha1);
        assert_eq!(c.digest.len(), 20);
        assert_eq!(
            parse_checksum("sha-1:00").unwrap().algorithm,
            Algorithm::Sha1
        );
        assert_eq!(
            parse_checksum("sha-256:00").unwrap().algorithm,
            Algorithm::Sha256
        );
        assert_eq!(
            parse_checksum("sha3-512:00").unwrap().algorithm,
            Algorithm::Sha3_512
        );
        // Uppercase Base16 is not a conforming digest spelling.
        assert!(parse_checksum("sha1:9B").is_err());
        assert!(matches!(
            parse_checksum("md5:00"),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn the_unshuffle_is_the_described_transform_and_copies_a_partial_item_through() {
        // Three 2-byte items, shuffled: all the low-significance bytes, then all the high.
        let original: [u8; 6] = [1, 2, 3, 4, 5, 6];
        let shuffled: [u8; 6] = [1, 3, 5, 2, 4, 6];
        for (offset, want) in original.iter().enumerate() {
            assert_eq!(
                unshuffled_byte(&shuffled, 2, offset),
                *want,
                "offset {offset}"
            );
        }

        // item-size == 1 is a valid no-op.
        for offset in 0..6 {
            assert_eq!(unshuffled_byte(&original, 1, offset), original[offset]);
        }

        // A trailing partial item is copied through unshuffled. Six bytes at item-size 4 is
        // one complete item and two bytes over -- reachable on a conforming file, since
        // item-size is not tied to the sample width.
        let shuffled: [u8; 6] = [1, 2, 3, 4, 5, 6];
        assert_eq!(unshuffled_byte(&shuffled, 4, 0), 1);
        assert_eq!(unshuffled_byte(&shuffled, 4, 3), 4);
        assert_eq!(
            unshuffled_byte(&shuffled, 4, 4),
            5,
            "partial item passes through"
        );
        assert_eq!(
            unshuffled_byte(&shuffled, 4, 5),
            6,
            "partial item passes through"
        );
    }

    #[test]
    fn base16_ignores_xml_white_space_and_rejects_uppercase() {
        assert_eq!(decode_hex("00ff\n 10").unwrap(), vec![0x00, 0xff, 0x10]);
        // A pair split by white space is still one byte.
        assert_eq!(decode_hex(" 0\t0f\r\nf ").unwrap(), vec![0x00, 0xff]);
        assert_eq!(decode_hex("").unwrap(), Vec::<u8>::new());
        assert!(decode_hex("0F").is_err());
        assert!(decode_hex("abc").is_err());
        assert!(decode_hex("zz").is_err());
    }

    /// The decode reads the text in place as the white-space-stripped copy it replaces read: for
    /// every text of up to four characters over an alphabet of digits, refusals and white
    /// space, the same bytes or the same refusal.
    #[test]
    fn base16_decodes_in_place_as_the_stripped_copy_did() {
        fn stripped_then_decoded(text: &str) -> Option<Vec<u8>> {
            let digits: Vec<u8> = text
                .bytes()
                .filter(|b| !crate::xisf::scalars::is_xml_space(*b))
                .collect();
            if !digits.len().is_multiple_of(2) {
                return None;
            }
            digits
                .chunks(2)
                .map(|p| Some(hex_digit(p[0]).ok()? << 4 | hex_digit(p[1]).ok()?))
                .collect()
        }
        let alphabet = ['0', '9', 'a', 'f', 'A', 'g', ' ', '\n'];
        let mut texts = vec![String::new()];
        for _ in 0..4 {
            let longer: Vec<String> = texts
                .iter()
                .flat_map(|t| alphabet.iter().map(move |c| format!("{t}{c}")))
                .collect();
            texts.extend(longer);
        }
        for text in texts {
            assert_eq!(
                decode_hex(&text).ok(),
                stripped_then_decoded(&text),
                "{text:?}"
            );
        }
    }

    /// The length is the count of characters that are not white space, halved, and no
    /// character is judged: only the count decides.
    #[test]
    fn the_base16_length_is_counted_without_decoding() {
        assert_eq!(hex_len(""), Some(0));
        assert_eq!(hex_len(" \t\r\n"), Some(0));
        assert_eq!(hex_len("00ff\n 10"), Some(3));
        assert_eq!(
            hex_len("zz"),
            Some(1),
            "a character outside the alphabet is the decode's"
        );
        assert_eq!(hex_len("abc"), None);
        assert_eq!(hex_len("a b c"), None);
    }
}
