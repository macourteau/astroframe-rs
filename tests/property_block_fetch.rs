//! The fetch of a block-valued XISF property: what `read_property_block` returns, in what order
//! it refuses, and what it charges. Graded through the public API.
//!
//! The criteria here, by name, for the blocks held in the header (`inline` and `embedded`) and,
//! where a criterion names every location form, for an attachment too:
//! *The bytes are the block, whatever the stored form*, *Empty blocks yield zero bytes*, *A
//! fetch is repeatable and its result is the caller's*, *Every fetch error has its class, in the
//! stated order*, *Checksums gate the bytes*, *Both caps trip, in both directions* and *A
//! description is good for its own reader only*. The allocation half of *Both caps trip, in both
//! directions* measures the process's allocator and so lives in `tests/property_block_alloc.rs`;
//! what a build without the `checksum` feature does is in `tests/checksum_feature_off.rs`. What
//! only an attachment reaches, the source and the forward-only rule among it, is in
//! `tests/property_block_attachments.rs`.
//!
//! Every fixture is built byte by byte here, through `common::xisf`'s builder and the element
//! writer below, and byte buffers are compared exactly.

// The reading API exists under `read`, and only an XISF reader reports a property.
#![cfg(all(feature = "read", feature = "xisf"))]
#![forbid(unsafe_code)]

mod common;

use std::io::Cursor;

use astroframe::{
    BlockBytes, BlockDimensions, ByteOrder, DecodeOptions, EqualLengthSubblocks, Header, Limits,
    PropertyBlock, Reader, Seekable,
};
use common::kind;
use common::xisf::{
    Unit, base64, expected_u16, hex, le_u16, lz4, samples, shuffle, zlib, zstd_raw, zstd_rle,
};

/// The pixel attributes every fixture's image carries; `samples()` is its data.
const IMAGE: &str = r#"geometry="4:3:1" sampleFormat="UInt16""#;

// ------------------------------------------------------------------ fixtures

/// The two location forms held in the header, each in both encodings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    InlineBase64,
    InlineHex,
    EmbeddedBase64,
    EmbeddedHex,
}

impl Held {
    const ALL: [Held; 4] = [
        Held::InlineBase64,
        Held::InlineHex,
        Held::EmbeddedBase64,
        Held::EmbeddedHex,
    ];

    fn is_hex(self) -> bool {
        matches!(self, Held::InlineHex | Held::EmbeddedHex)
    }

    /// `stored` spelled in this form's encoding.
    fn encode(self, stored: &[u8]) -> String {
        if self.is_hex() {
            hex(stored)
        } else {
            base64(stored)
        }
    }
}

/// One `<Property>` element held in the header.
///
/// `attrs` go on the `Property` element (`id`, `type`, the dimensions, `byteOrder` and
/// `checksum`, which §10.5 never moves). `block` holds `compression` and `subblocks`, which go
/// on the `Property` for an inline block and on the child `Data` for an embedded one (§10.6).
/// `text` is the character data, written as given.
fn element(form: Held, attrs: &str, block: &str, text: &str) -> String {
    match form {
        Held::InlineBase64 => {
            format!(r#"<Property {attrs} {block} location="inline:base64">{text}</Property>"#)
        }
        Held::InlineHex => {
            format!(r#"<Property {attrs} {block} location="inline:hex">{text}</Property>"#)
        }
        Held::EmbeddedBase64 => format!(
            r#"<Property {attrs} location="embedded"><Data encoding="base64" {block}>{text}</Data></Property>"#
        ),
        Held::EmbeddedHex => format!(
            r#"<Property {attrs} location="embedded"><Data encoding="hex" {block}>{text}</Data></Property>"#
        ),
    }
}

/// [`element`] over `stored`, encoded as `form` says.
fn stored_element(form: Held, attrs: &str, block: &str, stored: &[u8]) -> String {
    element(form, attrs, block, &form.encode(stored))
}

/// A one-image unit whose image carries `children` after its pixel block's element.
fn unit(children: &str) -> Vec<u8> {
    Unit::new()
        .attached(
            &format!("<Image {IMAGE} {{loc}}>{children}</Image>"),
            le_u16(&samples()),
        )
        .build()
}

/// A one-image unit whose image carries property `P` as an attachment after its pixel block:
/// `attrs` on the element beside `block` (the `compression` and `subblocks`), and `stored` the
/// attached bytes.
fn attached_unit(attrs: &str, block: &str, stored: &[u8]) -> Vec<u8> {
    Unit::new()
        .attached_blocks(
            &format!(
                r#"<Image {IMAGE} {{loc}}><Property id="P" {attrs} {block} {{loc1}}/></Image>"#
            ),
            vec![le_u16(&samples()), stored.to_vec()],
        )
        .build()
}

/// The class of the error fetching `P` from `bytes` under `limits`.
#[cfg(feature = "checksum")]
#[track_caller]
fn unit_fails(bytes: Vec<u8>, limits: Limits, want: &str, what: &str) {
    match fetch_under(bytes, limits, "P") {
        Ok(bytes) => panic!(
            "{what}: fetched {} bytes, wanted {want}",
            bytes.as_slice().len()
        ),
        Err(e) => assert_eq!(kind(&e), want, "{what}: {e}"),
    }
}

/// The default limits with one field changed: `Limits` is `#[non_exhaustive]`, so a test outside
/// the crate writes a field rather than a struct expression.
fn limits(change: impl FnOnce(&mut Limits)) -> Limits {
    let mut limits = Limits::default();
    change(&mut limits);
    limits
}

/// Two headers are the same report: every accessor's answer, as `Debug` prints them all.
#[track_caller]
fn same_header(one: &Header, two: &Header, what: &str) {
    assert_eq!(format!("{one:?}"), format!("{two:?}"), "{what}");
    assert!(
        one.properties().iter().eq(two.properties().iter()),
        "{what}"
    );
}

type Fixture = Reader<Seekable<Cursor<Vec<u8>>>>;

/// A seekable reader over `bytes` under `limits`, advanced to its first image.
fn reader_under(bytes: Vec<u8>, limits: Limits) -> (Fixture, Header) {
    reader_with(bytes, DecodeOptions::default().with_limits(limits))
}

fn reader_with(bytes: Vec<u8>, options: DecodeOptions) -> (Fixture, Header) {
    let mut reader = options
        .seekable(Cursor::new(bytes))
        .expect("the unit constructs");
    assert!(reader.next_image().expect("the walk advances"), "one image");
    let header = reader.current_header().expect("the advanced position");
    (reader, header)
}

fn reader(bytes: Vec<u8>) -> (Fixture, Header) {
    reader_under(bytes, Limits::default())
}

fn block<'a>(header: &'a Header, id: &str) -> &'a PropertyBlock {
    header
        .property(id)
        .unwrap_or_else(|| panic!("property {id} is reported"))
        .value()
        .as_block()
        .unwrap_or_else(|| panic!("{id} is a block"))
}

/// Fetch property `id` of the first image of `bytes` under `limits`.
fn fetch_under(bytes: Vec<u8>, limits: Limits, id: &str) -> astroframe::Result<BlockBytes> {
    let (mut reader, header) = reader_under(bytes, limits);
    reader.read_property_block(block(&header, id))
}

/// The class of the error fetching property `id` of a unit holding `children`.
#[track_caller]
fn fetch_fails(children: &str, limits: Limits, id: &str, want: &str, what: &str) {
    match fetch_under(unit(children), limits, id) {
        Ok(bytes) => panic!(
            "{what}: fetched {} bytes, wanted {want}",
            bytes.as_slice().len()
        ),
        Err(e) => assert_eq!(kind(&e), want, "{what}: {e}"),
    }
}

/// A 48-byte payload: six `f64`s, little-endian, with bytes that repeat enough for LZ4.
fn payload() -> Vec<u8> {
    [1.0f64, 2.0, 0.5, -0.0, 1.0, 2.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

/// `text` broken by every kind of XML white space, as a line-wrapped writer leaves it.
fn wrapped(text: &str) -> String {
    let mut out = String::from("\n  ");
    for (i, c) in text.chars().enumerate() {
        out.push(c);
        out.push_str(match i % 7 {
            2 => " ",
            4 => "\t",
            6 => "\r\n  ",
            _ => "",
        });
    }
    out.push('\n');
    out
}

/// The `compression` attribute for `stored` under `codec`, shuffled at `item` bytes when given.
fn compression_attr(codec: &str, decoded: usize, item: Option<usize>) -> String {
    match item {
        None => format!(r#"compression="{codec}:{decoded}""#),
        Some(item) => format!(r#"compression="{codec}+sh:{decoded}:{item}""#),
    }
}

// ------------------------------------------------------------------ the bytes

/// One stored form of [`payload`]: the `compression` and `subblocks` attributes and the stored
/// bytes, under a name for the failure message.
fn stored_forms() -> Vec<(String, String, Vec<u8>)> {
    let data = payload();
    let n = data.len();
    let mut forms = vec![("uncompressed".to_owned(), String::new(), data.clone())];
    // Each codec, plain and `+sh`. The item size is the compression attribute's: 4 on an
    // `F64Vector`, whose own item is 8, so an unshuffle by the type's item size reads other
    // bytes.
    for item in [None, Some(4), Some(8)] {
        let input = match item {
            None => data.clone(),
            Some(item) => shuffle(&data, item),
        };
        let name = |codec: &str| match item {
            None => codec.to_owned(),
            Some(item) => format!("{codec}+sh:{item}"),
        };
        forms.push((
            name("zlib"),
            compression_attr("zlib", n, item),
            zlib(&input),
        ));
        forms.push((name("lz4"), compression_attr("lz4", n, item), lz4(&input)));
        forms.push((
            name("lz4hc"),
            compression_attr("lz4hc", n, item),
            lz4(&input),
        ));
        forms.push((
            name("zstd"),
            compression_attr("zstd", n, item),
            zstd_raw(&input),
        ));
    }
    // A subblock list: two independently compressed halves.
    let (a, b) = (zlib(&data[..24]), zlib(&data[24..]));
    forms.push((
        "zlib, two subblocks".to_owned(),
        format!(
            r#"compression="zlib:{n}" subblocks="{},24:{},24""#,
            a.len(),
            b.len()
        ),
        [a, b].concat(),
    ));
    // An uncompressed subblock (§10.6.1) after a compressed one.
    let a = zlib(&data[..24]);
    forms.push((
        "zlib, an uncompressed subblock".to_owned(),
        format!(r#"compression="zlib:{n}" subblocks="{},24:24,24""#, a.len()),
        [a, data[24..].to_vec()].concat(),
    ));
    // The same under a shuffle, which spans the whole block whatever the split.
    let shuffled = shuffle(&data, 8);
    // The second subblock is stored as it is, its two lengths equal.
    let (a, b) = (zlib(&shuffled[..16]), shuffled[16..].to_vec());
    forms.push((
        "zlib+sh:8, a compressed and an uncompressed subblock".to_owned(),
        format!(
            r#"compression="zlib+sh:{n}:8" subblocks="{},16:{},32""#,
            a.len(),
            b.len()
        ),
        [a, b].concat(),
    ));
    forms
}

/// Criterion *The bytes are the block, whatever the stored form*: one payload returns the same
/// bytes stored inline in Base64 and Base16 and embedded in both encodings, each uncompressed,
/// under every codec, each `+sh` variant, with a subblock list and with an uncompressed
/// subblock, its text written on one line and line-wrapped. An embedded block's `compression`
/// and `subblocks` are the `Data` element's; its `checksum` is the `Property` element's.
#[test]
fn the_bytes_are_the_block_whatever_the_stored_form() {
    let data = payload();
    for form in Held::ALL {
        for (name, block_attrs, stored) in stored_forms() {
            #[cfg(feature = "checksum")]
            for (layout, text) in [
                ("one line", form.encode(&stored)),
                ("wrapped", wrapped(&form.encode(&stored))),
            ] {
                let what = format!("{form:?}, {name}, {layout}, checksummed");
                let attrs = format!(
                    r#"id="P" type="F64Vector" length="6" {}"#,
                    common::xisf::checksum_attr("sha-256", &stored)
                );
                let bytes = unit(&element(form, &attrs, &block_attrs, &text));
                let got = fetch_under(bytes, Limits::default(), "P")
                    .unwrap_or_else(|e| panic!("{what}: {e}"));
                assert_eq!(got.as_slice(), data.as_slice(), "{what}");
                assert_eq!(got.dimensions(), BlockDimensions::Vector { length: 6 });
                assert_eq!(got.byte_order(), ByteOrder::Little);
            }
            // Without a checksum, in every build.
            for (layout, text) in [
                ("one line", form.encode(&stored)),
                ("wrapped", wrapped(&form.encode(&stored))),
            ] {
                let what = format!("{form:?}, {name}, {layout}");
                let bytes = unit(&element(
                    form,
                    r#"id="P" type="F64Vector" length="6""#,
                    &block_attrs,
                    &text,
                ));
                let got = fetch_under(bytes, Limits::default(), "P")
                    .unwrap_or_else(|e| panic!("{what}: {e}"));
                assert_eq!(got.as_slice(), data.as_slice(), "{what}");
            }
        }
    }
    // The attachment form: the stored bytes are the `size` bytes at `position`, through a
    // seekable source and a sequential one alike.
    let attached = |what: &str, attrs: &str, block_attrs: &str, stored: &[u8]| {
        let bytes = attached_unit(attrs, block_attrs, stored);
        let got = fetch_under(bytes.clone(), Limits::default(), "P")
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(got.as_slice(), data.as_slice(), "{what}");
        assert_eq!(got.dimensions(), BlockDimensions::Vector { length: 6 });
        let mut reader = Reader::sequential(Cursor::new(bytes)).expect("the unit constructs");
        assert!(reader.next_image().expect("the walk advances"));
        let header = reader.current_header().expect("the image");
        let got = reader
            .read_property_block(block(&header, "P"))
            .unwrap_or_else(|e| panic!("{what}, sequential: {e}"));
        assert_eq!(got.as_slice(), data.as_slice(), "{what}, sequential");
    };
    for (name, block_attrs, stored) in stored_forms() {
        attached(
            &format!("attachment, {name}"),
            r#"type="F64Vector" length="6""#,
            &block_attrs,
            &stored,
        );
        #[cfg(feature = "checksum")]
        attached(
            &format!("attachment, {name}, checksummed"),
            &format!(
                r#"type="F64Vector" length="6" {}"#,
                common::xisf::checksum_attr("sha-512", &stored)
            ),
            &block_attrs,
            &stored,
        );
    }
}

/// Criterion *The bytes are the block, whatever the stored form*: §10.3's `attached:` spelling
/// of an attachment reads as `attachment:` does, the stored bytes the `size` bytes at
/// `position`.
#[test]
fn the_attached_spelling_reads_as_an_attachment() {
    let data = payload();
    let spelled = attached_unit(r#"type="F64Vector" length="6""#, "", &data);
    // The same length, so every offset the builder solved still holds.
    let from = br#"length="6"  location="attachment:"#;
    let to = br#"length="6"    location="attached:"#;
    assert_eq!(from.len(), to.len());
    let at = spelled
        .windows(from.len())
        .position(|w| w == from)
        .expect("the element as the builder wrote it");
    let mut bytes = spelled.clone();
    bytes[at..at + to.len()].copy_from_slice(to);
    let (mut reader, header) = reader(bytes);
    let p = block(&header, "P");
    assert!(p.position().is_some(), "an attachment");
    assert_eq!(
        reader
            .read_property_block(p)
            .expect("the attached spelling")
            .as_slice(),
        data.as_slice()
    );
}

/// The `compression` and `subblocks` of an embedded block are its `Data` element's: on the
/// `Property` element instead, they describe nothing, and the block's text is read as stored.
#[test]
fn an_embedded_blocks_compression_is_read_from_its_data_element() {
    let data = payload();
    let stored = zlib(&data);
    for encoding in ["base64", "hex"] {
        let text = if encoding == "hex" {
            hex(&stored)
        } else {
            base64(&stored)
        };
        let misplaced = unit(&format!(
            r#"<Property id="P" type="String" compression="zlib:48" location="embedded"><Data encoding="{encoding}">{text}</Data></Property>"#
        ));
        let got = fetch_under(misplaced, Limits::default(), "P").expect("an uncompressed block");
        assert_eq!(got.as_slice(), stored.as_slice(), "{encoding}");
    }
}

/// Criterion *The bytes are the block, whatever the stored form*: a subblock list is read under
/// the reader's `EqualLengthSubblocks` setting, as a pixel block's is. A subblock whose two
/// lengths are equal is its stored bytes under the default reading, and is decompressed under
/// `TryDecompress` when it is a stream of the declared codec.
#[test]
fn a_property_blocks_subblocks_are_read_under_the_readers_setting() {
    let frame = zstd_rle(0x5a, 10);
    assert_eq!(frame.len(), 10, "a subblock as long as its data");
    for form in Held::ALL {
        let children = stored_element(
            form,
            r#"id="P" type="UI8Vector" length="10""#,
            r#"compression="zstd:10" subblocks="10,10""#,
            &frame,
        );
        for (reading, want) in [
            (EqualLengthSubblocks::Uncompressed, frame.clone()),
            (EqualLengthSubblocks::TryDecompress, vec![0x5a; 10]),
        ] {
            let options = DecodeOptions::default().with_equal_length_subblocks(reading);
            let (mut reader, header) = reader_with(unit(&children), options);
            let got = reader
                .read_property_block(block(&header, "P"))
                .unwrap_or_else(|e| panic!("{form:?}, {reading:?}: {e}"));
            assert_eq!(got.as_slice(), want.as_slice(), "{form:?}, {reading:?}");
        }
    }
}

/// Criterion *The bytes are the block, whatever the stored form*: a `byteOrder="big"` block is
/// returned unswapped and reported `Big`, compressed or not, for a multi-byte and a single-byte
/// type alike.
#[test]
fn a_big_endian_block_returns_its_bytes_unswapped() {
    let big: Vec<u8> = [1.5f64, -2.0]
        .iter()
        .flat_map(|v| v.to_be_bytes())
        .collect();
    for form in Held::ALL {
        for (attrs, stored, block_attrs) in [
            (
                r#"id="P" type="F64Vector" length="2" byteOrder="big""#,
                big.clone(),
                String::new(),
            ),
            (
                r#"id="P" type="F64Vector" length="2" byteOrder="big""#,
                zlib(&shuffle(&big, 8)),
                compression_attr("zlib", 16, Some(8)),
            ),
            (
                r#"id="P" type="UI16Vector" length="2" byteOrder="big""#,
                vec![0, 1, 0, 2],
                String::new(),
            ),
            (
                r#"id="P" type="UI8Vector" length="3" byteOrder="big""#,
                vec![7, 8, 9],
                String::new(),
            ),
        ] {
            let want = match attrs.contains("F64") {
                true => big.clone(),
                false => stored.clone(),
            };
            let bytes = unit(&stored_element(form, attrs, &block_attrs, &stored));
            let got = fetch_under(bytes, Limits::default(), "P")
                .unwrap_or_else(|e| panic!("{form:?}, {attrs}: {e}"));
            assert_eq!(got.as_slice(), want.as_slice(), "{form:?}, {attrs}");
            assert_eq!(got.byte_order(), ByteOrder::Big, "{form:?}, {attrs}");
        }
    }
}

/// A `String` block is returned as stored: bytes that are not UTF-8, and a NUL, come back as
/// they were, as `BlockBytes`, with no error.
#[test]
fn a_string_block_is_returned_as_stored_and_never_as_text() {
    let stored: Vec<u8> = vec![0xff, 0xfe, 0x00, b'a', 0xc3];
    assert!(std::str::from_utf8(&stored).is_err());
    for form in Held::ALL {
        let bytes = unit(&stored_element(
            form,
            r#"id="S" type="String""#,
            "",
            &stored,
        ));
        let got =
            fetch_under(bytes, Limits::default(), "S").unwrap_or_else(|e| panic!("{form:?}: {e}"));
        assert_eq!(got.as_slice(), stored.as_slice(), "{form:?}");
        assert_eq!(got.dimensions(), BlockDimensions::Unspecified);
    }
}

/// The reader reconciles nothing but the length: an `Other` type of any length, a scalar type
/// declared as a block and a `String` of any length all read, and so does a vector whose bytes
/// are as long as its dimensions say whatever its `byteOrder`.
#[test]
fn nothing_is_reconciled_but_the_length() {
    for form in Held::ALL {
        for (attrs, stored) in [
            (r#"id="P" type="Quaternion" length="4""#, vec![1u8; 7]),
            (
                r#"id="P" type="Quaternion" rows="2" columns="3""#,
                vec![2u8; 5],
            ),
            (r#"id="P" type="Float64""#, vec![3u8; 3]),
            // A complex scalar and a `TimePoint`: no item size, whatever their value's width.
            (r#"id="P" type="Complex32""#, vec![8u8; 5]),
            (r#"id="P" type="Complex128""#, vec![9u8; 32]),
            (r#"id="P" type="TimePoint""#, vec![10u8; 11]),
            (r#"id="P" type="String""#, vec![4u8; 9]),
            (r#"id="P" type="C64Vector" length="1""#, vec![5u8; 16]),
            (
                r#"id="P" type="C128Matrix" rows="1" columns="1""#,
                vec![6u8; 32],
            ),
            (
                r#"id="P" type="UI128Vector" length="1" byteOrder="big""#,
                vec![7u8; 16],
            ),
        ] {
            let bytes = unit(&stored_element(form, attrs, "", &stored));
            let got = fetch_under(bytes, Limits::default(), "P")
                .unwrap_or_else(|e| panic!("{form:?}, {attrs}: {e}"));
            assert_eq!(got.as_slice(), stored.as_slice(), "{form:?}, {attrs}");
            assert_eq!(
                got.dimensions(),
                block(
                    &reader(unit(&stored_element(form, attrs, "", &stored))).1,
                    "P"
                )
                .dimensions(),
                "{form:?}, {attrs}: the bytes carry the description's dimensions"
            );
            if form == Held::InlineHex {
                // The same element attached, its `id` the builder's.
                let attrs = attrs.trim_start_matches(r#"id="P" "#);
                let got = fetch_under(attached_unit(attrs, "", &stored), Limits::default(), "P")
                    .unwrap_or_else(|e| panic!("attachment, {attrs}: {e}"));
                assert_eq!(got.as_slice(), stored.as_slice(), "attachment, {attrs}");
            }
        }
    }
}

/// The item size of every vector and matrix type: the component width for a real type and
/// twice it for a complex one, the same for a matrix as for a vector. A block one byte short of
/// dimensions × item size is `Malformed`, and one of exactly that length reads.
#[test]
fn every_typed_block_is_as_long_as_its_dimensions_say() {
    let widths = [
        ("I8", 1),
        ("UI8", 1),
        ("I16", 2),
        ("UI16", 2),
        ("I32", 4),
        ("UI32", 4),
        ("I64", 8),
        ("UI64", 8),
        ("I128", 16),
        ("UI128", 16),
        ("F32", 4),
        ("F64", 8),
        ("F128", 16),
        ("C32", 8),
        ("C64", 16),
        ("C128", 32),
    ];
    for (prefix, item) in widths {
        for (kind_name, dims, items) in [
            ("Vector", r#"length="3""#, 3usize),
            ("Matrix", r#"rows="2" columns="3""#, 6),
        ] {
            let attrs = format!(r#"id="P" type="{prefix}{kind_name}" {dims}"#);
            let exact = vec![0x11; item * items];
            let children = stored_element(Held::InlineHex, &attrs, "", &exact);
            let got = fetch_under(unit(&children), Limits::default(), "P")
                .unwrap_or_else(|e| panic!("{attrs}: {e}"));
            assert_eq!(got.as_slice().len(), item * items, "{attrs}");
            let short = stored_element(Held::InlineHex, &attrs, "", &exact[1..]);
            fetch_fails(&short, Limits::default(), "P", "Malformed", &attrs);
        }
    }
}

// ------------------------------------------------------------------ empty blocks

/// Criterion *Empty blocks yield zero bytes*: the §11.1.8 empty vector and the §11.1.9 empty
/// matrix, inline with no character data, and a zero-length block in the other form held in
/// the header, embedded, each return zero bytes.
#[test]
fn empty_blocks_yield_zero_bytes() {
    let cases = [
        r#"<Property id="P" type="F64Vector" length="0" location="inline:base64"></Property>"#
            .to_owned(),
        r#"<Property id="P" type="F64Vector" length="0" location="inline:hex"/>"#.to_owned(),
        r#"<Property id="P" type="I32Matrix" rows="0" columns="0" location="inline:base64"></Property>"#
            .to_owned(),
        r#"<Property id="P" type="I32Matrix" rows="0" columns="4" location="inline:hex"> </Property>"#
            .to_owned(),
        r#"<Property id="P" type="UI8Vector" length="0" location="embedded"><Data encoding="base64"/></Property>"#
            .to_owned(),
        r#"<Property id="P" type="String" location="embedded"><Data encoding="hex">
        </Data></Property>"#
            .to_owned(),
        // A zero-length block compressed to nothing: no codec has anything to read.
        r#"<Property id="P" type="UI8Vector" length="0" location="embedded"><Data encoding="hex" compression="zlib:0"></Data></Property>"#
            .to_owned(),
    ];
    for children in cases {
        let got = fetch_under(unit(&children), Limits::default(), "P")
            .unwrap_or_else(|e| panic!("{children}: {e}"));
        assert!(got.as_slice().is_empty(), "{children}");
    }
    // A zero-length attachment, through a seekable source and a sequential one.
    for (attrs, block_attrs) in [
        (r#"type="F64Vector" length="0""#, ""),
        (r#"type="I32Matrix" rows="0" columns="4""#, ""),
        (r#"type="String""#, ""),
        (r#"type="UI8Vector" length="0""#, r#"compression="zlib:0""#),
    ] {
        let bytes = attached_unit(attrs, block_attrs, &[]);
        let what = format!("attachment, {attrs} {block_attrs}");
        let got = fetch_under(bytes.clone(), Limits::default(), "P")
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(got.as_slice().is_empty(), "{what}");
        let mut reader = Reader::sequential(Cursor::new(bytes)).expect("the unit constructs");
        assert!(reader.next_image().expect("the walk advances"));
        let header = reader.current_header().expect("the image");
        let got = reader
            .read_property_block(block(&header, "P"))
            .unwrap_or_else(|e| panic!("{what}, sequential: {e}"));
        assert!(got.as_slice().is_empty(), "{what}, sequential");
    }
}

// ------------------------------------------------------------------ the result is the caller's

/// Criterion *A fetch is repeatable and its result is the caller's*, on a forward-only source:
/// a root `Metadata` property and one from each image fetch before the pixels are read and
/// after, after `next_image()`, and with the cursor past every block; two fetches return equal
/// bytes in buffers of their own; the bytes are read after the reader is dropped. No fetch
/// changes a header, and none changes when `set_bounds` and `select_channel` are legal.
#[test]
fn a_fetch_is_repeatable_and_its_result_is_the_callers() {
    let root = [1u8, 2, 3, 4];
    let first = payload();
    let second = b"second image".to_vec();
    let bytes = Unit::new()
        .xml(&format!(
            "<Metadata>{}</Metadata>",
            stored_element(
                Held::InlineBase64,
                r#"id="Root" type="UI8Vector" length="4""#,
                "",
                &root
            )
        ))
        .attached(
            &format!(
                "<Image {IMAGE} {{loc}}>{}</Image>",
                stored_element(
                    Held::EmbeddedHex,
                    r#"id="First" type="F64Vector" length="6""#,
                    "",
                    &first
                )
            ),
            le_u16(&samples()),
        )
        .attached(
            &format!(
                "<Image {IMAGE} {{loc}}>{}</Image>",
                stored_element(
                    Held::InlineHex,
                    r#"id="Second" type="String""#,
                    r#"compression="zlib:12""#,
                    &zlib(&second)
                )
            ),
            le_u16(&samples()),
        )
        .build();
    let mut reader = Reader::sequential(Cursor::new(bytes)).expect("the unit constructs");
    assert!(reader.next_image().expect("the walk advances"));
    let one = reader.current_header().expect("the first image");
    let (root_block, first_block) = (block(&one, "Root").clone(), block(&one, "First").clone());

    // Before the pixels, and twice.
    let a = reader
        .read_property_block(&first_block)
        .expect("first fetch");
    let b = reader
        .read_property_block(&first_block)
        .expect("second fetch");
    assert_eq!(a, b);
    assert_eq!(a.as_slice(), first.as_slice());
    assert_ne!(
        a.as_slice().as_ptr(),
        b.as_slice().as_ptr(),
        "each fetch reads the block again into a buffer of its own"
    );
    // Configuration stays legal after a fetch, and the header does not change.
    reader
        .set_bounds(0.0, 65535.0)
        .expect("set_bounds after a fetch");
    reader
        .select_channel(0)
        .expect("select_channel after a fetch");
    let configured = reader.current_header().expect("the first image");
    assert_eq!(
        reader
            .read_property_block(&root_block)
            .expect("root")
            .as_slice(),
        root
    );
    same_header(
        &reader.current_header().expect("the first image"),
        &configured,
        "after a fetch",
    );

    // After the pixels: the fetch is legal, and configuration stays fixed.
    let image = reader.read_image().expect("the first image decodes");
    common::assert_same_bits(&image.into_samples(), &expected_u16(&samples()), "first");
    assert_eq!(
        reader
            .read_property_block(&first_block)
            .expect("after the pixels"),
        a
    );
    assert_eq!(
        kind(
            &reader
                .set_bounds(0.0, 1.0)
                .expect_err("the pixel phase has begun")
        ),
        "InvalidRequest"
    );
    assert_eq!(
        kind(
            &reader
                .select_channel(0)
                .expect_err("the pixel phase has begun")
        ),
        "InvalidRequest"
    );

    // After `next_image()`: the second image's block, the first image's and the root's.
    assert!(reader.next_image().expect("the walk advances"));
    let two = reader.current_header().expect("the second image");
    let second_block = block(&two, "Second").clone();
    assert_eq!(block(&two, "Root"), &root_block);
    reader.read_image().expect("the second image decodes");
    // The cursor is past every block in the file; a block held in the header still fetches.
    let held = reader.read_property_block(&second_block).expect("second");
    assert_eq!(held.as_slice(), second.as_slice());
    assert_eq!(
        reader
            .read_property_block(&first_block)
            .expect("image one's"),
        a
    );
    assert_eq!(
        reader
            .read_property_block(&root_block)
            .expect("the root's")
            .as_slice(),
        root
    );
    assert!(!reader.next_image().expect("the walk ends"));
    assert_eq!(
        reader
            .read_property_block(&second_block)
            .expect("past the end"),
        held
    );

    // The bytes are the caller's.
    drop(reader);
    assert_eq!(a.as_slice(), first.as_slice());
    assert_eq!(held.as_slice(), second.as_slice());
}

/// A fetch changes no `Header`: two headers of one image, one taken before any fetch and one
/// after many, are equal, and the value is still the description it was.
#[test]
fn a_header_is_a_snapshot_that_no_fetch_changes() {
    let children = [
        stored_element(Held::InlineBase64, r#"id="A" type="String""#, "", b"abc"),
        stored_element(
            Held::EmbeddedHex,
            r#"id="B" type="UI8Vector" length="2""#,
            "",
            &[1, 2],
        ),
    ]
    .concat();
    let (mut reader, before) = reader(unit(&children));
    for id in ["A", "B", "A"] {
        reader.read_property_block(block(&before, id)).expect(id);
    }
    // A failed fetch changes nothing either.
    let (other, other_header) = reader_under(unit(&children), Limits::default());
    drop(other);
    reader
        .read_property_block(block(&other_header, "A"))
        .expect_err("another reader's");
    let after = reader.current_header().expect("the image");
    same_header(&before, &after, "before and after the fetches");
    assert!(after.property("A").expect("A").value().as_block().is_some());
}

// ------------------------------------------------------------------ another reader's

/// Criterion *A description is good for its own reader only*: a `PropertyBlock` handed to a
/// second reader over the same bytes is `InvalidRequest`, and so it is on a FITS reader; the
/// second reader then fetches its own description, and its image decodes.
#[test]
fn a_description_is_good_for_its_own_reader_only() {
    for form in Held::ALL {
        let bytes = unit(&stored_element(form, r#"id="P" type="String""#, "", b"abc"));
        let (_one, header_one) = reader(bytes.clone());
        let (mut two, header_two) = reader(bytes);
        assert!(
            header_one
                .properties()
                .iter()
                .eq(header_two.properties().iter()),
            "the descriptions compare equal"
        );
        let err = two
            .read_property_block(block(&header_one, "P"))
            .expect_err("another reader's description");
        assert_eq!(kind(&err), "InvalidRequest", "{form:?}: {err}");
        assert_eq!(
            two.read_property_block(block(&header_two, "P"))
                .expect("its own")
                .as_slice(),
            b"abc"
        );
        let image = two.read_image().expect("the image decodes");
        common::assert_same_bits(&image.into_samples(), &expected_u16(&samples()), "two");

        #[cfg(feature = "fits")]
        {
            let mut fits = Reader::seekable(Cursor::new(common::file(&[common::unsigned_2x2()])))
                .expect("the FITS file constructs");
            assert!(fits.next_image().expect("the walk advances"));
            let err = fits
                .read_property_block(block(&header_one, "P"))
                .expect_err("a FITS reader reports no property block");
            assert_eq!(kind(&err), "InvalidRequest", "{err}");
        }
    }
}

// ------------------------------------------------------------------ the error table

/// A property element `P` of type `type_attrs` holding `stored` in `form`, with `block` and
/// `extra` attributes as [`element`] places them.
fn p(form: Held, type_attrs: &str, extra: &str, block_attrs: &str, stored: &[u8]) -> String {
    stored_element(
        form,
        &format!(r#"id="P" {type_attrs} {extra}"#),
        block_attrs,
        stored,
    )
}

/// Criterion *Every fetch error has its class, in the stated order*: one fixture per cell of the
/// fetch error table a block held in the header reaches, in each held form. The `InvalidRequest`
/// cell is [`a_description_is_good_for_its_own_reader_only`], and the checksum cells are
/// [`checksums_gate_the_bytes`].
#[test]
fn every_fetch_error_has_its_class() {
    let data = payload();
    let d = Limits::default();
    let string = r#"type="String""#;
    let vector = r#"type="F64Vector" length="6""#;
    for form in Held::ALL {
        let cases: Vec<(&str, String, Limits, &str)> = vec![
            // Malformed: an attribute of the stored form does not parse.
            (
                "compression does not parse",
                p(form, string, "", r#"compression="zlib:many""#, &zlib(&data)),
                d,
                "Malformed",
            ),
            (
                "subblocks does not parse",
                p(
                    form,
                    string,
                    "",
                    r#"compression="zlib:48" subblocks="1;2""#,
                    &zlib(&data),
                ),
                d,
                "Malformed",
            ),
            (
                "subblocks with no compression",
                p(form, string, "", r#"subblocks="48,48""#, &data),
                d,
                "Malformed",
            ),
            (
                "checksum does not parse",
                p(form, string, r#"checksum="sha-1""#, "", &data),
                d,
                "Malformed",
            ),
            (
                "a checksum digest that is not Base16",
                p(form, string, r#"checksum="sha-1:XYZ""#, "", &data),
                d,
                "Malformed",
            ),
            // Malformed: the decoded size contradicts the dimensions.
            (
                "a vector one byte short",
                p(form, vector, "", "", &data[1..]),
                d,
                "Malformed",
            ),
            (
                "a compressed vector declaring the wrong size",
                p(
                    form,
                    vector,
                    "",
                    r#"compression="zlib:40""#,
                    &zlib(&data[..40]),
                ),
                d,
                "Malformed",
            ),
            (
                "a matrix whose dimensions overflow",
                p(
                    form,
                    r#"type="F64Matrix" rows="4294967296" columns="4294967296""#,
                    "",
                    r#"compression="zlib:0""#,
                    &[],
                ),
                d,
                "Malformed",
            ),
            (
                "a vector whose dimensions times the item size overflow",
                p(
                    form,
                    r#"type="F64Vector" length="2305843009213693952""#,
                    "",
                    r#"compression="zlib:0""#,
                    &[],
                ),
                d,
                "Malformed",
            ),
            // Malformed: the subblock sums disagree.
            (
                "compressed lengths that do not sum to the stored size",
                p(
                    form,
                    string,
                    "",
                    &format!(
                        r#"compression="zlib:48" subblocks="{},48""#,
                        zlib(&data).len() + 1
                    ),
                    &zlib(&data),
                ),
                d,
                "Malformed",
            ),
            (
                "uncompressed lengths that do not sum to the decoded size",
                p(
                    form,
                    string,
                    "",
                    &format!(
                        r#"compression="zlib:48" subblocks="{},47""#,
                        zlib(&data).len()
                    ),
                    &zlib(&data),
                ),
                d,
                "Malformed",
            ),
            // Malformed: decompression does not end at exactly the decoded size.
            (
                "a stream that ends short",
                p(
                    form,
                    string,
                    "",
                    r#"compression="zlib:48""#,
                    &zlib(&data[..40]),
                ),
                d,
                "Malformed",
            ),
            (
                "a stream that runs long",
                p(form, string, "", r#"compression="zlib:40""#, &zlib(&data)),
                d,
                "Malformed",
            ),
            (
                "a zstd frame that ends short",
                p(
                    form,
                    string,
                    "",
                    r#"compression="zstd:48""#,
                    &zstd_raw(&data[..40]),
                ),
                d,
                "Malformed",
            ),
            (
                "a zstd frame that runs long",
                p(
                    form,
                    string,
                    "",
                    r#"compression="zstd:40""#,
                    &zstd_raw(&data),
                ),
                d,
                "Malformed",
            ),
            (
                "an LZ4 block that is not one",
                p(form, string, "", r#"compression="lz4:48""#, &[0xff; 8]),
                d,
                "Malformed",
            ),
            // Unsupported: an unknown codec or checksum algorithm.
            (
                "an unknown codec",
                p(form, string, "", r#"compression="brotli:48""#, &data),
                d,
                "Unsupported",
            ),
            (
                "an unknown checksum algorithm",
                p(form, string, r#"checksum="md5:00""#, "", &data),
                d,
                "Unsupported",
            ),
            // LimitExceeded: either cap, the subblock count and the zstd window.
            (
                "the per-block cap, on the stored size",
                p(form, string, "", "", &data),
                d.with_property_block_bytes(47),
                "LimitExceeded",
            ),
            (
                "the per-block cap, on the decoded size",
                p(form, string, "", r#"compression="zlib:48""#, &zlib(&data)),
                d.with_property_block_bytes(47),
                "LimitExceeded",
            ),
            (
                "the total",
                p(form, string, "", "", &data),
                d.with_property_blocks_total_bytes(47),
                "LimitExceeded",
            ),
            (
                "the subblock count",
                p(
                    form,
                    string,
                    "",
                    &format!(
                        r#"compression="zlib:48" subblocks="{}""#,
                        ["0,0"; 5].join(":")
                    ),
                    &zlib(&data),
                ),
                limits(|l| l.subblock_count = 4),
                "LimitExceeded",
            ),
            (
                "the zstd window",
                p(
                    form,
                    string,
                    "",
                    r#"compression="zstd:48""#,
                    &zstd_raw(&data),
                ),
                limits(|l| l.zstd_window_bytes = 47),
                "LimitExceeded",
            ),
        ];
        for (what, children, limits, want) in cases {
            fetch_fails(&children, limits, "P", want, &format!("{form:?}, {what}"));
        }
    }
}

/// Criterion *Every fetch error has its class, in the stated order*: text that is not valid
/// Base64 or Base16 is `Malformed`, whether its length is no whole number of bytes or it holds a
/// character outside the alphabet or padding out of place.
#[test]
fn text_that_is_not_its_encoding_is_malformed() {
    let string = r#"id="P" type="String""#;
    for (form, text) in [
        (Held::InlineHex, "abc"),
        (Held::InlineHex, "0g"),
        (Held::InlineHex, "0A"),
        (Held::EmbeddedHex, "a b\nc"),
        (Held::EmbeddedHex, "zz"),
        (Held::InlineBase64, "QUJD\nQQ"),
        (Held::InlineBase64, "QU*D"),
        (Held::InlineBase64, "QQ==QUJD"),
        (Held::EmbeddedBase64, "QUJ"),
        (Held::EmbeddedBase64, "Q==="),
        // A non-canonical final symbol: the trailing bits must be zero.
        (Held::EmbeddedBase64, "QR=="),
    ] {
        fetch_fails(
            &element(form, string, "", text),
            Limits::default(),
            "P",
            "Malformed",
            &format!("{form:?}, {text:?}"),
        );
    }
    // Padding at a point that is a whole number of the decoder's chunks into the text, with
    // more text after it.
    let mut text = "QUJD".repeat(255);
    text.push_str("QQ==QUJD");
    fetch_fails(
        &element(Held::InlineBase64, string, "", &text),
        Limits::default(),
        "P",
        "Malformed",
        "padding at a chunk boundary",
    );
}

/// Criterion *Every fetch error has its class, in the stated order*: one fixture per adjacent
/// pair of the validation steps a block held in the header reaches, carrying both faults and
/// failing with the earlier step's class: the request before the stored form, the stored form
/// before the sizes, the sizes before the per-block cap, and the total (step 6) before the
/// bytes (step 7).
#[test]
fn adjacent_validation_steps_fail_with_the_earlier_steps_class() {
    let data = payload();
    for form in Held::ALL {
        // 1-2: another reader's description of a block with an unknown codec.
        let bytes = unit(&p(
            form,
            r#"type="String""#,
            "",
            r#"compression="brotli:48""#,
            &data,
        ));
        let (_one, header_one) = reader(bytes.clone());
        let (mut two, _) = reader(bytes);
        let err = two
            .read_property_block(block(&header_one, "P"))
            .expect_err("1-2");
        assert_eq!(kind(&err), "InvalidRequest", "{form:?}, 1-2: {err}");

        // 2-3: an unknown codec over text with no whole number of bytes.
        let bad_length = if form.is_hex() { "abc" } else { "QUJ" };
        fetch_fails(
            &element(
                form,
                r#"id="P" type="String""#,
                r#"compression="brotli:48""#,
                bad_length,
            ),
            Limits::default(),
            "P",
            "Unsupported",
            &format!("{form:?}, 2-3"),
        );

        // 3-4: a vector contradicting its dimensions, and over the per-block cap.
        fetch_fails(
            &p(form, r#"type="F64Vector" length="6""#, "", "", &data[1..]),
            Limits::default().with_property_block_bytes(8),
            "P",
            "Malformed",
            &format!("{form:?}, 3-4, the dimensions"),
        );
        // 3-4: subblock sums that disagree with the sizes, over the per-block cap.
        fetch_fails(
            &p(
                form,
                r#"type="String""#,
                "",
                &format!(
                    r#"compression="zlib:48" subblocks="{},47""#,
                    zlib(&data).len()
                ),
                &zlib(&data),
            ),
            Limits::default().with_property_block_bytes(8),
            "P",
            "Malformed",
            &format!("{form:?}, 3-4, the subblock sums"),
        );
        // 3-4: text with no whole number of bytes, over the per-block cap.
        let long = if form.is_hex() {
            "ab".repeat(40) + "a"
        } else {
            "QUJD".repeat(20) + "Q"
        };
        fetch_fails(
            &element(form, r#"id="P" type="String""#, "", &long),
            Limits::default().with_property_block_bytes(8),
            "P",
            "Malformed",
            &format!("{form:?}, 3-4, the text"),
        );

        // 6-7: over the total, and text holding a character outside the alphabet.
        let bad_char = if form.is_hex() {
            "zz".repeat(24)
        } else {
            "QU*D".repeat(16)
        };
        fetch_fails(
            &element(form, r#"id="P" type="String""#, "", &bad_char),
            Limits::default().with_property_blocks_total_bytes(8),
            "P",
            "LimitExceeded",
            &format!("{form:?}, 6-7, the text"),
        );
        // 6-7: over the total, and a stream that does not decompress.
        fetch_fails(
            &p(
                form,
                r#"type="String""#,
                "",
                r#"compression="zlib:48""#,
                &[0xff; 12],
            ),
            Limits::default().with_property_blocks_total_bytes(8),
            "P",
            "LimitExceeded",
            &format!("{form:?}, 6-7, the decompression"),
        );
    }
}

/// Criterion *Every fetch error has its class, in the stated order*: within step 2 the
/// attributes are judged `compression`, then `subblocks`, then `checksum`, each pair with
/// differing classes carrying both faults and failing with the earlier attribute's.
#[test]
fn the_stored_form_is_judged_compression_then_subblocks_then_checksum() {
    let data = payload();
    let string = r#"type="String""#;
    for form in Held::ALL {
        for (what, extra, block_attrs, want) in [
            (
                "an unknown codec, then malformed subblocks",
                "",
                r#"compression="brotli:48" subblocks="1;2""#,
                "Unsupported",
            ),
            (
                "an unknown codec, then a malformed checksum",
                r#"checksum="sha-1""#,
                r#"compression="brotli:48""#,
                "Unsupported",
            ),
            (
                "a malformed compression, then an unknown checksum algorithm",
                r#"checksum="md5:00""#,
                r#"compression="zlib:many""#,
                "Malformed",
            ),
            (
                "malformed subblocks, then an unknown checksum algorithm",
                r#"checksum="md5:00""#,
                r#"compression="zlib:48" subblocks="1;2""#,
                "Malformed",
            ),
            (
                "a subblock count over its cap, then a malformed checksum",
                r#"checksum="sha-1""#,
                r#"compression="zlib:48" subblocks="0,0:0,0:0,0:0,0:0,0""#,
                "LimitExceeded",
            ),
        ] {
            fetch_fails(
                &p(form, string, extra, block_attrs, &zlib(&data)),
                limits(|l| l.subblock_count = 4),
                "P",
                want,
                &format!("{form:?}, {what}"),
            );
        }
    }
}

/// Criterion *Every fetch error has its class, in the stated order*: encoded text over a
/// lowered per-block cap, in both encodings. With a length that is no whole number of bytes it
/// is `Malformed`, found at step 3 ahead of the cap; with a whole length and a character outside
/// the alphabet it is `LimitExceeded`, the character being found only by the decode at step 7.
#[test]
fn encoded_text_over_the_cap_is_graded_in_both_encodings() {
    let capped = Limits::default().with_property_block_bytes(16);
    let string = r#"id="P" type="String""#;
    for form in Held::ALL {
        let (odd, outside) = if form.is_hex() {
            ("ab".repeat(20) + "a", "ab".repeat(19) + "zz")
        } else {
            ("QUJD".repeat(10) + "QUJ", "QUJD".repeat(9) + "Q*JD")
        };
        fetch_fails(
            &element(form, string, "", &odd),
            capped,
            "P",
            "Malformed",
            &format!("{form:?}, no whole number of bytes"),
        );
        fetch_fails(
            &element(form, string, "", &outside),
            capped,
            "P",
            "LimitExceeded",
            &format!("{form:?}, a character outside the alphabet"),
        );
        // The same character under the cap is the decode's `Malformed`.
        fetch_fails(
            &element(form, string, "", &outside),
            Limits::default(),
            "P",
            "Malformed",
            &format!("{form:?}, a character outside the alphabet, under the cap"),
        );
    }
}

/// A failed fetch concerns one property: after each kind of failure the reader fetches the
/// image's other property block and decodes its pixels.
#[test]
fn a_failed_fetch_leaves_everything_else_readable() {
    let data = payload();
    for (what, bad) in [
        (
            "a malformed attribute",
            p(
                Held::InlineHex,
                r#"type="String""#,
                "",
                r#"compression="zlib:x""#,
                &data,
            ),
        ),
        (
            "an unknown codec",
            p(
                Held::EmbeddedBase64,
                r#"type="String""#,
                "",
                r#"compression="brotli:48""#,
                &data,
            ),
        ),
        (
            "a failed decompression",
            p(
                Held::InlineBase64,
                r#"type="String""#,
                "",
                r#"compression="zlib:48""#,
                &[0xff; 9],
            ),
        ),
        (
            "the per-block cap",
            p(Held::EmbeddedHex, r#"type="String""#, "", "", &[0; 4096]),
        ),
    ] {
        let good = stored_element(
            Held::InlineHex,
            r#"id="Q" type="UI8Vector" length="2""#,
            "",
            &[9, 8],
        );
        let (mut reader, header) = reader_under(
            unit(&(bad + &good)),
            Limits::default().with_property_block_bytes(1024),
        );
        reader
            .read_property_block(block(&header, "P"))
            .expect_err(what);
        assert_eq!(
            reader
                .read_property_block(block(&header, "Q"))
                .expect(what)
                .as_slice(),
            [9, 8]
        );
        let image = reader.read_image().expect("the image decodes");
        common::assert_same_bits(&image.into_samples(), &expected_u16(&samples()), what);
    }
}

/// The reader keeps one codec state for its fetches and reuses it, so a fetch that fails part
/// way through decompressing must leave that state fit for the next: for each codec, a good
/// fetch, then a block whose stream ends halfway, then the good block again, returns the same
/// bytes, and the image, compressed with the same codec, decodes.
#[test]
fn a_fetch_that_fails_mid_decompression_leaves_the_next_one_correct() {
    let data = payload();
    let pixels = le_u16(&samples());
    for (codec, encode) in [
        ("zlib", zlib as fn(&[u8]) -> Vec<u8>),
        ("zstd", zstd_raw),
        ("lz4", lz4),
    ] {
        let mut cut = encode(&data);
        cut.truncate(cut.len() / 2);
        let attrs = compression_attr(codec, data.len(), None);
        let children =
            stored_element(
                Held::InlineBase64,
                r#"id="G" type="String""#,
                &attrs,
                &encode(&data),
            ) + &stored_element(Held::InlineBase64, r#"id="B" type="String""#, &attrs, &cut);
        let bytes = Unit::new()
            .attached(
                &format!(
                    r#"<Image {IMAGE} compression="{codec}:{}" {{loc}}>{children}</Image>"#,
                    pixels.len()
                ),
                encode(&pixels),
            )
            .build();
        let (mut reader, header) = reader(bytes);
        let good = |reader: &mut Fixture| {
            reader
                .read_property_block(block(&header, "G"))
                .unwrap_or_else(|e| panic!("{codec}: the good block: {e}"))
        };
        assert_eq!(good(&mut reader).as_slice(), data.as_slice(), "{codec}");
        let e = reader
            .read_property_block(block(&header, "B"))
            .expect_err(codec);
        assert_eq!(kind(&e), "Malformed", "{codec}: {e}");
        assert_eq!(good(&mut reader).as_slice(), data.as_slice(), "{codec}");
        let image = reader.read_image().expect("the image decodes");
        common::assert_same_bits(&image.into_samples(), &expected_u16(&samples()), codec);
    }
}

// ------------------------------------------------------------------ checksums

/// Criterion *Checksums gate the bytes*: a wrong digest is `ChecksumMismatch` in each location
/// form, attached and held in the header, and for each algorithm §10.5 requires of a decoder,
/// and the right one reads. A
/// compressed block with a wrong digest is never decompressed: its stream is one that refuses
/// to decompress, and the fetch reports the digest.
#[cfg(feature = "checksum")]
#[test]
fn checksums_gate_the_bytes() {
    use common::xisf::checksum_attr;
    let data = payload();
    let garbage = [0xffu8; 12];
    for form in Held::ALL {
        for algorithm in ["sha-1", "sha-256", "sha-512"] {
            let what = format!("{form:?}, {algorithm}");
            let right = checksum_attr(algorithm, &data);
            let wrong = checksum_attr(algorithm, b"other bytes");
            let got = fetch_under(
                unit(&p(form, r#"type="String""#, &right, "", &data)),
                Limits::default(),
                "P",
            )
            .unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(got.as_slice(), data.as_slice(), "{what}");
            fetch_fails(
                &p(form, r#"type="String""#, &wrong, "", &data),
                Limits::default(),
                "P",
                "ChecksumMismatch",
                &what,
            );
            // The stream does not decompress, so a fetch that decompressed before verifying
            // would report `Malformed`.
            fetch_fails(
                &p(
                    form,
                    r#"type="String""#,
                    &checksum_attr(algorithm, &garbage),
                    r#"compression="zlib:48""#,
                    &garbage,
                ),
                Limits::default(),
                "P",
                "Malformed",
                &format!("{what}, a right digest over a stream that does not decompress"),
            );
            fetch_fails(
                &p(
                    form,
                    r#"type="String""#,
                    &wrong,
                    r#"compression="zlib:48""#,
                    &garbage,
                ),
                Limits::default(),
                "P",
                "ChecksumMismatch",
                &format!("{what}, a wrong digest over the same stream"),
            );
        }
        // The digest is over the stored bytes, compressed ones for a compressed block (§10.6.2).
        let stored = zlib(&data);
        let got = fetch_under(
            unit(&p(
                form,
                r#"type="String""#,
                &checksum_attr("sha-1", &stored),
                r#"compression="zlib:48""#,
                &stored,
            )),
            Limits::default(),
            "P",
        )
        .unwrap_or_else(|e| panic!("{form:?}, a digest of the stored bytes: {e}"));
        assert_eq!(got.as_slice(), data.as_slice());
        fetch_fails(
            &p(
                form,
                r#"type="String""#,
                &checksum_attr("sha-1", &data),
                r#"compression="zlib:48""#,
                &stored,
            ),
            Limits::default(),
            "P",
            "ChecksumMismatch",
            &format!("{form:?}, a digest of the decompressed bytes"),
        );
    }
    // The attachment form, the digest over the `size` bytes at `position`.
    for algorithm in ["sha-1", "sha-256", "sha-512"] {
        let what = format!("attachment, {algorithm}");
        let right = checksum_attr(algorithm, &data);
        let wrong = checksum_attr(algorithm, b"other bytes");
        let string = |checksum: &str| format!(r#"type="String" {checksum}"#);
        let got = fetch_under(
            attached_unit(&string(&right), "", &data),
            Limits::default(),
            "P",
        )
        .unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(got.as_slice(), data.as_slice(), "{what}");
        unit_fails(
            attached_unit(&string(&wrong), "", &data),
            Limits::default(),
            "ChecksumMismatch",
            &what,
        );
        unit_fails(
            attached_unit(
                &string(&checksum_attr(algorithm, &garbage)),
                r#"compression="zlib:48""#,
                &garbage,
            ),
            Limits::default(),
            "Malformed",
            &format!("{what}, a right digest over a stream that does not decompress"),
        );
        unit_fails(
            attached_unit(&string(&wrong), r#"compression="zlib:48""#, &garbage),
            Limits::default(),
            "ChecksumMismatch",
            &format!("{what}, a wrong digest over the same stream"),
        );
        let stored = zlib(&data);
        let got = fetch_under(
            attached_unit(
                &string(&checksum_attr(algorithm, &stored)),
                r#"compression="zlib:48""#,
                &stored,
            ),
            Limits::default(),
            "P",
        )
        .unwrap_or_else(|e| panic!("{what}, a digest of the stored bytes: {e}"));
        assert_eq!(got.as_slice(), data.as_slice(), "{what}");
        unit_fails(
            attached_unit(
                &string(&checksum_attr(algorithm, &data)),
                r#"compression="zlib:48""#,
                &stored,
            ),
            Limits::default(),
            "ChecksumMismatch",
            &format!("{what}, a digest of the decompressed bytes"),
        );
    }
}

// ------------------------------------------------------------------ the caps

/// Criterion *Both caps trip, in both directions*: `property_block_bytes` refuses a block whose
/// stored or decoded size is one byte over and admits one at exactly the cap, on each size; the
/// same fetch that trips under the lowered value reads under a raised one.
#[test]
fn the_per_block_cap_trips_in_both_directions() {
    let data = payload();
    // Stored larger than decoded: a zstd frame of raw blocks is longer than its data.
    let longer = zstd_raw(&data);
    // Decoded larger than stored.
    let shorter = zlib(&data);
    assert!(longer.len() > 48 && shorter.len() < 48);
    for form in Held::ALL {
        for (what, children, size) in [
            (
                "uncompressed",
                p(form, r#"type="String""#, "", "", &data),
                48,
            ),
            (
                "stored larger",
                p(
                    form,
                    r#"type="String""#,
                    "",
                    r#"compression="zstd:48""#,
                    &longer,
                ),
                longer.len() as u64,
            ),
            (
                "decoded larger",
                p(
                    form,
                    r#"type="String""#,
                    "",
                    r#"compression="zlib:48""#,
                    &shorter,
                ),
                48,
            ),
        ] {
            let what = format!("{form:?}, {what}");
            fetch_fails(
                &children,
                Limits::default().with_property_block_bytes(size - 1),
                "P",
                "LimitExceeded",
                &what,
            );
            for cap in [size, size + 1, u64::MAX] {
                let got = fetch_under(
                    unit(&children),
                    Limits::default().with_property_block_bytes(cap),
                    "P",
                )
                .unwrap_or_else(|e| panic!("{what}, cap {cap}: {e}"));
                assert_eq!(got.as_slice(), data.as_slice(), "{what}, cap {cap}");
            }
        }
    }
}

/// The property-block caps are separate from the image caps: a block larger than
/// `materialized_bytes` and `decoded_output_bytes` reads within `property_block_bytes`, and
/// raising both image caps does not raise what a property block may hold.
#[test]
fn the_image_caps_do_not_govern_a_property_block() {
    let data = payload();
    let children = p(
        Held::InlineBase64,
        r#"type="String""#,
        "",
        r#"compression="zlib:48""#,
        &zlib(&data),
    );
    let tight_images = Limits::default()
        .with_materialized_bytes(8)
        .with_decoded_output_bytes(8);
    assert_eq!(
        fetch_under(unit(&children), tight_images, "P")
            .expect("within the property cap")
            .as_slice(),
        data.as_slice()
    );
    let raised_images = Limits::default()
        .with_materialized_bytes(u64::MAX)
        .with_decoded_output_bytes(u64::MAX)
        .with_property_block_bytes(47);
    fetch_fails(
        &children,
        raised_images,
        "P",
        "LimitExceeded",
        "raised image caps",
    );
}

/// Criterion *Both caps trip, in both directions*: the total trips across repeated fetches of one
/// block and reads under a raised value, and each fetch is charged the larger of its stored and
/// decoded sizes.
#[test]
fn the_total_trips_across_repeated_fetches_of_one_block() {
    let data = payload();
    for form in Held::ALL {
        for (what, children, charge) in [
            (
                "uncompressed",
                p(form, r#"type="String""#, "", "", &data),
                48u64,
            ),
            (
                "decoded larger",
                p(
                    form,
                    r#"type="String""#,
                    "",
                    r#"compression="zlib:48""#,
                    &zlib(&data),
                ),
                48,
            ),
            (
                "stored larger",
                p(
                    form,
                    r#"type="String""#,
                    "",
                    r#"compression="zstd:48""#,
                    &zstd_raw(&data),
                ),
                zstd_raw(&data).len() as u64,
            ),
        ] {
            let what = format!("{form:?}, {what}");
            // Three fetches fit exactly; a fourth does not.
            let (mut reader, header) = reader_under(
                unit(&children),
                Limits::default().with_property_blocks_total_bytes(3 * charge),
            );
            for n in 0..3 {
                assert_eq!(
                    reader
                        .read_property_block(block(&header, "P"))
                        .unwrap_or_else(|e| panic!("{what}, fetch {n}: {e}"))
                        .as_slice(),
                    data.as_slice()
                );
            }
            let err = reader
                .read_property_block(block(&header, "P"))
                .expect_err("the fourth fetch");
            assert_eq!(kind(&err), "LimitExceeded", "{what}: {err}");
            // A refused fetch is not charged, so the next is refused for the same reason and
            // nothing else of the reader moves.
            assert_eq!(
                kind(
                    &reader
                        .read_property_block(block(&header, "P"))
                        .expect_err("again")
                ),
                "LimitExceeded"
            );
            reader.read_image().expect("the image decodes");

            // One byte short of a single charge refuses the first fetch: the charge is the
            // larger size, not the stored one alone.
            let (mut reader, header) = reader_under(
                unit(&children),
                Limits::default().with_property_blocks_total_bytes(charge - 1),
            );
            assert_eq!(
                kind(
                    &reader
                        .read_property_block(block(&header, "P"))
                        .expect_err(&what)
                ),
                "LimitExceeded"
            );

            // Raised, the same fetches read.
            let (mut reader, header) = reader_under(
                unit(&children),
                Limits::default().with_property_blocks_total_bytes(u64::MAX),
            );
            for _ in 0..8 {
                reader
                    .read_property_block(block(&header, "P"))
                    .expect(&what);
            }
        }
    }
}

/// Criterion *Both caps trip, in both directions*: the total trips across fetches through
/// references, many in-image `<Reference>` elements pointing at one root-level property, each
/// occurrence one description and each fetch of it one charge.
#[test]
fn the_total_trips_across_fetches_through_references() {
    let refs = r#"<Reference ref="p"/>"#.repeat(8);
    let bytes = Unit::new()
        .xml(&format!(
            r#"<Property uid="p" id="P" type="UI8Vector" length="4" location="inline:hex">01020304</Property>{}"#,
            ""
        ))
        .attached(&format!("<Image {IMAGE} {{loc}}>{refs}</Image>"), le_u16(&samples()))
        .build();
    let (mut reader, header) = reader_under(
        bytes,
        Limits::default().with_property_blocks_total_bytes(4 * 5),
    );
    let occurrences: Vec<&PropertyBlock> = header
        .properties()
        .iter()
        .filter_map(|p| p.value().as_block())
        .collect();
    assert_eq!(occurrences.len(), 8, "one property per reference");
    for (n, occurrence) in occurrences.iter().enumerate() {
        let got = reader.read_property_block(occurrence);
        match n {
            0..5 => assert_eq!(got.expect("within the total").as_slice(), [1, 2, 3, 4]),
            _ => assert_eq!(
                kind(&got.expect_err("past the total")),
                "LimitExceeded",
                "occurrence {n}"
            ),
        }
    }
}

/// Criterion *Both caps trip, in both directions*: the total counts a fetch that failed after
/// being admitted. A block that fails its decompression, and one that fails its digest, consume
/// their charge, so a later fetch the total would have admitted trips it.
#[test]
fn the_total_counts_a_fetch_that_failed_after_admission() {
    let data = payload();
    let good = stored_element(Held::InlineHex, r#"id="Good" type="String""#, "", &data);
    #[allow(unused_mut)]
    let mut failing = vec![
        (
            "a decompression that fails",
            p(
                Held::EmbeddedBase64,
                r#"type="String""#,
                "",
                r#"compression="zlib:48""#,
                &[0xff; 12],
            ),
            "Malformed",
        ),
        (
            "text with a character outside the alphabet",
            element(
                Held::InlineBase64,
                r#"id="P" type="String""#,
                "",
                &"QU*D".repeat(16),
            ),
            "Malformed",
        ),
    ];
    #[cfg(feature = "checksum")]
    failing.push((
        "a digest that does not match",
        p(
            Held::InlineHex,
            r#"type="String""#,
            &common::xisf::checksum_attr("sha-256", b"x"),
            "",
            &data,
        ),
        "ChecksumMismatch",
    ));
    for (what, bad, class) in failing {
        let (mut reader, header) = reader_under(
            unit(&(bad + &good)),
            Limits::default().with_property_blocks_total_bytes(48),
        );
        assert_eq!(
            kind(
                &reader
                    .read_property_block(block(&header, "P"))
                    .expect_err(what)
            ),
            class,
            "{what}"
        );
        assert_eq!(
            kind(
                &reader
                    .read_property_block(block(&header, "Good"))
                    .expect_err(what)
            ),
            "LimitExceeded",
            "{what}: the failed fetch was charged"
        );
    }
}

/// A fetch refused before admission (validation steps 1 to 5) charges nothing: under a total
/// equal to one block's charge, that block reads after each kind of refusal.
#[test]
fn a_fetch_refused_before_admission_charges_nothing() {
    let data = payload();
    let good = stored_element(Held::InlineHex, r#"id="Good" type="String""#, "", &data);
    let refused = [
        (
            "step 2, a malformed attribute",
            p(
                Held::InlineHex,
                r#"type="String""#,
                "",
                r#"compression="zlib:x""#,
                &data,
            ),
        ),
        (
            "step 2, an unknown codec",
            p(
                Held::InlineHex,
                r#"type="String""#,
                "",
                r#"compression="brotli:48""#,
                &data,
            ),
        ),
        (
            "step 3, no whole number of bytes",
            element(Held::InlineHex, r#"id="P" type="String""#, "", "abc"),
        ),
        (
            "step 3, the dimensions",
            p(
                Held::EmbeddedHex,
                r#"type="F64Vector" length="6""#,
                "",
                "",
                &data[1..],
            ),
        ),
        (
            "step 4, the per-block cap",
            p(Held::EmbeddedBase64, r#"type="String""#, "", "", &[0; 49]),
        ),
    ];
    for (what, bad) in refused {
        let bytes = unit(&(bad + &good));
        let limits = Limits::default()
            .with_property_blocks_total_bytes(48)
            .with_property_block_bytes(48);
        let (mut reader, header) = reader_under(bytes.clone(), limits);
        reader
            .read_property_block(block(&header, "P"))
            .expect_err(what);
        reader
            .read_property_block(block(&header, "P"))
            .expect_err(what);
        assert_eq!(
            reader
                .read_property_block(block(&header, "Good"))
                .unwrap_or_else(|e| panic!("{what}: {e}"))
                .as_slice(),
            data.as_slice()
        );
    }
    // Step 1: another reader's description, of the same block.
    let bytes = unit(&good);
    let limits = Limits::default().with_property_blocks_total_bytes(48);
    let (_one, header_one) = reader_under(bytes.clone(), limits);
    let (mut two, header_two) = reader_under(bytes, limits);
    two.read_property_block(block(&header_one, "Good"))
        .expect_err("another reader's");
    two.read_property_block(block(&header_two, "Good"))
        .expect("its own, uncharged by the refusal");
}
