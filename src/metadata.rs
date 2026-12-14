//! The two text surfaces — FITS keywords and XISF properties — and the ancillary elements
//! that are reported and applied to nothing.

/// Where a keyword came from.
///
/// Without this the `INHERIT` rule's promise that a caller can tell an extension's own card
/// from the primary's is unimplementable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeywordOrigin {
    /// A card the image itself carries — a FITS extension header's own card, or a
    /// `FITSKeyword` child of the selected `<Image>`.
    Image,
    /// A card inherited from the FITS primary header. Always reported; whether it is
    /// *applied* is what `INHERIT` gates, and only for the four cards that change what a
    /// pixel means.
    PrimaryHeader,
    /// A root-level XISF `FITSKeyword` reaching this image through a `Reference`.
    Reference,
}

/// What kind of value field a card carried, as FITS 4.0 §4.2 defines the kinds.
///
/// The value *text* is reported verbatim and the consumer parses it, so this reports the one
/// thing the text cannot carry: whether the file wrote the value as a quoted character string.
/// That distinction is a fact about the card rather than an interpretation of it, and it is
/// load-bearing twice over — §4.2.1.2 continues character strings only, and a structural
/// keyword the standard gives a numeric or logical type to is not satisfied by a string that
/// spells the same characters. `BITPIX = '16'` is a character string, not the integer 16.
///
/// The kinds §4.2 lists beyond the character string — logical, integer, real, complex integer,
/// complex floating, and the undefined value of a blank field — are not distinguished here:
/// telling them apart is the parse the consumer does on the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueKind {
    /// A character-string value (§4.2.1): the value field opened with a single quote. The
    /// reported text is the unquoted content, with the doubled quotes resolved and the
    /// insignificant trailing blanks stripped.
    CharacterString,
    /// A value field that is not a character string — §4.2.2's logical through §4.2.6's
    /// complex floating value, and the undefined value of a blank field.
    Other,
    /// The keyword carries no value field at all. In a FITS header that is a record under a
    /// commentary name (`COMMENT`, `HISTORY`, the blank name; §4.4.2.4) whatever follows the
    /// name, and any other card whose bytes 9 and 10 are not the value indicator. In an XISF
    /// header it is a `FITSKeyword` element under one of those three names whose `value`
    /// attribute is absent, empty or blanks; `value="''"` is the null string and a value.
    /// The text is reported as the [comment](Keyword::comment).
    Commentary,
}

/// One keyword, as the file wrote it.
///
/// Values are the text in the file, with FITS quoting removed and trailing blanks stripped
/// per the standard's character-string value rules — and **not** reformatted. Re-rendering a
/// number through a formatter can lose digits, and the consumer is the one that parses.
///
/// This is why FITS permits `D` as the exponent character for double-precision values
/// (`1.234D+02`), which neither Go's nor Rust's float parser accepts: the `D` form is
/// reported as written. Translating it is the consumer's parse step.
///
/// The three texts live in **one** allocation, sliced by two offsets.
///
/// Three `String`s would be three heap allocations and three 24-byte headers per keyword, and
/// a keyword's texts are short enough that the allocator's minimum block dominates them. A
/// header of 49 000 `FITSKeyword` elements — legal, and inside every cap — made that the
/// second-largest buffer in the crate and put header parsing above the allocation bound
/// § Fuzzing sets. Packing them costs one `Box<str>` and two `u32`s instead.
///
/// The accessors return `&str` either way, so this is invisible from outside: `name()`,
/// `value()` and `comment()` keep their signatures, and the type keeps its derives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keyword {
    /// `name`, then `value`, then `comment`, concatenated.
    ///
    /// `Arc` rather than `Box`: one `<FITSKeyword>` reached through N `<Reference>` elements
    /// is N occurrences of the same text, and copying it per occurrence let a one-megabyte
    /// header retain a gigabyte. Sharing makes a repeat cost a refcount.
    pub(crate) buf: std::sync::Arc<str>,
    /// Where `name` ends and `value` begins.
    ///
    /// `usize`, not `u32`. A `u32` kept the struct two words smaller and bought a panic: a
    /// caller may raise `xml_header_bytes` or `fits_header_bytes` past 4 GiB, and an offset
    /// that does not fit then either wraps to the wrong substring or saturates to an index
    /// that splits a `char` boundary. Sixteen bytes a keyword is the wrong thing to trade for
    /// a reachable panic, and § The caps requires every narrowing of a file-declared length to
    /// be checked — the cheapest way to satisfy that here is not to narrow at all.
    pub(crate) name_end: usize,
    /// Where `value` ends. `comment` runs from here to the end of `buf` — and `None` is
    /// distinguished from an empty comment by this being `None`, not by the run being empty:
    /// a FITS card carrying no comment and one carrying an empty one are different cards.
    pub(crate) value_end: Option<usize>,
    pub(crate) origin: KeywordOrigin,
    /// What kind of value field the card carried.
    ///
    /// A copyable enum rather than the value's text, and it sits in the padding the three
    /// fields above leave: `size_of::<Keyword>()` is the same with it as without, which
    /// `keyword_stays_packed` holds to. A per-card `String` naming the kind would be an
    /// allocation per occurrence bounded by a cap, which is the class
    /// `docs/intentional-patterns.md` forbids.
    pub(crate) value_kind: ValueKind,
}

impl Keyword {
    /// The keyword name, trimmed of the space-filling FITS mandates. A `HIERARCH` card
    /// carries its full multi-word name here (`ESO DET EXP`), never the bare `HIERARCH`.
    pub fn name(&self) -> &str {
        &self.buf[..self.name_end]
    }

    /// The value text, verbatim. `HISTORY` and `COMMENT` carry an empty value by
    /// specification and their text lives in [`Keyword::comment`].
    pub fn value(&self) -> &str {
        let end = self.value_end.unwrap_or(self.buf.len());
        &self.buf[self.name_end..end]
    }

    /// The comment text. Always present for an XISF-sourced keyword, `comment` being
    /// mandatory in §11.6.1; absent only for a FITS card carrying none.
    pub fn comment(&self) -> Option<&str> {
        self.value_end.map(|e| &self.buf[e..])
    }

    /// Where this card came from.
    pub fn origin(&self) -> KeywordOrigin {
        self.origin
    }

    /// What kind of value field the card carried.
    ///
    /// The value text alone cannot answer it: the quotes are stripped from a character-string
    /// value, so `BITPIX = '16'` and `BITPIX = 16` report the same [`value`](Keyword::value)
    /// and are different cards. This crate reads a structural keyword only from the kind FITS
    /// 4.0 gives it, and reporting the kind is what lets a consumer make the same distinction.
    pub fn value_kind(&self) -> ValueKind {
        self.value_kind
    }
}

/// Building a keyword for the writer.
///
/// Three constructors for the three value kinds, because the kind chooses how a keyword is
/// serialized in both formats and nothing guesses it from the text. Each takes the text as the
/// reader reports it and validates nothing: whether a text can be written depends on the target
/// format and the conformance setting, so the plan judges it, exactly as it judges a keyword a
/// reader reported. A built keyword reports [`KeywordOrigin::Image`]. The writer never reads that
/// tag: a keyword belongs to the image or the document whose list holds it.
#[cfg(feature = "write")]
impl Keyword {
    /// A keyword whose value is a character string (FITS 4.0 §4.2.1), [`ValueKind::CharacterString`].
    ///
    /// `value` is the content, unquoted, as [`Keyword::value`] reports it: a FITS writer adds the
    /// quotes and doubles an embedded one. Nothing is trimmed, so a trailing blank stays and is
    /// the plan's to judge.
    ///
    /// ```
    /// use astroframe::{Keyword, KeywordOrigin, ValueKind};
    ///
    /// let observer = Keyword::string("OBSERVER", "O'Brien");
    /// assert_eq!(observer.value(), "O'Brien");
    /// assert_eq!(observer.value_kind(), ValueKind::CharacterString);
    /// assert_eq!(observer.comment(), None);
    /// assert_eq!(observer.origin(), KeywordOrigin::Image);
    /// ```
    pub fn string(name: &str, value: &str) -> Keyword {
        Keyword::new(
            name,
            value,
            None,
            KeywordOrigin::Image,
            ValueKind::CharacterString,
        )
    }

    /// A keyword whose value is not a character string, [`ValueKind::Other`]: a logical, an
    /// integer, a real, a complex pair, or the empty text of an undefined value.
    ///
    /// `text` is stored as given and [`Keyword::value`] reports it unchanged. A writer never
    /// reformats it, so `Keyword::literal("OBJECT", "M31")` is a bare token and is judged as one,
    /// never quoted on the caller's behalf.
    ///
    /// ```
    /// use astroframe::{Keyword, ValueKind};
    ///
    /// let exposure = Keyword::literal("EXPTIME", "300.0").with_comment("[s] exposure");
    /// assert_eq!(exposure.value(), "300.0");
    /// assert_eq!(exposure.value_kind(), ValueKind::Other);
    /// assert_eq!(exposure.comment(), Some("[s] exposure"));
    /// ```
    pub fn literal(name: &str, text: &str) -> Keyword {
        Keyword::new(name, text, None, KeywordOrigin::Image, ValueKind::Other)
    }

    /// A keyword with no value field, [`ValueKind::Commentary`], such as `COMMENT` or `HISTORY`.
    ///
    /// The text is the keyword's [comment](Keyword::comment), which is where the reader reports
    /// commentary text, and the value is empty.
    ///
    /// ```
    /// use astroframe::{Keyword, ValueKind};
    ///
    /// let history = Keyword::commentary("HISTORY", "calibrated");
    /// assert_eq!(history.value(), "");
    /// assert_eq!(history.comment(), Some("calibrated"));
    /// assert_eq!(history.value_kind(), ValueKind::Commentary);
    /// ```
    pub fn commentary(name: &str, text: &str) -> Keyword {
        Keyword::new(
            name,
            "",
            Some(text),
            KeywordOrigin::Image,
            ValueKind::Commentary,
        )
    }

    /// The same keyword with `comment` as its comment, replacing any it had.
    ///
    /// On a commentary keyword the comment is the text, so this replaces the text. The name, the
    /// value, the kind and the origin are kept.
    pub fn with_comment(self, comment: &str) -> Keyword {
        Keyword::new(
            self.name(),
            self.value(),
            Some(comment),
            self.origin,
            self.value_kind,
        )
    }
}

#[cfg(test)]
mod keyword_layout {
    use super::Keyword;

    /// `Keyword` is allocated once per card and a header may carry 4096 of them per image
    /// across 256 images, so its width is a cap-multiplied cost. The three texts are packed
    /// into one allocation for that reason, and the two one-byte enums beside them ride in
    /// the padding an `Arc<str>`, a `usize` and an `Option<usize>` leave — so carrying the
    /// value kind is free. This pins that: a field that grows the struct is a decision to
    /// take deliberately rather than to discover in a memory profile.
    #[test]
    fn keyword_stays_packed() {
        assert_eq!(size_of::<Keyword>(), 48);
    }
}

/// The keywords reported against one image, held as the two pieces the report concatenates
/// rather than as one merged list.
///
/// § FITS decisions requires both headers' cards to be reported at an image extension — the
/// extension's own followed by the primary's — so the primary's list is a root list that
/// applies to **every** image in the file, which is the same arithmetic root `<Metadata>` has
/// on the XISF side and the same answer [`PropertySet`] gives to it. `FITS header cards` is
/// 4096 and `Images per source` is 256, and nothing bounds their product: a primary carrying
/// 4090 `HISTORY` cards followed by 256 zero-width `IMAGE` extensions — one 2880-byte block
/// each, every count inside its cap — allocated 53 MB and held 52 MB live from a 1.07 MB
/// input. Sharing the built `Keyword` values does not touch it, their texts being `Arc<str>`
/// already; what multiplies is the concatenation.
///
/// It splits far more simply than the property merge does: the two pieces never interleave, so
/// there is no split index, only `own` then `inherited`. That order is the reported one and it
/// is load-bearing — [`crate::Header::keyword`] returns the first match in stored order, which is
/// what makes an extension's own `EXPTIME` win over the primary's.
///
/// An XISF image and a FITS primary both leave `inherited` empty: an XISF image's keywords are
/// its own children and the `Reference` elements standing in for root-level ones, all of them
/// at positions inside that image, and a primary header inherits from nothing.
#[derive(Clone, Default)]
pub(crate) struct KeywordSet {
    pub(crate) own: std::sync::Arc<[Keyword]>,
    pub(crate) inherited: std::sync::Arc<[Keyword]>,
}

impl KeywordSet {
    /// The reported list, in stored order.
    pub(crate) fn view(&self) -> Keywords<'_> {
        Keywords {
            own: &self.own,
            inherited: &self.inherited,
        }
    }
}

/// Printed as the one list it reports, so a `Header`'s `Debug` does not expose the split.
impl std::fmt::Debug for KeywordSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.view(), f)
    }
}

/// The keywords that apply to one image, in stored order — what [`crate::Header::keywords`]
/// reports.
///
/// A borrowed view rather than a slice, and that is a memory bound rather than a style: the
/// concatenated list is not stored anywhere, because storing it costs every image extension a
/// copy of the whole primary header. See `KeywordSet` for the arithmetic.
///
/// It reads like a slice — [`len`](Self::len), [`get`](Self::get), indexing, and `iter()` — and
/// the elements it yields borrow from the `Header`, not from the view, so a view is free to be
/// copied, passed and dropped.
#[derive(Clone, Copy)]
pub struct Keywords<'a> {
    own: &'a [Keyword],
    inherited: &'a [Keyword],
}

impl<'a> Keywords<'a> {
    /// How many keywords are reported.
    pub fn len(self) -> usize {
        self.own.len() + self.inherited.len()
    }

    /// Whether the image reports none.
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// The keyword at `index` in stored order.
    pub fn get(self, index: usize) -> Option<&'a Keyword> {
        match index.checked_sub(self.own.len()) {
            None => self.own.get(index),
            Some(rest) => self.inherited.get(rest),
        }
    }

    /// The keywords, in stored order.
    pub fn iter(self) -> KeywordIter<'a> {
        KeywordIter {
            inner: self.own.iter().chain(self.inherited),
            left: self.len(),
        }
    }
}

/// What [`Keywords::iter`] returns: the two pieces, back to back.
///
/// A named type rather than an alias for the `Chain` that implements it. The alias made the
/// *number of internal pieces* part of the public contract — a `KeywordSet` that split three
/// ways instead of two would be a breaking change to a type callers can name — and `Chain`
/// carries no [`ExactSizeIterator`], although [`Keywords::len`] is O(1) and the length is
/// known before the first step.
#[derive(Clone, Debug)]
pub struct KeywordIter<'a> {
    inner: std::iter::Chain<std::slice::Iter<'a, Keyword>, std::slice::Iter<'a, Keyword>>,
    left: usize,
}

impl<'a> Iterator for KeywordIter<'a> {
    type Item = &'a Keyword;

    fn next(&mut self) -> Option<&'a Keyword> {
        let next = self.inner.next()?;
        self.left -= 1;
        Some(next)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl DoubleEndedIterator for KeywordIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        let next = self.inner.next_back()?;
        self.left -= 1;
        Some(next)
    }
}

impl ExactSizeIterator for KeywordIter<'_> {}

impl std::iter::FusedIterator for KeywordIter<'_> {}

impl<'a> IntoIterator for Keywords<'a> {
    type Item = &'a Keyword;
    type IntoIter = KeywordIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl std::ops::Index<usize> for Keywords<'_> {
    type Output = Keyword;

    fn index(&self, index: usize) -> &Keyword {
        self.get(index)
            .unwrap_or_else(|| panic!("keyword index {index} is past the reported {}", self.len()))
    }
}

/// Printed as one list, so the split is invisible from outside exactly as it is from the
/// accessors.
impl std::fmt::Debug for Keywords<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// Which of XISF's scopes a property was found in.
///
/// The specification has three (§11.4) — root, `Image` and `Metadata` — but only two are
/// ever *reported against an image*: an image's own child properties, and root-level
/// `Metadata`-scope ones. A root-level property reaching an image through a `Reference` is
/// tagged with the scope of the element it attaches to, and an **unreferenced** root-level
/// property is attached to no image and is not reported at all, so no path produces a root
/// scope. See [`docs/implementation-decisions.md`](https://github.com/macourteau/astroframe-rs/blob/main/docs/implementation-decisions.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PropertyScope {
    /// A `Property` child of the selected `<Image>`, or one reaching it by `Reference`.
    Image,
    /// A root-level `Property` inside the mandatory `<Metadata>` element.
    Metadata,
}

/// A property's declared type, from the specification's own closed vocabulary.
///
/// §11.1.1 makes the `type` attribute the name of an XISF property type, and §8.4.4 has
/// already closed that vocabulary, so a decoder modelling it as free text is declining to
/// read a decision the standard made. [`PropertyType::Other`] is what keeps the report
/// lossless for a name this version does not recognize.
///
/// Tables 3 through 8 give many names an **alternate spelling** — `Byte` for `UInt8`,
/// `Complex` for `Complex64`, `Vector` for `F64Vector`, `Matrix` for `F64Matrix` and the
/// rest. Both spellings name one type and both resolve to the one variant: which spelling a
/// writer chose says nothing about the value, and the value is reported verbatim regardless.
///
/// There is **no `Table` variant**: §11.1 excludes table properties from `Property`
/// altogether, so an element spelling `type="Table"` is non-conforming and lands in `Other`
/// like any other unrecognized name.
///
/// Adding a variant later reclassifies files that used to land in `Other`, so `Other` is a
/// value to report and to log — never a stable thing for a consumer to match on.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[allow(missing_docs)] // one line per specification type name would say only the name again
pub enum PropertyType {
    // §8.4.4.1 Table 3 — scalars
    Boolean,
    Int8,
    /// Also spelled `Byte`.
    UInt8,
    /// Also spelled `Short`.
    Int16,
    /// Also spelled `UShort`.
    UInt16,
    /// Also spelled `Int`.
    Int32,
    /// Also spelled `UInt`.
    UInt32,
    Int64,
    UInt64,
    Int128,
    UInt128,
    /// Also spelled `Float`.
    Float32,
    /// Also spelled `Double`.
    Float64,
    /// Also spelled `Quad`.
    Float128,

    // §8.4.4.2 Table 4 — complex
    Complex32,
    /// Also spelled `Complex`.
    Complex64,
    Complex128,

    // §8.4.4.3 Table 5, §8.4.4.4 Table 6
    String,
    TimePoint,

    // §8.4.4.5 Table 7 — vectors
    I8Vector,
    /// Also spelled `ByteArray`.
    UI8Vector,
    I16Vector,
    UI16Vector,
    /// Also spelled `IVector`.
    I32Vector,
    /// Also spelled `UIVector`.
    UI32Vector,
    I64Vector,
    UI64Vector,
    I128Vector,
    UI128Vector,
    F32Vector,
    /// Also spelled `Vector`.
    F64Vector,
    F128Vector,
    C32Vector,
    C64Vector,
    C128Vector,

    // §8.4.4.6 Table 8 — matrices
    I8Matrix,
    /// Also spelled `ByteMatrix`.
    UI8Matrix,
    I16Matrix,
    UI16Matrix,
    /// Also spelled `IMatrix`.
    I32Matrix,
    /// Also spelled `UIMatrix`.
    UI32Matrix,
    I64Matrix,
    UI64Matrix,
    I128Matrix,
    UI128Matrix,
    F32Matrix,
    /// Also spelled `Matrix`.
    F64Matrix,
    F128Matrix,
    C32Matrix,
    C64Matrix,
    C128Matrix,

    /// A type name this version does not recognize, carrying the file's own text.
    ///
    /// Shared rather than owned, for the reason [`Property`] gives: this text is an XML
    /// attribute value, and one `<Property>` reached by many `<Reference>` elements carries it
    /// once per occurrence.
    Other(std::sync::Arc<str>),
}

impl PropertyType {
    /// The bytes one item of a vector or matrix type takes: the component width for a real type,
    /// 1 to 16, and twice that for a complex type, 8 to 32 (§8.4.4.2), the same for a matrix as
    /// for a vector. `None` for every other type, whose block has no length the type implies: a
    /// `String`'s is the block's, and a type this crate does not define is read by no table.
    #[cfg(all(feature = "xisf", any(feature = "read", feature = "write")))]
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

    /// Classify a `type` attribute's text.
    ///
    /// Both a primary specification name and its alternate spelling resolve to the same
    /// variant; anything else is preserved verbatim in [`PropertyType::Other`].
    #[must_use]
    pub fn classify(name: &str) -> PropertyType {
        use PropertyType as P;
        match name {
            "Boolean" => P::Boolean,
            "Int8" => P::Int8,
            "UInt8" | "Byte" => P::UInt8,
            "Int16" | "Short" => P::Int16,
            "UInt16" | "UShort" => P::UInt16,
            "Int32" | "Int" => P::Int32,
            "UInt32" | "UInt" => P::UInt32,
            "Int64" => P::Int64,
            "UInt64" => P::UInt64,
            "Int128" => P::Int128,
            "UInt128" => P::UInt128,
            "Float32" | "Float" => P::Float32,
            "Float64" | "Double" => P::Float64,
            "Float128" | "Quad" => P::Float128,

            "Complex32" => P::Complex32,
            "Complex64" | "Complex" => P::Complex64,
            "Complex128" => P::Complex128,

            "String" => P::String,
            "TimePoint" => P::TimePoint,

            "I8Vector" => P::I8Vector,
            "UI8Vector" | "ByteArray" => P::UI8Vector,
            "I16Vector" => P::I16Vector,
            "UI16Vector" => P::UI16Vector,
            "I32Vector" | "IVector" => P::I32Vector,
            "UI32Vector" | "UIVector" => P::UI32Vector,
            "I64Vector" => P::I64Vector,
            "UI64Vector" => P::UI64Vector,
            "I128Vector" => P::I128Vector,
            "UI128Vector" => P::UI128Vector,
            "F32Vector" => P::F32Vector,
            "F64Vector" | "Vector" => P::F64Vector,
            "F128Vector" => P::F128Vector,
            "C32Vector" => P::C32Vector,
            "C64Vector" => P::C64Vector,
            "C128Vector" => P::C128Vector,

            "I8Matrix" => P::I8Matrix,
            "UI8Matrix" | "ByteMatrix" => P::UI8Matrix,
            "I16Matrix" => P::I16Matrix,
            "UI16Matrix" => P::UI16Matrix,
            "I32Matrix" | "IMatrix" => P::I32Matrix,
            "UI32Matrix" | "UIMatrix" => P::UI32Matrix,
            "I64Matrix" => P::I64Matrix,
            "UI64Matrix" => P::UI64Matrix,
            "I128Matrix" => P::I128Matrix,
            "UI128Matrix" => P::UI128Matrix,
            "F32Matrix" => P::F32Matrix,
            "F64Matrix" | "Matrix" => P::F64Matrix,
            "F128Matrix" => P::F128Matrix,
            "C32Matrix" => P::C32Matrix,
            "C64Matrix" => P::C64Matrix,
            "C128Matrix" => P::C128Matrix,

            other => P::Other(std::sync::Arc::from(other)),
        }
    }

    /// The type's name as §8.4.4 spells it: the primary name, never an alternate spelling.
    ///
    /// The inverse of [`PropertyType::classify`] for every name the specification defines, so
    /// a type read from `ByteArray` answers `UI8Vector`. [`PropertyType::Other`] answers the
    /// text it carries, verbatim.
    ///
    /// ```
    /// use astroframe::PropertyType;
    ///
    /// assert_eq!(PropertyType::Float64.as_str(), "Float64");
    /// assert_eq!(PropertyType::classify("ByteArray").as_str(), "UI8Vector");
    /// assert_eq!(PropertyType::classify("Quaternion").as_str(), "Quaternion");
    /// ```
    pub fn as_str(&self) -> &str {
        use PropertyType as P;
        match self {
            P::Boolean => "Boolean",
            P::Int8 => "Int8",
            P::UInt8 => "UInt8",
            P::Int16 => "Int16",
            P::UInt16 => "UInt16",
            P::Int32 => "Int32",
            P::UInt32 => "UInt32",
            P::Int64 => "Int64",
            P::UInt64 => "UInt64",
            P::Int128 => "Int128",
            P::UInt128 => "UInt128",
            P::Float32 => "Float32",
            P::Float64 => "Float64",
            P::Float128 => "Float128",
            P::Complex32 => "Complex32",
            P::Complex64 => "Complex64",
            P::Complex128 => "Complex128",
            P::String => "String",
            P::TimePoint => "TimePoint",
            P::I8Vector => "I8Vector",
            P::UI8Vector => "UI8Vector",
            P::I16Vector => "I16Vector",
            P::UI16Vector => "UI16Vector",
            P::I32Vector => "I32Vector",
            P::UI32Vector => "UI32Vector",
            P::I64Vector => "I64Vector",
            P::UI64Vector => "UI64Vector",
            P::I128Vector => "I128Vector",
            P::UI128Vector => "UI128Vector",
            P::F32Vector => "F32Vector",
            P::F64Vector => "F64Vector",
            P::F128Vector => "F128Vector",
            P::C32Vector => "C32Vector",
            P::C64Vector => "C64Vector",
            P::C128Vector => "C128Vector",
            P::I8Matrix => "I8Matrix",
            P::UI8Matrix => "UI8Matrix",
            P::I16Matrix => "I16Matrix",
            P::UI16Matrix => "UI16Matrix",
            P::I32Matrix => "I32Matrix",
            P::UI32Matrix => "UI32Matrix",
            P::I64Matrix => "I64Matrix",
            P::UI64Matrix => "UI64Matrix",
            P::I128Matrix => "I128Matrix",
            P::UI128Matrix => "UI128Matrix",
            P::F32Matrix => "F32Matrix",
            P::F64Matrix => "F64Matrix",
            P::F128Matrix => "F128Matrix",
            P::C32Matrix => "C32Matrix",
            P::C64Matrix => "C64Matrix",
            P::C128Matrix => "C128Matrix",
            P::Other(name) => name,
        }
    }
}

/// A property's value, and where it is.
///
/// Four values, and each says where the bytes are:
///
/// | Value | Meaning | Produced by |
/// | --- | --- | --- |
/// | [`Text`](Self::Text) | The `value` attribute or the character data, verbatim | The reader; a caller building a property |
/// | [`Block`](Self::Block) | The file stores the value as a data block this crate reads. The description is here; the bytes stay in the file | The reader only |
/// | [`Bytes`](Self::Bytes) | A block's bytes, with their dimensions and byte order | A fetch of a block; a caller building a property |
/// | [`Unavailable`](Self::Unavailable) | The file declares a block this crate does not read, and why | The reader only |
///
/// A header never holds `Bytes`. Reading a header and holding megabytes of metadata are
/// different costs, and the type keeps them apart. The declared type stays where it always is,
/// on [`Property::property_type`], and a `value` attribute wins over a `location` attribute on
/// the same element.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PropertyValue {
    /// Verbatim text — the `value` attribute or the element's character data, after XML
    /// entity unescaping and never parsed per the declared [`PropertyType`]. Re-rendering a
    /// number through a formatter can lose digits, and the consumer is the one that parses;
    /// `type` is reported so it can.
    ///
    /// `Arc<str>` rather than `String`, and the one place in this crate where sharing is
    /// visible from outside. It is the largest of the multiplied texts: a `value` at exactly
    /// the `Attribute value length` cap, on a root `<Property>` reached by 4096 in-image
    /// `<Reference>` elements, is 4 GB of copies from a 4 MB header. A pattern match spells
    /// `PropertyValue::Text(text)` and gets an `Arc<str>`, which derefs to `&str` — see
    /// § Deliberate divergences from prior art.
    Text(std::sync::Arc<str>),
    /// The value is a data block in the file (XISF §10), described here. No byte of it is held:
    /// the header phase reads the description and never the block, so a header-only sweep over
    /// a frame costs what its header costs and a prefix cut off before the block still reports
    /// it.
    Block(PropertyBlock),
    /// A block's bytes, in memory.
    Bytes(BlockBytes),
    /// The file declares a block this crate does not read, for the reason carried.
    ///
    /// Reported rather than dropped, so a consumer can tell "the file does not carry
    /// `Processing:History`" from "it does and this crate does not read it". Both reasons are
    /// known from the header alone.
    Unavailable(PropertyUnavailable),
}

impl PropertyValue {
    /// The stored text, or `None` when the value is not text.
    ///
    /// A **projection**, not a parse: it hands back the characters the file wrote, which is
    /// the same thing [`PropertyValue::Text`] carries. Turning those characters into a number
    /// or a timestamp means choosing a grammar, and choosing one is the consumer's job — so
    /// there is deliberately no `as_f64` beside this.
    ///
    /// It exists because the alternative at every call site is a match on a
    /// `#[non_exhaustive]` enum with a mandatory wildcard arm, written to reach a `&str`.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            PropertyValue::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The block's description, or `None` when the value is not a block in the file.
    pub fn as_block(&self) -> Option<&PropertyBlock> {
        match self {
            PropertyValue::Block(block) => Some(block),
            _ => None,
        }
    }

    /// The block's bytes, or `None` when the value does not hold them.
    pub fn as_bytes(&self) -> Option<&BlockBytes> {
        match self {
            PropertyValue::Bytes(bytes) => Some(bytes),
            _ => None,
        }
    }
}

/// Why a property's block is not read.
///
/// Both reasons are known from the header alone, and neither is a property of the source: a
/// block this crate would read from one source it reads from any. A block it cannot reach on a
/// particular source is a failed fetch instead, with the error class saying why.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PropertyUnavailable {
    /// The location is `url(…)` or `path(…)`, which §10.2 forbids in a monolithic unit.
    ///
    /// Nothing is fetched or opened, and the address is not reported: following a path named
    /// by the file would hand a file-read primitive to whoever wrote the file.
    External,
    /// The element declares a block and the declaration cannot be read: a `location` that is
    /// not a §10.3 form, an inline encoding other than `base64` or `hex`, `embedded` with no
    /// `Data` child or no readable `encoding`, a `byteOrder` other than `little` or `big`, or
    /// dimensions the declared type needs and the element does not state readably.
    InvalidDeclared,
}

/// The byte order of a block's items (XISF §10.4).
///
/// Reported as declared and never applied: no byte of a property block is swapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum ByteOrder {
    /// `byteOrder="little"`, and what an absent attribute means.
    #[default]
    Little,
    /// `byteOrder="big"`.
    Big,
}

/// The shape a block-valued property declares, from the attributes its type calls for.
///
/// | Declared type | Dimensions |
/// | --- | --- |
/// | A vector type (§8.4.4.5, Table 7) | `Vector`, from `length` (§11.1.8) |
/// | A matrix type (§8.4.4.6, Table 8) | `Matrix`, from `rows` and `columns` (§11.1.9); the bytes are in row order |
/// | `String` (§11.1.6) | `Unspecified`: the length is the block's |
/// | A scalar, complex or `TimePoint` type | `Unspecified`. §11.1.4, §11.1.5 and §11.1.7 require a `value` attribute, so the element is non-conforming, and it is reported as written |
/// | [`PropertyType::Other`] | `Vector` when the element states `length`, otherwise `Matrix` when it states both `rows` and `columns`, otherwise `Unspecified` |
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BlockDimensions {
    /// No dimensions: the block's length is the value's.
    Unspecified,
    /// A vector of `length` items.
    Vector {
        /// The item count.
        length: u64,
    },
    /// A matrix of `rows` × `columns` items, in row order.
    Matrix {
        /// The row count.
        rows: u64,
        /// The column count.
        columns: u64,
    },
}

/// The description of a block-valued property: what the header says about the block, and none
/// of its bytes.
///
/// Reference-counted, so an element reached through many `Reference` elements is one
/// description shared by every occurrence, and a clone is a refcount. It is only ever built by
/// a reader. Two compare equal when they describe the same block the same way; which reader
/// reported them is not part of equality, so the headers of two readers over the same bytes
/// compare equal.
#[derive(Clone, PartialEq, Eq)]
pub struct PropertyBlock {
    pub(crate) description: std::sync::Arc<BlockDescription>,
}

impl PropertyBlock {
    /// The declared dimensions; see [`BlockDimensions`] for how the declared type picks them.
    pub fn dimensions(&self) -> BlockDimensions {
        self.description.dimensions
    }

    /// The `byteOrder` attribute, [`ByteOrder::Little`] when it is absent (§10.4).
    ///
    /// Reported for single-byte types too, where §10.4 calls it immaterial: it is what the file
    /// says.
    pub fn byte_order(&self) -> ByteOrder {
        self.description.byte_order
    }

    /// The attachment's byte offset in the file, or `None` when the block is held in the
    /// header (an `inline` or `embedded` location).
    pub fn position(&self) -> Option<u64> {
        match self.description.stored {
            BlockStore::Attachment { position, .. } => Some(position),
            BlockStore::Held { .. } => None,
        }
    }
}

/// Printed without the encoded text of a block held in the header, which can run to megabytes:
/// its length stands in for it.
impl std::fmt::Debug for PropertyBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let d = &*self.description;
        let mut out = f.debug_struct("PropertyBlock");
        out.field("dimensions", &d.dimensions)
            .field("item_size", &d.item_size)
            .field("byte_order", &d.byte_order);
        match &d.stored {
            BlockStore::Attachment { position, size } => {
                out.field("position", position).field("size", size);
            }
            BlockStore::Held {
                form,
                encoding,
                text,
            } => {
                out.field("held", form)
                    .field("encoding", encoding)
                    .field("text_len", &text.len());
            }
        }
        out.field("compression", &d.compression)
            .field("subblocks", &d.subblocks)
            .field("checksum", &d.checksum)
            .field("reader", &d.reader.0)
            .finish()
    }
}

/// Which reader reported a [`PropertyBlock`].
///
/// Each reader draws one at construction. A description carries it so that a fetch can refuse
/// one from another reader: an attachment offset from one file, applied to another source,
/// would return unrelated bytes under this property's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ReaderId(pub(crate) u64);

/// What the header phase keeps of a block-valued property.
///
/// The header phase reads only what [`PropertyBlock`] reports: the location form, the
/// dimensions and the byte order. The stored-form attributes — `compression`, `subblocks` and
/// `checksum` — are kept as the file's verbatim text and parsed by the fetch, so a fault in one
/// of them is that fetch's error and never a declined image or a failed construction.
#[cfg_attr(not(all(feature = "read", feature = "xisf")), allow(dead_code))]
pub(crate) struct BlockDescription {
    pub(crate) reader: ReaderId,
    pub(crate) dimensions: BlockDimensions,
    /// The bytes one item of the declared type takes, for a vector or matrix type (§8.4.4.2,
    /// §8.4.4.5, §8.4.4.6), and `None` for every other type: what the fetch multiplies the
    /// dimensions by to learn how long the block must be. The type itself stays on the
    /// `Property`.
    pub(crate) item_size: Option<u8>,
    pub(crate) byte_order: ByteOrder,
    pub(crate) stored: BlockStore,
    /// Read from the child `Data` element for an `embedded` block and from the `Property`
    /// element otherwise (§10.6), as the pixel path reads them.
    pub(crate) compression: Option<std::sync::Arc<str>>,
    /// From the same element as `compression`.
    pub(crate) subblocks: Option<std::sync::Arc<str>>,
    /// From the `Property` element in every location form, as the pixel path reads it from
    /// `Image` (§10.5 does not move it).
    pub(crate) checksum: Option<std::sync::Arc<str>>,
}

/// Every field but the reader: the same block described the same way is one value, whichever
/// reader reported it.
impl PartialEq for BlockDescription {
    fn eq(&self, other: &Self) -> bool {
        self.dimensions == other.dimensions
            && self.item_size == other.item_size
            && self.byte_order == other.byte_order
            && self.stored == other.stored
            && self.compression == other.compression
            && self.subblocks == other.subblocks
            && self.checksum == other.checksum
    }
}

impl Eq for BlockDescription {}

/// Where a block-valued property's stored bytes are (§10.3).
#[derive(PartialEq, Eq)]
#[cfg_attr(not(all(feature = "read", feature = "xisf")), allow(dead_code))]
pub(crate) enum BlockStore {
    /// `attachment:<position>:<size>`. Neither number is compared with the source here: the
    /// header phase reads no byte at the offset, and a block past the end of a truncated
    /// prefix is still reported.
    Attachment { position: u64, size: u64 },
    /// `inline:<encoding>` or `embedded`: the encoded text, once per element and shared by
    /// every occurrence — the cost of a character-data `String` value. The header phase does
    /// not decode it.
    Held {
        form: HeldForm,
        encoding: TextEncoding,
        text: std::sync::Arc<str>,
    },
}

/// Which of the two in-header location forms holds a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(all(feature = "read", feature = "xisf")), allow(dead_code))]
pub(crate) enum HeldForm {
    /// The property element's own character data.
    Inline,
    /// A child `Data` element's character data.
    Embedded,
}

/// How a block held in the header spells its bytes (§10.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(all(feature = "read", feature = "xisf")), allow(dead_code))]
pub(crate) enum TextEncoding {
    Base64,
    Hex,
}

/// A block's bytes, owned and shared.
///
/// The bytes sit behind a reference count and borrow nothing from the reader that fetched
/// them, so they outlive it, and a clone of a [`Property`] carrying them copies no byte.
/// Nothing is swapped or decoded: the bytes are the block as stored, after the checksum,
/// decompression and unshuffling the file declares, beside the dimensions and byte order it
/// declares. Two are equal when their dimensions, byte order and contents are all equal.
#[derive(Clone, PartialEq, Eq)]
pub struct BlockBytes {
    /// The dimensions, the byte order, and the buffer the fetch produced, wrapped rather than
    /// copied. One pointer rather than three fields, because a `PropertyValue` is as wide as its
    /// widest variant and every reported `Property` carries one: inline, these would add 16
    /// bytes to each of up to `XML element count` properties, `Bytes` or not.
    pub(crate) shared: std::sync::Arc<(BlockDimensions, ByteOrder, Vec<u8>)>,
}

impl BlockBytes {
    /// The bytes, exactly as the block holds them.
    pub fn as_slice(&self) -> &[u8] {
        &self.shared.2
    }

    /// The dimensions the bytes were declared with.
    pub fn dimensions(&self) -> BlockDimensions {
        self.shared.0
    }

    /// The byte order the bytes were declared with. Nothing has been swapped.
    pub fn byte_order(&self) -> ByteOrder {
        self.shared.1
    }
}

#[cfg(feature = "write")]
impl BlockBytes {
    /// Bytes for the writer to store as a block, beside the dimensions and byte order a reader
    /// reports for them.
    ///
    /// The buffer is wrapped, not copied. Nothing is checked here: whether the length agrees with
    /// the dimensions and the property's type is the plan's question, and the writer never swaps a
    /// property block's bytes, so `byte_order` states the order they are already in.
    ///
    /// ```
    /// use astroframe::{BlockBytes, BlockDimensions, ByteOrder};
    ///
    /// let solution = BlockBytes::new(
    ///     vec![0; 16],
    ///     BlockDimensions::Vector { length: 2 },
    ///     ByteOrder::Little,
    /// );
    /// assert_eq!(solution.as_slice().len(), 16);
    /// assert_eq!(solution.dimensions(), BlockDimensions::Vector { length: 2 });
    /// ```
    pub fn new(bytes: Vec<u8>, dimensions: BlockDimensions, byte_order: ByteOrder) -> BlockBytes {
        BlockBytes {
            shared: std::sync::Arc::new((dimensions, byte_order, bytes)),
        }
    }
}

/// Prints the length of the bytes, never their contents: a block can be megabytes, and a
/// `Debug` of a header or a list of properties should stay readable.
impl std::fmt::Debug for BlockBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlockBytes")
            .field("dimensions", &self.dimensions())
            .field("byte_order", &self.byte_order())
            .field("len", &self.as_slice().len())
            .finish()
    }
}

/// The shape of the property-block types, graded from outside the crate, where
/// `#[non_exhaustive]` binds. Each block fails to compile for the one reason it names, so each
/// passes only while that rule holds.
///
/// Every public enum of the four is `#[non_exhaustive]`: a match naming each variant still
/// needs a wildcard arm.
///
/// ```compile_fail
/// fn f(v: &astroframe::PropertyValue) -> u8 {
///     use astroframe::PropertyValue as V;
///     match v { V::Text(_) => 0, V::Block(_) => 1, V::Bytes(_) => 2, V::Unavailable(_) => 3 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(v: astroframe::PropertyUnavailable) -> u8 {
///     use astroframe::PropertyUnavailable as U;
///     match v { U::External => 0, U::InvalidDeclared => 1 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(v: astroframe::ByteOrder) -> u8 {
///     match v { astroframe::ByteOrder::Little => 0, astroframe::ByteOrder::Big => 1 }
/// }
/// ```
///
/// ```compile_fail
/// fn f(v: astroframe::BlockDimensions) -> u8 {
///     use astroframe::BlockDimensions as D;
///     match v { D::Unspecified => 0, D::Vector { .. } => 1, D::Matrix { .. } => 2 }
/// }
/// ```
///
/// The declared type stays on `Property::property_type` and is not repeated on either the
/// description or the bytes.
///
/// ```compile_fail
/// fn f(b: &astroframe::PropertyBlock) { let _ = b.property_type(); }
/// ```
///
/// ```compile_fail
/// fn f(b: &astroframe::BlockBytes) { let _ = b.property_type(); }
/// ```
#[cfg(doctest)]
struct PropertyBlockShape;

#[cfg(test)]
mod property_blocks {
    use super::*;
    use std::fmt::Debug;
    use std::hash::Hash;
    use std::sync::Arc;

    fn bytes(dimensions: BlockDimensions, byte_order: ByteOrder, bytes: &[u8]) -> BlockBytes {
        BlockBytes {
            shared: Arc::new((dimensions, byte_order, bytes.to_vec())),
        }
    }

    fn block(reader: u64, position: u64) -> PropertyBlock {
        PropertyBlock {
            description: Arc::new(BlockDescription {
                reader: ReaderId(reader),
                dimensions: BlockDimensions::Vector { length: 2 },
                item_size: Some(1),
                byte_order: ByteOrder::Big,
                stored: BlockStore::Attachment { position, size: 2 },
                compression: None,
                subblocks: None,
                checksum: None,
            }),
        }
    }

    fn property(value: PropertyValue) -> Property {
        Property {
            id: Arc::from("P"),
            property_type: PropertyType::UI8Vector,
            value,
            format: None,
            comment: None,
            scope: PropertyScope::Image,
        }
    }

    /// A `PropertyValue` is carried by every reported `Property`, so its width is an
    /// element-count-multiplied cost: the two text-sized variants set it, and a block's
    /// description and bytes are one pointer each.
    #[test]
    fn a_value_stays_as_narrow_as_its_text() {
        assert_eq!(size_of::<PropertyValue>(), 24);
    }

    /// The four variants and no other: this match has no wildcard arm, so a fifth variant is
    /// a compile error here.
    #[test]
    fn a_value_is_one_of_four_and_each_projection_answers_for_its_own() {
        let values = [
            PropertyValue::Text(Arc::from("t")),
            PropertyValue::Block(block(0, 64)),
            PropertyValue::Bytes(bytes(BlockDimensions::Unspecified, ByteOrder::Little, b"b")),
            PropertyValue::Unavailable(PropertyUnavailable::External),
        ];
        for value in &values {
            let (text, block, held) = match value {
                PropertyValue::Text(_) => (true, false, false),
                PropertyValue::Block(_) => (false, true, false),
                PropertyValue::Bytes(_) => (false, false, true),
                PropertyValue::Unavailable(_) => (false, false, false),
            };
            assert_eq!(value.as_str().is_some(), text, "{value:?}");
            assert_eq!(value.as_block().is_some(), block, "{value:?}");
            assert_eq!(value.as_bytes().is_some(), held, "{value:?}");
        }
        assert_eq!(values[0].as_str(), Some("t"));
        assert_eq!(
            values[1].as_block().and_then(PropertyBlock::position),
            Some(64)
        );
        assert_eq!(
            values[2].as_bytes().map(BlockBytes::as_slice),
            Some(&b"b"[..])
        );
        // The reason is carried, and both are matched without a wildcard.
        for reason in [
            PropertyUnavailable::External,
            PropertyUnavailable::InvalidDeclared,
        ] {
            match reason {
                PropertyUnavailable::External | PropertyUnavailable::InvalidDeclared => {}
            }
        }
        for dimensions in [
            BlockDimensions::Unspecified,
            BlockDimensions::Vector { length: 1 },
            BlockDimensions::Matrix {
                rows: 1,
                columns: 2,
            },
        ] {
            match dimensions {
                BlockDimensions::Unspecified
                | BlockDimensions::Vector { .. }
                | BlockDimensions::Matrix { .. } => {}
            }
        }
        match ByteOrder::default() {
            ByteOrder::Little => {}
            ByteOrder::Big => panic!("the default byte order is §10.4's, little-endian"),
        }
    }

    /// The traits each type promises, checked by the compiler.
    #[test]
    fn each_type_has_the_traits_it_promises() {
        fn small<T: Clone + Copy + Debug + PartialEq + Eq + Hash>() {}
        fn shared<T: Clone + Debug + PartialEq + Eq + Send + Sync + 'static>() {}
        fn defaulted<T: Default>() {}
        small::<PropertyUnavailable>();
        small::<ByteOrder>();
        small::<BlockDimensions>();
        defaulted::<ByteOrder>();
        shared::<PropertyValue>();
        shared::<PropertyBlock>();
        // `'static`: the bytes borrow nothing, so they outlive whatever produced them.
        shared::<BlockBytes>();
    }

    /// Equal when the dimensions, the byte order and the contents are all equal, and unequal
    /// when any of the three differs.
    #[test]
    fn block_bytes_are_equal_by_dimensions_byte_order_and_contents() {
        let vector = BlockDimensions::Vector { length: 2 };
        let one = bytes(vector, ByteOrder::Big, &[1, 2]);
        assert_eq!(one, bytes(vector, ByteOrder::Big, &[1, 2]));
        assert_ne!(
            one,
            bytes(BlockDimensions::Unspecified, ByteOrder::Big, &[1, 2])
        );
        assert_ne!(one, bytes(vector, ByteOrder::Little, &[1, 2]));
        assert_ne!(one, bytes(vector, ByteOrder::Big, &[1, 3]));
    }

    #[test]
    fn the_debug_of_block_bytes_prints_the_length_and_not_the_contents() {
        let printed = format!(
            "{:?}",
            bytes(BlockDimensions::Unspecified, ByteOrder::Little, b"SECRET!")
        );
        assert!(printed.contains("len: 7"), "{printed}");
        for leak in ["SECRET", "83", "[", "bytes"] {
            assert!(
                !printed.contains(leak),
                "{printed} prints the contents ({leak})"
            );
        }
    }

    /// Cloning a property that carries bytes copies none: the clone's slice is the same
    /// allocation.
    #[test]
    fn a_clone_of_a_property_carrying_bytes_copies_no_byte() {
        let original = property(PropertyValue::Bytes(bytes(
            BlockDimensions::Vector { length: 3 },
            ByteOrder::Little,
            &[1, 2, 3],
        )));
        let clone = original.clone();
        let slice = |p: &Property| p.value().as_bytes().expect("bytes").as_slice().as_ptr();
        assert_eq!(slice(&original), slice(&clone));
        drop(original);
        assert_eq!(
            clone.value().as_bytes().map(BlockBytes::as_slice),
            Some(&[1u8, 2, 3][..])
        );
    }

    /// The description is reference-counted: a clone is the same description, and two
    /// descriptions of one block by different readers compare equal while staying distinct.
    #[test]
    fn a_description_is_shared_and_its_reader_is_not_part_of_equality() {
        let one = block(1, 64);
        assert!(Arc::ptr_eq(&one.description, &one.clone().description));
        assert_eq!(one, block(2, 64));
        assert_ne!(one, block(1, 65));
        let printed = format!("{one:?}");
        assert!(printed.contains("position: 64"), "{printed}");
    }

    /// The header phase reports a held block's text by length, never the text itself.
    #[test]
    fn the_debug_of_a_held_block_prints_the_texts_length() {
        let held = PropertyBlock {
            description: Arc::new(BlockDescription {
                reader: ReaderId(0),
                dimensions: BlockDimensions::Unspecified,
                item_size: None,
                byte_order: ByteOrder::Little,
                stored: BlockStore::Held {
                    form: HeldForm::Inline,
                    encoding: TextEncoding::Base64,
                    text: Arc::from("U0VDUkVU"),
                },
                compression: None,
                subblocks: None,
                checksum: None,
            }),
        };
        let printed = format!("{held:?}");
        assert!(printed.contains("text_len: 8"), "{printed}");
        assert!(!printed.contains("U0VDUkVU"), "{printed}");
        assert_eq!(held.position(), None);
    }
}

/// One XISF `Property`, reported as a tuple rather than as a bare string.
///
/// Dropping `type` would leave a consumer unable to tell `Observation:Time:Start` as a
/// `TimePoint` from the same identifier spelled as a `Float64` or a `String`, which is the
/// whole reason a consumer pins that identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Property {
    // Every text here is shared, not owned. One root-level `<Property>` reached by N in-image
    // `<Reference>` elements is N occurrences of the same element, and § XISF decisions
    // requires each to be reported: copying the texts per occurrence let 4096 references to
    // one 48 KB property retain 199 MB from a 130 KB header, which is invariant I5's
    // unbounded-allocation clause on the header-only path. The accessors return `&str` either
    // way, so only `PropertyValue::Text` is visible from outside; see `Keyword`'s buffer and
    // `Header::image_id` for the same reasoning.
    pub(crate) id: std::sync::Arc<str>,
    pub(crate) property_type: PropertyType,
    pub(crate) value: PropertyValue,
    pub(crate) format: Option<std::sync::Arc<str>>,
    pub(crate) comment: Option<std::sync::Arc<str>>,
    pub(crate) scope: PropertyScope,
}

impl Property {
    /// The identifier, verbatim and never validated as a token — a space-bearing id such as
    /// `"Instrument: colorFlag"` has been reported in the wild, and rejecting it would
    /// reject real files.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The declared type, always a type the file itself declared.
    ///
    /// §11.1.1 makes `type` mandatory, so a `<Property>` carrying none is not reported at all
    /// — the treatment `id`, the other mandatory attribute, already gets. Reporting one as
    /// [`PropertyType::Other`] with an empty text would make "the file declared no type" and
    /// "the file declared the empty type" the same value, and neither of those is a type this
    /// crate can attribute to the file.
    pub fn property_type(&self) -> &PropertyType {
        &self.property_type
    }

    /// The value.
    pub fn value(&self) -> &PropertyValue {
        &self.value
    }

    /// The optional `format` attribute (§11.1.2).
    pub fn format(&self) -> Option<&str> {
        self.format.as_deref()
    }

    /// The optional `comment` attribute (§11.1.2).
    pub fn comment(&self) -> Option<&str> {
        self.comment.as_deref()
    }

    /// Which scope it was found in.
    pub fn scope(&self) -> PropertyScope {
        self.scope
    }
}

/// Building a property for the writer.
///
/// The constructors take the value as the reader reports it, text or bytes, and validate
/// nothing: whether an identifier, a type or a value can be written depends on the target format
/// and the conformance setting, so the plan judges it, exactly as it judges a property a reader
/// reported. A built property reports [`PropertyScope::Image`]. The writer never reads that tag:
/// a property belongs to the image or the document whose list holds it.
#[cfg(feature = "write")]
impl Property {
    /// A property whose value is text, [`PropertyValue::Text`], with no `format` and no
    /// `comment`.
    ///
    /// `value` is stored as given and never parsed: an `Int32` holding `abc` is built, and the
    /// plan says whether it is written.
    ///
    /// ```
    /// use astroframe::{Property, PropertyScope, PropertyType};
    ///
    /// let name = Property::new("Observation:Object:Name", PropertyType::String, "M31")
    ///     .with_comment("target");
    /// assert_eq!(name.value().as_str(), Some("M31"));
    /// assert_eq!(name.comment(), Some("target"));
    /// assert_eq!(name.scope(), PropertyScope::Image);
    /// ```
    pub fn new(id: &str, property_type: PropertyType, value: &str) -> Property {
        Property::built(
            id,
            property_type,
            PropertyValue::Text(std::sync::Arc::from(value)),
        )
    }

    /// A property whose value is a block of bytes, [`PropertyValue::Bytes`], with no `format`
    /// and no `comment`.
    ///
    /// The type comes from `property_type`; the dimensions, the byte order and the bytes come
    /// from `bytes`. **A caller's own opaque data is a `UI8Vector`** whose `length` is the byte
    /// count: XISF Table 7 names that type, and §8.4.4.7 names it as the generic container for
    /// arbitrary data.
    ///
    /// ```
    /// use astroframe::{BlockBytes, BlockDimensions, ByteOrder, Property, PropertyType};
    ///
    /// let blob = vec![1, 2, 3];
    /// let length = blob.len() as u64;
    /// let state = BlockBytes::new(blob, BlockDimensions::Vector { length }, ByteOrder::Little);
    /// let property = Property::block("Pipeline:State", PropertyType::UI8Vector, state);
    /// assert_eq!(property.value().as_bytes().map(|b| b.as_slice()), Some(&[1u8, 2, 3][..]));
    /// ```
    pub fn block(id: &str, property_type: PropertyType, bytes: BlockBytes) -> Property {
        Property::built(id, property_type, PropertyValue::Bytes(bytes))
    }

    /// The same property with `bytes` as its value, replacing whatever value it had.
    ///
    /// The identifier, the type, the `format`, the `comment` and the scope are kept. This is
    /// how a block a reader reported as [`PropertyValue::Block`] is copied: the reader's
    /// `read_property_block` fetches its bytes, and this puts them in its place.
    ///
    /// A block element that two lists share, as when two images reach one `Property` through
    /// `Reference`, is fetched by each `read_property_blocks` call that meets it: two fetches,
    /// and two charges against `property_blocks_total_bytes`. On a forward-only source the
    /// second fetch of an attachment lies behind the cursor and ends its call as
    /// `Unsupported`. A copy from such a source fetches the block once with
    /// `read_property_block` and gives each property a clone of the `BlockBytes` through this
    /// method; the clone copies no bytes.
    pub fn with_bytes(self, bytes: BlockBytes) -> Property {
        Property {
            value: PropertyValue::Bytes(bytes),
            ..self
        }
    }

    /// The same property with `comment` as its `comment` attribute, replacing any it had.
    pub fn with_comment(self, comment: &str) -> Property {
        Property {
            comment: Some(std::sync::Arc::from(comment)),
            ..self
        }
    }

    /// The same property with `format` as its `format` attribute, replacing any it had.
    pub fn with_format(self, format: &str) -> Property {
        Property {
            format: Some(std::sync::Arc::from(format)),
            ..self
        }
    }

    fn built(id: &str, property_type: PropertyType, value: PropertyValue) -> Property {
        Property {
            id: std::sync::Arc::from(id),
            property_type,
            value,
            format: None,
            comment: None,
            scope: PropertyScope::Image,
        }
    }
}

/// The properties reported against one image, held as the pieces document order splits them
/// into rather than as one merged list.
///
/// §11.4's root `<Metadata>` properties apply to **every** image in the unit, so a merged list
/// per image is a list per image whose length is the whole document's. `XML element count` is
/// 100 000 and `Images per source` is 256, and nothing bounds their product: 40 000 root
/// properties beside 256 images that each add one property of their own allocated 3.2 GB and
/// retained 2.2 GB from a 1.9 MB header, which is invariant I5's unbounded-allocation clause on
/// the header-only path. Sharing the built `Property` values does not touch it — their texts are
/// already `Arc<str>`, so what multiplies is the merge itself.
///
/// It splits because `Doc` assigns node indices in document order and an element's subtree is a
/// contiguous run of them. An image's own properties are all nodes **inside that image's
/// subtree** — its `Property` children, and the `Reference` children standing in for root-level
/// ones, each reported at the position of the `Reference` — while every root `Metadata` property
/// is reported at the position of a child of a root-level `<Metadata>` element, which is a
/// subtree disjoint from the image's. Disjoint runs cannot interleave, so the root list splits
/// at one index: the merged document order is `metadata[..split]`, then `own`, then
/// `metadata[split..]`, and [`Properties`] is that concatenation borrowed rather than built.
///
/// The split is `metadata.partition_point(|position| position < image_node)`, which is why an
/// image nested inside a `<Metadata>` element and reached by a root-level `<Reference>` — the
/// one shape where the two elements are not siblings — still splits correctly: the metadata
/// properties are siblings of that image's subtree, so each still falls wholly before or wholly
/// after it.
#[derive(Clone, Default)]
pub(crate) struct PropertySet {
    /// Root `<Metadata>` properties (§11.4), in document order. One list per document, shared
    /// by every image in it.
    pub(crate) metadata: std::sync::Arc<[Property]>,
    /// The image's own, in document order.
    pub(crate) own: std::sync::Arc<[Property]>,
    /// How many of `metadata` precede the image element.
    pub(crate) split: usize,
}

impl PropertySet {
    /// The merged report, in document order.
    pub(crate) fn view(&self) -> Properties<'_> {
        let (before, after) = self.metadata.split_at(self.split);
        Properties {
            before,
            own: &self.own,
            after,
        }
    }
}

/// Printed as the one list it reports, so a `Header`'s `Debug` does not expose the split.
impl std::fmt::Debug for PropertySet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.view(), f)
    }
}

/// The properties that apply to one image, in document order — what [`crate::Header::properties`]
/// reports.
///
/// A borrowed view rather than a slice, and that is a memory bound rather than a style: the
/// merged list is not stored anywhere, because storing it costs every image a copy of the whole
/// root `<Metadata>` list. See `PropertySet` for the arithmetic and for why the order a view can
/// serve is the full merge and not an approximation of it.
///
/// It reads like a slice — [`len`](Self::len), [`get`](Self::get), indexing, and `iter()` — and
/// the elements it yields borrow from the `Header`, not from the view, so a view is free to be
/// copied, passed and dropped.
#[derive(Clone, Copy)]
pub struct Properties<'a> {
    before: &'a [Property],
    own: &'a [Property],
    after: &'a [Property],
}

impl<'a> Properties<'a> {
    /// How many properties are reported.
    pub fn len(self) -> usize {
        self.before.len() + self.own.len() + self.after.len()
    }

    /// Whether the image reports none — always true for FITS.
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// The property at `index` in document order.
    pub fn get(self, index: usize) -> Option<&'a Property> {
        match index.checked_sub(self.before.len()) {
            None => self.before.get(index),
            Some(rest) => match rest.checked_sub(self.own.len()) {
                None => self.own.get(rest),
                Some(rest) => self.after.get(rest),
            },
        }
    }

    /// The properties, in document order.
    pub fn iter(self) -> PropertyIter<'a> {
        PropertyIter {
            inner: self.before.iter().chain(self.own).chain(self.after),
            left: self.len(),
        }
    }
}

/// What [`Properties::iter`] returns: the three pieces, back to back.
///
/// A named type rather than an alias for the `Chain` that implements it, for the reason
/// [`KeywordIter`] is one — and the three-way split this one carries is exactly the internal
/// detail an alias would have published.
#[derive(Clone, Debug)]
pub struct PropertyIter<'a> {
    inner: std::iter::Chain<
        std::iter::Chain<std::slice::Iter<'a, Property>, std::slice::Iter<'a, Property>>,
        std::slice::Iter<'a, Property>,
    >,
    left: usize,
}

impl<'a> Iterator for PropertyIter<'a> {
    type Item = &'a Property;

    fn next(&mut self) -> Option<&'a Property> {
        let next = self.inner.next()?;
        self.left -= 1;
        Some(next)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl DoubleEndedIterator for PropertyIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        let next = self.inner.next_back()?;
        self.left -= 1;
        Some(next)
    }
}

impl ExactSizeIterator for PropertyIter<'_> {}

impl std::iter::FusedIterator for PropertyIter<'_> {}

impl<'a> IntoIterator for Properties<'a> {
    type Item = &'a Property;
    type IntoIter = PropertyIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl std::ops::Index<usize> for Properties<'_> {
    type Output = Property;

    fn index(&self, index: usize) -> &Property {
        self.get(index)
            .unwrap_or_else(|| panic!("property index {index} is past the reported {}", self.len()))
    }
}

/// Printed as one list, so the split is invisible from outside exactly as it is from the
/// accessors.
impl std::fmt::Debug for Properties<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// An XISF `ColorFilterArray` (§11.10): the mosaic description, reported and never applied.
///
/// Left to the ignore-unknown-elements rule an XISF one-shot-colour frame would decode to
/// one channel with its CFA description silently dropped — no keyword lookup reaches an XML
/// element. FITS carries the same information in convention keywords (`BAYERPAT`,
/// `XBAYROFF`, `YBAYROFF`), which fall out of ordinary keyword reporting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cfa {
    // Shared for the reason `Header::image_id` is: a mosaic pattern is an attribute value, and
    // an image reached by many references carries it once per occurrence.
    pub(crate) pattern: std::sync::Arc<str>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) name: Option<std::sync::Arc<str>>,
}

impl Cfa {
    /// The pattern string (§11.10.1), verbatim. Its characters are drawn from Table 18 —
    /// `0`, `R`, `G`, `B`, `W`, `C`, `M`, `Y`.
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// The pattern's width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The pattern's height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The optional descriptive name (§11.10.2).
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

/// Building a colour filter array for the writer. Nothing is checked here: whether the pattern
/// fits its dimensions and the §11.10.1 alphabet is the plan's question.
#[cfg(feature = "write")]
impl Cfa {
    /// A pattern of `width` × `height` pixels, with no name.
    ///
    /// ```
    /// use astroframe::Cfa;
    ///
    /// let bayer = Cfa::new("RGGB", 2, 2).with_name("Bayer");
    /// assert_eq!((bayer.pattern(), bayer.width(), bayer.height()), ("RGGB", 2, 2));
    /// assert_eq!(bayer.name(), Some("Bayer"));
    /// ```
    pub fn new(pattern: &str, width: u32, height: u32) -> Cfa {
        Cfa {
            pattern: std::sync::Arc::from(pattern),
            width,
            height,
            name: None,
        }
    }

    /// The same pattern with `name` as its descriptive name, replacing any it had.
    pub fn with_name(self, name: &str) -> Cfa {
        Cfa {
            name: Some(std::sync::Arc::from(name)),
            ..self
        }
    }
}

/// The unit an XISF `Resolution` is expressed in (§11.11.2).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum ResolutionUnit {
    /// Pixels per inch — wire spelling `inch`, and §11.11.2's default when the attribute is
    /// absent.
    #[default]
    Inch,
    /// Pixels per centimetre — wire spelling `cm`.
    Centimetre,
    /// A value this crate does not recognize, verbatim. `unit` is a closed enumeration of two
    /// spellings, but nothing is applied from it, so an unknown value degrades to "unknown"
    /// and is reported rather than declining the position — the rule
    /// [`Orientation::Other`] and [`ImageType::Other`] follow.
    ///
    /// Absence and an unrecognized spelling are different answers and are reported
    /// differently: absence is [`ResolutionUnit::Inch`], which is what §11.11.2 states it
    /// means, while a `unit` the file does state and this crate does not know lands here
    /// carrying that text.
    ///
    /// Shared rather than owned, for the reason [`Orientation::Other`] is.
    ///
    /// [`Orientation::Other`]: crate::Orientation::Other
    /// [`ImageType::Other`]: crate::ImageType::Other
    Other(std::sync::Arc<str>),
}

impl ResolutionUnit {
    /// Classify a `unit` attribute's value.
    ///
    /// The attribute's **absence** is [`ResolutionUnit::Inch`] and is the caller's to supply,
    /// there being no text to classify: §11.11.2 states what absence means, so a decoder
    /// reporting the default is reporting the specification rather than inventing a value.
    ///
    /// ```
    /// use astroframe::ResolutionUnit;
    ///
    /// assert_eq!(ResolutionUnit::classify("cm"), ResolutionUnit::Centimetre);
    /// ```
    #[must_use]
    pub fn classify(value: &str) -> ResolutionUnit {
        match value {
            "inch" => ResolutionUnit::Inch,
            "cm" => ResolutionUnit::Centimetre,
            other => ResolutionUnit::Other(std::sync::Arc::from(other)),
        }
    }

    /// The §11.11.2 spelling a file writes. [`ResolutionUnit::Other`] reports its payload
    /// verbatim.
    ///
    /// A bare `&str` rather than the `Option` [`RowOrder::as_str`] returns: every value here
    /// has a spelling, [`ResolutionUnit::Inch`] included. That variant does double duty as
    /// the absent-attribute answer, but §11.11.2 defines absence to *mean* pixels per inch,
    /// so `inch` is what the file said — unlike an absent `ROWORDER`, which says nothing.
    ///
    /// [`RowOrder::as_str`]: crate::RowOrder::as_str
    pub fn as_str(&self) -> &str {
        match self {
            ResolutionUnit::Inch => "inch",
            ResolutionUnit::Centimetre => "cm",
            ResolutionUnit::Other(text) => text,
        }
    }
}

impl std::fmt::Display for ResolutionUnit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An XISF `Resolution` (§11.11), reported and never applied.
///
/// [`Resolution::default()`] is the specification's own default for an image carrying no
/// such element: 72.0 pixels per inch in both directions.
///
/// Not `Copy`, because [`ResolutionUnit::Other`] carries the file's own text — the trade
/// [`Orientation`] and [`ImageType`] already make.
///
/// [`Orientation`]: crate::Orientation
/// [`ImageType`]: crate::ImageType
#[derive(Clone, Debug, PartialEq)]
pub struct Resolution {
    pub(crate) horizontal: f64,
    pub(crate) vertical: f64,
    pub(crate) unit: ResolutionUnit,
}

impl Default for Resolution {
    fn default() -> Self {
        Resolution {
            horizontal: 72.0,
            vertical: 72.0,
            unit: ResolutionUnit::Inch,
        }
    }
}

impl Resolution {
    /// Horizontal resolution, in [`Resolution::unit`].
    pub fn horizontal(&self) -> f64 {
        self.horizontal
    }

    /// Vertical resolution, in [`Resolution::unit`].
    pub fn vertical(&self) -> f64 {
        self.vertical
    }

    /// The unit both figures are expressed in.
    pub fn unit(&self) -> &ResolutionUnit {
        &self.unit
    }
}

#[cfg(feature = "write")]
impl Resolution {
    /// A resolution of `horizontal` and `vertical` pixels per `unit`.
    ///
    /// Nothing is checked here: §11.11.1 requires both figures to be positive, and the plan
    /// judges that.
    ///
    /// ```
    /// use astroframe::{Resolution, ResolutionUnit};
    ///
    /// let resolution = Resolution::new(300.0, 300.0, ResolutionUnit::Inch);
    /// assert_eq!(resolution.horizontal(), 300.0);
    /// ```
    pub fn new(horizontal: f64, vertical: f64, unit: ResolutionUnit) -> Resolution {
        Resolution {
            horizontal,
            vertical,
            unit,
        }
    }
}

/// One channel's worth of a display function's parameters (§11.9.1).
///
/// Each of the five mandatory attributes is written `"v_RK:v_G:v_B:v_L"` — red/gray, green,
/// blue, lightness.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayChannels {
    /// The red, or gray, component.
    pub red_gray: f64,
    /// The green component.
    pub green: f64,
    /// The blue component.
    pub blue: f64,
    /// The lightness component.
    pub lightness: f64,
}

impl DisplayChannels {
    const fn uniform(v: f64) -> Self {
        DisplayChannels {
            red_gray: v,
            green: v,
            blue: v,
            lightness: v,
        }
    }
}

/// An XISF `DisplayFunction` (§11.9), reported on report-don't-interpret grounds alone: it
/// is metadata the file states and no consumer can recover otherwise. Nothing here is
/// applied to a sample.
///
/// [`DisplayFunction::default()`] is the identity display function the specification names
/// for an image carrying no such element. Its literal parameter values are given in §11.9
/// only as Equation \[23\], which the local converted copy of the specification strips to an
/// empty image reference; they are reconstructed here from the surrounding prose, which
/// states that a midtones balance of 0.5 defines a linear function, and from the midtones
/// transfer function's ordinary identity — midtones 0.5, shadows 0, highlights 1, low range
/// 0, high range 1, in every channel. Recorded in
/// [`docs/implementation-decisions.md`](https://github.com/macourteau/astroframe-rs/blob/main/docs/implementation-decisions.md).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayFunction {
    pub(crate) midtones: DisplayChannels,
    pub(crate) shadows: DisplayChannels,
    pub(crate) highlights: DisplayChannels,
    pub(crate) low_range: DisplayChannels,
    pub(crate) high_range: DisplayChannels,
}

impl Default for DisplayFunction {
    fn default() -> Self {
        DisplayFunction {
            midtones: DisplayChannels::uniform(0.5),
            shadows: DisplayChannels::uniform(0.0),
            highlights: DisplayChannels::uniform(1.0),
            low_range: DisplayChannels::uniform(0.0),
            high_range: DisplayChannels::uniform(1.0),
        }
    }
}

impl DisplayFunction {
    /// The `m` attribute — midtones balance.
    pub fn midtones(&self) -> DisplayChannels {
        self.midtones
    }

    /// The `s` attribute — shadows clipping point.
    pub fn shadows(&self) -> DisplayChannels {
        self.shadows
    }

    /// The `h` attribute — highlights clipping point.
    pub fn highlights(&self) -> DisplayChannels {
        self.highlights
    }

    /// The `l` attribute — low dynamic range expansion bound.
    pub fn low_range(&self) -> DisplayChannels {
        self.low_range
    }

    /// The `r` attribute — high dynamic range expansion bound.
    pub fn high_range(&self) -> DisplayChannels {
        self.high_range
    }
}

/// Building a display function for the writer: start from [`DisplayFunction::default()`], the
/// identity, and set each parameter by name.
///
/// There is no five-argument constructor. The five parameters share one type, so one would let
/// `shadows` and `highlights` change places and still compile. Nothing is checked here: the
/// ranges §11.9.1 gives each parameter are the plan's to judge.
///
/// ```
/// use astroframe::{DisplayChannels, DisplayFunction};
///
/// let gray = |v| DisplayChannels { red_gray: v, green: v, blue: v, lightness: v };
/// let stretch = DisplayFunction::default()
///     .with_midtones(gray(0.25))
///     .with_shadows(gray(0.01));
/// assert_eq!(stretch.midtones(), gray(0.25));
/// assert_eq!(stretch.highlights(), DisplayFunction::default().highlights());
/// ```
#[cfg(feature = "write")]
impl DisplayFunction {
    /// The same function with `midtones` as its `m` attribute.
    pub fn with_midtones(self, midtones: DisplayChannels) -> DisplayFunction {
        DisplayFunction { midtones, ..self }
    }

    /// The same function with `shadows` as its `s` attribute.
    pub fn with_shadows(self, shadows: DisplayChannels) -> DisplayFunction {
        DisplayFunction { shadows, ..self }
    }

    /// The same function with `highlights` as its `h` attribute.
    pub fn with_highlights(self, highlights: DisplayChannels) -> DisplayFunction {
        DisplayFunction { highlights, ..self }
    }

    /// The same function with `low_range` as its `l` attribute.
    pub fn with_low_range(self, low_range: DisplayChannels) -> DisplayFunction {
        DisplayFunction { low_range, ..self }
    }

    /// The same function with `high_range` as its `r` attribute.
    pub fn with_high_range(self, high_range: DisplayChannels) -> DisplayFunction {
        DisplayFunction { high_range, ..self }
    }
}
