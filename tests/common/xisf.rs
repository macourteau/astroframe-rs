//! An XISF monolithic-unit builder.
//!
//! Same discipline as the FITS side: every byte is produced here, in test source, never
//! checked in as an opaque blob.
//!
//! **Two traps are inherited with the format and are handled here rather than left to each
//! fixture.** The attachment offset depends on the header length, which depends on the digit
//! count of the offset — so the position has to be iterated to a fixed point, and the loop
//! **asserts convergence** rather than silently giving up, which is the defect in the original
//! adversarial helper this suite ports from. And LZ4 fixtures need *compressible* sample
//! data: an LZ4 block compressor signals "incompressible" by producing no output, so random
//! pixels break a round-trip in a way that looks exactly like a decoder bug. Use
//! [`repeating_u16`] for those.

#![allow(dead_code)] // each integration test binary uses a different subset

use astroframe::{BlockDimensions, ByteOrder};

// The digest check calls the hash crates directly and needs no reader, so it lives beside
// the fixtures without a reader; a suite that does not use it has this import unused.
#[allow(unused_imports)]
pub use super::digest::checksum_attr;

/// The 8-byte signature, the little-endian header length, and the four reserved bytes.
pub const PREAMBLE: usize = 16;

/// One `<Image>` (or other block-bearing element) plus the blocks it attaches.
struct Attachment {
    /// The element text, with `{loc}` where the first block's `location` attribute belongs and
    /// `{loc1}`, `{loc2}`, … for the blocks after it.
    template: String,
    /// Attached in this order, one after another.
    blocks: Vec<Vec<u8>>,
}

/// Builds one monolithic XISF unit.
///
/// There is no `Default`: a unit with empty root attributes carries neither the namespace nor
/// the `version` §9.5 makes mandatory, so it is a fixture no test wants and every test could
/// reach. [`Unit::new`] is the only way in.
pub struct Unit {
    root_attrs: String,
    /// Root-level XML that carries no attachment, in document order relative to attachments.
    fragments: Vec<Fragment>,
}

enum Fragment {
    Xml(String),
    Attached(Attachment),
}

impl Unit {
    pub fn new() -> Self {
        Unit {
            root_attrs: r#" xmlns="http://www.pixinsight.com/xisf" version="1.0""#.to_owned(),
            fragments: Vec::new(),
        }
    }

    /// Replace the root element's attribute text wholesale — for the version, namespace and
    /// wrong-root fixtures.
    pub fn root_attrs(mut self, attrs: &str) -> Self {
        self.root_attrs = attrs.to_owned();
        self
    }

    /// Append root-level XML verbatim. Nothing is escaped: a fixture that wants a raw entity
    /// or a malformed tag writes it as it means it.
    pub fn xml(mut self, xml: &str) -> Self {
        self.fragments.push(Fragment::Xml(xml.to_owned()));
        self
    }

    /// Append an element whose block is attached after the header.
    ///
    /// `template` is the element text with `{loc}` standing in for the `location` attribute,
    /// which the builder computes once the header length settles. For example:
    ///
    /// ```text
    /// r#"<Image geometry="4:3:1" sampleFormat="UInt16" {loc}/>"#
    /// ```
    pub fn attached(self, template: &str, bytes: Vec<u8>) -> Self {
        assert!(
            template.contains("{loc}"),
            "an attached element's template must carry {{loc}}"
        );
        self.attached_blocks(template, vec![bytes])
    }

    /// Append an element carrying several attached blocks: `{loc}` for the first, `{loc1}`,
    /// `{loc2}`, … for the rest, attached in that order after everything appended before it.
    ///
    /// This is what an `<Image>` with block-valued `<Property>` children needs: its pixel block
    /// and each property's block are attachments of one element, and their offsets share the
    /// one fixed point [`Unit::build`] solves.
    pub fn attached_blocks(mut self, template: &str, blocks: Vec<Vec<u8>>) -> Self {
        for index in 0..blocks.len() {
            let placeholder = placeholder(index);
            assert!(
                template.contains(&placeholder),
                "an attached element's template must carry {placeholder} for block {index}"
            );
        }
        self.fragments.push(Fragment::Attached(Attachment {
            template: template.to_owned(),
            blocks,
        }));
        self
    }

    /// An `<Image>` carrying `image` attributes over the attached `pixels`, with `properties`
    /// as its children, each stored in its own location form. Attached property blocks follow
    /// the pixel block, in list order.
    pub fn image_with_properties(
        self,
        image: &str,
        pixels: Vec<u8>,
        properties: &[PropertyBlock],
    ) -> Self {
        self.image_with_children(image, "", pixels, properties)
    }

    /// [`Unit::image_with_properties`], with the `children` text, verbatim, ahead of the
    /// property blocks.
    pub fn image_with_children(
        self,
        image: &str,
        children: &str,
        pixels: Vec<u8>,
        properties: &[PropertyBlock],
    ) -> Self {
        let mut template = format!("<Image {image} {{loc}}>{children}");
        let mut blocks = vec![pixels];
        for property in properties {
            template.push_str(&property.element(&placeholder(blocks.len())));
            if property.stored == Stored::Attachment {
                blocks.push(property.bytes.clone());
            }
        }
        template.push_str("</Image>");
        self.attached_blocks(&template, blocks)
    }

    /// A single `UInt16` image over `data`, the common shape.
    pub fn image_u16(self, width: u32, height: u32, channels: u32, data: &[u16]) -> Self {
        let template = format!(
            r#"<Image geometry="{width}:{height}:{channels}" sampleFormat="UInt16" {{loc}}/>"#
        );
        self.attached(&template, le_u16(data))
    }

    /// Emit the unit.
    ///
    /// # Panics
    ///
    /// If the attachment offsets do not reach a fixed point. That assertion is the point: the
    /// offset's digit count feeds back into the header length that determines the offset, and
    /// a helper that gives up silently produces a fixture whose block is at the wrong place —
    /// which reads as a decoder bug.
    pub fn build(&self) -> Vec<u8> {
        let mut positions: Vec<u64> = self.attachment_sizes().iter().map(|_| 0).collect();
        let mut header = String::new();
        let mut converged = false;

        for _ in 0..16 {
            header = self.render(&positions);
            let base = PREAMBLE as u64 + header.len() as u64;
            let mut next = Vec::with_capacity(positions.len());
            let mut running = base;
            for size in self.attachment_sizes() {
                next.push(running);
                running += size;
            }
            if next == positions {
                converged = true;
                break;
            }
            positions = next;
        }
        assert!(
            converged,
            "attachment offsets did not converge: the offset's digit count feeds back into \
             the header length. Widen the loop or pad the header."
        );

        let mut out = Vec::with_capacity(PREAMBLE + header.len());
        out.extend_from_slice(b"XISF0100");
        out.extend_from_slice(&(header.len() as u32).to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(header.as_bytes());
        for fragment in &self.fragments {
            if let Fragment::Attached(a) = fragment {
                for block in &a.blocks {
                    out.extend_from_slice(block);
                }
            }
        }
        out
    }

    /// Emit only the header region and the preamble — a size-capped prefix, for the
    /// header-only-decode-on-a-truncated-source criterion.
    pub fn build_header_only(&self) -> Vec<u8> {
        let whole = self.build();
        let declared = u32::from_le_bytes([whole[8], whole[9], whole[10], whole[11]]) as usize;
        whole[..PREAMBLE + declared].to_vec()
    }

    /// The declared header length of the unit this builder would emit.
    pub fn header_length(&self) -> u32 {
        let whole = self.build();
        u32::from_le_bytes([whole[8], whole[9], whole[10], whole[11]])
    }

    fn attachment_sizes(&self) -> Vec<u64> {
        self.fragments
            .iter()
            .flat_map(|f| match f {
                Fragment::Attached(a) => a.blocks.iter().map(|b| b.len() as u64).collect(),
                Fragment::Xml(_) => Vec::new(),
            })
            .collect()
    }

    fn render(&self, positions: &[u64]) -> String {
        let mut body = String::new();
        let mut i = 0;
        for fragment in &self.fragments {
            match fragment {
                Fragment::Xml(x) => body.push_str(x),
                Fragment::Attached(a) => {
                    let mut element = a.template.clone();
                    for (index, block) in a.blocks.iter().enumerate() {
                        let loc = format!(
                            r#"location="attachment:{}:{}""#,
                            positions.get(i).copied().unwrap_or(0),
                            block.len()
                        );
                        element = element.replace(&placeholder(index), &loc);
                        i += 1;
                    }
                    body.push_str(&element);
                }
            }
        }
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><xisf{}>{}</xisf>",
            self.root_attrs, body
        )
    }
}

/// The placeholder standing for block `index` of an attached element.
fn placeholder(index: usize) -> String {
    match index {
        0 => "{loc}".to_owned(),
        n => format!("{{loc{n}}}"),
    }
}

// ------------------------------------------------------------------ property blocks

/// Where a block-valued property's bytes are stored: the location forms of §10.3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stored {
    /// `attachment:<position>:<size>`, after the header.
    Attachment,
    /// `inline:base64`: the property's own character data.
    InlineBase64,
    /// `inline:hex`.
    InlineHex,
    /// `embedded`: a child `<Data encoding="base64">`.
    EmbeddedBase64,
    /// `embedded`, `<Data encoding="hex">`.
    EmbeddedHex,
}

impl Stored {
    /// Every form, for the fixtures graded in each.
    pub const ALL: [Stored; 5] = [
        Stored::Attachment,
        Stored::InlineBase64,
        Stored::InlineHex,
        Stored::EmbeddedBase64,
        Stored::EmbeddedHex,
    ];
}

/// One block-valued `<Property>`: its attributes other than `location`, its bytes, and the
/// form they are stored in.
#[derive(Clone, Debug)]
pub struct PropertyBlock {
    /// `id`, `type` and whatever else the element carries, verbatim.
    pub attrs: String,
    pub bytes: Vec<u8>,
    pub stored: Stored,
}

impl PropertyBlock {
    pub fn new(attrs: &str, bytes: &[u8], stored: Stored) -> Self {
        PropertyBlock {
            attrs: attrs.to_owned(),
            bytes: bytes.to_vec(),
            stored,
        }
    }

    /// The element text, with `loc` standing for an attachment's `location` attribute.
    fn element(&self, loc: &str) -> String {
        let attrs = &self.attrs;
        match self.stored {
            Stored::Attachment => format!("<Property {attrs} {loc}/>"),
            Stored::InlineBase64 => format!(
                r#"<Property {attrs} location="inline:base64">{}</Property>"#,
                base64(&self.bytes)
            ),
            Stored::InlineHex => format!(
                r#"<Property {attrs} location="inline:hex">{}</Property>"#,
                hex(&self.bytes)
            ),
            Stored::EmbeddedBase64 => format!(
                r#"<Property {attrs} location="embedded"><Data encoding="base64">{}</Data></Property>"#,
                base64(&self.bytes)
            ),
            Stored::EmbeddedHex => format!(
                r#"<Property {attrs} location="embedded"><Data encoding="hex">{}</Data></Property>"#,
                hex(&self.bytes)
            ),
        }
    }
}

// ------------------------------------------------------------------ block fixtures

/// The fixtures of criterion *A block-valued property reports its description*, laid out in
/// each location form by the reader's test and copied by the writer's: a vector, a matrix, a
/// `String` and a scalar type, and a `byteOrder` on a single-byte type, each with its stored
/// bytes and the dimensions and byte order it reports.
pub const DESCRIPTIONS: [(&str, &[u8], BlockDimensions, ByteOrder); 5] = [
    (
        r#"id="Vector" type="UI16Vector" length="2" byteOrder="big""#,
        &[0, 1, 0, 2],
        BlockDimensions::Vector { length: 2 },
        ByteOrder::Big,
    ),
    (
        r#"id="Matrix" type="F32Matrix" rows="1" columns="2""#,
        &[0, 0, 128, 63, 0, 0, 0, 64],
        BlockDimensions::Matrix {
            rows: 1,
            columns: 2,
        },
        ByteOrder::Little,
    ),
    (
        r#"id="String" type="String" byteOrder="little""#,
        b"hello",
        BlockDimensions::Unspecified,
        ByteOrder::Little,
    ),
    // Non-conforming (§11.1.5 requires a `value`), and reported as written.
    (
        r#"id="Scalar" type="Float64""#,
        &[0, 0, 0, 0, 0, 0, 240, 63],
        BlockDimensions::Unspecified,
        ByteOrder::Little,
    ),
    // §10.4 calls the order immaterial for a single-byte type; it is what the file says.
    (
        r#"id="Bytes" type="UI8Vector" length="3" byteOrder="big""#,
        &[7, 8, 9],
        BlockDimensions::Vector { length: 3 },
        ByteOrder::Big,
    ),
];

/// The criterion's alternate type spellings, `ByteArray` and `Matrix`, which report as their
/// primaries `UI8Vector` and `F64Matrix`.
pub fn alternate_spellings() -> Vec<PropertyBlock> {
    vec![
        PropertyBlock::new(
            r#"id="A" type="ByteArray" length="3""#,
            &[1, 2, 3],
            Stored::Attachment,
        ),
        PropertyBlock::new(
            r#"id="M" type="Matrix" rows="1" columns="1""#,
            &[0; 8],
            Stored::InlineHex,
        ),
    ]
}

/// The criterion's `Other` rows of the dimensions table, each with the dimensions it reports.
/// A stated `length` makes a vector, otherwise both of `rows` and `columns` a matrix, and
/// anything else, one of the two alone included, is `Unspecified`.
pub fn other_types() -> Vec<(PropertyBlock, BlockDimensions)> {
    let fixture = PropertyBlock::new;
    vec![
        (
            fixture(
                r#"id="Length" type="Quaternion" length="4""#,
                &[0; 4],
                Stored::Attachment,
            ),
            BlockDimensions::Vector { length: 4 },
        ),
        (
            fixture(
                r#"id="Both" type="Quaternion" rows="2" columns="3""#,
                &[0; 6],
                Stored::InlineBase64,
            ),
            BlockDimensions::Matrix {
                rows: 2,
                columns: 3,
            },
        ),
        (
            fixture(
                r#"id="LengthWins" type="Quaternion" length="6" rows="2" columns="3""#,
                &[0; 6],
                Stored::EmbeddedHex,
            ),
            BlockDimensions::Vector { length: 6 },
        ),
        (
            fixture(
                r#"id="RowsAlone" type="Quaternion" rows="2""#,
                &[0; 2],
                Stored::Attachment,
            ),
            BlockDimensions::Unspecified,
        ),
        (
            fixture(
                r#"id="ColumnsAlone" type="Quaternion" columns="x""#,
                &[0; 2],
                Stored::Attachment,
            ),
            BlockDimensions::Unspecified,
        ),
        (
            fixture(r#"id="None" type="Quaternion""#, &[0; 2], Stored::InlineHex),
            BlockDimensions::Unspecified,
        ),
    ]
}

/// The payload of criterion *The bytes are the block, whatever the stored form*: six `f64`s,
/// little-endian, 48 bytes that repeat enough for LZ4.
pub fn payload() -> Vec<u8> {
    [1.0f64, 2.0, 0.5, -0.0, 1.0, 2.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

/// That criterion's `byteOrder="big"` payload, two `f64`s big-endian, which a fetch returns
/// unswapped.
pub fn big_endian_payload() -> Vec<u8> {
    [1.5f64, -2.0]
        .iter()
        .flat_map(|v| v.to_be_bytes())
        .collect()
}

/// The declared-header-length field, so a fixture that writes its own header region keeps the
/// preamble honest.
pub fn with_header(header: &str, trailing: &[u8]) -> Vec<u8> {
    raw_unit(b"XISF0100", header.len() as u32, header, trailing)
}

/// The 4 × 3 `UInt16` samples nearly every single-image fixture stores.
pub fn samples() -> Vec<u16> {
    repeating_u16(12)
}

/// The pinned normalization form for a `UInt16` image at the format default range, written
/// out longhand so an expectation never comes from the code under test.
pub fn expected_u16(levels: &[u16]) -> Vec<f32> {
    levels
        .iter()
        .map(|&l| (l as f64 - 0.0) as f32 * (1.0f32 / 65535.0f32))
        .collect()
}

/// The same form for a `UInt8` image at its format default range.
pub fn expected_u8(levels: &[u8]) -> Vec<f32> {
    levels
        .iter()
        .map(|&l| (l as f64 - 0.0) as f32 * (1.0f32 / 255.0f32))
        .collect()
}

/// The same form for a `Float32` image over a declared range, saturating at both ends.
pub fn expected_f32(levels: &[f32], lo: f64, hi: f64) -> Vec<f32> {
    let k = 1.0f32 / ((hi - lo) as f32);
    levels
        .iter()
        .map(|&s| {
            let shifted = ((s as f64) - lo) as f32;
            (shifted * k).clamp(0.0, 1.0)
        })
        .collect()
}

/// A one-image unit whose `<Image>` is written attribute by attribute and whose block is
/// attached — for fixtures whose geometry or sample format is not the standard one.
pub fn attached_image(attrs: &str, stored: Vec<u8>) -> Vec<u8> {
    Unit::new()
        .attached(&format!("<Image {attrs} {{loc}}/>"), stored)
        .build()
}

/// Build a raw unit from a header string, bypassing the offset iteration.
///
/// For fixtures whose whole point is a header this builder would refuse to produce — a bad
/// signature, a declared length that overruns the file, unparseable XML.
pub fn raw_unit(signature: &[u8; 8], declared_len: u32, header: &str, trailing: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(signature);
    out.extend_from_slice(&declared_len.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(trailing);
    out
}

// ------------------------------------------------------------------ sample encoding

/// Little-endian `u16` samples — XISF's default byte order (§10.4).
pub fn le_u16(samples: &[u16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// Big-endian `u16` samples, for the `byteOrder="big"` fixture.
pub fn be_u16(samples: &[u16]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_be_bytes()).collect()
}

/// Little-endian `f32` samples.
pub fn le_f32(samples: &[f32]) -> Vec<u8> {
    samples.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// Little-endian `u8` samples.
pub fn le_u8(samples: &[u8]) -> Vec<u8> {
    samples.to_vec()
}

/// Sample values that compress, for LZ4 fixtures.
///
/// An LZ4 block compressor signals "incompressible" by producing no output, so a fixture
/// built from random pixels breaks the round-trip in a way that looks exactly like a decoder
/// bug. A short repeating cycle avoids it. The cycle deliberately includes level 257, the
/// smallest level at which the multiply and divide normalization forms differ — a fixture
/// carrying none of those would pass against a divide-form implementation.
pub fn repeating_u16(len: usize) -> Vec<u16> {
    const CYCLE: [u16; 8] = [0, 257, 1, 261, 2, 265, 65535, 269];
    (0..len).map(|i| CYCLE[i % CYCLE.len()]).collect()
}

// ------------------------------------------------------------------ block transforms

/// The §10.6.3 byte-shuffling transform, written from the description: the `item_size`
/// subsets of equally significant bytes stored as compact subsequences in ascending order,
/// with a trailing partial item copied through unshuffled.
pub fn shuffle(input: &[u8], item_size: usize) -> Vec<u8> {
    assert!(item_size > 0);
    let items = input.len() / item_size;
    let mut out = Vec::with_capacity(input.len());
    for j in 0..item_size {
        for i in 0..items {
            out.push(input[i * item_size + j]);
        }
    }
    out.extend_from_slice(&input[items * item_size..]);
    out
}

/// zlib-wrapped deflate — **not** raw deflate, which is what an XISF `zlib` block holds.
pub fn zlib(input: &[u8]) -> Vec<u8> {
    compressed(input, zlib_unchecked(input))
}

/// [`zlib`] without its length check, for the fixtures whose subject is a compressed stream
/// exactly as long as its data.
pub fn zlib_unchecked(input: &[u8]) -> Vec<u8> {
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use std::io::Write;
    let mut e = ZlibEncoder::new(Vec::new(), Compression::default());
    e.write_all(input).expect("zlib encode");
    e.finish().expect("zlib finish")
}

/// A bare LZ4 block — no frame header, which is what an XISF `lz4` block holds.
pub fn lz4(input: &[u8]) -> Vec<u8> {
    let out = lz4_flex::block::compress(input);
    assert!(
        !out.is_empty(),
        "the LZ4 compressor produced nothing; use repeating_u16 for compressible samples"
    );
    compressed(input, out)
}

/// The check every compressing helper here makes: **a fixture meant to be compressed is not
/// as long as its data.**
///
/// XISF Revision 2's §10.6.1 makes a subblock whose compressed and uncompressed lengths are
/// equal an *uncompressed* subblock — and a block without `subblocks` is one subblock — so a
/// compressor output that happens to land on the input's length is read as stored bytes, and
/// the fixture decodes to its own compressed bytes as pixels. That reads exactly like a decoder
/// bug, so it is refused here instead, where the fixture is built.
fn compressed(input: &[u8], out: Vec<u8>) -> Vec<u8> {
    assert_ne!(
        out.len(),
        input.len(),
        "this compressed fixture is as long as its {}-byte input, which §10.6.1 reads as an \
         uncompressed subblock; change the data or its length",
        input.len()
    );
    out
}

/// Base64, with no line wrapping.
pub fn base64(input: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(input)
}

/// Lowercase Base16, which is the only spelling §10.3 admits.
pub fn hex(input: &[u8]) -> String {
    use std::fmt::Write as _;
    input.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

// ------------------------------------------------------------------ decoding a fixture

/// The standard fixture geometry, as an `<Image>` with `extra` attributes spliced in and
/// `{loc}` left for [`Unit::attached`] to fill.
pub fn image_element(extra: &str) -> String {
    format!(r#"<Image geometry="4:3:1" sampleFormat="UInt16" {extra} {{loc}}/>"#)
}

/// A one-image unit whose block is attached, with `extra` attributes on the `<Image>`.
pub fn attached_u16(extra: &str, stored: Vec<u8>) -> Vec<u8> {
    Unit::new().attached(&image_element(extra), stored).build()
}

/// A unit whose whole content is header XML — the shape every `embedded` fixture has.
pub fn xml_unit(body: &str) -> Vec<u8> {
    Unit::new().xml(body).build()
}

/// An `<Image location="embedded">` over the standard fixture geometry.
pub fn embedded_u16(image_extra: &str, data_attrs: &str, text: &str) -> Vec<u8> {
    xml_unit(&format!(
        r#"<Image geometry="4:3:1" sampleFormat="UInt16" location="embedded" {image_extra}><Data {data_attrs}>{text}</Data></Image>"#
    ))
}

/// A seekable reader over an in-memory fixture.
pub fn seekable(
    bytes: Vec<u8>,
) -> astroframe::Result<astroframe::Reader<astroframe::Seekable<std::io::Cursor<Vec<u8>>>>> {
    astroframe::Reader::seekable(std::io::Cursor::new(bytes))
}

/// Advance to the one image a fixture holds and decode it.
///
/// The trailing `next_image()` is part of the contract: a fixture meant to hold one image and
/// silently holding two would otherwise pass every assertion made about the first.
pub fn read_one(bytes: Vec<u8>) -> (astroframe::Header, Vec<f32>) {
    let mut reader = seekable(bytes).expect("the unit constructs");
    assert!(reader.next_image().expect("the walk advances"), "one image");
    let header = reader.current_header().expect("the advanced position");
    let image = reader.read_image().expect("the image decodes");
    assert!(
        !reader.next_image().expect("the walk ends"),
        "the fixture holds exactly one image"
    );
    (header, image.into_samples())
}

/// Decode the one image a fixture holds and check it against the levels it was built from.
pub fn decodes_to(bytes: Vec<u8>, levels: &[u16], what: &str) -> astroframe::Header {
    let (header, got) = read_one(bytes);
    super::assert_same_bits(&got, &expected_u16(levels), what);
    header
}

/// A zstd frame built from **raw** (stored) blocks.
///
/// Written here byte by byte rather than produced by an encoder the crate does not depend on:
/// magic, a single-segment frame header, then one last raw block. `Single_Segment_flag` makes
/// the declared window the content size, which keeps a fixture below the `zstd_window_bytes`
/// cap.
///
/// The `Frame_Content_Size` field widens with the input rather than being fixed at one byte:
/// the memory fixtures need blocks far past 255 bytes to say anything about peak usage, and a
/// one-byte field silently cannot describe them.
///
/// The frame is always longer than its data, so a pair built from it is a compressed subblock
/// longer than its data — the `c > u` case §10.6.1 says is still decompressed.
pub fn zstd_raw(input: &[u8]) -> Vec<u8> {
    assert!(input.len() < 128 * 1024, "one Raw_Block's maximum size");
    let mut out = vec![0x28, 0xb5, 0x2f, 0xfd];
    if input.len() < 256 {
        out.push(0x20);
        out.push(input.len() as u8);
    } else {
        out.push(0xa0); // Single_Segment_flag, and a four-byte Frame_Content_Size
        out.extend_from_slice(&(input.len() as u32).to_le_bytes());
    }
    let block_header: u32 = ((input.len() as u32) << 3) | 1; // last block, Raw_Block
    out.extend_from_slice(&block_header.to_le_bytes()[..3]);
    out.extend_from_slice(input);
    out
}

/// A zstd frame of one `RLE_Block`: `n` copies of `byte`, in ten bytes whatever `n` is.
///
/// Written byte by byte for the reason [`zstd_raw`] is: magic, a single-segment frame header
/// whose one-byte `Frame_Content_Size` is `n`, and one last `RLE_Block` of size `n` whose
/// content is the one byte. It is what makes a zstd stream *shorter* than its data without an
/// encoder, and at `n == 10` exactly as long.
pub fn zstd_rle(byte: u8, n: u8) -> Vec<u8> {
    let mut out = vec![0x28, 0xb5, 0x2f, 0xfd, 0x20, n];
    let block_header: u32 = (u32::from(n) << 3) | (1 << 1) | 1; // last block, RLE_Block
    out.extend_from_slice(&block_header.to_le_bytes()[..3]);
    out.push(byte);
    out
}

// ------------------------------------------------------------------ the routes to a block

/// One block on each route to the two subblock walks, with the floor each route must report:
/// attached, which streams unless `attached` says otherwise, and embedded and checksummed,
/// which materialize. The route is the subject, so the floor travels with the unit — a fixture
/// drifting onto the other walk would pass by measuring the decoder it is not for.
///
/// `image` is the `<Image>` element's own attributes (geometry and sample format), `block` the
/// block's (`compression`, `subblocks`), which an embedded block carries on its `<Data>`.
pub fn block_routes(
    image: &str,
    block: &str,
    stored: &[u8],
    attached: super::Streams,
) -> Vec<(&'static str, Vec<u8>, super::Streams)> {
    let attach = |extra: &str| {
        Unit::new()
            .attached(
                &format!("<Image {image} {block} {extra} {{loc}}/>"),
                stored.to_vec(),
            )
            .build()
    };
    #[allow(unused_mut)] // only the checksum route pushes
    let mut routes = vec![
        ("attached", attach(""), attached),
        (
            "embedded",
            xml_unit(&format!(
                r#"<Image {image} location="embedded"><Data encoding="base64" {block}>{}</Data></Image>"#,
                base64(stored)
            )),
            super::Streams::WholeImage,
        ),
    ];
    #[cfg(feature = "checksum")]
    routes.push((
        "checksummed",
        attach(&checksum_attr("sha-1", stored)),
        super::Streams::WholeImage,
    ));
    routes
}

/// What one fixture decodes to on the reader's whole path under `options`: the samples and the
/// reported floor, or the class of the first refusal — construction, a declined position and
/// the pixel call all count, since which of them raises it depends on the route.
pub fn outcome_under(
    bytes: Vec<u8>,
    options: &astroframe::DecodeOptions,
) -> Result<(astroframe::Granularity, Vec<f32>), &'static str> {
    use super::kind;
    let mut reader = options
        .seekable(std::io::Cursor::new(bytes))
        .map_err(|e| kind(&e))?;
    assert!(reader.next_image().map_err(|e| kind(&e))?, "one image");
    let granularity = reader
        .current_header()
        .expect("the advanced position")
        .granularity();
    let image = reader.read_image().map_err(|e| kind(&e))?;
    Ok((granularity, image.into_samples()))
}
