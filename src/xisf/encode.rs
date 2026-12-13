//! The XISF header as the writer renders it, as far as `plan` reads it: the length of every
//! element shape the emitter writes (§ Writing XISF → The XML header), and the one function
//! that resolves a layout (§ Writing XISF → File layout).
//!
//! Each function here is total and writes nothing. [`Length`] takes the header element by
//! element, in the emitter's order and with its escaping, and counts what the rendering would
//! hold: its bytes with the digits of every attachment position left out (the `F` of the
//! layout), the attachments, the elements, and the longest attribute value after escaping.
//! A value a header written last does not know yet is counted at its widest: a stored size at
//! the digits of the uncompressed one, a subblock's stored length at the digits of its
//! uncompressed one, and an embedded or inline block's text at the encoding of its
//! uncompressed bytes. The plan judges every text it hands over; nothing here refuses.

use super::wire::{self, element};

/// The emitter's nesting depth: the root, `Image` or `Metadata`, `Property`, `Data`.
pub(crate) const DEPTH: u32 = 4;

/// The emitter's widest element: an `Image` with every attribute of § Writing XISF → Image
/// attributes, its block's four among them.
pub(crate) const WIDEST: u32 = 15;

/// The prolog, exactly as §9.5 gives it, with the line feed after it.
const DECLARATION: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";

/// The root's start tag, with the namespace and schema attributes of §9.5 in its order.
const ROOT: &str = "<xisf version=\"1.0\" xmlns=\"http://www.pixinsight.com/xisf\" \
    xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
    xsi:schemaLocation=\"http://www.pixinsight.com/xisf \
    http://pixinsight.com/xisf/xisf-1.0.xsd\">";

/// The bytes of `text` as an attribute value: `&`, `<`, `>` and `"` as references, and tab,
/// line feed and carriage return as character references, which survive the normalization of
/// XML 1.0 §3.3.3.
pub(crate) fn attribute_bytes(text: &str) -> u64 {
    text.bytes()
        .map(|b| match b {
            b'&' | b'\n' | b'\r' => 5,
            b'<' | b'>' | b'\t' => 4,
            b'"' => 6,
            _ => 1,
        })
        .sum()
}

/// The bytes of `text` as character data: `&`, `<` and `>` as references, and the carriage
/// return as one, since XML 1.0 §2.11 folds a literal one into a line feed.
pub(crate) fn data_bytes(text: &str) -> u64 {
    text.bytes()
        .map(|b| match b {
            b'&' | b'\r' => 5,
            b'<' | b'>' => 4,
            _ => 1,
        })
        .sum()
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
    /// `attachment:position:size`, the position's digits left out.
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

    fn markup(&mut self, text: &str) {
        self.add(text.len() as u64);
    }

    /// ` name="value"`, the value `len` bytes after escaping.
    fn attribute_len(&mut self, name: &str, len: u64) {
        self.widest_value = self.widest_value.max(len);
        self.add(name.len() as u64 + 4);
        self.add(len);
    }

    fn attribute(&mut self, name: &str, value: &str) {
        self.attribute_len(name, attribute_bytes(value));
    }

    fn open(&mut self, name: &str) {
        self.elements = self.elements.saturating_add(1);
        self.add(1);
        self.markup(name);
    }

    fn end(&mut self, name: &str) {
        self.add(3);
        self.markup(name);
    }

    /// The prolog and the root's start tag.
    pub(crate) fn prolog(&mut self) {
        self.markup(DECLARATION);
        self.elements = self.elements.saturating_add(1);
        self.markup(ROOT);
    }

    /// The root's end tag.
    pub(crate) fn epilog(&mut self) {
        self.end(element::ROOT);
    }

    /// The line feed between two children of the root.
    pub(crate) fn between_children(&mut self) {
        self.add(1);
    }

    pub(crate) fn metadata_start(&mut self) {
        self.open(element::METADATA);
        self.add(1);
    }

    pub(crate) fn metadata_end(&mut self) {
        self.end(element::METADATA);
    }

    /// One `FITSKeyword`: its three attributes, always present. `value` is the text as the
    /// writer renders it: a character string through the quoting routine, commentary empty.
    pub(crate) fn keyword(&mut self, name: &str, value: &str, comment: &str) {
        self.open(element::FITS_KEYWORD);
        self.attribute("name", name);
        self.attribute("value", value);
        self.attribute("comment", comment);
        self.markup("/>");
    }

    /// `other`'s counts, `times` over: the document keywords, rendered under every image.
    pub(crate) fn repeat(&mut self, other: &Length, times: u64) {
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

    /// The start of a `Property`: `id`, `type`, then `value`, `format` and `comment` where they
    /// are written.
    fn property_start(&mut self, p: &PropertyText<'_>) {
        self.open(element::PROPERTY);
        self.attribute("id", p.id);
        self.attribute("type", p.type_name);
        if let Some(value) = p.value {
            self.attribute("value", value);
        }
        if let Some(format) = p.format {
            self.attribute("format", format);
        }
        if let Some(comment) = p.comment {
            self.attribute("comment", comment);
        }
    }

    /// A `Property` whose value is text: a `String` as character data between a start tag and
    /// an end tag, any other type in its `value` attribute.
    pub(crate) fn text_property(&mut self, p: &PropertyText<'_>, data: Option<&str>) {
        self.property_start(p);
        match data {
            Some(text) => {
                self.markup(">");
                self.add(data_bytes(text));
                self.end(element::PROPERTY);
            }
            None => self.markup("/>"),
        }
    }

    /// A `Property` whose value is a block: its dimensions, its byte order, then its block.
    pub(crate) fn block_property(
        &mut self,
        p: &PropertyText<'_>,
        dimensions: Dimensions,
        big_endian: bool,
        stored: &Stored,
    ) {
        self.property_start(p);
        match dimensions {
            Dimensions::None => {}
            Dimensions::Vector(length) => self.attribute_len("length", digits(length)),
            Dimensions::Matrix(rows, columns) => {
                self.attribute_len("rows", digits(rows));
                self.attribute_len("columns", digits(columns));
            }
        }
        if big_endian {
            self.attribute("byteOrder", wire::byte_order::BIG);
        }
        self.block(stored, element::PROPERTY);
    }

    /// The start of an `Image`, through its byte order: every attribute before the block's.
    pub(crate) fn image_start(&mut self, image: &ImageText<'_>) {
        self.open(element::IMAGE);
        let (w, h, c) = image.geometry;
        self.attribute_len(
            "geometry",
            digits(w.into()) + digits(h.into()) + digits(c.into()) + 2,
        );
        self.attribute("sampleFormat", image.sample_format);
        if let Some((lo, hi)) = image.bounds {
            self.attribute_len(
                "bounds",
                float(lo).len() as u64 + float(hi).len() as u64 + 1,
            );
        }
        for (name, value) in [
            ("colorSpace", image.color_space),
            ("pixelStorage", image.pixel_storage),
            ("imageType", image.image_type),
        ] {
            if let Some(value) = value {
                self.attribute(name, value);
            }
        }
        if let Some(offset) = image.offset {
            self.attribute("offset", &float(offset));
        }
        for (name, value) in [
            ("orientation", image.orientation),
            ("id", image.id),
            ("uuid", image.uuid),
        ] {
            if let Some(value) = value {
                self.attribute(name, value);
            }
        }
        if image.big_endian {
            self.attribute("byteOrder", wire::byte_order::BIG);
        }
    }

    /// The pixel block and the end of the `Image`, after its children: the block's attributes
    /// close the start tag, which the children follow, and an embedded block's `Data` is last.
    /// The children are counted between [`image_block`](Self::image_block) and
    /// [`image_end`](Self::image_end).
    pub(crate) fn image_block(&mut self, stored: &Stored) {
        self.location(stored);
        if !matches!(stored.location, Location::Embedded(_)) {
            self.compression(stored);
        }
        self.checksum(stored);
        self.markup(">");
    }

    pub(crate) fn image_end(&mut self, stored: &Stored) {
        if let Location::Embedded(encoding) = stored.location {
            self.data_element(stored, encoding);
        }
        self.end(element::IMAGE);
    }

    pub(crate) fn color_filter_array(&mut self, pattern: &str, w: u32, h: u32, name: Option<&str>) {
        self.open(element::COLOR_FILTER_ARRAY);
        self.attribute("pattern", pattern);
        self.attribute_len("width", digits(w.into()));
        self.attribute_len("height", digits(h.into()));
        if let Some(name) = name {
            self.attribute("name", name);
        }
        self.markup("/>");
    }

    /// A `Resolution`; `unit` is written when it is not `inch`, the default.
    pub(crate) fn resolution(&mut self, horizontal: f64, vertical: f64, unit: Option<&str>) {
        self.open(element::RESOLUTION);
        self.attribute("horizontal", &float(horizontal));
        self.attribute("vertical", &float(vertical));
        if let Some(unit) = unit {
            self.attribute("unit", unit);
        }
        self.markup("/>");
    }

    /// A `DisplayFunction`: `m`, `s`, `h`, `l` and `r`, each four floats joined by colons.
    pub(crate) fn display_function(&mut self, parameters: [[f64; 4]; 5]) {
        self.open(element::DISPLAY_FUNCTION);
        for (name, values) in ["m", "s", "h", "l", "r"].into_iter().zip(parameters) {
            let len: u64 = values.iter().map(|v| float(*v).len() as u64).sum();
            self.attribute_len(name, len + 3);
        }
        self.markup("/>");
    }

    /// A block's attributes, then its text: the start tag of the element `element` ends, and
    /// for an inline or embedded block what follows it.
    fn block(&mut self, stored: &Stored, element: &str) {
        self.location(stored);
        if !matches!(stored.location, Location::Embedded(_)) {
            self.compression(stored);
        }
        self.checksum(stored);
        match stored.location {
            Location::Attachment => self.markup("/>"),
            Location::Inline(encoding) => {
                self.markup(">");
                self.text(encoding, stored.bytes);
                self.end(element);
            }
            Location::Embedded(encoding) => {
                self.markup(">");
                self.data_element(stored, encoding);
                self.end(element);
            }
        }
    }

    fn location(&mut self, stored: &Stored) {
        match stored.location {
            Location::Attachment => {
                self.attachments = self.attachments.saturating_add(1);
                // `attachment:` and the colon before the size; the position's digits are the
                // layout's, and the size is at most the digits of the uncompressed one.
                let prefix = wire::location::ATTACHMENT.len() as u64;
                self.attribute_len("location", prefix + 1 + digits(stored.bytes));
            }
            Location::Embedded(_) => self.attribute("location", wire::location::EMBEDDED),
            Location::Inline(encoding) => {
                let prefix = wire::location::INLINE.len() as u64;
                self.attribute_len("location", prefix + encoding.name().len() as u64);
            }
        }
    }

    /// `compression` and `subblocks`, on the block's own element or on its `Data`.
    fn compression(&mut self, stored: &Stored) {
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

    fn checksum(&mut self, stored: &Stored) {
        if let Some((name, hex)) = stored.checksum {
            self.attribute_len("checksum", name.len() as u64 + 1 + hex);
        }
    }

    /// An embedded block's `Data` child: its encoding, its compression attributes, its text.
    fn data_element(&mut self, stored: &Stored, encoding: Encoding) {
        self.open(element::DATA);
        self.attribute("encoding", encoding.name());
        self.compression(stored);
        self.markup(">");
        self.text(encoding, stored.bytes);
        self.end(element::DATA);
    }

    fn text(&mut self, encoding: Encoding, bytes: u64) {
        match encoding.text(bytes) {
            Some(len) => self.add_text(len),
            None => self.overflowed = true,
        }
    }
}

/// A property's texts, as the writer renders them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PropertyText<'a> {
    pub(crate) id: &'a str,
    pub(crate) type_name: &'a str,
    /// The `value` attribute: a text value of a type other than `String`.
    pub(crate) value: Option<&'a str>,
    pub(crate) format: Option<&'a str>,
    pub(crate) comment: Option<&'a str>,
}

/// The dimension attributes of a block-valued property.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Dimensions {
    None,
    Vector(u64),
    Matrix(u64, u64),
}

/// An image's attributes before its block's, as the writer renders them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ImageText<'a> {
    pub(crate) geometry: (u32, u32, u32),
    pub(crate) sample_format: &'static str,
    pub(crate) bounds: Option<(f64, f64)>,
    pub(crate) color_space: Option<&'a str>,
    pub(crate) pixel_storage: Option<&'a str>,
    pub(crate) image_type: Option<&'a str>,
    pub(crate) offset: Option<f64>,
    pub(crate) orientation: Option<&'a str>,
    pub(crate) id: Option<&'a str>,
    pub(crate) uuid: Option<&'a str>,
    pub(crate) big_endian: bool,
}

/// A resolved layout: the header's length and each attached block's position, in file order.
/// The opener is its caller; `plan` never is, so outside the tests it has none yet.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct Layout {
    pub(crate) header: u64,
    pub(crate) positions: Vec<u64>,
}

/// Why a layout was not resolved. Integers alone, so no caller text reaches the message of the
/// internal check an opener raises from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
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
/// bound [`Length::bound`].
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn layout(f: u64, sizes: &[u64], alignment: u16) -> Result<Layout, LayoutFault> {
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
    let limit = n.saturating_mul(19).saturating_add(1);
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

    #[test]
    fn escaping_counts_what_the_emitter_writes() {
        assert_eq!(
            attribute_bytes("a&<>\"\t\n\r"),
            1 + 5 + 4 + 4 + 6 + 4 + 5 + 5
        );
        assert_eq!(data_bytes("a&<>\"\t\n\r"), 1 + 5 + 4 + 4 + 1 + 1 + 1 + 5);
        assert_eq!(attribute_bytes("é"), 2, "bytes, not characters");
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

    #[test]
    fn a_layout_past_the_u64_range_is_a_fault() {
        assert_eq!(layout(u64::MAX - 10, &[1], 0), Err(LayoutFault::Overflow));
        assert_eq!(layout(0, &[u64::MAX], 0), Err(LayoutFault::Overflow));
    }

    #[test]
    fn the_bound_is_f_plus_twenty_per_attachment() {
        let mut length = Length::default();
        length.prolog();
        let stored = Stored {
            location: Location::Attachment,
            bytes: 1000,
            codec: None,
            subblock: None,
            checksum: None,
        };
        length.image_start(&ImageText {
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
        });
        length.image_block(&stored);
        length.image_end(&stored);
        length.epilog();
        let header = format!(
            "{DECLARATION}{ROOT}<Image geometry=\"10:50:1\" sampleFormat=\"UInt16\" \
             location=\"attachment::1000\"></Image></xisf>"
        );
        assert_eq!(length.bytes, header.len() as u64);
        assert_eq!((length.attachments, length.elements), (1, 2));
        assert_eq!(length.bound(), Some(header.len() as u64 + 20));
    }

    #[test]
    fn a_keyword_property_and_block_render_at_their_length() {
        let mut length = Length::default();
        length.keyword("OBJECT", "'O''Brien'", "");
        let keyword = r#"<FITSKeyword name="OBJECT" value="'O''Brien'" comment=""/>"#;
        assert_eq!(length.bytes, keyword.len() as u64);

        let mut length = Length::default();
        let text = PropertyText {
            id: "Observation:Object:Name",
            type_name: "String",
            value: None,
            format: None,
            comment: Some("a<b"),
        };
        length.text_property(&text, Some("M 31 & M 32"));
        let property = r#"<Property id="Observation:Object:Name" type="String" comment="a&lt;b">M 31 &amp; M 32</Property>"#;
        assert_eq!(length.bytes, property.len() as u64);

        let mut length = Length::default();
        let stored = Stored {
            location: Location::Embedded(Encoding::Base64),
            bytes: 10,
            codec: Some((wire::codec::ZLIB, true, Some(2))),
            subblock: Some(4),
            checksum: Some(("sha-1", 40)),
        };
        let block = PropertyText {
            id: "P",
            type_name: "UI16Vector",
            value: None,
            format: None,
            comment: None,
        };
        length.block_property(&block, Dimensions::Vector(5), true, &stored);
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
