//! One XISF unit of the write-side sets, written, reread and checked against its header: the
//! axes the sets share, the samples and images they write, and the assertions each unit
//! carries. `tests/write_matrix.rs` grades the sets of § Options → The test matrix with them,
//! and `tests/xisf_codings.rs` the codec and checksum sets beside it.

use std::io::Cursor;
use std::time::{Duration, UNIX_EPOCH};

use astroframe::{
    BlockLocation, ByteOrder, Checksum, Codec, Compression, Document, Format, ImageSpec,
    PixelStorage, Property, PropertyType, Reader, SampleFormat, SampleRange, SinkKind,
    WriteOptions, WritePlan,
};

use super::agree::assert_query_and_write_agree_on;
use super::roundtrip::{Native, assert_same_samples};
use super::xml::assert_xisf_header_parses;

/// The sink kinds every unit the query and the write are compared on is written on.
pub const BOTH: &[SinkKind] = &[SinkKind::Sequential, SinkKind::Seekable];

/// Each digest by the primary spelling of Table 9, which §10.5 writes in a `checksum`
/// attribute: a table, not the writer's `Checksum::as_str`.
pub const DIGESTS: [(Checksum, &str); 5] = [
    (Checksum::Sha1, "sha-1"),
    (Checksum::Sha256, "sha-256"),
    (Checksum::Sha512, "sha-512"),
    (Checksum::Sha3_256, "sha3-256"),
    (Checksum::Sha3_512, "sha3-512"),
];

/// No compression, then each codec this build writes, with and without shuffling: five
/// spellings with "none" in a build without `libzstd`.
#[cfg(not(feature = "libzstd"))]
pub const CODINGS: [Option<(Codec, bool)>; 5] = [
    None,
    Some((Codec::Zlib, false)),
    Some((Codec::Zlib, true)),
    Some((Codec::Lz4, false)),
    Some((Codec::Lz4, true)),
];

/// No compression, then each codec this build writes, with and without shuffling: seven
/// spellings with "none" under `libzstd`, whose zstd rows are reread through the reader's
/// `ruzstd` decoder under the default `Limits`.
#[cfg(feature = "libzstd")]
pub const CODINGS: [Option<(Codec, bool)>; 7] = [
    None,
    Some((Codec::Zlib, false)),
    Some((Codec::Zlib, true)),
    Some((Codec::Lz4, false)),
    Some((Codec::Lz4, true)),
    Some((Codec::Zstd, false)),
    Some((Codec::Zstd, true)),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Samples {
    /// A slow ramp, which every codec shrinks.
    Ramp,
    /// Seeded random bits, which no codec shrinks: the raw fallback's fixture.
    Random,
}

pub const SAMPLES: [Samples; 2] = [Samples::Ramp, Samples::Random];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Supply {
    Whole,
    /// `write_at` in runs of seven samples.
    Runs,
}

pub const SUPPLIES: [Supply; 2] = [Supply::Whole, Supply::Runs];

/// Each place a pixel block is stored (§10.3).
pub const LOCATIONS: [BlockLocation; 3] = [
    BlockLocation::Attachment,
    BlockLocation::EmbeddedBase64,
    BlockLocation::EmbeddedBase16,
];

pub fn options() -> WriteOptions {
    let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    WriteOptions::new(Format::Xisf).with_creation_time(time)
}

/// A `width × height × channels` image of `format` that writes under `Strict`: a signed
/// one states its Table 11 pair, which XISF stores unsigned, and a float one its range.
pub fn spec(format: SampleFormat, width: u32, height: u32, channels: u32) -> ImageSpec {
    let spec = ImageSpec::new(width, height, channels, format).expect("sizes");
    let bzero = match format {
        SampleFormat::I16 => Some(32768.0),
        SampleFormat::I32 => Some(2_147_483_648.0),
        SampleFormat::I64 => Some(9_223_372_036_854_775_808.0),
        _ => None,
    };
    let mut spec = match bzero {
        Some(bzero) => spec
            .with_fits_scaling(1.0, bzero)
            .expect("the Table 11 pair"),
        None => spec,
    };
    if matches!(format, SampleFormat::F32 | SampleFormat::F64) {
        spec.bounds = SampleRange::new(0.0, 1.0);
    }
    spec
}

pub fn coded(coding: Option<(Codec, bool)>) -> WriteOptions {
    match coding {
        None => options(),
        Some((codec, shuffle)) => {
            options().with_compression(Compression::new(codec).with_shuffle(shuffle))
        }
    }
}

/// `count` samples of `format`: the ramp, or random bits from a seeded generator.
pub fn samples(format: SampleFormat, count: usize, kind: Samples, seed: u64) -> Native {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let values: Vec<u64> = (0..count as u64)
        .map(|i| match kind {
            Samples::Ramp => i / 4,
            Samples::Random => {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state
            }
        })
        .collect();
    match format {
        SampleFormat::U8 => Native::U8(values.iter().map(|&v| v as u8).collect()),
        SampleFormat::U16 => Native::U16(values.iter().map(|&v| v as u16).collect()),
        SampleFormat::U32 => Native::U32(values.iter().map(|&v| v as u32).collect()),
        SampleFormat::U64 => Native::U64(values),
        SampleFormat::I16 => Native::I16(values.iter().map(|&v| v as i16).collect()),
        SampleFormat::I32 => Native::I32(values.iter().map(|&v| v as i32).collect()),
        SampleFormat::I64 => Native::I64(values.iter().map(|&v| v as i64).collect()),
        SampleFormat::F32 => Native::F32(match kind {
            Samples::Ramp => values.iter().map(|&v| (v as f32).to_bits()).collect(),
            Samples::Random => values.iter().map(|&v| v as u32).collect(),
        }),
        SampleFormat::F64 => Native::F64(match kind {
            Samples::Ramp => values.iter().map(|&v| (v as f64).to_bits()).collect(),
            Samples::Random => values,
        }),
        other => panic!("not a sample format of the crate: {other:?}"),
    }
}

/// What the reader hands back for `supplied`: a signed image is stored under its Table 11
/// pair, unsigned, its sign bit flipped.
pub fn reread_as(supplied: &Native) -> Native {
    match supplied {
        Native::I16(_) | Native::I32(_) | Native::I64(_) => supplied.flipped(),
        other => other.clone(),
    }
}

/// The little-endian bytes of `stored` samples: a block as it is stored before any
/// shuffle.
pub fn le(stored: &Native) -> Vec<u8> {
    bytes_of(stored, false)
}

/// The bytes of `stored` samples, each in the byte order asked: the test's own reading of
/// §10.4.
pub fn bytes_of(stored: &Native, big: bool) -> Vec<u8> {
    macro_rules! bytes {
        ($v:expr) => {
            $v.iter()
                .flat_map(|x| match big {
                    true => x.to_be_bytes(),
                    false => x.to_le_bytes(),
                })
                .collect()
        };
    }
    match stored {
        Native::U8(v) => v.clone(),
        Native::U16(v) => bytes!(v),
        Native::U32(v) | Native::F32(v) => bytes!(v),
        Native::U64(v) | Native::F64(v) => bytes!(v),
        other => panic!("{other:?} is not a stored XISF type"),
    }
}

/// The block `spec` stores `stored` as, before any shuffle: under `Normal` storage each
/// pixel's channels one after another, where the samples hold each channel whole, then each
/// sample in the byte order asked (§10.4).
pub fn block_bytes(stored: &Native, order: ByteOrder, spec: &ImageSpec) -> Vec<u8> {
    let channels = spec.channels() as usize;
    let mut block = stored.clone();
    if spec.pixel_storage == Some(PixelStorage::Normal) && channels > 1 {
        let plane = stored.len() / channels;
        block = Native::empty(stored.format());
        for j in 0..stored.len() {
            let at = (j % channels) * plane + j / channels;
            block.extend(&stored.range(at, at + 1));
        }
    }
    bytes_of(&block, order == ByteOrder::Big)
}

/// The bytes `plan` writes on a sequential sink, each image supplied by `supply`, and the
/// final report.
pub fn write(
    plan: WritePlan,
    supply: Supply,
    images: &[Native],
) -> (Vec<u8>, astroframe::WriteReport) {
    write_to(plan, SinkKind::Sequential, supply, images)
}

/// The bytes `plan` writes on a `sink` of that kind, each image supplied by `supply`, and
/// the final report.
pub fn write_to(
    plan: WritePlan,
    sink: SinkKind,
    supply: Supply,
    images: &[Native],
) -> (Vec<u8>, astroframe::WriteReport) {
    fn feed<W: std::io::Write>(
        mut writer: astroframe::Writer<W>,
        supply: Supply,
        images: &[Native],
    ) -> (W, astroframe::WriteReport) {
        for image in images {
            match supply {
                Supply::Whole => writer
                    .write_image(image.to_samples().as_slice())
                    .expect("writes"),
                Supply::Runs => {
                    for from in (0..image.len()).step_by(7) {
                        let to = image.len().min(from + 7);
                        let run = image.range(from, to).to_samples();
                        writer.write_at(from, run.as_slice()).expect("writes");
                    }
                }
            }
        }
        writer.finish().expect("finishes")
    }
    match sink {
        SinkKind::Seekable => {
            let writer = plan.seekable(Cursor::new(Vec::new())).expect("opens");
            let (sink, report) = feed(writer, supply, images);
            (sink.into_inner(), report)
        }
        _ => feed(plan.sequential(Vec::new()).expect("opens"), supply, images),
    }
}

/// This crate's reader rereads each image of `images` by its bits.
pub fn reread(bytes: &[u8], images: &[Native], what: &str) {
    let mut reader = Reader::sequential(Cursor::new(bytes)).expect("reads");
    for (i, want) in images.iter().enumerate() {
        assert!(reader.next_image().expect("walks"), "{what}: image {i}");
        let back = reader.read_samples().expect("samples");
        assert_same_samples(&back, reread_as(want), &format!("{what}: image {i}"));
    }
    assert!(
        !reader.next_image().expect("walks"),
        "{what}: an image more"
    );
}

/// This crate's reader reports, for each image of `bytes`, the storage `document` states:
/// `Planar` for an image that states none, as an absent attribute reads.
pub fn reread_storage(bytes: &[u8], document: &Document, what: &str) {
    let mut reader = Reader::sequential(Cursor::new(bytes)).expect("reads");
    for (i, spec) in document.images().iter().enumerate() {
        assert!(reader.next_image().expect("walks"), "{what}: image {i}");
        let header = reader.current_header().expect("a header");
        let want = spec.pixel_storage.unwrap_or(PixelStorage::Planar);
        assert_eq!(header.pixel_storage(), Some(want), "{what}: image {i}");
    }
}

/// The header text of a unit.
pub fn header(bytes: &[u8]) -> &str {
    let length = u32::from_le_bytes(bytes[8..12].try_into().expect("a length")) as usize;
    std::str::from_utf8(&bytes[16..16 + length]).expect("UTF-8")
}

/// The value of the `Metadata` property `id`, if the header states it.
pub fn generated<'a>(header: &'a str, id: &str) -> Option<&'a str> {
    let at = header.find(&format!("<Property id=\"{id}\""))?;
    let rest = &header[at..];
    let end = rest
        .find("/>")
        .into_iter()
        .chain(rest.find("</Property>"))
        .min()?;
    let element = &rest[..end];
    if let Some(v) = element.split("value=\"").nth(1) {
        return Some(&v[..v.find('"').expect("a quote")]);
    }
    element.rsplit('>').next()
}

/// An `Image` block as its element states it: `compression`, the `subblocks` pairs and
/// `checksum`, and the stored bytes, `size` of them: attached at `position`, or embedded.
pub struct Stated {
    pub compression: Option<String>,
    pub checksum: Option<String>,
    /// The `byteOrder` and `pixelStorage` of the `Image` element.
    pub byte_order: Option<String>,
    pub pixel_storage: Option<String>,
    pub subblocks: Option<Vec<(u64, u64)>>,
    /// Where an attached block begins; `None` for an embedded one.
    pub position: Option<u64>,
    pub embedded: bool,
    pub size: u64,
    pub stored: Vec<u8>,
}

/// Each `Image` element's block in the unit `bytes`, in order (§10.3). An attached one is
/// `attachment:position:size`, its bytes in the unit. An embedded one is
/// `location="embedded"` with no `compression` or `subblocks` of its own and a `Data` child,
/// its last child element, that states them and its `encoding` but no `checksum`, and whose
/// text is the stored bytes in that encoding as §10.3 spells it: Base64 in the standard
/// alphabet with padding and no line break, the text the `base64` crate gives for the bytes
/// it decodes to, or lowercase Base16.
pub fn stated(bytes: &[u8]) -> Vec<Stated> {
    use base64::Engine as _;
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        ..roxmltree::ParsingOptions::default()
    };
    let text = header(bytes);
    let tree = roxmltree::Document::parse_with_options(text, options).expect("parses");
    let number = |n: &str| n.parse::<u64>().expect("a decimal length");
    let pairs = |list: &str| -> Vec<(u64, u64)> {
        list.split(':')
            .map(|pair| {
                let (c, u) = pair.split_once(',').expect("c,u");
                (number(c), number(u))
            })
            .collect()
    };
    tree.root_element()
        .children()
        .filter(|n| n.has_tag_name("Image"))
        .map(|image| {
            let location = image.attribute("location").expect("a location");
            let checksum = image.attribute("checksum").map(str::to_owned);
            let byte_order = image.attribute("byteOrder").map(str::to_owned);
            let pixel_storage = image.attribute("pixelStorage").map(str::to_owned);
            if location != "embedded" {
                let mut parts = location.split(':').skip(1);
                let mut next = || parts.next().expect("a part").parse::<u64>().expect("u64");
                let (position, size) = (next(), next());
                return Stated {
                    compression: image.attribute("compression").map(str::to_owned),
                    checksum,
                    byte_order,
                    pixel_storage,
                    subblocks: image.attribute("subblocks").map(pairs),
                    position: Some(position),
                    embedded: false,
                    size,
                    stored: bytes[position as usize..(position + size) as usize].to_vec(),
                };
            }
            assert!(image.attribute("compression").is_none(), "{text}");
            assert!(image.attribute("subblocks").is_none(), "{text}");
            let data = image.children().rfind(|n| n.is_element()).expect("a child");
            assert!(data.has_tag_name("Data"), "Data is the last child: {text}");
            assert!(data.attribute("checksum").is_none(), "{text}");
            let encoded: String = data.children().filter_map(|n| n.text()).collect();
            let stored = match data.attribute("encoding") {
                Some("base64") => {
                    let engine = &base64::engine::general_purpose::STANDARD;
                    let stored = engine.decode(&encoded).expect("standard Base64");
                    assert_eq!(engine.encode(&stored), encoded, "canonical Base64");
                    stored
                }
                Some("hex") => {
                    let lowercase = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
                    assert!(
                        encoded.len().is_multiple_of(2) && encoded.bytes().all(lowercase),
                        "lowercase Base16: {encoded}"
                    );
                    (0..encoded.len())
                        .step_by(2)
                        .map(|i| u8::from_str_radix(&encoded[i..i + 2], 16).expect("hex"))
                        .collect()
                }
                other => panic!("an embedded block's encoding: {other:?}"),
            };
            Stated {
                compression: data.attribute("compression").map(str::to_owned),
                checksum,
                byte_order,
                pixel_storage,
                subblocks: data.attribute("subblocks").map(pairs),
                position: None,
                embedded: true,
                size: stored.len() as u64,
                stored,
            }
        })
        .collect()
}

/// `piece`, one stored subblock under `codec`, decoded by the codec's own crate to `u`
/// bytes: the zlib format through `flate2`, which must reach the stream's end exactly at
/// the piece's last byte, and the bare LZ4 block through `lz4_flex`. One stream per
/// subblock, whole in its piece.
pub fn decoded(codec: Codec, piece: &[u8], u: u64, what: &str) -> Vec<u8> {
    match codec {
        Codec::Zlib => {
            let mut inflate = flate2::Decompress::new(true);
            let mut out = vec![0; u as usize + 1];
            let status = inflate
                .decompress(piece, &mut out, flate2::FlushDecompress::Finish)
                .expect("a zlib stream");
            assert_eq!(status, flate2::Status::StreamEnd, "{what}");
            assert_eq!(inflate.total_in(), piece.len() as u64, "{what}: one stream");
            out.truncate(inflate.total_out() as usize);
            out
        }
        Codec::Lz4 => lz4_flex::block::decompress(piece, u as usize).expect("a bare block"),
        Codec::Zstd => zstd_frame(piece, what),
        other => panic!("{what}: {other:?} is not written in this build"),
    }
}

/// One zstd frame, the whole of `piece` (§10.6.10), decoded by `ruzstd`.
#[cfg(feature = "libzstd")]
pub fn zstd_frame(piece: &[u8], what: &str) -> Vec<u8> {
    use std::io::Read;
    let mut source = piece;
    let mut decoder = ruzstd::decoding::StreamingDecoder::new(&mut source).expect("a zstd frame");
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).expect("decodes");
    drop(decoder);
    assert!(source.is_empty(), "{what}: one frame, whole in its piece");
    out
}

/// A build without `libzstd` writes no zstd frame.
#[cfg(not(feature = "libzstd"))]
pub fn zstd_frame(_piece: &[u8], what: &str) -> Vec<u8> {
    panic!("{what}: zstd is not written in this build")
}

/// The block `stored`, of the image whose stored-order bytes are `raw`, against what its
/// element states: a block with no `compression` is the plain bytes; otherwise the pairs,
/// one for a block that states none, sum to the stored size and to the uncompressed size,
/// and each piece is the bytes its pair says, decoded alone where `c < u` and its own
/// bytes where `c == u`, against the block in stored order, shuffled where the spelling
/// says so by `tests/common`'s own shuffle.
pub fn assert_pieces(codec: Option<Codec>, block: &Stated, stored: &[u8], raw: &[u8], what: &str) {
    let Some(compression) = &block.compression else {
        assert!(
            block.subblocks.is_none(),
            "{what}: subblocks without compression"
        );
        assert_eq!(stored, raw, "{what}: a plain block");
        return;
    };
    let want = match compression.split(':').nth(2) {
        Some(item) => super::xisf::shuffle(raw, item.parse().expect("an item")),
        None => raw.to_vec(),
    };
    let one = [(stored.len() as u64, raw.len() as u64)];
    let pairs = block.subblocks.as_deref().unwrap_or(&one);
    let c: u64 = pairs.iter().map(|p| p.0).sum();
    let u: u64 = pairs.iter().map(|p| p.1).sum();
    assert_eq!(
        c, block.size,
        "{what}: the stored lengths sum to the stored size"
    );
    assert_eq!(
        u,
        raw.len() as u64,
        "{what}: the lengths sum to the uncompressed size"
    );
    let (mut at, mut from) = (0usize, 0usize);
    for (k, &(c, u)) in pairs.iter().enumerate() {
        let what = format!("{what}: subblock {k} of {}", pairs.len());
        let piece = &stored[at..at + c as usize];
        let want = &want[from..from + u as usize];
        assert!(c <= u, "{what}: {c} stored bytes of {u}");
        if c == u {
            assert_eq!(piece, want, "{what}: an equal pair holds the raw bytes");
        } else {
            let codec = codec.expect("a block that shrank has a codec");
            assert_eq!(decoded(codec, piece, u, &what), want, "{what}");
        }
        at += c as usize;
        from += u as usize;
    }
}

/// One unit of the subblock and checksum sets, written on a sequential sink by `supply`: it
/// rereads equal, every block is the pieces its element states, a digest asked for is on
/// every block as `name:digest`, the lowercase Base16 of a digest of the stored bytes this
/// test computes itself, and in `XISF:ChecksumAlgorithms`, and the query and the write
/// agree on it when `agree`. The bytes, and each image's stated block.
pub fn subblock_unit(
    options: &WriteOptions,
    document: &Document,
    images: &[Native],
    supply: Supply,
    agree: bool,
    what: &str,
) -> (Vec<u8>, Vec<Stated>) {
    subblock_unit_on(
        SinkKind::Sequential,
        options,
        document,
        images,
        supply,
        agree,
        what,
    )
}

/// [`subblock_unit`] on a `sink` of that kind. An embedded block's stored bytes are the
/// text of its `Data` child, decoded, and its digest covers them, never the text.
pub fn subblock_unit_on(
    sink: SinkKind,
    options: &WriteOptions,
    document: &Document,
    images: &[Native],
    supply: Supply,
    agree: bool,
    what: &str,
) -> (Vec<u8>, Vec<Stated>) {
    let codec = options.compression.map(|c| c.codec);
    let plan = options.plan(document);
    assert!(!plan.is_refused(), "{what}: {}", plan.report());
    if agree {
        assert_query_and_write_agree_on(options, document, images, BOTH, what);
    }
    let planned = plan.document().clone();
    let (bytes, report) = write_to(plan, sink, supply, images);
    assert_xisf_header_parses(&bytes, &planned, what);
    reread(&bytes, images, what);
    reread_storage(&bytes, document, what);
    let blocks = stated(&bytes);
    let embedded = options.location != BlockLocation::Attachment;
    assert_eq!(blocks.len(), images.len(), "{what}");
    for (i, (block, image)) in blocks.iter().zip(images).enumerate() {
        let what = format!("{what}: image {i}");
        assert_eq!(block.embedded, embedded, "{what}");
        assert_eq!(
            report.images()[i].stored_bytes(),
            Some(block.size),
            "{what}"
        );
        let stored = &block.stored[..];
        let spec = &document.images()[i];
        let raw = block_bytes(&reread_as(image), options.byte_order, spec);
        assert_pieces(codec, block, stored, &raw, &what);
        // `byteOrder` is stated for `big` over samples wider than a byte, and no other
        // (§10.4); `pixelStorage` as the description states it.
        let wide = image.format().bytes() > 1;
        let big = options.byte_order == ByteOrder::Big && wide;
        assert_eq!(block.byte_order.as_deref(), big.then_some("big"), "{what}");
        let normal = spec.pixel_storage == Some(PixelStorage::Normal);
        assert_eq!(
            block.pixel_storage.as_deref(),
            normal.then_some("Normal"),
            "{what}"
        );
        let want = options.checksum.map(|asked| {
            let (_, name) = DIGESTS.iter().find(|(c, _)| *c == asked).expect("a digest");
            super::digest::checksum_attr(name, stored)
        });
        let got = block.checksum.as_ref().map(|d| format!("checksum=\"{d}\""));
        assert_eq!(got, want, "{what}: the checksum over the stored bytes");
    }
    let algorithm = options.checksum.map(|asked| {
        DIGESTS
            .iter()
            .find(|(c, _)| *c == asked)
            .expect("a digest")
            .1
    });
    assert_eq!(
        generated(header(&bytes), "XISF:ChecksumAlgorithms"),
        algorithm,
        "{what}"
    );
    (bytes, blocks)
}

/// Every property of every scope of `bytes`, its blocks fetched by the reader that
/// described them: the document's, then each image's.
pub fn reread_properties(bytes: &[u8]) -> (Vec<Property>, Vec<Vec<Property>>) {
    let mut reader = Reader::seekable(Cursor::new(bytes)).expect("reads");
    let mut document = Document::new();
    while reader.next_image().expect("walks") {
        let header = reader.current_header().expect("a header");
        document.push_header(&header).expect("describes");
    }
    reader
        .read_property_blocks(document.properties_mut())
        .expect("fetches");
    for image in document.images_mut() {
        reader
            .read_property_blocks(image.properties_mut())
            .expect("fetches");
    }
    let images = document.images().iter().map(|s| s.properties().to_vec());
    (document.properties().to_vec(), images.collect())
}

/// The property-blocks design's lossless copy (A-139, B-2848): `got` has `want`'s
/// identifier, classified type, `format` and `comment`, and bytes of the same
/// dimensions, byte order and contents.
pub fn assert_lossless(got: &Property, want: &Property, what: &str) {
    let classified = |p: &Property| PropertyType::classify(p.property_type().as_str());
    assert_eq!(got.id(), want.id(), "{what}");
    assert_eq!(classified(got), classified(want), "{what}");
    assert_eq!(got.format(), want.format(), "{what}");
    assert_eq!(got.comment(), want.comment(), "{what}");
    let (Some(a), Some(b)) = (got.value().as_bytes(), want.value().as_bytes()) else {
        panic!("{what}: {:?} rereads as {:?}", want.value(), got.value());
    };
    assert_eq!(a.dimensions(), b.dimensions(), "{what}");
    assert_eq!(a.byte_order(), b.byte_order(), "{what}");
    assert!(
        a.as_slice() == b.as_slice(),
        "{what}: the bytes reread otherwise"
    );
}
