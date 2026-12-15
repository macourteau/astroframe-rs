//! The XISF header as the writer renders it (§ Writing XISF → The XML header), and the one
//! function that resolves a layout (§ Writing XISF → File layout).
//!
//! The plan resolves a [`Header`]: what each element of the unit states, judged. One walk over
//! it, in the emitter's order and with its escaping, serves both passes, so the two cannot come
//! to disagree about anything but the positions. [`Header::length`] counts what the rendering
//! holds: its bytes with the digits of every attachment position left out (the `F` of the
//! layout), the attachments, the elements, and the longest attribute value after escaping. A
//! value a header written last does not know yet is counted at its widest: a stored size at the
//! digits of the uncompressed one, a subblock's stored length at the digits of its uncompressed
//! one, and an embedded or inline block's text at the encoding of its uncompressed bytes.
//! [`Header::render`] writes the bytes of a header written at open, every position resolved.
//!
//! Each function here is total. The plan judges every text it hands over, so nothing here
//! refuses, and no entry point takes markup: every caller text goes through the escaper.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;
use std::time::SystemTime;

use super::wire::{self, element};
use crate::header::{ImageType, Orientation};
use crate::keyword_text::escape;
use crate::metadata::{
    BlockBytes, Cfa, Keyword, Property, PropertyType, Resolution, ResolutionUnit, ValueKind,
};

/// The emitter's nesting depth: the root, `Image` or `Metadata`, `Property`, `Data`.
pub(crate) const DEPTH: u32 = 4;

/// The emitter's widest element: an `Image` with every attribute of § Writing XISF → Image
/// attributes, its block's four among them.
pub(crate) const WIDEST: u32 = 15;

/// The prolog, exactly as §9.5 gives it, with the line feed after it.
const DECLARATION: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";

/// The root's attributes, the namespace and schema attributes of §9.5 in its order. Emitted
/// as attributes rather than as markup, so that the widest value step 6c measures counts the
/// schema location, 70 bytes, the widest of a header holding no wider caller text.
const ROOT_ATTRIBUTES: [(&str, &str); 4] = [
    ("version", "1.0"),
    ("xmlns", "http://www.pixinsight.com/xisf"),
    ("xmlns:xsi", "http://www.w3.org/2001/XMLSchema-instance"),
    (
        "xsi:schemaLocation",
        "http://www.pixinsight.com/xisf http://pixinsight.com/xisf/xisf-1.0.xsd",
    ),
];

/// The root's start tag as [`ROOT_ATTRIBUTES`] renders it, which the tests hold the header to.
#[cfg(test)]
const ROOT: &str = "<xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\" \
    xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
    xsi:schemaLocation=\"http://www.pixinsight.com/xisf \
    http://pixinsight.com/xisf/xisf-1.0.xsd\">";

/// The text `XISF:CreationTime` is counted at: every time of the years 0000 to 9999 is twenty
/// bytes, so the count is exact.
const ANY_TIME: &str = "0000-01-01T00:00:00Z";

/// The bytes of `text` as an attribute value: `&`, `<`, `>` and `"` as references, and tab,
/// line feed and carriage return as character references, which survive the normalization of
/// XML 1.0 §3.3.3.
pub(crate) fn attribute_bytes(text: &str) -> u64 {
    text.bytes()
        .map(|b| attribute_reference(b).map_or(1, |r| r.len() as u64))
        .sum()
}

/// The bytes of `text` as character data: `&`, `<` and `>` as references, and the carriage
/// return as one, since XML 1.0 §2.11 folds a literal one into a line feed.
pub(crate) fn data_bytes(text: &str) -> u64 {
    text.bytes()
        .map(|b| data_reference(b).map_or(1, |r| r.len() as u64))
        .sum()
}

/// What a byte of an attribute value is written as, when it is not written as itself. Each
/// is ASCII, so a byte of a multi-byte UTF-8 sequence is never one.
fn attribute_reference(b: u8) -> Option<&'static str> {
    Some(match b {
        b'&' => "&amp;",
        b'<' => "&lt;",
        b'>' => "&gt;",
        b'"' => "&quot;",
        b'\t' => "&#9;",
        b'\n' => "&#10;",
        b'\r' => "&#13;",
        _ => return None,
    })
}

/// What a byte of character data is written as, when it is not written as itself: `>` too, so
/// `]]>` never appears, and tab and line feed literally, since §11.1.6 makes them the value.
fn data_reference(b: u8) -> Option<&'static str> {
    Some(match b {
        b'&' => "&amp;",
        b'<' => "&lt;",
        b'>' => "&gt;",
        b'\r' => "&#13;",
        _ => return None,
    })
}

/// `text` into `out`, each byte `reference` names written as its reference.
fn escaped(out: &mut Vec<u8>, text: &str, reference: fn(u8) -> Option<&'static str>) {
    let bytes = text.as_bytes();
    let mut from = 0;
    for (at, &b) in bytes.iter().enumerate() {
        if let Some(r) = reference(b) {
            out.extend_from_slice(&bytes[from..at]);
            out.extend_from_slice(r.as_bytes());
            from = at + 1;
        }
    }
    out.extend_from_slice(&bytes[from..]);
}

/// The decimal digits of `n`.
pub(crate) fn digits(n: u64) -> u64 {
    u64::from(n.checked_ilog10().unwrap_or(0)) + 1
}

/// The text of a float: the shortest that parses back to the same `f64`, in `Display` form for
/// zero and for a magnitude in `[1e-5, 1e17)` and in `LowerExp` form otherwise. A non-finite
/// value, which only `Lenient` writes, is the spelling whose parsed bits are the value's.
pub(crate) fn float(x: f64) -> String {
    if x.is_nan() {
        return if x.is_sign_negative() { "-nan" } else { "NaN" }.to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "+Inf" } else { "-Inf" }.to_owned();
    }
    let magnitude = x.abs();
    if x == 0.0 || (1e-5..1e17).contains(&magnitude) {
        format!("{x}")
    } else {
        format!("{x:e}")
    }
}

/// A keyword's `value` attribute: a character string between quotes through the quoting
/// routine the FITS writer uses, commentary empty, any other value as stated.
pub(crate) fn keyword_value(keyword: &Keyword) -> Cow<'_, str> {
    match keyword.value_kind() {
        ValueKind::CharacterString => Cow::Owned(format!("'{}'", escape(keyword.value()))),
        ValueKind::Commentary => Cow::Borrowed(""),
        ValueKind::Other => Cow::Borrowed(keyword.value()),
    }
}

/// Seconds from 0000-01-01T00:00:00Z to the Unix epoch, in the proleptic Gregorian calendar.
const YEAR_0000_TO_EPOCH: i64 = 62_167_219_200;
/// Seconds from the Unix epoch to 10000-01-01T00:00:00Z.
const EPOCH_TO_YEAR_10000: i64 = 253_402_300_800;

/// `XISF:CreationTime`'s text: `time` as `YYYY-MM-DDThh:mm:ssZ` in UTC, the seconds truncated
/// (§8.4.4.4). A time outside the years 0000 to 9999, which only a clock can give since the plan
/// refuses a stated one, is the nearer end of that range.
pub(crate) fn time_point(time: SystemTime) -> String {
    let seconds = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_secs()).unwrap_or(i64::MAX),
        // Truncation is toward the earlier second: half a second before the epoch is
        // 23:59:59 of the day before.
        Err(before) => {
            let before = before.duration();
            let whole = i64::try_from(before.as_secs()).unwrap_or(i64::MAX);
            let part = i64::from(before.subsec_nanos() > 0);
            whole.saturating_add(part).saturating_neg()
        }
    };
    let since_0000 = seconds
        .clamp(-YEAR_0000_TO_EPOCH, EPOCH_TO_YEAR_10000 - 1)
        .saturating_add(YEAR_0000_TO_EPOCH);
    let (days, second) = (since_0000 / 86_400, since_0000 % 86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        second / 3600,
        second % 3600 / 60,
        second % 60
    )
}

/// The date `days` after 0000-01-01 in the proleptic Gregorian calendar, in which year 0 is a
/// leap year: whole 400-year cycles of 146,097 days, then the years of the cycle, then the
/// months of the year.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let leap = |y: i64| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let mut year = 400 * (days / 146_097);
    let mut days = days % 146_097;
    loop {
        let length = if leap(year) { 366 } else { 365 };
        if days < length {
            break;
        }
        days -= length;
        year += 1;
    }
    let february = if leap(year) { 29 } else { 28 };
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    (year, month, days + 1)
}

/// The text a block takes in the header: Base64 with padding, or lowercase Base16.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    Base64,
    Base16,
}

impl Encoding {
    /// The text of `bytes` bytes, or `None` when it does not compute.
    pub(crate) fn text(self, bytes: u64) -> Option<u64> {
        match self {
            Encoding::Base64 => bytes.div_ceil(3).checked_mul(4),
            Encoding::Base16 => bytes.checked_mul(2),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Encoding::Base64 => wire::encoding::BASE64,
            Encoding::Base16 => wire::encoding::BASE16,
        }
    }
}

/// Where a block is stored (§10.3).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Location {
    /// `attachment:position:size`.
    Attachment,
    /// `embedded`, the text in a child `Data` element.
    Embedded(Encoding),
    /// `inline:base64` or `inline:hex`, the text as the element's character data.
    Inline(Encoding),
}

/// A block's stored form, as far as its attributes and text show it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stored {
    pub(crate) location: Location,
    /// The block's bytes before compression.
    pub(crate) bytes: u64,
    /// The codec's name, whether the block is shuffled (the name then carries the `+sh`
    /// suffix), and the item size when shuffled.
    pub(crate) codec: Option<(&'static str, bool, Option<u8>)>,
    /// The subblock size when the block is split into more than one.
    pub(crate) subblock: Option<u64>,
    /// The digest's algorithm name and the length of its Base16 text.
    pub(crate) checksum: Option<(&'static str, u64)>,
}

/// What a block's bytes decided once it was stored, pixel or property: its stored size,
/// whether it is stored with its `compression` attribute, and each subblock's stored and
/// uncompressed length; and, for an embedded or inline block, the stored bytes its text
/// encodes. An unshuffled block that did not shrink is stored plain, without one; a shuffled
/// block keeps it whatever its subblocks became.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Decided<'a> {
    pub(crate) size: u64,
    pub(crate) coded: bool,
    /// The block's digest as lowercase Base16, when its element carries a `checksum`.
    pub(crate) digest: Option<&'a str>,
    /// The `c,u` pair of each subblock, in order; one pair for a block of one subblock.
    pub(crate) subblocks: &'a [(u64, u64)],
    /// What an embedded or inline block's text encodes.
    pub(crate) text: Text<'a>,
}

/// The stored bytes a block's text encodes.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Text<'a> {
    /// The stored subblocks, in order. Empty for an attached block, and for a header rendered
    /// to be measured without its text.
    Segments(&'a [Vec<u8>]),
    /// A block stored as it is: a property block under no codec, encoded from the
    /// description's own bytes, which are never copied.
    Bytes(&'a [u8]),
}

/// What the stored blocks of a unit decided, each list in file order: every property block,
/// inline, embedded or attached, in the order of [`Header::property_blocks`], then each image's
/// pixel block. A block with no entry renders as the plan states it, uncompressed, with no
/// digest and no text.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Blocks<'a> {
    pub(crate) properties: &'a [Decided<'a>],
    pub(crate) pixels: &'a [Decided<'a>],
}

/// The generated properties a unit's stored blocks decide.
pub(crate) const COMPRESSION_CODECS: &str = "XISF:CompressionCodecs";
pub(crate) const COMPRESSION_LEVEL: &str = "XISF:CompressionLevel";

// ------------------------------------------------------------------ the resolved header

/// The header as the plan resolved it: what each element states, every item judged.
#[derive(Clone, Debug)]
pub(crate) struct Header {
    /// `WriteOptions::creation_time`; `None` when the opener reads the clock.
    pub(crate) time: Option<SystemTime>,
    /// The generated `Metadata` properties, in table order.
    pub(crate) generated: Vec<Generated>,
    /// `Document::properties`, as written under `Metadata`.
    pub(crate) metadata: Vec<PropertyItem>,
    /// The document keywords, written under every image after its own.
    pub(crate) document_keywords: Vec<KeywordItem>,
    pub(crate) images: Vec<ImageItem>,
    /// `F` as the plan counted it, [`Header::length`]'s bytes: the opener lays the unit out
    /// from this, and checks the rendering against the layout.
    pub(crate) counted: u64,
}

/// A generated `Metadata` property: its identifier, its type name and its value.
#[derive(Clone, Debug)]
pub(crate) struct Generated {
    pub(crate) id: &'static str,
    pub(crate) type_name: &'static str,
    pub(crate) value: GeneratedValue,
}

#[derive(Clone, Debug)]
pub(crate) enum GeneratedValue {
    /// `XISF:CreationTime`, which the opener fixes.
    CreationTime,
    Text(Cow<'static, str>),
}

/// A keyword as written, and whether its comment is.
#[derive(Clone, Debug)]
pub(crate) struct KeywordItem {
    pub(crate) keyword: Keyword,
    pub(crate) comment: bool,
}

/// A property as written, and whether its comment is.
#[derive(Clone, Debug)]
pub(crate) struct PropertyItem {
    pub(crate) property: Property,
    pub(crate) comment: bool,
    pub(crate) value: ItemValue,
}

/// How a property's value is written.
#[derive(Clone, Debug)]
pub(crate) enum ItemValue {
    /// Its text: a `String` as character data, any other type in its `value` attribute.
    Text,
    /// Its bytes, as a block of the dimensions and byte order stated.
    Block {
        stored: Stored,
        dimensions: Dimensions,
        big_endian: bool,
        /// The compression the block is stored under, as the plan resolved it: the codec and
        /// level in force, unshuffled, with an unshuffled block's subblock size. `None` for an
        /// empty block, and when the options compress nothing.
        coding: Option<crate::write::Compression>,
        /// The block's bytes, the description's own, shared.
        bytes: BlockBytes,
    },
}

/// The dimension attributes of a block-valued property.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Dimensions {
    None,
    Vector(u64),
    Matrix(u64, u64),
}

/// An image as written: its attributes, its pixel block, and its children.
#[derive(Clone, Debug)]
pub(crate) struct ImageItem {
    pub(crate) attributes: ImageText,
    pub(crate) block: Stored,
    pub(crate) keywords: Vec<KeywordItem>,
    pub(crate) properties: Vec<PropertyItem>,
    pub(crate) cfa: Option<Cfa>,
    /// A resolution that differs from 72 by 72 per inch.
    pub(crate) resolution: Option<Resolution>,
    /// A display function that differs from the identity: `m`, `s`, `h`, `l` and `r`. Boxed,
    /// since few images carry one and a plan holds an item per image.
    pub(crate) display_function: Option<Box<DisplayParameters>>,
}

/// A `DisplayFunction`'s five parameter vectors `m`, `s`, `h`, `l` and `r`, each of the red or
/// gray, green, blue and lightness values.
pub(crate) type DisplayParameters = [[f64; 4]; 5];

/// An image's attributes before its block's, each `None` where it is not written.
#[derive(Clone, Debug)]
pub(crate) struct ImageText {
    pub(crate) geometry: (u32, u32, u32),
    pub(crate) sample_format: &'static str,
    pub(crate) bounds: Option<(f64, f64)>,
    pub(crate) color_space: Option<&'static str>,
    pub(crate) pixel_storage: Option<&'static str>,
    pub(crate) image_type: Option<ImageType>,
    pub(crate) offset: Option<f64>,
    pub(crate) orientation: Option<Orientation>,
    pub(crate) id: Option<Arc<str>>,
    pub(crate) uuid: Option<Arc<str>>,
    pub(crate) big_endian: bool,
}

/// The 16 bytes before the header (§9.2), appended to `out`: the signature, the header's length
/// in `length` as a little-endian `u32`, and the four reserved bytes, zero.
pub(crate) fn preamble(length: u32, out: &mut Vec<u8>) {
    out.extend_from_slice(b"XISF0100");
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
}

impl Header {
    /// What rendering the header takes, counted.
    pub(crate) fn length(&self) -> Length {
        let mut length = Length::default();
        walk(self, ANY_TIME, &mut length);
        length
    }

    /// The stored size of every attached block, in file order: the property blocks of
    /// `Metadata`, then each image's, then the pixel blocks.
    pub(crate) fn attachments(&self) -> Vec<u64> {
        let pixels = self.images.iter().map(|image| &image.block);
        self.property_blocks()
            .map(|(stored, _, _)| stored)
            .chain(pixels)
            .filter(|stored| matches!(stored.location, Location::Attachment))
            .map(|stored| stored.bytes)
            .collect()
    }

    /// Every block a property stores, in file order: its stored form, the compression it is
    /// stored under, and its bytes.
    pub(crate) fn property_blocks(
        &self,
    ) -> impl Iterator<Item = (&Stored, Option<crate::write::Compression>, &BlockBytes)> {
        let images = self.images.iter().flat_map(|image| &image.properties);
        self.metadata
            .iter()
            .chain(images)
            .filter_map(|p| match &p.value {
                ItemValue::Block {
                    stored,
                    coding,
                    bytes,
                    ..
                } => Some((stored, *coding, bytes)),
                ItemValue::Text => None,
            })
    }

    /// The header, appended to `out`: `XISF:CreationTime` as `time`, and the attached blocks at
    /// `positions`, in the file order of [`attachments`](Self::attachments). `decided` holds
    /// what each block's bytes decided: its stored size, its `compression`, its digest and,
    /// inline or embedded, the stored bytes its text encodes. A header written at open has no
    /// pixel block's, its blocks being uncompressed and undigested, and every property block's
    /// as it is, the openers admitting no unit whose blocks carry a digest or a codec on that
    /// path, nor one whose pixel blocks are embedded.
    pub(crate) fn render(
        &self,
        time: SystemTime,
        positions: &[u64],
        decided: Blocks<'_>,
        out: &mut Vec<u8>,
    ) {
        let properties = self
            .property_blocks()
            .filter(|(stored, _, _)| matches!(stored.location, Location::Attachment))
            .count();
        let mut render = Render {
            out,
            positions,
            property: 0,
            pixel: properties,
            decided,
            image: 0,
            block: None,
            property_block: 0,
            property_decided: None,
        };
        walk(self, &time_point(time), &mut render);
    }

    /// `XISF:CompressionCodecs` and `XISF:CompressionLevel` as the stored blocks `decided`
    /// state them: the distinct spellings of the blocks stored with a `compression` attribute,
    /// in order of first use in the file, property blocks first, and neither property when no
    /// block is.
    pub(crate) fn settle_codecs(&mut self, decided: Blocks<'_>) {
        let mut spellings: Vec<String> = Vec::new();
        let properties = self.property_blocks().map(|(stored, _, _)| stored);
        let blocks = properties.zip(decided.properties).chain(
            self.images
                .iter()
                .map(|image| &image.block)
                .zip(decided.pixels),
        );
        for (stored, d) in blocks {
            if let (Some((name, shuffled, _)), true) = (stored.codec, d.coded) {
                let suffix = if shuffled { wire::codec::SHUFFLED } else { "" };
                let spelling = format!("{name}{suffix}");
                if !spellings.contains(&spelling) {
                    spellings.push(spelling);
                }
            }
        }
        if spellings.is_empty() {
            self.generated
                .retain(|g| g.id != COMPRESSION_CODECS && g.id != COMPRESSION_LEVEL);
            return;
        }
        for g in &mut self.generated {
            if g.id == COMPRESSION_CODECS {
                g.value = GeneratedValue::Text(Cow::Owned(spellings.join(",")));
            }
        }
    }
}

// ------------------------------------------------------------------ the walk

/// What a pass does with the header's pieces. Every element shape is written once, over these.
/// The trait is private, so no entry point outside this file takes markup.
trait Emit {
    /// The writer's own markup: element names, punctuation, the prolog.
    fn markup(&mut self, text: &str);
    /// One element begins.
    fn element(&mut self);
    /// ` name="value"`, the value escaped as an attribute value.
    fn attribute(&mut self, name: &str, value: &str);
    /// ` name="'value'"`: a character string between quotes, each quote in it doubled, escaped
    /// as an attribute value. What [`keyword_value`] gives such a keyword, written without
    /// that copy of it, which for a value at the reader's cap is a mebibyte the writer would
    /// hold beside its header.
    fn quoted(&mut self, name: &str, value: &str);
    /// ` name="value"` for a value of numbers and separators, which no escape changes. Counted
    /// without being formatted, so that what a plan allocates does not depend on an image's
    /// dimensions.
    fn number(&mut self, name: &str, value: fmt::Arguments<'_>);
    /// Character data, escaped.
    fn data(&mut self, text: &str);
    /// ` location="attachment:position:size"`, for a pixel block or a property block.
    fn attachment(&mut self, size: u64, pixels: bool);
    /// An `Image` element begins: the pixel block the calls up to the next one name with
    /// `pixels` is its own.
    fn image(&mut self);
    /// A block-valued `Property` element begins: the property block the calls up to the next
    /// one name without `pixels` is its own.
    fn property_block(&mut self);
    /// `compression` and `subblocks`, whose stored lengths a block's bytes decide.
    fn coding(&mut self, stored: &Stored, pixels: bool);
    /// `checksum`, whose digest a block's bytes decide.
    fn checksum(&mut self, stored: &Stored, pixels: bool);
    /// An inline or embedded block's text.
    fn text(&mut self, encoding: Encoding, bytes: u64, pixels: bool);
    /// The document keywords under one image; `measured` is what they count to.
    fn shared_keywords(&mut self, list: &[KeywordItem], measured: &Length);
}

fn walk<E: Emit>(header: &Header, time: &str, e: &mut E) {
    let mut shared = Length::default();
    for keyword in &header.document_keywords {
        keyword_element(&mut shared, keyword);
    }
    e.markup(DECLARATION);
    e.element();
    e.markup("<");
    e.markup(element::ROOT);
    for (name, value) in ROOT_ATTRIBUTES {
        e.attribute(name, value);
    }
    e.markup(">");
    open(e, element::METADATA);
    e.markup(">");
    for g in &header.generated {
        let value = match &g.value {
            GeneratedValue::CreationTime => time,
            GeneratedValue::Text(text) => text,
        };
        open(e, element::PROPERTY);
        e.attribute("id", g.id);
        e.attribute("type", g.type_name);
        text_value(e, g.type_name == "String", value, None, None);
    }
    for property in &header.metadata {
        property_element(e, property);
    }
    end(e, element::METADATA);
    for image in &header.images {
        // The line feed between two children of the root.
        e.markup("\n");
        image_element(e, image, &header.document_keywords, &shared);
    }
    end(e, element::ROOT);
}

fn open<E: Emit>(e: &mut E, name: &str) {
    e.element();
    e.markup("<");
    e.markup(name);
}

fn end<E: Emit>(e: &mut E, name: &str) {
    e.markup("</");
    e.markup(name);
    e.markup(">");
}

/// One `FITSKeyword`: its three attributes, always present.
fn keyword_element<E: Emit>(e: &mut E, item: &KeywordItem) {
    let k = &item.keyword;
    open(e, element::FITS_KEYWORD);
    e.attribute("name", k.name());
    match k.value_kind() {
        ValueKind::CharacterString => e.quoted("value", k.value()),
        _ => e.attribute("value", &keyword_value(k)),
    }
    let comment = k.comment().filter(|_| item.comment).unwrap_or("");
    e.attribute("comment", comment);
    e.markup("/>");
}

/// A text value after `id` and `type`: a `String` as character data between a start tag and an
/// end tag, any other type in its `value` attribute.
fn text_value<E: Emit>(
    e: &mut E,
    string: bool,
    value: &str,
    format: Option<&str>,
    comment: Option<&str>,
) {
    if !string {
        e.attribute("value", value);
    }
    if let Some(format) = format {
        e.attribute("format", format);
    }
    if let Some(comment) = comment {
        e.attribute("comment", comment);
    }
    if string {
        e.markup(">");
        e.data(value);
        end(e, element::PROPERTY);
    } else {
        e.markup("/>");
    }
}

fn property_element<E: Emit>(e: &mut E, item: &PropertyItem) {
    let p = &item.property;
    let ty = PropertyType::classify(p.property_type().as_str());
    let comment = p.comment().filter(|_| item.comment);
    open(e, element::PROPERTY);
    e.attribute("id", p.id());
    e.attribute("type", ty.as_str());
    match &item.value {
        ItemValue::Text => {
            let value = p.value().as_str().unwrap_or("");
            text_value(e, ty == PropertyType::String, value, p.format(), comment);
        }
        ItemValue::Block {
            stored,
            dimensions,
            big_endian,
            coding: _,
            bytes: _,
        } => {
            e.property_block();
            if let Some(format) = p.format() {
                e.attribute("format", format);
            }
            if let Some(comment) = comment {
                e.attribute("comment", comment);
            }
            match *dimensions {
                Dimensions::None => {}
                Dimensions::Vector(length) => e.number("length", format_args!("{length}")),
                Dimensions::Matrix(rows, columns) => {
                    e.number("rows", format_args!("{rows}"));
                    e.number("columns", format_args!("{columns}"));
                }
            }
            if *big_endian {
                e.attribute("byteOrder", wire::byte_order::BIG);
            }
            block_tail(e, stored, false);
            match stored.location {
                Location::Attachment => e.markup("/>"),
                Location::Inline(encoding) => {
                    e.markup(">");
                    e.text(encoding, stored.bytes, false);
                    end(e, element::PROPERTY);
                }
                Location::Embedded(encoding) => {
                    e.markup(">");
                    data_element(e, stored, encoding, false);
                    end(e, element::PROPERTY);
                }
            }
        }
    }
}

/// A block's `location`, and, unless an embedded block's `Data` carries them, its
/// `compression` and `subblocks`; then its `checksum`. The tail of the start tag.
fn block_tail<E: Emit>(e: &mut E, stored: &Stored, pixels: bool) {
    match stored.location {
        Location::Attachment => e.attachment(stored.bytes, pixels),
        Location::Embedded(_) => e.attribute("location", wire::location::EMBEDDED),
        Location::Inline(encoding) => {
            let text = format!("{}{}", wire::location::INLINE, encoding.name());
            e.attribute("location", &text);
        }
    }
    if !matches!(stored.location, Location::Embedded(_)) {
        e.coding(stored, pixels);
    }
    e.checksum(stored, pixels);
}

/// An embedded block's `Data` child: its encoding, its compression attributes, its text.
/// `pixels`: the block is its image's pixel block.
fn data_element<E: Emit>(e: &mut E, stored: &Stored, encoding: Encoding, pixels: bool) {
    open(e, element::DATA);
    e.attribute("encoding", encoding.name());
    e.coding(stored, pixels);
    e.markup(">");
    e.text(encoding, stored.bytes, pixels);
    end(e, element::DATA);
}

fn image_element<E: Emit>(e: &mut E, image: &ImageItem, shared: &[KeywordItem], measured: &Length) {
    let a = &image.attributes;
    e.image();
    open(e, element::IMAGE);
    let (w, h, c) = a.geometry;
    e.number("geometry", format_args!("{w}:{h}:{c}"));
    e.attribute("sampleFormat", a.sample_format);
    if let Some((lo, hi)) = a.bounds {
        e.attribute("bounds", &format!("{}:{}", float(lo), float(hi)));
    }
    if let Some(color_space) = a.color_space {
        e.attribute("colorSpace", color_space);
    }
    if let Some(pixel_storage) = a.pixel_storage {
        e.attribute("pixelStorage", pixel_storage);
    }
    if let Some(image_type) = &a.image_type {
        e.attribute("imageType", image_type.as_str());
    }
    if let Some(offset) = a.offset {
        e.attribute("offset", &float(offset));
    }
    if let Some(orientation) = &a.orientation {
        e.attribute("orientation", orientation.as_str());
    }
    if let Some(id) = &a.id {
        e.attribute("id", id);
    }
    if let Some(uuid) = &a.uuid {
        e.attribute("uuid", uuid);
    }
    if a.big_endian {
        e.attribute("byteOrder", wire::byte_order::BIG);
    }
    block_tail(e, &image.block, true);
    e.markup(">");
    for keyword in &image.keywords {
        keyword_element(e, keyword);
    }
    e.shared_keywords(shared, measured);
    for property in &image.properties {
        property_element(e, property);
    }
    if let Some(cfa) = &image.cfa {
        open(e, element::COLOR_FILTER_ARRAY);
        e.attribute("pattern", cfa.pattern());
        e.number("width", format_args!("{}", cfa.width()));
        e.number("height", format_args!("{}", cfa.height()));
        if let Some(name) = cfa.name() {
            e.attribute("name", name);
        }
        e.markup("/>");
    }
    if let Some(r) = &image.resolution {
        open(e, element::RESOLUTION);
        e.attribute("horizontal", &float(r.horizontal));
        e.attribute("vertical", &float(r.vertical));
        // `inch` is the default, and is not written.
        if r.unit != ResolutionUnit::Inch {
            e.attribute("unit", r.unit.as_str());
        }
        e.markup("/>");
    }
    if let Some(parameters) = &image.display_function {
        open(e, element::DISPLAY_FUNCTION);
        for (name, values) in ["m", "s", "h", "l", "r"].into_iter().zip(parameters.iter()) {
            let text: Vec<String> = values.iter().map(|v| float(*v)).collect();
            e.attribute(name, &text.join(":"));
        }
        e.markup("/>");
    }
    if let Location::Embedded(encoding) = image.block.location {
        data_element(e, &image.block, encoding, true);
    }
    end(e, element::IMAGE);
}

// ------------------------------------------------------------------ the length pass

/// What rendering a header takes, counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Length {
    /// `F`: the rendered bytes, the digits of every attachment position left out.
    pub(crate) bytes: u64,
    /// `n`: the attached blocks.
    pub(crate) attachments: u64,
    /// The elements, the root included.
    pub(crate) elements: u64,
    /// The longest attribute value, after escaping.
    pub(crate) widest_value: u64,
    /// A count did not fit in a `u64`.
    pub(crate) overflowed: bool,
    /// `F` with the text of every inline and embedded block left out: the markup alone, which
    /// computes when only a block's text does not.
    pub(crate) markup: u64,
    /// The markup alone did not fit in a `u64`.
    pub(crate) markup_overflowed: bool,
}

impl Length {
    /// The upper bound on the header's length that `plan` uses, `F + 20n`, or `None` when it
    /// does not compute. A position is a `u64`, so it has at most twenty digits.
    pub(crate) fn bound(&self) -> Option<u64> {
        if self.overflowed {
            return None;
        }
        self.attachments
            .checked_mul(20)
            .and_then(|n| self.bytes.checked_add(n))
    }

    /// The upper bound with the text of every inline and embedded block left out, `None` when
    /// that does not compute. Step 5.4 measures each block's text against the cap from here.
    pub(crate) fn markup_bound(&self) -> Option<u64> {
        if self.markup_overflowed {
            return None;
        }
        self.attachments
            .checked_mul(20)
            .and_then(|n| self.markup.checked_add(n))
    }

    fn add(&mut self, bytes: u64) {
        self.add_text(bytes);
        match self.markup.checked_add(bytes) {
            Some(total) => self.markup = total,
            None => self.markup_overflowed = true,
        }
    }

    /// Bytes of a block's text, which the markup leaves out.
    fn add_text(&mut self, bytes: u64) {
        match self.bytes.checked_add(bytes) {
            Some(total) => self.bytes = total,
            None => self.overflowed = true,
        }
    }

    /// ` name="value"`, the value `len` bytes after escaping.
    fn attribute_len(&mut self, name: &str, len: u64) {
        self.widest_value = self.widest_value.max(len);
        self.add(name.len() as u64 + 4);
        self.add(len);
    }

    /// `other`'s counts, `times` over.
    fn repeat(&mut self, other: &Length, times: u64) {
        match other.bytes.checked_mul(times) {
            Some(bytes) => self.add_text(bytes),
            None => self.overflowed = true,
        }
        match other
            .markup
            .checked_mul(times)
            .and_then(|m| self.markup.checked_add(m))
        {
            Some(total) => self.markup = total,
            None => self.markup_overflowed = true,
        }
        self.markup_overflowed |= other.markup_overflowed;
        self.elements = self
            .elements
            .saturating_add(other.elements.saturating_mul(times));
        self.attachments = self
            .attachments
            .saturating_add(other.attachments.saturating_mul(times));
        if times > 0 {
            self.widest_value = self.widest_value.max(other.widest_value);
        }
        self.overflowed |= other.overflowed;
    }
}

impl Emit for Length {
    fn markup(&mut self, text: &str) {
        self.add(text.len() as u64);
    }

    fn element(&mut self) {
        self.elements = self.elements.saturating_add(1);
    }

    fn attribute(&mut self, name: &str, value: &str) {
        self.attribute_len(name, attribute_bytes(value));
    }

    fn quoted(&mut self, name: &str, value: &str) {
        // A quote is no attribute reference, so each doubled one adds one byte.
        let quotes = value.bytes().filter(|&b| b == b'\'').count() as u64;
        self.attribute_len(name, 2 + quotes + attribute_bytes(value));
    }

    fn number(&mut self, name: &str, value: fmt::Arguments<'_>) {
        struct Count(u64);
        impl fmt::Write for Count {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                self.0 += s.len() as u64;
                Ok(())
            }
        }
        let mut count = Count(0);
        // Counting never fails.
        let _ = fmt::write(&mut count, value);
        self.attribute_len(name, count.0);
    }

    fn data(&mut self, text: &str) {
        self.add(data_bytes(text));
    }

    fn attachment(&mut self, size: u64, _pixels: bool) {
        self.attachments = self.attachments.saturating_add(1);
        // `attachment:` and the colon before the size; the position's digits are the
        // layout's, and the size is at most the digits of the uncompressed one.
        let prefix = wire::location::ATTACHMENT.len() as u64;
        self.attribute_len("location", prefix + 1 + digits(size));
    }

    fn image(&mut self) {}

    fn property_block(&mut self) {}

    fn coding(&mut self, stored: &Stored, _pixels: bool) {
        let Some((codec, shuffled, item)) = stored.codec else {
            return;
        };
        let suffix = if shuffled {
            wire::codec::SHUFFLED.len()
        } else {
            0
        };
        let item = item.map_or(0, |i| 1 + digits(i.into()));
        self.attribute_len(
            "compression",
            (codec.len() + suffix) as u64 + 1 + digits(stored.bytes) + item,
        );
        if let Some(size) = stored.subblock.filter(|&n| n > 0 && n < stored.bytes) {
            // Every pair is `c,u`, with `c` at most the digits of `u`, joined by colons.
            let whole = stored.bytes / size;
            let last = stored.bytes % size;
            let pair = |u: u64| 2 * digits(u) + 1;
            let mut len = whole.saturating_mul(pair(size));
            let mut count = whole;
            if last > 0 {
                len = len.saturating_add(pair(last));
                count += 1;
            }
            if len == u64::MAX {
                self.overflowed = true;
            }
            self.attribute_len("subblocks", len.saturating_add(count - 1));
        }
    }

    fn checksum(&mut self, stored: &Stored, _pixels: bool) {
        if let Some((name, hex)) = stored.checksum {
            self.attribute_len("checksum", name.len() as u64 + 1 + hex);
        }
    }

    fn text(&mut self, encoding: Encoding, bytes: u64, _pixels: bool) {
        match encoding.text(bytes) {
            Some(len) => self.add_text(len),
            None => self.overflowed = true,
        }
    }

    /// Counted once by the walk, and added under every image: what the plan counts stays
    /// linear in what was described, however many images repeat the list.
    fn shared_keywords(&mut self, _list: &[KeywordItem], measured: &Length) {
        self.repeat(measured, 1);
    }
}

// ------------------------------------------------------------------ the byte pass

/// The bytes of a header.
struct Render<'a> {
    out: &'a mut Vec<u8>,
    /// The attached blocks' positions, in file order.
    positions: &'a [u64],
    /// The next property block's index into `positions`, and the next pixel block's, which
    /// follow every property block.
    property: usize,
    pixel: usize,
    /// What each block's bytes decided, in order.
    decided: Blocks<'a>,
    /// The next `Image` element's index into the pixel blocks' list.
    image: usize,
    /// What the pixel block of the `Image` element being written decided.
    block: Option<Decided<'a>>,
    /// The next block-valued `Property` element's index into the property blocks' list.
    property_block: usize,
    /// What the block of the `Property` element being written decided.
    property_decided: Option<Decided<'a>>,
}

impl<'a> Render<'a> {
    /// What the block a call names decided: the image's pixel block, or the property's.
    fn current(&self, pixels: bool) -> Option<Decided<'a>> {
        match pixels {
            true => self.block,
            false => self.property_decided,
        }
    }
}

impl Emit for Render<'_> {
    fn markup(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
    }

    fn element(&mut self) {}

    fn attribute(&mut self, name: &str, value: &str) {
        self.out.push(b' ');
        self.out.extend_from_slice(name.as_bytes());
        self.out.extend_from_slice(b"=\"");
        escaped(self.out, value, attribute_reference);
        self.out.push(b'"');
    }

    fn quoted(&mut self, name: &str, value: &str) {
        self.out.push(b' ');
        self.out.extend_from_slice(name.as_bytes());
        self.out.extend_from_slice(b"=\"'");
        for (k, piece) in value.split('\'').enumerate() {
            if k > 0 {
                self.out.extend_from_slice(b"''");
            }
            escaped(self.out, piece, attribute_reference);
        }
        self.out.extend_from_slice(b"'\"");
    }

    fn number(&mut self, name: &str, value: fmt::Arguments<'_>) {
        self.out.push(b' ');
        self.out.extend_from_slice(name.as_bytes());
        self.out.extend_from_slice(b"=\"");
        // Writing into a `Vec` never fails.
        let _ = std::io::Write::write_fmt(self.out, value);
        self.out.push(b'"');
    }

    fn data(&mut self, text: &str) {
        escaped(self.out, text, data_reference);
    }

    fn attachment(&mut self, size: u64, pixels: bool) {
        let next = if pixels {
            &mut self.pixel
        } else {
            &mut self.property
        };
        // The opener laid out every attachment this header holds, so each has its position; a
        // missing one renders as 0, a header of another length than the layout's, which the
        // opener's check finds before anything is written.
        let at = *next;
        let position = self.positions.get(at).copied().unwrap_or(0);
        *next += 1;
        // A stored block is as long as it was stored.
        let size = self.current(pixels).map_or(size, |d| d.size);
        let text = format!("{}{position}:{size}", wire::location::ATTACHMENT);
        self.attribute("location", &text);
    }

    /// `compression`, for a held block stored with one: the codec's spelling, the block's
    /// uncompressed size and, shuffled, the item size (§10.6); then, for a block of more than
    /// one subblock, `subblocks`, each pair as it was stored. A header written at open holds
    /// uncompressed blocks only.
    fn image(&mut self) {
        self.block = self.decided.pixels.get(self.image).copied();
        self.image += 1;
    }

    fn property_block(&mut self) {
        self.property_decided = self.decided.properties.get(self.property_block).copied();
        self.property_block += 1;
    }

    fn coding(&mut self, stored: &Stored, pixels: bool) {
        let (Some((name, shuffled, item)), Some(decided @ Decided { coded: true, .. })) =
            (stored.codec, self.current(pixels))
        else {
            return;
        };
        let suffix = if shuffled { wire::codec::SHUFFLED } else { "" };
        let text = match item {
            Some(item) => format!("{name}{suffix}:{}:{item}", stored.bytes),
            None => format!("{name}{suffix}:{}", stored.bytes),
        };
        self.attribute("compression", &text);
        if decided.subblocks.len() > 1 {
            self.number("subblocks", format_args!("{}", Pairs(decided.subblocks)));
        }
    }

    /// `checksum`, `name:digest`, for a stored block whose bytes were digested.
    fn checksum(&mut self, stored: &Stored, pixels: bool) {
        if let (
            Some((name, _)),
            Some(Decided {
                digest: Some(hex), ..
            }),
        ) = (stored.checksum, self.current(pixels))
        {
            self.attribute("checksum", &format!("{name}:{hex}"));
        }
    }

    /// An embedded or inline block's text, encoded from what it was stored as. A block whose
    /// bytes are not given renders none, as a header measured without its text does.
    fn text(&mut self, encoding: Encoding, _bytes: u64, pixels: bool) {
        match self.current(pixels).map(|block| block.text) {
            Some(Text::Segments(segments)) => {
                encoded(encoding, segments.iter().map(Vec::as_slice), self.out);
            }
            Some(Text::Bytes(bytes)) => encoded(encoding, std::iter::once(bytes), self.out),
            None => {}
        }
    }

    fn shared_keywords(&mut self, list: &[KeywordItem], _measured: &Length) {
        for keyword in list {
            keyword_element(self, keyword);
        }
    }
}

/// `segments`, concatenated, as `encoding`'s text appended to `out` (§10.3): Base64 in the
/// standard alphabet with padding and no line break, each group of three bytes whole whatever
/// segment boundary it straddles, or lowercase Base16.
fn encoded<'s>(encoding: Encoding, segments: impl Iterator<Item = &'s [u8]>, out: &mut Vec<u8>) {
    match encoding {
        Encoding::Base16 => {
            const DIGITS: &[u8; 16] = b"0123456789abcdef";
            for byte in segments.flatten() {
                out.push(DIGITS[usize::from(byte >> 4)]);
                out.push(DIGITS[usize::from(byte & 0xf)]);
            }
        }
        Encoding::Base64 => {
            let mut group = [0u8; 3];
            let mut held = 0;
            for segment in segments {
                let mut rest = segment;
                if held > 0 {
                    let take = (3 - held).min(rest.len());
                    group[held..held + take].copy_from_slice(&rest[..take]);
                    held += take;
                    rest = &rest[take..];
                    if held < 3 {
                        continue;
                    }
                    base64(&group, out);
                }
                let whole = rest.len() - rest.len() % 3;
                base64(&rest[..whole], out);
                let tail = &rest[whole..];
                group[..tail.len()].copy_from_slice(tail);
                held = tail.len();
            }
            base64(&group[..held], out);
        }
    }
}

/// `bytes` as padded Base64, appended to `out`. The text's length is computed before it is
/// written, so the encoder always has room; were it not to, nothing is appended, and the
/// header's length check finds the shortfall.
fn base64(bytes: &[u8], out: &mut Vec<u8>) {
    use base64::Engine as _;
    let Some(length) = base64::encoded_len(bytes.len(), true) else {
        return;
    };
    let at = out.len();
    let Some(end) = at.checked_add(length) else {
        return;
    };
    out.resize(end, 0);
    let engine = &base64::engine::general_purpose::STANDARD;
    let written = engine.encode_slice(bytes, &mut out[at..]).unwrap_or(0);
    out.truncate(at + written);
}

/// A `subblocks` value (§10.6): `c,u` for each subblock, joined by colons, in plain decimal.
struct Pairs<'a>(&'a [(u64, u64)]);

impl fmt::Display for Pairs<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (stored, uncompressed)) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(":")?;
            }
            write!(f, "{stored},{uncompressed}")?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ the layout

/// A resolved layout: the header's length and each attached block's position, in file order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) header: u64,
    pub(crate) positions: Vec<u64>,
}

/// Why a layout was not resolved. Integers alone, so no caller text reaches the message of the
/// internal check an opener raises from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayoutFault {
    /// A position or the header's length does not fit in a `u64`.
    Overflow,
    /// The iteration took more than `19n + 1` steps (`xisf-layout-convergence`).
    Convergence { steps: u64 },
}

/// The one function that resolves every XISF layout. With `f` the header's length less the
/// digits of every attachment position, `sizes` the stored size of each attached block in file
/// order, and `alignment` the block alignment (0 read as 1), the header's length `U` is the
/// least solution of
///
/// ```text
/// U = F + Σ d(p_i)        p_1 = ⌈(16 + U) / a⌉ · a        p_(i+1) = ⌈(p_i + s_i) / a⌉ · a
/// ```
///
/// found by iteration from `U = F + n`. The right-hand side never decreases as `U` grows, and
/// it is bounded by `F + 20n`, so the sequence stops; it rises at most `19n` times, and a step
/// past `19n + 1` is the failed internal check. `plan` never calls this: it uses the closed
/// bound [`Length::bound`], and an opener runs it.
pub(crate) fn layout(f: u64, sizes: &[u64], alignment: u16) -> Result<Layout, LayoutFault> {
    let n = sizes.len() as u64;
    settle(f, sizes, alignment, n.saturating_mul(19).saturating_add(1))
}

/// [`layout`]'s iteration, a step past `limit` the fault.
fn settle(f: u64, sizes: &[u64], alignment: u16, limit: u64) -> Result<Layout, LayoutFault> {
    let a = u64::from(alignment.max(1));
    let n = sizes.len() as u64;
    let round = |x: u64| x.checked_next_multiple_of(a).ok_or(LayoutFault::Overflow);
    let positions = |u: u64| -> Result<Vec<u64>, LayoutFault> {
        let mut out = Vec::with_capacity(sizes.len());
        let mut next = round(u.checked_add(16).ok_or(LayoutFault::Overflow)?)?;
        for &size in sizes {
            out.push(next);
            next = round(next.checked_add(size).ok_or(LayoutFault::Overflow)?)?;
        }
        Ok(out)
    };
    let mut u = f.checked_add(n).ok_or(LayoutFault::Overflow)?;
    let mut steps = 0;
    loop {
        let at = positions(u)?;
        let next = at
            .iter()
            .try_fold(f, |total, &p| total.checked_add(digits(p)))
            .ok_or(LayoutFault::Overflow)?;
        if next == u {
            return Ok(Layout {
                header: u,
                positions: at,
            });
        }
        steps += 1;
        if steps > limit {
            return Err(LayoutFault::Convergence { steps });
        }
        u = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::BlockDimensions;

    #[test]
    fn escaping_counts_what_the_emitter_writes() {
        let text = "a&<>\"\t\n\r'é]]>";
        assert_eq!(
            attribute_bytes(text),
            1 + 5 + 4 + 4 + 6 + 4 + 5 + 5 + 1 + 2 + 2 + 4
        );
        assert_eq!(
            data_bytes(text),
            1 + 5 + 4 + 4 + 1 + 1 + 1 + 5 + 1 + 2 + 2 + 4
        );
        assert_eq!(attribute_bytes("é"), 2, "bytes, not characters");
        let mut out = Vec::new();
        escaped(&mut out, text, attribute_reference);
        assert_eq!(out, b"a&amp;&lt;&gt;&quot;&#9;&#10;&#13;'\xc3\xa9]]&gt;");
        assert_eq!(out.len() as u64, attribute_bytes(text));
        let mut out = Vec::new();
        escaped(&mut out, text, data_reference);
        assert_eq!(out, "a&amp;&lt;&gt;\"\t\n&#13;'é]]&gt;".as_bytes());
        assert_eq!(out.len() as u64, data_bytes(text));
    }

    #[test]
    fn digits_of_zero_and_the_powers_of_ten() {
        assert_eq!(digits(0), 1);
        assert_eq!(digits(9), 1);
        assert_eq!(digits(10), 2);
        assert_eq!(digits(u64::MAX), 20);
    }

    #[test]
    fn a_float_is_the_shortest_text_that_reparses() {
        for (x, text) in [
            (0.0, "0"),
            (-0.0, "-0"),
            (1.5, "1.5"),
            (1e-5, "0.00001"),
            (9.9e-6, "9.9e-6"),
            (1e17, "1e17"),
            (1e300, "1e300"),
            (f64::INFINITY, "+Inf"),
            (f64::NEG_INFINITY, "-Inf"),
            (f64::NAN, "NaN"),
            (-f64::NAN, "-nan"),
        ] {
            assert_eq!(float(x), text);
        }
        for x in [0.1, 1.0 / 3.0, 6.02214076e23, f64::MIN_POSITIVE, f64::MAX] {
            assert_eq!(float(x).parse::<f64>().map(f64::to_bits), Ok(x.to_bits()));
        }
    }

    /// The text of `value` is what the reader's float parser reads back as the same bits.
    fn assert_reparses(value: f64) {
        let text = float(value);
        let back = super::super::scalars::parse_float(&text);
        assert_eq!(
            back.map(f64::to_bits),
            Some(value.to_bits()),
            "{value:e} ({:#018x}) is written {text:?}",
            value.to_bits()
        );
    }

    /// The float formatter of `bounds`, `offset`, `Resolution` and `DisplayFunction` at each
    /// boundary: both zeros, the subnormals, 0.1, 1/3, either side of 2^53, `MAX`, and the
    /// four non-finite values `Lenient` writes.
    #[test]
    fn the_float_formatter_reparses_at_each_boundary() {
        let boundaries = [
            0.0,
            f64::from_bits(1),
            f64::MIN_POSITIVE - f64::from_bits(1),
            f64::MIN_POSITIVE,
            0.1,
            1.0 / 3.0,
            9_007_199_254_740_991.0,
            9_007_199_254_740_993.0,
            f64::MAX,
            f64::INFINITY,
            f64::NAN,
        ];
        for value in boundaries {
            assert_reparses(value);
            assert_reparses(-value);
        }
    }

    /// 2^20 bit patterns from a fixed xorshift seed, NaN payloads aside: a NaN is written as
    /// one of two spellings, which state its sign and not its payload.
    #[test]
    fn the_float_formatter_reparses_seeded_patterns() {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut finite = 0;
        for _ in 0..1 << 20 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let value = f64::from_bits(state);
            if value.is_nan() {
                let back = super::super::scalars::parse_float(&float(value)).expect("a NaN");
                assert!(back.is_nan());
                assert_eq!(back.is_sign_negative(), value.is_sign_negative());
                continue;
            }
            assert_reparses(value);
            finite += 1;
        }
        assert!(finite > 1 << 19, "{finite} finite patterns");
    }

    /// A time is its UTC civil date and time, the seconds truncated toward the earlier one, and a
    /// reading outside the years 0000 to 9999 is the nearer end of them.
    #[test]
    fn the_creation_time_is_civil_utc_and_clamped() {
        use std::time::Duration;
        let at = |seconds: i64| match u64::try_from(seconds) {
            Ok(s) => SystemTime::UNIX_EPOCH + Duration::from_secs(s),
            Err(_) => SystemTime::UNIX_EPOCH - Duration::from_secs(seconds.unsigned_abs()),
        };
        for (seconds, text) in [
            (0, "1970-01-01T00:00:00Z"),
            (1_700_000_000, "2023-11-14T22:13:20Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (4_107_542_399, "2100-02-28T23:59:59Z"),
            (4_107_542_400, "2100-03-01T00:00:00Z"),
            (-1, "1969-12-31T23:59:59Z"),
            (-YEAR_0000_TO_EPOCH, "0000-01-01T00:00:00Z"),
            (-YEAR_0000_TO_EPOCH + 86_400 * 59, "0000-02-29T00:00:00Z"),
            (EPOCH_TO_YEAR_10000 - 1, "9999-12-31T23:59:59Z"),
            // Clamped.
            (EPOCH_TO_YEAR_10000, "9999-12-31T23:59:59Z"),
            (EPOCH_TO_YEAR_10000 * 3, "9999-12-31T23:59:59Z"),
            (-YEAR_0000_TO_EPOCH - 1, "0000-01-01T00:00:00Z"),
            (-YEAR_0000_TO_EPOCH * 2, "0000-01-01T00:00:00Z"),
        ] {
            assert_eq!(time_point(at(seconds)), text, "{seconds}");
        }
        let half = SystemTime::UNIX_EPOCH - Duration::from_millis(500);
        assert_eq!(time_point(half), "1969-12-31T23:59:59Z");
        let later = SystemTime::UNIX_EPOCH + Duration::from_millis(1999);
        assert_eq!(time_point(later), "1970-01-01T00:00:01Z");
        // Every day of a 400-year cycle is one the month walk names, in order.
        let mut previous = String::new();
        for day in 0..146_097 * 2 {
            let text = time_point(at(day * 86_400 - YEAR_0000_TO_EPOCH));
            assert!(text > previous, "{text} after {previous}");
            assert_eq!(text.len(), ANY_TIME.len());
            previous = text;
        }
        assert_eq!(previous, "0799-12-31T00:00:00Z");
    }

    /// The fixed point at the digit boundaries: a header whose first block lands at 9, 99 and
    /// 999 bytes from the start has to grow by one digit to reach a stable length.
    #[test]
    fn the_layout_is_the_least_fixed_point() {
        // No attachment: the header is `F`.
        assert_eq!(
            layout(100, &[], 0),
            Ok(Layout {
                header: 100,
                positions: vec![]
            })
        );
        // 47, 53 and 56 have more than one solution: with these sizes, `layout(47, _, 7)` is 61
        // and a start above the least settles on 62.
        for f in [0u64, 47, 50, 53, 56, 83, 84, 85, 982, 983, 984, 1_000_000] {
            for alignment in [0u16, 1, 2, 7, 4096] {
                let sizes = [10, 1, 999, 0, 5];
                let Layout { header, positions } = layout(f, &sizes, alignment).expect("converges");
                let a = u64::from(alignment.max(1));
                // It is a solution.
                let mut p = (16 + header).next_multiple_of(a);
                let mut sum = f;
                for (&got, &size) in positions.iter().zip(&sizes) {
                    assert_eq!(got, p);
                    assert_eq!(got % a, 0);
                    sum += digits(got);
                    p = (got + size).next_multiple_of(a);
                }
                assert_eq!(sum, header, "f {f} alignment {alignment}");
                // And the least: no shorter header solves the equation.
                for shorter in f..header {
                    let mut p = (16 + shorter).next_multiple_of(a);
                    let mut sum = f;
                    for &size in &sizes {
                        sum += digits(p);
                        p = (p + size).next_multiple_of(a);
                    }
                    assert_ne!(sum, shorter, "f {f} alignment {alignment}");
                }
                assert!(header <= f + 20 * sizes.len() as u64);
            }
        }
    }

    /// A step past the limit is the fault `xisf-layout-convergence` reports. `983` needs one
    /// step: from `983 + 1` the block lands at `1000`, a digit more than `999`.
    #[test]
    fn a_step_past_the_limit_is_the_convergence_fault() {
        assert_eq!(
            settle(983, &[1], 0, 0),
            Err(LayoutFault::Convergence { steps: 1 })
        );
        assert!(settle(983, &[1], 0, 1).is_ok());
        // The worst a header can do is a digit per block per step, which `19n + 1` covers.
        for n in [1usize, 2, 5, 50] {
            let sizes = vec![0; n];
            for f in [0, 9, 99, 983, 9_983, 99_983, u64::MAX / 4] {
                assert!(layout(f, &sizes, 0).is_ok(), "f {f} n {n}");
            }
        }
    }

    #[test]
    fn a_layout_past_the_u64_range_is_a_fault() {
        assert_eq!(layout(u64::MAX - 10, &[1], 0), Err(LayoutFault::Overflow));
        assert_eq!(layout(0, &[u64::MAX], 0), Err(LayoutFault::Overflow));
    }

    fn plain(bytes: u64) -> Stored {
        Stored {
            location: Location::Attachment,
            bytes,
            codec: None,
            subblock: None,
            checksum: None,
        }
    }

    fn image(block: Stored) -> ImageItem {
        ImageItem {
            attributes: ImageText {
                geometry: (10, 50, 1),
                sample_format: "UInt16",
                bounds: None,
                color_space: None,
                pixel_storage: None,
                image_type: None,
                offset: None,
                orientation: None,
                id: None,
                uuid: None,
                big_endian: false,
            },
            block,
            keywords: Vec::new(),
            properties: Vec::new(),
            cfa: None,
            resolution: None,
            display_function: None,
        }
    }

    fn header(images: Vec<ImageItem>) -> Header {
        Header {
            time: None,
            generated: Vec::new(),
            metadata: Vec::new(),
            document_keywords: Vec::new(),
            images,
            counted: 0,
        }
    }

    /// §9.2: the signature, the length little-endian, four zero bytes.
    #[test]
    fn the_preamble_is_signature_length_and_reserved() {
        let mut out = vec![9];
        preamble(0x0102_0304, &mut out);
        assert_eq!(out, b"\x09XISF0100\x04\x03\x02\x01\0\0\0\0");
    }

    #[test]
    fn the_bound_is_f_plus_twenty_per_attachment() {
        let header = header(vec![image(plain(1000))]);
        let length = header.length();
        let text = format!(
            "{DECLARATION}{ROOT}<Metadata></Metadata>\n<Image geometry=\"10:50:1\" \
             sampleFormat=\"UInt16\" location=\"attachment::1000\"></Image></xisf>"
        );
        assert_eq!(length.bytes, text.len() as u64);
        assert_eq!((length.attachments, length.elements), (1, 3));
        assert_eq!(length.bound(), Some(text.len() as u64 + 20));
        let mut out = Vec::new();
        header.render(
            SystemTime::UNIX_EPOCH,
            &[12345],
            Blocks::default(),
            &mut out,
        );
        assert_eq!(
            out,
            text.replace("attachment::", "attachment:12345:").as_bytes()
        );
    }

    /// Every element shape, counted and rendered by the one walk: the rendering is the count
    /// plus the digits of the positions, and holds exactly what each element states.
    #[test]
    fn a_keyword_property_and_block_render_at_their_length() {
        let keyword = KeywordItem {
            keyword: Keyword::string("OBJECT", "O'Brien").with_comment("a<b"),
            comment: true,
        };
        let shared = KeywordItem {
            keyword: Keyword::commentary("HISTORY", "x\ty"),
            comment: true,
        };
        let text = PropertyItem {
            property: Property::new(
                "Observation:Object:Name",
                PropertyType::String,
                "M 31 & M 32",
            )
            .with_comment("a<b"),
            comment: true,
            value: ItemValue::Text,
        };
        let scalar = PropertyItem {
            property: Property::new("P", PropertyType::Other("Byte".into()), "7").with_format("%d"),
            comment: false,
            value: ItemValue::Text,
        };
        let bytes = crate::metadata::BlockBytes::new(
            vec![1, 2, 3, 4],
            BlockDimensions::Vector { length: 2 },
            crate::metadata::ByteOrder::Big,
        );
        let block = PropertyItem {
            property: Property::new("B", PropertyType::UI16Vector, "").with_bytes(bytes.clone()),
            comment: true,
            value: ItemValue::Block {
                stored: plain(4),
                dimensions: Dimensions::Vector(2),
                big_endian: true,
                coding: None,
                bytes: bytes.clone(),
            },
        };
        let mut picture = image(plain(1000));
        picture.keywords.push(keyword);
        picture.properties.push(scalar);
        picture.cfa = Some(Cfa::new("RGGB", 2, 2).with_name("n"));
        picture.resolution = Some(Resolution::new(300.0, -0.0, ResolutionUnit::Centimetre));
        let mut display = [[0.5; 4]; 5];
        display[1][2] = 1e-300;
        picture.display_function = Some(Box::new(display));
        picture.attributes.bounds = Some((-0.0, 65535.0));
        picture.attributes.offset = Some(-0.0);
        picture.attributes.id = Some("a\"b".into());
        let mut header = header(vec![picture.clone(), picture]);
        header.generated.push(Generated {
            id: "XISF:CreationTime",
            type_name: "TimePoint",
            value: GeneratedValue::CreationTime,
        });
        header.generated.push(Generated {
            id: "XISF:CreatorApplication",
            type_name: "String",
            value: GeneratedValue::Text("app & co".into()),
        });
        header.metadata.push(text);
        header.metadata.push(block);
        header.document_keywords.push(shared);
        let length = header.length();
        let positions = [100_000, 7, 1_000_000_000];
        let mut out = Vec::new();
        header.render(
            SystemTime::UNIX_EPOCH,
            &positions,
            Blocks::default(),
            &mut out,
        );
        let digits: u64 = positions.iter().map(|&p| digits(p)).sum();
        assert_eq!(out.len() as u64, length.bytes + digits);
        let image = "<Image geometry=\"10:50:1\" sampleFormat=\"UInt16\" bounds=\"-0:65535\" \
             offset=\"-0\" id=\"a&quot;b\" location=\"attachment:{p}:1000\">\
             <FITSKeyword name=\"OBJECT\" value=\"'O''Brien'\" comment=\"a&lt;b\"/>\
             <FITSKeyword name=\"HISTORY\" value=\"\" comment=\"x&#9;y\"/>\
             <Property id=\"P\" type=\"UInt8\" value=\"7\" format=\"%d\"/>\
             <ColorFilterArray pattern=\"RGGB\" width=\"2\" height=\"2\" name=\"n\"/>\
             <Resolution horizontal=\"300\" vertical=\"-0\" unit=\"cm\"/>\
             <DisplayFunction m=\"0.5:0.5:0.5:0.5\" s=\"0.5:0.5:1e-300:0.5\" \
             h=\"0.5:0.5:0.5:0.5\" l=\"0.5:0.5:0.5:0.5\" r=\"0.5:0.5:0.5:0.5\"/></Image>";
        let want = format!(
            "{DECLARATION}{ROOT}<Metadata>\
             <Property id=\"XISF:CreationTime\" type=\"TimePoint\" value=\"1970-01-01T00:00:00Z\"/>\
             <Property id=\"XISF:CreatorApplication\" type=\"String\">app &amp; co</Property>\
             <Property id=\"Observation:Object:Name\" type=\"String\" comment=\"a&lt;b\">\
             M 31 &amp; M 32</Property>\
             <Property id=\"B\" type=\"UI16Vector\" length=\"2\" byteOrder=\"big\" \
             location=\"attachment:100000:4\"/></Metadata>\n{}\n{}</xisf>",
            image.replace("{p}", "7"),
            image.replace("{p}", "1000000000"),
        );
        assert_eq!(String::from_utf8(out).expect("UTF-8"), want);
        assert_eq!(length.elements, 20);
        assert_eq!(length.attachments, 3);
        assert_eq!(header.attachments(), [4, 1000, 1000]);
    }

    /// The counts of the forms a header written last states, at their widest.
    #[test]
    fn a_block_header_written_last_states_counts_at_its_widest() {
        let stored = Stored {
            location: Location::Embedded(Encoding::Base64),
            bytes: 10,
            codec: Some((wire::codec::ZLIB, true, Some(2))),
            subblock: Some(4),
            checksum: Some(("sha-1", 40)),
        };
        let block = PropertyItem {
            property: Property::new("P", PropertyType::UI16Vector, ""),
            comment: false,
            value: ItemValue::Block {
                stored,
                dimensions: Dimensions::Vector(5),
                big_endian: true,
                coding: None,
                bytes: crate::metadata::BlockBytes::new(
                    vec![0; 10],
                    BlockDimensions::Vector { length: 5 },
                    crate::metadata::ByteOrder::Big,
                ),
            },
        };
        let mut length = Length::default();
        property_element(&mut length, &block);
        let digest = "0".repeat(40);
        let rendered = format!(
            "<Property id=\"P\" type=\"UI16Vector\" length=\"5\" byteOrder=\"big\" \
             location=\"embedded\" checksum=\"sha-1:{digest}\"><Data encoding=\"base64\" \
             compression=\"zlib+sh:10:2\" subblocks=\"4,4:4,4:2,2\">{}</Data></Property>",
            "A".repeat(16)
        );
        assert_eq!(length.bytes, rendered.len() as u64);
        // The markup alone leaves the sixteen bytes of Base64 out.
        assert_eq!(length.markup_bound(), Some(rendered.len() as u64 - 16));
        assert_eq!(length.elements, 2);
        assert_eq!(length.attachments, 0);
    }
}
